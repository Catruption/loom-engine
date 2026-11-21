use crate::contacts::{correct_contacts, integrate_and_find_contacts, solve_contacts, Contact};
use crate::{AxisConstraint, Constraint};
use prim_body::Body;
use prim_math::{Quat, Vec3};

/// Binds a reusable six-axis relationship to two body slots for one step.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ConstraintBinding {
    pub body_a: usize,
    pub body_b: usize,
    pub constraint: Constraint,
}

/// Integrate a body set, generate contacts, and solve contacts and constraint
/// bindings together. The same constraint payload expresses a fixed weld,
/// hinge, slider, spring, or driven link.
pub fn step_world(
    bodies: &mut [Body],
    constraints: &[ConstraintBinding],
    dt: f32,
    gravity: Vec3,
    solver_iterations: u8,
) -> Vec<Contact> {
    if !dt.is_finite() || dt <= 0.0 {
        return Vec::new();
    }

    // A relation that locks all three relative translations makes its bodies
    // one assembly, whether the relative rotation is fixed or driven. Letting
    // those members collide makes contacts fight the relation and can inject
    // arbitrary angular momentum, so suppress contact generation within each
    // component. This is generic relation data, not a character special case.
    let mut parent: Vec<usize> = (0..bodies.len()).collect();
    for binding in constraints {
        if binding.body_a >= bodies.len() || binding.body_b >= bodies.len() || binding.body_a == binding.body_b {
            continue;
        }
        let assembly = binding.constraint.linear.iter().all(|rule| matches!(rule, AxisConstraint::Locked));
        if assembly {
            union(&mut parent, binding.body_a, binding.body_b);
        }
    }
    let roots: Vec<usize> = (0..parent.len()).map(|index| find_root(&mut parent, index)).collect();

    // Anchored classic places contain thousands of welded static-to-static
    // relations. They still matter to assembly identity above, but a solve
    // between two immovable, undriven bodies cannot change any state. Filtering
    // them here is generic data policy: movable or driven endpoints always stay
    // in the active view.
    let active: Vec<ConstraintBinding> = constraints
        .iter()
        .copied()
        .filter(|binding| {
            if binding.body_a >= bodies.len()
                || binding.body_b >= bodies.len()
                || binding.body_a == binding.body_b
            {
                return false;
            }
            let a = &bodies[binding.body_a];
            let b = &bodies[binding.body_b];
            a.mass.inverse_mass > 0.0
                || b.mass.inverse_mass > 0.0
                || a.motion.drive.is_some()
                || b.motion.drive.is_some()
        })
        .collect();

    // Springs and drives are force terms. Apply each once over the whole step
    // before integration, then let the constraint iterations correct position.
    // Applying a drive inside the iteration loop multiplied its stiffness by
    // the iteration count; force terms do not belong in a velocity solve.
    apply_force_terms(bodies, &active, dt);
    let mut contacts = integrate_and_find_contacts(bodies, dt, gravity, &roots);
    for _ in 0..solver_iterations.max(1) {
        solve_contacts(bodies, &mut contacts);
        for binding in &active {
            solve_constraint(bodies, *binding, dt);
            crate::clamp_motion(&mut bodies[binding.body_a]);
            crate::clamp_motion(&mut bodies[binding.body_b]);
        }
    }
    correct_contacts(bodies, &contacts);
    contacts
}

fn find_root(parent: &mut [usize], mut index: usize) -> usize {
    while parent[index] != index {
        let next = parent[index];
        parent[index] = parent[next];
        index = parent[index];
    }
    index
}

fn union(parent: &mut [usize], first: usize, second: usize) {
    let first = find_root(parent, first);
    let second = find_root(parent, second);
    if first != second {
        parent[second.max(first)] = second.min(first);
    }
}

/// Apply spring and drive terms once per step. Both are force/torque policies,
/// so they are integrated over `dt` before the positional constraint solve.
fn apply_force_terms(bodies: &mut [Body], constraints: &[ConstraintBinding], dt: f32) {
    for binding in constraints {
        if binding.body_a >= bodies.len()
            || binding.body_b >= bodies.len()
            || binding.body_a == binding.body_b
        {
            continue;
        }
        let (a, b) = two_mut(bodies, binding.body_a, binding.body_b);
        let anchor_a = a.motion.pose.compose(binding.constraint.source_anchor);
        let anchor_b = b.motion.pose.compose(binding.constraint.target_anchor);
        let rotation_a = anchor_a.frame.to_quat();
        let local_offset = rotation_a.conjugate() * (anchor_b.position - anchor_a.position);
        let local_rotation = rotation_a.conjugate() * anchor_b.frame.to_quat();
        let (rotation_axis, rotation_angle) = shortest_axis_angle(local_rotation);
        let local_angular_error = rotation_axis * rotation_angle;
        let relative_linear_velocity = rotation_a.conjugate()
            * (b.velocity_at_point(anchor_b.position) - a.velocity_at_point(anchor_a.position));
        let relative_angular_velocity = rotation_a.conjugate()
            * (b.motion.angular_velocity - a.motion.angular_velocity);

        for index in 0..3 {
            let axis = rotation_a * axis_vector(index);
            apply_linear_force(a, b, anchor_a.position, anchor_b.position, axis,
                local_offset[index], relative_linear_velocity[index], binding.constraint.linear[index],
                binding.constraint.drives[index], dt);
            apply_angular_force(a, b, axis, local_angular_error[index], relative_angular_velocity[index],
                binding.constraint.angular[index], binding.constraint.drives[index + 3], dt);
        }
        crate::clamp_motion(a);
        crate::clamp_motion(b);
    }
}

fn solve_constraint(bodies: &mut [Body], binding: ConstraintBinding, dt: f32) {
    let (a, b) = two_mut(bodies, binding.body_a, binding.body_b);
    let anchor_a = a.motion.pose.compose(binding.constraint.source_anchor);
    let anchor_b = b.motion.pose.compose(binding.constraint.target_anchor);
    let rotation_a = anchor_a.frame.to_quat();
    let local_offset = rotation_a.conjugate() * (anchor_b.position - anchor_a.position);
    let local_rotation = rotation_a.conjugate() * anchor_b.frame.to_quat();
    let (rotation_axis, rotation_angle) = shortest_axis_angle(local_rotation);
    let local_angular_error = rotation_axis * rotation_angle;
    let relative_linear_velocity = rotation_a.conjugate()
        * (b.velocity_at_point(anchor_b.position) - a.velocity_at_point(anchor_a.position));
    let relative_angular_velocity = rotation_a.conjugate()
        * (b.motion.angular_velocity - a.motion.angular_velocity);

    for index in 0..3 {
        let axis = rotation_a * axis_vector(index);
        solve_linear_axis(a, b, anchor_a.position, anchor_b.position, axis,
            local_offset[index], relative_linear_velocity[index], binding.constraint.linear[index], dt);
        solve_angular_axis(a, b, axis, local_angular_error[index], relative_angular_velocity[index],
            binding.constraint.angular[index], dt);
    }
}

fn linear_effective_mass(a: &Body, b: &Body, point_a: Vec3, point_b: Vec3, axis: Vec3) -> f32 {
    let ra = point_a - a.mass.world_center_of_mass(a.motion.pose);
    let rb = point_b - b.mass.world_center_of_mass(b.motion.pose);
    let angular_a = a.mass.inverse_inertia_world(a.motion.pose.frame, ra.cross(axis)).cross(ra);
    let angular_b = b.mass.inverse_inertia_world(b.motion.pose.frame, rb.cross(axis)).cross(rb);
    a.mass.inverse_mass + b.mass.inverse_mass + axis.dot(angular_a + angular_b)
}

fn angular_effective_mass(a: &Body, b: &Body, axis: Vec3) -> f32 {
    axis.dot(
        a.mass.inverse_inertia_world(a.motion.pose.frame, axis)
            + b.mass.inverse_inertia_world(b.motion.pose.frame, axis),
    )
}

/// A drive is a bounded velocity servo, not a force re-applied every solver
/// iteration. Stiffness divided by damping chooses the closing speed; the force
/// cap limits how fast that velocity may be acquired over the whole step.
fn drive_impulse(drive: crate::AxisDrive, coordinate: f32, relative_speed: f32, effective_mass: f32, dt: f32) -> f32 {
    let gain = if drive.damping.abs() > 1.0e-6 {
        drive.stiffness / drive.damping
    } else {
        drive.stiffness
    };
    let desired_speed = ((drive.target - coordinate) * gain).clamp(-20.0, 20.0);
    let impulse = (desired_speed - relative_speed) / effective_mass;
    impulse.clamp(-drive.max_force * dt, drive.max_force * dt)
}

fn apply_linear_force(
    a: &mut Body,
    b: &mut Body,
    point_a: Vec3,
    point_b: Vec3,
    axis: Vec3,
    coordinate: f32,
    relative_speed: f32,
    rule: AxisConstraint,
    drive: Option<crate::AxisDrive>,
    dt: f32,
) {
    let effective_mass = linear_effective_mass(a, b, point_a, point_b, axis);
    if effective_mass <= 1.0e-8 {
        return;
    }
    let mut impulse = 0.0;
    if let AxisConstraint::Spring { rest, stiffness, damping } = rule {
        impulse += clamp_force((rest - coordinate) * stiffness - relative_speed * damping, f32::MAX) * dt;
    }
    if let Some(drive) = drive {
        impulse += drive_impulse(drive, coordinate, relative_speed, effective_mass, dt);
    }
    if impulse != 0.0 {
        apply_linear_impulse(a, b, point_a, point_b, axis * impulse);
    }
}

fn apply_angular_force(
    a: &mut Body,
    b: &mut Body,
    axis: Vec3,
    coordinate: f32,
    relative_speed: f32,
    rule: AxisConstraint,
    drive: Option<crate::AxisDrive>,
    dt: f32,
) {
    let effective_mass = angular_effective_mass(a, b, axis);
    if effective_mass <= 1.0e-8 {
        return;
    }
    let mut impulse = 0.0;
    if let AxisConstraint::Spring { rest, stiffness, damping } = rule {
        impulse += clamp_force((rest - coordinate) * stiffness - relative_speed * damping, f32::MAX) * dt;
    }
    if let Some(drive) = drive {
        impulse += drive_impulse(drive, coordinate, relative_speed, effective_mass, dt);
    }
    if impulse != 0.0 {
        apply_angular_impulse(a, b, axis * impulse);
    }
}

fn solve_linear_axis(
    a: &mut Body,
    b: &mut Body,
    point_a: Vec3,
    point_b: Vec3,
    axis: Vec3,
    coordinate: f32,
    relative_speed: f32,
    rule: AxisConstraint,
    dt: f32,
) {
    let effective_mass = linear_effective_mass(a, b, point_a, point_b, axis);
    if effective_mass <= 1.0e-8 {
        return;
    }
    let constraint_error = match rule {
        AxisConstraint::Free | AxisConstraint::Spring { .. } => None,
        AxisConstraint::Locked => Some(coordinate),
        AxisConstraint::Limited { min, .. } if coordinate < min => Some(coordinate - min),
        AxisConstraint::Limited { max, .. } if coordinate > max => Some(coordinate - max),
        AxisConstraint::Limited { .. } => None,
    };
    if let Some(error) = constraint_error {
        let target_speed = (-0.22 * error / dt).clamp(-20.0, 20.0);
        apply_linear_impulse(a, b, point_a, point_b, axis * ((target_speed - relative_speed) / effective_mass));
    }
}

fn solve_angular_axis(
    a: &mut Body,
    b: &mut Body,
    axis: Vec3,
    coordinate: f32,
    relative_speed: f32,
    rule: AxisConstraint,
    dt: f32,
) {
    let effective_mass = angular_effective_mass(a, b, axis);
    if effective_mass <= 1.0e-8 {
        return;
    }
    let constraint_error = match rule {
        AxisConstraint::Free | AxisConstraint::Spring { .. } => None,
        AxisConstraint::Locked => Some(coordinate),
        AxisConstraint::Limited { min, .. } if coordinate < min => Some(coordinate - min),
        AxisConstraint::Limited { max, .. } if coordinate > max => Some(coordinate - max),
        AxisConstraint::Limited { .. } => None,
    };
    if let Some(error) = constraint_error {
        let target_speed = (-0.22 * error / dt).clamp(-20.0, 20.0);
        apply_angular_impulse(a, b, axis * ((target_speed - relative_speed) / effective_mass));
    }
}

fn apply_linear_impulse(a: &mut Body, b: &mut Body, point_a: Vec3, point_b: Vec3, impulse: Vec3) {
    a.apply_impulse_at_point(-impulse, point_a);
    b.apply_impulse_at_point(impulse, point_b);
}

fn apply_angular_impulse(a: &mut Body, b: &mut Body, impulse: Vec3) {
    a.motion.angular_velocity -= a.mass.inverse_inertia_world(a.motion.pose.frame, impulse);
    b.motion.angular_velocity += b.mass.inverse_inertia_world(b.motion.pose.frame, impulse);
}

fn shortest_axis_angle(rotation: Quat) -> (Vec3, f32) {
    // A degenerate imported frame can produce a zero quaternion. Normalizing
    // it yields NaN and poisons every later contact solve; treat it as no
    // relative rotation instead.
    if !rotation.is_finite() || rotation.length_squared() <= 1.0e-12 {
        return (Vec3::X, 0.0);
    }
    let mut rotation = rotation.normalize();
    if rotation.w < 0.0 {
        rotation = -rotation;
    }
    let (axis, angle) = rotation.to_axis_angle();
    (axis, angle)
}

fn axis_vector(index: usize) -> Vec3 {
    match index {
        0 => Vec3::X,
        1 => Vec3::Y,
        _ => Vec3::Z,
    }
}

fn clamp_force(force: f32, max_force: f32) -> f32 {
    force.clamp(-max_force.max(0.0), max_force.max(0.0))
}

fn two_mut<T>(items: &mut [T], first: usize, second: usize) -> (&mut T, &mut T) {
    if first < second {
        let (left, right) = items.split_at_mut(second);
        (&mut left[first], &mut right[0])
    } else {
        let (left, right) = items.split_at_mut(first);
        (&mut right[0], &mut left[second])
    }
}

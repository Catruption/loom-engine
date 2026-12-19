use crate::contacts::{correct_contacts, integrate_and_find_contacts, solve_contacts, Contact};
use crate::{AxisConstraint, Constraint, DriveReaction, SleepTracker};
use prim_body::Body;
use prim_math::{Quat, Vec3};

/// Binds a reusable six-axis relationship to two body slots for one step.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ConstraintBinding {
    pub body_a: usize,
    pub body_b: usize,
    pub constraint: Constraint,
}

/// How much work a scheduled step actually did. Returned so callers can see
/// that sleep and pruning are real, not just policy comments.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StepReport {
    pub bindings_total: usize,
    pub bindings_active: usize,
    pub bindings_solved: usize,
    pub bodies_integrated: usize,
    pub bodies_sleeping: usize,
    pub contacts: usize,
}

/// Integrate a body set, generate contacts, and solve contacts and constraint
/// bindings together. The same constraint payload expresses a fixed weld,
/// hinge, slider, spring, or driven link. Every body is integrated and every
/// movable binding is solved on every step.
///
/// This is the Loom backend's reference behavior.
pub fn step_world(
    bodies: &mut [Body],
    constraints: &[ConstraintBinding],
    dt: f32,
    gravity: Vec3,
    solver_iterations: u8,
) -> Vec<Contact> {
    step_world_impl(bodies, constraints, dt, gravity, solver_iterations, None).0
}

/// As `step_world`, but bodies tracked as asleep keep their pose, are not
/// integrated, and have their bindings skipped. Contacts and moving constraint
/// partners wake the whole connected graph, since a solved binding can move a
/// sleeping endpoint without going through integration. The caller owns the
/// tracker so sleep is explicit state, not a hidden global; gameplay that
/// removes support or teleports a body should call `wake` or `wake_all` on it.
pub fn step_world_scheduled(
    bodies: &mut [Body],
    constraints: &[ConstraintBinding],
    dt: f32,
    gravity: Vec3,
    solver_iterations: u8,
    tracker: &mut SleepTracker,
) -> (Vec<Contact>, StepReport) {
    step_world_impl(bodies, constraints, dt, gravity, solver_iterations, Some(tracker))
}

/// A relation that locks all three relative translations makes its bodies one
/// assembly, whether the relative rotation is fixed or driven. Suppressing
/// contact generation within each component keeps contacts from fighting the
/// relation and injecting arbitrary angular momentum.
fn assembly_roots(bodies: &[Body], constraints: &[ConstraintBinding]) -> Vec<usize> {
    let mut parent: Vec<usize> = (0..bodies.len()).collect();
    for binding in constraints {
        if !binding_valid(binding, bodies.len()) {
            continue;
        }
        let assembly = binding.constraint.linear.iter().all(|rule| matches!(rule, AxisConstraint::Locked));
        if assembly {
            union(&mut parent, binding.body_a, binding.body_b);
        }
    }
    (0..parent.len()).map(|index| find_root(&mut parent, index)).collect()
}

/// Union every constraint endpoint, not just welded assemblies. A hinge or
/// spring can move a sleeping partner through the positional solve, so wake
/// has to travel along all constraint links.
fn constraint_graphs(bodies: &[Body], constraints: &[ConstraintBinding]) -> Vec<usize> {
    let mut parent: Vec<usize> = (0..bodies.len()).collect();
    for binding in constraints {
        if binding_valid(binding, bodies.len()) {
            union(&mut parent, binding.body_a, binding.body_b);
        }
    }
    (0..parent.len()).map(|index| find_root(&mut parent, index)).collect()
}

fn binding_valid(binding: &ConstraintBinding, body_count: usize) -> bool {
    binding.body_a < body_count && binding.body_b < body_count && binding.body_a != binding.body_b
}

fn body_is_moving(body: &Body, speed_squared: f32) -> bool {
    body.motion.drive.is_some()
        || body.motion.force.length_squared() > 0.0
        || body.motion.torque.length_squared() > 0.0
        || body.motion.linear_velocity.length_squared() > speed_squared
        || body.motion.angular_velocity.length_squared() > speed_squared
}

fn constraint_has_force_terms(constraint: &Constraint) -> bool {
    constraint.drives.iter().any(Option::is_some)
        || constraint.linear.iter().chain(constraint.angular.iter()).any(
            |rule| matches!(rule, AxisConstraint::Spring { .. }),
        )
}

fn wake_assembly(
    tracker: &mut SleepTracker,
    awake: &mut [bool],
    roots: &[usize],
    index: usize,
) {
    if index >= roots.len() {
        return;
    }
    let root = roots[index];
    for slot in 0..awake.len() {
        if slot < roots.len() && roots[slot] == root && !awake[slot] {
            tracker.wake(slot);
            awake[slot] = true;
        }
    }
}

/// Wake every body connected to an already-awake body by a constraint.
fn wake_connected(tracker: &mut SleepTracker, awake: &mut [bool], wake_roots: &[usize]) {
    let mut group_awake = vec![false; wake_roots.len()];
    for (index, is_awake) in awake.iter().enumerate() {
        if *is_awake {
            group_awake[wake_roots[index]] = true;
        }
    }
    for index in 0..awake.len() {
        if group_awake[wake_roots[index]] && !awake[index] {
            tracker.wake(index);
            awake[index] = true;
        }
    }
}

fn step_world_impl(
    bodies: &mut [Body],
    constraints: &[ConstraintBinding],
    dt: f32,
    gravity: Vec3,
    solver_iterations: u8,
    mut tracker: Option<&mut SleepTracker>,
) -> (Vec<Contact>, StepReport) {
    let iterations = solver_iterations.max(1);
    let mut report = StepReport {
        bindings_total: constraints.len(),
        ..StepReport::default()
    };
    if !dt.is_finite() || dt <= 0.0 {
        return (Vec::new(), report);
    }

    let roots = assembly_roots(bodies, constraints);
    let wake_roots = if tracker.is_some() {
        constraint_graphs(bodies, constraints)
    } else {
        Vec::new()
    };
    let mut awake = vec![true; bodies.len()];
    if let Some(tracker) = tracker.as_mut() {
        tracker.resize(bodies.len());
        for (index, is_awake) in awake.iter_mut().enumerate() {
            *is_awake = !tracker.is_asleep(index);
        }
        let threshold = tracker.speed_squared();
        for (index, body) in bodies.iter().enumerate() {
            if body_is_moving(body, threshold) {
                wake_assembly(tracker, &mut awake, &wake_roots, index);
            }
        }
        for binding in constraints {
            if binding_valid(binding, bodies.len()) && constraint_has_force_terms(&binding.constraint) {
                wake_assembly(tracker, &mut awake, &wake_roots, binding.body_a);
                wake_assembly(tracker, &mut awake, &wake_roots, binding.body_b);
            }
        }
        wake_connected(tracker, &mut awake, &wake_roots);
    }

    // Anchored classic places contain thousands of welded static-to-static
    // relations. They still matter to assembly identity above, but a solve
    // between two immovable, undriven bodies cannot change any state. Sleeping
    // assemblies are skipped for the same reason.
    let active: Vec<ConstraintBinding> = constraints
        .iter()
        .copied()
        .filter(|binding| {
            if !binding_valid(binding, bodies.len()) {
                return false;
            }
            let a = &bodies[binding.body_a];
            let b = &bodies[binding.body_b];
            let movable_or_driven = a.mass.inverse_mass > 0.0
                || b.mass.inverse_mass > 0.0
                || a.motion.drive.is_some()
                || b.motion.drive.is_some();
            movable_or_driven && (awake[binding.body_a] || awake[binding.body_b])
        })
        .collect();

    // Springs and drives are force terms. Apply each once over the whole step
    // before integration, then let the constraint iterations correct position.
    // Applying a drive inside the iteration loop multiplied its stiffness by
    // the iteration count; force terms do not belong in a velocity solve.
    apply_force_terms(bodies, &active, dt);
    let mut contacts = integrate_and_find_contacts(bodies, dt, gravity, &roots, Some(&awake));
    if let Some(tracker) = tracker.as_mut() {
        for contact in &contacts {
            if awake[contact.body_a] || awake[contact.body_b] {
                wake_assembly(tracker, &mut awake, &wake_roots, contact.body_a);
                wake_assembly(tracker, &mut awake, &wake_roots, contact.body_b);
            }
        }
        wake_connected(tracker, &mut awake, &wake_roots);
    }

    for _ in 0..iterations {
        solve_contacts(bodies, &mut contacts);
        for binding in &active {
            solve_constraint(bodies, *binding, dt);
            crate::clamp_motion(&mut bodies[binding.body_a]);
            crate::clamp_motion(&mut bodies[binding.body_b]);
        }
    }
    correct_contacts(bodies, &contacts);

    report.bindings_active = active.len();
    report.bindings_solved = active.len() * usize::from(iterations);
    report.bodies_integrated = awake.iter().filter(|&&is_awake| is_awake).count();
    report.contacts = contacts.len();
    if let Some(tracker) = tracker.as_mut() {
        let threshold = tracker.speed_squared();
        for (index, body) in bodies.iter().enumerate() {
            tracker.observe(index, body_is_moving(body, threshold));
        }
        report.bodies_sleeping = tracker.sleeping_count();
    }
    (contacts, report)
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
        let mount_kinematic = binding
            .constraint
            .drives
            .iter()
            .flatten()
            .any(|drive| drive.reaction == crate::DriveReaction::SourceKinematic);

        for index in 0..3 {
            let axis = rotation_a * axis_vector(index);
            apply_linear_force(a, b, anchor_a.position, anchor_b.position, axis,
                local_offset[index], relative_linear_velocity[index], binding.constraint.linear[index],
                binding.constraint.drives[index], mount_kinematic, dt);
            apply_angular_force(a, b, axis, anchor_b.position,
                local_angular_error[index], relative_angular_velocity[index],
                binding.constraint.angular[index], binding.constraint.drives[index + 3],
                mount_kinematic, dt);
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
    // A source-kinematic relation owns more than its driven axis: the source is
    // an inertial mount for every locked/limited/spring axis too. Otherwise a
    // fast limb drive loads the parent through the positional solve and walks
    // the whole assembly with animation alone.
    let mount_kinematic = binding
        .constraint
        .drives
        .iter()
        .flatten()
        .any(|drive| drive.reaction == DriveReaction::SourceKinematic);

    for index in 0..3 {
        let axis = rotation_a * axis_vector(index);
        solve_linear_axis(a, b, anchor_a.position, anchor_b.position, axis,
            local_offset[index], relative_linear_velocity[index], binding.constraint.linear[index],
            mount_kinematic, dt);
        solve_angular_axis(a, b, axis, anchor_b.position, local_angular_error[index],
            relative_angular_velocity[index], binding.constraint.angular[index],
            mount_kinematic, dt);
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

/// Resistance seen when only the target can move. A source-kinematic relation
/// declares the source an inertial mount, so including its inverse mass would
/// under-correct the target and leave the joint loose.
fn linear_effective_mass_single(b: &Body, point: Vec3, axis: Vec3) -> f32 {
    let r = point - b.mass.world_center_of_mass(b.motion.pose);
    let angular = b.mass.inverse_inertia_world(b.motion.pose.frame, r.cross(axis)).cross(r);
    b.mass.inverse_mass + axis.dot(angular)
}

fn angular_effective_mass_single(b: &Body, axis: Vec3) -> f32 {
    axis.dot(b.mass.inverse_inertia_world(b.motion.pose.frame, axis))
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
    let limit = drive.max_speed.max(0.0);
    let desired_speed = ((drive.target - coordinate) * gain).clamp(-limit, limit);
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
    mount_kinematic: bool,
    dt: f32,
) {
    if let AxisConstraint::Spring { rest, stiffness, damping } = rule {
        let effective_mass = if mount_kinematic {
            linear_effective_mass_single(b, point_b, axis)
        } else {
            linear_effective_mass(a, b, point_a, point_b, axis)
        };
        if effective_mass > 1.0e-8 {
            let impulse = clamp_force((rest - coordinate) * stiffness - relative_speed * damping, f32::MAX) * dt;
            if impulse != 0.0 {
                if mount_kinematic {
                    b.apply_impulse_at_point(axis * impulse, point_b);
                } else {
                    apply_linear_impulse(a, b, point_a, point_b, axis * impulse);
                }
            }
        }
    }

    let Some(drive) = drive else {
        return;
    };
    // A kinematic mount cannot receive the counter-impulse, so its inverse
    // mass is not part of the resistance this servo sees.
    let effective_mass = if mount_kinematic {
        linear_effective_mass_single(b, point_b, axis)
    } else {
        linear_effective_mass(a, b, point_a, point_b, axis)
    };
    if effective_mass <= 1.0e-8 {
        return;
    }
    let impulse = drive_impulse(drive, coordinate, relative_speed, effective_mass, dt);
    if impulse == 0.0 {
        return;
    }
    match (drive.reaction, mount_kinematic) {
        (DriveReaction::Balanced, _) => apply_linear_impulse(a, b, point_a, point_b, axis * impulse),
        _ => b.apply_impulse_at_point(axis * impulse, point_b),
    }
}

fn apply_angular_force(
    a: &mut Body,
    b: &mut Body,
    axis: Vec3,
    target_point: Vec3,
    coordinate: f32,
    relative_speed: f32,
    rule: AxisConstraint,
    drive: Option<crate::AxisDrive>,
    mount_kinematic: bool,
    dt: f32,
) {
    if let AxisConstraint::Spring { rest, stiffness, damping } = rule {
        let effective_mass = if mount_kinematic {
            angular_effective_mass_single(b, axis)
        } else {
            angular_effective_mass(a, b, axis)
        };
        if effective_mass > 1.0e-8 {
            let impulse = clamp_force((rest - coordinate) * stiffness - relative_speed * damping, f32::MAX) * dt;
            if impulse != 0.0 {
                if mount_kinematic {
                    apply_angular_impulse_at_anchor(b, target_point, axis, impulse);
                } else {
                    apply_angular_impulse(a, b, axis * impulse);
                }
            }
        }
    }

    let Some(drive) = drive else {
        return;
    };
    let effective_mass = if mount_kinematic {
        angular_effective_mass_single(b, axis)
    } else {
        angular_effective_mass(a, b, axis)
    };
    if effective_mass <= 1.0e-8 {
        return;
    }
    let impulse = drive_impulse(drive, coordinate, relative_speed, effective_mass, dt);
    if impulse == 0.0 {
        return;
    }
    match (drive.reaction, mount_kinematic) {
        (DriveReaction::Balanced, _) => apply_angular_impulse(a, b, axis * impulse),
        // A joint motor rotates the target about its anchor, not about its
        // center of mass. Cancel the induced anchor velocity so the locked
        // axes do not have to chase the hinge every step.
        _ => apply_angular_impulse_at_anchor(b, target_point, axis, impulse),
    }
}

/// Apply a source-kinematic angular impulse about the joint anchor. The
/// moving body receives the same angular impulse a balanced drive would give
/// it; the counter-impulse is absorbed by the kinematic mount. Cancelling the
/// anchor's induced linear velocity keeps the locked linear axes closed.
fn apply_angular_impulse_at_anchor(b: &mut Body, point: Vec3, axis: Vec3, impulse: f32) {
    let delta_omega = b.mass.inverse_inertia_world(b.motion.pose.frame, axis * impulse);
    let r = point - b.mass.world_center_of_mass(b.motion.pose);
    b.motion.angular_velocity += delta_omega;
    b.motion.linear_velocity -= delta_omega.cross(r);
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
    mount_kinematic: bool,
    dt: f32,
) {
    let effective_mass = if mount_kinematic {
        linear_effective_mass_single(b, point_b, axis)
    } else {
        linear_effective_mass(a, b, point_a, point_b, axis)
    };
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
        let impulse = axis * ((target_speed - relative_speed) / effective_mass);
        if mount_kinematic {
            b.apply_impulse_at_point(impulse, point_b);
        } else {
            apply_linear_impulse(a, b, point_a, point_b, impulse);
        }
    }
}

fn solve_angular_axis(
    a: &mut Body,
    b: &mut Body,
    axis: Vec3,
    target_point: Vec3,
    coordinate: f32,
    relative_speed: f32,
    rule: AxisConstraint,
    mount_kinematic: bool,
    dt: f32,
) {
    let effective_mass = if mount_kinematic {
        angular_effective_mass_single(b, axis)
    } else {
        angular_effective_mass(a, b, axis)
    };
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
        let impulse = (target_speed - relative_speed) / effective_mass;
        if mount_kinematic {
            apply_angular_impulse_at_anchor(b, target_point, axis, impulse);
        } else {
            apply_angular_impulse(a, b, axis * impulse);
        }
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

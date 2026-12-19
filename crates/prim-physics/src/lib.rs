//! Physics relationships expressed as data.
//!
//! A single six-axis constraint describes fixed joints, hinges, sliders,
//! spring links, and driven attachments. The endpoints live in the generic
//! `prim_core::RelationStore`; this crate defines only the physical meaning of
//! the relationship payload.

use prim_body::{Body, MotionDrive};
use prim_math::{Frame, Pose, Quat, Vec3};

mod backend;
mod contacts;
mod constraints;
mod schedule;

pub use backend::{LoomBackend, PhysicsBackend, LOOM_BACKEND};
pub use contacts::{
    contact_pair, raycast_bodies, raycast_bodies_filtered, raycast_bodies_query, step_bodies,
    Contact, Ray, RayHit, RayQuery,
};
pub use constraints::{step_world, step_world_scheduled, ConstraintBinding, StepReport};
pub use schedule::{SleepTracker, DEFAULT_SLEEP_SPEED, DEFAULT_SLEEP_TICKS};

/// Step using an explicit backend.
///
/// Use this when a caller needs a selectable backend. Existing code should keep
/// calling `step_world` until it has a reason to choose.
pub fn step_world_with<B: PhysicsBackend + ?Sized>(
    backend: &mut B,
    bodies: &mut [Body],
    constraints: &[ConstraintBinding],
    dt: f32,
    gravity: Vec3,
    solver_iterations: u8,
) -> Vec<Contact> {
    backend.step_world(bodies, constraints, dt, gravity, solver_iterations)
}

/// Scheduled step using an explicit backend.
pub fn step_world_scheduled_with<B: PhysicsBackend + ?Sized>(
    backend: &mut B,
    bodies: &mut [Body],
    constraints: &[ConstraintBinding],
    dt: f32,
    gravity: Vec3,
    solver_iterations: u8,
    tracker: &mut SleepTracker,
) -> (Vec<Contact>, StepReport) {
    backend.step_world_scheduled(bodies, constraints, dt, gravity, solver_iterations, tracker)
}

/// Raycast using an explicit backend.
pub fn raycast_bodies_query_with<B: PhysicsBackend + ?Sized>(
    backend: &B,
    bodies: &[Body],
    query: RayQuery,
    accept: &mut dyn FnMut(usize, &Body) -> bool,
) -> Option<RayHit> {
    backend.raycast(bodies, query, accept)
}

/// Source `Constants` from `App/v8kernel/Constants.cpp`:
/// 30 long UI steps/s * 2 UI steps/long UI step * 4 world steps/UI step
/// * 19 kernel steps/world step.
pub const SOURCE_KERNEL_STEPS_PER_SECOND: f32 = 30.0 * 2.0 * 4.0 * 19.0;
/// Source `SimBody::step()` damps angular momentum by this factor every kernel
/// step. It is what keeps contact torque from spiralling a legacy rig.
pub const SOURCE_ANGULAR_DAMPING_PER_KERNEL_STEP: f32 = 0.9998;

/// Convert the source angular-momentum damping rate to one Loom step.
///
/// Damping a scalar angular velocity is equivalent to damping angular momentum
/// here because the world inertia tensor cancels on both sides. The exponent
/// keeps the decay source-shaped at any fixed step rate.
pub fn source_angular_damping(dt: f32) -> f32 {
    SOURCE_ANGULAR_DAMPING_PER_KERNEL_STEP.powf(SOURCE_KERNEL_STEPS_PER_SECOND * dt)
}

/// Advance one body by a fixed simulation step using semi-implicit Euler.
///
/// A body with nonzero inverse mass responds to force, gravity, torque, and
/// optional bounded pose drives. A zero-inverse-mass body ignores force; when
/// it has a drive, it follows the target pose and reports the resulting
/// velocity so other bodies can respond to it as a moving platform.
pub fn integrate_body(body: &mut Body, dt: f32, gravity: Vec3) {
    if !dt.is_finite() || dt <= 0.0 {
        return;
    }

    if body.mass.inverse_mass <= 0.0 {
        if let Some(drive) = body.motion.drive {
            let previous = body.motion.pose;
            body.motion.pose = drive.target;
            body.motion.linear_velocity = (drive.target.position - previous.position) / dt;
            body.motion.angular_velocity = angular_error(drive.target, previous) / dt;
        } else {
            body.motion.linear_velocity = Vec3::ZERO;
            body.motion.angular_velocity = Vec3::ZERO;
        }
        body.motion.force = Vec3::ZERO;
        body.motion.torque = Vec3::ZERO;
        return;
    }

    let drive_force = body
        .motion
        .drive
        .map(|drive| linear_drive_force(drive, body.motion.pose, body.motion.linear_velocity))
        .unwrap_or(Vec3::ZERO);
    let force = body.motion.force + drive_force;
    body.motion.linear_velocity += (gravity + force * body.mass.inverse_mass) * dt;
    body.motion.pose.position += body.motion.linear_velocity * dt;

    // Source `SimBody::step()` damps the incoming angular momentum before
    // adding torque. Scalar damping is equivalent here because damping the
    // world inertia tensor on both sides cancels. This is the missing term
    // that let wall/corner contact torque spiral in Loom.
    body.motion.angular_velocity *= source_angular_damping(dt);

    let drive_torque = body
        .motion
        .drive
        .map(|drive| angular_drive_torque(drive, body.motion.pose, body.motion.angular_velocity))
        .unwrap_or(Vec3::ZERO);
    let torque = body.motion.torque + drive_torque;
    let angular_acceleration = body
        .mass
        .inverse_inertia_world(body.motion.pose.frame, torque);
    body.motion.angular_velocity += angular_acceleration * dt;

    clamp_motion(body);

    let angular_speed = body.motion.angular_velocity.length();
    if angular_speed > 1.0e-6 {
        let rotation = body.motion.pose.frame.to_quat();
        let delta = Quat::from_axis_angle(
            body.motion.angular_velocity / angular_speed,
            angular_speed * dt,
        );
        body.motion.pose.frame = prim_math::Frame::from_quat(delta * rotation);
    }

    body.motion.force = Vec3::ZERO;
    body.motion.torque = Vec3::ZERO;
}

/// Keep legacy places numerically bounded. Without a ceiling, a welded body
/// wedged between overlapping parts can feed contact and constraint impulses
/// into each other until the frame becomes NaN. These limits are stability
/// policy, not a new ontology: ordinary drives and contacts remain unchanged
/// below them.
pub(crate) fn clamp_motion(body: &mut Body) {
    const MAX_LINEAR_SPEED: f32 = 250.0;
    const MAX_ANGULAR_SPEED: f32 = 32.0;

    let linear = &mut body.motion.linear_velocity;
    if linear.is_finite() {
        let speed = linear.length();
        if speed > MAX_LINEAR_SPEED {
            *linear *= MAX_LINEAR_SPEED / speed;
        }
    } else {
        *linear = Vec3::ZERO;
    }

    let angular = &mut body.motion.angular_velocity;
    if angular.is_finite() {
        let speed = angular.length();
        if speed > MAX_ANGULAR_SPEED {
            *angular *= MAX_ANGULAR_SPEED / speed;
        }
    } else {
        *angular = Vec3::ZERO;
    }

    if !body.motion.pose.position.is_finite() {
        body.motion.pose.position = Vec3::ZERO;
    }
    if !body.motion.pose.frame.to_quat().is_finite() {
        body.motion.pose.frame = Frame::IDENTITY;
    }
    if !body.motion.force.is_finite() {
        body.motion.force = Vec3::ZERO;
    }
    if !body.motion.torque.is_finite() {
        body.motion.torque = Vec3::ZERO;
    }
}

fn linear_drive_force(drive: MotionDrive, pose: Pose, velocity: Vec3) -> Vec3 {
    let error = drive.target.position - pose.position;
    clamp_magnitude(
        error * drive.linear_stiffness - velocity * drive.linear_damping,
        drive.max_force,
    )
}

fn angular_drive_torque(drive: MotionDrive, pose: Pose, angular_velocity: Vec3) -> Vec3 {
    let error = angular_error(drive.target, pose);
    clamp_magnitude(
        error * drive.angular_stiffness - angular_velocity * drive.angular_damping,
        drive.max_torque,
    )
}

fn angular_error(target: Pose, current: Pose) -> Vec3 {
    let mut delta = target.frame.to_quat() * current.frame.to_quat().conjugate();
    if delta.w < 0.0 {
        delta = -delta;
    }
    let (axis, angle) = delta.to_axis_angle();
    axis * angle
}

fn clamp_magnitude(vector: Vec3, max_magnitude: f32) -> Vec3 {
    let magnitude = vector.length();
    let limit = max_magnitude.max(0.0);
    if magnitude > limit && magnitude > 0.0 {
        vector * (limit / magnitude)
    } else {
        vector
    }
}

/// Motion rule for one linear or angular degree of freedom.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum AxisConstraint {
    /// No positional restriction on this axis.
    Free,
    /// Hold the two endpoint frames together on this axis.
    Locked,
    /// Allow motion between the given minimum and maximum offsets.
    Limited { min: f32, max: f32 },
    /// Pull toward `rest` with a spring and damper.
    Spring {
        rest: f32,
        stiffness: f32,
        damping: f32,
    },
}

impl Default for AxisConstraint {
    fn default() -> Self {
        Self::Free
    }
}

/// Where a constraint drive's reaction impulse goes.
///
/// This is a generic solver policy, not a character class. A door motor can
/// push back on its frame; a joint animation usually should not spin the body
/// that holds the joint.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DriveReaction {
    /// Equal and opposite impulse on both endpoints. Default for ordinary
    /// mechanisms where the source frame should feel the motor's load.
    Balanced,
    /// The source endpoint is an inertial reference for this drive. Only the
    /// target endpoint receives the impulse, so a walking leg cannot slowly
    /// twist its own torso. Contacts on the target are still solved normally.
    SourceKinematic,
}

impl Default for DriveReaction {
    fn default() -> Self {
        Self::Balanced
    }
}

/// A force-limited velocity servo applied along one constraint axis.
///
/// `stiffness / damping` chooses how quickly the axis closes on `target`;
/// `max_force` caps the impulse acquired over one step. Drives are setpoints,
/// not raw forces re-applied by every solver iteration. `reaction` chooses
/// whether the source frame absorbs motor torque or stays kinematic.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AxisDrive {
    pub target: f32,
    pub stiffness: f32,
    pub damping: f32,
    pub max_force: f32,
    /// Ceiling on the closing speed chosen by the servo, in coordinate units
    /// per second. Force caps and hard body-speed clamps still apply after it.
    pub max_speed: f32,
    pub reaction: DriveReaction,
}

/// The six coordinate axes of a constraint's endpoint frames.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum ConstraintAxis {
    LinearX = 0,
    LinearY = 1,
    LinearZ = 2,
    AngularX = 3,
    AngularY = 4,
    AngularZ = 5,
}

/// A general six-degree-of-freedom relationship between two body endpoints.
///
/// `source_anchor` and `target_anchor` are local poses on the connected
/// objects. The axis rules are interpreted in the source anchor's frame.
/// Drives are independent of the constraint limits, so a free or limited axis
/// can be actively steered while the rest remain physically simulated.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Constraint {
    pub source_anchor: Pose,
    pub target_anchor: Pose,
    pub linear: [AxisConstraint; 3],
    pub angular: [AxisConstraint; 3],
    pub drives: [Option<AxisDrive>; 6],
}

impl Constraint {
    pub const fn free(source_anchor: Pose, target_anchor: Pose) -> Self {
        Self {
            source_anchor,
            target_anchor,
            linear: [AxisConstraint::Free; 3],
            angular: [AxisConstraint::Free; 3],
            drives: [None; 6],
        }
    }

    pub const fn fixed(source_anchor: Pose, target_anchor: Pose) -> Self {
        Self {
            source_anchor,
            target_anchor,
            linear: [AxisConstraint::Locked; 3],
            angular: [AxisConstraint::Locked; 3],
            drives: [None; 6],
        }
    }

    pub fn with_axis(mut self, axis: ConstraintAxis, rule: AxisConstraint) -> Self {
        match axis {
            ConstraintAxis::LinearX => self.linear[0] = rule,
            ConstraintAxis::LinearY => self.linear[1] = rule,
            ConstraintAxis::LinearZ => self.linear[2] = rule,
            ConstraintAxis::AngularX => self.angular[0] = rule,
            ConstraintAxis::AngularY => self.angular[1] = rule,
            ConstraintAxis::AngularZ => self.angular[2] = rule,
        }
        self
    }

    pub fn with_drive(mut self, axis: ConstraintAxis, drive: AxisDrive) -> Self {
        self.drives[axis as usize] = Some(drive);
        self
    }

    pub fn axis(&self, axis: ConstraintAxis) -> AxisConstraint {
        match axis {
            ConstraintAxis::LinearX => self.linear[0],
            ConstraintAxis::LinearY => self.linear[1],
            ConstraintAxis::LinearZ => self.linear[2],
            ConstraintAxis::AngularX => self.angular[0],
            ConstraintAxis::AngularY => self.angular[1],
            ConstraintAxis::AngularZ => self.angular[2],
        }
    }
}

impl Default for Constraint {
    fn default() -> Self {
        Self::free(Pose::IDENTITY, Pose::IDENTITY)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::constraints::ConstraintBinding;
    use prim_body::CollisionSettings;
    use prim_chunk::{BoxChunk, Chunk};

    fn box_body(size: Vec3, position: Vec3) -> Body {
        let mut body = Body::with_mass(Chunk::Box(BoxChunk::new(size)), 1.0).unwrap();
        body.motion.pose = Pose::from_quat(position, Quat::IDENTITY);
        body.collision = CollisionSettings { friction: 0.3, ..body.collision };
        body
    }

    #[test]
    fn box_contact_point_stays_in_the_shared_overlap() {
        let wall = box_body(Vec3::new(2.0, 85.2, 134.0), Vec3::new(149.0, 43.0, -81.0));
        let mut part = box_body(Vec3::new(2.0, 1.2, 6.0), Vec3::new(145.1, 45.4, -100.0));
        // Legacy CFrames often rotate the small part's long axis into world X.
        part.motion.pose.frame = prim_math::Frame {
            right: Vec3::Z,
            up: Vec3::Y,
            forward: Vec3::X,
        };

        let contact = contact_pair(&wall, &part, 0, 1).expect("boxes overlap");
        assert!(contact.point.y > 44.7 && contact.point.y < 46.1, "bad y: {:?}", contact.point);
        assert!(contact.point.z > -101.1 && contact.point.z < -98.9, "bad z: {:?}", contact.point);
    }

    #[test]
    fn welded_assembly_does_not_self_collide() {
        let mut bodies = vec![
            box_body(Vec3::splat(2.0), Vec3::ZERO),
            box_body(Vec3::splat(2.0), Vec3::new(1.0, 0.0, 0.0)),
        ];
        let weld = ConstraintBinding {
            body_a: 0,
            body_b: 1,
            constraint: Constraint::fixed(Pose::IDENTITY, Pose::IDENTITY),
        };
        let contacts = step_world(&mut bodies, &[weld], 1.0 / 60.0, Vec3::ZERO, 4);
        assert!(contacts.is_empty(), "welded parts generated self-contact");
    }

    #[test]
    fn driven_assembly_does_not_self_collide() {
        let mut bodies = vec![
            box_body(Vec3::splat(2.0), Vec3::ZERO),
            box_body(Vec3::splat(2.0), Vec3::new(1.0, 0.0, 0.0)),
        ];
        // A Motor6D-like hinge locks translation but permits one axis. It is
        // still one assembly, so overlapping members must not generate contacts.
        let mut constraint = Constraint::free(Pose::IDENTITY, Pose::IDENTITY);
        for axis in [ConstraintAxis::LinearX, ConstraintAxis::LinearY, ConstraintAxis::LinearZ,
                     ConstraintAxis::AngularY, ConstraintAxis::AngularZ] {
            constraint = constraint.with_axis(axis, AxisConstraint::Locked);
        }
        let hinge = ConstraintBinding { body_a: 0, body_b: 1, constraint };
        let contacts = step_world(&mut bodies, &[hinge], 1.0 / 60.0, Vec3::ZERO, 4);
        assert!(contacts.is_empty(), "hinged assembly generated self-contact");
    }

    #[test]
    fn joint_drive_reaction_can_leave_the_source_kinematic() {
        let drive = |reaction| AxisDrive {
            target: 0.5,
            stiffness: 12_000.0,
            damping: 200.0,
            max_force: 12_000.0,
            max_speed: 20.0,
            reaction,
        };
        let run = |reaction| {
            let mut bodies = vec![box_body(Vec3::splat(2.0), Vec3::ZERO), box_body(Vec3::splat(2.0), Vec3::ZERO)];
            let hinge = ConstraintBinding {
                body_a: 0,
                body_b: 1,
                constraint: Constraint::fixed(Pose::IDENTITY, Pose::IDENTITY)
                    .with_axis(ConstraintAxis::AngularX, AxisConstraint::Free)
                    .with_drive(ConstraintAxis::AngularX, drive(reaction)),
            };
            step_world(&mut bodies, &[hinge], 1.0 / 60.0, Vec3::ZERO, 4);
            bodies
        };

        let balanced = run(DriveReaction::Balanced);
        assert!(balanced[0].motion.angular_velocity.x < -0.01, "balanced motor should load its source");
        assert!(balanced[1].motion.angular_velocity.x > 0.01);

        let kinematic = run(DriveReaction::SourceKinematic);
        assert_eq!(kinematic[0].motion.angular_velocity, Vec3::ZERO, "animation motor twisted its parent");
        assert!(kinematic[1].motion.angular_velocity.x > 0.01, "source-kinematic motor did not move its target");
    }

    #[test]
    fn source_kinematic_hinge_keeps_an_offset_anchor_attached() {
        let mut bodies = vec![
            box_body(Vec3::splat(2.0), Vec3::ZERO),
            box_body(Vec3::splat(2.0), Vec3::new(0.0, -1.0, 0.0)),
        ];
        let source_anchor = Pose::IDENTITY;
        let target_anchor = Pose::from_quat(Vec3::new(0.0, 1.0, 0.0), Quat::IDENTITY);
        let hinge = ConstraintBinding {
            body_a: 0,
            body_b: 1,
            constraint: Constraint::fixed(source_anchor, target_anchor)
                .with_axis(ConstraintAxis::AngularX, AxisConstraint::Free)
                .with_drive(ConstraintAxis::AngularX, AxisDrive {
                    target: 1.0,
                    stiffness: 12_000.0,
                    damping: 200.0,
                    max_force: 12_000.0,
                    max_speed: 20.0,
                    reaction: DriveReaction::SourceKinematic,
                }),
        };
        for _ in 0..4 {
            step_world(&mut bodies, &[hinge], 1.0 / 60.0, Vec3::ZERO, 8);
        }
        assert_eq!(
            bodies[0].motion.linear_velocity,
            Vec3::ZERO,
            "locked axes of a source-kinematic motor pushed its mount"
        );
        assert_eq!(
            bodies[0].motion.angular_velocity,
            Vec3::ZERO,
            "locked axes of a source-kinematic motor twisted its mount"
        );
        let a = bodies[0].motion.pose.compose(source_anchor).position;
        let b = bodies[1].motion.pose.compose(target_anchor).position;
        // The velocity-level linear solve leaves a small first-order gap while
        // a fast new motor spins up; it must not open into a visible detaching
        // joint the way a pure couple did.
        assert!((a - b).length() < 0.1, "offset hinge opened to {:?} vs {:?}", a, b);
    }

    #[test]
    fn angular_damping_uses_the_source_rate_at_sixty_hz() {
        let factor = source_angular_damping(1.0 / 60.0);
        // 4560 kernel steps/s divided by 60 Loom steps/s is 76 source steps.
        assert!((factor - 0.9998_f32.powf(76.0)).abs() < 1.0e-6);
        assert!(factor > 0.98 && factor < 0.99, "unexpected damping: {factor}");
    }

    #[test]
    fn integrate_damps_angular_velocity_before_torque() {
        let mut body = box_body(Vec3::ONE, Vec3::ZERO);
        body.motion.angular_velocity = Vec3::new(4.0, 0.0, 0.0);
        let factor = source_angular_damping(1.0 / 60.0);
        integrate_body(&mut body, 1.0 / 60.0, Vec3::ZERO);
        assert!(
            (body.motion.angular_velocity.x - 4.0 * factor).abs() < 1.0e-4,
            "angular velocity should decay at the source rate: {:?}",
            body.motion.angular_velocity
        );
    }

    #[test]
    fn contact_friction_follows_the_legacy_source_rule() {
        assert_eq!(crate::contacts::source_friction(0.3, 0.5), 0.3);
        assert!((crate::contacts::source_friction(1.2, 0.5) - 0.7).abs() < 1.0e-6);
    }

    #[test]
    fn clamp_motion_bounds_extreme_velocity() {
        let mut body = box_body(Vec3::ONE, Vec3::ZERO);
        body.motion.angular_velocity = Vec3::splat(1.0e12);
        body.motion.linear_velocity = Vec3::splat(1.0e12);
        clamp_motion(&mut body);
        assert!(body.motion.angular_velocity.length() <= 32.0 + 1.0e-4);
        assert!(body.motion.linear_velocity.length() <= 250.0 + 1.0e-4);

        body.motion.angular_velocity = Vec3::NAN;
        clamp_motion(&mut body);
        assert_eq!(body.motion.angular_velocity, Vec3::ZERO);
    }

    fn still_pair() -> (Vec<Body>, Vec<ConstraintBinding>) {
        let bodies = vec![
            box_body(Vec3::splat(2.0), Vec3::ZERO),
            box_body(Vec3::splat(2.0), Vec3::ZERO),
        ];
        let weld = ConstraintBinding {
            body_a: 0,
            body_b: 1,
            constraint: Constraint::fixed(Pose::IDENTITY, Pose::IDENTITY),
        };
        (bodies, vec![weld])
    }

    #[test]
    fn scheduled_step_sleeps_still_bodies_and_skips_their_bindings() {
        let (mut bodies, constraints) = still_pair();
        let mut tracker = SleepTracker::with_thresholds(2, 0.01, 5);
        let (_, first) = step_world_scheduled(&mut bodies, &constraints, 1.0 / 60.0, Vec3::ZERO, 4, &mut tracker);
        assert_eq!(first.bindings_active, 1);
        assert_eq!(first.bindings_solved, 4);
        assert_eq!(first.bodies_integrated, 2);

        let mut last = first;
        for _ in 0..10 {
            last = step_world_scheduled(&mut bodies, &constraints, 1.0 / 60.0, Vec3::ZERO, 4, &mut tracker).1;
        }
        assert_eq!(last.bindings_total, 1);
        assert_eq!(last.bindings_active, 0);
        assert_eq!(last.bindings_solved, 0);
        assert_eq!(last.bodies_integrated, 0);
        assert_eq!(last.bodies_sleeping, 2);
    }

    #[test]
    fn constraint_drive_keeps_its_endpoints_awake() {
        let (mut bodies, constraints) = still_pair();
        let mut driven = constraints.clone();
        driven[0].constraint = Constraint::fixed(Pose::IDENTITY, Pose::IDENTITY)
            .with_axis(ConstraintAxis::AngularX, AxisConstraint::Free)
            .with_drive(ConstraintAxis::AngularX, AxisDrive {
                target: 0.5,
                stiffness: 12_000.0,
                damping: 200.0,
                max_force: 12_000.0,
                max_speed: 20.0,
                reaction: DriveReaction::Balanced,
            });
        let mut tracker = SleepTracker::new(2);
        let mut last = StepReport::default();
        for _ in 0..40 {
            last = step_world_scheduled(&mut bodies, &driven, 1.0 / 60.0, Vec3::ZERO, 4, &mut tracker).1;
        }
        assert_eq!(last.bodies_sleeping, 0);
        assert_eq!(last.bindings_active, 1);
        assert_eq!(last.bodies_integrated, 2);
    }

    #[test]
    fn contact_wakes_a_sleeping_body() {
        let mut bodies = vec![
            box_body(Vec3::splat(2.0), Vec3::ZERO),
            box_body(Vec3::splat(2.0), Vec3::new(4.0, 0.0, 0.0)),
        ];
        let mut tracker = SleepTracker::with_thresholds(2, 0.01, 5);
        for _ in 0..10 {
            step_world_scheduled(&mut bodies, &[], 1.0 / 60.0, Vec3::ZERO, 1, &mut tracker);
        }
        assert!(tracker.is_asleep(1));

        bodies[0].motion.linear_velocity = Vec3::X * 8.0;
        let mut woke = false;
        for _ in 0..30 {
            step_world_scheduled(&mut bodies, &[], 1.0 / 60.0, Vec3::ZERO, 1, &mut tracker);
            if !tracker.is_asleep(1) {
                woke = true;
                break;
            }
        }
        assert!(woke, "a moving body should wake a sleeping neighbour on contact");
    }

    #[test]
    fn scheduled_step_prunes_immovable_pairs() {
        let mut bodies = vec![Body::immovable(Chunk::Box(BoxChunk::cube(1.0))).unwrap()];
        bodies.push(Body::immovable(Chunk::Box(BoxChunk::cube(1.0))).unwrap());
        let weld = ConstraintBinding {
            body_a: 0,
            body_b: 1,
            constraint: Constraint::fixed(Pose::IDENTITY, Pose::IDENTITY),
        };
        let mut tracker = SleepTracker::new(2);
        let (_, report) = step_world_scheduled(&mut bodies, &[weld], 1.0 / 60.0, Vec3::ZERO, 4, &mut tracker);
        assert_eq!(report.bindings_total, 1);
        assert_eq!(report.bindings_active, 0);
        assert_eq!(report.bindings_solved, 0);
    }

    #[test]
    fn wake_all_restores_integration() {
        let (mut bodies, constraints) = still_pair();
        let mut tracker = SleepTracker::with_thresholds(2, 0.01, 5);
        for _ in 0..10 {
            step_world_scheduled(&mut bodies, &constraints, 1.0 / 60.0, Vec3::ZERO, 4, &mut tracker);
        }
        assert_eq!(tracker.sleeping_count(), 2);
        tracker.wake_all();
        let (_, report) = step_world_scheduled(&mut bodies, &constraints, 1.0 / 60.0, Vec3::ZERO, 4, &mut tracker);
        assert_eq!(report.bodies_integrated, 2);
        assert_eq!(report.bindings_solved, 4);
    }

    #[test]
    fn moving_constraint_partner_wakes_a_sleeping_body() {
        let (mut bodies, constraints) = still_pair();
        let mut hinged = constraints.clone();
        hinged[0].constraint = Constraint::fixed(
            Pose::IDENTITY,
            Pose::new(Vec3::new(-4.0, 0.0, 0.0), Frame::IDENTITY),
        )
        .with_axis(ConstraintAxis::LinearX, AxisConstraint::Free);

        let mut tracker = SleepTracker::with_thresholds(2, 0.01, 3);
        for _ in 0..10 {
            step_world_scheduled(&mut bodies, &[], 1.0 / 60.0, Vec3::ZERO, 1, &mut tracker);
        }
        assert_eq!(tracker.sleeping_count(), 2);

        bodies[0].motion.linear_velocity = Vec3::X * 4.0;
        let (_, report) =
            step_world_scheduled(&mut bodies, &hinged, 1.0 / 60.0, Vec3::ZERO, 1, &mut tracker);
        assert_eq!(
            report.bodies_sleeping, 0,
            "a solved binding can move a sleeping endpoint, so the whole graph must wake"
        );
    }
}

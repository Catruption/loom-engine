//! Reusable body attachment points.
//!
//! Anchors are local poses with open-ended labels. The same data can describe
//! a hand grip, hat fit, vehicle seat, wall latch, or tool mount. It carries no
//! assumption about a humanoid rig or a particular item class.

use prim_chunk::{AnalyticShape, Chunk};
use prim_math::{Pose, Vec3};
use std::collections::BTreeSet;

/// A physical capability carried by an entity. Immovable and driven bodies
/// use this same structure as freely simulated bodies.
#[derive(Clone, Debug, PartialEq)]
pub struct Body {
    pub shape: Chunk,
    pub mass: MassProperties,
    pub motion: MotionState,
    pub collision: CollisionSettings,
}

impl Body {
    pub fn with_mass(shape: Chunk, mass: f32) -> Result<Self, BodyConfigError> {
        let mass_properties = MassProperties::for_shape(&shape, mass)?;
        Ok(Self {
            shape,
            mass: mass_properties,
            motion: MotionState::default(),
            collision: CollisionSettings::default(),
        })
    }

    /// Make a body that has zero inverse mass and inertia. It can still carry
    /// a motion drive and interact with other bodies as a moving platform.
    pub fn immovable(shape: Chunk) -> Result<Self, BodyConfigError> {
        validate_shape(&shape)?;
        Ok(Self {
            shape,
            mass: MassProperties::ZERO_INVERSE,
            motion: MotionState::default(),
            collision: CollisionSettings::default(),
        })
    }

    pub fn apply_force(&mut self, force: Vec3) {
        self.motion.force += force;
    }

    pub fn apply_force_at_point(&mut self, force: Vec3, world_point: Vec3) {
        self.motion.force += force;
        let center = self.mass.world_center_of_mass(self.motion.pose);
        self.motion.torque += (world_point - center).cross(force);
    }

    pub fn apply_torque(&mut self, torque: Vec3) {
        self.motion.torque += torque;
    }

    pub fn apply_impulse(&mut self, impulse: Vec3) {
        self.motion.linear_velocity += impulse * self.mass.inverse_mass;
    }

    pub fn apply_impulse_at_point(&mut self, impulse: Vec3, world_point: Vec3) {
        let center = self.mass.world_center_of_mass(self.motion.pose);
        self.motion.linear_velocity += impulse * self.mass.inverse_mass;
        self.motion.angular_velocity += self
            .mass
            .inverse_inertia_world(self.motion.pose.frame, (world_point - center).cross(impulse));
    }

    /// Velocity at a world-space point, including angular motion. Contact
    /// systems can use this for moving and rotating platforms.
    pub fn velocity_at_point(&self, world_point: Vec3) -> Vec3 {
        let center = self.mass.world_center_of_mass(self.motion.pose);
        self.motion.linear_velocity + self.motion.angular_velocity.cross(world_point - center)
    }
}

/// Mass and diagonal local-space inertia. Zero inverse values make a body
/// immovable; no separate kinematic type is required.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MassProperties {
    pub mass: f32,
    pub inverse_mass: f32,
    pub center_of_mass: Vec3,
    pub inertia: Vec3,
    pub inverse_inertia: Vec3,
}

impl MassProperties {
    pub const ZERO_INVERSE: Self = Self {
        mass: 0.0,
        inverse_mass: 0.0,
        center_of_mass: Vec3::ZERO,
        inertia: Vec3::ZERO,
        inverse_inertia: Vec3::ZERO,
    };

    pub fn for_shape(shape: &Chunk, mass: f32) -> Result<Self, BodyConfigError> {
        if !mass.is_finite() || mass <= 0.0 {
            return Err(BodyConfigError::InvalidMass);
        }
        validate_shape(shape)?;

        let inertia = match shape.analytic_shape() {
            AnalyticShape::Box { half_extents: h } => {
                Vec3::new(
                    mass * (h.y * h.y + h.z * h.z) / 3.0,
                    mass * (h.x * h.x + h.z * h.z) / 3.0,
                    mass * (h.x * h.x + h.y * h.y) / 3.0,
                )
            }
            AnalyticShape::Sphere { radius } => {
                Vec3::splat(0.4 * mass * radius * radius)
            }
        };

        Ok(Self {
            mass,
            inverse_mass: 1.0 / mass,
            center_of_mass: Vec3::ZERO,
            inertia,
            inverse_inertia: Vec3::new(1.0 / inertia.x, 1.0 / inertia.y, 1.0 / inertia.z),
        })
    }

    pub fn world_center_of_mass(&self, pose: Pose) -> Vec3 {
        pose.transform_point(self.center_of_mass)
    }

    pub fn inverse_inertia_world(&self, frame: prim_math::Frame, torque: Vec3) -> Vec3 {
        let rotation = frame.to_quat();
        rotation * (self.inverse_inertia * (rotation.conjugate() * torque))
    }
}

fn positive_finite(value: f32) -> bool {
    value.is_finite() && value > 0.0
}

fn validate_shape(shape: &Chunk) -> Result<(), BodyConfigError> {
    let valid = match shape.analytic_shape() {
        AnalyticShape::Box { half_extents: h } => {
            positive_finite(h.x) && positive_finite(h.y) && positive_finite(h.z)
        }
        AnalyticShape::Sphere { radius } => positive_finite(radius),
    };
    if valid {
        Ok(())
    } else {
        Err(BodyConfigError::InvalidShape)
    }
}

/// Current physical state plus an optional pose drive. A body can have both
/// nonzero mass and a drive, allowing a controller to steer it while forces
/// and contacts still affect it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MotionState {
    pub pose: Pose,
    pub linear_velocity: Vec3,
    pub angular_velocity: Vec3,
    pub force: Vec3,
    pub torque: Vec3,
    pub drive: Option<MotionDrive>,
}

impl Default for MotionState {
    fn default() -> Self {
        Self {
            pose: Pose::IDENTITY,
            linear_velocity: Vec3::ZERO,
            angular_velocity: Vec3::ZERO,
            force: Vec3::ZERO,
            torque: Vec3::ZERO,
            drive: None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MotionDrive {
    pub target: Pose,
    pub linear_stiffness: f32,
    pub linear_damping: f32,
    pub max_force: f32,
    pub angular_stiffness: f32,
    pub angular_damping: f32,
    pub max_torque: f32,
}

/// Collision participation is independent from mass and motion. Friction is
/// authored contact data; zero friction keeps a driven assembly from sticking
/// to the floor while its joints are swinging. The default is source
/// `PartInstance::defaultFriction()` (0.3), not a generic neutral coefficient.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CollisionSettings {
    pub solve_contacts: bool,
    pub queryable: bool,
    pub report_overlaps: bool,
    pub friction: f32,
    /// Nonzero bodies in the same group never collide with each other. Connected
    /// rig blocks use this so joints do not fight self-contact.
    pub group: u32,
}

impl Default for CollisionSettings {
    fn default() -> Self {
        Self {
            solve_contacts: true,
            queryable: true,
            report_overlaps: false,
            friction: 0.3,
            group: 0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BodyConfigError {
    InvalidMass,
    InvalidShape,
}

impl std::fmt::Display for BodyConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidMass => write!(f, "body mass must be finite and greater than zero"),
            Self::InvalidShape => write!(f, "body shape dimensions must be finite and positive"),
        }
    }
}

impl std::error::Error for BodyConfigError {}

#[derive(Clone, Debug, PartialEq)]
pub struct Anchor {
    /// Stable name used by constraints and authored assets.
    pub id: String,
    /// Pose in the owning entity's local space.
    pub pose: Pose,
    /// Open-ended semantic labels such as `grip.hand` or `wear.head`.
    pub labels: BTreeSet<String>,
}

impl Anchor {
    pub fn new(id: impl Into<String>, pose: Pose) -> Self {
        Self {
            id: id.into(),
            pose,
            labels: BTreeSet::new(),
        }
    }

    pub fn with_label(mut self, label: impl Into<String>) -> Self {
        self.labels.insert(label.into());
        self
    }

    pub fn has_label(&self, label: &str) -> bool {
        self.labels.contains(label)
    }
}

/// Named local frames available for other entities or systems to connect to.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AnchorSet {
    anchors: Vec<Anchor>,
}

impl AnchorSet {
    pub fn new() -> Self {
        Self::default()
    }

    /// Insert an anchor, replacing an existing anchor with the same ID.
    pub fn insert(&mut self, anchor: Anchor) -> Option<Anchor> {
        if let Some(existing) = self.anchors.iter_mut().find(|item| item.id == anchor.id) {
            return Some(std::mem::replace(existing, anchor));
        }
        self.anchors.push(anchor);
        None
    }

    pub fn get(&self, id: &str) -> Option<&Anchor> {
        self.anchors.iter().find(|anchor| anchor.id == id)
    }

    pub fn get_mut(&mut self, id: &str) -> Option<&mut Anchor> {
        self.anchors.iter_mut().find(|anchor| anchor.id == id)
    }

    pub fn remove(&mut self, id: &str) -> Option<Anchor> {
        let index = self.anchors.iter().position(|anchor| anchor.id == id)?;
        Some(self.anchors.remove(index))
    }

    pub fn with_label<'a>(&'a self, label: &str) -> impl Iterator<Item = &'a Anchor> + 'a {
        let label = label.to_owned();
        self.anchors
            .iter()
            .filter(move |anchor| anchor.has_label(&label))
    }

    /// Find the labeled anchor nearest a world-space point.
    pub fn nearest_with_label(
        &self,
        label: &str,
        owner_world_pose: Pose,
        world_point: prim_math::Vec3,
    ) -> Option<&Anchor> {
        self.with_label(label).min_by(|a, b| {
            let a_position = owner_world_pose.compose(a.pose).position;
            let b_position = owner_world_pose.compose(b.pose).position;
            a_position
                .distance_squared(world_point)
                .total_cmp(&b_position.distance_squared(world_point))
        })
    }

    pub fn iter(&self) -> impl Iterator<Item = &Anchor> {
        self.anchors.iter()
    }

    pub fn len(&self) -> usize {
        self.anchors.len()
    }

    pub fn is_empty(&self) -> bool {
        self.anchors.is_empty()
    }
}

/// Compute the world pose that places `moving_anchor` onto `target_anchor`.
///
/// The moving entity keeps its identity and local anchors; only its world pose
/// changes. A caller can then create a `prim_core::RelationStore` entry with a
/// `prim_physics::Constraint` payload to keep the attachment active.
pub fn align_anchor(
    target_world_pose: Pose,
    target_anchor: &Anchor,
    moving_anchor: &Anchor,
) -> Pose {
    target_world_pose
        .compose(target_anchor.pose)
        .compose(moving_anchor.pose.inverse())
}

/// A generic reference to a frame.
///
/// This is the "attach to this" primitive: a consumer can point at a world pose
/// or at a named anchor/hardpoint on an owner. Bones/handles/hardpoints can all
/// be exposed as anchors; the resolver does not care what authored them.
#[derive(Clone, Debug, PartialEq)]
pub enum FrameRef {
    /// A world-space pose.
    World(Pose),
    /// A named local anchor on the owning frame.
    Anchor(String),
}

impl FrameRef {
    pub fn world(pose: Pose) -> Self {
        Self::World(pose)
    }

    pub fn anchor(id: impl Into<String>) -> Self {
        Self::Anchor(id.into())
    }

    /// Resolve to a world-space pose.
    ///
    /// `owner_world_pose` is the pose of the entity/member that owns `anchors`.
    /// For `World`, the owner pose is ignored.
    pub fn resolve(&self, owner_world_pose: Pose, anchors: &AnchorSet) -> Option<Pose> {
        match self {
            Self::World(pose) => Some(*pose),
            Self::Anchor(id) => anchors.get(id).map(|anchor| owner_world_pose.compose(anchor.pose)),
        }
    }
}

/// A frame reference plus a local offset.
///
/// `resolve` composes `base.compose(offset)`, so offset position/rotation are
/// applied in the resolved base frame. This covers "attach to this hardpoint,
/// but rotated/offset a bit" without special-casing any consumer.
#[derive(Clone, Debug, PartialEq)]
pub struct FrameBinding {
    pub source: FrameRef,
    pub offset: Pose,
}

impl FrameBinding {
    pub fn from_source(source: FrameRef) -> Self {
        Self {
            source,
            offset: Pose::IDENTITY,
        }
    }

    pub fn world(pose: Pose) -> Self {
        Self::from_source(FrameRef::World(pose))
    }

    pub fn anchor(id: impl Into<String>) -> Self {
        Self::from_source(FrameRef::Anchor(id.into()))
    }

    pub fn with_offset(mut self, offset: Pose) -> Self {
        self.offset = offset;
        self
    }

    pub fn resolve(&self, owner_world_pose: Pose, anchors: &AnchorSet) -> Option<Pose> {
        self.source
            .resolve(owner_world_pose, anchors)
            .map(|base| base.compose(self.offset))
    }
}

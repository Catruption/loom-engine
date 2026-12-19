//! DEPRECATED — LEGACY PLACE TEST FIXTURE ONLY.
//!
//! This crate is a fidelity fixture for classic Roblox R6, not a Prim character
//! design. Its part sizes, joint anchors, default palette, walk cadence, and
//! movement constants deliberately follow the old reference first. It is still
//! a compatibility boundary: no `Humanoid` class, special simulation category,
//! or privileged path through core. The replica is expressed as ordinary bodies,
//! relations, and clips so the imported place stays authoritative.
//!
//! Do not use this in game code. If you are building a character, compose your
//! own bodies, anchors, relations, and animation channels instead.

#![deprecated(note = "Legacy place test fixture only. Not an engine primitive.")]

use prim_anim::{
    blend_layers, AnimationClip, AnimationLayer, AnimTime, BlendMode, ChannelValue, Keyframe,
    TargetPath, Track,
};
use prim_body::{AnchorSet, Body};
pub mod file_mesh;
pub mod legacy_animation_data;

use prim_chunk::{BoxChunk, Chunk};
use prim_core::{ComponentStore, Entity, RelationId, Tick};
use prim_math::{Frame, Pose, Quat, Vec3};
use prim_physics::{AxisConstraint, AxisDrive, Constraint, ConstraintAxis, DriveReaction};
use prim_property::{
    apply_animation, AnimatedValue, ApplicationReport, PropertyBindings, PropertyError,
    PropertySink, PropertySources, PropertyWorld, ValueKey,
};
use prim_scene::{AnimatedRelations, JointKind, JointRelation, LoadedPart, LoadedScene};
use std::collections::{BTreeMap, HashMap};

pub use legacy_animation_data::{
    FALL_ANIMATION_ASSET_ID, JUMP_ANIMATION_ASSET_ID, WALK_ANIMATION_ASSET_ID,
};
use legacy_animation_data::{
    LegacyPoseFrame, FALL_POSES, JUMP_POSES, WALK_POSES,
};

/// One block of the legacy rig. Pure render/authored data; the body lives in
/// the scene's body array and the entity in its allocator.
#[derive(Clone, Debug, PartialEq)]
pub struct LegacyPart {
    pub name: &'static str,
    pub entity: Entity,
    pub body_index: usize,
    pub shape: Chunk,
    pub color: [u8; 3],
    /// Exact source mesh asset whose derived mesh replaces the box render view.
    /// Collision and authored shape stay unchanged; this is a replaceable view.
    pub source_mesh_asset: Option<u64>,
    /// Exact source decal texture applied to the derived mesh's baked UVs.
    pub source_texture_asset: Option<u64>,
    /// The hidden source root carries the assembly but has no rendered block.
    pub rendered: bool,
}

/// One attachment of the legacy rig. The relation is authoritative; the axis
/// drive inside it is what animation writes.
#[derive(Clone, Debug, PartialEq)]
pub struct LegacyJoint {
    pub name: &'static str,
    pub relation: RelationId,
    pub axis: ConstraintAxis,
    pub semantic: TargetPath,
}

/// One retained joint frame used to keep the source assembly coherent after a
/// generic solver step. This is fixture data, not a shared character category.
#[derive(Clone, Debug, PartialEq)]
pub struct LegacyAttachment {
    pub name: &'static str,
    pub source_body_index: usize,
    pub target_body_index: usize,
    pub constraint: Constraint,
}

/// A deprecated test humanoid, composed entirely from general primitives.
pub struct LegacyHumanoid {
    /// The six visible R6 blocks, in source palette order.
    pub parts: Vec<LegacyPart>,
    pub joints: Vec<LegacyJoint>,
    /// All six source joint frames in parent-first order, used to project the
    /// generic solver result back onto the authored assembly.
    pub attachments: Vec<LegacyAttachment>,
    /// Hidden `HumanoidRootPart`: the actuated assembly root.
    pub root_body_index: usize,
    /// Visible `Torso`: still a world collider, but not the controller root.
    pub torso_body_index: usize,
    bindings: PropertyBindings,
    sources: PropertySources,
    base: BTreeMap<TargetPath, ChannelValue>,
    clip: AnimationClip,
    /// Derived from exact KeyframeSequence assets 125750702 and 180436148.
    jump_clip: AnimationClip,
    fall_clip: AnimationClip,
    motion: LegacyMotion,
}

/// The exact walk KeyframeSequence 180426354 has 21 keys over 0.666667s. The
/// old 0.8s hand-authored sine was out of phase with the source gait, which made
/// the limbs swing as if the player were walking backward.
const WALK_PERIOD_MICROS: u64 = 666_667;
/// `App/util/LegacyContentTable.cpp:384` maps `rbxasset://fonts/head.mesh` to
/// this exact asset ID. `GeometryGenerator.cpp:251-269` selects that file for
/// `SpecialShape::HEAD_MESH`, which `character3.rbxm` uses for the R6 head.
pub const LEGACY_HEAD_MESH_ASSET_ID: u64 = 12221462;
/// `character3.rbxm:116-125` puts a `Decal` on the head's Front face using this
/// exact texture. `LegacyContentTable.cpp:275` maps the same
/// `rbxasset://textures/face.png` ref to asset 12222850. The head mesh bakes UVs
/// for this texture; no generated face art is used.
pub const LEGACY_FACE_TEXTURE_ASSET_ID: u64 = 12222850;
/// `character3.rbxm` stores BrickColor integers. `App/util/BrickColor.cpp`
/// resolves them to these exact 2016 RGB values; modern Roblox remapped the
/// same names to different RGB (for example bright blue is now 0/112/255).
const LEGACY_BRICK_BRIGHT_BLUE: u16 = 23;
const LEGACY_BRICK_BRIGHT_YELLOW: u16 = 24;
const LEGACY_BRICK_BRIGHT_YELLOWISH_GREEN: u16 = 119;

const fn legacy_brick_color(id: u16) -> [u8; 3] {
    match id {
        // BrickColor.cpp:124 `brick_23`, "Bright blue".
        LEGACY_BRICK_BRIGHT_BLUE => [13, 105, 172],
        // BrickColor.cpp:125 `brick_24`, "Bright yellow".
        LEGACY_BRICK_BRIGHT_YELLOW => [245, 205, 48],
        // BrickColor.cpp:161 `brick_119`, "Br. yellowish green".
        LEGACY_BRICK_BRIGHT_YELLOWISH_GREEN => [164, 189, 71],
        _ => panic!("unsupported legacy BrickColor"),
    }
}

const LEGACY_TORSO_COLOR: [u8; 3] = legacy_brick_color(LEGACY_BRICK_BRIGHT_BLUE);
const LEGACY_HEAD_COLOR: [u8; 3] = legacy_brick_color(LEGACY_BRICK_BRIGHT_YELLOW);
const LEGACY_ARM_COLOR: [u8; 3] = legacy_brick_color(LEGACY_BRICK_BRIGHT_YELLOW);
const LEGACY_LEG_COLOR: [u8; 3] = legacy_brick_color(LEGACY_BRICK_BRIGHT_YELLOWISH_GREEN);

/// Source `character3.rbxm`: root mass-inertia is 0.1 but the root body owns the
/// branch mass. This solver has no branch-mass aggregation, so the root carries
/// the summed source volume masses plus that small nonzero root mass.
const ROOT_BRANCH_MASS: f32 = 0.1 + 4.0 + 2.0 + 2.0 + 2.0 + 2.0 + 2.0;
/// Source `HumanoidState::findFloor`: one stud plus leg-height hysteresis.
const FLOOR_RAY_MAX_DISTANCE: f32 = 4.0;
/// `findFloor()` casts from `0.4 * torso.Size`, which is 0.8 for R6's 2-stud torso.
const FLOOR_RAY_TORSO_DROP: f32 = 0.8;
/// R6 `LeftLeg.Size.Y` / `RightLeg.Size.Y` from `character3.rbxm`.
const FLOOR_RAY_LEG_HEIGHT: f32 = 2.0;
/// Source `RunningBase`: ray floor + half torso height + leg height.
const DESIRED_FLOOR_ALTITUDE: f32 = 3.0;
/// `RunningBase` uses 30000/1100 in the legacy ~1000 Hz kernel. Driving the
/// explicit 60 Hz integrator with those gains (even after the PGS factor below)
/// is unstable, so this is the step-rate remap that preserves the source
/// controller shape without rebounding. The original 2500/100 remap was too
/// weak to stop a real jump arrival before the next physics step.
const ALTITUDE_P: f32 = 4_000.0;
const ALTITUDE_D: f32 = 300.0;
/// 60 Hz remap of the source PGS gain (`runningKMovePForPGS() == 150.0`) from
/// the legacy ~240 Hz solver step. Keeping the source gain at 60 Hz made the
/// capped servo overshoot every step and oscillate around a nonzero velocity.
const MOVE_P: f32 = 40.0;
/// Source `HumanoidState::maxLinearGroundMoveForce()` is named like a force
/// but is applied to `deltaAccel` in `RunningBase::onComputeForceImpl()`.
/// Remapped to the harness step so one step cannot reverse the full velocity.
const MAX_GROUND_MOVE_ACCEL: f32 = 120.0;
/// Source `Humanoid::autoTurnSpeed()`: angular velocity setpoint per radian of
/// heading error, before the bounded torque servo in `RunningBase`.
const AUTO_TURN_SPEED: f32 = 8.0;
/// 60 Hz remap of the source turn proportional gain (7500 at ~1000 Hz).
const TURN_P: f32 = 30.0;
const MAX_TURN_TORQUE: f32 = 2_000.0;
/// 60 Hz remap of `Jumping::kJumpP() == 500` at the legacy PGS step. The source
/// applies this acceleration at the branch center of mass until the branch
/// reaches `JumpPower`; at the source step the target is reached in one or two
/// steps, so the remap must preserve that acquisition time rather than the raw
/// gain. A 30-unit remap only added ~13 studs/s per step and let the floor ray
/// expire before the target was reached, which made the jump feel clipped.
const JUMP_P: f32 = 125.0;
/// `Jumping.cpp:15,84`: legacy PGS applies 520/1000 of the jump force while a
/// floor is found. Away from the floor, `Jumping.cpp:99` applies only 0.1.
const PGS_JUMP_FLOOR_FACTOR: f32 = 0.52;
const PGS_JUMP_AIR_FACTOR: f32 = 0.1;
/// `Running.cpp:54-57` gives Landed a softer servo than Running. The source
/// 0.05s timer is ~50 legacy steps but only 3 steps at 60 Hz, so its damping is
/// remapped to retain the same braking across the landing window. This is
/// state-specific source timing, not generic bounce damping.
const LANDED_ALTITUDE_P: f32 = 7_500.0;
const LANDED_ALTITUDE_D: f32 = 200.0;
/// `RunningBase.cpp:158-174` with `PGSFixGroundSinking`: the PGS branch force
/// targets only 20% of `yAccelDesired`. Applying 100% at a 60 Hz step launched
/// the branch upward after every landing.
const PGS_GROUND_ACCEL_FACTOR: f32 = 0.2;
/// `App/humanoid/Jumping.cpp:39`: the source Jumping state timer.
const JUMP_STATE_SECONDS: f32 = 0.5;
/// `App/humanoid/Running.cpp:57`: time spent in Landed after reaching a floor.
const LANDED_SECONDS: f32 = 0.05;
/// `humanoidAnimateLocalKeyframe2.rbxm:174-179`: Lua keeps playing the jump
/// animation for 0.3s before switching to fall, with a 0.3s fall transition.
const JUMP_ANIM_SECONDS: f32 = 0.3;
const JUMP_TRANSITION_SECONDS: f32 = 0.1;
const FALL_TRANSITION_SECONDS: f32 = 0.3;

/// The deprecated fixture's source-shaped locomotion state. It exists only to
/// decide which authored clip and which already-generic servo the rig uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LegacyMotionState {
    Running,
    Jumping,
    FreeFall,
    Landed,
}

impl LegacyMotionState {
    /// `RunningBase` owns the altitude setpoint in Running and Landed. Jumping
    /// and Freefall never call it; applying it while airborne was the source of
    /// the landing rebound.
    fn uses_ground_servo(self) -> bool {
        matches!(self, Self::Running | Self::Landed)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LegacyAnimationKind {
    Walk,
    Jump,
    Fall,
}

/// The exact source clips represented by the deprecated R6 fixture.
///
/// This is a viewer-facing projection of the fixture's private motion table. It
/// does not add a character system: it only names the three derived
/// `KeyframeSequence` assets and lets a definition viewer select and scrub
/// them through the same property pipeline play-classic already uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LegacyAnimation {
    Walk,
    Jump,
    Fall,
}

impl LegacyAnimation {
    /// All represented clips, in source order. There is no fourth hidden clip;
    /// rest is the walk channel at zero weight, not an invented asset.
    pub const ALL: [Self; 3] = [Self::Walk, Self::Jump, Self::Fall];

    pub fn asset_id(self) -> u64 {
        match self {
            Self::Walk => WALK_ANIMATION_ASSET_ID,
            Self::Jump => JUMP_ANIMATION_ASSET_ID,
            Self::Fall => FALL_ANIMATION_ASSET_ID,
        }
    }

    /// Duration of the exact derived pose table, in simulation microseconds.
    pub fn duration_micros(self) -> u64 {
        let frames = match self {
            Self::Walk => WALK_POSES,
            Self::Jump => JUMP_POSES,
            Self::Fall => FALL_POSES,
        };
        frames.last().map(|frame| frame.time_micros).unwrap_or(0)
    }

    fn kind(self) -> LegacyAnimationKind {
        match self {
            Self::Walk => LegacyAnimationKind::Walk,
            Self::Jump => LegacyAnimationKind::Jump,
            Self::Fall => LegacyAnimationKind::Fall,
        }
    }
}

/// Source-timed state for the deprecated R6 fixture. No game code reads this;
/// it only records which exact animation asset and generic servo are active.
#[derive(Clone, Debug, PartialEq)]
struct LegacyMotion {
    state: LegacyMotionState,
    state_time: f32,
    animation: LegacyAnimationKind,
    animation_time: u64,
    transition_left: f32,
    transition_total: f32,
    /// `AnimationTrackState::stop(fadeTime)` keeps the outgoing track's clock
    /// advancing while its weight fades out. Cross-fades therefore sample both
    /// clips instead of snapping through the rest pose.
    previous_animation: Option<LegacyAnimationKind>,
    previous_animation_time: u64,
    /// Viewer-only sampling mode. When true, Walk reads `animation_time`
    /// directly instead of deriving a phase from the simulation tick. This is
    /// never set by the source state table.
    preview: bool,
    /// `HumanoidState::preStepFloor()` keeps the previous floor part as
    /// hysteresis for the next ray cast.
    had_floor: bool,
}

impl Default for LegacyMotion {
    fn default() -> Self {
        Self {
            state: LegacyMotionState::Running,
            state_time: 0.0,
            animation: LegacyAnimationKind::Walk,
            animation_time: 0,
            transition_left: 0.0,
            transition_total: 0.0,
            previous_animation: None,
            previous_animation_time: 0,
            preview: false,
            had_floor: false,
        }
    }
}

impl LegacyMotion {
    fn set_animation(&mut self, animation: LegacyAnimationKind, transition: f32) {
        if self.animation == animation {
            return;
        }
        self.previous_animation = Some(self.animation);
        self.previous_animation_time = self.animation_time;
        self.animation = animation;
        self.animation_time = 0;
        self.transition_left = transition;
        self.transition_total = transition;
    }
}

fn wrap_angle(angle: f32) -> f32 {
    let full_turn = 2.0 * std::f32::consts::PI;
    (angle + std::f32::consts::PI).rem_euclid(full_turn) - std::f32::consts::PI
}

/// `App/include/util/Math.h:313`: `getHeading(look) == atan2(-look.x, -look.z)`.
/// Heading 0 is north/-Z and +pi/2 is west/-X. Using the opposite sign here
/// turns Roblox's bounded autorotate servo into positive feedback.
fn source_heading(vector: Vec3) -> f32 {
    (-vector.x).atan2(-vector.z)
}

fn rest_drive() -> AxisDrive {
    // The exact R6 walk asset uses near-radian paces with 1+ rad limb angles.
    // The old gentle sine could be followed with 400 units of motor authority;
    // the source pose needs enough torque to close the joint in one 60 Hz step
    // without pulling the authored anchors apart.
    //
    // Motor6D-style joint animation sets a local frame on a child. It does not
    // push its parent around: locomotion owns the assembly's orientation. Using
    // a balanced reaction here made asymmetric left/right keyframes slowly
    // twist the root. The child is still a normal colliding body; contacts on
    // it are solved after the motor impulse.
    AxisDrive {
        target: 0.0,
        stiffness: 12_000.0,
        damping: 200.0,
        max_force: 12_000.0,
        max_speed: 20.0,
        reaction: DriveReaction::SourceKinematic,
    }
}

fn pose_base() -> BTreeMap<TargetPath, ChannelValue> {
    [
        "legacy.walk.left_hip",
        "legacy.walk.right_hip",
        "legacy.walk.left_shoulder",
        "legacy.walk.right_shoulder",
    ]
    .into_iter()
    .map(|name| {
        (
            TargetPath::new(name).expect("legacy walk path is non-empty"),
            ChannelValue::Scalar(0.0),
        )
    })
    .collect()
}

/// Convert a derived exact-asset pose table into the same anonymous property
/// tracks the walk clip uses. The clip stores angles, not bone identities.
fn pose_clip(frames: &[LegacyPoseFrame]) -> AnimationClip {
    let channels: [(&str, fn(&LegacyPoseFrame) -> f32); 4] = [
        ("legacy.walk.left_shoulder", |frame| frame.left_shoulder_x),
        ("legacy.walk.right_shoulder", |frame| frame.right_shoulder_x),
        ("legacy.walk.left_hip", |frame| frame.left_hip_x),
        ("legacy.walk.right_hip", |frame| frame.right_hip_x),
    ];
    let mut tracks = Vec::with_capacity(channels.len());
    for (name, value) in channels {
        let path = TargetPath::new(name).expect("legacy pose path is non-empty");
        let keys = frames
            .iter()
            .map(|frame| Keyframe::new(AnimTime(frame.time_micros), ChannelValue::Scalar(value(frame))))
            .collect();
        tracks.push(Track::new(path.clone(), keys).expect("legacy pose keys are ordered"));
    }
    AnimationClip::new(tracks).expect("legacy pose tracks are valid")
}

impl LegacyHumanoid {
    /// Add a legacy rig to a loaded scene. Sources stay untouched: this appends
    /// bodies, parts, and relations to the live stores, so the imported place
    /// remains intact and the rig can be removed without editing it.
    pub fn spawn(scene: &mut LoadedScene, at: Pose) -> Self {
        // Source `character3.rbxm` has a hidden, non-colliding
        // `HumanoidRootPart` at the visible torso's center. In Roblox it is the
        // assembly root the Humanoid actuates; the visible torso, head, and
        // appendages are Motor6D children of that branch.
        let root_entity = scene.entities.spawn();
        let root_shape = Chunk::Box(BoxChunk::new(Vec3::new(2.0, 2.0, 1.0)));
        let mut root_body = Body::with_mass(root_shape.clone(), ROOT_BRANCH_MASS)
            .expect("legacy rig root is valid");
        root_body.motion.pose = at;
        // Source `character3.rbxm`: the root is non-colliding and invisible.
        root_body.collision.solve_contacts = false;
        root_body.collision.queryable = false;
        let root_body_index = scene.bodies.len();
        scene.bodies.push(root_body);
        scene.parts.push(LoadedPart {
            entity: root_entity,
            path: vec!["LegacyHumanoid".into(), "HumanoidRootPart".into()],
            referent: String::new(),
            name: "HumanoidRootPart".into(),
            body_index: root_body_index,
            anchored: false,
            simulated: true,
            surfaces: [0; 6],
            anchors: AnchorSet::new(),
        });

        let mut shape = |size: Vec3,
                         name: &'static str,
                         color: [u8; 3],
                         offset: Vec3,
                         mass: f32,
                         world_collider: bool,
                         source_mesh_asset: Option<u64>,
                         source_texture_asset: Option<u64>| {
            let chunk = Chunk::Box(BoxChunk::new(size));
            let entity = scene.entities.spawn();
            let mut body = Body::with_mass(chunk.clone(), mass).expect("legacy rig shapes are valid");
            body.motion.pose = at.compose(Pose::from_quat(offset, Quat::IDENTITY));
            body.collision.solve_contacts = world_collider;
            let body_index = scene.bodies.len();
            scene.bodies.push(body);
            scene.parts.push(LoadedPart {
                entity,
                path: vec!["LegacyHumanoid".into(), name.into()],
                referent: String::new(),
                name: name.into(),
                body_index,
                anchored: false,
                simulated: true,
                surfaces: [0; 6],
                anchors: AnchorSet::new(),
            });
            (LegacyPart { name, entity, body_index, shape: chunk, color, source_mesh_asset, source_texture_asset, rendered: true }, entity)
        };

        // Source volume masses and collision flags: head/torso collide; arms
        // and legs do not. RunningBase also keeps arms and legs non-colliding.
        // `character3.rbxm` places arm centers level with the torso center;
        // the old fixture hung them half a stud lower. The source joint frames
        // below now produce these exact offsets instead of approximating them.
        let (torso, torso_entity) = shape(Vec3::new(2.0, 2.0, 1.0), "Torso", LEGACY_TORSO_COLOR, Vec3::ZERO, 4.0, true, None, None);
        let (head, head_entity) = shape(
            Vec3::new(2.0, 1.0, 1.0),
            "Head",
            LEGACY_HEAD_COLOR,
            Vec3::new(0.0, 1.5, 0.0),
            2.0,
            true,
            Some(LEGACY_HEAD_MESH_ASSET_ID),
            Some(LEGACY_FACE_TEXTURE_ASSET_ID),
        );
        let (arm_l, arm_l_entity) = shape(
            Vec3::new(1.0, 2.0, 1.0),
            "LeftArm",
            LEGACY_ARM_COLOR,
            Vec3::new(-1.5, 0.0, 0.0),
            2.0,
            false,
            None,
            None,
        );
        let (arm_r, arm_r_entity) = shape(
            Vec3::new(1.0, 2.0, 1.0),
            "RightArm",
            LEGACY_ARM_COLOR,
            Vec3::new(1.5, 0.0, 0.0),
            2.0,
            false,
            None,
            None,
        );
        let (leg_l, leg_l_entity) = shape(
            Vec3::new(1.0, 2.0, 1.0),
            "LeftLeg",
            LEGACY_LEG_COLOR,
            Vec3::new(-0.5, -2.0, 0.0),
            2.0,
            false,
            None,
            None,
        );
        let (leg_r, leg_r_entity) = shape(
            Vec3::new(1.0, 2.0, 1.0),
            "RightLeg",
            LEGACY_LEG_COLOR,
            Vec3::new(0.5, -2.0, 0.0),
            2.0,
            false,
            None,
            None,
        );
        let torso_body_index = torso.body_index;
        let parts = vec![torso, head, arm_l, arm_r, leg_l, leg_r];

        let add_joint = |scene: &mut LoadedScene,
                         source: Entity,
                         target: Entity,
                         source_anchor: Pose,
                         target_anchor: Pose,
                         driven: Option<ConstraintAxis>| {
            let constraint = if let Some(axis) = driven {
                let mut constraint = Constraint::free(source_anchor, target_anchor);
                for axis in [
                    ConstraintAxis::LinearX,
                    ConstraintAxis::LinearY,
                    ConstraintAxis::LinearZ,
                    ConstraintAxis::AngularY,
                    ConstraintAxis::AngularZ,
                ] {
                    constraint = constraint.with_axis(axis, AxisConstraint::Locked);
                }
                constraint.with_axis(axis, AxisConstraint::Free).with_drive(axis, rest_drive())
            } else {
                Constraint::fixed(source_anchor, target_anchor)
            };
            scene.relations.insert(
                source,
                target,
                JointRelation {
                    path: vec!["LegacyHumanoid".into(), "LegacyJoint".into()],
                    source_class: "LegacyHumanoidJoint (deprecated test fixture)".into(),
                    kind: if driven.is_some() { JointKind::Motor } else { JointKind::Weld },
                    source_anchor,
                    target_anchor,
                    constraint,
                    enabled: true,
                },
            )
        };

        // Robotlox R6 hierarchy: RootJoint under the hidden root, then neck,
        // shoulders, and hips under the visible torso.
        let root_joint = add_joint(scene, root_entity, torso_entity, Pose::IDENTITY, Pose::IDENTITY, None);
        let neck_joint = add_joint(scene, torso_entity, head_entity, Pose::from_quat(Vec3::new(0.0, 1.0, 0.0), Quat::IDENTITY), Pose::from_quat(Vec3::new(0.0, -0.5, 0.0), Quat::IDENTITY), None);
        // Humanoid.cpp:78-91,876-917. Hips anchor at the torso's lower sides;
        // shoulders anchor half a stud below each top edge. These frames place
        // arm centers level with the torso, as the source template does.
        let left_hip = add_joint(scene, torso_entity, leg_l_entity, Pose::from_quat(Vec3::new(-1.0, -1.0, 0.0), Quat::IDENTITY), Pose::from_quat(Vec3::new(-0.5, 1.0, 0.0), Quat::IDENTITY), Some(ConstraintAxis::AngularX));
        let right_hip = add_joint(scene, torso_entity, leg_r_entity, Pose::from_quat(Vec3::new(1.0, -1.0, 0.0), Quat::IDENTITY), Pose::from_quat(Vec3::new(0.5, 1.0, 0.0), Quat::IDENTITY), Some(ConstraintAxis::AngularX));
        let left_shoulder = add_joint(scene, torso_entity, arm_l_entity, Pose::from_quat(Vec3::new(-1.0, 0.5, 0.0), Quat::IDENTITY), Pose::from_quat(Vec3::new(0.5, 0.5, 0.0), Quat::IDENTITY), Some(ConstraintAxis::AngularX));
        let right_shoulder = add_joint(scene, torso_entity, arm_r_entity, Pose::from_quat(Vec3::new(1.0, 0.5, 0.0), Quat::IDENTITY), Pose::from_quat(Vec3::new(-0.5, 0.5, 0.0), Quat::IDENTITY), Some(ConstraintAxis::AngularX));

        let body_index_for = |entity| {
            if entity == root_entity { root_body_index }
            else { scene.parts.iter().find(|part| part.entity == entity).unwrap().body_index }
        };
        let attachment = |name: &'static str, relation: RelationId, source: Entity, target: Entity| {
            LegacyAttachment {
                name,
                source_body_index: body_index_for(source),
                target_body_index: body_index_for(target),
                constraint: scene.relations.get(relation).unwrap().data.constraint,
            }
        };
        let attachments = vec![
            attachment("RootJoint", root_joint, root_entity, torso_entity),
            attachment("Neck", neck_joint, torso_entity, head_entity),
            attachment("LeftHip", left_hip, torso_entity, leg_l_entity),
            attachment("RightHip", right_hip, torso_entity, leg_r_entity),
            attachment("LeftShoulder", left_shoulder, torso_entity, arm_l_entity),
            attachment("RightShoulder", right_shoulder, torso_entity, arm_r_entity),
        ];

        let specs = [
            ("LeftLeg", "legacy.walk.left_hip", left_hip),
            ("RightLeg", "legacy.walk.right_hip", right_hip),
            ("LeftArm", "legacy.walk.left_shoulder", left_shoulder),
            ("RightArm", "legacy.walk.right_shoulder", right_shoulder),
        ];
        let mut joints = Vec::with_capacity(4);
        let mut bindings = PropertyBindings::new();
        let mut sources = PropertySources::new();
        for (name, semantic, relation) in specs {
            let semantic = TargetPath::new(semantic).expect("legacy walk path is non-empty");
            let drive = rest_drive();
            sources.set_axis(relation, ConstraintAxis::AngularX, drive);
            bindings.bind(
                semantic.clone(),
                torso_entity,
                PropertySink::axis_drive(relation, ConstraintAxis::AngularX),
            );
            joints.push(LegacyJoint { name, relation, axis: ConstraintAxis::AngularX, semantic });
        }

        let base = pose_base();
        Self {
            parts,
            joints,
            attachments,
            root_body_index,
            torso_body_index,
            bindings,
            sources,
            base,
            clip: pose_clip(WALK_POSES),
            jump_clip: pose_clip(JUMP_POSES),
            fall_clip: pose_clip(FALL_POSES),
            motion: LegacyMotion::default(),
        }
    }

    /// Every body index the rig occupies, including the hidden root.
    pub fn body_indices(&self) -> impl Iterator<Item = usize> + '_ {
        std::iter::once(self.root_body_index).chain(self.parts.iter().map(|part| part.body_index))
    }

    /// Give the whole welded branch one vertical velocity. The source Humanoid
    /// acts on the assembly, not on the hidden root alone; setting only the root
    /// leaves most of the branch mass behind and the constraint solver cancels
    /// most of the jump.
    pub fn set_branch_vertical_velocity(&self, bodies: &mut [Body], velocity_y: f32) {
        for index in self.body_indices() {
            bodies[index].motion.linear_velocity.y = velocity_y;
        }
    }

    /// Project the generic solver result back onto the retained source joint
    /// frames. Positions, locked rotations, and locked angular rates are
    /// restored exactly; the free hinge axis keeps its animated angle and rate.
    /// This is a fixture-local derived view: shared physics stays
    /// relation-driven and knows no character kind.
    pub fn stabilize_assembly(&self, bodies: &mut [Body]) {
        // Source `character3.rbxm`: the visible torso is solid, the hidden
        // HumanoidRootPart is not, but they are one Roblox assembly. The generic
        // solver positionally corrects only the colliding body, so fold the
        // RootJoint's contact *position* back into the root before projecting
        // the rest of the branch. Without this the torso is pushed out of a
        // wall, then immediately snapped back into it on the next line.
        // Rotation and velocity stay with the root: copying the torso's solved
        // angular state here made contact torques spin the whole assembly.
        if let Some(weld) = self.attachments.iter().find(|attachment| attachment.name == "RootJoint") {
            let source = weld.source_body_index;
            let target = weld.target_body_index;
            if source < bodies.len() && target < bodies.len() && source != target {
                let corrected_position = bodies[target]
                    .motion
                    .pose
                    .compose(weld.constraint.target_anchor)
                    .compose(weld.constraint.source_anchor.inverse())
                    .position;
                bodies[source].motion.pose.position = corrected_position;

                // A contact on the visible torso changes the *whole* Roblox
                // assembly's horizontal velocity; the generic solver only
                // changes the colliding body's. Copy the torso's solved XZ
                // velocity back to the hidden root so a wall actually stops the
                // character instead of leaving the root driving back into it.
                // Do not fold limb velocities into this: internal animation
                // motion must not translate the assembly.
                // Y stays with the source ground servo: copying a wall-top
                // contact's upward impulse into the root was the "shoot up"
                // bug, and copying contact spin was the floppy-spin bug.
                let torso_velocity = bodies[target].motion.linear_velocity;
                bodies[source].motion.linear_velocity.x = torso_velocity.x;
                bodies[source].motion.linear_velocity.z = torso_velocity.z;
            }
        }

        for attachment in &self.attachments {
            let source_index = attachment.source_body_index;
            let target_index = attachment.target_body_index;
            if source_index >= bodies.len() || target_index >= bodies.len() || source_index == target_index {
                continue;
            }

            let source_pose = bodies[source_index].motion.pose;
            let source_anchor = source_pose.compose(attachment.constraint.source_anchor);
            let source_quat = source_anchor.frame.to_quat();
            let target_anchor = attachment.constraint.target_anchor;
            let target_anchor_quat = target_anchor.frame.to_quat();
            let current_anchor_quat = bodies[target_index]
                .motion
                .pose
                .compose(target_anchor)
                .frame
                .to_quat();

            let relative = source_quat.conjugate() * current_anchor_quat;
            let (axis, angle) = relative.to_axis_angle();
            let mut local_rotation_error = axis * angle;
            for (index, rule) in attachment.constraint.angular.iter().enumerate() {
                if matches!(rule, AxisConstraint::Locked) {
                    local_rotation_error[index] = 0.0;
                }
            }
            let corrected = if local_rotation_error.length_squared() > 1.0e-12 {
                Quat::from_axis_angle(local_rotation_error.normalize(), local_rotation_error.length())
            } else {
                Quat::IDENTITY
            };
            let target_body_quat = source_quat * corrected * target_anchor_quat.conjugate();
            let target_position = source_anchor.position - target_body_quat * target_anchor.position;

            let source_anchor_velocity = bodies[source_index].velocity_at_point(source_anchor.position);
            let source_angular = bodies[source_index].motion.angular_velocity;
            let target_angular = bodies[target_index].motion.angular_velocity;
            let relative_angular = target_angular - source_angular;
            let mut aligned_angular = source_angular;
            for (axis_index, rule) in attachment.constraint.angular.iter().enumerate() {
                if matches!(rule, AxisConstraint::Free) {
                    let world_axis = source_quat
                        * match axis_index {
                            0 => Vec3::X,
                            1 => Vec3::Y,
                            _ => Vec3::Z,
                        };
                    aligned_angular += world_axis * relative_angular.dot(world_axis);
                }
            }

            let new_pose = Pose::new(target_position, Frame::from_quat(target_body_quat));
            let target_center = bodies[target_index].mass.world_center_of_mass(new_pose);
            let aligned_linear = source_anchor_velocity
                - aligned_angular.cross(source_anchor.position - target_center);

            let body = &mut bodies[target_index];
            body.motion.pose = new_pose;
            body.motion.linear_velocity = aligned_linear;
            body.motion.angular_velocity = aligned_angular;
        }
    }

    /// Diagnostic view of the source altitude setpoint. The floor ray result
    /// plus this value is the target root height; the visible feet are authored
    /// three studs below the root at rest.
    pub fn desired_floor_altitude(&self) -> f32 {
        DESIRED_FLOOR_ALTITUDE
    }

    pub fn floor_ray_max_distance(&self) -> f32 {
        FLOOR_RAY_MAX_DISTANCE
    }

    /// `HumanoidState::findFloor()` starts from one stud plus leg-height
    /// hysteresis. A previous floor uses 1.5 leg-heights; otherwise 1.1. Past
    /// 100 studs/s, the extra hysteresis grows by one leg-height per 100
    /// studs/s, which is what lets the source ground servo catch a fast landing
    /// before the torso reaches the floor.
    fn floor_ray_max_distance_for(&self, bodies: &[Body]) -> f32 {
        let mut hysteresis = if self.motion.had_floor { 1.5 } else { 1.1 };
        let vertical_speed = bodies[self.torso_body_index].motion.linear_velocity.y.abs();
        if vertical_speed > 100.0 {
            hysteresis += vertical_speed / 100.0;
        }
        1.0 + hysteresis * FLOOR_RAY_LEG_HEIGHT
    }

    /// Find the floor with the source Humanoid's ray family: downward from the
    /// torso's lower face, ignoring non-colliding bodies and the character
    /// assembly. The origin drop and velocity hysteresis are both source data,
    /// not landing-tuned magic numbers.
    pub fn floor_ray(&self, bodies: &[Body]) -> Option<prim_physics::RayHit> {
        let torso = &bodies[self.torso_body_index].motion;
        let origin = torso.pose.transform_point(Vec3::new(0.0, -FLOOR_RAY_TORSO_DROP, 0.0));
        let ray = prim_physics::Ray::new(origin, Vec3::NEG_Y)?;
        let max_distance = self.floor_ray_max_distance_for(bodies);
        let own = self.body_indices().collect::<std::collections::BTreeSet<_>>();
        let hit = prim_physics::raycast_bodies_filtered(bodies, ray, max_distance, |index, body| {
            !own.contains(&index) && body.collision.solve_contacts && body.collision.queryable
        })?;
        // `HumanoidState::computeFloorTilt()` only treats a surface as a floor
        // when its normal faces upward. A downward ray whose origin is inside a
        // wall exits through that wall's *bottom* face with a -Y normal; without
        // this guard the ground servo aimed at that exit height and launched the
        // branch upward whenever the falling torso overlapped a wall.
        (hit.normal.y > 0.0).then_some(hit)
    }

    /// Mass center of the root's welded branch. Roblox's `getBranchVelocity()`
    /// and `accumulateForceAtBranchCofm()` are assembly aggregates; deriving
    /// them here keeps the fixture source-shaped without adding a branch type
    /// to shared physics.
    fn branch_center_of_mass(&self, bodies: &[Body]) -> Vec3 {
        let mut total = 0.0_f32;
        let mut center = Vec3::ZERO;
        for index in self.body_indices() {
            let body = &bodies[index];
            center += body.mass.world_center_of_mass(body.motion.pose) * body.mass.mass;
            total += body.mass.mass;
        }
        center / total.max(1.0e-6)
    }

    fn branch_velocity(&self, bodies: &[Body], center: Vec3) -> Vec3 {
        let mut total = 0.0_f32;
        let mut velocity = Vec3::ZERO;
        for index in self.body_indices() {
            let body = &bodies[index];
            velocity += body.velocity_at_point(center) * body.mass.mass;
            total += body.mass.mass;
        }
        velocity / total.max(1.0e-6)
    }

    fn branch_inertia_y(&self, bodies: &[Body], center: Vec3) -> f32 {
        self.body_indices()
            .map(|index| {
                let body = &bodies[index];
                let offset = body.mass.world_center_of_mass(body.motion.pose) - center;
                body.mass.inertia.y + body.mass.mass * (offset.x * offset.x + offset.z * offset.z)
            })
            .sum()
    }

    /// Apply one aggregate force to the separate welded bodies. Mass-proportional
    /// shares at each body's own center produce the requested net force with
    /// zero spurious torque, the same aggregate result a rigid branch gets from
    /// `accumulateForceAtBranchCofm`.
    fn apply_branch_force(&self, bodies: &mut [Body], force: Vec3) {
        let total = self.body_indices().map(|index| bodies[index].mass.mass).sum::<f32>();
        for index in self.body_indices() {
            let share = bodies[index].mass.mass / total.max(1.0e-6);
            bodies[index].apply_force(force * share);
        }
    }

    /// Source `RunningBase` accumulates turn torque on the root body, not on
    /// every member. The rigid branch then carries it to the driven limbs.
    fn apply_branch_torque(&self, bodies: &mut [Body], torque: Vec3) {
        bodies[self.root_body_index].apply_torque(torque);
    }

    /// Horizontal move and yaw servos shared by `RunningBase` and `Freefall`.
    /// `friction` comes from the floor only while a floor actually exists;
    /// airborne control applies the full generic command instead.
    fn service_branch_motion(&self, bodies: &mut [Body], wish: Vec3, friction: f32) {
        let current_forward = bodies[self.root_body_index].motion.pose.frame.forward;
        let center = self.branch_center_of_mass(bodies);
        let branch_mass = self.body_indices().map(|index| bodies[index].mass.mass).sum::<f32>();
        let branch_velocity = self.branch_velocity(bodies, center);

        // Source `RunningBase`: the move servo closes on a desired velocity,
        // clamps the *acceleration* delta, then multiplies by branch mass.
        // Clamping force here instead made the 13-stud branch decelerate at
        // only ~38 studs/s^2, which reads as ice. The floor's authored friction
        // scales the horizontal command exactly as the source force path does.
        let move_accel = {
            let horizontal = Vec3::new(branch_velocity.x, 0.0, branch_velocity.z);
            (MOVE_P * (wish - horizontal)).clamp_length_max(MAX_GROUND_MOVE_ACCEL)
        };
        let move_force = Vec3::new(move_accel.x, 0.0, move_accel.z) * (branch_mass * friction);
        self.apply_branch_force(bodies, move_force);

        // Source `Humanoid::calcDesiredWalkVelocity` plus `RunningBase`'s yaw
        // servo: the setpoint is zero when there is no movement input. A servo
        // that only ran while moving left residual yaw torque to spin forever.
        let desired_yaw_rate = if wish.length_squared() > 1.0e-6 {
            let desired_yaw = source_heading(wish);
            let current_yaw = source_heading(current_forward);
            AUTO_TURN_SPEED * wrap_angle(desired_yaw - current_yaw)
        } else {
            0.0
        };
        // Source `RunningBase::onComputeForceImpl()` reads
        // `root->getVelocity().rotational.y` and `root->getBranchIBodyV3().y`.
        // A per-body inertia vote picked up the torso's transient contact spin
        // on landing and made the yaw servo twist the root the wrong way.
        let root_angular_y = bodies[self.root_body_index].motion.angular_velocity.y;
        let torque = (TURN_P * self.branch_inertia_y(bodies, center)
            * (desired_yaw_rate - root_angular_y))
            .clamp(-MAX_TURN_TORQUE, MAX_TURN_TORQUE);
        self.apply_branch_torque(bodies, Vec3::new(0.0, torque, 0.0));
    }

    /// Source `Freefall::onComputeForceImpl`: air control steers the assembly
    /// horizontally but deliberately has no altitude setpoint. This is the
    /// source-shaped replacement for the ground servo while jumping or falling.
    pub fn service_air_motion(&self, bodies: &mut [Body], wish: Vec3) {
        self.service_branch_motion(bodies, wish, 1.0);
    }

    /// Apply the source `RunningBase` ground servo to the hidden root's welded
    /// branch. This is authored controller data in the deprecated fixture, not
    /// a shared engine character path. Returns whether a source-style floor was
    /// found.
    pub fn service_ground_motion(&self, bodies: &mut [Body], wish: Vec3) -> bool {
        let Some(hit) = self.floor_ray(bodies) else { return false };
        let branch_mass = self.body_indices().map(|index| bodies[index].mass.mass).sum::<f32>();

        // `Landed` is still a RunningBase state, but Running.cpp constructs it
        // with 7500/50 instead of the default 30000/1100. The softer gain is the
        // source's landing transition; using the Running gain here made the
        // branch rebound visibly after every jump.
        let (altitude_p, altitude_d) = if self.motion.state == LegacyMotionState::Landed {
            (LANDED_ALTITUDE_P, LANDED_ALTITUDE_D)
        } else {
            (ALTITUDE_P, ALTITUDE_D)
        };

        // Source `RunningBase` holds height from the visible torso position and
        // the root branch velocity, scaled by the PGS ground-sinking factor,
        // and only pushes upward; below the setpoint it free-falls.
        let torso_y = bodies[self.torso_body_index].motion.pose.position.y;
        let vertical_velocity = bodies[self.root_body_index].motion.linear_velocity.y;
        let altitude_error = hit.position.y + DESIRED_FLOOR_ALTITUDE - torso_y;
        let lift_accel = PGS_GROUND_ACCEL_FACTOR
            * (altitude_p * altitude_error - altitude_d * vertical_velocity);
        if lift_accel > 0.0 {
            self.apply_branch_force(bodies, Vec3::Y * (branch_mass * lift_accel));
        }

        let friction = bodies[hit.body_index].collision.friction.clamp(0.0, 1.0);
        self.service_branch_motion(bodies, wish, friction);
        true
    }

    /// Source `Jumping::onComputeForceImpl`: accelerate the whole welded branch
    /// toward `jump_power` while the state is active. Returns whether the
    /// source state set its `finished` flag; the state machine then leaves
    /// Jumping instead of holding a stale jump force until its 0.5s timer.
    pub fn service_jump_force(&self, bodies: &mut [Body], jump_power: f32) -> bool {
        let branch_mass = self.body_indices().map(|index| bodies[index].mass.mass).sum::<f32>();
        // Source reads the root body's velocity along `jumpDir`, not an average
        // over the driven limbs.
        let jump_velocity = bodies[self.root_body_index].motion.linear_velocity.y;
        let accel = JUMP_P * (jump_power - jump_velocity);
        if accel <= 0.0 {
            return true;
        }
        let factor = if self.floor_ray(bodies).is_some() {
            PGS_JUMP_FLOOR_FACTOR
        } else {
            PGS_JUMP_AIR_FACTOR
        };
        self.apply_branch_force(bodies, Vec3::Y * (branch_mass * accel * factor));
        false
    }

    /// Apply the source `Jumping::setFinished(true)` event once the velocity
    /// target is reached or a ceiling is found.
    pub fn finish_jump(&mut self) {
        if self.motion.state == LegacyMotionState::Jumping {
            self.motion.state = LegacyMotionState::FreeFall;
            self.motion.state_time = 0.0;
        }
    }

    /// Select the generic controller path from the source-shaped motion state.
    /// The ground altitude servo is intentionally absent for Jumping/FreeFall.
    pub fn service_motion(&self, bodies: &mut [Body], wish: Vec3, floor_hit: bool) {
        if self.motion.state.uses_ground_servo() && floor_hit {
            let _ = self.service_ground_motion(bodies, wish);
        } else {
            self.service_air_motion(bodies, wish);
        }
    }

    /// Enter the source Jumping state. The caller still supplies the launch
    /// impulse; this only selects the state, animation asset, and controller.
    pub fn begin_jump(&mut self) {
        self.motion.state = LegacyMotionState::Jumping;
        self.motion.state_time = 0.0;
        self.motion.preview = false;
        self.motion.set_animation(LegacyAnimationKind::Jump, JUMP_TRANSITION_SECONDS);
        // `set_animation` returns early if Jump is already active. A fresh jump
        // command must restart the exact clip from its first keyframe while the
        // outgoing pose keeps its own clock, as `AnimationTrack::Play` does.
        if self.motion.animation == LegacyAnimationKind::Jump {
            self.motion.previous_animation = Some(LegacyAnimationKind::Jump);
            self.motion.previous_animation_time = self.motion.animation_time;
        }
        self.motion.animation_time = 0;
        self.motion.transition_left = JUMP_TRANSITION_SECONDS;
        self.motion.transition_total = JUMP_TRANSITION_SECONDS;
    }

    pub fn motion_state(&self) -> LegacyMotionState {
        self.motion.state
    }

    /// Return the fixture to its authored Running/idle state without changing
    /// its bodies or relations. Used by the harness respawn path.
    pub fn reset_motion(&mut self) {
        self.motion = LegacyMotion::default();
    }

    /// Exact KeyframeSequence asset currently selected by the source Animate
    /// script. All three clips are derived from exact legacy asset IDs.
    pub fn active_animation_asset_id(&self) -> Option<u64> {
        match self.motion.animation {
            LegacyAnimationKind::Walk => Some(WALK_ANIMATION_ASSET_ID),
            LegacyAnimationKind::Jump => Some(JUMP_ANIMATION_ASSET_ID),
            LegacyAnimationKind::Fall => Some(FALL_ANIMATION_ASSET_ID),
        }
    }

    /// Select one exact clip at an arbitrary sample time for definition
    /// viewing. This bypasses the source motion state table on purpose: a
    /// viewer scrubs authored data, it does not simulate a falling humanoid.
    /// The next `apply_motion` still writes only axis-drive targets.
    pub fn preview_animation(&mut self, animation: LegacyAnimation, time_micros: u64) {
        self.motion.state = LegacyMotionState::Running;
        self.motion.state_time = 0.0;
        self.motion.preview = true;
        self.motion.animation = animation.kind();
        self.motion.animation_time = time_micros;
        self.motion.transition_left = 0.0;
        self.motion.transition_total = 0.0;
        self.motion.previous_animation = None;
        self.motion.previous_animation_time = 0;
    }

    /// Current sample time of the selected clip, in simulation microseconds.
    pub fn preview_time_micros(&self) -> u64 {
        self.motion.animation_time
    }

    /// Advance source-timed motion state. Timers and events mirror the 2016
    /// state table: Jumping runs for 0.5s, FreeFall lasts until a floor ray,
    /// Landed lasts 0.05s, and the Lua animation switches to fall at 0.3s.
    pub fn step_motion(&mut self, dt: f32, floor_hit: bool) {
        let dt = dt.max(0.0);
        self.motion.preview = false;
        let dt_micros = (dt * 1_000_000.0).round().max(0.0) as u64;
        self.motion.had_floor = floor_hit;
        self.motion.state_time += dt;
        self.motion.animation_time = self.motion.animation_time.saturating_add(dt_micros);
        // `AnimationTrackState::getKeyframeAtTime()` continues from wall time
        // while a stopped track fades out, so the outgoing clip advances too.
        if self.motion.transition_left > 0.0 {
            self.motion.previous_animation_time =
                self.motion.previous_animation_time.saturating_add(dt_micros);
        }
        self.motion.transition_left = (self.motion.transition_left - dt).max(0.0);
        if self.motion.transition_left == 0.0 {
            self.motion.previous_animation = None;
        }

        match self.motion.state {
            LegacyMotionState::Jumping => {
                if !floor_hit || self.motion.state_time >= JUMP_STATE_SECONDS {
                    self.motion.state = LegacyMotionState::FreeFall;
                    self.motion.state_time = 0.0;
                }
            }
            LegacyMotionState::FreeFall => {
                if floor_hit {
                    self.motion.state = LegacyMotionState::Landed;
                    self.motion.state_time = 0.0;
                    self.motion.set_animation(LegacyAnimationKind::Walk, JUMP_TRANSITION_SECONDS);
                }
            }
            LegacyMotionState::Landed => {
                if self.motion.state_time >= LANDED_SECONDS {
                    self.motion.state = LegacyMotionState::Running;
                    self.motion.state_time = 0.0;
                }
            }
            LegacyMotionState::Running => {
                if !floor_hit {
                    self.motion.state = LegacyMotionState::FreeFall;
                    self.motion.state_time = 0.0;
                    self.motion.set_animation(LegacyAnimationKind::Fall, FALL_TRANSITION_SECONDS);
                }
            }
        }

        // `onFreeFall()` plus `move()` in humanoidAnimateLocalKeyframe2.rbxm
        // waits for both the FreeFall state and the 0.3s jump timer. Switching
        // while Jumping is still active would fade the fall pose in before the
        // source state has handed off.
        if self.motion.animation == LegacyAnimationKind::Jump
            && self.motion.state == LegacyMotionState::FreeFall
            && self.motion.animation_time >= (JUMP_ANIM_SECONDS * 1_000_000.0) as u64
        {
            self.motion.set_animation(LegacyAnimationKind::Fall, FALL_TRANSITION_SECONDS);
        }
    }

    /// Apply the state-selected clip through the same property pipeline as the
    /// walk cycle. Jump and fall are Override layers sampled from their exact
    /// derived KeyframeSequence tables with the source cross-fade weights.
    pub fn apply_motion(
        &self,
        tick: Tick,
        tick_rate: u32,
        speed: f32,
        bodies: &mut ComponentStore<Body>,
        relations: &mut AnimatedRelations<'_>,
        values: &mut HashMap<ValueKey, AnimatedValue>,
    ) -> Result<ApplicationReport, PropertyError> {
        let (clip, time, weight, previous) = match self.motion.animation {
            LegacyAnimationKind::Walk => {
                if self.motion.preview {
                    return self.apply_walk_at(
                        AnimTime(self.motion.animation_time),
                        speed,
                        bodies,
                        relations,
                        values,
                    );
                }
                return self.apply_walk(tick, tick_rate, speed, bodies, relations, values);
            }
            LegacyAnimationKind::Jump | LegacyAnimationKind::Fall => {
                let clip = if self.motion.animation == LegacyAnimationKind::Jump {
                    &self.jump_clip
                } else {
                    &self.fall_clip
                };
                let time = AnimTime(self.motion.animation_time.min(clip.duration().0));
                let weight = if self.motion.transition_total > 0.0 {
                    (1.0 - self.motion.transition_left / self.motion.transition_total).clamp(0.0, 1.0)
                } else {
                    1.0
                };
                let previous = if self.motion.transition_left > 0.0 {
                    self.motion.previous_animation.map(|kind| {
                        let outgoing = match kind {
                            LegacyAnimationKind::Walk => &self.clip,
                            LegacyAnimationKind::Jump => &self.jump_clip,
                            LegacyAnimationKind::Fall => &self.fall_clip,
                        };
                        (outgoing, AnimTime(self.motion.previous_animation_time))
                    })
                } else {
                    None
                };
                (clip, time, weight, previous)
            }
        };

        // Roblox fades the outgoing track out and the incoming track in over the
        // same transition time. Blend their samples before the single Override
        // layer: two sequential Override layers with weights 1-t and t would
        // still leak the rest pose into the result.
        let (layer, apply_time) = if let Some((outgoing, outgoing_time)) = previous {
            let alpha = if self.motion.transition_total > 0.0 {
                (1.0 - self.motion.transition_left / self.motion.transition_total).clamp(0.0, 1.0)
            } else {
                1.0
            };
            let outgoing_base: BTreeMap<TargetPath, ChannelValue> = outgoing
                .sample(outgoing_time)?
                .into_iter()
                .map(|(path, value)| (path.clone(), value))
                .collect();
            let mut incoming_layer = AnimationLayer::new(clip.clone(), BlendMode::Override);
            incoming_layer.time = time;
            incoming_layer.weight = alpha;
            let blended = blend_layers(&outgoing_base, &[incoming_layer])?;
            let tracks = blended
                .into_iter()
                .map(|(path, value)| Track::hold(path, value))
                .collect::<Result<Vec<_>, _>>()?;
            (AnimationLayer::new(AnimationClip::new(tracks)?, BlendMode::Override), time)
        } else {
            let mut layer = AnimationLayer::new(clip.clone(), BlendMode::Override);
            layer.weight = weight;
            (layer, time)
        };

        apply_animation(
            &self.base,
            &[layer],
            &self.bindings,
            &self.sources,
            &mut PropertyWorld { bodies, constraints: relations, values },
            apply_time,
        )
    }

    /// Sample the exact walk cycle at an explicit time. Definition viewers use
    /// this through `preview_animation`; gameplay never calls it directly.
    fn apply_walk_at(
        &self,
        time: AnimTime,
        speed: f32,
        bodies: &mut ComponentStore<Body>,
        relations: &mut AnimatedRelations<'_>,
        values: &mut HashMap<ValueKey, AnimatedValue>,
    ) -> Result<ApplicationReport, PropertyError> {
        let mut layer = AnimationLayer::new(self.clip.clone(), BlendMode::Override);
        layer.weight = speed.clamp(0.0, 1.0);
        layer.time = time;
        apply_animation(
            &self.base,
            &[layer],
            &self.bindings,
            &self.sources,
            &mut PropertyWorld { bodies, constraints: relations, values },
            time,
        )
    }

    /// Drive the exact source walk cycle from the shared tick. `speed` is a
    /// 0..1 fraction of the legacy walk speed; zero returns all limbs to their
    /// retained rest. The clip is an override because source Pose CFrames are
    /// absolute limb angles, not deltas from identity.
    pub fn apply_walk(
        &self,
        tick: Tick,
        tick_rate: u32,
        speed: f32,
        bodies: &mut ComponentStore<Body>,
        relations: &mut AnimatedRelations<'_>,
        values: &mut HashMap<ValueKey, AnimatedValue>,
    ) -> Result<ApplicationReport, PropertyError> {
        let rate = tick_rate.max(1) as u64;
        let phase = tick.0.saturating_mul(1_000_000) / rate % WALK_PERIOD_MICROS;
        self.apply_walk_at(AnimTime(phase), speed, bodies, relations, values)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use prim_physics::{step_world, ConstraintBinding};
    use prim_scene::load_scene_json;

    fn empty_scene() -> LoadedScene {
        let xml = r#"
<roblox>
  <Item class="Part" referent="RBXGROUND">
    <Properties>
      <string name="Name">Ground</string>
      <Vector3 name="size"><X>20</X><Y>1</Y><Z>20</Z></Vector3>
    </Properties>
  </Item>
</roblox>
"#;
        let map = prim_legacy_import::import_roblox_xml(xml).unwrap();
        let bytes = map.scene_json_bytes().unwrap();
        load_scene_json(&bytes).unwrap()
    }

    fn hip_target(scene: &LoadedScene, joint: &LegacyJoint) -> f32 {
        scene
            .relations
            .get(joint.relation)
            .unwrap()
            .data
            .constraint
            .drives[joint.axis as usize]
            .unwrap()
            .target
    }

    fn assert_close(actual: Vec3, expected: Vec3, label: &str) {
        assert!(
            (actual - expected).length() < 1.0e-5,
            "{label}: expected {expected:?}, got {actual:?}"
        );
    }

    #[test]
    fn legacy_rig_matches_source_r6_part_layout() {
        let mut scene = empty_scene();
        let rig = LegacyHumanoid::spawn(
            &mut scene,
            Pose::from_quat(Vec3::Y * 5.0, Quat::IDENTITY),
        );
        let part = |name| rig.parts.iter().find(|part| part.name == name).unwrap();
        let position = |name| scene.bodies[part(name).body_index].motion.pose.position;
        let torso = position("Torso");

        assert_close(position("Head"), torso + Vec3::Y * 1.5, "Head center");
        assert_close(position("LeftArm"), torso + Vec3::new(-1.5, 0.0, 0.0), "LeftArm center");
        assert_close(position("RightArm"), torso + Vec3::new(1.5, 0.0, 0.0), "RightArm center");
        assert_close(position("LeftLeg"), torso + Vec3::new(-0.5, -2.0, 0.0), "LeftLeg center");
        assert_close(position("RightLeg"), torso + Vec3::new(0.5, -2.0, 0.0), "RightLeg center");
        assert_eq!(part("Head").source_mesh_asset, Some(LEGACY_HEAD_MESH_ASSET_ID));
        assert_eq!(part("Head").source_texture_asset, Some(LEGACY_FACE_TEXTURE_ASSET_ID));
    }

    #[test]
    fn legacy_rig_uses_source_joint_offsets() {
        let mut scene = empty_scene();
        let rig = LegacyHumanoid::spawn(&mut scene, Pose::IDENTITY);
        let anchor = |name| {
            rig.attachments
                .iter()
                .find(|attachment| attachment.name == name)
                .unwrap()
                .constraint
        };

        let left_shoulder = anchor("LeftShoulder");
        assert_eq!(left_shoulder.source_anchor.position, Vec3::new(-1.0, 0.5, 0.0));
        assert_eq!(left_shoulder.target_anchor.position, Vec3::new(0.5, 0.5, 0.0));
        let right_shoulder = anchor("RightShoulder");
        assert_eq!(right_shoulder.source_anchor.position, Vec3::new(1.0, 0.5, 0.0));
        assert_eq!(right_shoulder.target_anchor.position, Vec3::new(-0.5, 0.5, 0.0));
        let left_hip = anchor("LeftHip");
        assert_eq!(left_hip.source_anchor.position, Vec3::new(-1.0, -1.0, 0.0));
        assert_eq!(left_hip.target_anchor.position, Vec3::new(-0.5, 1.0, 0.0));
    }

    #[test]
    fn jump_velocity_is_applied_to_the_whole_welded_branch() {
        let mut scene = empty_scene();
        let rig = LegacyHumanoid::spawn(&mut scene, Pose::IDENTITY);
        let mut bodies = std::mem::take(&mut scene.bodies);

        rig.set_branch_vertical_velocity(&mut bodies, 50.0);

        for index in rig.body_indices() {
            assert_eq!(bodies[index].motion.linear_velocity.y, 50.0);
        }
    }

    #[test]
    fn stabilization_keeps_the_source_assembly_coherent_after_solver_steps() {
        let mut scene = empty_scene();
        let rig = LegacyHumanoid::spawn(
            &mut scene,
            Pose::from_quat(Vec3::Y * 5.0, Quat::IDENTITY),
        );
        let mut bindings = scene.constraint_bindings();
        let mut bodies = std::mem::take(&mut scene.bodies);
        let world_index = bodies.len();
        let mut world = Body::immovable(Chunk::Box(BoxChunk::cube(1.0))).unwrap();
        world.collision.solve_contacts = false;
        world.collision.queryable = false;
        world.collision.report_overlaps = false;
        bodies.push(world);
        bindings.push(ConstraintBinding {
            body_a: rig.root_body_index,
            body_b: world_index,
            constraint: Constraint::free(Pose::IDENTITY, Pose::IDENTITY)
                .with_axis(ConstraintAxis::AngularX, AxisConstraint::Locked)
                .with_axis(ConstraintAxis::AngularZ, AxisConstraint::Locked),
        });

        for _ in 0..60 {
            step_world(&mut bodies, &bindings, 1.0 / 60.0, Vec3::new(0.0, -196.2, 0.0), 8);
            rig.stabilize_assembly(&mut bodies);
        }

        for attachment in &rig.attachments {
            let source = bodies[attachment.source_body_index]
                .motion
                .pose
                .compose(attachment.constraint.source_anchor)
                .position;
            let target = bodies[attachment.target_body_index]
                .motion
                .pose
                .compose(attachment.constraint.target_anchor)
                .position;
            assert_close(source, target, attachment.name);

            let source_angular = bodies[attachment.source_body_index].motion.angular_velocity;
            let target_angular = bodies[attachment.target_body_index].motion.angular_velocity;
            let relative = target_angular - source_angular;
            assert!(
                relative.y.abs() < 1.0e-3 && relative.z.abs() < 1.0e-3,
                "{} kept a locked angular rate: {relative:?}",
                attachment.name,
            );
        }
    }

    #[test]
    fn walk_animation_does_not_twist_the_root_assembly() {
        let mut scene = empty_scene();
        let rig = LegacyHumanoid::spawn(
            &mut scene,
            Pose::from_quat(Vec3::Y * 5.0, Quat::IDENTITY),
        );
        let mut bindings = scene.constraint_bindings();
        let mut bodies = std::mem::take(&mut scene.bodies);
        let world_index = bodies.len();
        let mut world = Body::immovable(Chunk::Box(BoxChunk::cube(1.0))).unwrap();
        world.collision.solve_contacts = false;
        world.collision.queryable = false;
        world.collision.report_overlaps = false;
        bodies.push(world);
        let upright = ConstraintBinding {
            body_a: rig.root_body_index,
            body_b: world_index,
            constraint: Constraint::free(Pose::IDENTITY, Pose::IDENTITY)
                .with_axis(ConstraintAxis::AngularX, AxisConstraint::Locked)
                .with_axis(ConstraintAxis::AngularZ, AxisConstraint::Locked),
        };
        let mut values = HashMap::new();

        for tick in 0..120 {
            bindings.push(upright);
            rig.apply_walk(
                Tick(tick),
                60,
                1.0,
                &mut ComponentStore::new(),
                &mut AnimatedRelations(&mut scene.relations),
                &mut values,
            )
            .unwrap();
            step_world(&mut bodies, &bindings, 1.0 / 60.0, Vec3::new(0.0, -196.2, 0.0), 8);
            bindings.pop();
            rig.stabilize_assembly(&mut bodies);

            let angular = bodies[rig.root_body_index].motion.angular_velocity;
            assert!(
                angular.length() < 1.0e-3,
                "walk motor twisted the root at tick {tick}: {angular:?}"
            );
        }
    }

    #[test]
    fn legacy_rig_is_only_bodies_parts_and_relations() {
        let mut scene = empty_scene();
        let before_bodies = scene.bodies.len();
        let before_parts = scene.parts.len();
        let before_relations = scene.relations.iter().count();
        let rig = LegacyHumanoid::spawn(&mut scene, Pose::IDENTITY);

        assert_eq!(scene.bodies.len(), before_bodies + 7);
        assert_eq!(scene.parts.len(), before_parts + 7);
        assert_eq!(scene.relations.iter().count(), before_relations + 6);
        assert_eq!(rig.parts.len(), 6);
        assert_eq!(rig.joints.len(), 4);
        assert_eq!(rig.body_indices().count(), 7);
        // The source Motor6D hierarchy becomes one solver assembly through
        // relation data, not a character-specific collision group.
        let bindings = scene.constraint_bindings();
        assert!(bindings.iter().all(|binding| binding.constraint.linear.iter().all(|axis| {
            matches!(axis, prim_physics::AxisConstraint::Locked)
        })));
        // The imported place is untouched: it is still the first part.
        assert_eq!(scene.parts[0].name, "Ground");
        // The derived solver view includes the appended rig joints.
        assert_eq!(scene.constraint_bindings().len(), 6);
    }

    #[test]
    fn classic_r6_palette_follows_the_exact_source_brick_colors() {
        let mut scene = empty_scene();
        let rig = LegacyHumanoid::spawn(&mut scene, Pose::IDENTITY);
        let color = |name| rig.parts.iter().find(|part| part.name == name).unwrap().color;
        // character3.rbxm uses BrickColor 23/24/119, which BrickColor.cpp maps
        // to these 2016 RGB values. The modern palette's 0/112/255,
        // 255/204/51, and 51/170/51 are not the source colors.
        assert_eq!(color("Torso"), [13, 105, 172]);
        assert_eq!(color("Head"), [245, 205, 48]);
        assert_eq!(color("LeftArm"), [245, 205, 48]);
        assert_eq!(color("RightArm"), [245, 205, 48]);
        assert_eq!(color("LeftLeg"), [164, 189, 71]);
        assert_eq!(color("RightLeg"), [164, 189, 71]);
    }

    #[test]
    fn running_collision_flags_match_the_source_r6_asset() {
        let mut scene = empty_scene();
        let rig = LegacyHumanoid::spawn(&mut scene, Pose::IDENTITY);

        assert!(!scene.bodies[rig.root_body_index].collision.solve_contacts);
        let collides = |name| {
            let part = rig.parts.iter().find(|part| part.name == name).unwrap();
            scene.bodies[part.body_index].collision.solve_contacts
        };
        // Source character3.rbxm: head and visible torso CanCollide=true;
        // arms and legs CanCollide=false, which RunningBase preserves.
        assert!(collides("Head"));
        assert!(collides("Torso"));
        assert!(!collides("LeftArm"));
        assert!(!collides("RightArm"));
        assert!(!collides("LeftLeg"));
        assert!(!collides("RightLeg"));
    }

    #[test]
    fn movement_heading_drives_root_yaw() {
        let mut scene = empty_scene();
        let rig = LegacyHumanoid::spawn(&mut scene, Pose::IDENTITY);
        let mut bodies = std::mem::take(&mut scene.bodies);
        // The minimal XML has no Workspace parent, so the importer marks it
        // non-world data; make it queryable for this floor-ray unit test.
        bodies[0].collision.queryable = true;
        bodies[0].collision.solve_contacts = true;
        // Put the welded torso above the fixture ground so the source-style
        // floor ray succeeds; only the yaw setpoint is under test here.
        bodies[rig.root_body_index].motion.pose.position.y = 3.5;
        bodies[rig.torso_body_index].motion.pose.position.y = 3.5;

        assert!(rig.service_ground_motion(&mut bodies, Vec3::X));
        // Roblox heading is atan2(-x, -z): +X is -pi/2, so the bounded yaw
        // servo must turn negatively from an identity/-Z torso. The inverted
        // atan2(x, -z) formula made this positive and spun the rig 180 degrees.
        assert!(
            bodies[rig.root_body_index].motion.torque.y < 0.0,
            "moving +X from -Z forward must apply negative source-heading yaw torque"
        );
    }

    #[test]
    fn idle_yaw_velocity_is_damped() {
        let mut scene = empty_scene();
        let rig = LegacyHumanoid::spawn(&mut scene, Pose::IDENTITY);
        let mut bodies = std::mem::take(&mut scene.bodies);
        bodies[0].collision.queryable = true;
        bodies[0].collision.solve_contacts = true;
        bodies[rig.root_body_index].motion.pose.position.y = 3.5;
        bodies[rig.torso_body_index].motion.pose.position.y = 3.5;
        bodies[rig.root_body_index].motion.angular_velocity.y = 4.0;

        assert!(rig.service_ground_motion(&mut bodies, Vec3::ZERO));
        assert!(
            bodies[rig.root_body_index].motion.torque.y < 0.0,
            "positive residual yaw must be opposed when no input is held"
        );
    }

    #[test]
    fn ground_move_clamps_acceleration_not_force() {
        let mut scene = empty_scene();
        let rig = LegacyHumanoid::spawn(&mut scene, Pose::IDENTITY);
        let mut bodies = std::mem::take(&mut scene.bodies);
        bodies[0].collision.queryable = true;
        bodies[0].collision.solve_contacts = true;
        bodies[rig.root_body_index].motion.pose.position.y = 3.5;
        bodies[rig.torso_body_index].motion.pose.position.y = 3.5;

        assert!(rig.service_ground_motion(&mut bodies, Vec3::X * 4.0));
        let branch_force = rig
            .body_indices()
            .map(|index| bodies[index].motion.force)
            .fold(Vec3::ZERO, |sum, force| {
                sum + Vec3::new(force.x, 0.0, force.z)
            });
        let branch_mass = rig
            .body_indices()
            .map(|index| bodies[index].mass.mass)
            .sum::<f32>();
        let expected = branch_mass * bodies[0].collision.friction * MAX_GROUND_MOVE_ACCEL;
        assert!(
            (branch_force.length() - expected).abs() < 1.0,
            "source servo scales the capped acceleration by branch mass, got {:.1} expected {expected:.1}",
            branch_force.length()
        );
    }

    #[test]
    fn idle_ground_servo_stops_the_whole_rig() {
        let mut scene = empty_scene();
        let ground_top = 0.5_f32;
        let rig = LegacyHumanoid::spawn(
            &mut scene,
            Pose::from_quat(Vec3::Y * (ground_top + 3.0), Quat::IDENTITY),
        );
        let mut bindings = scene.constraint_bindings();
        let mut bodies = std::mem::take(&mut scene.bodies);
        bodies[0].mass.inverse_mass = 0.0;
        bodies[0].collision.queryable = true;
        bodies[0].collision.solve_contacts = true;
        let mut world_body = Body::immovable(prim_chunk::Chunk::Box(BoxChunk::new(Vec3::ONE))).unwrap();
        world_body.collision.solve_contacts = false;
        world_body.collision.queryable = false;
        world_body.collision.report_overlaps = false;
        world_body.collision.friction = 0.0;
        let world_body_index = bodies.len();
        bodies.push(world_body);
        bindings.push(ConstraintBinding {
            body_a: rig.root_body_index,
            body_b: world_body_index,
            constraint: Constraint::free(Pose::IDENTITY, Pose::IDENTITY)
                .with_axis(ConstraintAxis::AngularX, AxisConstraint::Locked)
                .with_axis(ConstraintAxis::AngularZ, AxisConstraint::Locked),
        });
        bodies[rig.root_body_index].motion.linear_velocity = Vec3::X * 12.0;

        for _ in 0..60 {
            assert!(rig.service_ground_motion(&mut bodies, Vec3::ZERO));
            step_world(&mut bodies, &bindings, 1.0 / 60.0, Vec3::new(0.0, -196.2, 0.0), 8);
        }

        let root_velocity = bodies[rig.root_body_index].motion.linear_velocity;
        let horizontal_speed = Vec3::new(root_velocity.x, 0.0, root_velocity.z).length();
        assert!(
            horizontal_speed < 1.0,
            "source ground servo must settle idle horizontal motion, got {horizontal_speed:.2}"
        );
    }

    #[test]
    fn idle_yaw_servo_stops_the_whole_rig() {
        let mut scene = empty_scene();
        let ground_top = 0.5_f32;
        let rig = LegacyHumanoid::spawn(
            &mut scene,
            Pose::from_quat(Vec3::Y * (ground_top + 3.0), Quat::IDENTITY),
        );
        let mut bindings = scene.constraint_bindings();
        let mut bodies = std::mem::take(&mut scene.bodies);
        bodies[0].mass.inverse_mass = 0.0;
        bodies[0].collision.queryable = true;
        bodies[0].collision.solve_contacts = true;
        let mut world_body = Body::immovable(prim_chunk::Chunk::Box(BoxChunk::new(Vec3::ONE))).unwrap();
        world_body.collision.solve_contacts = false;
        world_body.collision.queryable = false;
        world_body.collision.report_overlaps = false;
        world_body.collision.friction = 0.0;
        let world_body_index = bodies.len();
        bodies.push(world_body);
        bindings.push(ConstraintBinding {
            body_a: rig.root_body_index,
            body_b: world_body_index,
            constraint: Constraint::free(Pose::IDENTITY, Pose::IDENTITY)
                .with_axis(ConstraintAxis::AngularX, AxisConstraint::Locked)
                .with_axis(ConstraintAxis::AngularZ, AxisConstraint::Locked),
        });
        bodies[rig.root_body_index].motion.angular_velocity.y = 4.0;

        for _ in 0..60 {
            assert!(rig.service_ground_motion(&mut bodies, Vec3::ZERO));
            step_world(&mut bodies, &bindings, 1.0 / 60.0, Vec3::new(0.0, -196.2, 0.0), 8);
        }

        let yaw = bodies[rig.root_body_index].motion.angular_velocity.y;
        assert!(
            yaw.abs() < 0.5,
            "source yaw servo must settle residual spin, got {yaw:.2}"
        );
    }

    #[test]
    fn authored_anchors_meet_at_the_same_world_point() {
        let mut scene = empty_scene();
        let rig = LegacyHumanoid::spawn(&mut scene, Pose::IDENTITY);
        for joint in &rig.joints {
            let relation = scene.relations.get(joint.relation).unwrap();
            let source = scene.parts.iter().find(|part| part.entity == relation.source).unwrap();
            let target = scene.parts.iter().find(|part| part.entity == relation.target).unwrap();
            let source_world = scene.bodies[source.body_index]
                .motion
                .pose
                .compose(relation.data.constraint.source_anchor)
                .position;
            let target_world = scene.bodies[target.body_index]
                .motion
                .pose
                .compose(relation.data.constraint.target_anchor)
                .position;
            assert!(
                (source_world - target_world).length() < 1.0e-5,
                "{} anchors do not meet: {source_world:?} vs {target_world:?}",
                joint.name
            );
        }
    }

    #[test]
    fn walk_writes_the_exact_source_pose_and_restores_the_retained_rest() {
        let mut scene = empty_scene();
        let rig = LegacyHumanoid::spawn(&mut scene, Pose::IDENTITY);
        let left_hip = &rig.joints[0];
        let right_hip = &rig.joints[1];
        let mut values = HashMap::new();

        let mut drive = |scene: &mut LoadedScene, rig: &LegacyHumanoid, tick: u64, speed: f32| {
            rig.apply_walk(
                Tick(tick),
                60,
                speed,
                &mut ComponentStore::new(),
                &mut AnimatedRelations(&mut scene.relations),
                &mut values,
            )
            .unwrap();
        };

        // Keyframe 0 of exact asset 180426354 is an absolute bent pose. The
        // old hand-authored sine started at rest and swung the opposite way,
        // making the player appear to walk backward.
        drive(&mut scene, &rig, 0, 1.0);
        assert!((hip_target(&scene, left_hip) + 1.037283).abs() < 1.0e-4);
        assert!((hip_target(&scene, right_hip) - 0.7901761).abs() < 1.0e-4);

        // Speed zero returns every driven axis to its authored rest value.
        drive(&mut scene, &rig, 12, 0.0);
        assert!(hip_target(&scene, left_hip).abs() < 1e-5);
        assert!(hip_target(&scene, right_hip).abs() < 1e-5);
    }

    #[test]
    fn preview_walk_scrubs_exact_keyframes_without_the_source_state_table() {
        let mut scene = empty_scene();
        let mut rig = LegacyHumanoid::spawn(&mut scene, Pose::IDENTITY);
        let left_hip = rig.joints[0].clone();
        let right_hip = rig.joints[1].clone();
        let mut values = HashMap::new();

        rig.preview_animation(LegacyAnimation::Walk, 0);
        rig.apply_motion(
            Tick(0),
            60,
            1.0,
            &mut ComponentStore::new(),
            &mut AnimatedRelations(&mut scene.relations),
            &mut values,
        )
        .unwrap();
        let start_left = hip_target(&scene, &left_hip);
        let start_right = hip_target(&scene, &right_hip);
        assert!((start_left + 1.037283).abs() < 1.0e-4);
        assert!((start_right - 0.7901761).abs() < 1.0e-4);

        // An unrelated tick must not move a previewed walk sample. Frame 12 of
        // the exact walk asset is the opposite end of the stride.
        rig.preview_animation(LegacyAnimation::Walk, 380_952);
        rig.apply_motion(
            Tick(999),
            60,
            1.0,
            &mut ComponentStore::new(),
            &mut AnimatedRelations(&mut scene.relations),
            &mut values,
        )
        .unwrap();
        let mid_left = hip_target(&scene, &left_hip);
        assert!((mid_left - 0.7798155).abs() < 1.0e-4, "mid left hip {mid_left}");
        assert!((hip_target(&scene, &right_hip) + 1.28973).abs() < 1.0e-4);
        assert!((hip_target(&scene, &left_hip) - start_left).abs() > 0.2);
        assert_eq!(rig.motion_state(), LegacyMotionState::Running);
    }

    #[test]
    fn exact_animation_ids_and_source_timing_are_retained() {
        assert_eq!(WALK_ANIMATION_ASSET_ID, 180426354);
        assert_eq!(JUMP_ANIMATION_ASSET_ID, 125750702);
        assert_eq!(FALL_ANIMATION_ASSET_ID, 180436148);
        assert_eq!(WALK_PERIOD_MICROS, 666_667);
        assert_eq!(JUMP_ANIM_SECONDS, 0.3);
        assert_eq!(JUMP_TRANSITION_SECONDS, 0.1);
        assert_eq!(FALL_TRANSITION_SECONDS, 0.3);
        assert_eq!(JUMP_STATE_SECONDS, 0.5);
        assert_eq!(LANDED_SECONDS, 0.05);

        let mut scene = empty_scene();
        let mut rig = LegacyHumanoid::spawn(&mut scene, Pose::IDENTITY);
        assert_eq!(rig.active_animation_asset_id(), Some(WALK_ANIMATION_ASSET_ID));
        rig.begin_jump();
        assert_eq!(rig.motion_state(), LegacyMotionState::Jumping);
        assert_eq!(rig.active_animation_asset_id(), Some(JUMP_ANIMATION_ASSET_ID));

        // The Lua Animate script cuts to fall at 0.3s; the C++ state machine
        // still remains in Jumping until 0.5s or an off-floor event.
        rig.step_motion(0.3, false);
        assert_eq!(rig.active_animation_asset_id(), Some(FALL_ANIMATION_ASSET_ID));
        assert_eq!(rig.motion_state(), LegacyMotionState::FreeFall);

        let mut scene = empty_scene();
        let mut rig = LegacyHumanoid::spawn(&mut scene, Pose::IDENTITY);
        for animation in LegacyAnimation::ALL {
            let expected_asset = match animation {
                LegacyAnimation::Walk => WALK_ANIMATION_ASSET_ID,
                LegacyAnimation::Jump => JUMP_ANIMATION_ASSET_ID,
                LegacyAnimation::Fall => FALL_ANIMATION_ASSET_ID,
            };
            assert_eq!(animation.asset_id(), expected_asset);
            assert!(animation.duration_micros() > 0);
            rig.preview_animation(animation, animation.duration_micros() / 2);
            assert_eq!(rig.active_animation_asset_id(), Some(animation.asset_id()));
            assert_eq!(rig.preview_time_micros(), animation.duration_micros() / 2);
        }
        assert!(rig.motion.preview);
        rig.step_motion(1.0 / 60.0, true);
        assert!(!rig.motion.preview);
    }

    #[test]
    fn derived_jump_angles_match_the_exact_source_keyframe() {
        let frame = JUMP_POSES
            .iter()
            .find(|frame| frame.time_micros == 312_500)
            .expect("source jump keyframe at 312500us");
        // Right arm local-Z is +115 degrees in the exact KeyframeSequence;
        // the left arm swings the other way. The old decoder sampled R01 and
        // produced the wrong magnitude with the opposite sign.
        assert!((frame.right_shoulder_x - 2.010792).abs() < 1.0e-4);
        assert!((frame.left_shoulder_x - 1.55444).abs() < 1.0e-4);
    }

    #[test]
    fn jump_clip_writes_the_exact_source_pose_to_the_axis_drive() {
        let mut scene = empty_scene();
        let mut rig = LegacyHumanoid::spawn(&mut scene, Pose::IDENTITY);
        rig.begin_jump();
        rig.motion.animation_time = 312_500;
        rig.motion.transition_left = 0.0;
        let right_arm = rig
            .joints
            .iter()
            .find(|joint| joint.name == "RightArm")
            .expect("right arm joint")
            .relation;

        rig.apply_motion(
            Tick(0),
            60,
            0.0,
            &mut ComponentStore::new(),
            &mut AnimatedRelations(&mut scene.relations),
            &mut HashMap::new(),
        )
        .unwrap();

        let drive = scene
            .relations
            .get(right_arm)
            .unwrap()
            .data
            .constraint
            .drives[ConstraintAxis::AngularX as usize]
            .unwrap();
        assert!(
            (drive.target - 2.010792).abs() < 1.0e-4,
            "exact jump pose was not written to the joint drive: {}",
            drive.target
        );
    }

    #[test]
    fn jump_to_fall_crossfade_keeps_the_posed_limb_continuous() {
        let mut scene = empty_scene();
        let mut rig = LegacyHumanoid::spawn(&mut scene, Pose::IDENTITY);
        let right_arm = rig
            .joints
            .iter()
            .find(|joint| joint.name == "RightArm")
            .expect("right arm joint")
            .clone();

        // End of the source jump clip, with its fade-in already complete.
        rig.motion.state = LegacyMotionState::FreeFall;
        rig.motion.animation = LegacyAnimationKind::Jump;
        rig.motion.animation_time = 312_500;
        rig.motion.transition_left = 0.0;
        rig.motion.transition_total = 0.0;
        let mut values = HashMap::new();
        rig.apply_motion(
            Tick(0),
            60,
            0.0,
            &mut ComponentStore::new(),
            &mut AnimatedRelations(&mut scene.relations),
            &mut values,
        )
        .unwrap();
        let before = hip_target(&scene, &right_arm);

        // `playAnimation("fall", 0.3)` stops the outgoing jump track with the
        // same fade time. At the first cross-fade frame the outgoing pose must
        // still be fully present; the old incoming-only layer snapped to rest.
        rig.motion.set_animation(LegacyAnimationKind::Fall, FALL_TRANSITION_SECONDS);
        rig.apply_motion(
            Tick(1),
            60,
            0.0,
            &mut ComponentStore::new(),
            &mut AnimatedRelations(&mut scene.relations),
            &mut values,
        )
        .unwrap();
        let after = hip_target(&scene, &right_arm);

        assert!(
            (after - before).abs() < 1.0e-4,
            "jump→fall handoff snapped the right arm: {before} → {after}"
        );
    }

    #[test]
    fn airborne_states_never_apply_the_ground_altitude_servo() {
        let mut scene = empty_scene();
        let mut rig = LegacyHumanoid::spawn(&mut scene, Pose::IDENTITY);
        let mut bodies = std::mem::take(&mut scene.bodies);
        bodies[0].collision.queryable = true;
        bodies[0].collision.solve_contacts = true;
        bodies[rig.root_body_index].motion.pose.position.y = 3.5;

        for state in [LegacyMotionState::Jumping, LegacyMotionState::FreeFall] {
            rig.motion.state = state;
            for index in rig.body_indices() {
                bodies[index].motion.force = Vec3::ZERO;
            }
            rig.service_motion(&mut bodies, Vec3::ZERO, true);
            let vertical_force = rig
                .body_indices()
                .map(|index| bodies[index].motion.force.y)
                .sum::<f32>();
            assert_eq!(
                vertical_force, 0.0,
                "{state:?} must not receive the RunningBase altitude lift"
            );
        }
    }

    #[test]
    fn landing_uses_the_softer_source_landed_gain() {
        let mut scene = empty_scene();
        let mut rig = LegacyHumanoid::spawn(&mut scene, Pose::IDENTITY);
        let mut bodies = std::mem::take(&mut scene.bodies);
        bodies[0].collision.queryable = true;
        bodies[0].collision.solve_contacts = true;
        bodies[rig.root_body_index].motion.pose.position.y = 3.5;
        bodies[rig.torso_body_index].motion.pose.position.y = 3.5;
        let target_y = rig.floor_ray(&bodies).unwrap().position.y + rig.desired_floor_altitude();
        bodies[rig.root_body_index].motion.pose.position.y = target_y;
        bodies[rig.torso_body_index].motion.pose.position.y = target_y;
        rig.set_branch_vertical_velocity(&mut bodies, -20.0);

        let mut vertical_force = |state| {
            for index in rig.body_indices() {
                bodies[index].motion.force = Vec3::ZERO;
            }
            rig.motion.state = state;
            assert!(rig.service_ground_motion(&mut bodies, Vec3::ZERO));
            rig.body_indices()
                .map(|index| bodies[index].motion.force.y)
                .sum::<f32>()
        };

        let landed = vertical_force(LegacyMotionState::Landed);
        let running = vertical_force(LegacyMotionState::Running);
        assert!(
            landed > 0.0 && landed < running,
            "Landed must remain the softer source servo: landed {landed:.1}, running {running:.1}"
        );
    }

    #[test]
    fn landing_does_not_rebound_upward_in_one_source_step() {
        let mut scene = empty_scene();
        let mut rig = LegacyHumanoid::spawn(&mut scene, Pose::IDENTITY);
        let mut bodies = std::mem::take(&mut scene.bodies);
        bodies[0].collision.queryable = true;
        bodies[0].collision.solve_contacts = true;

        // Put the branch exactly at the RunningBase altitude setpoint with a
        // downward arrival velocity, then enter the source Landed state.
        bodies[rig.root_body_index].motion.pose.position.y = 3.5;
        bodies[rig.torso_body_index].motion.pose.position.y = 3.5;
        let target_y = rig.floor_ray(&bodies).unwrap().position.y + rig.desired_floor_altitude();
        for index in rig.body_indices() {
            bodies[index].motion.pose.position.y = target_y;
        }
        rig.set_branch_vertical_velocity(&mut bodies, -20.0);
        rig.motion.state = LegacyMotionState::Landed;
        rig.motion.state_time = 0.0;
        assert!(rig.service_ground_motion(&mut bodies, Vec3::ZERO));

        step_world(&mut bodies, &[], 1.0 / 60.0, Vec3::new(0.0, -196.2, 0.0), 8);
        let vy = bodies[rig.root_body_index].motion.linear_velocity.y;
        assert!(
            vy < -1.0,
            "Landed must brake a downward arrival, not launch upward: vy {vy:.3}"
        );
    }

    #[test]
    fn jump_force_accelerates_the_whole_branch_with_source_pgs_factors() {
        let mut scene = empty_scene();
        let rig = LegacyHumanoid::spawn(&mut scene, Pose::IDENTITY);
        let mut bodies = std::mem::take(&mut scene.bodies);
        bodies[0].collision.queryable = true;
        bodies[0].collision.solve_contacts = true;
        bodies[rig.root_body_index].motion.pose.position.y = 3.5;
        bodies[rig.torso_body_index].motion.pose.position.y = 3.5;

        let jump_power = 50.0_f32;
        assert!(!rig.service_jump_force(&mut bodies, jump_power));
        let vertical_force = rig
            .body_indices()
            .map(|index| bodies[index].motion.force.y)
            .sum::<f32>();
        let branch_mass = rig
            .body_indices()
            .map(|index| bodies[index].mass.mass)
            .sum::<f32>();
        assert!(
            (vertical_force - branch_mass * JUMP_P * jump_power * PGS_JUMP_FLOOR_FACTOR).abs() < 1.0,
            "jump force must use the source PGS floor factor, got {vertical_force:.1}"
        );
    }

    #[test]
    fn solid_torso_carries_the_hidden_root_out_of_a_wall() {
        let mut scene = empty_scene();
        let rig = LegacyHumanoid::spawn(
            &mut scene,
            Pose::from_quat(Vec3::Y * 3.0, Quat::IDENTITY),
        );
        let bindings = scene.constraint_bindings();
        let mut bodies = std::mem::take(&mut scene.bodies);

        let mut wall = Body::immovable(Chunk::Box(BoxChunk::new(Vec3::new(1.0, 10.0, 10.0))))
            .unwrap();
        wall.motion.pose = Pose::from_quat(Vec3::new(5.0, 3.0, 0.0), Quat::IDENTITY);
        wall.collision.solve_contacts = true;
        wall.collision.queryable = false;
        wall.collision.report_overlaps = false;
        bodies.push(wall);

        for index in rig.body_indices() {
            bodies[index].motion.linear_velocity = Vec3::new(10.0, 0.0, 0.0);
        }
        for _ in 0..120 {
            step_world(&mut bodies, &bindings, 1.0 / 60.0, Vec3::ZERO, 8);
            rig.stabilize_assembly(&mut bodies);
        }

        // The wall's inner face is x=4.5 and the source torso is 2 studs wide,
        // so its center must stop at x=3.5. The hidden root has no collider of
        // its own; if the Torso contact is not folded back through RootJoint,
        // the root walks straight through the wall and drags the torso with it.
        let torso_x = bodies[rig.torso_body_index].motion.pose.position.x;
        let root_x = bodies[rig.root_body_index].motion.pose.position.x;
        assert!(torso_x <= 3.6, "solid torso entered the wall at x={torso_x:.2}");
        assert!(root_x <= 3.6, "hidden root passed the wall at x={root_x:.2}");
    }

    #[test]
    fn full_jump_lands_without_tunneling_or_rebound() {
        let mut scene = empty_scene();
        let mut rig = LegacyHumanoid::spawn(
            &mut scene,
            Pose::from_quat(Vec3::Y * 3.5, Quat::IDENTITY),
        );
        let mut bindings = scene.constraint_bindings();
        let mut bodies = std::mem::take(&mut scene.bodies);
        bodies[0].collision.queryable = true;
        bodies[0].collision.solve_contacts = true;

        let world_index = bodies.len();
        let mut world = Body::immovable(Chunk::Box(BoxChunk::cube(1.0))).unwrap();
        world.collision.solve_contacts = false;
        world.collision.queryable = false;
        world.collision.report_overlaps = false;
        bodies.push(world);
        bindings.push(ConstraintBinding {
            body_a: rig.root_body_index,
            body_b: world_index,
            constraint: Constraint::free(Pose::IDENTITY, Pose::IDENTITY)
                .with_axis(ConstraintAxis::AngularX, AxisConstraint::Locked)
                .with_axis(ConstraintAxis::AngularZ, AxisConstraint::Locked),
        });

        rig.begin_jump();
        let mut apex = f32::NEG_INFINITY;
        let mut rebound = f32::NEG_INFINITY;
        for tick in 0..180 {
            let floor_hit = rig.floor_ray(&bodies).is_some();
            rig.step_motion(1.0 / 60.0, floor_hit);
            match rig.motion_state() {
                LegacyMotionState::Jumping => {
                    if rig.service_jump_force(&mut bodies, 50.0) {
                        rig.finish_jump();
                    }
                }
                LegacyMotionState::FreeFall => rig.service_air_motion(&mut bodies, Vec3::ZERO),
                LegacyMotionState::Running | LegacyMotionState::Landed => {
                    rig.service_ground_motion(&mut bodies, Vec3::ZERO);
                }
            }
            step_world(&mut bodies, &bindings, 1.0 / 60.0, Vec3::new(0.0, -196.2, 0.0), 8);
            rig.stabilize_assembly(&mut bodies);

            let root = &bodies[rig.root_body_index].motion;
            apex = apex.max(root.pose.position.y);
            if tick > 30 && root.linear_velocity.y > rebound {
                rebound = root.linear_velocity.y;
            }
        }

        let root = &bodies[rig.root_body_index].motion;
        assert!(apex > 4.0, "jump must leave the ground, apex {apex:.2}");
        assert!(rebound < 30.0, "landing must not rebound upward, {rebound:.2}");
        assert!(
            (root.pose.position.y - 3.5).abs() < 0.5,
            "branch must settle at the source altitude, final {:.2}",
            root.pose.position.y
        );
    }

    #[test]
    fn floor_ray_rejects_the_bottom_face_of_a_wall_it_starts_inside() {
        let mut scene = empty_scene();
        let rig = LegacyHumanoid::spawn(
            &mut scene,
            Pose::from_quat(Vec3::new(0.0, 12.0, 0.0), Quat::IDENTITY),
        );
        let mut bodies = std::mem::take(&mut scene.bodies);
        bodies[0].collision.queryable = true;
        bodies[0].collision.solve_contacts = true;

        // The torso's downward probe starts inside a tall wall. `ray_box`
        // returns the far exit at the wall's bottom with a -Y normal; that is
        // not a floor and must never feed the ground servo.
        let mut wall = Body::immovable(Chunk::Box(BoxChunk::new(Vec3::new(4.0, 12.0, 4.0))))
            .unwrap();
        wall.motion.pose.position = Vec3::new(0.0, 6.0, 0.0);
        wall.collision.solve_contacts = true;
        wall.collision.queryable = true;
        bodies.push(wall);

        assert!(
            rig.floor_ray(&bodies).is_none(),
            "a downward wall exit is not a floor"
        );
    }

    #[test]
    fn jump_force_reaches_the_source_jump_power_while_the_floor_ray_is_live() {
        let mut scene = empty_scene();
        let mut rig = LegacyHumanoid::spawn(
            &mut scene,
            Pose::from_quat(Vec3::Y * 3.5, Quat::IDENTITY),
        );
        let mut bodies = std::mem::take(&mut scene.bodies);
        bodies[0].collision.queryable = true;
        bodies[0].collision.solve_contacts = true;
        bodies[rig.root_body_index].motion.pose.position.y = 3.5;
        bodies[rig.torso_body_index].motion.pose.position.y = 3.5;

        rig.begin_jump();
        let mut peak = f32::NEG_INFINITY;
        for _ in 0..8 {
            if rig.service_jump_force(&mut bodies, 50.0) {
                rig.finish_jump();
            }
            step_world(&mut bodies, &[], 1.0 / 60.0, Vec3::new(0.0, -196.2, 0.0), 8);
            peak = peak.max(bodies[rig.root_body_index].motion.linear_velocity.y);
        }
        assert!(
            peak >= 45.0,
            "jump must reach the exact source JumpPower before the floor ray expires: {peak:.2}"
        );
    }

    #[test]
    fn jump_force_finishes_when_the_velocity_target_is_reached() {
        let mut scene = empty_scene();
        let mut rig = LegacyHumanoid::spawn(&mut scene, Pose::IDENTITY);
        let mut bodies = std::mem::take(&mut scene.bodies);
        rig.begin_jump();
        bodies[rig.root_body_index].motion.linear_velocity.y = 50.0;

        assert!(rig.service_jump_force(&mut bodies, 50.0));
        assert_eq!(
            rig.body_indices()
                .map(|index| bodies[index].motion.force.y)
                .sum::<f32>(),
            0.0,
            "a finished Jumping state must apply no force"
        );
        rig.finish_jump();
        assert_eq!(rig.motion_state(), LegacyMotionState::FreeFall);
    }
}

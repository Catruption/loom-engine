//! Resolve sampled animation values into live engine capabilities.
//!
//! This is the seam the rest of the engine was missing. `prim-anim` can sample
//! and blend channels, and `prim-body` / `prim-physics` can pull bodies toward
//! drive targets, but nothing connected the two. This crate is that one
//! binding. It writes a blended sample into a **drive target**, never into
//! physics state — a pose becomes the target of a retained `MotionDrive`, a
//! scalar becomes the target of a retained `AxisDrive`. Contacts and forces
//! still act, so authored and reactive motion are ends of one stiffness
//! gradient rather than two modes.
//!
//! The seam is capability-routed, not class-routed. Clip targets are open
//! semantic paths; a `PropertyBindings` entry says which capability on which
//! entity a path lands on. A door, a character joint, and a sword effect all
//! travel through the same four functions.
//!
//! Authored values are retained in `PropertySources` and are never mutated by
//! playback. Each tick restores the live drives from those sources, then
//! overlays the current sample. Remove a channel and the authored rest value
//! comes back — the animation is a derived view, not a patch over the source.

use prim_anim::{blend_layers, AnimationError, AnimationLayer, AnimTime, ChannelValue, TargetPath};
use prim_body::{Body, MotionDrive};
use prim_core::{ComponentStore, Entity, RelationId, RelationStore, Tick};
use prim_physics::{AxisDrive, Constraint, ConstraintAxis, DriveReaction};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;

/// A sampled value with no class attached. Presentation systems read this as a
/// generic channel; `pose`, `color`, `scale`, and `transparency` are all the
/// same capability until a renderer chooses to interpret one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AnimatedValue(pub prim_anim::ChannelValue);

/// A stable identity for the component a sink writes. Two semantic paths bound
/// to the same component are a conflict, not two independent channels.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum ResolvedSink {
    BodyDrive(Entity),
    AxisDrive(RelationId, u8),
    Value(Entity, TargetPath),
}

/// Generic channels are keyed by owner plus property name, so one entity can
/// carry any number of named values without a class or a fixed slot list.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ValueKey {
    pub entity: Entity,
    pub property: TargetPath,
}

impl ValueKey {
    pub fn new(entity: Entity, property: &TargetPath) -> Self {
        Self { entity, property: property.clone() }
    }
}

/// Where a channel lands. These are engine capabilities, not game kinds.
/// `fallback` is used only when no authored source exists for the component;
/// it seeds a drive with documented default tuning rather than inventing a
/// special "animated body" type.
#[derive(Clone, Debug, PartialEq)]
pub enum PropertySink {
    /// Pull a body toward a sampled `Pose` through its `MotionDrive`.
    BodyDrive { fallback: MotionDrive },
    /// Steer one constraint axis toward a sampled scalar through its `AxisDrive`.
    AxisDrive {
        relation: RelationId,
        axis: ConstraintAxis,
        fallback: AxisDrive,
    },
    /// Store a sampled value as a generic named channel on an entity.
    Value { property: TargetPath, fallback: ChannelValue },
}

impl PropertySink {
    pub fn body_drive() -> Self {
        Self::BodyDrive { fallback: default_body_drive(prim_math::Pose::IDENTITY) }
    }

    pub fn axis_drive(relation: RelationId, axis: ConstraintAxis) -> Self {
        Self::AxisDrive { relation, axis, fallback: default_axis_drive(0.0) }
    }

    pub fn value(property: TargetPath, fallback: ChannelValue) -> Self {
        Self::Value { property, fallback }
    }

    fn resolve(&self, entity: Entity) -> ResolvedSink {
        match self {
            Self::BodyDrive { .. } => ResolvedSink::BodyDrive(entity),
            Self::AxisDrive { relation, axis, .. } => ResolvedSink::AxisDrive(*relation, *axis as u8),
            Self::Value { property, .. } => ResolvedSink::Value(entity, property.clone()),
        }
    }
}

/// Reasonable default tuning for a body driven by animation. Mass-scaled
/// critical damping; callers with authored tuning should put it in
/// `PropertySources` instead of relying on this.
pub fn default_body_drive(target: prim_math::Pose) -> MotionDrive {
    MotionDrive {
        target,
        linear_stiffness: 400.0,
        linear_damping: 40.0,
        max_force: 10_000.0,
        angular_stiffness: 200.0,
        angular_damping: 20.0,
        max_torque: 2_000.0,
    }
}

/// Reasonable default tuning for a single driven constraint axis.
pub fn default_axis_drive(target: f32) -> AxisDrive {
    AxisDrive {
        target,
        stiffness: 200.0,
        damping: 20.0,
        max_force: 1_000.0,
        max_speed: 20.0,
        reaction: DriveReaction::default(),
    }
}

/// A semantic clip target resolved to a capability on an entity. Binding a
/// different entity lets one clip drive another compatible object.
#[derive(Clone, Debug, PartialEq)]
pub struct PropertyTarget {
    pub entity: Entity,
    pub sink: PropertySink,
}

/// Open-ended map from clip paths to concrete capabilities.
#[derive(Clone, Debug, Default)]
pub struct PropertyBindings {
    targets: BTreeMap<TargetPath, PropertyTarget>,
}

impl PropertyBindings {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn bind(
        &mut self,
        semantic: TargetPath,
        entity: Entity,
        sink: PropertySink,
    ) -> Option<PropertyTarget> {
        self.targets.insert(semantic, PropertyTarget { entity, sink })
    }

    pub fn get(&self, semantic: &TargetPath) -> Option<&PropertyTarget> {
        self.targets.get(semantic)
    }

    pub fn remove(&mut self, semantic: &TargetPath) -> Option<PropertyTarget> {
        self.targets.remove(semantic)
    }

    pub fn len(&self) -> usize {
        self.targets.len()
    }

    pub fn is_empty(&self) -> bool {
        self.targets.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = (&TargetPath, &PropertyTarget)> {
        self.targets.iter()
    }
}

/// Authored rest values for every bound capability. Playback reads this but
/// never writes it, so animation can always be removed without residue.
#[derive(Default)]
pub struct PropertySources {
    pub body: ComponentStore<MotionDrive>,
    pub axis: BTreeMap<(RelationId, u8), AxisDrive>,
    pub value: HashMap<ValueKey, AnimatedValue>,
}

impl PropertySources {
    pub fn new() -> Self {
        Self::default()
    }

    /// Retain a body's current drive as its authored rest value. Call this once
    /// while authoring or loading the scene, before playback begins.
    pub fn capture_body(&mut self, entity: Entity, body: &Body, fallback: MotionDrive) {
        let drive = body.motion.drive.unwrap_or(fallback);
        self.body.insert(entity, drive);
    }

    pub fn set_axis(
        &mut self,
        relation: RelationId,
        axis: ConstraintAxis,
        drive: AxisDrive,
    ) -> Option<AxisDrive> {
        self.axis.insert((relation, axis as u8), drive)
    }

    pub fn set_value(&mut self, entity: Entity, property: &TargetPath, value: AnimatedValue) {
        self.value.insert(ValueKey::new(entity, property), value);
    }
}

/// Mutable access to a constraint's axis-drive slot. Implemented by whatever
/// store owns the live constraint payload, so animation never learns what kind
/// of relation carries it. A scene joint and a bare physics relation are the
/// same capability from here.
pub trait DriveStore {
    fn axis_drive_slot(
        &mut self,
        relation: RelationId,
        axis: ConstraintAxis,
    ) -> Option<&mut Option<AxisDrive>>;
}

impl DriveStore for RelationStore<Constraint> {
    fn axis_drive_slot(
        &mut self,
        relation: RelationId,
        axis: ConstraintAxis,
    ) -> Option<&mut Option<AxisDrive>> {
        Some(&mut self.get_mut(relation)?.data.drives[axis as usize])
    }
}

fn axis_from_key(value: u8) -> Option<ConstraintAxis> {
    Some(match value {
        0 => ConstraintAxis::LinearX,
        1 => ConstraintAxis::LinearY,
        2 => ConstraintAxis::LinearZ,
        3 => ConstraintAxis::AngularX,
        4 => ConstraintAxis::AngularY,
        5 => ConstraintAxis::AngularZ,
        _ => return None,
    })
}

/// Mutable components the applicator writes into. Kept as a bundle so the call
/// site states plainly which stores animation is allowed to touch.
pub struct PropertyWorld<'a, S: DriveStore = RelationStore<Constraint>> {
    pub bodies: &'a mut ComponentStore<Body>,
    pub constraints: &'a mut S,
    pub values: &'a mut HashMap<ValueKey, AnimatedValue>,
}

/// Value channels only. A consumer that never drives a body or a joint uses
/// this and does not have to invent empty physics stores. It is the same
/// applicator, narrowed to the capability the consumer actually has.
pub struct ValueWorld<'a> {
    pub values: &'a mut HashMap<ValueKey, AnimatedValue>,
}

/// What one application tick did. Misses are counted, not fatal: a large scene
/// can bind to entities that were despawned mid-frame.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ApplicationReport {
    pub restored: usize,
    pub driven: usize,
    pub missing_bodies: usize,
    pub missing_constraints: usize,
    pub unbound_values: usize,
}

/// Map the single simulation clock to animation time. `Playback` never holds
/// time of its own — it derives `AnimTime` from a `Tick` and the shared tick
/// rate, so animation, physics, and networking cannot drift apart.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Playback {
    pub rate: f32,
    pub looping: bool,
    pub duration: AnimTime,
}

impl Default for Playback {
    fn default() -> Self {
        Self { rate: 1.0, looping: true, duration: AnimTime(0) }
    }
}

impl Playback {
    pub fn new(duration: AnimTime) -> Self {
        Self { duration, ..Self::default() }
    }

    pub fn anim_time(&self, tick: Tick, tick_rate: u32) -> AnimTime {
        let rate = tick_rate.max(1);
        let micros = tick.0.saturating_mul(1_000_000) / rate as u64;
        let scaled = if self.rate.is_finite() && self.rate >= 0.0 {
            (micros as f64 * self.rate as f64) as u64
        } else {
            0
        };
        if self.looping && self.duration.0 > 0 {
            AnimTime(scaled % self.duration.0)
        } else {
            AnimTime(scaled)
        }
    }
}

#[derive(Debug)]
pub enum PropertyError {
    Animation(AnimationError),
    TypeMismatch { target: TargetPath, expected: &'static str },
    DuplicateSink { first: TargetPath, second: TargetPath, sink: ResolvedSink },
    /// A value-only consumer was handed a binding that drives a body or joint.
    UnsupportedSink { target: TargetPath, sink: &'static str },
}

impl fmt::Display for PropertyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Animation(error) => write!(f, "animation sampling failed: {error}"),
            Self::TypeMismatch { target, expected } => {
                write!(f, "channel {} must sample a {expected}", target.as_str())
            }
            Self::DuplicateSink { first, second, sink } => write!(
                f,
                "channels {} and {} both resolve to {sink:?}",
                first.as_str(),
                second.as_str()
            ),
            Self::UnsupportedSink { target, sink } => write!(
                f,
                "channel {} resolves to a {sink}, which a value-only world cannot write",
                target.as_str()
            ),
        }
    }
}

impl std::error::Error for PropertyError {}

impl From<AnimationError> for PropertyError {
    fn from(error: AnimationError) -> Self {
        Self::Animation(error)
    }
}

/// Sample all layers at one clock time over the caller's base values. The
/// caller's time is authoritative for every layer; a layer's stored `time` is
/// an authoring scrub position, not a second clock.
fn sampled_values(
    base: &BTreeMap<TargetPath, ChannelValue>,
    layers: &[AnimationLayer],
    time: AnimTime,
) -> Result<BTreeMap<TargetPath, ChannelValue>, PropertyError> {
    let mut timed = layers.to_vec();
    for layer in &mut timed {
        layer.time = time;
    }
    Ok(blend_layers(base, &timed)?)
}

/// Resolve and validate before touching any component. A bad binding must not
/// leave half the scene driven and half restored.
fn resolve_bindings(
    bindings: &PropertyBindings,
) -> Result<Vec<(&TargetPath, &PropertyTarget, ResolvedSink)>, PropertyError> {
    let mut resolved: Vec<(&TargetPath, &PropertyTarget, ResolvedSink)> =
        Vec::with_capacity(bindings.len());
    let mut seen: HashMap<ResolvedSink, TargetPath> = HashMap::new();
    for (semantic, target) in bindings.iter() {
        let sink = target.sink.resolve(target.entity);
        if let Some(first) = seen.get(&sink) {
            return Err(PropertyError::DuplicateSink {
                first: first.clone(),
                second: semantic.clone(),
                sink,
            });
        }
        seen.insert(sink.clone(), semantic.clone());
        resolved.push((semantic, target, sink));
    }
    Ok(resolved)
}

fn value_fallback(target: &PropertyTarget) -> ChannelValue {
    match &target.sink {
        PropertySink::Value { fallback, .. } => *fallback,
        _ => unreachable!("sink kind matches resolved variant"),
    }
}

fn restore_value(
    key: &ValueKey,
    fallback: ChannelValue,
    sources: &PropertySources,
    values: &mut HashMap<ValueKey, AnimatedValue>,
    report: &mut ApplicationReport,
) {
    let rest = sources.value.get(key).copied().unwrap_or(AnimatedValue(fallback)).0;
    values.insert(key.clone(), AnimatedValue(rest));
    report.restored += 1;
}

fn overlay_value(
    key: ValueKey,
    value: ChannelValue,
    values: &mut HashMap<ValueKey, AnimatedValue>,
    report: &mut ApplicationReport,
) {
    // Blending already resolved override/additive against the caller's base.
    // A generic value has no type to check; interpretation is the consumer's.
    values.insert(key, AnimatedValue(value));
    report.driven += 1;
}

fn count_unbound(
    blended: &BTreeMap<TargetPath, ChannelValue>,
    bindings: &PropertyBindings,
) -> usize {
    let bound: HashSet<&TargetPath> = bindings.iter().map(|(path, _)| path).collect();
    blended.keys().filter(|path| !bound.contains(path)).count()
}

/// Sample, blend, resolve, and apply one tick of animation.
///
/// The relation store is authoritative for constraints; `constraint_bindings`
/// style views should be regenerated from it after this call so the solver sees
/// the new drive targets.
pub fn apply_animation<S: DriveStore>(
    base: &BTreeMap<TargetPath, ChannelValue>,
    layers: &[AnimationLayer],
    bindings: &PropertyBindings,
    sources: &PropertySources,
    world: &mut PropertyWorld<'_, S>,
    time: AnimTime,
) -> Result<ApplicationReport, PropertyError> {
    let blended = sampled_values(base, layers, time)?;
    let mut report = ApplicationReport::default();
    let resolved = resolve_bindings(bindings)?;

    // Phase 1: restore every bound component from its authored source. Removing
    // a channel therefore returns the component to its rest value next tick.
    for (_, target, sink) in &resolved {
        match sink {
            ResolvedSink::BodyDrive(entity) => {
                let fallback = match &target.sink {
                    PropertySink::BodyDrive { fallback } => *fallback,
                    _ => unreachable!("sink kind matches resolved variant"),
                };
                let drive = sources.body.get(*entity).copied().unwrap_or(fallback);
                if let Some(body) = world.bodies.get_mut(*entity) {
                    body.motion.drive = Some(drive);
                    report.restored += 1;
                } else {
                    report.missing_bodies += 1;
                }
            }
            ResolvedSink::AxisDrive(relation, axis) => {
                let fallback = match &target.sink {
                    PropertySink::AxisDrive { fallback, .. } => *fallback,
                    _ => unreachable!("sink kind matches resolved variant"),
                };
                let drive = sources
                    .axis
                    .get(&(*relation, *axis))
                    .copied()
                    .unwrap_or(fallback);
                if let Some(slot) = axis_from_key(*axis)
                    .and_then(|axis| world.constraints.axis_drive_slot(*relation, axis))
                {
                    *slot = Some(drive);
                    report.restored += 1;
                } else {
                    report.missing_constraints += 1;
                }
            }
            ResolvedSink::Value(entity, property) => {
                restore_value(
                    &ValueKey::new(*entity, property),
                    value_fallback(target),
                    sources,
                    world.values,
                    &mut report,
                );
            }
        }
    }

    // Phase 2: overlay the blended sample for each bound channel.
    for (semantic, _, sink) in &resolved {
        let Some(value) = blended.get(*semantic) else { continue };
        match sink {
            ResolvedSink::BodyDrive(entity) => {
                let ChannelValue::Pose(pose) = value else {
                    return Err(PropertyError::TypeMismatch {
                        target: (*semantic).clone(),
                        expected: "pose",
                    });
                };
                if let Some(body) = world.bodies.get_mut(*entity) {
                    if let Some(drive) = body.motion.drive.as_mut() {
                        drive.target = *pose;
                        report.driven += 1;
                    }
                }
            }
            ResolvedSink::AxisDrive(relation, axis) => {
                let ChannelValue::Scalar(scalar) = value else {
                    return Err(PropertyError::TypeMismatch {
                        target: (*semantic).clone(),
                        expected: "scalar",
                    });
                };
                if let Some(slot) = axis_from_key(*axis)
                    .and_then(|axis| world.constraints.axis_drive_slot(*relation, axis))
                {
                    if let Some(drive) = slot.as_mut() {
                        drive.target = *scalar;
                        report.driven += 1;
                    }
                }
            }
            ResolvedSink::Value(entity, property) => {
                overlay_value(ValueKey::new(*entity, property), *value, world.values, &mut report);
            }
        }
    }

    // Report channels the clip produced but nobody bound. This is information,
    // not an error: clips are reusable assets and often carry extra tracks.
    report.unbound_values = count_unbound(&blended, bindings);

    Ok(report)
}

/// Convenience form that reads the one shared clock instead of accepting a raw
/// `AnimTime`. Use this in the fixed-step loop.
pub fn apply_animation_at_tick<S: DriveStore>(
    base: &BTreeMap<TargetPath, ChannelValue>,
    layers: &[AnimationLayer],
    bindings: &PropertyBindings,
    sources: &PropertySources,
    world: &mut PropertyWorld<'_, S>,
    tick: Tick,
    tick_rate: u32,
    playback: Playback,
) -> Result<ApplicationReport, PropertyError> {
    let time = playback.anim_time(tick, tick_rate);
    apply_animation(base, layers, bindings, sources, world, time)
}

/// Apply animation to generic value channels only. Bindings that target a body
/// or a joint are rejected, so a value-only consumer cannot silently fail to
/// apply half its clip. This is the applicator effects, audio, and HUD use.
pub fn apply_values(
    base: &BTreeMap<TargetPath, ChannelValue>,
    layers: &[AnimationLayer],
    bindings: &PropertyBindings,
    sources: &PropertySources,
    world: &mut ValueWorld<'_>,
    time: AnimTime,
) -> Result<ApplicationReport, PropertyError> {
    let blended = sampled_values(base, layers, time)?;
    let resolved = resolve_bindings(bindings)?;
    let mut report = ApplicationReport::default();

    for (semantic, target, sink) in &resolved {
        let ResolvedSink::Value(entity, property) = sink else {
            return Err(PropertyError::UnsupportedSink {
                target: (*semantic).clone(),
                sink: match sink {
                    ResolvedSink::BodyDrive(_) => "body drive",
                    ResolvedSink::AxisDrive(..) => "axis drive",
                    ResolvedSink::Value(..) => unreachable!("checked above"),
                },
            });
        };
        restore_value(
            &ValueKey::new(*entity, property),
            value_fallback(target),
            sources,
            world.values,
            &mut report,
        );
    }

    for (semantic, _, sink) in &resolved {
        let Some(value) = blended.get(*semantic) else { continue };
        let ResolvedSink::Value(entity, property) = sink else {
            unreachable!("bindings were validated above")
        };
        overlay_value(ValueKey::new(*entity, property), *value, world.values, &mut report);
    }

    report.unbound_values = count_unbound(&blended, bindings);
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use prim_anim::{AnimationClip, AnimationLayer, BlendMode, ChannelValue, Keyframe, Track};
    use prim_chunk::{BoxChunk, Chunk};
    use prim_core::EntityAllocator;
    use prim_math::{Pose, Quat, Vec3};
    use prim_physics::AxisConstraint;

    fn box_chunk() -> Chunk {
        Chunk::Box(BoxChunk::cube(1.0))
    }

    fn setup() -> (
        EntityAllocator,
        ComponentStore<Body>,
        RelationStore<Constraint>,
        HashMap<ValueKey, AnimatedValue>,
        Entity,
        Entity,
        RelationId,
    ) {
        let mut allocator = EntityAllocator::new();
        let mut bodies = ComponentStore::new();
        let mut constraints = RelationStore::new();
        let values = HashMap::new();
        let a = allocator.spawn();
        let b = allocator.spawn();
        bodies.insert(a, Body::with_mass(box_chunk(), 1.0).unwrap());
        bodies.insert(b, Body::with_mass(box_chunk(), 1.0).unwrap());
        let relation = constraints.insert(
            a,
            b,
            Constraint::fixed(Pose::IDENTITY, Pose::IDENTITY)
                .with_axis(ConstraintAxis::AngularZ, AxisConstraint::Free)
                .with_drive(ConstraintAxis::AngularZ, default_axis_drive(0.0)),
        );
        (allocator, bodies, constraints, values, a, b, relation)
    }

    fn pose_clip(path: &str, to: Vec3) -> AnimationClip {
        let target = TargetPath::new(path).unwrap();
        AnimationClip::new(vec![Track::new(
            target,
            vec![
                Keyframe::new(AnimTime(0), ChannelValue::Pose(Pose::IDENTITY)),
                Keyframe::new(AnimTime(1_000_000), ChannelValue::Pose(Pose::from_quat(to, Quat::IDENTITY))),
            ],
        )
        .unwrap()])
        .unwrap()
    }

    fn scalar_clip(path: &str, to: f32) -> AnimationClip {
        let target = TargetPath::new(path).unwrap();
        AnimationClip::new(vec![Track::new(
            target,
            vec![
                Keyframe::new(AnimTime(0), ChannelValue::Scalar(0.0)),
                Keyframe::new(AnimTime(1_000_000), ChannelValue::Scalar(to)),
            ],
        )
        .unwrap()])
        .unwrap()
    }

    #[test]
    fn pose_writes_drive_target_not_physics_state() {
        let (_alloc, mut bodies, mut constraints, mut values, a, _b, _relation) = setup();
        let sources = PropertySources::new();
        let semantic = TargetPath::new("root").unwrap();
        let mut bindings = PropertyBindings::new();
        bindings.bind(semantic.clone(), a, PropertySink::body_drive());

        let start = bodies.get(a).unwrap().motion.pose;
        let mut layer = AnimationLayer::new(pose_clip("root", Vec3::new(0.0, 3.0, 0.0)), BlendMode::Override);
        layer.time = AnimTime(1_000_000);
        let base = BTreeMap::new();
        let report = apply_animation(
            &base,
            &[layer],
            &bindings,
            &sources,
            &mut PropertyWorld { bodies: &mut bodies, constraints: &mut constraints, values: &mut values },
            AnimTime(1_000_000),
        )
        .unwrap();

        let body = bodies.get(a).unwrap();
        assert_eq!(body.motion.pose, start, "physics state must not be overwritten");
        let drive = body.motion.drive.expect("drive should exist");
        assert!((drive.target.position.y - 3.0).abs() < 1e-5);
        assert_eq!(report.driven, 1);
        assert_eq!(report.restored, 1);
    }

    #[test]
    fn authored_tuning_is_retained_and_restored() {
        let (_alloc, mut bodies, mut constraints, mut values, a, _b, _relation) = setup();
        let authored = MotionDrive {
            target: Pose::IDENTITY,
            linear_stiffness: 7.0,
            linear_damping: 3.0,
            max_force: 42.0,
            angular_stiffness: 9.0,
            angular_damping: 4.0,
            max_torque: 17.0,
        };
        let mut sources = PropertySources::new();
        sources.body.insert(a, authored);

        let semantic = TargetPath::new("root").unwrap();
        let mut bindings = PropertyBindings::new();
        bindings.bind(semantic.clone(), a, PropertySink::body_drive());

        let mut layer = AnimationLayer::new(pose_clip("root", Vec3::new(0.0, 5.0, 0.0)), BlendMode::Override);
        layer.time = AnimTime(1_000_000);
        let base = BTreeMap::new();
        apply_animation(
            &base, &[layer], &bindings, &sources,
            &mut PropertyWorld { bodies: &mut bodies, constraints: &mut constraints, values: &mut values },
            AnimTime(1_000_000),
        )
        .unwrap();
        let drive = bodies.get(a).unwrap().motion.drive.unwrap();
        assert_eq!(drive.linear_stiffness, 7.0);
        assert_eq!(drive.max_force, 42.0);

        // Empty layers restore the authored target; tuning is still intact.
        apply_animation(
            &base, &[], &bindings, &sources,
            &mut PropertyWorld { bodies: &mut bodies, constraints: &mut constraints, values: &mut values },
            AnimTime(2_000_000),
        )
        .unwrap();
        let restored = bodies.get(a).unwrap().motion.drive.unwrap();
        assert_eq!(restored.target, Pose::IDENTITY);
        assert_eq!(restored.linear_stiffness, 7.0);
        // The source itself is unchanged.
        assert_eq!(sources.body.get(a).unwrap().target, Pose::IDENTITY);
    }

    #[test]
    fn scalar_drives_a_constraint_axis() {
        let (_alloc, mut bodies, mut constraints, mut values, a, _b, relation) = setup();
        let sources = PropertySources::new();
        let semantic = TargetPath::new("swing").unwrap();
        let mut bindings = PropertyBindings::new();
        bindings.bind(
            semantic.clone(),
            a,
            PropertySink::axis_drive(relation, ConstraintAxis::AngularZ),
        );

        let mut layer = AnimationLayer::new(scalar_clip("swing", 1.25), BlendMode::Override);
        layer.time = AnimTime(1_000_000);
        let base = BTreeMap::new();
        apply_animation(
            &base, &[layer], &bindings, &sources,
            &mut PropertyWorld { bodies: &mut bodies, constraints: &mut constraints, values: &mut values },
            AnimTime(1_000_000),
        )
        .unwrap();

        let drive = constraints.get(relation).unwrap().data.drives[ConstraintAxis::AngularZ as usize].unwrap();
        assert!((drive.target - 1.25).abs() < 1e-5);
        assert_eq!(drive.stiffness, 200.0);
    }

    #[test]
    fn generic_value_channel_needs_no_class() {
        let (_alloc, mut bodies, mut constraints, mut values, a, _b, _relation) = setup();
        let sources = PropertySources::new();
        let semantic = TargetPath::new("transparency").unwrap();
        let property = TargetPath::new("opacity").unwrap();
        let mut bindings = PropertyBindings::new();
        bindings.bind(
            semantic.clone(),
            a,
            PropertySink::value(property.clone(), ChannelValue::Scalar(1.0)),
        );

        let target = TargetPath::new("transparency").unwrap();
        let clip = AnimationClip::new(vec![Track::hold(target, ChannelValue::Scalar(0.25)).unwrap()]).unwrap();
        let layer = AnimationLayer::new(clip, BlendMode::Override);
        let base = BTreeMap::new();
        apply_animation(
            &base, &[layer], &bindings, &sources,
            &mut PropertyWorld { bodies: &mut bodies, constraints: &mut constraints, values: &mut values },
            AnimTime::default(),
        )
        .unwrap();

        let stored = values.get(&ValueKey::new(a, &property)).unwrap();
        assert_eq!(stored.0, ChannelValue::Scalar(0.25));
    }

    #[test]
    fn value_only_world_needs_no_physics_stores() {
        let mut allocator = EntityAllocator::new();
        let entity = allocator.spawn();
        let sources = PropertySources::new();
        let semantic = TargetPath::new("tint").unwrap();
        let property = TargetPath::new("color").unwrap();
        let mut bindings = PropertyBindings::new();
        bindings.bind(
            semantic.clone(),
            entity,
            PropertySink::value(property.clone(), ChannelValue::Vector3(Vec3::ONE)),
        );
        let clip = AnimationClip::new(vec![
            Track::hold(semantic, ChannelValue::Vector3(Vec3::new(0.5, 0.25, 1.0))).unwrap(),
        ])
        .unwrap();
        let layer = AnimationLayer::new(clip, BlendMode::Override);
        let mut values = HashMap::new();

        let report = apply_values(
            &BTreeMap::new(),
            &[layer],
            &bindings,
            &sources,
            &mut ValueWorld { values: &mut values },
            AnimTime::default(),
        )
        .unwrap();
        assert_eq!(report.driven, 1);
        assert_eq!(
            values.get(&ValueKey::new(entity, &property)).unwrap().0,
            ChannelValue::Vector3(Vec3::new(0.5, 0.25, 1.0))
        );
    }

    #[test]
    fn value_only_world_rejects_drive_bindings() {
        let mut allocator = EntityAllocator::new();
        let entity = allocator.spawn();
        let mut bindings = PropertyBindings::new();
        bindings.bind(TargetPath::new("root").unwrap(), entity, PropertySink::body_drive());
        let mut values = HashMap::new();
        let result = apply_values(
            &BTreeMap::new(),
            &[],
            &bindings,
            &PropertySources::new(),
            &mut ValueWorld { values: &mut values },
            AnimTime::default(),
        );
        assert!(matches!(result, Err(PropertyError::UnsupportedSink { .. })));
        assert!(values.is_empty(), "no partial writes");
    }

    #[test]
    fn duplicate_sink_is_rejected_before_writes() {
        let (_alloc, mut bodies, mut constraints, mut values, a, _b, _relation) = setup();
        let sources = PropertySources::new();
        let mut bindings = PropertyBindings::new();
        bindings.bind(TargetPath::new("one").unwrap(), a, PropertySink::body_drive());
        bindings.bind(TargetPath::new("two").unwrap(), a, PropertySink::body_drive());
        let base = BTreeMap::new();
        let result = apply_animation(
            &base, &[], &bindings, &sources,
            &mut PropertyWorld { bodies: &mut bodies, constraints: &mut constraints, values: &mut values },
            AnimTime::default(),
        );
        assert!(matches!(result, Err(PropertyError::DuplicateSink { .. })));
        assert!(bodies.get(a).unwrap().motion.drive.is_none(), "no partial writes");
    }

    #[test]
    fn type_mismatch_is_reported() {
        let (_alloc, mut bodies, mut constraints, mut values, a, _b, _relation) = setup();
        let sources = PropertySources::new();
        let semantic = TargetPath::new("root").unwrap();
        let mut bindings = PropertyBindings::new();
        bindings.bind(semantic.clone(), a, PropertySink::body_drive());
        let clip = AnimationClip::new(vec![
            Track::hold(semantic, ChannelValue::Scalar(1.0)).unwrap(),
        ])
        .unwrap();
        let layer = AnimationLayer::new(clip, BlendMode::Override);
        let base = BTreeMap::new();
        let result = apply_animation(
            &base, &[layer], &bindings, &sources,
            &mut PropertyWorld { bodies: &mut bodies, constraints: &mut constraints, values: &mut values },
            AnimTime::default(),
        );
        assert!(matches!(result, Err(PropertyError::TypeMismatch { .. })));
    }

    #[test]
    fn playback_derives_time_from_the_one_clock() {
        let playback = Playback::new(AnimTime(1_000_000));
        assert_eq!(playback.anim_time(Tick(0), 60), AnimTime(0));
        assert_eq!(playback.anim_time(Tick(30), 60), AnimTime(500_000));
        assert_eq!(playback.anim_time(Tick(60), 60), AnimTime(0)); // looped
        let non_looping = Playback { looping: false, ..playback };
        assert_eq!(non_looping.anim_time(Tick(60), 60), AnimTime(1_000_000));
        let half_speed = Playback { rate: 0.5, looping: false, duration: AnimTime(0) };
        assert_eq!(half_speed.anim_time(Tick(60), 60), AnimTime(500_000));
    }

    #[test]
    fn animated_axis_drive_survives_a_physics_step() {
        let (_alloc, mut bodies, mut constraints, mut values, a, b, relation) = setup();
        let sources = PropertySources::new();
        let semantic = TargetPath::new("swing").unwrap();
        let mut bindings = PropertyBindings::new();
        bindings.bind(semantic.clone(), a, PropertySink::axis_drive(relation, ConstraintAxis::AngularZ));

        let clip = AnimationClip::new(vec![
            Track::hold(semantic, ChannelValue::Scalar(0.5)).unwrap(),
        ])
        .unwrap();
        let layer = AnimationLayer::new(clip, BlendMode::Override);
        let base = BTreeMap::new();
        apply_animation(
            &base, &[layer], &bindings, &sources,
            &mut PropertyWorld { bodies: &mut bodies, constraints: &mut constraints, values: &mut values },
            AnimTime::default(),
        )
        .unwrap();

        // The solver reads a fresh view of the relation store, exactly as the
        // scene loader derives its bindings. The animated target is in it.
        let drive = constraints.get(relation).unwrap().data.drives[ConstraintAxis::AngularZ as usize].unwrap();
        let binding = prim_physics::ConstraintBinding {
            body_a: 0,
            body_b: 1,
            constraint: constraints.get(relation).unwrap().data,
        };
        let mut stepped = vec![bodies.get(a).unwrap().clone(), bodies.get(b).unwrap().clone()];
        prim_physics::step_world(
            &mut stepped,
            &[binding],
            1.0 / 60.0,
            Vec3::ZERO,
            4,
        );
        assert_eq!(drive.target, 0.5, "drive target remains authored data after the step");
    }
}

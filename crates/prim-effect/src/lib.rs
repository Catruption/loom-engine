//! The consumer half of capability-routed presentation: temporary entity
//! compositions that read animated channels and die with their owner.
//!
//! There is no particle class here. An effect is a retained [`EffectDefinition`]
//! (a generic shape, an animation clip, and a map from generic values to render
//! aspects) plus derived instances. An instance is an ordinary entity whose
//! channels are written by `prim-property` and read by [`EffectRuntime::presentations`].
//! The runtime never touches a renderer or a GPU; it produces backend-neutral
//! data that any renderer can consume.
//!
//! Lifetimes are structural, not flags. Every instance is opened as a child of a
//! [`LifecycleId`]; closing that lifecycle (directly, by expiry, or because a
//! parent cutscene closed) runs cleanups that remove its channels. A cutscene
//! cancelled halfway cannot leave an effect stuck on screen.

use prim_anim::{
    AnimationClip, AnimationLayer, AnimTime, BlendMode, ChannelValue, MotionSource, TargetPath,
    Track,
};
use prim_chunk::Chunk;
use prim_core::{Entity, EntityAllocator, LifecycleStore, Tick};
use prim_math::{Pose, Quat, Vec3};
use prim_physics::{Contact, RayHit};
use prim_property::{
    apply_values, AnimatedValue, PropertyBindings, PropertySink, PropertySources, ValueKey,
    ValueWorld,
};
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;
use std::rc::Rc;

pub use prim_core::LifecycleId;
pub use prim_property::{PropertyError, ValueKey as EffectValueKey};

/// Stable authored identity of an effect source.
pub type EffectId = u64;

/// A handle to one derived instance. Not an entity: an entity can be recycled,
/// a handle identifies one birth of an effect.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct EffectHandle(pub u64);

/// How a renderer interprets one generic animated value. These are aspects of
/// presentation, not kinds of effect. Nothing here says "particle", "smoke",
/// or "fire".
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RenderAspect {
    Opacity,
    Scale,
    Color,
    /// A local offset from the world origin the effect was spawned at.
    Pose,
}

/// One generic channel of an effect. `semantic` names a clip track;
/// `property` names the `AnimatedValue` key a renderer reads. Keeping them
/// separate lets one clip drive several instances with different properties.
#[derive(Clone, Debug, PartialEq)]
pub struct EffectChannel {
    pub semantic: TargetPath,
    pub property: TargetPath,
    pub fallback: ChannelValue,
    pub aspect: RenderAspect,
}

/// Retained source. Instances are derived views of this data; playback never
/// mutates it, so an effect can be replayed from the same authored state.
#[derive(Clone, Debug)]
pub struct EffectDefinition {
    pub id: EffectId,
    pub name: String,
    pub shape: Chunk,
    pub base_color: [u8; 3],
    /// Microseconds on the shared clock. Zero means "until explicitly closed".
    pub lifetime: AnimTime,
    pub channels: Vec<EffectChannel>,
    pub clip: AnimationClip,
}

/// Authoring errors caught before an instance can exist. A mistyped channel
/// silently falling back to its rest value is worse than a load failure.
#[derive(Debug)]
pub enum EffectError {
    ChannelType {
        definition: String,
        property: String,
        aspect: RenderAspect,
        expected: &'static str,
    },
    MissingTrack {
        definition: String,
        property: String,
    },
    DuplicateProperty {
        definition: String,
        property: String,
    },
}

impl fmt::Display for EffectError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ChannelType { definition, property, aspect, expected } => write!(
                f,
                "effect {definition}: channel {property} ({aspect:?}) must be {expected}"
            ),
            Self::MissingTrack { definition, property } => {
                write!(f, "effect {definition}: no clip track feeds channel {property}")
            }
            Self::DuplicateProperty { definition, property } => {
                write!(f, "effect {definition}: property {property} is bound twice")
            }
        }
    }
}

impl std::error::Error for EffectError {}

fn expected_type(aspect: RenderAspect) -> &'static str {
    match aspect {
        RenderAspect::Opacity => "a scalar",
        RenderAspect::Scale => "a scalar or vector3",
        RenderAspect::Color => "a vector3",
        RenderAspect::Pose => "a pose",
    }
}

fn type_matches(value: ChannelValue, aspect: RenderAspect) -> bool {
    match aspect {
        RenderAspect::Opacity => matches!(value, ChannelValue::Scalar(_)),
        RenderAspect::Scale => {
            matches!(value, ChannelValue::Scalar(_) | ChannelValue::Vector3(_))
        }
        RenderAspect::Color => matches!(value, ChannelValue::Vector3(_)),
        RenderAspect::Pose => matches!(value, ChannelValue::Pose(_)),
    }
}

fn track_values(track: &Track) -> Vec<ChannelValue> {
    match track.source() {
        MotionSource::Hold(value) => vec![*value],
        MotionSource::Linear { from, to, .. } => vec![*from, *to],
        MotionSource::Keys(keys) => keys.iter().map(|key| key.value).collect(),
    }
}

impl EffectDefinition {
    /// Check that every channel has a track, a single owner, and values the
    /// renderer knows how to interpret. Cheap enough to run once at load.
    pub fn validate(&self) -> Result<(), EffectError> {
        let mut seen: HashSet<String> = HashSet::new();
        for channel in &self.channels {
            let property = channel.property.as_str().to_string();
            if !seen.insert(property.clone()) {
                return Err(EffectError::DuplicateProperty {
                    definition: self.name.clone(),
                    property,
                });
            }
            if !type_matches(channel.fallback, channel.aspect) {
                return Err(EffectError::ChannelType {
                    definition: self.name.clone(),
                    property,
                    aspect: channel.aspect,
                    expected: expected_type(channel.aspect),
                });
            }
            let track = self
                .clip
                .tracks()
                .iter()
                .find(|track| track.target == channel.semantic)
                .ok_or_else(|| EffectError::MissingTrack {
                    definition: self.name.clone(),
                    property: property.clone(),
                })?;
            for value in track_values(track) {
                if !type_matches(value, channel.aspect) {
                    return Err(EffectError::ChannelType {
                        definition: self.name.clone(),
                        property,
                        aspect: channel.aspect,
                        expected: expected_type(channel.aspect),
                    });
                }
            }
        }
        Ok(())
    }
}

/// Where an effect was born. World records stay world records; the runtime
/// never invents a particle position, it derives one from the event site.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum EffectOrigin {
    At(Pose),
    Contact(Contact),
    RayHit(RayHit),
}

fn surface_rotation(normal: Vec3) -> Quat {
    let normal = normal.normalize_or_zero();
    if normal.length_squared() > 1.0e-8 {
        Quat::from_rotation_arc(Vec3::Y, normal)
    } else {
        Quat::IDENTITY
    }
}

impl EffectOrigin {
    pub fn pose(self) -> Pose {
        match self {
            Self::At(pose) => pose,
            Self::Contact(contact) => {
                Pose::from_quat(contact.point, surface_rotation(contact.normal))
            }
            Self::RayHit(hit) => Pose::from_quat(hit.position, surface_rotation(hit.normal)),
        }
    }
}

/// Backend-neutral presentation state. This is what the renderer reads. It is
/// derived fresh each frame from live channels; no presentation state is stored
/// on the effect entity.
#[derive(Clone, Debug, PartialEq)]
pub struct EffectPresentation {
    pub handle: EffectHandle,
    pub entity: Entity,
    pub shape: Chunk,
    pub color: [u8; 3],
    /// 0..1, read from an `Opacity` channel.
    pub opacity: f32,
    /// Read from a `Scale` channel.
    pub scale: Vec3,
    /// World origin plus any local `Pose` offset.
    pub pose: Pose,
}

struct EffectInstance {
    entity: Entity,
    definition: EffectId,
    lifecycle: LifecycleId,
    spawn_tick: Tick,
    origin: EffectOrigin,
    layer: AnimationLayer,
    bindings: PropertyBindings,
    sources: PropertySources,
}

/// What one step did. Misses stay reports, not panics: a scene can close an
/// owner mid-frame and the next step simply drops its effects.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StepReport {
    pub live: usize,
    pub expired: usize,
    pub driven: usize,
}

/// Owns effect sources, live instances, and their channels. Not `Send` because
/// cleanups share the channel map through `Rc<RefCell<_>>`; the simulation loop
/// is single-threaded by design.
pub struct EffectRuntime {
    allocator: EntityAllocator,
    lifecycles: LifecycleStore,
    definitions: HashMap<EffectId, EffectDefinition>,
    instances: Vec<EffectInstance>,
    handles: HashMap<EffectHandle, LifecycleId>,
    next_handle: u64,
    values: Rc<RefCell<HashMap<ValueKey, AnimatedValue>>>,
    tick_rate: u32,
}

fn elapsed_micros(tick: Tick, spawn: Tick, rate: u64) -> u64 {
    tick.0.saturating_sub(spawn.0).saturating_mul(1_000_000) / rate
}

impl EffectRuntime {
    pub fn new(tick_rate: u32) -> Self {
        Self {
            allocator: EntityAllocator::new(),
            lifecycles: LifecycleStore::new(),
            definitions: HashMap::new(),
            instances: Vec::new(),
            handles: HashMap::new(),
            next_handle: 1,
            values: Rc::new(RefCell::new(HashMap::new())),
            tick_rate: tick_rate.max(1),
        }
    }

    /// Retain an authored source after validating its channel types and track
    /// coverage. Returns its id so callers can emit by data rather than by type.
    pub fn define(&mut self, definition: EffectDefinition) -> Result<EffectId, EffectError> {
        definition.validate()?;
        let id = definition.id;
        self.definitions.insert(id, definition);
        Ok(id)
    }

    pub fn definition(&self, id: EffectId) -> Option<&EffectDefinition> {
        self.definitions.get(&id)
    }

    /// Open a lifecycle an effect can be parented to (a cutscene, a tool swing,
    /// a weapon). Closing it cascades to every child effect.
    pub fn open_lifecycle(&mut self, parent: Option<LifecycleId>) -> LifecycleId {
        self.lifecycles.open(parent)
    }

    pub fn close_lifecycle(&mut self, id: LifecycleId) {
        self.lifecycles.close(id);
    }

    /// Spawn one derived instance at a world event site. The clip's tracks are
    /// bound to generic value channels on the new entity; each authored
    /// fallback is retained so removing the clip restores the rest value.
    pub fn emit(
        &mut self,
        definition: EffectId,
        origin: EffectOrigin,
        parent: Option<LifecycleId>,
        tick: Tick,
    ) -> Option<EffectHandle> {
        let definition = self.definitions.get(&definition)?.clone();
        let entity = self.allocator.spawn();
        let lifecycle = self.lifecycles.open(parent);

        let mut bindings = PropertyBindings::new();
        let mut sources = PropertySources::new();
        let mut keys = Vec::with_capacity(definition.channels.len());
        for channel in &definition.channels {
            bindings.bind(
                channel.semantic.clone(),
                entity,
                PropertySink::value(channel.property.clone(), channel.fallback),
            );
            sources.set_value(entity, &channel.property, AnimatedValue(channel.fallback));
            keys.push(ValueKey::new(entity, &channel.property));
        }

        // The lifecycle owns the channels. When it closes, the cleanup runs
        // immediately even if the instance list has not been swept yet.
        let shared = Rc::clone(&self.values);
        self.lifecycles.on_close(
            lifecycle,
            Box::new(move || {
                let mut values = shared.borrow_mut();
                for key in keys {
                    values.remove(&key);
                }
            }),
        );

        let handle = EffectHandle(self.next_handle);
        self.next_handle += 1;
        self.handles.insert(handle, lifecycle);
        self.instances.push(EffectInstance {
            entity,
            definition: definition.id,
            lifecycle,
            spawn_tick: tick,
            origin,
            layer: AnimationLayer::new(definition.clip, BlendMode::Override),
            bindings,
            sources,
        });
        Some(handle)
    }

    /// Close one instance. Its channels are removed now; its entity is
    /// despawned on the next step when the instance list is swept.
    pub fn close(&mut self, handle: EffectHandle) -> bool {
        match self.handles.remove(&handle) {
            Some(lifecycle) => {
                self.lifecycles.close(lifecycle);
                true
            }
            None => false,
        }
    }

    /// Advance all effects to `tick`, expire finished lifecycles, and apply
    /// animation through the shared applicator. No wall-clock input.
    pub fn step(&mut self, tick: Tick) -> Result<StepReport, PropertyError> {
        let rate = self.tick_rate as u64;
        let expired: Vec<LifecycleId> = self
            .instances
            .iter()
            .filter_map(|instance| {
                let lifetime = self.definitions.get(&instance.definition)?.lifetime;
                if lifetime.0 == 0 {
                    return None;
                }
                (elapsed_micros(tick, instance.spawn_tick, rate) >= lifetime.0)
                    .then_some(instance.lifecycle)
            })
            .collect();
        for lifecycle in expired {
            self.lifecycles.close(lifecycle);
        }

        // A closed parent can have closed children we did not expire ourselves.
        // `is_open` is the single liveness question; the cleanup already ran.
        let mut dropped = Vec::new();
        self.instances.retain(|instance| {
            if self.lifecycles.is_open(instance.lifecycle) {
                true
            } else {
                dropped.push((instance.entity, instance.lifecycle));
                false
            }
        });
        let expired_count = dropped.len();
        for (entity, lifecycle) in dropped {
            self.allocator.despawn(entity);
            self.handles.retain(|_, owner| *owner != lifecycle);
        }

        let mut report = StepReport {
            live: self.instances.len(),
            expired: expired_count,
            driven: 0,
        };

        for instance in &self.instances {
            let elapsed = elapsed_micros(tick, instance.spawn_tick, rate);
            let time = AnimTime(elapsed);
            let mut layer = instance.layer.clone();
            layer.time = time;
            let mut values = self.values.borrow_mut();
            let applied = apply_values(
                &BTreeMap::new(),
                &[layer],
                &instance.bindings,
                &instance.sources,
                &mut ValueWorld { values: &mut values },
                time,
            )?;
            report.driven += applied.driven;
        }
        Ok(report)
    }

    /// Read one channel directly. Useful for audio or gameplay consumers that
    /// want a value without a full presentation.
    pub fn channel(&self, entity: Entity, property: &TargetPath) -> Option<AnimatedValue> {
        self.values.borrow().get(&ValueKey::new(entity, property)).copied()
    }

    pub fn live_count(&self) -> usize {
        self.instances
            .iter()
            .filter(|instance| self.lifecycles.is_open(instance.lifecycle))
            .count()
    }

    /// Derive renderer input from live channels. This is the read side that
    /// was missing: an ordinary renderer turns each item into a mesh, using
    /// `opacity` as alpha, `color` as tint, `scale` as transform, and `pose` as
    /// placement. Nothing is cached, so a stopped effect cannot linger.
    pub fn presentations(&self) -> Vec<EffectPresentation> {
        let values = self.values.borrow();
        self.instances
            .iter()
            .filter(|instance| self.lifecycles.is_open(instance.lifecycle))
            .filter_map(|instance| {
                let definition = self.definitions.get(&instance.definition)?;
                let handle = self.handle_for(instance.lifecycle)?;
                let mut color = definition.base_color;
                let mut opacity = 1.0_f32;
                let mut scale = Vec3::ONE;
                let mut local_pose = Pose::IDENTITY;

                for channel in &definition.channels {
                    let key = ValueKey::new(instance.entity, &channel.property);
                    let value = values.get(&key).map(|value| value.0).unwrap_or(channel.fallback);
                    match channel.aspect {
                        RenderAspect::Opacity => {
                            if let ChannelValue::Scalar(value) = value {
                                opacity = value.clamp(0.0, 1.0);
                            }
                        }
                        RenderAspect::Scale => {
                            scale = match value {
                                ChannelValue::Scalar(value) => Vec3::splat(value),
                                ChannelValue::Vector3(value) => value,
                                _ => Vec3::ONE,
                            };
                        }
                        RenderAspect::Color => {
                            if let ChannelValue::Vector3(value) = value {
                                color = [
                                    (value.x.clamp(0.0, 1.0) * 255.0) as u8,
                                    (value.y.clamp(0.0, 1.0) * 255.0) as u8,
                                    (value.z.clamp(0.0, 1.0) * 255.0) as u8,
                                ];
                            }
                        }
                        RenderAspect::Pose => {
                            if let ChannelValue::Pose(pose) = value {
                                local_pose = pose;
                            }
                        }
                    }
                }

                let origin = instance.origin.pose();
                let pose = Pose::from_quat(
                    origin.position + local_pose.position,
                    origin.frame.to_quat() * local_pose.frame.to_quat(),
                );
                Some(EffectPresentation {
                    handle,
                    entity: instance.entity,
                    shape: definition.shape,
                    color,
                    opacity,
                    scale,
                    pose,
                })
            })
            .collect()
    }

    fn handle_for(&self, lifecycle: LifecycleId) -> Option<EffectHandle> {
        self.handles
            .iter()
            .find(|(_, owner)| **owner == lifecycle)
            .map(|(handle, _)| *handle)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use prim_anim::{Keyframe, Track};
    use prim_chunk::BoxChunk;

    /// A generic cube whose clip fades opacity and grows scale. Both channels
    /// are ordinary animated values; neither knows it belongs to an effect.
    fn fade_cube(id: EffectId) -> EffectDefinition {
        let fade = TargetPath::new("fade").unwrap();
        let grow = TargetPath::new("grow").unwrap();
        let clip = AnimationClip::new(vec![
            Track::new(
                fade.clone(),
                vec![
                    Keyframe::new(AnimTime(0), ChannelValue::Scalar(1.0)),
                    Keyframe::new(AnimTime(500_000), ChannelValue::Scalar(0.0)),
                ],
            )
            .unwrap(),
            Track::new(
                grow.clone(),
                vec![
                    Keyframe::new(AnimTime(0), ChannelValue::Scalar(0.2)),
                    Keyframe::new(AnimTime(500_000), ChannelValue::Scalar(1.5)),
                ],
            )
            .unwrap(),
        ])
        .unwrap();
        EffectDefinition {
            id,
            name: "fade-cube".into(),
            shape: Chunk::Box(BoxChunk::cube(0.2)),
            base_color: [200, 60, 40],
            lifetime: AnimTime(500_000),
            channels: vec![
                EffectChannel {
                    semantic: fade,
                    property: TargetPath::new("opacity").unwrap(),
                    fallback: ChannelValue::Scalar(1.0),
                    aspect: RenderAspect::Opacity,
                },
                EffectChannel {
                    semantic: grow,
                    property: TargetPath::new("scale").unwrap(),
                    fallback: ChannelValue::Scalar(1.0),
                    aspect: RenderAspect::Scale,
                },
            ],
            clip,
        }
    }

    #[test]
    fn effects_are_temporary_entities_with_channel_driven_presentation() {
        let mut runtime = EffectRuntime::new(60);
        runtime.define(fade_cube(1)).unwrap();
        let handle = runtime.emit(1, EffectOrigin::At(Pose::IDENTITY), None, Tick(0)).unwrap();

        let report = runtime.step(Tick(0)).unwrap();
        assert_eq!(report.live, 1);
        assert_eq!(report.driven, 2, "the applicator must feed the consumer");
        let first = runtime.presentations();
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].handle, handle);
        assert!((first[0].opacity - 1.0).abs() < 1e-5);
        assert!((first[0].scale.x - 0.2).abs() < 1e-5);

        runtime.step(Tick(15)).unwrap();
        let middle = runtime.presentations();
        assert!((middle[0].opacity - 0.5).abs() < 1e-4);
        assert!((middle[0].scale.x - 0.85).abs() < 1e-4);

        let report = runtime.step(Tick(31)).unwrap();
        assert_eq!(report.expired, 1);
        assert_eq!(report.live, 0);
        assert!(runtime.presentations().is_empty());
        assert_eq!(runtime.live_count(), 0);
    }

    #[test]
    fn parent_lifecycle_close_removes_effects_without_a_flag() {
        let mut runtime = EffectRuntime::new(60);
        runtime.define(fade_cube(2)).unwrap();
        let cutscene = runtime.open_lifecycle(None);
        runtime
            .emit(2, EffectOrigin::At(Pose::IDENTITY), Some(cutscene), Tick(0))
            .unwrap();
        runtime.step(Tick(0)).unwrap();
        let entity = runtime.presentations()[0].entity;
        let opacity = TargetPath::new("opacity").unwrap();
        assert_eq!(runtime.live_count(), 1);

        runtime.close_lifecycle(cutscene);
        assert!(runtime.channel(entity, &opacity).is_none(), "cleanup ran on close");
        assert!(runtime.presentations().is_empty(), "no stuck effect after cancel");
        let report = runtime.step(Tick(1)).unwrap();
        assert_eq!(report.expired, 1);
        assert_eq!(runtime.live_count(), 0);
    }

    #[test]
    fn contacts_and_ray_hits_are_world_origins() {
        let mut runtime = EffectRuntime::new(60);
        runtime.define(fade_cube(3)).unwrap();
        let contact = Contact {
            body_a: 0,
            body_b: 1,
            point: Vec3::new(1.0, 2.0, 3.0),
            normal: Vec3::Y,
            penetration: 0.0,
            normal_impulse: 4.0,
        };
        let hit = RayHit {
            body_index: 7,
            distance: 2.0,
            position: Vec3::new(4.0, 5.0, 6.0),
            normal: Vec3::Z,
        };
        runtime.emit(3, EffectOrigin::Contact(contact), None, Tick(0)).unwrap();
        runtime.emit(3, EffectOrigin::RayHit(hit), None, Tick(0)).unwrap();
        runtime.step(Tick(0)).unwrap();

        let presentations = runtime.presentations();
        assert_eq!(presentations.len(), 2);
        let at_contact = presentations
            .iter()
            .find(|item| (item.pose.position.x - 1.0).abs() < 1e-5)
            .unwrap();
        assert!((at_contact.pose.position.y - 2.0).abs() < 1e-5);
        let at_hit = presentations
            .iter()
            .find(|item| (item.pose.position.x - 4.0).abs() < 1e-5)
            .unwrap();
        assert!((at_hit.pose.position.z - 6.0).abs() < 1e-5);
    }

    #[test]
    fn definition_is_a_retained_source_not_mutated_by_playback() {
        let mut runtime = EffectRuntime::new(60);
        let source = fade_cube(4);
        let baseline = source.clone();
        runtime.define(source).unwrap();
        runtime.emit(4, EffectOrigin::At(Pose::IDENTITY), None, Tick(0)).unwrap();
        for tick in [0, 10, 20] {
            runtime.step(Tick(tick)).unwrap();
        }

        let retained = runtime.definition(4).unwrap();
        assert_eq!(retained.name, baseline.name);
        assert_eq!(retained.base_color, baseline.base_color);
        assert_eq!(retained.lifetime, baseline.lifetime);
        assert_eq!(retained.channels, baseline.channels);
        let sample = retained.clip.sample(AnimTime(0)).unwrap();
        assert_eq!(sample[0].1, ChannelValue::Scalar(1.0));
    }

    #[test]
    fn effect_time_comes_from_the_shared_tick() {
        let mut runtime = EffectRuntime::new(120);
        runtime.define(fade_cube(5)).unwrap();
        runtime.emit(5, EffectOrigin::At(Pose::IDENTITY), None, Tick(10)).unwrap();
        runtime.step(Tick(10)).unwrap();
        let start = runtime.presentations()[0].opacity;
        // 30 ticks at 120 Hz is exactly half the 500 ms lifetime.
        runtime.step(Tick(40)).unwrap();
        let middle = runtime.presentations()[0].opacity;
        assert!((start - 1.0).abs() < 1e-5);
        assert!((middle - 0.5).abs() < 1e-4);
    }

    #[test]
    fn distinct_definitions_share_the_runtime_without_a_particle_class() {
        let mut runtime = EffectRuntime::new(60);
        let mut other = fade_cube(6);
        other.name = "seam-spark".into();
        other.base_color = [30, 200, 120];
        other.shape = Chunk::Box(BoxChunk::new(Vec3::new(0.05, 0.4, 0.05)));
        runtime.define(fade_cube(7)).unwrap();
        runtime.define(other).unwrap();
        runtime.emit(7, EffectOrigin::At(Pose::IDENTITY), None, Tick(0)).unwrap();
        runtime.emit(6, EffectOrigin::At(Pose::IDENTITY), None, Tick(0)).unwrap();
        runtime.step(Tick(0)).unwrap();

        let presentations = runtime.presentations();
        assert_eq!(presentations.len(), 2);
        assert!(presentations.iter().any(|item| item.color == [200, 60, 40]));
        assert!(presentations.iter().any(|item| item.color == [30, 200, 120]));
    }

    #[test]
    fn closing_an_instance_runs_its_channel_cleanup_immediately() {
        let mut runtime = EffectRuntime::new(60);
        runtime.define(fade_cube(8)).unwrap();
        let handle = runtime.emit(8, EffectOrigin::At(Pose::IDENTITY), None, Tick(0)).unwrap();
        runtime.step(Tick(0)).unwrap();
        let entity = runtime.presentations()[0].entity;
        let opacity = TargetPath::new("opacity").unwrap();
        assert!(runtime.channel(entity, &opacity).is_some());

        assert!(runtime.close(handle));
        assert!(runtime.channel(entity, &opacity).is_none());
        assert!(runtime.presentations().is_empty());
        assert!(!runtime.close(handle), "a handle cannot be closed twice");
    }

    #[test]
    fn authoring_errors_are_rejected_before_an_effect_exists() {
        let mut runtime = EffectRuntime::new(60);

        let mut wrong_type = fade_cube(10);
        wrong_type.channels[0].fallback = ChannelValue::Vector3(Vec3::ONE);
        assert!(matches!(
            runtime.define(wrong_type),
            Err(EffectError::ChannelType { .. })
        ));

        let mut missing_track = fade_cube(11);
        missing_track.channels[0].semantic = TargetPath::new("absent").unwrap();
        assert!(matches!(
            runtime.define(missing_track),
            Err(EffectError::MissingTrack { .. })
        ));

        let mut duplicate = fade_cube(12);
        duplicate.channels[1].property = TargetPath::new("opacity").unwrap();
        assert!(matches!(
            runtime.define(duplicate),
            Err(EffectError::DuplicateProperty { .. })
        ));

        assert_eq!(runtime.live_count(), 0);
        assert!(runtime.definition(10).is_none());
        assert!(runtime.definition(11).is_none());
        assert!(runtime.definition(12).is_none());
    }

    #[test]
    fn value_only_runtime_has_no_physics_stores() {
        // The struct no longer carries a Body store or a constraint store;
        // this test documents why by proving a value-only definition still
        // drives a full presentation through the narrowed applicator.
        let mut runtime = EffectRuntime::new(60);
        runtime.define(fade_cube(13)).unwrap();
        runtime.emit(13, EffectOrigin::At(Pose::IDENTITY), None, Tick(0)).unwrap();
        let report = runtime.step(Tick(0)).unwrap();
        assert_eq!(report.driven, 2);
        assert_eq!(runtime.presentations().len(), 1);
    }

    #[test]
    fn color_and_pose_channels_shape_a_world_space_trace() {
        let mut runtime = EffectRuntime::new(60);
        let clip = AnimationClip::new(vec![
            Track::hold(
                TargetPath::new("drift").unwrap(),
                ChannelValue::Pose(Pose::from_quat(Vec3::new(0.0, 1.0, 0.0), Quat::IDENTITY)),
            )
            .unwrap(),
            Track::hold(
                TargetPath::new("tint").unwrap(),
                ChannelValue::Vector3(Vec3::new(0.5, 0.25, 1.0)),
            )
            .unwrap(),
        ])
        .unwrap();
        let definition = EffectDefinition {
            id: 9,
            name: "seam-mark".into(),
            shape: Chunk::Box(BoxChunk::cube(0.1)),
            base_color: [255, 255, 255],
            lifetime: AnimTime(0),
            channels: vec![
                EffectChannel {
                    semantic: TargetPath::new("drift").unwrap(),
                    property: TargetPath::new("offset").unwrap(),
                    fallback: ChannelValue::Pose(Pose::IDENTITY),
                    aspect: RenderAspect::Pose,
                },
                EffectChannel {
                    semantic: TargetPath::new("tint").unwrap(),
                    property: TargetPath::new("color").unwrap(),
                    fallback: ChannelValue::Vector3(Vec3::ONE),
                    aspect: RenderAspect::Color,
                },
            ],
            clip,
        };
        runtime.define(definition).unwrap();
        runtime
            .emit(9, EffectOrigin::At(Pose::from_quat(Vec3::new(5.0, 0.0, 0.0), Quat::IDENTITY)), None, Tick(0))
            .unwrap();
        runtime.step(Tick(0)).unwrap();

        let presentation = runtime.presentations().remove(0);
        assert!((presentation.pose.position.x - 5.0).abs() < 1e-5);
        assert!((presentation.pose.position.y - 1.0).abs() < 1e-5, "local offset applied in world space");
        assert_eq!(presentation.color, [127, 63, 255]);
        assert_eq!(presentation.opacity, 1.0);
        assert_eq!(presentation.scale, Vec3::ONE);

        // A zero lifetime means explicit close, not instant removal.
        assert!(runtime.close(presentation.handle));
        runtime.step(Tick(1)).unwrap();
        assert!(runtime.presentations().is_empty());
    }
}

# Animation primitives

`prim-anim` represents animation as a clip containing tracks. A track names a generic target path and stores the smallest supported motion source: one held value, a linear segment, or strictly time-ordered keys. The sampler supports scalar, 3D vector, rotation, and complete pose values. It clamps at segment ends, linearly interpolates scalars and vectors, and uses spherical interpolation for rotations. Pose interpolation combines vector and rotation interpolation. Version 2 clips serialize as readable JSON with integer `timeMicros` timestamps and array-based vectors/quaternions; version 1 key-only clips remain readable.

Targets are open semantic paths such as `root.position`, `lamp.intensity`, `hand.right.pose`, or a rig mapping path chosen by an asset. `MotionBindings` resolves these paths to entity/property pairs for each instance, so one clip can be reused on different entities. The sampler does not know what a bone, character, or mesh is. A character can map semantic paths onto its own joints; a door or camera can use the same track format directly.

```json
{
  "formatVersion": 2,
  "tracks": [
    {
      "target": "root.position",
      "source": {
        "type": "linear",
        "startMicros": 0,
        "endMicros": 500000,
        "from": { "type": "vector3", "value": [0, 0, 0] },
        "to": { "type": "vector3", "value": [0, 2, 0] }
      }
    }
  ]
}
```

`AnimationClip::sample` is a pure read: callers provide animation time and receive target/value pairs. `blend_layers` applies masked override or additive layers to supplied base values in priority order. This allows a held-item layer to mask to arm targets while idle breathing continues on torso targets; an additive layer can contribute small motion without replacing the base pose. Playback policy lives outside the clip in `prim-property::Playback`, which derives animation time from the shared `Tick` so there is only one clock. Keeping those policies outside the clip lets an editor scrub an asset without creating a live character or gameplay controller.

For `.prim.zip` projects, a version 2 JSON animation entry can use `application/vnd.prim.animation+json` and should declare the `animation.tracks` capability. Optional metadata can name a suggested target map or preview camera. The `prim.animation-inspector` viewer descriptor selects these entries; a concrete decoder and windowed preview are separate layers.

The layering model addresses the familiar held-item conflict: an idle clip can keep animating breath or stance while a weapon clip takes ownership of only its arm targets. A direct transform write may hide the conflict by overriding the animator, but it also bypasses blending and makes systems order-dependent. Here, the target mask and blend mode express the intended combination directly.

## Runtime application (slice 3)

`prim-property` is the bridge from samples to live components. `PropertyBindings` maps a semantic path to a `PropertySink` capability on an entity: a body's `MotionDrive`, a joint axis's `AxisDrive`, or a generic named `AnimatedValue` a renderer can read. `apply_animation` samples the layers at one clock time, restores each bound component from retained `PropertySources`, then writes only the target. Physics state, tuning, and force caps are never overwritten.

```rust
// Once, while authoring or loading:
sources.capture_body(entity, &body, default_body_drive(body.motion.pose));
bindings.bind(TargetPath::new("root")?, entity, PropertySink::body_drive());

// Each fixed tick:
apply_animation_at_tick(&base, &layers, &bindings, &sources,
    &mut PropertyWorld { bodies, constraints, values },
    timebase.tick(), timebase.tick_rate(), playback)?;
```

`prim-scene::AnimatedRelations` adapts a loaded `RelationStore<JointRelation>` to the same `DriveStore` capability, so imported motors are animated through the same path. `play-classic --animate-joints N` demonstrates this on real imported joints.

A consumer that only reads named values should not have to invent empty body and constraint stores. `apply_values` is the same applicator narrowed to `ValueWorld` — it samples, restores, and overlays generic channels, and rejects any binding that targets a body or joint with `PropertyError::UnsupportedSink`. Effects, audio, and HUD use this path; body/joint consumers use `apply_animation`.

## Reading channels back (slice 4)

Applying a value is only half the contract; something has to read it. `prim-effect` is that consumer. An `EffectDefinition` is a retained source: a generic `Chunk`, an `AnimationClip`, and `EffectChannel`s that say which semantic track writes which named value and how a renderer should interpret it (`Opacity`, `Scale`, `Color`, `Pose`). Each instance is an ordinary entity with its own lifecycle; `apply_values` writes its channels each tick, and `EffectRuntime::presentations()` derives backend-neutral `EffectPresentation` records from the live values.

- `EffectDefinition::validate` checks at load time that every channel has a clip track, owns its property alone, and carries values the renderer can interpret. A mistyped channel fails loudly instead of silently falling back to its rest value.
- `EffectOrigin::Contact` and `EffectOrigin::RayHit` turn world records into world-space spawn sites. The runtime does not invent particle positions.
- The instance's `LifecycleId` owns its channels. Closing the instance, expiring its lifetime, or closing a parent cutscene runs cleanup immediately; no "still alive?" flag and no stuck effect.
- `prim_render::mesh_from_chunk_tinted` is the final read: opacity becomes vertex alpha, color a tint, scale a transform, pose a placement. `play-classic --effects` draws the result on landing.
- Nothing in this path knows the word "particle". Two definitions with different shapes and channels share one runtime purely as data.

Current limits: interpolation is linear for scalar/vector/pose position channels; rate and path sources, easing curves, discrete events, rig retargeting, and a general editable windowed preview are not implemented yet. [DEFINITION_VIEWER.md](DEFINITION_VIEWER.md) now provides a read-only, source-backed window for the legacy R6 fixture with exact clip scrub. [POSE_TRANSITIONS.md](POSE_TRANSITIONS.md) documents a separate, opt-in pose-flow layer. Its pure sampler now lives in `prim_anim::flow`: `PoseState`, `TransitionSpec`, `PoseVelocity`, and `sample_pose_flow` add authored arcs, twist bulges, lead/lag, and momentum without changing clips, layers, bindings, or the legacy rig. [HARDPOINTS.md](HARDPOINTS.md) and [ENSEMBLE_ANIMATION.md](ENSEMBLE_ANIMATION.md) capture the next design layer for stable mount frames and multi-rig composition without turning clips into owners. JSON preserves unknown fields at clip, track, and key levels for forward-compatible round trips.

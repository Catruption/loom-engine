# Motion primitives

Motion is the shared language for values that change over time. Animation is one authoring style for motion; a translation, an emitter setting, a camera move, or a rig pose should all be addressable through the same target and clock model.

## Small sources, shared target

A motion track pairs a typed target with the smallest source that describes its change:

- **Hold:** one value, such as a constant rotation or emitter rate.
- **Linear:** start value, end value, start time, and end time. A move between two positions needs no intermediate keys.
- **Rate:** initial value plus a scalar/vector/angular rate, for continuous change such as spinning or moving at a constant velocity.
- **Keys:** authored samples for motion that cannot be described by a smaller source.
- **Path:** a path asset plus progress; the path evaluator returns a position or pose.

These are source forms for one track abstraction, not separate `RotationAnimation`, `TranslationAnimation`, or `ParticleAnimation` classes. Each source has explicit storage and sampling behavior, so a simple move stays small while complex motion can carry more data.

## Targets and consumers

Targets are entity plus a typed property path. Examples include `entity.transform.position`, `door.hinge.rotation`, `emitter.rate`, or a rig-map joint path. The same motion asset can be bound to different entities when their target maps agree. A resolver checks that each target exists and accepts the channel's value type.

The timeline, trigger markers, interpolation, and layer blending belong to the shared motion layer. Consumers keep their own domain behavior:

- Transform and pose components apply position, rotation, and pose channels.
- Physics decides whether a motion is a target drive, a velocity, or a force; the motion track does not bypass the body solver.
- Particle systems consume emitter channels and still own particle birth, lifetime, collision, and rendering.
- Audio and material systems consume their own typed properties on the same timeline.

A triggered move is a reusable motion clip started by an event or state transition. The clip describes the movement; an input action, interaction, or gameplay rule decides when to start it. This keeps the file portable and avoids embedding player or weapon logic into the motion format.

In `.prim.zip`, a general motion asset can identify itself as `application/vnd.prim.motion+json` with the `motion.tracks` capability. Specialized viewers can inspect a path or curve while generic file tools can still read the JSON. The default viewer registry now recognizes this capability.

## HaloText influence

The authoring format should borrow HaloText's useful shape: a small global `Config`, reusable named blocks, ordered tracks, and events/automation attached to the thing they affect. The animation equivalent would use a timebase and rig/target bindings in `Config`/`Bindings`, reusable pose or path blocks, then per-target tracks with their own keys, interpolation, and blend mode. It should remain pleasant to read as text and reference media by stable asset ID. The current JSON clip is an interchange starting point; a compact text syntax can be layered over the same data model later.

For example, one file can define a reusable `Reach` block, map `hand.right` through a rig binding, and trigger that block from an interaction marker. The block carries the pose and timing; it does not assume a weapon class, a fixed skeleton layout, or baked-only motion.

## Animation layers

An authored pose clip is a set of target tracks with masks and blend modes. A held-item layer can own arm targets while an idle layer continues to drive torso breathing. Additive layers contribute deltas; override layers blend toward a value. This prevents one whole-character animation state from replacing unrelated channels.

## Current implementation boundary

`prim-anim` implements hold, linear, and keyframe sources for scalar/vector/rotation/pose values, plus target masks and override/additive blending. `MotionBindings` resolves semantic clip paths to entity properties. `prim-property` now supplies the playback clock (derived from the shared `Tick`) and the application layer: sampled values are written to capability-routed `MotionDrive` / `AxisDrive` targets and generic value channels, with authored sources retained and restored. Rate and path sources, trigger markers, and particle/audio consumers remain to be implemented. `MotionClip` names the same reusable clip model outside character animation. Version 2 animation JSON writes compact sources and reads version 1 keyframe clips.

## Legacy-place stability

`step_world` clamps contact points into the region two boxes actually overlap. Without that, a small part resting against a large wall can receive a contact point at an unrelated wall corner and spin up from a fictitious lever arm. Relations that lock all three relative translations form one solver assembly, whether the remaining rotation is fixed or driven; members of an assembly do not self-collide, so a Motor6D-like joint cannot make its own bodies fight each other. Friction and nonzero collision groups remain generic authored contact data, not values claimed to come from Roblox sources or character classes. `LoadedScene::propagate_rigid_anchors` goes one step further at load time: if any member of a rigid welded assembly is anchored, every member becomes immovable, matching how classic places hold large structures together. Imported wedge parts keep their triangular rendered mesh but collide through their bounding box, an explicit approximation rather than an unimplemented convex-hull promise. Finally, linear and angular speeds have explicit ceilings at the integrator and constraint boundary; this keeps old places numerically bounded when overlapping authored parts fight their welds. These are solver-stability policies on generic data, not special cases for characters or imported classes.

The deprecated legacy R6 fixture reads the source `RunningBase` as assembly math, not root-body math. The source uses `getBranchVelocity()`, `getBranchIBodyV3()`, and `accumulateForceAtBranchCofm()`; the fixture derives the equivalent center, velocity, vertical inertia, force, and torque from its ordinary welded bodies before each step. This keeps friction-scaled move commands, upward-only floor lift, and yaw damping coherent across the whole rig. Source gains are remapped for the harness step: using the 60 Hz `runningKMovePForPGS()` value directly made the capped servo reverse direction every frame and oscillate around a nonzero idle velocity. The remapped values are fixture data, not new shared physics categories.

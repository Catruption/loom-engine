# Primitive inventory

The engine should have many useful behaviors, but few privileged object kinds. A primitive earns its place when it represents an independent piece of data or an operation that composes with other pieces. A player, weapon, vehicle, pickup, and moving platform should be recipes made from primitives, not backend categories with exclusive behavior.

## Kernel

| Primitive | What it owns | What it does not decide |
| --- | --- | --- |
| `Entity` | Stable generational identity | Whether it is a player, part, or vehicle |
| `ComponentStore<T>` | Dense data for entities with one capability | Which other capabilities the entity must have |
| `RelationStore<T>` | Directed links, endpoint identity, endpoint lookup | Whether the link is a weld, grip, seat, parent, or owner link |
| `Pose` | Position and orientation, composition and relative transforms | Whether it is a bone, joint frame, camera, or object transform |
| `Tick` / `TimeBase` | Fixed-step simulation time | Whether a system is physics, animation, or audio |
| `LifecycleStore` | Scoped cleanup and cancellation | The meaning of a gameplay action |

This kernel is intentionally data-oriented. Systems and scenes can compose it without a universal `World` object deciding which features exist.

## Reusable capabilities

Current foundations include:

- `AnchorSet`: named local poses and open-ended labels, used for grips, wear points, seats, wall latches, and other connection points.
- `Body`: analytic shape, mass and inertia, motion state, optional drive, and independent collision/query settings including generic authored friction and collision groups.
- `PlayerSlot` / `Viewpoint` / `ViewTarget`: one player-owned viewpoint with a retargetable relation to an entity, body, anchor, or freecam pose. Roblox's traced `ClassicCamera` is a behavior inside that viewpoint; render passes borrow the output instead of becoming cameras.
- `Constraint`: two local endpoint frames with per-axis freedom, limits, springs, and drives.
- `InputFrame` / `InputRouter`: timestamped named actions routed from independent streams to any entity; keyboard bindings use physical key IDs while display labels follow the active layout.
- `InputTimeline` / `StateHistory<T>` / `EventTimeline`: input, snapshot, and event histories indexed by simulation tick; `ControlSlots` separates controlled entities from stream-owned private/interface entities; `ReplicatedTimer` stores shared start/end ticks.
- `MotionClip` / `Track` / `MotionBindings`: compact hold, linear, or keyframe sources bound from semantic paths to any entity property; tracks support scalar, vector, rotation, and pose values.
- `CylinderChunk`: an analytic vertical cylinder with authored radius, height, and segment count. Its mesh is derived; collision currently uses a documented bounding-box proxy until exact cylinder contact exists.
- `MeshData`: a disposable render view derived from a retained geometry source.
- `BakedBatch`: a backend render batch built from unchanged geometry to reduce repeated transforms and draw submissions.
- `SkyEnvironment`: an ordered six-face environment source with a procedural atmospheric fallback, optional sun/moon billboards, and a star field; face textures stay ordinary asset entries.
- `WorldLighting`: ambient fill, directional sun tint, clock, and fog range/color, consumed by render systems rather than stored as rules inside geometry.
- `BezierPatch`: a cubic spline surface stored as its 16 control points plus tessellation density; triangles and normals are generated when requested and do not replace the spline source.
- `BSplineSurface`: a rectangular control net evaluated as a smooth multi-span cubic surface, retaining shared control points and per-span tessellation density.
- `SubdivisionCage`: polygon control points and face loops retained as source data; Catmull–Clark levels generate a separate polygon surface and triangle render view. The first implementation supports manifold edges, smooths open boundaries, caps the iteration level at 6, and checks the renderer's 16-bit index limit before expanding the cage.
- `AudioClip` / `Voice` / `AudioListener`: decoded sample data, independent playback cursors, spatial placement, and listener pose; `mix_stereo` creates backend-neutral sample blocks.
- `InterfaceSheet` / `Node` / `ActionBinding`: retained paint nodes with parent-relative layout and named pointer actions; optional stream ownership routes private UI actions without a player-only surface class.
- `ScriptEvent` / `ScriptApi` / `CommandBuffer`: a language-neutral host boundary for reading generic entity paths, responding to actions/contacts/timers, and queueing spawn, relation, pose, force, value, and event commands.
- `Ray` / `RayHit`: a shared analytic query against queryable bodies for picking, interaction, and hit traces.
- Asset entries: stable IDs, media types, capabilities, dependencies, metadata, and extension fields in `.prim.zip` projects.

The fixed-step world step consumes force, gravity, torque, drives, body contacts, and six-axis constraint bindings. Its `Contact` records can also feed sound, particles, and gameplay. It currently checks body pairs directly and uses a basic sequential impulse solver.

## Familiar features as compositions

- **Character:** entity + body + an assigned input stream + movement drive + anchors + animation state. A humanoid is a useful starter recipe, not a special simulation category.
- **Vehicle:** entities with bodies + constraints + a control mapping. A seat can add a control relationship without changing the vehicle's identity.
- **Pickup:** an entity with geometry, optional body, interaction capability, and named anchors. Picking it up adds a relation to a hand anchor; it does not swap in a fake hand model or convert it into a special player-owned class.
- **Hat:** an entity with a `wear.head` anchor and perhaps `grip.hand` anchors. An action can attach it to a head, move the hand to a rim, then transfer the relation while preserving the same entity.
- **Moving platform:** an immovable body with a target drive. Other bodies can read its velocity at a contact point, including angular velocity.
- **Breakable structure:** render geometry, collision representation, and authored fracture pieces are linked data for one asset. Rendering does not need to carry the seams used by physics.
- **Effect:** a timed composition of meshes, light, sound, trails, and curves. `prim-effect` implements it as a retained `EffectDefinition` plus lifecycle-owned instances whose generic channels are written by the value-only `apply_values` applicator and read by the renderer. The effect is not restricted to a special particle-only object.

The animation sampler and versioned JSON clip schema are described in [ANIMATION.md](ANIMATION.md). Sampled values now reach runtime components through `prim-property`, and `prim-effect` reads generic channels back into renderer input. A windowed live preview editor is still a future layer.

Spline patch control points and tessellation settings serialize as JSON, so a `.prim.zip` can store the editable source directly. `MeshData` stays derived and can be regenerated; collision policy remains a separate geometry capability instead of inheriting render tessellation.

The broader shared timeline direction is recorded in [MOTION.md](MOTION.md). Hold, linear, and keyframe sources, semantic-to-entity bindings, a `Tick`-derived playback clock, runtime property application, and channel-reading effect instances exist; rate/path sources and discrete event markers remain to be built.

## Rules for adding primitives

1. Add a primitive only for a reusable data shape or operation with independent meaning.
2. Keep it typed. “Generic” should mean composable, not an unvalidated property bag.
3. Use relations and capability data to combine behavior. Avoid checks such as `if this is a Player`, `if this is a Sphere`, or `if this is a Tool` in shared engine paths when a capability or shape can express the need.
4. Keep specialized algorithms where the math or performance requires them, while exposing compatible inputs and outputs.
5. Make the editor inspect the same entities, capabilities, anchors, and assets used at runtime.

This inventory is a working boundary, not a fixed count. A new gameplay example should first be expressed using existing primitives; if that becomes awkward because an independent concept is missing, add the smallest typed primitive that captures it.

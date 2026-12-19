# Primitive inventory

The engine should have many useful behaviors, but few privileged object kinds. A primitive earns its place when it represents an independent piece of data or an operation that composes with other pieces. A player, weapon, vehicle, pickup, and moving platform should be recipes made from primitives, not backend categories with exclusive behavior.

For the boundary between intentional non-goals, real efficiency wins, and open work, see [ROADMAP.md](ROADMAP.md).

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

- `AnchorSet`: named local poses and open-ended labels, used for grips, wear points, seats, wall latches, and other connection points. [HARDPOINTS.md](HARDPOINTS.md) treats authoring “hardpoints/sockets” as this same generic anchor view, not a bone type.
- `Body`: analytic shape, mass and inertia, motion state, optional drive, and independent collision/query settings including generic authored friction and collision groups.
- `PlayerSlot` / `Viewpoint` / `ViewTarget`: one player-owned viewpoint with a retargetable relation to an entity, body, anchor, or freecam pose. Roblox's traced `ClassicCamera` is a behavior inside that viewpoint; render passes borrow the output instead of becoming cameras.
- `Constraint`: two local endpoint frames with per-axis freedom, limits, springs, and drives whose reaction can either load both endpoints or leave the source frame kinematic.
- `InputFrame` / `InputRouter`: timestamped named actions routed from independent streams to any entity; keyboard bindings use physical key IDs while display labels follow the active layout.
- `InputTimeline` / `StateHistory<T>` / `EventTimeline`: input, snapshot, and event histories indexed by simulation tick; `ControlSlots` separates controlled entities from stream-owned private/interface entities; `ReplicatedTimer` stores shared start/end ticks.
- `Snapshot` / `DeltaEncoder` / `RelevancyIndex`: generic capability-and-relation state, a versioned wire diff with per-connection ack baselines, and spatial interest management. Payload meaning and transport stay outside these primitives; quantized `Pose` encoding is provided for the common transform case. Versioned `InputFrame` encode/decode covers the client-to-server half of the same timeline.
- `HitClaim` / `ClaimReview` / `replay_state`: deterministic reconstruction of a past tick from retained snapshots and tick-indexed input using a caller-supplied step rule. It assembles evidence; hit validity and identity are caller policy. The harness's `WorldReplay` is a caller-side recipe that replays a whole authored world through the same fixed step and matches live poses.
- `CorrectionPolicy` / `CorrectionPlan` / `plan_correction`: caller-owned tolerances mapped to an ignore/ease/snap pose plan with slerp for rotation. It suggests a pose; applying it is caller policy.
- `ShadowPair<T>` / `ShadowDifference` / `reconcile_pose_at`: two caller-role-labeled `StateHistory` lanes compared at one tick, with optional pose projection into a correction plan. Comparison does not mutate either lane or decide authority. The harness's `ClientCorrectionLoop` is a caller-side recipe that applies those plans to a local pose lane; it is example policy, not an engine primitive.
- `ClockSample` / `ClockWindow` / `ClockEstimate`: validated four-timestamp exchanges aggregated into median offset, minimum round trip, and jitter bounds. Versioned sample/batch codecs share LEB128 integers with the other wire formats. Tick translation is arithmetic; the harness's `ClientClockController` is caller-side acceptance policy, not an engine primitive, and no clock is adjusted.
- `Packet` / `Fragment` / `HandshakeOffer` / `HandshakeReply` / `Assembler` / `AckTracker` / `RetransmitQueue` / `SessionRegistry`: the transport-agnostic boundary seam. Envelope framing, MTU-derived fragmentation with out-of-order reassembly, versioned nonce echo with opaque payloads, ack bookkeeping, caller-timed retransmission, and session state are data; `UdpAdapter` maps peer addresses to opaque connection IDs, `WebSocketServer` / `WebSocketClient` move the same bytes over RFC 6455 binary frames, and the seeded loopback link injects drop/duplicate/reorder for reproducible loss tests. A QUIC adapter and negotiation policy remain future work.
- `MotionClip` / `Track` / `MotionBindings`: compact hold, linear, or keyframe sources bound from semantic paths to any entity property; tracks support scalar, vector, rotation, and pose values.
- `PoseState` / `TransitionSpec` / `PoseVelocity` / `sample_pose_flow`: opt-in, deterministic pose-to-pose flow sampling with authored arcs, twist bulges, lead/lag, easing, and retained velocity. It emits sampled values only; clips, bindings, motors, and gameplay state are unchanged. See [POSE_TRANSITIONS.md](POSE_TRANSITIONS.md).
- `Hardpoint` / `Attachment` / `Ensemble` (design): stable mount frames and multi-rig composition over existing anchors, clips, and bindings. See [HARDPOINTS.md](HARDPOINTS.md) and [ENSEMBLE_ANIMATION.md](ENSEMBLE_ANIMATION.md).
- `CylinderChunk`: an analytic vertical cylinder with authored radius, height, and segment count. Its mesh is derived; collision currently uses a documented bounding-box proxy until exact cylinder contact exists.
- `MeshData`: a disposable render view derived from a retained geometry source.
- `BakedBatch`: a backend render batch built from unchanged geometry to reduce repeated transforms and draw submissions.
- `SkyEnvironment`: an ordered six-face environment source with a procedural atmospheric fallback, optional sun/moon billboards, and a star field; face textures stay ordinary asset entries.
- `WorldLighting`: ambient fill, directional sun tint, clock, and fog range/color, consumed by render systems rather than stored as rules inside geometry.
- `prim-color`: shared color spaces, perceptual distance, deterministic palette analysis, palette roles, and role-based albedo remap. Source images stay unchanged; accessories map detected primary/secondary/neutral roles onto authored palettes instead of hand-editing textures. This is separate from source lighting `ColorShift_Top/Bottom`; see [COLOR_SYSTEM.md](COLOR_SYSTEM.md).
- `ShadowFrame`: an immutable light-space depth texture and matrix produced from opaque geometry for one frame. It is a renderer view; authored lighting data and scene geometry are unchanged, and only the direct-light fraction of a surface is attenuated.
- `TextureSampling` / `SampledTexture`: a declared min/mag/mip/address/anisotropy policy plus backend-owned texture creation with explicit capability failures. Mips reduce far-field shimmer. An unwrapped-UV material variant exists for backends with explicit gradients; on the current GLSL backend the harness resolves mips to Clamp plus shader-side wrapping because unwrapped UVs selected over-coarse mips on large authored repeat counts. NPOT mips are gated by a declared backend capability. Anisotropy is declared but unsupported by the current macroquad backend. Defaults preserve source-backed textures unchanged; see [TEXTURE_SAMPLING.md](TEXTURE_SAMPLING.md).
- Surface overlay material variant: a renderer capability that blends an atlas color over an already-lit surface color instead of multiplying them. Legacy `SurfaceType` patterns use it; the renderer still sees only a mesh, texture, and flag, not a place-file class.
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

- **Character:** entity + body + an assigned input stream + movement drive + anchors + animation state. A humanoid is a useful starter recipe, not a special simulation category. The authored custom-rig source decision and its non-destructive derived-view rules are recorded in [CUSTOM_RIG.md](CUSTOM_RIG.md).
- **Vehicle:** entities with bodies + constraints + a control mapping. A seat can add a control relationship without changing the vehicle's identity.
- **Pickup:** an entity with geometry, optional body, interaction capability, and named anchors. Picking it up adds a relation to a hand anchor; it does not swap in a fake hand model or convert it into a special player-owned class.
- **Hat:** an entity with a `wear.head` anchor and perhaps `grip.hand` anchors. An action can attach it to a head, move the hand to a rim, then transfer the relation while preserving the same entity.
- **Moving platform:** an immovable body with a target drive. Other bodies can read its velocity at a contact point, including angular velocity.
- **Breakable structure:** render geometry, collision representation, and authored fracture pieces are linked data for one asset. Rendering does not need to carry the seams used by physics.
- **Effect:** a timed composition of meshes, light, sound, trails, and curves. `prim-effect` implements it as a retained `EffectDefinition` plus lifecycle-owned instances whose generic channels are written by the value-only `apply_values` applicator and read by the renderer. The effect is not restricted to a special particle-only object.

The animation sampler and versioned JSON clip schema are described in [ANIMATION.md](ANIMATION.md). Sampled values now reach runtime components through `prim-property`, and `prim-effect` reads generic channels back into renderer input. A read-only window for the legacy R6 fixture exists in [DEFINITION_VIEWER.md](DEFINITION_VIEWER.md); a general editable windowed preview is still a future layer.

Spline patch control points and tessellation settings serialize as JSON, so a `.prim.zip` can store the editable source directly. `MeshData` stays derived and can be regenerated; collision policy remains a separate geometry capability instead of inheriting render tessellation.

The broader shared timeline direction is recorded in [MOTION.md](MOTION.md). Hold, linear, and keyframe sources, semantic-to-entity bindings, a `Tick`-derived playback clock, runtime property application, and channel-reading effect instances exist; rate/path sources and discrete event markers remain to be built.

## Library data and authoring

`prim-library` adds immutable library catalogs, handles, config resolution with
provenance, authoritative state machines, temporary effects, and action
timelines. Capability grants are checked on both the catalog and the owning
handle before a class load commits. Sabre is authored as native Loom data in
`crates/prim-library/data/class/sabre.late`; lowering produces the same
`LibraryDocument` as the `sabre.json` oracle. The notation contract is recorded
in [LATE_LOOM_PROFILE.md](LATE_LOOM_PROFILE.md). `play-classic` has an opt-in
`library-runtime` feature with generic `--library-json`, `--library-class`,
`--library-capability`, and `--library-profile` flags; the document is supplied
by path at runtime, and no class ID or capability ID is baked into engine code.
`prim-library` also owns a generic text substrate: bounded channels, ordered
message records, stable command IDs/aliases, simulation-tick commits, and
capability-checked command dispatch. Chat, terminal output, object text, and NPC
dialogue are adapters over it, not engine kinds; see [TEXT.md](TEXT.md).
It also owns renderer-neutral model definitions: named, ordered parts with a
shape, local transform, size, color, transparency, reflectance, and optional
exact authored mesh asset IDs. Attaching a model's anchor to a grip, slot, or
world pose is consumer policy. A mesh byte source remains an asset-store
capability; a missing mesh is reported, not replaced with another asset.
Specialized gameplay stays in the data and generic capabilities alone graduate
into shared Rust code.

## Rules for adding primitives

1. Add a primitive only for a reusable data shape or operation with independent meaning.
2. Keep it typed. “Generic” should mean composable, not an unvalidated property bag.
3. Use relations and capability data to combine behavior. Avoid checks such as `if this is a Player`, `if this is a Sphere`, or `if this is a Tool` in shared engine paths when a capability or shape can express the need.
4. Keep specialized algorithms where the math or performance requires them, while exposing compatible inputs and outputs.
5. Make the editor inspect the same entities, capabilities, anchors, and assets used at runtime.

This inventory is a working boundary, not a fixed count. A new gameplay example should first be expressed using existing primitives; if that becomes awkward because an independent concept is missing, add the smallest typed primitive that captures it.

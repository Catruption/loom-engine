# The Prim Manifesto (draft)

> Companion to [PRIMITIVES.md](PRIMITIVES.md) and [ROADMAP.md](ROADMAP.md). This is a first pass — argue with it.

## 0. The claim

**Faking a behavior is never a design necessity. It is a limitation of the implementation.**

If an engine can only *pretend* that a weapon on the ground is the same object as a weapon in a hand, the engine has failed, not the concept. Garry's Mod proved the opposite: because the weapon on the ground and the weapon in the hand are the same entity with a different relation, every weapon ever authored works with every grip, every physics interaction, and every tool, without a single special case. That is not a trick. That is what happens when the ontology is right.

The failure mode is predictable. The generic path is elegant but slow or awkward to use, so somebody adds a fast backend that spawns things "directly" with commands. Now there are two ontologies: the one in the editor and the one in production. The frontend becomes a demo. **The escape hatch becomes the entrance.** This is not a discipline problem; it is a signal that the primitives are too expensive or too narrow. Fix the primitives.

**Therefore: approximation is allowed; fakery is not.** An explicit LOD, a predicted remote pose, a baked world-space frame — those are *chosen* approximations with a declared cost. A `Weapon` class, a kinematic/rigidbody type split, a humanoid-only bone mask — those are *forced* fakes. They trade away capability for implementation convenience. We don't pay that price.

## 1. What earns the name primitive

A primitive is a piece of data or an operation that:

1. has meaning on its own, without knowing what game it is in;
2. composes with other primitives without checking what they "are";
3. cannot be expressed as a recipe of existing primitives.

Everything else is one of:

- **capability** — a typed add-on to an entity (still a primitive, but not kernel);
- **subsystem** — a domain that *consumes* primitives (rendering, physics);
- **recipe** — a composition that produces a familiar game object;
- **boundary** — an adapter to something outside the engine (hardware, file formats).

Domains are not primitives. "Physics" is not a primitive; `Body`, `Constraint`, `Contact`, and `Ray` are. "Animation" is not a primitive; `MotionClip`, `Track`, `MotionBindings`, and `AnimationLayer` are. Keeping these levels separate is how the vocabulary stays small.

## 2. The kernel: six

| Primitive | Owns | Does not decide |
| --- | --- | --- |
| `Entity` | Generational identity | What kind of thing it is |
| `ComponentStore<T>` | Dense data per entity | Which other capabilities it needs |
| `RelationStore<T>` | Directed typed links | Whether a link is a grip, weld, seat, owner, or parent |
| `Pose` / `Frame` | Position and orientation | Whether it is a bone, camera, or object transform |
| `Tick` / `TimeBase` | Fixed-step time | Which system is consuming it |
| `LifecycleStore` | Scoped cleanup | The meaning of the gameplay action |

No `World`. No `System`. No `Schedule`. No `GameObject`. Those are compositions, and putting them in the kernel is how engines accidentally freeze their ontology.

## 3. The capability layer: about eighteen families

- **Geometry source:** `Chunk` / `AnalyticShape`, `BezierPatch`, `BSplineSurface`, `SubdivisionCage`
- **Render view:** `MeshData`, `BakedBatch`, `RenderObject`, `RenderView`
- **Environment:** `SkyEnvironment`, `WorldLighting`
- **Body:** `Body`, `MassProperties`, `MotionState`, `MotionDrive`, `CollisionSettings`
- **Attachment:** `AnchorSet`, `Constraint`, `AxisConstraint`, `AxisDrive`
- **Query/contact:** `Contact`, `Ray`, `RayHit`
- **Input:** `InputFrame`, `ActionId`, `InputValue`, `PhysicalKeyId`, `KeyboardBindings`, `InputRouter`
- **Network/time:** `InputTimeline`, `StateHistory<T>`, `EventTimeline`, `ReplicatedTimer`, `ControlSlots`, `HitClaim`, `ClaimReview`, `replay_state`, `CorrectionPolicy`, `CorrectionPlan`, `ShadowPair<T>`, `ShadowDifference`, `ClockSample`, `ClockWindow`, `ClockEstimate`, `ClockWireError`
- **Network boundary:** `Snapshot`, `DeltaEncoder`, `RelevancyIndex`, `Packet`, `Fragment`, `HandshakeOffer`, `HandshakeReply`, `Assembler`, `AckTracker`, `RetransmitQueue`, `SessionRegistry`; `UdpAdapter`, `WebSocketServer`, `WebSocketClient`, and the deterministic lossy loopback link are adapters, not ontology; the harness's `ClientCorrectionLoop`, `ClientClockController`, and `WorldReplay` are caller policy, not ontology
- **Animation:** `AnimTime`, `ChannelValue`, `MotionSource`, `Track`, `MotionClip`, `MotionBindings`, `AnimationLayer`, `PropertyBindings`, `PropertySink`, `PropertySources`, `AnimatedValue`, `Playback`, `apply_animation`
- **Effect:** `EffectDefinition`, `EffectChannel`, `RenderAspect`, `EffectOrigin`, `EffectRuntime`, `EffectPresentation` — a recipe built from the primitives above, not a particle class
- **Audio:** `AudioClip`, `Voice`, `AudioListener`, `mix_stereo`
- **Interface:** `InterfaceSheet`, `Node`, `Paint`, `ActionBinding`
- **Script host:** `ScriptEvent`, `ScriptInstance`, `ScriptApi`, `CommandBuffer`, `WorldCommand`
- **Assets:** `AssetEntry`, `ProjectManifest`, `ProjectPackage`, `ViewerDescriptor`

The exact count is a judgment call. What matters is that the set is **small, stable, and open**: a small vocabulary with an unbounded vocabulary of recipes. Once you are past roughly thirty primitives, you are probably adding recipes disguised as primitives.

## 4. Recipes are not primitives

Character, vehicle, pickup, hat, tool, door, moving platform, breakable structure, effect. These are **data**: sets of entities, capabilities, relations, bindings, and clips. They have no class in the engine. Nobody writes `if this is a Tool` in a shared path.

A new game object should be expressible by composing existing primitives. If that becomes awkward because an independent concept is missing, add the *smallest typed primitive* that captures it — then stop.

## 5. Laws

1. **No game kinds in shared paths.** A capability answers the question a type check used to ask.
2. **A type split is a design failure.** Kinematic vs rigidbody is one `Body` with zero inverse mass and an optional `MotionDrive`. A human-shaped bone mask is a `BTreeSet<TargetPath>` that can mask any channel of any entity. If two types differ only in behavior, they are one type with a flag. Guardrail: flags must be typed and validated — "generic" must not mean unvalidated property bag.
3. **Hierarchy is a relation, not a container.** There is no permanent parent stack. Re-root by choosing a new anchor and preserving the old connection in the graph. Authored animation bakes to world space; dynamic interaction stays relational.
4. **Sources are retained; views are derived.** Splines and subdivision cages stay editable; triangles are generated. Drawn motion stays a path source; keyframes are generated. The guide used to author a result is not the result.
5. **Escape hatches must use the same ontology.** Commands spawn entities and add relations; they do not bypass them. The editor inspects what the runtime simulates.
6. **Fakes are bugs; approximations are explicit.** If a fake becomes permanent, promote the concept into a primitive instead of defending the fake.
7. **Masks, bindings, and filters are generic by default.** A mask that only works on humans is a mask that will break the next architecture.
8. **Assets declare capabilities and media types, not classes.**
9. **One clock.** Fixed-step time is shared by physics, animation, networking, and audio.
10. **Every hardcoded class is a scar from a missing primitive.** When you catch yourself writing one, don't document it — extract the relation it is emulating.
11. **Never fake capability; freely fake appearance.** A texture, a baked light, a rope made of boxes, a fire made of parts — these are presentational approximations and they are *good engineering*. A fake that removes an interaction (a weapon that only works when held, a platform the player cannot stand on, a joint that cannot be re-rooted) is a limitation and must be promoted into a primitive. Test: can the player interact with the fake as if it were real? If yes, it is an appearance choice. If no, it is a missing capability.
12. **Every fake must remain replaceable.** Retain the source behind the approximation. Baked lighting is a choice until gameplay needs time of day; a box-chain rope is a choice until gameplay needs it to wrap a post. A fake with no retained source has stopped being a choice and become a cage.
13. **A format is finished when a viewer needs no project.** If opening an asset requires an editor, a build step, or a GUID database, the file is a *reference*, not a document. Self-describing, self-contained artifacts are what let the tool disappear.
14. **Presentational fakes should be confident, not imitative.** A fake that imitates an external category (photoreal, cartoony) is judged against that category and found lacking. A fake that commits to the world's own simple vocabulary establishes its own referent and cannot be a replica. One good image is fire; a thousand particles trying to be photographic are a picture of fire.
15. **Finish at maximum information, not maximum fidelity.** Polish that removes evidence of construction removes information. The finish line is where adding more would erase the sources that make the work legible — construction lines, rough edges, the artist's hand.
16. **Mystery is retained information with withheld explanation.** The world should teach its own language. Knowledge is a capability on the player, not an item in an inventory. Universal signifiers — yellow paint, tutorials, familiar keybinds — import someone else's language and pull you out of the world; local, diegetic instruction keeps you inside it.
17. **Do not patch away the source.** A glitch is evidence of how the thing was built. Removing it is the same operation as animation cleanup: fidelity up, information down. If it must be removed, know what you are spending.
18. **An effect's pattern must be a trace, not a reference.** Grammar (studs, seams), renderer (chrome, dither, low framerates), author (footprints, wear), and process (smears, scorch) all say something about this world. Fire, galaxies, and generic magic are referents imported from elsewhere; they say only what they already meant.
19. **Specificity replaces IP.** A scene feels lived-in because someone placed each thing, not because the things are licensed. Invented detail with the same density carries the same weight without needing permission.
20. **Simplification must be diegetic.** A crude object is charming only when its crudeness is attributable to an in-world maker. If the world itself is crude, it reads as a limitation; if things inside it are crude, they read as artifacts. Doomcute is sincerity made visible.
21. **Mathematical order is a character axis.** Low-order primitives — too few segments, uneven divisions, coarse curves — should be usable as characterization, not only as LOD. A bad cylinder says someone made it who did not understand the circle.
22. **The ground truth must be finer than the artifacts.** Simplification reads as character only against an exact baseline: a seven-segment cylinder means something only where the ideal circle exists. Make the world's substrate analytic and exact, then let in-world makers deviate from it. Crudeness baked into the substrate is a limitation; crudeness in an artifact is a signature.
23. **Animation is a setpoint, not an assignment.** A sampled pose pulls a body toward a target through a drive; it must never overwrite physics state. Authored and reactive motion are not two modes but two ends of a stiffness gradient, so the same channel can be keyframed at the root and simulated at the tip.
24. **Fun physics is authored data.** Mass, damping, stiffness, restitution, and force caps are presentation parameters tuned for feel, not measurements of a material. There is no "realistic mode" to switch to; the numbers are the design.
25. **Compatibility is a boundary, not an ontology.** Legacy concepts import as recipes into general primitives. If supporting them requires new kernel classes, the importer has become the architecture and law 5 has been broken.
26. **Baked presentation is a layer, not a paint.** Baked lighting stays a separate retained contribution that can be scaled, invalidated, and blended with dynamic sources — never written into the mesh. A baked result with no retained light source is a cage.

## 6. The eight domains (table of contents, not a primitive list)

| Domain | Primitives it consumes | State in Prim |
| --- | --- | --- |
| Entities | kernel | implemented |
| Rendering | `MeshData`, `BakedBatch`, `RenderObject`, `SkyEnvironment`, `WorldLighting` | macroquad backend implemented; swappable by design |
| Physics | `Body`, `Constraint`, `Contact`, `Ray`, `MotionDrive` | implemented; basic solver, direct pair checks |
| Input | `InputFrame`, `InputRouter`, bindings, `ControlSlots` | implemented; hardware adapters are a contract only |
| Animation | `MotionClip`, `Track`, `MotionBindings`, `AnimationLayer`, `PropertyBindings`, `Playback` | implemented; capability-routed drive-target application |
| Sound | `AudioClip`, `Voice`, `AudioListener`, `mix_stereo` | implemented; CPU mixdown |
| API | `ScriptEvent`, `ScriptApi`, `CommandBuffer`, `ScriptRuntime` | host boundary implemented; no language runtime bundled |
| Hardware connections | input streams, `PhysicalKeyId`, device adapters | **missing** — this is the open domain |

The list is the right table of contents. It is not a primitive list: rendering, physics, input, animation, and sound are *consumers* of primitives, not primitives themselves. "API" and "hardware connections" are boundaries.

## 7. What this design is called

You are doing several things at once, and it helps to have the names:

- **ECS / data-oriented design** — the kernel
- **Composition over inheritance** — the recipe layer
- **Capability-based design / uniform entity ontology** ("everything is an entity") — the GMod insight
- **Open-world ontology** rather than a closed-world class hierarchy — the deep version: new kinds of thing do not require editing the engine
- **A solution to the expression problem** — in programming-language terms, classes make it easy to add new types but hard to add new operations; separating data from behavior via generic stores and relations lets you do both without rewriting the old ones

Use "uniform entity ontology with capability composition" if you want the precise phrase. Use "everything is an entity" if you want the one people already recognize.

## 8. Drift detection

Warning signs that the ontology is closing again:

- an `is_*` type split where a flag would do
- a mask that mentions a body part
- a class named after a game object inside a shared crate
- a command path that can create things the editor cannot inspect
- a baked result with no retained source
- a "temporary" fake that has been there for a year
- a subsystem that keeps its own private clock

## 9. Open debts (honesty section)

- ~~Animation playback clock and runtime application of sampled values~~ — **DONE (slice 3):** `Playback` derives `AnimTime` from the shared `Tick`, and `apply_animation` blends and writes capability-routed targets
- `MotionSource::Path` / rate sources — drawn strokes stay destructive until these exist
- World-space chain solver for temporary re-rooting and connection blending
- ~~Runtime property resolution/application layer~~ — **DONE (slice 3):** `prim-property` maps semantic paths to `PropertySink` capabilities and writes into `MotionDrive` / `AxisDrive` targets and generic value channels; authored sources are retained and restored
- ~~Effect runtime consuming `Contact`/`RayHit` records, with capability-routed presentation instead of a closed particle pipeline~~ — **DONE:** `prim-effect` spawns lifecycle-owned entities from world records, writes generic channels through `prim-property`, and `EffectPresentation` is read into meshes by the renderer. The open work is authoring better traces, not more runtime.
- Per-contact material data (friction/restitution) — currently `contacts.rs` hardcodes a 0.5 coefficient, so locomotion still has to borrow contact friction
- Typed release-momentum policy on attachment relations — the Unity workaround invented this as a float knob; it should be relation data
- Typed `BreakPlan` (fragment graph + surface-to-fragment map + cap geometry + threshold) over the existing source/view split
- ~~Import Roblox `JointInstance` / `Weld` / `Motor6D`~~ — **DONE (slice 1):** XML parsing + referent resolution + typed relation emission into `scene.json` v2; validated on `finite_paycheck.rbxlx` (16,187 joints, 0 unresolved endpoints)
- Hardware connection adapters — the contract exists, the adapters do not
- `.prim.zip` → glTF compilation so the source format can stay non-destructive
- Polygon-to-spline fitting (inverse subdivision)
- ~~`Cylinder` and `Wedge` in the analytic primitive family~~ — **DONE (legacy import slice):** `CylinderChunk` stores authored segments, `WedgeChunk` stores the triangular prism, both derive meshes from retained shape data, and both currently use documented bounding-box collision proxies. Capsule and torus remain open, with authored segment/division data as characterization, not only tessellation settings.
- Maker/provenance relation — an artifact's author and that author's understanding level, so diegetic crudeness derives from data instead of a global style flag
- Unified-solid render view from retained stacked-block sources (blocks as editable source, single textured mesh as derived view)
- ~~Bind sampled animation channels to `MotionDrive` / `AxisDrive` targets~~ — **DONE (slice 3):** each tick restores the authored drive, then overlays the blended sample on `target` only; stiffness, damping, and force caps are never animated away
- Authority gradients across relation chains — per-joint stiffness weights so a tail can be keyframed at the root and free at the tip without a mode switch
- ~~Relation runtime loader~~ — **DONE (slice 2):** `prim-scene` loads `scene.json` v2 into `EntityAllocator` + `RelationStore` + `AnchorSet` + `Body` arrays, derives solver bindings from relations, and maps weld/snap/motor/constraint kinds to six-axis constraints; validated on `finite_paycheck.rbxlx` (14,385 entities, 14,936 live relations and bindings)
- Luau/runtime host for imported inert scripts — scripts are preserved as source data but never executed; full compatibility is a separate boundary from the geometric/physical proof
- `LightMask` capability — a retained baked light contribution with a spatial region, an intensity, and a blend policy against dynamic sources; currently `BakedBatch` bakes only transforms, and lighting is a single global `WorldLighting`
- Spatial light lists / soft culling — partition space into cells, record which lights touch each cell, and skip re-lighting geometry a new source does not reach
- Bake provenance — a mask must retain the light configuration that produced it so it can be invalidated or regenerated; a mask with no source is law-12 cage
- Streaming XML importer — the current DOM parser uses ~3.8 GB peak RSS on a 306 MB place (12× expansion); it works on this machine but needs a streaming/event-based path for larger places and lower-memory systems
- Constraint scaling — **partial:** `step_world_scheduled` adds caller-owned sleep, skips immovable-immovable and sleeping bindings, wakes the whole constraint graph when a moving partner can move a sleeping endpoint, and reports skipped work through `StepReport`; `step_world` stays eager. Still owed: profiling on a loaded ~15k-binding place and constraint-region partitioning beyond graph sleep (contact generation already uses sweep-and-prune)

## 10. Case study: Plaything (Unity, before Prim)

Four scripts — `PlayerPlatformHandler.cs`, `PlayerEntity.cs`, `SphereVisualRotation.cs`, `PlatformController.cs` — implement one idea: stand on a moving platform (especially a rolling sphere), inherit its momentum, then jump off. Together they are roughly 950 lines. The cost is almost entirely architectural:

- **A god-object.** `PlayerEntity` is 675 lines owning camera, movement, floor casts, platform momentum, animation parameters, audio hearing, and runtime UI construction. Every one of those is a separate capability in Prim.
- **A duplicated subsystem.** Platform connection, sphere spin, and reconnect timers exist in both `PlayerEntity` and `PlayerPlatformHandler`, with divergent tuning (`sphereGraceAreaRadius` 0.1 vs 0.3, momentum transfer 0.7 vs 1.0). Two copies of one rule is a design that cannot be taught to the engine.
- **Two velocities.** `kinematicHorizontalVelocity` is hand-maintained next to `Rigidbody.linearVelocity` and recombined every step. Prim has one `MotionState` with an optional `MotionDrive`; zero inverse mass removes the kinematic class without adding a second velocity.
- **A type check where data would do.** `hit.collider is SphereCollider` decides whether to apply spin. Prim's `AnalyticShape::Sphere { radius }` is shape data, and `Body::velocity_at_point` works for any shape.
- **Reaching into another object's class.** `GetComponent<PlatformController>().GetAngularVelocity()` exists because Unity's kinematic rigidbodies don't report angular velocity. `PlatformController` forks dynamic (`AddTorque`) vs kinematic (`transform.Rotate` plus a hand-tracked `effectiveAngularVelocity`), and the player needs the same fork again. Prim's `Body::velocity_at_point` derives linear and angular velocity for every body from one structure.
- **A faked visual.** `SphereVisualRotation` integrates position deltas in `Update`, divides by radius, and clamps to 45°/frame to stop it exploding. The physics engine already knows the angular velocity; the render view just isn't allowed to read it.
- **Three clocks.** `Update`, `FixedUpdate`, `Time.time`, `deltaTime`, `fixedDeltaTime`, plus `animator.speed` as a fourth time scale. Prim has one `TimeBase` shared by physics, animation, networking, and audio.
- **Stringly typed animation and a global audio loop.** `SetFloat("X")`, `SetLayerWeight(4, ...)`, and a per-frame `FindObjectsOfType<AudioSource>` attenuation pass are all capabilities in Prim (`MotionBindings`, `AnimationLayer`, `AudioListener`/`Voice`).

None of this is a Unity user being careless. The speed caps and the manual landing subtraction are not mistakes; they are the design compensating for an absent attachment primitive. It is what happens when the only reusable unit is a class with a fixed set of behaviors: the feature has to be assembled by hand, in five places, with guards against the engine's own gaps. Roblox solved this case with `JointInstance` C0/C1 — a pure relation that survives anchoring, spin, and wall attachment — which is exactly what [RELATIONSHIPS.md](RELATIONSHIPS.md) generalizes into `RelationStore` + `Pose` + `Constraint` + `AnchorSet`. Prim does not yet have a character controller that replaces all of this, but its legacy importer now preserves joints as typed relation data in the portable scene file — the shape of the primitive is there, and slice 2 will load it into the running world.

## 11. Case study: the cross (render surface vs decomposition)

Roblox parts are closed solids, so a cross is either five parts (four arms plus a center) or two overlapping boxes. The five-part version costs more triangles but breaks along authored seams; the two-box version is cheaper but has no seam data, so breaking it either separates the two boxes or blasts a hole through a solid mass. Neither is wrong — they are different authoring intents: a *structure* with seams versus a *solid* that fractures.

The mistake is treating the render mesh and the decomposition as one thing. They are two retained sources for one entity:

- **render source** — the minimal union surface (two overlapping boxes, interior faces suppressed)
- **decomposition source** — the candidate fragments (each a `Chunk::Box` or similar analytic shape), their local frames, and the interfaces between them
- **surface-to-fragment map** — which triangles belong to which candidate fragment, so a break partitions the existing surface instead of rebuilding it

Roblox already ships this split: a CSG union renders as one optimized mesh while its original parts remain the collision representation (`CollisionFidelity`). Prim has the same seam in `Chunk` (retained source) versus `MeshData` (disposable view), and [PRIMITIVES.md](PRIMITIVES.md) already describes "breakable structure" as linked render, collision, and fracture data. The missing piece is a typed `BreakPlan` holding the fragment graph, break threshold, and cap geometry.

A break then needs no `Breakable` class:

1. `CommandBuffer::Spawn` one entity per fragment (or `EntityAllocator::spawn` directly).
2. Insert `Body` with mass properties derived from the fragment's analytic shape.
3. Derive each `MeshData` from its fragment source, generating cap faces only at the cut.
4. Copy inherited motion from the parent with `Body::velocity_at_point` at each fragment's center — linear *and* angular, so a spinning structure breaks believably.
5. Add relations for whatever stays connected; despawn the parent.

Triangles stay minimal until the break, and the break produces box-like pieces because the boxes were retained as data all along. The author can still build with pure meshes: the decomposition is derived from overlapping source solids (CSG) rather than demanded from the visible triangles.

## 12. Case study: effects.lua (Roblox, mesh effects)

An 812-line effects module for a sword tool contains no particle system class. Every "particle" is an ordinary `Part` with a few flags: `Anchored = true`, `CanCollide`/`CanTouch`/`CanQuery = false`, `Massless = true`, plus generic properties (`CFrame`, `Size`, `Transparency`, `Color`, `Reflectance`). Mesh effects are a `SpecialMesh` child of that same part; the coroutine mutates `m.Scale` and the parent's `CFrame`/`Transparency` with the same loop used for non-mesh effects. The effect is the *composition*, not a type.

What makes it work is that the world is made of the same generic things:

- `newSlash` clones a model, hides its parts, then sweeps `GetPartBoundsInBox` along the blade path and sets `Transparency = 0` on every generic `BasePart` inside the volume. A spatial query against ordinary blocks *is* the particle system.
- `dust` raycasts and copies `ray.Instance.Color` onto the effect. A contact record feeds presentation.
- `headShadow` / `anger` / `unease` attach effect meshes with a `Weld` and animate `weld.C0` — the relation's local frame is the animated property.
- `swordGroundDrag` raycasts, clones the hit instance, makes it anchored and non-colliding, breaks its joints, and lets `Debris` expire it. The world itself becomes a temporary effect.
- `trackEffect`, a 100-effect cap, `Debris:AddItem` TTLs, a coroutine registry with a 30-second hard timeout, and `close()` cancelling every thread are a hand-written `LifecycleStore`.

This is why Roblox effects feel right and Unity's robust particle system often does not: Unity's `ParticleSystem` is a closed renderer with private particle state. It cannot query ordinary scene blocks, inherit their color, weld itself to a rig, or clone the ground into debris. Roblox's "particles" are world entities, so every world capability applies to them.

Prim already has the pieces — `Contact` records intended for sound and particles, `MotionClip`/`Track`/`MotionBindings` over semantic paths, `RelationStore`/`AnchorSet` for `C0`-style attachment, `LifecycleStore` for scoped cleanup, `TimeBase` for the tick. Slice 3 closed the write seam (`prim-property` maps semantic paths to capability sinks and writes sampled values into drives and generic value channels each tick). Slice 4 closed the read seam: `prim-effect` spawns ordinary entities at `Contact`/`RayHit` sites, opens a lifecycle for each, lets the value-only `apply_values` write `AnimatedValue` channels (no empty physics stores carried along), and derives `EffectPresentation` records that a renderer turns into meshes with alpha, tint, scale, and world placement. No `Particle` class exists at any point. `play-classic --effects` lands a thin seam-shaped sliver on contact: a trace of the world's own grammar, not fire imported from elsewhere. `Transparency` is a channel on an entity, `Debris` is a closed lifecycle, and `C0` animation is a relation drive target — the composition is the effect.

## 13. The aesthetic: simple surface, deep mechanics

Simple visuals are not a compromise in this design — they are the budget that pays for generality. A plain block can be rendered, collided, networked, attached, scripted, cloned, broken, and inspected by the same code. A bespoke mesh with bespoke shaders can be rendered, and then needs a special path for everything else. Every hour spent on visual specificity is an hour not spent on making the mechanics composable.

Roblox's magic is exactly this allocation: the hard parts (physics, attachment, replication, ownership) are real and generic, while the visible surface is plain colored solids. The complexity lives in the engine, not in the asset. The player sees a brick and can do anything with it; the engine absorbs the difficulty. "Make the hard thing look easy" is not a slogan about polish — it is an architectural decision about where complexity is allowed to live.

This also explains why the cheapest fake can beat the expensive one. Roblox's fire is one particle with a good image, and it beats fire systems with thousands of simulated particles. The reason is not fidelity — it is that the simple version makes no claim to be a *replica*. Photoreal fire invokes an external referent and invites comparison to real fire; cartoony fire invokes cartoons and invites comparison to cartoons. Both are immediately readable as "an attempt to depict something that already exists." A single image that refuses both categories has nothing to be compared against. It establishes its own referent. It is so simple that it does not need to justify itself, and that absence of justification reads as confidence.

This is what "so fake it wraps around to real" means. In a game, "real" does not mean physically accurate — it means **internally consistent and instantly legible**. Roblox fire is real because it behaves like fire inside its own world and reads in a single frame. A photoreal fire sitting next to plain colored bricks is *less* real, because it was imported from a different world's visual contract. The simplicity is not a compromise; it is the thing that makes the effect belong.

The boundary matters: this works for symbolic primitives — fire, water, bricks — where instant legibility is the job. It does not follow that *everything* should be a single image. Faces, human motion, and materials whose meaning lives in nuance need more information. The rule is not "simpler is always better"; it is "match the world's vocabulary, and never imitate a category you are not part of."

This also explains the RenderWare Studio moment: baked lighting and pre-rendered detail were presentational fakes paid for offline, so the runtime had nothing left to compute. The map opened already finished. That was not a limitation of the engine; it was a deliberate trade that bought instant completeness and "ran like a dream." The trade only becomes a limitation when the game needs the light to change and the fake cannot be replaced.

## 14. Content as document

The RenderWare moment was not about a good editor. It was about **no editor**. Opening a map was like opening a PNG: a plain window, no scaffolding, no borders, no panels of settings — just the artifact, already finished, simulating only enough logic to display itself. The tool disappeared because the file was the whole truth.

That property has a precise name: a **self-contained, self-describing document**. PNG works because it carries everything needed to draw itself. MP3 works because it carries everything needed to play itself. A Unity prefab does not work that way — it is a reference to a material GUID, a shader variant, a texture in an asset database, and a platform import setting. The file is a pointer into a *project*, so opening it requires the whole engine and all its chrome. The chrome isn't decoration; it is where the missing context gets supplied.

This is why the effect feels rare: modern engine formats are project-relative, not document-complete. It is not impossible to bring it back. The prerequisites are:

- a format that declares its own media types, capabilities, and dependencies;
- a **derived display payload** baked into the artifact, so a viewer needs no simulation to produce a frame;
- viewer discovery from the artifact itself, not from a project configuration;
- retained editable source alongside the display payload, so the document stays replaceable.

`.prim.zip` already has the first, third, and fourth: capability/media-type manifests, `ViewerRegistry` discovery, and retained sources with derived views. What it lacks is the second — a concrete viewer that opens a package with no project context at all — plus the baked display payload that makes that viewer trivial. That gap is the entire distance between Prim and the Garfield moment.

The same instinct shows up outside game engines: a file manager with a popout image viewer, a music player whose format anything can read. Different domains, identical principle — **the format should be complete enough that the viewer has nothing to configure.** Once you see it, you see it everywhere.

## 15. Nostalgia is the source still showing

"Absence of effort reads as confidence" generalizes. What makes old renders, tracker music, and licensed games feel nostalgic is not that they are worse — it is that the **source is still legible**. You can see the construction lines in an animatic, the low-poly hand in a 2004 house, the crisp bare waveforms in a tracker song. Finished polish removes those traces, and with them the evidence that a person made the thing.

This is the same source/view split as the rest of the manifesto, applied to aesthetics. A finished frame is a derived view. Nostalgia is the retained source being visible underneath it. Preferring animatics to finished pieces, or the animation before cleanup, is not a contrarian taste — it is a preference for the *source* over its polished derivative.

Garfield 2004 works for the same reason a house works and a landscape does not: a landscape is generic beauty that always works and says nothing about anyone. A house contains someone's pictures, possessions, and habits — it is intimate because it is specific. Mass appeal requires removing the specific, which is why it cannot produce this feeling. The game's lack of platforming or tutorials is not a missing feature; it is the absence of scaffolding that would have told you what to feel. You coast.

"Egg-like" is the name for work that removes that scaffolding completely: it says something but refuses to label what it says. It is not bad art — bad art says nothing. It is art that withholds the interpretive frame: who the characters are, when and where you are, what the message is, even how physics and speech work. Markiplier staring at a banana is fascinating for the same reason: the banana is ordinary, but stripped of context, your own attention becomes the content.

This resolves the paradox: if the quality is in the "failings," when is the piece finished? The quality is not in the failure — it is in the **retained information**. Cleanup removes construction lines; adding realism removes the softness; a tutorial removes the ambiguity. Each is a gain in fidelity and a loss of information. Stop where adding more would erase the sources that let you see how the thing came together.

Softness has a specific role. A low-poly render sits at the bottom of the scale — too soft for realism — so when it succeeds it reads as an artist's rendition, like clay. The softness is evidence of the hand. "Doom-cute" is the friction between threatening content and soft form, and it only works because both are visible at once. The same cross-scaling explains simple shapes and soft materials paired with realistic textures used unrealistically, hard edges and high-poly models paired with soft glows and retro reflections: different fidelity stages coexist so the seams remain visible. That is non-destructive authoring as an aesthetic, not just a workflow.

## 16. Retro realistic: materials as toys

Three kinds of "retro" are being confused under one word:

- **Modern retro** (Windows XP, Frutiger Aero) — simplistic, and optimistic about a future it believed in.
- **Modern realistic** (skeuomorphism) — simplistic and modern, but borrowed from a pre-digital past: leather, wood, paper.
- **Retro realistic** (UbFunkeys, Windows Media Player 9, The Desolate Hope, Doom, early-2000s renders) — realistic materials used in impossible, fantasy configurations. Chrome and gargoyles. Title bars with texture and detail. UI that is almost never a perfect square.

The first two have a thesis: they say what the future or the past should look like. Retro realistic has **no thesis**. It did whatever it wanted, and that is the charm. Realism appears not as a commitment to truth but as a **toy box of materials** — you can take a real texture and put it somewhere it has no business being. Wildly different custom icons per application get close to the effect, because each one is a small act of unregulated choice.

This is the same anti-category move as the confident fake. A material that isn't trying to be *correct* cannot be judged for being wrong. It is not a replica of a real surface; it is a real surface used as decoration.

Characters made of five floating cubes and a capsule for a head, covered in realistic flesh with ornate spiral patterns, are retro realistic in exactly this sense. And treating pattern as a **brush** rather than a system — chroma-keying a color with a pattern for an animation, not caring whether it follows the character's form or movement — is the logical endpoint: a presentational layer deliberately unbound from geometry. Texture mapping obeys the surface; this does not. It is a fake that refuses even the obligation to fit. Prim has no primitive for this kind of unbound overlay, which is precisely why it is hard to reuse.

Drones in music are the sonic version: a tone that does not develop, so it becomes a *space* rather than a journey. Cold, but stable enough to be comfortable. Synth drones feel even more nostalgic because they are artificial while behaving like a room tone. Feedback guitar drones feel best of all because the drone comes from a real object resonating — evidence of the hand again.

## 17. Play: mystery over explanation

"You can play modern games but you can play with old games." Tinkering with a broken Myst install — uninstalling QuickTime, tensing up during video sequences, fixing it by messing with the folder — *is* the game continued. The struggle taught you how the machine worked, which is the same pleasure as opening a finished map or a PNG: the artifact is legible and you can touch it.

Mystery is not obscurity. It is information that is present but unexplained. Walking around a 2000s game and learning its controls and objective from the world makes you pay attention and puts you inside it; a tutorial and a yellow arrow do the opposite. Knowledge becomes the key — Tunic's great move — so the capability lives on the player rather than in an inventory. Black Magic's charm was the dark cold map, the hidden hatch, the special moves you discovered by breaking the system. Players stayed for the end of that pipeline and forgot the parts they loved.

Diegetic customization is the practical expression of this: diving into a pool of lava gives you rocky skin instead of opening a menu. The world is the interface. That solves the customization problem without a UI, and it also solves the social one — players come together to share what they found. The hard case is inputs: simplifying them removes them from the learning experience. The resolution is to keep the simple, non-hostile inputs but let their *meaning* be discovered. The button is given; what it does in this place is the mystery. Non-hostile does not mean explained — it means all information is present and reversible.

Glitch hunting belongs here too. A glitch is construction lines in the simulation; a patch is cleanup. People lament patches because nobody will ever know what the game felt like before, which is the same reason animatics beat finished animation. And glitches are why a world made of parts stays alive: if everything is possible, players become the authors. That is the action figure off the shelf.

## 18. Emanation: effects as traces

A scene feels retro when the **medium and the author are visible**. Referents are hidden; decisions are not. Textured geometry hides the decisions, so texture-less geometry makes shape the focal point. Low-framerate animation shows the frames. Studs show the connector. Rare events show that someone showed up. The 2000s web before big creators and cringe culture was the same thing socially: people making things with no brand and no finished persona, just "look what I made." Polish hides the hand; the retro feeling is the hand.

This is why scene-core can be distilled without the reference. IP was never the source of the weight — it was shorthand for specificity. A house with photos of people you don't know still reads as lived-in. Replace the referent with invented specificity and the feeling survives without permission.

It also separates two things that look similar. Valorant's flat 2D effects are stylish but composite: they do not touch the world, and a professional finish hides the hand. Persona 5's effects are graphic devices whose construction is visible. The difference is not stylization — it is whether the effect admits it was made. "Lived-in" means the effect belongs to the world's substance, not to the renderer's output layer.

An effect earns its place by being a **trace** rather than a reference:

- **Grammar trace** — studs, seams, connectors: "the world is assembled from this."
- **Renderer trace** — chrome, skybox reflection, dithering, low framerates: "this is made in a computer."
- **Author trace** — footprints, wear, signatures: "someone was here."
- **Process trace** — smears, arcs, scorch: "something happened here."

Fire is none of these. It is a referent to real fire, so it says only "fire." Generic fantasy says "magic," which is not a statement about this world. Chrome smoke with studs says three things at once: the world is assembled, the medium is visible, and the substance is impossible. Galaxy smoke would say nothing new, because the galaxy is a referent with a long history on Earth. Chrome is a reflection from nowhere — it can only exist in a game, so it belongs to the game.

This also explains why studs work and bricks do not: studs are a *grammar*, meaning "connects to another thing," and a grammar can migrate into smoke. Bricks are vocabulary items and cannot. Footprints get warmer because they are traces of a specific presence, which is what emanation from a character actually means. The practical rule: make the pattern the character's own grammar rendered as an effect. Five floating cubes with spiral flesh should emit spiral or studded smoke, not fire.

For the arena map: the geometry-as-focal-point instinct is right, but set dressing is not enough. Rotating Stonehenge, rising platforms, meteors, a disco floor, and a shimmering sky are things that *happen*; they need traces of authorship too. Visible seams, diegetic mechanics you discover, effects made of the world's own pattern, and a short rare event where players show up and go all out. The rainbow sky works precisely because it is a renderer behavior, not a painted backdrop. Ephemerality is the social half: a rare event with no ranking and no brand removes the incentive to optimize, which is what lets people play.

## 19. The math world: ignorance as a material

The doomcute design problem is a level problem. If the *world* is crude, the crudeness reads as the author's limitation and the spell breaks — you feel a creator outside the screen. If only *things inside the world* are crude, the crudeness reads as an artifact and you feel a maker inside it. The substrate has to be finer than the objects. That is why "make everything low-poly" fails and "a kid in the world built a barrel out of wheels" succeeds: same visual coarseness, opposite attributed cause.

The cosmology that makes this structural has three levels:

- **The substrate is math.** Hexagons, golden ratios, analytic solids. Exact, unauthored, older than anyone in the world.
- **The creators make meshes out of the substrate.** They understand the math; their work is smooth and whole.
- **The creations make smaller math out of the substrate.** They are *made out of* math but do not work *through* it. They have the material and not the method. They cannot reach the creators' meshes, so they carve cruder and cruder primitives — fewer segments, uneven divisions, rounded trapezoids where a circle should be.

The sharp distinction is being constituted by a thing versus comprehending it. A person is made of atoms without knowing physics; these makers are made of math without knowing mathematics. Their imitations are crude precisely because the material is right and the understanding is missing. And they know it is fake — they build anyway, to get closer to the creator they cannot comprehend. That is why the simplification is *sincere* rather than lazy: it is devotional imitation. Doomcute is this sincerity made visible.

This is also the answer to "why does the world need math-based primitives." You cannot have a *bad* circle unless a good circle exists. In a polygon world, a low-segment cylinder is just a cheaper cylinder — a LOD, a budget decision, meaningless as characterization. In an analytic world, seven segments is a *deviation from an ideal*, and deviation is legible as someone's failure or style. Math primitives are not an aesthetic preference here; they are the precondition for simplification meaning anything. Your `SphereChunk` already has `segments` and `rings` fields — the "bad circle" knob is the primitive, not a hack on top of it. `Cylinder` now exists, but capsule, torus, and the rest of the analytic family are still missing, and more importantly so is a **maker relation**: if crudeness is diegetic, an object must carry who made it, and that maker's understanding must derive its segment count, not a global style flag. Without provenance as data, the cosmology collapses back into a look, and law 20 breaks.

The stacked-cube objection dissolves under the source/view split. "Cube builds are singular meshes with lots of textures so you don't have cubes stacked on cubes" is law 4: the stacked blocks are the retained authoring source — the kid's method, still inspectable — and the single textured solid is the derived render view. Roblox fails because the stacked cubes are *both* source and final frame, so you pay the triangles and see the seams whether you want them or not. If the source is retained separately, exposing the seams becomes a presentation choice (law 12): show the grammar when you want the charm, show the solid when you want the form. That is the advancement past Lego — not abandoning building blocks, but no longer being forced to display them.

One honest tension: this world has a **thesis**, unlike the retro-realistic world of the previous section, which had none. Retro realism's charm was unregulated choice — chrome and gargoyles because somebody felt like it. A mathematical cosmology cannot produce that lawlessness; it produces *sincerity* instead, and sincerity is a different pleasure. Do not try to extract both from one object — you will get a muddle. But combine this with law 16 and the thesis can be **withheld**: the player is never told the substrate is math or that there are two tiers of makers. They notice a bad cylinder and wonder who made it. The world says something and refuses to label what it says, which is egg-like by construction.

## 20. Active ragdolls: animation as a setpoint

Ragdoll Universe / Mayhem / Combat worked for a reason that is not nostalgic. The characters are independent blocks that are also the physics bodies and also the visible geometry. There is no skin, no bone hierarchy imposing a shape, no rig for physics to fight. A box has no preferred orientation, so every physics rearrangement reads as intentional rather than broken. Convex, uniform parts collide cleanly at any angle. This is "simple surface, deep mechanics" in its purest form: the character is an entity graph, not a skinned mesh. That is why it "couldn't exist anywhere else" — it needs an ontology where parts are independent entities joined by relations.

The user's own diagnosis is exact: **traditional animations are not motors.** A keyframe writes a pose; physics wants a force. Converting one to the other is a category error unless an intermediate primitive exists. That primitive is already in Prim. `MotionDrive` holds a target pose plus linear/angular stiffness, damping, and force/torque caps — a bounded velocity servo that pulls a body toward a target while contacts still act on it. `AxisDrive` on a constrained axis does the same for a joint coordinate. Drives are integrated once per step before the constraint iterations; a solver loop never multiplies their stiffness by its iteration count. `AnimationLayer` already has weight, priority, masks, and override/additive blending. Slice 3 wired the seam: `prim-property` restores each authored drive, then writes the blended sample into `target` alone — physics state and tuning are never overwritten. Bound a chain's joint targets to one track with per-joint stiffness in `PropertySources` and the root follows the curve while the tip swings under momentum. The animation/physics seam was never a missing system; it was one binding, and it is now typed.

That binding also carries a reaction policy. `DriveReaction::Balanced` is for mechanisms whose motor should load its mount. `DriveReaction::SourceKinematic` is for joint animation: the moving limb gets the motor impulse it would have received in a balanced system, but the mount absorbs the counter-impulse. Without that distinction, asymmetric left/right keyframes accumulate a net reaction torque and the whole assembly slowly twists while "only animating." This is a generic constraint datum, not a character class or a renderer special case.

This resolves the tail problem without choosing a side. Do not animate the tail by hand *or* leave it to physics. Bind the chain's joint targets to a track and give the chain a stiffness gradient: stiff at the root, loose at the tip. The root follows the authored curve; the tip swings under momentum and collision; the middle interpolates. Every joint is simultaneously keyframed and simulated — not blended between two representations, but driven toward a setpoint that physics is free to miss. "Physics-based animation" and "animation-driven physics" are the same system seen from opposite ends.

Clipping is not an argument against this; it is an argument for authored collision parameters. "Fun physics" is not realism with the volume turned down — it is a tuned layer where mass, damping, restitution, and force caps are design values. A character that flops convincingly is authored just as much as one that walks, only the authoring happens in force space. Those fields already exist on `Body`, `MotionDrive`, and `Constraint`; they currently have no authoring story, which is a tooling gap, not a primitive gap.

The honest limit: this works because the characters are blocks. The moment you skin a continuous mesh over the graph, you reintroduce the rig/physics conflict that made the technique necessary. The upgrade path is not fewer blocks but better surfaces on the blocks — patterns, materials, confident fakes — plus the drive binding. Add form back and you lose the property. This is law 11 again: upgrade appearance, never trade away the capability the simple form was buying.

## 21. Roblox as existence proof

Roblox is valuable here not as a template but as a **proof that the systems work**. It got to an ontology with generic parts, robust joints, replication, and scripting because it came first and owned its whole stack — modern engines are assemblies of acquired subsystems and feel disjointed by comparison. The lesson is not "copy Roblox." It is: coherence comes from owning the ontology, and Roblox demonstrated that an ontology of this shape can carry a world.

But its architecture was shaped by its own assumptions: everything is a `Part`, characters are `Humanoid`s, scripting exposes a class-based API. Those are laws-10 scars — places where a missing primitive became a class. You can keep the existence proof and discard the scars. Improving Roblox means generalizing what it proved, not reproducing its categories.

The originality worry dissolves under this framing. You cannot copy Roblox's code into Prim, because the code is organized around classes and a property system while Prim is organized around generic stores and relations. Porting the *behavior* forces you to re-derive it in your own vocabulary, and that re-derivation is the design work. Translation from a legacy ontology into a general one is inherently original. What would actually be copying is adding `Part`, `Humanoid`, and `Tool` as engine classes to make the importer easier — that is the escape hatch becoming the entrance, and law 25 exists to catch it.

The honest milestone is smaller than "run old Roblox games" and more valuable. The importer converts block/sphere geometry, stores scripts as inert source, and preserves every joint — `Weld`, `Motor6D`, `Snap`, `WeldConstraint` become typed relations with resolved endpoints and C0/C1 frames in `scene.json` v2. `prim-scene` then loads that document into live stores: 14,385 entities, 14,936 relations, and the same number of derived solver bindings on a real place (`finite_paycheck.rbxlx`). Joints are what make Roblox feel like Roblox: hats stay on, tools attach to hands, doors swing, characters walk. A scriptless place now has real attachment data in the running world — where "prove the ontology works" and "run an old game" coincide. `play-classic` also carries a deprecated six-block humanoid test fixture so old places can be walked; it is composed from the same bodies, anchors, relations, drives, and clips as anything else and is marked deprecated to keep it out of real game code. Script execution is a separate, later boundary; performance at 15k constraints is the immediate debt.

That is the right baseline: not a clone, not a revival, but a demonstration that the general primitives can reproduce the specific system that inspired them. A general primitive is real if it can express the thing it generalizes.

## 22. Light masks: baked lighting as a layer

The usual baked lighting is destructive: a light transport solve is multiplied into vertex colors or a lightmap UV, and the result replaces the surface. That is why it fights dynamic light — the baked contribution is still there when it should be gone, so adding a torch doubles the light or leaves a permanent bright spot. The fix is not better baking; it is not baking *into* anything.

A `LightMask` is a retained light contribution with a region and a blend policy. It is authored as data (which lights, which surfaces, which cells), and the derived bake is a view of it, exactly like `Chunk` to `MeshData`. Three operations then become trivial:

- **Scale it down for darkness.** Lower the mask intensity instead of darkening the material. The surface color is untouched, so it stays readable and editable.
- **Blend it against a dynamic source.** When a new light appears near a cell, combine mask and dynamic contribution with a declared policy (add, replace, animate weight over a few ticks). No doubled light, no permanent spot.
- **Skip what the light does not touch.** Spatial light lists record which cells each source reaches. Geometry in untouched cells keeps its mask and is not re-lit. This is the soft culling — a performance fact, not a visual fake, so law 6 is satisfied.

This is the same source/view split as everywhere else, applied to light: mask source retained, rendered contribution derived. It also fixes the part that actually made baked lighting painful — a changing world. Move a wall and you invalidate only the cells whose light configuration changed, because the mask retains *which lights produced it*. A baked result with no retained source is a cage; one with provenance is a choice.

The model-viewer payoff is the strongest argument. If a mask ships inside `.prim.zip` as an ordinary layer, a viewer with no project context can render the object under its original light without running transport or owning the scene's lights. That is law 13's "derived display payload" applied to lighting: the artifact carries enough of the answer to draw itself correctly. The viewer does not need the whole game — only the mask and the blend rule. Garfield's baked map opened already lit for exactly this reason; the difference is that here the light is a layer you can still turn down.

The honest boundary: light masks are a *presentational* layer. They do not cast shadows from new geometry or answer "where would light bounce if this moved" — that is still the dynamic solver's job. The mask says what the light *was*; the solver says what it *is now*; the blend policy is the contract between them. Trying to make the mask do both is how you get a cage.

## 23. The test

> Could a new game object be added by writing data and composing existing primitives, without changing a shared engine path?

If yes, the design is working. If no, find the hardcoded thing and delete it.

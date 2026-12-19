# Entity relationships

Roblox's `JointInstance` stores two part references and two local frames (`C0` and `C1`), then specializes behavior into weld, motor, hinge-like, and other joint classes. Prim keeps the endpoints generic and stores the relationship separately from either entity.

## Core model

- `Entity` supplies identity.
- `RelationStore<T>` stores directed endpoint pairs and a caller-defined payload. It can index every relation touching an entity and remove them when that entity is deleted.
- `Pose` is a local position and orientation. It describes an endpoint anchor and composes with an entity's world pose.
- `Constraint` is one six-axis physics relationship. Each linear and angular axis can be free, locked, limited, or spring-driven; optional force-limited drives can steer axes without changing the endpoint entities. `AxisDrive` carries its closing-speed ceiling and a reaction policy: `Balanced` loads both endpoints, while `SourceKinematic` treats the source as an inertial mount and applies the motor only to the target.
- `AnchorSet` gives an entity named local poses with open-ended labels. Labels such as `wear.head`, `grip.hand`, or `seat.sit` are data, not engine class names.
- `Body` keeps shape, mass properties, motion state, and collision participation together. Zero inverse mass/inertia make it immovable; an optional target drive can still move it. A body with mass can also have a drive, so player and vehicle control can cooperate with contacts and forces instead of replacing them. Point forces, point impulses, and velocity-at-point include angular motion, which covers moving-platform contact without player-specific platform logic.

## Reusing one relationship

A fixed connection locks all six axes. A hinge locks the three linear axes and two angular axes, leaving one angular axis free or limited. A motor is a drive on an axis. A joint animation uses `SourceKinematic` reaction: the child's motor can swing and collide, but it does not slowly twist the parent that locomotion owns. A held item is a relation between a hand anchor and an item grip anchor. A hat is the same kind of relation between a head anchor and a wear anchor. Swapping anchors or changing the constraint data changes behavior without replacing either entity.

An item can expose both a wear anchor and a rim-grip anchor. An action can move the hand toward the nearest `grip.hand` anchor, blend the constraint into place, release the `wear.head` relation, and later restore it. The item remains the same entity throughout.

`step_world` integrates a body slice, uses sweep-and-prune to find candidates, generates sphere/sphere, sphere/box, and oriented box/box contacts, resolves normal and friction impulses, corrects penetration, and returns contact records for other systems. It applies springs and force-limited drives once over the step as bounded velocity servos on anchor frames, then iteratively solves locked/limited axes and contacts. Drives are setpoints: the solver may miss them under load, but repetition never multiplies their stiffness. With `SourceKinematic` reaction, the source is an unmovable mount for the whole relation: drives, springs, and locked/limited axes all use target-only effective mass and apply only to the target. Angular impulses act at the joint anchor with induced anchor velocity cancelled, so a fast limb cannot translate or twist the mount through the positional solve. Contacts on that target are still solved after the motor step. Bodies can opt into overlap reporting without response. `raycast_bodies` uses the same analytic box and sphere shapes for interaction and hit queries. Spatial broadphase acceleration, continuous collision detection, richer contact manifolds, and stabilized constraint position correction remain future work.

## Legacy joint import (slice 1)

`prim-legacy-import` reads Roblox XML places and converts every `JointInstance` subclass and `WeldConstraint` into typed relation data in `scene.json` v2. The source class is retained as **provenance**, not as an engine type — no `Weld` or `Motor6D` class is created in Prim.

| Roblox class | `kind` | Notes |
| --- | --- | --- |
| `Weld`, `ManualWeld`, `RotateP`, `RotateV`, `JointInstance` | `weld` | Rigid attachment; all six axes locked |
| `Motor6D` | `motor` | Preserves `DesiredAngle` and `MaxVelocity` as optional fields |
| `Snap` | `snap` | `Part1` may be `null` (runtime attachment) |
| `WeldConstraint` | `constraint` | Endpoints stored as `Part0Internal`/`Part1Internal` |

Each imported joint carries both endpoint paths (resolved through a referent→path map so forward references work), the `C0`/`C1` local frames, and an `enabled` flag. Each part also retains its `referent` so the runtime can re-resolve endpoints without the XML. Unresolved referents are counted, not silently dropped.

## Runtime loader (slice 2)

`prim-scene` reads `scene.json` v2 and produces ordinary engine data — an `EntityAllocator`, a `Vec<Body>`, a `RelationStore<JointRelation>`, and an `AnchorSet` per part. No legacy-named classes appear in the runtime.

- **Endpoint resolution prefers referents.** Roblox permits duplicate instance paths, so the scene document carries both paths and unique referents; the loader uses referents first and paths as a fallback hint.
- **Frames become anchors.** Each joint's C0/C1 frames are registered as named anchors (`joint:<path>:c0` / `:c1`) on the respective parts, tagged with a `joint` label. Gameplay can reuse them as grips or wear points.
- **Kind → constraint mapping:** `weld` and `snap` are rigid (`SnapJoint` derives from `RigidJoint` in the legacy source); `motor` locks all axes except local Z, which is driven toward `desiredAngle` with `SourceKinematic` reaction; `constraint` (WeldConstraint) has no authored frames, so its anchors are derived from the parts' current poses to preserve the authored arrangement.
- **Source/view split:** the `RelationStore` is authoritative; `constraint_bindings()` derives the flat solver input on demand. Disabled relations stay in the store but never reach the solver.

`play-classic` now uses this loader instead of hand-building bodies, so imported joints actually participate in `step_world`. Validated on `finite_paycheck.rbxlx`: 14,385 bodies, 14,936 live relations and bindings, 1,251 skipped joints (disabled or missing endpoints).

## Driving joints from animation (slice 3)

A joint's drive target is an ordinary animated property. `prim-scene` exposes `AnimatedRelations`, a borrowed `DriveStore` view that lets `prim-property` write axis-drive targets into loaded joints without teaching animation what a `JointRelation` is.

- Semantic clip channels bind through `PropertyBindings` to `PropertySink::axis_drive(relation, axis)`. A door, a hat weld, and a character joint use the same path.
- `PropertySources` retains each authored `AxisDrive` (including the importer's `DesiredAngle` and its reaction policy). Each tick restores it, then overlays only `target`; stiffness, damping, force caps, and reaction survive. Removing the channel returns the joint to its authored angle.
- The `RelationStore` stays authoritative. `constraint_bindings_from(&parts, &relations)` rebuilds the solver view after animation writes, so a driven joint and a static weld are both just current relation data.
- `play-classic --animate-joints N` sweeps the first N imported motors through a procedural clip. It is an opt-in demonstration of the capability, not a script runtime: the source place is unchanged and no imported code executes.

Debt: rebuilding ~15k solver bindings every substep in demo mode is O(n) work per tick. Partitioning and immovable–immovable pruning belong with the constraint-scaling debt in the manifesto.

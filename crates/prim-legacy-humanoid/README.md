# prim-legacy-humanoid — DEPRECATED

**Test fixture only. Do not use this in game code.**

This crate exists for one job: playtesting old Roblox place files through
`examples/play-classic`. It is a **fidelity fixture**, so it follows the classic
R6 reference before following Prim's preferences:

- exact R6 block sizes and joint anchor layout (`Neck`, two shoulders, two hips);
- classic palette: blue Torso, yellow Head and arms, green legs;
- counter-swinging arm/leg walk cycle on the legacy four driven axes;
- Roblox default movement values in the harness: `WalkSpeed 16`, `JumpPower 50`,
  gravity `196.2`.

It is still deliberately a compatibility boundary, not an engine template:

- no `Humanoid` class, no special simulation category, no privileged core path;
- six ordinary `Body` parts with ordinary `Chunk` shapes;
- five ordinary `RelationStore` attachments using the shared `Constraint`
  payload;
- one ordinary `AnimationClip` writing `AxisDrive` targets through
  `PropertySink`;
- all rendering goes through the same `mesh_from_chunk_lit` path as the map.

Known fidelity gaps are stated plainly: there is no `HumanoidRootPart`, no
face decal rendering, no Humanoid state machine, no scripted animation, and no
native Roblox character controller. Collision and drives approximate the result
through the shared solver rather than reproducing Roblox's internal controller.

The imported place is appended to, never rewritten. The rig can be omitted with
`--no-legacy-rig` in `play-classic`. The crate is marked `#![deprecated]` so any
new use produces a compiler warning.

If you are building a character for a Prim game, compose your own bodies,
anchors, relations, drives, and animation channels. This rig is a historical
fixture, not the recommended pattern.

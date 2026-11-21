# Timestamped multiplayer and replay

The networking design is a shared simulation driven by timestamped inputs. The same timeline primitives should serve online play and single-player demos.

## Input streams and control slots

An `InputStream` is a source of named actions. A control slot binds that stream to an entity or entity recipe and records which session-owned interface surfaces belong to it. Other entities remain world-owned. The slot is a set of relationships and ownership data, not a privileged `Player` class.

When a stream joins, the game applies a project-defined control-slot recipe: create or bind the controlled entity, map its semantic input actions, and assign owned UI surfaces. Do not blindly clone every node beneath a player hierarchy. Each capability declares whether it is per-controller, shared, or world-scoped, and the slot recipe instantiates only the per-controller pieces.

HUD ownership is separate from simulation authority. A local pause menu can belong to one input stream while the shared world and its entities remain server-owned.

## Predicted player and authoritative shadow

The client's visible player predicts its movement from local input for responsiveness. The server runs the same movement and interaction systems against the received input timeline; this authoritative simulation is the server-side shadow from the original design. It can be mirrored to the owning client as a translucent debug representation, but the visual shadow is only a view of the authoritative state.

The server validates interactions and hit claims by replaying the relevant input and world history at the claimed tick, then checking the resulting collision or interaction. It does not accept client hitboxes or client positions as truth. Presentation output such as local-only sounds, particles, and debug visuals is routed by capability and execution context; it is not handled by copying scripts and suppressing arbitrary side effects afterward.

The original correction rule was asymmetric: if the shadow drifted a little, move the shadow toward the player; if the gap was large, correct the player toward the shadow. Keep that as a tunable policy idea, but do not silently trust small client position offsets. A safer default is to keep server state authoritative, smooth small corrections on the client, and hard-correct the client when it leaves the allowed error envelope. Repeatedly accepting small offsets can accumulate into a large cheat.

## Shared time and replay

Input frames, state snapshots, scheduled events, and global timers use the same simulation tick. Timers should carry start and end ticks so clients can display them immediately and correct their clock from later server updates. An event needs a stable ID and its effective tick so late arrival can be replayed or ignored consistently.

Single-player demo files can store the same input stream IDs, timestamped action frames, and deterministic event markers. Optional periodic state snapshots let a viewer seek without replaying from the beginning. The game can therefore use one replay path for local recording, rollback, and network reconciliation.

On disconnect, the server continues authoritative simulation with an explicit timeout policy, such as neutral input or a project-defined idle controller. On reconnect, the client resets or restores from the latest authoritative snapshot and replays inputs newer than that snapshot. Continuing the client's old physics state as if it were authoritative is unsafe: an unobserved collision can make later motion diverge sharply.

## Current implementation

`prim-net` now provides `InputTimeline` for per-stream input frames, `StateHistory<T>` for tick-indexed snapshots, `ControlSlots` for stream-to-entity/UI ownership, `ReplicatedTimer` for start/end ticks, and `EventTimeline` for scheduled markers. They are data primitives only. Slot recipes, server/client transport, fixed-step replay, authoritative shadows, hit validation, timer synchronization, and correction policy are not implemented yet.

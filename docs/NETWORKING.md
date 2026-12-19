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

`prim-net` now provides `InputTimeline` for per-stream input frames, `StateHistory<T>` for tick-indexed snapshots, `ControlSlots` for stream-to-entity/UI ownership, `ReplicatedTimer` for start/end ticks, and `EventTimeline` for scheduled markers. `RelevancyIndex` is a uniform-grid broadphase over entity cells; `RelevancyView::refresh` narrowphases against a `ComponentStore<Pose>` and returns per-connection enter/leave deltas. The pose store stays the source of truth and results are ordered by generational handle.

`Snapshot` carries opaque capability bytes and relations at one tick. `diff` computes changes, `encode_delta` writes a versioned packet, `decode_delta` parses it with length checks, and `DecodedDelta::apply` reconstructs the sender's snapshot from the matching baseline. `DeltaEncoder` keeps one baseline and a bounded pending window per opaque connection ID; an `ack` advances the baseline only when that tick was actually sent. `encode_pose` / `decode_pose` provide a 20-byte quantized transform for the common capability. Selection is deterministic: entities by `(index, generation)`, then by capability or relation ID.

The other direction is `encode_input_frame` / `decode_input_frame` and their batch forms. Frames carry tick, sequence, and ordered named actions with digital, scalar, vector2, or vector3 values. The decoder rejects non-finite values, duplicate action names, invalid UTF-8, and impossible lengths instead of trusting the wire. Recorded frames go into `InputTimeline` at their stated tick, not their arrival order.

`replay_state` reconstructs state at a tick from the newest retained `StateHistory` snapshot and those tick-indexed frames, using a caller-supplied step rule; `max_ticks` bounds the work. `review_claim` wraps that into `ClaimReview` evidence for a `HitClaim` (stream, tick, source, target, opaque evidence bytes). Neither returns a verdict: hit validity and identity remain caller policy. The harness test `received_input_replays_to_a_claimed_tick` proves the recorded loop can reconstruct a changed state.

The harness also has a caller-side `WorldReplay` that rebuilds the authored body/constraint world, replays frames cloned from the live `InputTimeline`, and uses the same mover rule and `step_world_scheduled` as the authored run. Its test compares every replayed entity pose against the live world after 20 ticks, proving deterministic fixed-step replay of actual simulation state rather than only replaying evidence.

`CorrectionPolicy` / `plan_correction` turn caller-owned tolerances into a `CorrectionPlan`: ignore, ease toward authority (with slerp for rotation), or snap. `pose_error` supplies a default mixed position/rotation metric; `plan_correction_with_error` accepts a project metric instead. The primitive returns a suggested pose only — applying it and timing reconciliations are still caller policy.

`ShadowPair<T>` stores two caller-role-labeled `StateHistory` lanes, compares them at one tick or at the newest authoritative tick, and finds the newest common tick. `ShadowDifference` borrows both states; `reconcile_pose_at` projects caller state to `Pose` and returns a `PoseShadowReconciliation` containing the plan. For `ShadowPair<Pose>`, `pose_plan_at` is the direct form. The lanes are never mutated by comparison, and no entity, player, or authority rule is introduced. The harness plans from a real authoritative pose emitted by the loop.

The harness's `ClientCorrectionLoop` is the caller-side application half: it records predicted poses, observes authoritative poses from received snapshots, and applies matching `CorrectionPlan`s to its own local pose lane. It lives in the harness because timing and acceptance are client policy; `prim-net` still only supplies the passive plan and shadow evidence. Tests verify a received pose is applied without touching the authoritative store and that repeated reconciliations converge under the configured threshold.

`ClockSample` carries the four ticks of one request/response exchange. It validates local and remote monotonicity and rejects a negative implied round trip. `ClockWindow` retains a caller-sized sample window; `estimate` returns the median offset, minimum round trip, maximum offset deviation as jitter, and sample count. `ClockEstimate` can translate ticks both ways with saturation, but it never changes a clock or decides whether the estimate is trustworthy. `encode_clock_sample` / `decode_clock_sample` and their batch forms use version 1 LEB128 framing and validate samples on decode. The harness sends one through the real envelope/fragment link before estimating against its own tick clock.

The harness's `ClientClockController` is the caller-side acceptance/application half: caller-supplied sample count, jitter, and round-trip thresholds decide whether an estimate is retained, and translations use only that retained estimate. Rejected samples stay in the bounded window so later estimates can recover. This is client policy in the example, not a `prim-net` authority or a clock adjustment.

`prim-boundary` is the transport seam: packet envelopes with sequence/ack/channel, MTU-derived fragmentation and out-of-order reassembly, an unacknowledged-sequence tracker, and a session-state registry. It uses the same LEB128 integer convention as `prim-net`. It owns no sockets and makes no authority decisions.

`prim-transport-udp` supplies the first concrete socket half: a `UdpSocket` wrapper that maps peer addresses to stable opaque connection IDs and moves byte arrays. It never inspects payloads. A test carries a real `prim-net` delta over the socket through packet framing, 24-byte fragments, and reverse-order reassembly, then applies it to a baseline snapshot. Transport choice remains a crate boundary, not an engine concept.

`prim-transport-websocket` supplies a std-only RFC 6455 adapter: HTTP upgrade parsing/response, masked client frames, unmasked server frames, size limits, ping/pong and close handling, and stable opaque connection IDs. It carries boundary bytes as binary frames and rejects WebSocket message fragmentation because `prim-boundary` already owns fragmentation. Tests carry a delta through 24-byte boundary fragments, send a clock sample, and exchange handshake offer/reply over real TCP. Transport choice stays a crate boundary, not an engine concept.

`prim-transport-loopback` supplies a deterministic in-process link with seeded drop, duplication, and reordering. It never sleeps or uses an OS socket, so loss behavior is reproducible. Tests prove that reordered fragments still reassemble into one packet and that `RetransmitQueue` leaves unacknowledged sequences outstanding after loss, then clears them by resending the same sequences with no new sequence numbers. The caller chooses the tick and timeout; the queue only reports what is due.

`HandshakeOffer` / `HandshakeReply` are the minimal connection-opening messages: version, fixed nonce, opaque payload, and an opaque connection ID in the reply. `answers` only checks version and nonce echo; identity checks, ticket validity, and acceptance policy stay with the caller. A UDP test opens a `SessionRegistry` record, exchanges offer/reply over the socket, and moves the session from `Connecting` to `Active`.

The headless `scale-harness` ties both directions together: client input frames -> packet envelope -> MTU-limited fragments (sent in reverse order) -> seeded loopback link -> reassembly -> `InputTimeline` -> scheduled physics driven by those inputs -> `ComponentStore<Pose>` -> per-client `RelevancyView` -> delta bytes -> the same boundary back to client snapshots, with acks simulated one tick late. It verifies that each client reconstructs its authoritative view exactly and reports view changes, wire changes, bytes, packets, and input bytes per tick. The fifth CLI argument selects `clean` or `lossy`; lossy injects seeded drop, duplication, and reordering, and the harness retries missing fragments by index. At 200 bodies / 12 clients, packets rise from 24 per tick (clean) to roughly 28-31 (lossy) while reconstruction stays exact.

These are data primitives plus UDP, WebSocket, and deterministic lossy loopback adapters. Shadow lanes, replay evidence, correction plans, and clock estimates with a versioned wire format exist as data, and the harness demonstrates a caller-owned correction application loop. Slot recipes, a QUIC adapter, negotiation policy and ticket validation, authoritative-shadow policy, and hit-verdict policy are not implemented yet. Capability payload meaning belongs to the subsystem that owns the capability; the wire format does not know what a byte string represents.

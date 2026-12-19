# Loom roadmap: small surface, honest boundaries

> This document separates **intentional scope limits** from **missing work**.
> A small engine is only efficient if the omissions are deliberate and visible.

## The goal

Loom is a bare-engine primitive engine. It owns data shapes, relations,
capabilities, fixed-step time, and backend-neutral views. It does **not** own a
game kind, a content library, a scripting language, or a compatibility layer as
its ontology.

The target is:

> small surface area, deep correctness where it counts, explicit scope everywhere else

That is different from a small engine that is simply incomplete. The test is
whether a missing feature is a boundary we chose, a documented simplification,
or work we still owe.

## Three kinds of “small”

### 1. Intentional non-goals

These are not planned as core Loom features. They may exist later as separate
adapters, recipes, or opt-in examples, but they must not enter shared paths.

| Area | Boundary | Why it is not core |
| --- | --- | --- |
| Game kinds | No `Player`, `Weapon`, `NPC`, `Team`, or `Tool` type in shared crates | A recipe of entities, capabilities, relations, bindings, and clips is more general |
| Legacy compatibility | Adapter at the importer/capability boundary | Compatibility cannot become the engine's object model |
| Networking | No transport, replication graph, or authoritative server in the kernel | One clock and value channels are enough for a later boundary; the transport is not a primitive |
| General scripting VM | Language-neutral `ScriptApi` / `CommandBuffer` host only | A VM is a separately versioned dependency, not part of the geometry/body kernel |
| Combat resolution | Action timelines and effect descriptors only | Damage, teams, hit reaction, and scoring are authored recipes, not engine kinds |
| NPC AI | No scheduler or behavior tree in core | Bodies, input streams, anchors, and relations already accept externally driven control |
| Editor shell | No monolithic editor process | Sources, derived views, and project packages are inspectable without one |
| Full old-client parity | Not claimed | No reliable 2016 pixel-exact oracle exists; Novetus is a visual/feel oracle only |

A non-goal is not an excuse to hide a needed primitive. If a recipe keeps
requiring the same privileged type check, the primitive is missing and should be
extracted.

### 2. Efficiency wins

These are places where the current design is genuinely smaller than a
traditional engine because one typed concept replaces many special cases.

| Instead of | Loom has | What this removes |
| --- | --- | --- |
| Per-tool tint code | `prim-color` roles + authored palettes | Hand-edited accessory textures and accessory-specific renderer branches |
| Material-specific shadows | One generic shadow pass driven by world lighting | Lighting/material class branches in the renderer |
| Renderer-specific filter flags | Declared `TextureSampling` + capability checks | Silent backend degradation and per-texture hacks |
| `ColorShift_Top/Bottom` as tint sliders | Lighting tint separated from palette remap | Confusing illumination changes with albedo changes |
| `Player` / `Tool` classes | Entity + capability + relation recipes | `is_*` checks in shared systems |
| Layout-label binds | Physical `qwerty.*` / `mouse.*` IDs | Input behavior changing with keyboard layout |
| Hardcoded class loads | Immutable registry + restricted handles + provenance | Hidden mutations and capability bypasses |
| Per-game action scripts | `prim-library` state machines and timelines | Game-kind IDs in shared runtime code |
| Lua-as-runtime | `late` as an authoring surface lowering to native data | A second runtime ontology |
| Copied content sources | Place file as data oracle, RBXL never runtime source | Guessed numbers and invisible substitutions |

Efficiency means **fewer concepts with wider composition**, not fewer features
in the abstract.

### 3. Truthful omissions

These are not non-goals. They are open work, recorded so “small” cannot quietly
mean “missing a ton”.

- `MotionSource::Path` and rate sources: drawn strokes are not yet retained
  non-destructively.
- Hardware connection adapters: the contract exists, adapters do not.
- Constraint scaling: `step_world_scheduled` now sleeps still assemblies and
  prunes immovable/sleeping bindings, but a loaded ~15k-binding place still
  needs profiling and region-level partitioning. Contact generation already
  has sweep-and-prune broadphase.
- Streaming XML importer: the current DOM path works but has high peak memory.
- GPU consumption of resolved color-remap descriptors: current demo bakes CPU
  views.
- Runtime palette file loading: palettes are currently authored in the demo.
- Editor-side live authoring for library documents.
- Any claim of exact 2016 renderer or script-host parity.

See `docs/MANIFESTO.md` §9 for the long debt list. When an item is completed it
should be struck through there with evidence, not silently forgotten.

## Fidelity is a separate axis

Chaos Canyon work is narrow but deep. It is not “small” in effort, only in
breadth. The rules for that slice are:

1. the place file is the data oracle;
2. recovered source modules are the mechanics oracle;
3. Novetus is a visual/feel oracle only;
4. missing legacy IDs are reported, never substituted;
5. source-backed values keep their provenance in docs and tests.

This is why exact R6 layout, asset IDs, timers, animation IDs, and BrickColors
are recorded even though the engine itself has no `Humanoid` class obligation.

## Current milestone

**Done and validated:** primitive kernel, body/contact/constraint slice,
legacy scene import, R6 and Chaos Canyon fidelity slice, generic shadow pass,
declarative texture sampling, color primitive, `prim-library`, all authored
Sabre action definitions, `late` lowering, capability checks, effect cleanup,
and the opt-in `play-classic` library harness.

**Done:** the first Sabre source audit is recorded in `docs/SABRE_AUDIT.md`.
Exact runtime constants, camera-direction policy, raycast policy, and slash
sound IDs were added to `sabre.json`/`sabre.late` as data with provenance; they
are not gameplay consumers yet.

**Done:** generic read-only `LibraryTrace` in the opt-in `play-classic` library
harness. It reports committed state/action/variant/transition/effects/cooldowns
to the debug HUD without writing animation or body state.

**Done:** inventory as a generic library primitive. `InventoryDef` /
`InventoryInstance` author stable slot/item IDs, capability-checked loads, config
provenance, event-driven item movement, simulation-tick commits, and explicit
`Faulted`/`Recovering` recovery. Sabre data adds one `slot/hand/right` and an
`inventory/sabre/hands` container. The opt-in `play-classic` harness can load
one caller-supplied inventory ID and report committed slot items/states in the
read-only `LibraryTrace` HUD; no input, animation, or body consumer is wired.
Evidence boundaries are recorded in [`INVENTORY.md`](INVENTORY.md) and
[`SABRE_AUDIT.md`](SABRE_AUDIT.md).

**Done:** a generic text/message substrate in `prim-library`. `TextChannelDef` /
`TextRuntime` author stable channels, bounded transcripts, command names and
aliases, stable events, capability guards, config provenance, ordered
simulation-tick commits, and typed dispatch/rejection data. It is deliberately
not a chat system: identity, transport, persistence, moderation, and UI stay in
adapters. Chat, terminal output, object text, and NPC dialogue are consumers.
The boundary is recorded in [`TEXT.md`](TEXT.md). No harness panel or command
consumer is wired yet.

**Done:** headless `scale-harness` exercises both directions in one loop:
client input frames -> packet/fragment boundary -> `InputTimeline` ->
`step_world_scheduled` -> `ComponentStore<Pose>` -> `RelevancyIndex` ->
per-client `RelevancyView` -> `Snapshot` delta encode/decode/apply -> the same
boundary back to client snapshots, with acks simulated one tick late. It checks
that every client reconstructs its authoritative view and that recorded input
drives physics. Versioned
delta and input formats plus per-connection ack state live in `prim-net`;
packet envelopes, fragmentation, and session records live in `prim-boundary`.
`prim-transport-udp` adds the first real socket adapter: stable peer-to-connection
mapping and byte-array send/receive, with a test that carries a delta through
framing, 24-byte fragments, and reassembly. `prim-boundary` also gains
`RetransmitQueue`, which reports due entries from caller-supplied ticks; the
seeded `prim-transport-loopback` link injects drop/duplicate/reorder and proves
fragments reassemble and lost sequences recover by resending under a clean link.
`HandshakeOffer` / `HandshakeReply` add versioned nonce echo with opaque payloads;
a UDP test exchanges them and activates a `SessionRegistry` record. `replay_state`
and `review_claim` reconstruct past state from `StateHistory` + `InputTimeline`
with a caller-supplied step rule and return evidence, never a verdict; the
harness replays its received input to a claimed tick. The harness's `WorldReplay`
goes further on the caller side: it clones recorded frames into a fresh authored
world, runs the same mover rule and scheduled physics step, and reproduces every
entity pose from the live run after 20 ticks. Run with
`cargo run -p scale-harness -- 200 12 2 240 [clean|lossy]`. `CorrectionPolicy` /
`plan_correction` produce ignore/ease/snap plans from caller-owned tolerances
without applying them. The harness runs over a seeded in-process link with a
`lossy` profile that injects drop/duplicate/reorder; caller-owned retries by
fragment index keep every client view exact. `ShadowPair<T>` stores two
caller-role-labeled history lanes, compares them at a tick, and projects poses
into `CorrectionPlan` evidence without mutating either lane or owning a player.
The harness adds a caller-owned `ClientCorrectionLoop` that applies matching
plans to a local pose lane, proves a received authoritative pose can be applied
without touching the server store, and converges to the tolerance threshold over
repeated ticks. `ClockSample` / `ClockWindow` / `ClockEstimate` validate timestamp exchanges
and aggregate median offset, minimum round trip, and jitter without adjusting
any clock; version 1 sample and batch codecs carry them over the same boundary,
and the harness sends one through the link. The harness's `ClientClockController`
applies caller thresholds for sample count, jitter, and round trip before
retaining an estimate for tick translation, without adjusting a clock. A
std-only WebSocket adapter performs the RFC 6455 upgrade, moves opaque binary
frames over TCP, answers pings, and carries boundary fragments, clock samples,
and handshake messages in tests. Negotiation policy, a QUIC adapter,
hit-verdict policy, and an authoritative server are still absent; the remaining
policy-shaped pieces stay caller-owned rather than engine ontology.

**In progress:** finishing Sabre as an opt-in consumer, then moving through the
planned sequence below. Visual review of derived color views and the library
trace HUD remains open.

**Not committed:** all work after `a90ddb0`. No commit happens without explicit
approval.

## Planned sequence

This is the intended product order. It is a sequence of consumers, adapters, and
authored data, not a list of new engine kinds. Each phase must add both a
runnable demo and a regression test; a phase is not done because the code exists.

1. **Finish Sabre.** Make the opt-in Sabre consumer actually usable: equipment
   lifecycle, input routing, animation/body response, and gameplay-facing
   effects as adapters over the existing library data.
   - **Proves it works:** equip/unequip travels through generic inventory
     events; the tool attaches to the authored hand slot; the authored
     animation responds; one attack produces one staged effect; input stays
     capability-gated and no Sabre branch enters shared runtime code.
2. **Chat APIs and text in general.** Build on the generic text substrate:
   channels, bounded transcripts, command names and aliases, stable events,
   capability guards, and typed dispatch/rejection data. Chat, terminal output,
   authored object text, and NPC dialogue are consumers. Chat must not become a
   privileged engine ontology or acquire game-kind IDs in shared paths.
   - **Proves it works:** one local terminal/chat view over a channel; a command
     emits an event and local text output; a denied command is visible and does
     not mutate the transcript; object text and an NPC dialogue line reuse the
     same channel, formatting, and entry path.
   - **Boundary:** online transport, sessions, moderation, and persistence wait
     for the identity phase unless the first text consumer is deliberately
     local-only.
3. **Old rig and entity logic.** Implement the old rig as a real fixture, then
   iron out entity roles/extensions, ownership, relations, and lifecycle
   behavior against it.
   - **Proves it works:** the old rig loads as authored data; stable handles
     survive spawn/despawn; ownership, relations, and lifecycle cleanup are
     exercised by a fixture test; no `Player` / `NPC` / `Tool` engine kinds are
     introduced.
4. **New animations for the backdoor book.** Author and test new clips,
   timelines, and tables without changing the existing animation sampling,
   table, or timer semantics.
   - **Proves it works:** new authored clips play through the existing sampler;
     clip switching, loop wraps, and transitions use the same measured-angle
     policy; existing animation regressions remain unchanged.
5. **New movement logic.** Add source-shaped movement rules behind data and
   capability gates, preserving fixed 60 Hz simulation behavior.
   - **Proves it works:** a movement mode is selected as data, the same input
     stream produces deterministic poses at 60 Hz, and no new mode leaks a
     game-kind branch into shared physics.
6. **Fun rendering.** Extend scene, lighting, material, texture, and color data
   declaratively so backends can consume it without game-specific renderer
   branches.
   - **Proves it works:** a backend consumes a resolved descriptor through a
     declared capability; no accessory-specific shader branch is added; the
     same scene data renders through the generic path.
7. **Build the game around build stuff.** Compose gameplay, building, and
   placement recipes on top of the bare engine. Those recipes stay data and
   adapters, not new fundamental engine kinds.
   - **Proves it works:** placement, snapping, undo, persistence, and
     permissions are composed from existing primitives and tested as recipes;
     no building-specific type becomes part of the engine ontology.

## Engineering next steps

Within that sequence, the next concrete engineering steps are ordered by what
increases correctness without widening the engine ontology.

1. **Sabre binary source reader.** Add a binary RBXL module reader to the import
   boundary so the next module-level comparison does not depend on a lost
   `/tmp` extraction. Do not guess unavailable values.
2. **Palette files.** Load authored palette documents with stable IDs,
   fingerprints, provenance, and capability checks. No game-kind palette IDs.
3. **GPU remap capability.** Let a backend consume a resolved remap descriptor
   instead of adding accessory-specific shader branches.
4. **Project package completion.** Keep `.prim.zip` self-describing so a viewer
   needs no external GUID database.
5. **Hardware adapters.** Add device adapters behind the existing input stream
   contract, not as player-specific code.
6. **Scaling.** Add broadphase/sleep/partitioning only where measured place
   loads show the need.

The product sequence above is authoritative for priority; this list is the
concrete engineering backlog inside it. Chat, old-rig, movement, and build work
enter this backlog only after their boundaries and exact source evidence are
known.

A first read-only [definition viewer](DEFINITION_VIEWER.md) now exercises the
definition/instance split for the legacy R6 fixture. Its next step is not more
editing controls but the publication contract: stable revision, fingerprint,
required capabilities, and derived assets before anything streams to a client.

## Decision rule for new work

Before adding code, answer all five questions:

1. Is this an independent data shape or operation, or only a recipe?
2. Can it be expressed with existing capabilities and relations?
3. If it needs a new primitive, what is the smallest typed form?
4. What exact source or authored decision proves its values?
5. How will a user see its provenance and know it failed honestly?

If question 4 has no answer, the work is invention and should stay out of the
fidelity path. If question 5 has no answer, it is not engine infrastructure.

## Success metric

Loom succeeds when adding a new source-backed behavior feels like **authoring
data against stable primitives**, not like expanding a class hierarchy or
teaching the renderer about another game object.

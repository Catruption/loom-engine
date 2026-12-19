# prim-library

Generic library/config/state/effect/action primitives for Loom. No game-kind
systems live here.

## Authored Sabre document

`data/class/sabre.late` is the Loom-format authoring source for the source-backed
Sabre class. `data/class/sabre.json` is the native Loom library-document view and
parity oracle: `lower_late(sabre.late)` must deserialize to exactly the same
`LibraryDocument`. Both were authored from read-only inspection of the Sabre
place and its `classconfig` / action timeline modules. No Sabre Lua was copied
into the repository, and the RBXL is not a runtime source. The source boundary
and current coverage are recorded in [`../../docs/SABRE_AUDIT.md`](../../docs/SABRE_AUDIT.md).
The glyph and relation contract lives in
[`../../docs/LATE_LOOM_PROFILE.md`](../../docs/LATE_LOOM_PROFILE.md); notation
is a source surface only and lowers into the existing library primitives.

Source-backed values in the document:

- action IDs, attack names, animation registry names, cooldowns, queueability,
  manual-cooldown flags, modes, forms, and binds come from `classconfig`;
- timeline durations are the maximum authored frame key in each action's
  timeline module, interpreted at the source `1/60` frame rate. This is a
  documented simplification: source animation assets can outlast the last
  authored command frame, so a policy opened on the last authored frame (such
  as `Dreaming` frame 44) coexists with Loom's `Recovery` boundary;
- `Startup` boundaries are the first hitbox frame where one exists, otherwise
  the first authored timeline frame;
- the `Dreaming` keyframes at frames 4, 29, and 44 carry the exact source sound
  IDs, hitbox values, dash values, and followup-cancel event from its timeline;
- all keyboard binds use physical identity (`qwerty.w`, `qwerty.leftcontrol`)
  and mouse uses `mouse.M1`. They are never active-layout labels;
- PvE two-key binds are ordered direction vectors, not simultaneous chords:
  `S -> A` is `Dreaming`, while `A -> S` is `Teatime`. The sequence is armed by
  `mouse.M1` and expires after the source `resetTimeout = 0.6s` (36 ticks at
  60 Hz). This keeps source-distinct vectors such as `W -> S` (`SalvoMisery`)
  and `S -> W` (`UpperSlash`) distinct. Classconfig order is preserved exactly,
  including `Stir`'s `S -> D` in both forms;
- one bind can carry source-backed variants. `Taunt` keeps one `T` bind and one
  cooldown, but art plays `ItemTaunt` (frame 27/134) while aberrant alternates
  `AberrantTaunt` (frame 2/96) and `AberrantTaunt2` (frame 3/103). Variant
  selection is generic form/rotation data in `ActionDef`, not Sabre Rust code;
- static shortcuts follow `resolveInputAction`: the bound action's fallback is
  consulted only while that action is active or cooling, the fallback's own
  cooldown is checked, and a fallback from the active scope clears the queue and
  force-interrupts the current scope before re-launching on the next committed
  tick. `Dreaming -> BlueHour` is authored data, not a Rust special case;
- cooldowns are keyed by the source cooldown key `definition.attack or
  actionName`, so any future actions sharing an attack also share a cooldown.
  `manualcooldown` disables automatic arming. The source captures a target on
  the first hit, checks the valid mark at authored frame 61, consumes it after
  the scope ends, arms `salvoMisery_SABRE_ARTS` server-side, then starts the
  followup. Loom authors the check as a frame-61 result event and the consumed
  mark as `cooldown_arm_event`; `ActionRuntime` arms it generically through
  `observe_cooldown_event()`. The explicit `arm_cooldown()` remains available
  for direct result callers;
- cancellation has two source policies. `CancelInc`/`CancelExc` timeline frames
  set both `cancelable` and `actionable` from an include/exclude rule; a live
  scope that accepts a request via `cancelable` force-interrupts, while
  `actionable` accepts at most one scope-level followup before the runner queue
  is used. Authored examples are `Dreaming` frame 44 (`Only BlueHour`) and
  `SalvoMisery` frame 44 (`Exclude SalvoMisery`);
- `LastDawn` frame 69 is authored as a PvE `Any` actionable window until a
  request is accepted. That follows the only bound `custom = "opencancelwindow"`
  reference, in `overhead`/`LastDawn`. The extraction is ambiguous: the delivered
  `eventcommands` has no `custom` handler, a duplicate timeline module is
  unreferenced, and two uninvoked backends use different policies (one timed
  `setcancelable`, one untimed `setactionable`). No uninvoked `0.35s` policy was
  imported into `LastDawn`.

Derived stable IDs such as `attack/sabreDawn`, `animation/sabre/SabreDawn`,
`model/sabre/tool`, and `effect/sabre/sabredawn/hitbox` are library-local IDs,
not Roblox asset IDs. Legacy asset IDs that were not resolved from authenticated
source are intentionally absent; no lookalike or adjacent-ID substitutions were
made.

Effect definitions are cleanup-aware markers, not render/damage implementations.
The generic `ActionEffectBridge` observes committed action steps and spawns
temporary effect instances with the action state machine as source. Cleanup is
driven by simulation ticks, owner destruction, respawn epoch changes,
state-guard failure, and explicit state cleanup declarations. Effect spawn
failures are reported as data and cannot fault the authoritative action machine.

The `Dreaming` effect lifetimes are derived from its authored timeline:
groundcracks live from frame 4 to the first hitbox at frame 29 (25 ticks), and
the frame-29 effects live through the authored timeline end at frame 44
(16 ticks, inclusive).
They observe `Startup`/`Active`; effects never author those states.

The runtime owns the state machine, cooldown table, one-current/one-queued
policy, and event bridge. Game-specific behavior stays in the authored document;
only generic capability graduates into Rust code.

## Inventory primitive

`InventoryDef`, `LoadedInventory`, and `InventoryInstance` are generic library
containers, not an engine kind. A definition names stable slot IDs, the
capability an item must provide, optional authored initial item/state, and the
stable item IDs a slot may accept. Loading validates slot, item, state-machine,
and capability references before any instance exists; config keeps the same
provenance as classes.

Runtime state is private. Callers queue semantic events (`store`, `equip`,
`unequip`, `remove`, `fault`, `recover`) and one simulation `step` commits at
most one transition per slot. Item writes happen only from a staged request
whose event matches the committed transition; guards are rechecked first. There
is deliberately no public item or state setter.

`sabre.late` / `sabre.json` add `inventory/sabre/hands`, `slot/hand/right`, and
the existing `instance/sabre/tool` as data. The exact evidence boundary and
missing legacy IDs are recorded in
[`../../docs/INVENTORY.md`](../../docs/INVENTORY.md) and
[`../../docs/SABRE_AUDIT.md`](../../docs/SABRE_AUDIT.md). The opt-in harness can
load one inventory ID and report committed slot items/states in the read-only
`LibraryTrace` HUD, toggle a slot from its physical digit key, and render an
equipped item's authored model at the legacy grip. Those are harness consumers;
the library still owns no input, body, animation, or gameplay policy.

## Model primitive

`ModelDef`, `LoadedModel`, and `ModelPartDef` describe renderer-neutral authored
geometry: an ordered part list, an optional anchor part name, and per-part
shape, local transform, size, color, transparency, reflectance, mesh scale, and
optional exact authored mesh asset ID. Loading validates transforms, ranges,
mesh/shape consistency, and anchor uniqueness before any consumer sees the
model. Attaching an anchor to a grip, slot, or world pose is consumer policy.
A missing mesh byte source is an asset-store capability gap and is reported
through `LoadedModel::mesh_assets()`; it is never replaced with another asset.

## Text primitive

`TextChannelDef`, `LoadedTextChannel`, and `TextRuntime` are generic ordered
text state, not an engine kind or a chat system. A channel names a stable ID,
bounded retention capacity, a maximum text size, and commands that map names to
stable events and capability requirements. Loading validates capacity, command
names, and capability references before any runtime exists; config keeps the
same provenance as classes.

Runtime state is private. Callers queue plain messages or command text, and one
simulation `step` commits them in submission order. Messages receive stable
per-runtime IDs and are retained up to capacity. Commands check their capability
guards at commit and emit typed dispatches; denied commands emit typed
rejections. Commands never mutate world state directly.

Chat, terminal output, authored object text, NPC dialogue, and notices are
adapters over this substrate. Identity, transport, persistence, moderation, and
UI are deliberately absent. The full boundary is recorded in
[`../../docs/TEXT.md`](../../docs/TEXT.md).

## Harness adapter

`play-classic` demonstrates opt-in consumption behind its `library-runtime`
Cargo feature. `examples/play-classic/src/library_runtime.rs` keeps the registry
immutable and shared, gives each owner entity a restricted `RegistryHandle` and
its own action/effect state, and reports step results as data without writing
bodies, joints, animation, or render state. The harness supplies a document
path, class ID, capability grants, and optional profiles through generic CLI
flags; no game-kind ID is embedded in the adapter. A read-only `LibraryTrace`
reports the committed state, action, variant, queue, transition, events,
effects, and cooldowns as data for the debug HUD. The harness still does not
convert those reports into animation or body writes.

## Invariants

- One authoritative state per machine; callers dispatch events, never write
  state.
- One transition commits per simulation tick.
- Guards are pure declarations and are rechecked before commit.
- Timeouts use simulation ticks only.
- Faults exit through `Faulted` rather than softlocking.
- Effects are temporary instances with explicit cleanup, never states.
- Config resolution records provenance: class defaults, referenced configs,
  prefab layer, selected profiles, instance overrides.
- `FrameworkRegistry` declares available capabilities. Runtime owners start
  from `RegistryHandle::restricted()` and grant a subset; both catalog and
  handle grants are checked before a class load commits. `RegistryHandle::new()`
  remains an unrestricted authoring/parity handle.
- Instances reference definitions by stable ID; placement/slot binding is data.

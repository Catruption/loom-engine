# Inventory as a library primitive

> Inventory is library data and authoritative slot state, not a new engine kind.
> The Sabre entry is a consumer of that primitive, not a Sabre-specific type in
> shared code.

## What exists

`prim-library` now owns a generic inventory container:

- `InventoryDef` lives at library root with stable `LibraryId` slot keys.
- `InventorySlotDef` declares the stable slot ID, the `Capability` an item must
  provide, an optional authored initial item/state, and the stable item IDs the
  slot may accept.
- `LoadedInventory` is an immutable, resolved view with config provenance, a
  stable state-machine reference, checked slot/item references, and the union of
  required capabilities.
- `InventoryInstance` is per-holder authoritative state. Callers can read items
  and states, but cannot write either. Movement happens only through semantic
  events and a simulation-tick `step`.

Public event methods are `store`, `equip`, `unequip`, `remove`, `fault`, and
`recover`. There is deliberately no `set_item` or `set_state`.

## Load-time checks

`FrameworkRegistry::load_inventory` fails before an instance exists when:

- the entry is not an `Inventory` kind or has no `InventoryDef`;
- a slot key does not reference a `Slot` entry;
- a slot key disagrees with its embedded stable ID;
- an initial item has no initial state, or vice versa;
- an initial or allowed item entry does not provide the slot's `accepts`
  capability;
- the inventory's state-machine reference is missing or has the wrong kind;
- a restricted `RegistryHandle` has not granted every requirement, including
  requirements contributed by slot entries.

Config is resolved through the same layers used by classes: entry defaults,
referenced configs, authoring layers, profiles, then instance overrides. Every
value keeps its provenance.

## Tick semantics

Each slot has one state machine and at most one pending item request. A request
is dispatched as an event; it does not mutate the item immediately. On `step`:

1. the underlying machine selects one deterministic, guard-checked transition;
2. guards are rechecked before commit;
3. only if the committed transition's event matches the pending request is the
   staged item write applied;
4. a timeout, fault, rejected event, or unrelated transition cannot silently
   store or remove an item;
5. staged effects, emitted events, and rejections are reported as data.

Only simulation ticks advance time. A second request for the same slot before
`step` returns `InvalidInventoryRequest` instead of overwriting the first.

## Faults and recovery

Inventory machines must leave nonterminal states through events or timeouts.
`Faulted` and `Recovering` are authored states rather than softlocks. Recovery
returns to `Stowed`, which means "safe ready slot"; `Empty` is the transient
state after `remove`, and `store` is accepted from both `Empty` and `Stowed`.
This prevents a recovered slot from claiming to be empty while still holding an
item.

## Sabre data

`crates/prim-library/data/class/sabre.late` and its JSON oracle now author:

- `state_machine/sabre/inventory` with `Empty`, `Stowed`, `Equipped`,
  `Faulted`, `Recovering`, and deterministic transitions;
- `inventory/sabre/hands` with one `slot/hand/right`;
- `instance/sabre/tool` providing `cap/inventory/item/sabre`;
- `slot/hand/right` providing `cap/slot/hand` and accepting only that tool
  capability;
- the existing `actions.unequip = "qwerty.u"` config value.

These stable IDs are library-local. They are not claims about legacy Roblox
asset IDs or inventory GUIDs.

### Evidence boundary

Exact local source evidence supports an equip/unequip lifecycle and an inventory
constraint, not a full legacy container schema:

| Source | Supported statement |
| --- | --- |
| `sabre.txt:3` | the Sabre tool is intended to be the only c0 animated tool in the player's inventory |
| `sabre.txt:9` | equipping/unequipping the tool equips/unequips the weapon |
| `WeaponFramework.lua:38-39,356,377` | `Equip` / `Unequip` operations and an `Equipped` flag exist |
| `UGC.luau:5,18-27` | UGC state tracks whether the sword is out |
| `sabre.json` config | `actions.unequip = "qwerty.u"` is source-backed |

No exact legacy inventory asset IDs were found locally. None were invented. The
slot and state-machine IDs above are deliberately derived library IDs for a
generic container. They encode safe behavior, not old-client parity.

## `late` authoring shape

Inventory entries use the existing `late` lowering path:

```text
λinventory/example/hands := {
    |- [λcap/inventory]
    λstate_machine := λstate_machine/example/inventory
    λslot := [λslot/hand/right, λcap/item/example, λinstance/example/tool, λstate/Stowed, [λinstance/example/tool]]
}
```

The fifth field is the allowed-item list. A slot may use `-` for no initial item
or no initial state; validation requires the two to be present together.

## Read-only harness HUD

`examples/play-classic` can load one optional inventory from the same library
document behind its existing `library-runtime` feature:

```text
--library-json path --library-class class/sabre \
  --library-inventory inventory/sabre/hands \
  --library-capability cap/inventory --library-capability cap/slot/hand
```

The adapter calls `InventoryInstance::step` on the same simulation ticks as the
action runtime and appends committed slot items/states to `LibraryTrace`. The
HUD line shows the slot, current item, current state, and a `*` when this tick
changed the item, for example:

```text
inventory slot/hand/right=instance/sabre/tool@Stowed
```

This is observation only. No keyboard event, animation drive, body write, or
gameplay consumer is wired. There is deliberately no Sabre branch in the shared
runtime; the inventory ID is caller-supplied data, exactly like the class ID.

## Not yet wired

Equip/unequip input, tool attachment animation, inventory UI, drag/drop, stacking,
and gameplay effects remain separate adapter decisions. They must dispatch the
generic events above and must not add a Sabre branch to shared runtime code.

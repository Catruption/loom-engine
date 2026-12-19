# Sabre source audit

> What was checked, what is represented in Loom data, and what is deliberately
> not claimed. This is an audit of source-backed authoring, not an old-client
> parity certificate.

## Evidence boundary

Read-only source files inspected in this pass:

| File | Role |
| --- | --- |
| `/run/media/cashmere/Creationism/Projects/Coding/roblox files/sabreactions.luau` | main Sabre runtime script; config constants, camera attack direction, raycast policy, slash sound IDs |
| `/run/media/cashmere/Creationism/Projects/Coding/roblox files/sabreDawn.luau` | `sabreDawn` timeline consumer; PvE animation speed multiplier |
| `/run/media/cashmere/Creationism/documents/Sabre/sabre_main.lua` | reduced main/config view; walk speed and combat multipliers |
| `/run/media/cashmere/Creationism/documents/Sabre/sabre_attacks.lua` | older attack functions used for behavior cross-check |
| `crates/prim-library/data/class/sabre.json` | native Loom library view and parity oracle |
| `crates/prim-library/data/class/sabre.late` | authoring source that must lower to the same document |
| `/run/media/cashmere/Creationism/Projects/Coding/roblox files/sabremoment2-client NEW.rbxlx` | XML place file; exact equipped `content.Sabre` hierarchy, part CFrames/sizes, mesh IDs, R6 grip attachment, and equip `Motor6D` |

Some local Sabre `.rbxl` / `.rbxm` files are binary. `prim-legacy-import` only
parses XML/RBXLX in this pass, so no values were re-derived from those binaries
here. The XML place above was parsed for the equipped model. The previous module
extraction under `/tmp/opencode/sabre_src` was not retained. Values already
established in `sabre.json` are treated as previously source-backed data; this
audit does not pretend to re-prove them. No Lua/Luau source was copied into the
repository.

## Already represented

| Source-backed behavior | Loom representation |
| --- | --- |
| 15 action IDs, attack keys, animation names, cooldowns, binds | `ActionDef` entries in `sabre.json`; `late` lowering regression |
| Ordered PvE two-key vectors | generic vector sequence state with source `resetTimeout = 0.6s` |
| Form/mode variants and `Taunt` alternation | generic `ActionDef` variants |
| `Dreaming` frames 4/29/44 | keyframe effects, exact sound/hitbox/dash config, cancel event |
| `SalvoMisery` frame 44 and 61 | exclude-cancel window and result event arming manual cooldown |
| `LastDawn` frame 69 | PvE actionable window with documented source ambiguity |
| `Dreaming -> BlueHour` static shortcut | generic action shortcut data |
| Effect lifetimes and cleanup | cleanup-aware `EffectDef` markers and `ActionEffectBridge` |
| Instance/slot/model/class relation | `Prefab`, `Slot`, `Model`, `Class` entries |
| Hand inventory container (derived) | `InventoryDef` with `slot/hand/right`, `state_machine/sabre/inventory`, and allowed item `instance/sabre/tool` |

Details and provenance are in `crates/prim-library/README.md`.

## Added as generic inventory data

Local source evidence supports a Sabre equip/unequip lifecycle and an inventory
constraint. It does **not** provide exact legacy inventory container IDs,
slot-instance GUIDs, or a full container schema. The Loom representation is a
generic `InventoryDef` and a slot state machine with derived stable IDs.

| Source | Supported statement | Loom representation |
| --- | --- | --- |
| `sabre.txt:3` | Sabre tool should be the only c0 animated tool in the player's inventory | `inventory/sabre/hands` allows only `instance/sabre/tool` in `slot/hand/right` |
| `sabre.txt:9` | equipping/unequipping the tool equips/unequips the weapon | `Stowed <-> Equipped` transitions, with `actions.unequip = "qwerty.u"` preserved as config |
| `WeaponFramework.lua:38-39,356,377` | `Equip` / `Unequip` operations and `Equipped` flag exist | event-driven `inventory/equip` and `inventory/unequip` requests |
| `UGC.luau:5,18-27` | equipped state tracks whether the sword is out | slot state machine is authoritative; no direct item/state setter |

No exact legacy inventory asset IDs were found locally. No adjacent or lookalike
IDs were used. The IDs above are library-local stable references.

## Added in this pass as data only

These values are captured from exact local source lines. They are **not**
consumed by gameplay systems yet; storing them is provenance, not execution.

| Source | Captured key(s) |
| --- | --- |
| `sabreactions.luau:48-50` | `source/runtime.hitbox_scale_mult`, `knockback_mult`, `damage_mult` |
| `sabreactions.luau:51-57` | `combat_mode`, `force_sabre_ownership`, `no_cooldown_expression`, `force_ugc`, `palette_swap_cooldown` |
| `sabreactions.luau:67-82` | flat camera-forward policy, minimum magnitude `0.1`, fallback `(0, 0, 1)` |
| `sabreactions.luau:100` | `source/rate_expression = "1/60"` |
| `sabreactions.luau:114-116` | raycast filter `Exclude`, `RespectCanCollide = true` |
| `sabreactions.luau:123-128` | four exact slash sound IDs |
| `sabre_main.lua:7-19` | `default_walk_speed = 16`, multiplier cross-check |
| `sabreDawn.luau:58-64` | PvP `1.0` / PvE `1.5` animation speed multipliers |

A regression asserts every captured value, its type, and provenance through
`config/sabre/source`.

## Added as generic model data

The equipped Sabre is `content.Sabre:Clone()` welded to the R6 right arm by a
`Motor6D` named `Handle` (`Part0 = RightArm`, `Part1 = Sabre.Handle`, default
`C0`/`C1`). The R6 `RightGripAttachment` is `(0, -1, 0)` with an identity frame
and the authored `Grip` is identity. `model/sabre/tool` stores the exact 17-part
hierarchy relative to `Handle`, all at color `4286626779` (`[128, 187, 219]`),
transparency `0`, and the authored `SmoothPlastic`/reflectance values.

| Part class | Count | Reader |
| --- | --- | --- |
| `Part` with sphere `SpecialMesh` | 6 | primitive sphere |
| `Part` with cylinder `SpecialMesh` | 4 | primitive cylinder |
| `Part` with brick `SpecialMesh` (`SwordRange`) | 1 | zero scale, not rendered |
| `MeshPart` | 6 | authored mesh ID + bounding-box placeholder |

The six exact missing mesh IDs are `1125478`, `9753878`, `3270017`,
`11376946`, `1031410`, and `11442510`. Their bytes are not embedded in the XML
(`MeshData`/`PhysicsData` are empty, `VertexCount 0`), and asset delivery
returned authentication/404 errors for `15040181500`. No substitute geometry or
adjacent asset ID is used; the harness reports each ID and draws a translucent
bounding box. The primitive parts render from authored data now.

## Deliberately not implemented

These remain source features, not Loom features. They are either engine-boundary
deferrals or separate adapters/recipes.

- damage, stun, knockback, and hitbox geometry resolution;
- humanoid/body drives from `setHum`, dash motion, and walk-speed changes;
- animation playback and keyframe forwarding;
- palette swapping, UGC ownership, and equip/unequip UI wiring; inventory data
  exists, the opt-in harness reports committed slot items/states in its
  read-only HUD, and physical digit keys toggle slots, but no body or animation
  consumer does;
- server/client replication and ownership arbitration;
- the Roblox script runtime itself.

`EffectDef` markers describe lifetime and cleanup only. They do not render,
damage, or own bodies.

## Open questions

- The `LastDawn` open-cancel-window extraction ambiguity is unchanged; see
  `crates/prim-library/README.md`.
- The binary Sabre places need a binary RBXL reader before a fresh module-level
  comparison can be made. Adding that reader is an importer boundary task, not
  a reason to guess missing values.
- Inventory is a generic primitive, but the Sabre entry is intentionally minimal:
  one right-hand slot, one allowed tool, derived stable IDs, and no legacy
  inventory asset IDs. Any richer container schema needs exact source evidence.
- Runtime constants are now data but have no generic consumer. A future consumer
  must be capability-gated and must not introduce a Sabre-specific branch in a
  shared crate.

## Rule for continuing

Only add Sabre values that can be pointed at in exact source bytes. If a source
module is unavailable, record the absence. If a behavior needs a new engine
concept, extract the smallest generic primitive first.

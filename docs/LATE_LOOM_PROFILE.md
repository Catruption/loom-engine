# Loom format profile for `late`

This is the authoring notation for Loom library data and derived views. It is
**not** a runtime interpreter. Source written in this profile lowers to the
existing `LibraryDocument` / `ActionDef` / `ConfigMap` primitives, with the
source-backed `crates/prim-library/data/class/sabre.json` as the oracle.

Core `late` may use Greek letters as memory-slot numbers (`α=1`, `β=2`, …).
The Loom format profile deliberately does **not** import that rule. Here `α`
is only a variable/cell signifier; identity comes from stable `λ...` library
IDs.

The current lowering covers complete library documents: `capabilities`, `α`
cells, `π` primitive definitions, and every `λ...` registry entry kind.
`crates/prim-library/data/class/sabre.late` is the authoring source, and a
regression asserts that lowering it equals the `sabre.json` oracle.

## Symbols

Sort glyphs attach to names. Each creates a different typed sort.

| Glyph | Variant | Sort | Meaning |
|---|---|---|---|
| `α` | `Alt+1` | `Cell<T>` | view-local mutable variable |
| `ƒ` | `Alt+F` | `Op<A,B>` | capability-gated host operation |
| `λ` | `Alt+L` | `Id<K>` | stable library identity, including `λcap/...` |
| `π` | `Alt+P` | `Form<I,O,C>` | primitive form / lowering rule |

Relations connect sorts.

| Input | Display | Meaning |
|---|---|---|
| `:=` | `:=` | define a symbol |
| `<-` | `<-` | mutate a cell |
| `:` | `:` | compose / conjoin values and operations |
| `->` | `→` | lower a form to a library ID |
| `\|-` | `⊢` | require a capability ID |
| `∈` | `∈` | type / sort membership |
| `@` | `@` | at a tick or through a lens |
| `!` | `!` | guard |
| `↻` | `Alt+O` | loop |
| `↷` | `Alt+J` | jump |

`->` and `\|-` are the canonical input forms. `→` and `⊢` are display variants
supplied by the editor or font; they are never a keybind to memorize. The only
Alt variants are ones whose mnemonic matches the glyph's name or reading.

There is no `κ`. Capabilities are ordinary library IDs such as `λcap/combat`.
There is no `↦`. Keyframes use `@`.

## Primitive definitions

A primitive is notation, not a Rust special case. Its definition declares a
parameter signature, a lowering target, a capability requirement, and mappings
into the existing data model.

```text
πcombat/hitbox := [ρ ∈ ℝ, x ∈ ℝ, y ∈ ℝ, z ∈ ℝ, d ∈ ℝ, s ∈ ℝ]
                -> λeffect/sabre/sabredawn/hitbox
                |- λcap/combat
                {
                    λconfig/hitbox/radius := ρ
                    λconfig/hitbox/offset_x := x
                    λconfig/hitbox/offset_y := y
                    λconfig/hitbox/offset_z := z
                    λconfig/hitbox/damage := d
                    λconfig/hitbox/stun := s
                }
```

Mappings are typed by their stable prefix:

- `λconfig/...` lowers into `ConfigMap` entries.
- `λcancel/...` lowers into `ActionCancel`.
- `λevent/...` lowers into an `EventId`.
- the `-> λeffect/...` target lowers into `ActionKeyframe::effects`.

A primitive that cannot name a valid target, or that lacks its required
capability, fails at compile/load time.

## Action definitions

```text
λaction/Dreaming := {
    attack    := λattack/sabreDawn
    animation := λanimation/sabre/SabreDawn
    cooldown  := [60]

    timeline := @60 {
        startup  := [29]
        duration := [44]

        @29 : πcombat/hitbox[15.0, 0.0, 0.0, -7.5, 15, 1.0]
        @44 : πaction/cancel[
            Only,
            [λaction/BlueHour],
            λevent/action/cancel/BlueHour
        ]
    }
}
```

`@60` is the authored tick rate. `@29` and `@44` are keyframe offsets. `:` is
composition: “at this tick, apply this lowered form.”

Actions with `manual := [+]` may also author `λarm_event := λevent/...`. That ID
lowers to `ActionDef::cooldown_arm_event`: the result boundary that arms the
manual cooldown when `ActionRuntime::observe_cooldown_event()` observes it. This
keeps result-triggered cooldowns in library data instead of game-specific Rust.
Result primitives target `λaction/result` and lower their `λevent/...` mapping
into `ActionKeyframe::events`; `πaction/checkfollowup` is the source-backed
instance used by Sabre's frame-61 followup check.

## Model definitions

A model is renderer-neutral authored geometry. Its origin is the model's own
space; `λanchor` names the part a consumer should place at a grip, slot, or
world pose. Parts are ordered data, not a class hierarchy:

```text
λmodel/tool := {
    provides := [λcap/model/tool]
    λanchor := "Handle"
    λpart := {
        name := "Handle"
        shape := Sphere
        size := [0.6, 0.6, 2.8]
        offset := [0, 0, 0]
        rotation := [1, 0, 0, 0, 1, 0, 0, 0, 1]
        color := [128, 187, 219]
        transparency := 0
        reflectance := 0.6
        mesh_scale := [1, 1, 1]
    }
    λpart := {
        name := "Blade"
        shape := Mesh
        size := [1.25, 1.09, 11.71]
        offset := [0, 0.3, -4.25]
        rotation := [-4.7e-05, 1, -2.1e-06, 0.996, 4.8e-05, 0.087, 0.087, 2.1e-06, -0.996]
        color := [128, 187, 219]
        mesh := 11442510
    }
}
```

`shape` is `Box`, `Sphere`, `Cylinder`, `Wedge`, or `Mesh`. `offset` and the
row-major `rotation` are relative to the model origin. `size` is the authored
part size; `mesh_scale` is the authored mesh multiplier, so zero on any axis
marks a part with no visible geometry. Only `Mesh` parts carry `mesh`, the exact
authored asset ID. Texture, mesh bytes, and attachment placement are consumer
capabilities; a missing mesh is reported rather than substituted.

## Text channel definitions

Text channels lower into `TextChannelDef`. They are library data, not a chat
system:

```text
λchannel/local := {
    provides := [λcap/text]
    λcapacity := 128
    λmax_text_bytes := 1024
    λcommand := [
        λcommand/local/help,
        ["help", "/h"],
        λevent/local/help,
        [λcap/text/admin]
    ]
}
```

`λcapacity` and `λmax_text_bytes` are optional; defaults are 256 records and
4096 bytes. A `λcommand` list is `[command id, names, event, optional
capabilities]`. Names are exact aliases for lookup and must be unique after
trimming, removing one leading `/`, and lowercasing. Required capabilities are
checked when a queued command commits on a simulation tick, not when it is
queued.

## Boundaries

- Notation is a source surface, not a second ontology.
- `α` cells are view-local. They never author authoritative state.
- `ƒ` host operations are capability-gated and cannot be assigned to.
- `λ` IDs are immutable references.
- `π` forms are compile-time only; their lowered `λ...` target is what runs.
- No Sabre Lua, RBXL content, game kinds, or layout-label binds enter this layer.
- Current `sabre.json` remains the parity oracle for generated data.

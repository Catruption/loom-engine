# Custom rig source specification

## Decision

The authoritative authored source for the custom rig is the `Animation and clothing`
scene in `/run/media/cashmere/Creationism/Projects/3D stuff/blender models/PLAYTHING - Ragdoll.blend`.
This is a source-of-truth decision for authored geometry and rig intent, not a
decision to import the `.blend` as runtime data.

Observed source snapshot:

| Field | Value |
| --- | --- |
| File | `PLAYTHING - Ragdoll.blend` |
| Size | `967945334` bytes |
| SHA-256 | `ccc0e26631c812c5096bc07c030898b86c1cb90afbe0185b1665337c0c21f22b` |
| Blender | `5.2.2 LTS` |
| Authoritative scene | `Animation and clothing` |

Re-record the hash and size whenever the source is intentionally revised. An
unexplained hash change is a provenance failure, not a silent rebase.

### Non-authoritative sources

| Source | Role |
| --- | --- |
| `New rig` | Improved-rotation construction reference; may inform future rig design, but does not replace the authored scene. |
| `Unity export.` | Unfinished export experiment; not a runtime source. |
| `Skins` | Future cosmetic research; not an authority for geometry, rig, or gameplay. |
| `Ragdoll-Rig.003`, `Ragdoll-Rig.002` | Observed rig objects; reference only. Neither is the authority selected for this spec. |

No other scene, object, export, or adjacent rig is promoted to authority by an
import or by a derived view.

## Ownership rules

1. The `.blend` is retained source. It is never rewritten, split, or pruned to
   satisfy a runtime importer.
2. Runtime data is a definition with a stable library ID. Instances reference
   definitions; placement is data, not ownership.
3. Render meshes, collision proxies, mass properties, procedural surfaces, and
   physics poses are derived views. They are disposable, regenerable, and must
   carry provenance back to the retained source.
4. There is no destructive DCC-to-runtime pipeline. Mirrors may be generated
   and thrown away; the authored library/source is not a mirror.
5. The runtime does not depend on Blender at load time. No `.blend`, RBXL, or
   DCC scene is runtime source.
6. Overrides are sparse deltas. Resolution order is instance override > selected
   profiles > referenced config defaults > class defaults. A derived value may
   not silently become an authored value.
7. Cosmetics remain open for design, but no weapon, class, game-kind, or
   networking behavior is introduced by this spec. Gameplay definitions would
   be versioned or snapshot-on-spawn, never live-linked to this source.

## Animation boundary

The current physics-based animation is liked behavior and may be a secret
feature. It stays intact as a distinct derived view. This spec does not change
`prim-anim`, `prim-property`, or the physics-driven character path.

Authored pose clips, if added later, target semantic paths through existing
`MotionBindings`; they do not take ownership of the physics rig, replace the
current feel, or write back to the source scene. A skeletal view would be
another derived view, not a promotion of `New rig` or any other reference rig.

## Measured source evidence

These are measurements of the authoritative scene, not new engine constants.
They constrain future derived views and must be reproduced before a generator
can claim source fidelity.

### Vertex exclusions

Some construction vertices are not surface vertices. Derived render/collision
views exclude them; the source objects retain them.

| Object | Excluded vertex indices |
| --- | --- |
| `Arm.R.001` | `8`, `9` |
| `Arm.L.001` | `8`, `9` |
| `Leg.R.001` | `8` |
| `Leg.L.001` | `8` |
| `Torso.002` | `12`, `13` |
| `Head.004` | none; all vertices are surface |

### Head profile

`Head.004` is measured as a radius profile around a sheared centerline. For a
height `z`, the centerline is `cy = -0.0050628 * z`. Between each shoulder and
end, `t = clamp(|z - shoulder| / |end - shoulder|, 0, 1)` and:

```text
r(z) = cap_r + (R - cap_r) * (1 - t^p)^q
```

Common mid radius: `R = 1.27479`.

| Region | Shoulder `z` | End `z` | Cap radius | `p` | `q` | Fit max | Fit RMS |
| --- | --- | --- | --- | --- | --- | --- | --- |
| Bottom | `-0.43005` | `-1.22586` | `0.55781` | `2.80548` | `0.52785` | `0.00350` | `0.00269` |
| Top | `+0.45375` | `+1.25495` | `0.44645` | `2.94250` | `0.60388` | `0.00284` | `0.00209` |

A derived head surface must stay within these recorded fit bounds or the
derivation needs a documented, source-backed reason for differing.

## Derived-view contract

- **Render view:** generated from the authoritative surface, ignoring the
  recorded construction vertices. It never becomes the source mesh.
- **Collision view:** an explicit proxy with its approximation documented.
  It does not inherit render tessellation or claim exact DCC collision.
- **Mass view:** derived from retained geometry/material profiles with
  provenance; not a number smuggled in as authored data.
- **Animation view:** the existing physics-driven motion remains the runtime
  view unless explicitly replaced by a separately authored derived view.
- **Library view:** definitions live at the library root and are referenced by
  stable ID. No game kind is implied by a rig definition.

## Done criteria

This spec is final when:

1. `Animation and clothing` is treated as the sole authority and all other
   rigs/scenes are referenced only as non-authoritative views.
2. Any generated view reproduces the recorded exclusion list and head-profile
   fit, or documents a source-backed deviation.
3. The retained `.blend` hash is unchanged unless a source revision is recorded.
4. No animation-system behavior, physics-driven feel, game-kind system, or
   destructive import pipeline has been introduced.
5. Runtime data still references stable definitions rather than DCC objects or
   file paths.

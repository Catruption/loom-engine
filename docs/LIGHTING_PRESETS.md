# Lighting presets as resolved data

> Design contract. This describes the intended preset layer over generic
> lighting primitives. Current source-backed Chaos Canyon lighting remains the
> fidelity target; this document defines how additional styles can coexist
> without becoming game kinds.

## The claim

Presets are easy only when they are data plus capability requirements, not
renderer branches.

The shared backend must never contain:

```text
if preset == "roblox_2016" { ... }
else if preset == "jsrf" { ... }
else if preset == "renderware" { ... }
```

That turns presets into game kinds. Instead, presets select generic lighting
primitives and declare how authored fields are interpreted.

```text
authored/source lighting data
        ↓
LightingSource + provenance
        ↓  resolve preset/profile/overrides
LightingPreset evaluator
        ↓
immutable per-frame LightingView
        ↓
generic render backend
        ↓
ShadowFrame / fog / material uniforms / sky passes
```

The backend consumes only the derived view. It does not know whether a preset
came from Roblox 2016, JSRF, RenderWare, or a hand-authored mood.

## Non-goals

- No game-kind branches in shared crates.
- No silent fallback to a different lighting model.
- No fake fidelity status.
- No mutation of authored source lighting data by the renderer.
- No replacing missing textures/assets with adjacent IDs.
- No claiming pixel-exact behavior without a trustworthy oracle.

## Layers

### 1. `LightingSource`

`LightingSource` is provenance, not policy. It holds raw authored data:

- place `Lighting` fields;
- clock time and latitude;
- brightness;
- ambient / outdoor ambient;
- ColorShift;
- `GlobalShadows`;
- fog color and range;
- spot-light provenance;
- source identity and field offsets.

Chaos Canyon currently authors `GlobalShadows = false`. A `--shadows` harness
flag is an explicit override and must be reported separately from the imported
value.

### 2. `LightingPreset`

A preset is a declarative interpretation.

```text
λlight/roblox-2016
  source-model : roblox-lighting-v1
  ambient-model : flat
  direct-model : key+fill
  normal-response : saturate
  fog-model : linear-range
  shadow-policy : authored-global-flag
  color-pipeline : brightness+color-shift
  material-response : vertex-baked-lambert
  capabilities :
    λcap/render/directional-light
    λcap/render/flat-ambient
    λcap/render/fog-linear
    λcap/render/vertex-direct-bake
  fidelity : source-traced

λlight/jsrf-inspired
  ambient-model : hemisphere
  direct-model : key
  normal-response : cel-ramp
  fog-model : exponential-height
  shadow-policy : global-with-ambient-preserved
  color-pipeline : exposure+lut
  material-response : per-fragment-toon
  capabilities :
    λcap/render/directional-light
    λcap/render/hemisphere-ambient
    λcap/render/cel-ramp
    λcap/render/fog-height
    λcap/render/tone-lut
    λcap/render/shadow-map
  fidelity : visual-approximation
```

A preset may declare values, functions, and capability requirements. It does
not inject shader source. If a preset needs a new rendering primitive, add that
primitive generically and give it a capability ID.

### 3. `LightingView`

`LightingView` is the immutable renderer-facing snapshot for one frame.

It may contain:

- resolved light direction;
- ambient/key/fill or equivalent preset values;
- fog parameters;
- exposure and grade parameters;
- material response flags;
- optional `ShadowFrame` reference;
- provenance/preset ID for diagnostics.

The renderer never edits this view. Shadowing attenuates the directed
contribution in the material path; authored ambient remains visible.

### 4. Generic backend primitives

The renderer implements reusable primitives, not presets:

- directional key light;
- fill light;
- flat and hemispheric ambient;
- `saturate(n·L)`, wrapped lighting, half-Lambert, and ramp/banding responses;
- linear, exponential, and height fog;
- brightness, tint, ColorShift, and LUT/grade;
- shadow map with declared caster/receiver policy;
- sky, celestial, and star passes;
- optional per-fragment lighting material variant.

The current vertex-baked path stays for source-shaped Roblox behavior and
performance. Richer per-pixel response is a generic material capability, not a
preset-specific renderer fork.

### Shadow quality evidence

Roblox's public engineering notes compare voxel lighting with shadow maps
(https://roblox.github.io/future-is-bright/compare.html). Voxel shadows are
naturally soft but lose small casters; shadow maps preserve geometry and give
crisp character shadows, but need a shadow atlas, light/froxel lookup, and
careful handling of skylight, translucency, and cascade coverage. Modern Roblox
still trades resolution against range, so cascade seams, texel aliasing, and
weak contact shadows remain possible. "Roblox-like" is therefore a set of
declared capabilities — map resolution, cascade splits, filtering, softness,
skylight factor, receiver/caster policy — not one fixed shader branch.

The current single-cascade map in `prim-render` is an explicit
`visual-approximation`: packed depth, bilinear decode, 2x2 PCF, light-space
texel snapping, and a 0.35-stud softness ramp. It does not claim Roblox parity,
old or modern.

## Fidelity status

Every preset carries a status that tooling can display.

| Status | Meaning |
| --- | --- |
| `source-traced` | Derived from traced source formula/fields; exact data provenance. |
| `behavior-parity` | Behavior matches source rules; pixel equality not proven. |
| `visual-approximation` | Same broad look, but not source-verified. |
| `mood-only` | Intentional style choice with no source-fidelity claim. |

Roblox 2016 can be `source-traced` because the lighting formula, clock/latitude
direction, ColorShift, fog, and authored flags are known. JSRF- and
RenderWare-inspired presets must be `visual-approximation` or `mood-only` unless
source traces or trustworthy measurements are added.

There is no reliable pixel-exact old-client oracle for Chaos Canyon. Preset
validation uses source-derived formulas, authored flags, and explicit renderer
rules. User visual judgment decides whether something looks broken; it is not a
claim of old-client frame parity.

## Resolution

Lighting values resolve like other Loom data:

```text
instance/region override
  > selected profile / lighting preset
    > referenced config defaults
      > source Lighting defaults
```

Resolution is not injection. It produces a derived `LightingView` and retains
provenance for each resolved field.

A missing required capability is a hard failure naming:

- the preset ID;
- the first missing capability ID;
- the affected source field or derived field.

No different model is silently substituted.

## Coexistence

Very different visual styles can coexist because they share the same boundary:

- authored source stays immutable;
- presets are data;
- capabilities gate availability;
- backend implements generic primitives;
- shaders declare typed bindings in
  [NATIVE_SHADERS.md](NATIVE_SHADERS.md);
- scenes reference presets by stable ID as described in
  [SCENE_CLASSIFICATION.md](SCENE_CLASSIFICATION.md).

Game names may appear in data IDs. They must not appear in shared engine
control flow.

## Current state

The current renderer traces Roblox source lighting into `WorldLighting`,
bakes direct fractions into vertex `normal.w`, applies a generic shadow pass
from `WorldLighting::light_direction()`, and preserves authored ambient when
shadowed. That is the source-backed baseline.

This document is the target for extracting that behavior into
`λlight/roblox-2016` and adding additional presets without touching shared
renderer branches except to add genuinely new generic primitives.

## Acceptance criteria

The preset layer is complete when:

1. a preset is authored as data with stable ID and capabilities;
2. unknown capabilities fail explicitly;
3. source provenance is retained through resolution;
4. the backend consumes only `LightingView` and declared primitives;
5. no shared crate branches on a game/preset name;
6. fidelity status is visible and truthful;
7. new styles can be added without replacing source-backed behavior;
8. missing exact data is reported, never faked.

# Native shader assets without injection

> Design contract. This describes the intended extension model for shader and
> lighting data. The current macroquad backend still owns built-in material
> shaders; this document defines how packaged shaders enter that backend
> without runtime patching.

## The claim

Preventing injection must not mean preventing extension.

An asset package should be able to carry its own shaders as ordinary, readable
data. The engine loads them through declared capabilities and typed bindings.
It never splices source into a host shader, hooks a draw call, or interprets a
script to change rendering behavior.

A shader is native when:

1. it has a stable library ID such as `λshader/roblox-default` or
   `λshader/toon-keyed`;
2. its inputs, uniforms, textures, and required capabilities are declared;
3. its backend sources are files in the package;
4. the backend compiles/loads it through the material system;
5. its provenance and fidelity status are retained.

It is not native if it arrives as a string fragment, a monkey-patched material,
a generated source template with arbitrary injection points, or a Lua/Luau
callback. Loom rejects those; `late` is the preferred authoring surface for
declarative shader and lighting data.

## Non-goals

- No shader class hierarchy.
- No `if preset == "roblox_2016"` branches in shared renderer code.
- No per-game renderer fork.
- No silent fallback when a capability is missing.
- No fabricating a texture, shader, or lighting model that the source did not
  provide.

Game names may appear in data IDs (`λshader/jsrf-inspired`), but the engine
only sees a stable ID plus capabilities.

## Entry shape

A shader entry declares the contract, not an opaque blob.

```text
λshader/toon-keyed
  inputs:
    position : Float3
    texcoord : Float2
    color0   : Float4
    normal   : Float4

  uniforms:
    light_direction   : Float3
    ambient           : Float3
    key_color         : Float3
    fog_color         : Float4
    fog_range         : Float2
    light_view_projection : Mat4
    shadow_texel      : Float2
    shadow_bias       : Float1
    shadow_enabled    : Float1
    surface_overlay   : Float1   # 0 = multiply atlas, 1 = lerp over lit color

  textures:
    Texture           : slot 0   # albedo / surface mark; sampling policy resolved separately
    u_shadow_map      : slot 1   # renderer-provided ShadowFrame

  capabilities:
    λcap/render/directional-light
    λcap/render/fog-linear
    λcap/render/shadow-map
    λcap/render/cel-ramp

  backends:
    glsl : shaders/toon.glsl
    msl  : shaders/toon.metal

  fidelity:
    source-traced | behavior-parity | visual-approximation | mood-only
```

Uniform declaration order is part of the contract. The renderer derives
uniform offsets deterministically from that order; MSL uniform structs must
match it exactly. Unknown fields are preserved for round-trip, but they do not
create implicit bindings.

## Capability gating

The loader checks capabilities before the shader becomes available.

- The preset declares what it needs.
- The backend declares what it implements.
- Missing capability is an explicit failure naming the shader ID and the first
  missing capability ID.
- A failed shader never half-loads and never silently substitutes the default.

Examples of generic capabilities, not game kinds:

| Capability | Meaning |
| --- | --- |
| `λcap/render/directional-light` | One world-space key direction |
| `λcap/render/hemisphere-ambient` | Sky/ground ambient response |
| `λcap/render/fog-linear` | Linear start/end fog |
| `λcap/render/fog-height` | Camera-relative height fog |
| `λcap/render/shadow-map` | Consume a `ShadowFrame` |
| `λcap/render/texture-filter` | Explicit min/mag/address sampling policy |
| `λcap/render/texture-mipmap` | Generated mip chain and mipmap filtering |
| `λcap/render/texture-anisotropy` | Anisotropic sampling above 1x; currently unsupported by the macroquad backend |
| `λcap/render/color-remap` | Apply a resolved palette role remap to albedo |
| `λcap/render/color-range` | Soft perceptual range masks for palette roles |
| `λcap/render/cel-ramp` | Banded/ramp response |
| `λcap/render/tone-lut` | Table-driven color grade |
| `λcap/render/projected-shadow` | Projected texture shadow primitive |

If a preset needs a primitive that does not exist, add the smallest generic
primitive and capability. Do not hide it inside a game-named shader branch.
Texture-creation policies are detailed in [TEXTURE_SAMPLING.md](TEXTURE_SAMPLING.md).
Palette role data and albedo remap are detailed in [COLOR_SYSTEM.md](COLOR_SYSTEM.md).

## Backend variants

A shader entry lists concrete backend sources. Backend selection is explicit:

- OpenGL uses the declared GLSL source.
- Metal uses the declared MSL source.
- A future backend adds its own declared source key.

Permutations are bounded authoring data. The loader may choose among declared
variants using capabilities and material features, but it does not concatenate
arbitrary strings into a host shader. Source injection is not a feature.

Variant keys describe rendering facts, not genres:

```text
variant opaque-lit-shadowed
variant opaque-unlit
variant translucent-lit-fogged
variant surface-overlay-lit-fogged
variant sky-no-shadow
```

## Binding contract

The renderer supplies a fixed set of derived views. Shaders do not reach into
scene stores or lighting classes.

- `LightingView`: derived directions, ambient/key/fill or equivalent preset
  values, fog, tone, and material-response parameters.
- `ShadowFrame`: immutable texture, light view-projection matrix, and texel
  size for one frame. Depth bias is a renderer resolution/bias setting, not an
  authored part of this frame view.
- `RenderView`: camera position, orientation, and projection inputs.
- Mesh attributes: typed vertex inputs declared by the shader entry.

This preserves the boundary: authored lighting data is the source, the
`LightingView` is a derived per-frame value, and the shader consumes only that
view. Shadows may attenuate a surface's directed contribution while leaving
authored ambient intact; they never edit the authored lighting state.

Sky, celestial, sun, moon, and star materials declare `shadow_enabled = 0` and
still bind a white sentinel texture. The binding shape stays identical so no
backend special case is needed.

## Resolution and provenance

Shader selection resolves like other Loom data:

```text
instance override
  > selected lighting/material preset
    > referenced config defaults
      > shader entry defaults
```

Every resolved shader reports:

- shader ID;
- backend source path;
- selected variant;
- required capabilities;
- selected preset ID;
- fidelity status and provenance.

No fallback image, fallback shader, or adjacent asset ID may be substituted for
a missing authenticated source. If the exact shader or source backend is
unavailable, report it and stop cleanly.

## Relationship to lighting presets

Lighting presets and shaders are separate data.

- `λlight/roblox-2016` describes how source `Lighting` fields become a
  `LightingView`.
- `λshader/roblox-default` describes how that view becomes pixels.
- A different preset may reuse the same shader, and a different shader may
  consume the same preset.

This is what makes very different visual styles coexist without becoming game
kinds. Roblox 2016 can be source-traced. JSRF- or RenderWare-inspired presets
may use ramps, grading, and different fog/shadow policies, but without source
traces they must be labelled `visual-approximation` or `mood-only`.

## Current state

The macroquad backend currently has built-in fog and shadow shaders. It already
uses the important boundary rules: shadow rendering is a separate pass,
`ShadowFrame` is an immutable renderer view, caster filtering excludes
translucent marks, and only the baked direct fraction is attenuated.

Packaged shader entries, capability gating, and authored backend source paths
are the next step described by this contract. Until they exist, this document
is a compatibility target, not a claim that the asset package already carries
native shaders.

## Acceptance criteria

A native shader implementation is complete when:

1. an asset entry can declare a shader ID, typed bindings, capabilities, and
   backend sources without code changes;
2. unknown capabilities fail explicitly with exact IDs;
3. no shader source is injected into an engine template;
4. the renderer supplies only derived views;
5. uniforms and textures bind by declared name/slot in every backend;
6. provenance and fidelity status are visible to tooling;
7. a missing exact source is reported, never substituted;
8. adding a new style does not add a game-kind branch to a shared crate.

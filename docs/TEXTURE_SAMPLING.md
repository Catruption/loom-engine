# Texture sampling as a renderer capability

> Design contract plus the first `prim-render` primitive. This describes a
> generic sampling policy; it does not import another project's assets, shaders,
> or settings.

## Why this exists

A far-away surface or a surface seen at a grazing angle covers only a few screen
pixels but may contain a full-resolution texture. Sampling only the base level
produces crawling, pixel-like static as the camera moves. Mipmaps solve that by
prefiltering the image into smaller levels; anisotropic filtering extends the
same idea by sampling along the stretched footprint at extreme angles.

A read-only inspection of the installed `500 Caliber Contractz Demo` showed a
Unity/URP project with PSX-style post passes. The clean far-field behavior is
best explained by ordinary engine texture filtering plus art-directed styling,
not by a Loom-specific rule. Loom should therefore own the generic capability,
not a `unity_psx` branch.

## Claim

Texture sampling is authored data resolved before GPU allocation:

- `TextureSampling` declares min/mag filters, mip mode, address mode, and
  anisotropy.
- `SampledTexture` owns the GPU texture created from that declaration.
- Capabilities are checked before load. A missing capability is an explicit
  failure naming the capability ID.
- No preset name, game name, or place-file class reaches the sampler.
- The source-backed Chaos Canyon path keeps the existing no-mip default.

## Capability IDs

| Capability | Meaning |
| --- | --- |
| `λcap/render/texture-filter` | Explicit min/mag/address policy |
| `λcap/render/texture-mipmap` | Generated mip chain and mipmap filtering |
| `λcap/render/texture-mipmap-npot` | Generated mip chain for a non-power-of-two image |
| `λcap/render/texture-anisotropy` | Anisotropic sampling above 1x |

`TextureSampling::required_capabilities()` derives the policy-level list.
`required_capabilities_for(width, height)` adds the NPOT capability when that
particular image needs it. `λcap/render/texture-anisotropy` is declared so
unsupported requests can fail honestly. The current macroquad/miniquad backend
does not expose anisotropic sampling, so `anisotropy > 1` returns
`TextureSamplingError::AnisotropyUnsupported`.

## Data shape

```text
λtexture-sampling/linear-mipmap
  min_filter : Linear
  mag_filter : Linear
  mipmap     : Linear
  address    : Repeat
  anisotropy : 1

  capabilities:
    λcap/render/texture-filter
    λcap/render/texture-mipmap

  fidelity: visual-approximation
```

`TextureSampling::default()` is the source-compatible value: linear min/mag,
no mips, clamp, anisotropy 1. `TextureSampling::mipmapped_linear()` declares
trilinear mips, `Repeat` addressing, and anisotropy 1. The renderer also has an
unwrapped-UV material variant so a backend with explicit texture gradients can
avoid the derivative discontinuity that `fract()` puts at every tile seam.

On the current GLSL ES 1.00 backend that variant selects an over-coarse mip
level for the large authored `StudsPerTile` repeat counts: the ground rendered
nearly white and decals became solid random colors. `play-classic` therefore
resolves the declared `Repeat` policy to `Clamp` plus shader-side wrapping for
every mipmapped texture. This is a visible harness resolution, not a change to
the declared policy or to any place data. Seam lines remain a known limitation
until a backend exposes explicit gradients; no white-ground regression is
accepted as a substitute.

## Backend contract

`SampledTexture::new(&Image, TextureSampling)`:

1. validates width, height, mip requirements, and anisotropy;
2. allocates an RGBA8 2D texture with the declared wrap/filter parameters;
3. generates the mip chain when a mip mode is selected;
4. returns a `Texture2D` view through `SampledTexture::texture()`.

Mipmapped images must have power-of-two width and height on backends that do
not declare `λcap/render/texture-mipmap-npot`. `NpotMipmapSupport::detect()`
queries the active backend: desktop GL 2+, WebGL 2, and Metal support NPOT mips;
WebGL 1 and OpenGL ES 2 do not. A rejected NPOT request fails with
`NonPowerOfTwoMipmaps` instead of producing an incomplete texture; no image is
resized to make it fit. Derived tiles such as the 64x64 `SurfaceType` atlas rows
are POT. The exact legacy `1017343` surface image is 256x132 and uses NPOT mips
when the backend declares the capability. The full 64x640 legacy atlas remains
NPOT and is intentionally untouched by the default policy.

`SampledTexture` owns GPU lifetime. A `Texture2D` view is only valid while its
owner lives, so `play-classic` stores every owner in a `TextureVault` that lives
for the whole run. The HUD `cached` count reports live owners; if it is zero
while other texture counters are positive, views are being dropped and the GPU
textures deleted.

## Harness integration

`play-classic` accepts `--texture-sampling default|mipmap`. The `mipmap` value
applies `TextureSampling::mipmapped_linear()` to every compatible imported or
derived texture: sky faces, celestial textures, face decals, legacy surface
layers, and `SurfaceType` atlas tiles. Compatible images receive a generated
mip chain; the harness resolves sampling to Clamp with shader-side wrapping so
the current backend does not use the broken unwrapped-UV path. On a backend without NPOT mip support,
a non-power-of-two image is rejected with an explicit log message naming the
missing capability and keeps its source-backed no-mip texture; no image is
resized or substituted. The HUD reports `mipmapped` (with an `npot` subset),
`source-default`, `rejected`, and live-owner `cached` counts. Default runs use
`TextureSampling::default()` and keep the existing source-backed shader
wrapping path. No lighting or geometry value changes with this flag.

## Non-goals

- No silent fallback from anisotropy to bilinear filtering.
- No changing source-backed place-file fidelity because a preset looks nicer.
- No shader injection or renderer hook to emulate another engine's pipeline.
- No z-fighting claim: mips/filtering fix texture shimmer, not depth precision.
  Depth still belongs to camera near/far policy, polygon offset, depth prepass,
  and geometry authored for overlap.

## Validation and provenance

A loader that selects a sampling policy must report the policy ID, resolved
capabilities, and any rejection reason. Rejected policies never half-load. The
`prim-render` unit tests cover the default, mip requirements, backend-gated POT
validation, the NPOT capability declaration, and explicit anisotropy failure
without needing a GPU context. Runtime provenance reports the detected NPOT
support and any per-image rejection reason.

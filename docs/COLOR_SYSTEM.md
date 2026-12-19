# Color as a primitive system

> The shared color contract for Loom. This is a generic color-space, palette,
> analysis, and albedo-remap primitive. It does not copy another engine's
> assets, shaders, settings, or game-specific color rules.

## Why this exists

Recoloring a textured accessory by grayscale destroys its existing color
relationships. A plain hue shift preserves greys but still cannot answer three
questions that matter in practice:

1. What is this texture's **base** color, across different contrast and
   saturation?
2. If the texture has several colors, which are primary, secondary, and
   neutral?
3. How do several different textures match the same team palette without
   hand-editing each image?

The answer is not another per-accessory tint slider. Recoloring belongs in the
color system as a composable primitive: analyze the exact source image once,
derive a small set of perceptual roles, then map those roles onto authored
palette targets with soft, chroma-key-like ranges.

The source-backed Chaos Canyon path remains unchanged. This capability is
opt-in and is not a claim of fidelity to the old client; Roblox does not expose
this feature.

## What `prim-color` owns

| Type | Responsibility |
| --- | --- |
| `Srgb`, `LinearRgb`, `Oklab`, `Oklch` | color spaces and exact conversions |
| `delta_e_ok` | perceptual distance for masks and clustering |
| `AnalysisParams` / `PaletteAnalysis` | deterministic palette extraction from source bytes |
| `AnalyzedRole` | detected centroid, coverage, tolerance, softness, neutral flag |
| `Palette` / `PaletteId` / `RoleId` | authored palette role targets |
| `RoleTarget` | `Color(target)` or `Keep` |
| `RemapOptions` / `ChromaMode` | runtime remap policy |
| `ResolvedColorRemap` | source-bound analysis + palette + options, with strict fingerprint check |
| `remap_srgb` / `remap_image_rgba8` | role remap and CPU-baked derived view |
| `source_fingerprint` | provenance for exact decoded RGBA8 bytes |

It deliberately does not own macroquad textures, place files, accessories,
classes, teams, game kinds, or lighting entities.

`prim-render` keeps its source-backed lighting `ColorShift_Top/Bottom` chroma
behavior. Lighting chroma tints illumination; palette remap changes albedo.
They compose but are not the same operation.

## Deterministic analysis

`analyze_palette(rgba8, width, height, params)` operates on exact RGBA8 source
bytes. Transparent pixels are excluded. No image is resized, resampled, or
substituted.

```text
sRGB -> linear -> OKLab
quantize to a fixed OKLab histogram
merge nearest clusters by perceptual distance:
  - merge_threshold stops merging once the role cap is satisfied
  - max_roles is a hard cap; closest roles still merge above it
each role's tolerance/softness widens from its own OKLab spread
drop roles below min_coverage
order roles by coverage, then lightness/chroma
```

Defaults:

```text
max_roles                 4
min_coverage              0.02
merge_threshold           8.0   (delta_e_ok units)
neutral_chroma_threshold  0.035
default_tolerance         6.0   (floor; merged roles widen from bin spread)
default_softness          3.0   (floor; merged roles widen from bin spread)
```

Identical bytes always produce identical roles. The algorithm uses fixed bins,
stable sorting, and deterministic tie-breaks; there is no random seeding.
`PaletteAnalysis.source_fingerprint` is a stable FNV-1a 64-bit value for
provenance reporting, not a cryptographic hash.

Roles are named by importance:

```text
primary
secondary
tertiary
quaternary
role-5 ...
```

A role also records `is_neutral`, so a grey knot or stitching remains
addressable without forcing the name `neutral` into every palette.

Role ranges are not fixed. `AnalyzedRole.tolerance` and `softness` start at the
configured floors, then widen from the standard deviation of the exact pixels
merged into that role. A tight bin keeps a narrow range; a gradient or a forced
merge across lightness gets a wider, still deterministic range. This keeps the
“automatic base color” behavior from collapsing to a thin average-color band.

## Palette data

A palette maps role IDs to targets. Missing roles are `Keep`, never invented.

```text
λpalette/crimson
  primary:   OKLCH(L=0.55, C=0.14, H=0.35)
  secondary: OKLCH(L=0.34, C=0.09, H=0.28)
  tertiary:  Keep
```

An accessory then references the palette id:

```text
λtexture-render/oak_strap
  texture: rbxasset://...
  palette: λpalette/crimson
  chroma_mode: Relative
  contrast_scale: 1.0
```

Multiple accessories read as the same team because each maps its **own**
extracted roles onto the same palette roles. No game-kind ID or team enum
reaches `prim-color` or `prim-render`.

## Remap math

For each sample:

1. Convert sRGB to OKLab.
2. For every analyzed role, compute a soft mask from perceptual distance:

   ```text
   mask = 1 - smoothstep(tolerance, tolerance + softness, distance)
   ```

   This is the chroma-key-like range. Pixels outside all ranges stay unchanged.
3. Map matched roles to target OKLCH colors:
   - lightness deviation from the role centroid is preserved by
     `contrast_scale`;
   - `ChromaMode::Relative` scales target chroma by the sample's chroma
     relative to the role, preserving low-chroma knots and highlights;
   - `ChromaMode::Absolute` uses the target chroma directly.
4. Blend role results by normalized mask weight, then blend with the original
   sample by total mask coverage.
5. Reduce chroma until the result is in sRGB gamut. Lightness and hue are
   preserved; no channel is silently clipped.

`delta_e_ok` is Euclidean distance in OKLab scaled by 100. It is deliberately
not CIEDE2000: it is stable, cheap, and reproducible for authored masks and
clustering. The name does not claim a CIE standard.

## Capabilities

```text
λcap/color/palette-analysis   deterministic source-byte role extraction
λcap/render/color-remap       material/backend applies a resolved remap
λcap/render/color-range       soft perceptual range masks in a shader
```

Capability checks fail explicitly. There is no silent fall back to grayscale,
hue rotation, or an average-color tint.

## Status

The primitive foundation is implemented in `prim-color`:

- color-space conversions and gamut mapping;
- deterministic palette analysis with a hard role cap and adaptive role ranges;
- palette and role data;
- `ResolvedColorRemap`, which refuses to apply an analysis to different bytes;
- role remap and CPU-baked RGBA views;
- unit tests for round trips, determinism, neutral detection, hard role caps,
  adaptive ranges, masking, lightness preservation, and alpha preservation.

An opt-in visual lab is implemented in `examples/color-lab`. It reads an exact
legacy PNG from disk, prints source-bound provenance, bakes a derived view, and
shows source versus remap side by side. It does not edit or copy the source
asset.

Not yet implemented:

- GPU shader uniforms for palette roles;
- automatic wiring from accessory data;
- runtime palette switching;
- loading authored palette files;
- `prim-render` consuming `prim-color` descriptors directly.

Those are separate, visible steps. No source-backed texture is edited by the
foundation work, and no commit is made without explicit approval.

## Visual lab

The lab is opt-in. A first test case is the exact local legacy accessory texture
`BrigandsSwordTex.png`; no copy is stored in this repository.

```sh
cargo run -p color-lab -- \
  --texture <legacy-client>/content/textures/BrigandsSwordTex.png \
  --report \
  --bake /tmp/color-lab-brigands.png \
  --analysis-out /tmp/color-lab-brigands.json
```

Omit `--report`, `--bake`, and `--analysis-out` to open the side-by-side window.
The default demo palette is the generic `λpalette/crimson`; it is authored color
data, not a team, class, or game-kind ID. `--neutral keep` preserves greys,
while the default `--neutral tint` gives neutral roles a low-chroma tint so a
mostly-greyscale accessory can still take a palette color. `--secondary keep`
maps only the primary role. `--tolerance` and `--softness` override the
analysis-derived range when an author needs a manual adjustment.

## Non-goals

- No generated texture substitutes.
- No "guess the team color" from a game kind or class ID.
- No destructive edits to source images.
- No new automatic color levels beyond the capped role count.
- No renderer branch named after a team, accessory, game, or engine.
- No conflation with lighting `ColorShift_Top/Bottom`.

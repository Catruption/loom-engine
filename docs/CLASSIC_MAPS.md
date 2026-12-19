# Classic Roblox map playback

`examples/play-classic` is the first end-to-end path from an old Roblox place file to a running scene. It reads XML-serialized `.rbxl` or `.rbxlx` files, imports supported geometry and joint relations, and provides a controllable legacy test avatar.

Run it from the engine workspace with a map path:

```sh
cargo run --offline --manifest-path examples/play-classic/Cargo.toml -- \
  "/path/to/Dev - Baseplate512.rbxl" \
  --asset-root "/path/to/Novetus/bin/preview/content"
```

The player also searches nearby `shareddata` and `bin/preview/content` folders automatically. Repeat `--asset-root` for other content folders.

To inspect importer coverage without opening a graphics window:

```sh
cargo run --offline --manifest-path examples/play-classic/Cargo.toml \
  --bin inspect-classic -- "/path/to/Universal - Crossroads.rbxl"
```

Convert the imported scene and source scripts into a readable `.prim.zip`:

```sh
cargo run --offline --manifest-path examples/play-classic/Cargo.toml \
  --bin inspect-classic -- "/path/to/Universal - Crossroads.rbxl" \
  --prim-zip "/path/to/Crossroads.prim.zip" \
  --asset-root "/path/to/Novetus/shareddata" \
  --asset-root "/path/to/Novetus/bin/preview/content"
```

Repeat `--asset-root` for each legacy content folder to search. Matching
`rbxasset://` textures and mesh files are copied into `legacy-assets/` and
registered as ordinary manifest entries; tool, decal, and mesh definitions
refer to those entry IDs while retaining the original source URI. Unavailable
or non-local references remain intact as URIs and are not silently replaced.

Numeric Roblox asset URLs use an exact-ID cache beside the map instead. Fetch
only the IDs actually referenced by the place:

```sh
python3 tools/fetch-legacy-assets.py "/path/to/2011 - Chaos Canyon.rbxl"
```

That writes `<map directory>/legacy-assets/<id>.<ext>` plus a `manifest.json`
recording source URL, HTTP status, SHA-256, dimensions, byte count, and UTC
retrieval time. Both `play-classic` and `inspect-classic` discover that cache
automatically; `--asset-root` can also point at another cache root. The resolver
keys on the exact ID, so `?version=1&id=1327340` and `?id=1327340` share one
package entry without losing either source URI.

For Chaos Canyon, the requested sky IDs `1327337`–`1327342` and face-layer IDs
`1010893`, `1017341`, `1017343`, `1017345`, `1017347` exist only as URL
references in the `.rbxl`; an exhaustive local search found no matching PNG,
JPEG, DDS, or `.tex` file. The only local decoder source is ROBLOX2016's DDS
`.tex` path (`Image::load()` → `loadFromDDS()`), not the proprietary pre-DDS
format. The official asset endpoint still serves ten of those exact IDs as
PNG images. `1010893` returns `401 Authentication required to access Asset`
anonymously, so it stays in the manifest as an explicit failure. Adjacent-ID
PNGs and named skyboxes are deliberately not substituted.

Corpus regression tests are skipped unless the corpus is present locally:

```sh
PRIM_CHAOS_CANYON="/path/to/2011 - Chaos Canyon.rbxl" \
  cargo test -p play-classic --test corpus
```

They lock the Chaos Canyon fidelity boundary: 21 primitive cylinders, 23 source
face decals (12 Front, 11 Top), 16 loaded and 7 skipped surface layers, 6 tool
grip anchors, and the 119 leaf parts named `stairs` (111 authored anchored, all
119 static after rigid-weld propagation). The full place imports as 2,101 parts,
604 explicit joints plus 2,545 relations derived from touching legacy surface
faces, 489 authored anchored parts, and 2,068 static parts after propagation;
only 27 world bodies stay movable. `StarterPack` tool handles are retained as
authored assets and anchors, not simulated flying bricks.

The archive's `Dev - Baseplate512.rbxl` imports as 2 parts. `Universal - Crossroads.rbxl` imports as 1,819 parts, including parts nested inside 106 models, and preserves 45 scripts as inert source data, 7 tool definitions, 16 face-bound surface marks, and 6 special-mesh modifiers.

Controls: **WASD** to move, **Space** to jump, **arrow keys** to look, and **R** to respawn.

The default player is the deprecated `prim-legacy-humanoid` fidelity fixture: the
classic R6 block layout and palette, five ordinary relations, and one additive
counter-swing walk clip. The harness uses Roblox's `WalkSpeed 16`, `JumpPower 50`,
and gravity `196.2` for reference feel. It exists only so old places can be
playtested; it is not Prim's character design. Pass `--no-legacy-rig` to fall
back to the plain single-body harness. `--effects` and `--animate-joints N` are
independent opt-in demos of the generic effect and property pipelines.

## Imported today

- `Part`, `SpawnLocation`, and `WedgePart` geometry
- Box parts, uniformly-scaled sphere parts, true wedge meshes, and primitive cylinders derived from `CylinderMesh` or cylinder-type `SpecialMesh`
- Position, orientation, size, BrickColor, transparency, anchoring, and collision flag
- Authored anchoring propagated through rigid welds, so an unanchored brick welded into an anchored assembly is treated as static
- Wedges and cylinders use their bounding box as the collision proxy; their rendered meshes stay a triangular prism and a true segmented cylinder
- Lighting ambient, outdoor ambient, brightness, time of day, geographic latitude, ColorShift, and GlobalShadows are retained; part and face-layer shading uses the traced `ambient + saturate(n·L)*key + max(-n·L,0)*fill` default-shader formula
- A generic light-space shadow map is available for opaque geometry; `--shadows` forces it on for places such as Chaos Canyon that do not author `GlobalShadows`, and `--no-shadows` forces it off. Shadow attenuation applies only to the baked direct key/fill term, so authored ambient remains visible.
- Six-face `Sky` definitions, sun/moon texture references, star count, and angular sizes are preserved; local PNG/JPEG cube faces load in the player when available
- Server scripts, local scripts, and module scripts preserved as source text and instance paths, never executed
- Tool grip frames and texture references preserved as data
- Face-bound decal/texture references rendered as generic textured surface quads on their parent part; `Decal` stretches once, `Texture` carries stud tiling and offsets with out-of-range UVs wrapping instead of clamping, and missing local content is skipped, not faked
- Authored `SurfaceType` values rendered as derived face patterns: `Studs`, `Inlet`, `Glue`/`Weld`, and `Universal` select rows of the exact local legacy surface atlas, with 2x2 studs per 64x64 tile; `Smooth`, hinge, and motor faces get no invented pattern
- File-mesh and texture IDs, scale, offset, vertex color, and parent path, retained as modifier data; only primitive cylinder modifiers change geometry today
- Resolved local legacy mesh and texture files embedded in `.prim.zip` packages
- Exact-ID Roblox asset URL resolution from the map-side cache, with provenance manifest and explicit failures instead of lookalike substitutions
- A basic spawn point and static collision for the avatar

## Not imported yet

This is a geometry, relation, and basic body playback slice, not a full Roblox runtime. Scripts are imported as inert source data and are not executed. Models are traversed for supported child parts; tools are preserved but not activated, and file-based `SpecialMesh` geometry is retained but not decoded. Joints are loaded into the shared relation store and derived constraint bindings; terrain and audio are not yet represented in the viewer. Box, sphere, wedge, and cylinder bodies use the shared physics contact solver; wedges and cylinders are approximated by their bounding boxes for collision. The solver has overlap-clamped contact points, same-assembly self-contact suppression derived from translation-locking relations, rigid-weld anchoring propagation, bounded velocities for legacy-place stability, generic authored friction/collision filtering data, and force-limited axis drives applied once per step as velocity servos before the constraint iterations, but no continuous collision detection or general Roblox character controller. Friction and collision groups are Prim contact policies, not values traced from the 2016 Roblox source. The deprecated R6 fixture is source-backed where the source is available: the hidden `HumanoidRootPart` carries assembly motion, the visible torso and head collide, arms and legs do not, a downward floor ray with a bounded altitude servo replaces foot contacts, and the root yaws toward movement using the traced `autoTurnSpeed 8` heading-error setpoint and a bounded turn torque. The harness feeds real pixel deltas to the traced ClassicCamera sensitivity (a normalized delta from the windowing layer was the reason turning felt almost frozen); `PRIM_CAMERA_MOUSE_SCALE` is now only a device-calibration override, defaulting to `1.0`. `Shift` toggles source shift-lock instead of acting as a held modifier, and the traced `MouseBehavior` policy is applied: `LockCenter` in first person or shift-lock, `LockCurrentPosition` during right/middle drag, and `Default` otherwise. Wheel input is read from macroquad's raw event queue, not `mouse_wheel()`, because that helper overwrites its value when multiple wheel events arrive in one frame and silently drops every event but the last. Each queued event is its own source `OnMouseWheel` call and gets its own RK4 zoom step. Discrete X11 wheel events count as one source notch; fractional Wayland/KDE smooth-scroll events contribute fractional notches immediately instead of waiting for a threshold, so every scroll event changes zoom. `PRIM_WHEEL_STEP` defines how much raw axis value equals one source notch; its default is `0.25`. The HUD shows the last raw wheel value, its fractional notch equivalent, and that step size. The R6 ground servo now derives source `RunningBase` branch velocity and inertia from the welded rig, clamps acceleration before scaling by branch mass and authored floor friction, applies upward-only lift from the visible torso, and always closes yaw velocity to the source setpoint, so idle sliding and endless spin are not authored behavior. Lighting derives key/fill direction and color from the traced 2016 `LightingParameters` clock spline and `presetLighting`, then applies the default shader's diffuse term per world-space face normal; there is no fixed top/side/bottom shade table in the source. Locally available PNG/JPEG sky faces load over a procedural six-face fallback, sun/moon billboards follow the derived direction, and camera-distance fog runs in a shader. It does not reproduce the original spatial light grid, shadows, or twinkling stars; missing legacy asset IDs are reported, not faked, and proprietary `.tex` content needs a decoder before the player can render it.

The playback harness now includes a source-backed desktop `ClassicCamera` behavior: focus is the Humanoid's root/torso plus `(0, 1.5, 0)`, placement is `focus - look * zoom`, spawn zoom is `12.5`, FOV is `70°`, pitch clamps to `±80°`, and mouse/arrow input follows the traced constants. Wheel and `I`/`O` zoom go through the traced `rk4Integrator()` from the last rendered camera distance, so a notch is a source-shaped velocity step rather than a fixed stud offset. The viewpoint is owned by a player slot, not by a global camera stack. Its `ViewTarget` relation can be retargeted from the avatar body to another entity, a named anchor, a physics body, or a world-space freecam pose without creating another camera. In the harness, `V` toggles that relation and `R` restores the body relation as part of a full respawn; freecam intentionally suspends character movement, so it is an explicit state rather than a silent camera failure. Roblox has no Cinemachine-style virtual-camera stack; Prim deliberately does not use one as the primary model. Other render passes borrow the resulting `CameraOutput` rather than becoming competing cameras. After placement, the same viewpoint runs a source-backed `PopperCam` post-pass: five rays from focus-side points to near-plane points find the largest cutoff, the camera translates along its own look by that amount, and the retained pop decays by `0.3` per frame. Transparent and non-collidable hits, the followed subject, and freecam targets are excluded by owner data; no character class is added to the camera crate. The default occlusion mode is Zoom, matching the traced `StarterPlayerService` constructor. The default local-character `TransparencyController` is also in: distance-to-focus drives `(7 - d) / 5` with the `<0.5` cutoff and a rate-limited, two-decimal fade that stacks on authored mesh alpha. Invisicam remains unimplemented because Zoom is the traced default.

The harness prefers miniquad's native Wayland backend when `WAYLAND_DISPLAY` is set, with `PRIM_LINUX_BACKEND` as an A/B override. This is an input-fidelity requirement, not a cosmetic preference: on this KDE session five physical `REL_WHEEL` steps reached evdev but XWayland delivered only two X11 button-4/5 events, and the game handled exactly those two. Native Wayland receives `wl_pointer.axis` directly, and Roblox's own view consumes `QWheelEvent::delta()` as a continuous `TYPE_MOUSEWHEEL` value instead of reconstructing motion from X11 buttons. The render camera also uses the source near/far planes, `0.5` and `5000` from `Camera.cpp`/`Camera.h`; macroquad's `0.01`/`10000` defaults wasted depth precision and caused jagged z-fighting that MSAA alone could not fix. EGL MSAA is requested at 4 samples by default (`PRIM_MSAA` overrides it) to match edge smoothing across the GLX/EGL paths.

Anchored parts, including members of rigidly welded anchored assemblies, are transformed into world-space batches once at load. Only genuinely movable parts and the avatar stay in the per-frame path. Scripts that later move an anchored part will need to invalidate or update its static batch. `inspect-classic` reports authored anchoring, propagated anchoring, and remaining movable bodies.

The generic shadow pass is a renderer primitive, not the old Roblox spatial light grid; source `GlobalShadows` remains provenance and the harness override is reported separately from the imported value. The map is 2048² over a 360-stud frustum (~0.176 studs/texel). The normalized shadow bias is derived from an explicit 0.05-stud world-space contact budget instead of a raw fraction of the ortho far plane. Light-space depth is packed into the RGBA8 color target; raw 8-bit red-channel depth quantized in ~2.8-stud steps and showed as broad self-shadow stripes. Four neighboring packed depths are decoded and interpolated before a 2x2 PCF comparison, with a 0.35-stud world-space softness ramp on the shadowed side of the comparison; nearest-only packed samples exposed a visible texel grid on every receiver. The light camera is snapped to that texel grid in light space, so sub-texel player motion no longer slides the sampling grid across receivers. No pixel-exact visual oracle is available for the old client, so shadows are validated against the traced lighting formula, authored flags, and explicit caster/receiver rules rather than a claimed frame match. This is deliberately a simple single-cascade approximation, not Roblox's modern shadow atlas/froxel or voxel pipeline. One Chaos Canyon face layer (`1010893`) still cannot be rendered because the exact asset endpoint returns HTTP 401 anonymously; the harness prints its exact URI at load and no adjacent-ID image is substituted. Set `PRIM_TEXTURE_DEBUG=1` to see all unresolved texture URIs.

SurfaceType face patterns have a narrower evidence chain than the place file. The six `*Surface` values are exact imported place data and are corpus-locked; the local 2011E/2011M client's `content/textures/surfacesAlpha.png` is byte-identical (MD5 `cd051f26dfdd9fae59fec72225f13b93`, 64x640 RGBA), and the shipped shaders sample it as `StudsSampler` and blend with `lerp(diffuse, studShade.rgb, studShade.a)`. No 2016 C++/HLSL source branch, numeric atlas asset ID, or explicit SurfaceType-to-row table is present locally, so the row mapping is explicitly inferred: `Studs`=0, `Inlet`=2, `Glue`/`Weld`=4, `Universal`=8, with each pattern duplicated into the next row as the client atlas does. This is a documented visual-oracle derivation, not a claim of 2016 pixel parity; no substitute atlas is synthesized when the exact local file is missing.

The next practical compatibility steps are rendering/activating imported tools, decoding file meshes and any `.tex`-only assets the asset endpoint cannot serve, adding star twinkle, and adding the old spatial light-grid behavior. The legacy humanoid is deliberately fidelity-first for classic R6, but it remains a deprecated fixture, not Prim's character design or a general engine template.

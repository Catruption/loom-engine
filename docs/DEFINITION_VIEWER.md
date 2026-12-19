# Definition viewer

`examples/definition-viewer` is a small opt-in window for inspecting a
definition, not for moving its instances. It is the first concrete step toward
the RenderWare-Studio-like split described in [ROADMAP.md](ROADMAP.md):

```text
world / instance space   placement, sparse overrides, simulation state
definition space         shape, material, animation, code, provenance
publication layer        immutable revisions + derived views (future)
```

The viewer only opens the **definition space**. Moving the camera never writes
a placement, and scrubbing a clip never changes a body transform directly: the
clip writes joint drive targets, the generic solver consumes them, and the rig's
source-shaped assembly projection displays the result.

## Current fixture

The test subject is the deprecated generic R6 fixture from
`prim-legacy-humanoid`. This is deliberate: it is exact, source-backed, and
already expressed as ordinary bodies, relations, and clips. It is not an engine
`Humanoid` class and not a character template.

Shown data:

| Item | Exact source ID | Status |
| --- | ---: | --- |
| Head mesh | `12221462` | parsed as FileMesh v2; box fallback if absent |
| Face texture | `12222850` | textured decal if present; flat color if absent |
| Walk clip | `180426354` | 22-key union table, `0..666667µs` |
| Jump clip | `125750702` | 19-key union table, `0..625000µs` |
| Fall clip | `180436148` | 14-key union table, `0..650000µs` |

"Rest" is shown separately as the zero-weight walk layer. It is not an
invented fourth asset. The four Z-angle fields in the derived pose tables are
retained as authored data but are not currently applied; the rig drives the
four X hinge channels.

Missing exact files are reported on stderr and in the HUD. The viewer never
substitutes adjacent IDs or generated pixels.

## Controls

| Input | Action |
| --- | --- |
| `1` | Rest (zero-weight source pose) |
| `2` | Walk `180426354` |
| `3` | Jump `125750702` |
| `4` | Fall `180436148` |
| `Space` | Play / pause |
| `L` | Loop on / off |
| `Left` / `Right` | Scrub one 60 Hz tick |
| `R` | Restart current clip |
| Left-drag | Orbit camera |
| Mouse wheel | Zoom |

Playback uses the same 60 Hz simulation tick as the source-derived clip data.
Scrubbing a walk clip uses the preview projection added to the fixture:

```text
preview_animation(Walk, t) -> apply_motion(Tick, 60, 1.0, ...)
                           -> axis drive targets (SourceKinematic reaction)
                           -> step_world
                           -> stabilize_assembly
                           -> render view
```

The fixture's joint drives use `DriveReaction::SourceKinematic`: the motor impulse
is sized from the ordinary two-endpoint system, then the moving endpoint alone
receives it while the kinematic mount absorbs the counter-impulse. Cancelling
the anchor's induced linear velocity keeps locked axes closed. This is the
generic form of Motor6D-style animation: the child remains a colliding body, so
a solid limb can still be stopped by a wall, but asymmetric left/right keyframes
do not leave a net twitch on the parent. A balanced reaction is available for
mechanisms that should load their mount.

The viewer container is a real `Workspace` part so its anchored floor has
collision enabled. The source fixture's feet are deliberately non-colliding, so
the viewer also calls the fixture's source-shaped ground servo with zero wish to
hold the authored floor altitude; it does not advance the gameplay motion state
or clip clock. The root's pitch and roll are locked to a non-rendered world
mount through a generic two-axis constraint. Only yaw stays free. Together these
keep definition inspection upright instead of letting a preview tumble or sink
the fixture, without adding a character kind to the renderer or solver.

The state-table path used by gameplay is unchanged. `step_motion()` and
`begin_jump()` clear the preview flag before source motion resumes, so a viewer
cannot leave gameplay in a scrubbing state.

Viewer-only setpoint discontinuities are ramped. Selecting another clip, pressing
`R`, or wrapping a looping clip snapshots each driven joint's measured angle,
then ramps the new authored target from that angle over 12 simulation ticks. The
first transition tick has zero setpoint error. This matters for loop seams too:
the last and first keyframes of a clip can be far apart, so an unramped loop
would inject a motor impulse once per cycle and visibly turn the assembly. The
ramp changes only drive targets after animation application; it does not alter
clip timing, keyframe values, gameplay motion state, or the source fixture API.

## Compatibility watch

`--compat-watch` arms a silent diagnostic for physics failures that are hard to
describe or reproduce manually. It does not change simulation state and does not
write files. Every simulation tick it records a bounded 120-tick rolling window
containing:

```text
clip and clip time
setpoint-ramp flag
floor-hit flag and contact count
root up-vector Y, linear/angular speed, and horizontal drift from the authored spawn
root/torso horizontal velocity mismatch
largest animated joint target error and its joint name
largest rig body speed
```

The watch reports only when a threshold is crossed:

- root tilt, angular speed, horizontal speed, or drift from the authored spawn
  (a zero-input preview must not walk off its floor);
- root/torso horizontal velocity mismatch;
- joint setpoint error or 60-tick divergence;
- floor-contact oscillation;
- body speed runaway;
- non-finite physics values.

Joint setpoint error and divergence are not reported while the viewer's
deliberate setpoint ramp is active; the trace marks those ticks with `ramp true`.
On detection it dumps the rolling trace to stderr and rearms after 180 ticks so
a persistent fault does not flood the log. These thresholds are diagnostic
signals, not claims about Roblox parity. They are tuned to be quiet during a
stable viewer run.

This is intentionally useful when the only available observation is “it did the
weird thing again”: the trace shows the ticks leading into the visible symptom
instead of requiring an exact manual reproduction recipe.

## Run

From the repository root:

```bash
cargo run --release -p definition-viewer -- \
  --asset-root "/path/to/map-directory" \
  --clip walk \
  --compat-watch
```

The asset root must contain the exact cached files, normally under
`legacy-assets/`. `LOOM_ASSET_ROOT` is used when `--asset-root` is omitted.
The separate `.codegpt-game.viewer.json` manifest launches the same binary for
the game-development screenshot loop without changing the default
play-classic manifest.

## Boundary

This viewer is not yet an editor. It does not publish revisions, does not stream
changes to a client, and does not expose vertex, paint, or code editing. Those
belong in definition space but need a publish contract first:

```text
definition ID + revision + source fingerprint + capabilities -> derived assets
```

Until that exists, treating a live window as authoritative would blur the
instance/definition separation that makes the design useful.

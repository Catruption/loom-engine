# Pose-to-pose flow: design note

> Status: **design note with a pure sampler prototype**. `prim_anim::flow` now
> provides `PoseState`, `TransitionSpec`, `PoseVelocity`, and
> `sample_pose_flow`. There is no runtime/harness wiring, no legacy clip
> changes, and no Sabre animation remapping. The layer adds interpolation intent
> without adding a game kind, a scripting host, or an "intelligent" controller.

## The problem

A normal clip stores values for named targets and samples them at a tick. That
is a good storage model, but it makes a weak in-between model. Between two
poses, a sampler can only do the component-wise obvious thing:

- scalars and vectors interpolate linearly;
- rotations take the shortest quaternion arc;
- complete poses do both.

That is deterministic and cheap, but expressionless. The path between two
poses carries no information about **where the motion came from**, **which way
a joint prefers to bend**, or **which part should arrive first**. The animator
then hand-keys extra axes to fake those things, which is exactly the tedious,
fragile part: key Y but not X, add an arc by hand, hope the direct transform
write does not bypass the blend stack.

The interesting claim is:

> A pose-to-pose transition can have weight without intelligence if the
> transition is given local rules and a small amount of carried state.

"Without intelligence" here means no learned system and no privileged actor
controller. It means deterministic constraints: preferred bend direction, arc
plane, lead/lag order, damping, and previous velocity. Those rules can make two
authored poses feel like motion instead of a machine translation.

## What exists today

[`ANIMATION.md`](ANIMATION.md) describes the current substrate:

- `AnimationClip` / `Track` / `Keyframe` store hold, linear, or keyed motion on
  open semantic targets.
- `AnimationLayer` + `BlendMode` combine clips by target mask, override, or
  additive contribution.
- `Playback` derives time from the shared `Tick`, so there is one clock.
- `PropertyBindings` maps semantic targets onto body drives, joint axis drives,
  or generic values.
- `AnimatedRelations` adapts imported motor relations to the same drive
  capability, so an animation writes **drive targets**, not absolute part
  transforms.

That last point is the useful foundation. A flow solver should speak the same
language: it emits drive targets at ticks, and the existing relation/solver
view remains authoritative.

The current clip sampler limits are also explicit: interpolation is linear for
scalar, vector, and pose position channels; rotation uses slerp. Clip sampling
still has no path directive, momentum transfer, or rig-level bend preference.

A separate pure prototype now lives in `prim_anim::flow`. It samples two
`PoseState` maps through a `TransitionSpec` and emits another `PoseState`. It
does not modify clips, layers, bindings, or the legacy rig; those remain the
authoritative replay path.

## Terms

| Term | Meaning in this note |
| --- | --- |
| **Pose** | A sampled value set on semantic targets. It may contain rotations, positions, and generic channels. It is not a character type. |
| **PoseVelocity** | The previous tick's per-target linear/angular velocity, plus the previous direction of travel. Small carried state, not inference. |
| **TransitionSpec** | Authored intent for moving from one pose to another: duration, ease, arc, bend, lead/lag, momentum. |
| **Bend hint / pole** | A preferred direction for a joint chain's bend plane. It constrains which way an elbow or knee lives. |
| **Arc plane** | The plane or normal used to pull a path away from a straight chord. For rotation, this is a tangent-space choice around the geodesic. |
| **Swing / twist** | An authorable split of a rotation: where the axis points and how much roll lives around it. |
| **Lead / lag** | Per-target timing offsets. A parent can start first; a child can arrive last. |
| **Flow** | The emitted intermediate poses produced by the solver from the above data. |

## Why a directive is better than extra keyed axes

Hand-keying an arc means decomposing the desired motion into the host's
current parameterization. That is how you get "move Y but not X, then fix the
roll, then compensate upstream." It works, but the author is manually
reconstructing a path the system could have represented directly.

A `TransitionSpec` says the intent once:

```text
from:       palm-up pose
to:         palm-down pose
duration:   24 ticks
ease:       ease-in-out
arc:        bulge upward, modest amount
bend:       elbow leads downward, pole held toward the body side
lag:        palm twist releases after the wrist arrives
momentum:   inherit previous wrist direction at 40%
```

The solver converts that into component drive values. The author never keys
"X except during frames 6-13." The path is still deterministic; it is just
described in the space a human thinks in.

## Proposed data shape

The first prototype uses these Rust names. The table is the contract to keep
while the visual demo and later runtime wiring are built.

| Field | Type role | Purpose |
| --- | --- | --- |
| `id` | stable ID | Authoring/reference identity, never an engine kind. |
| `from`, `to` | pose references | Named pose/clip states already owned by the caller. |
| `duration_ticks` | integer | Fixed-step duration. No wall-clock interpolation. |
| `ease` | enum/curve | Timing curve. Source-shaped curves can be added later as data. |
| `arc` | optional vector/axis + amount | Pulls position or rotation away from the straight/geodesic path. |
| `pole` | optional target/path | Preferred bend direction for a joint chain. |
| `lead_lag` | per-target offset | Who moves first and who settles last. |
| `momentum` | weight + decay | How much previous velocity/direction carries into the transition. |
| `twist_bias` | optional | Swing/twist preference so palm roll has its own intent. |
| `constraints` | list | Generic limits: clamp, hold, snap, or capability-gated modifiers. |

A transition with all optional fields absent degrades to today's behavior.
That is important: the new layer must be additive, not a replacement that
forces every clip to declare intent.

## Solver shape

At each simulation tick, a generic `PoseFlowRuntime` would:

1. Read the current sampled pose and retained `PoseVelocity`.
2. Identify the active `TransitionSpec` for this owner. Only one transition
   per machine per tick; this matches the existing state-machine rule.
3. Build a path evaluator for that spec:
   - positions use a quadratic/cubic path with the authored arc control offset;
   - rotations use the rotation geodesic plus an authored tangent bulge;
   - joint chains apply the pole hint when composing child targets in parent
     space;
   - lead/lag offsets shift each target's local progress within the same tick
     window;
   - momentum blends the previous velocity into the early part of the curve
     and decays it deterministically.
4. Emit target values through the existing `PropertyBindings` /
   `AnimatedRelations` path.
5. Retain the new velocity for the next tick.

No step happens outside a simulation tick. No solver writes absolute world
transforms behind the relation store. No solver reads game-kind IDs. It consumes
data and emits data.

## Rotation and the "extra axis" question

The frustration with quaternions is fair: four numbers are a backend storage
format, not a human control surface. But there is no literal fifth physical
rotation axis. `SO(3)` has three degrees of freedom, and a unit quaternion is a
four-component encoding of those three. Locking `w` is not meaningful.

What *is* meaningful is choosing the chart used for authoring and constraints:

- **Euler** axes are readable but have singularities.
- **Quaternion slerp** is stable but always picks the shortest arc, which may
  not be the arc the animator wanted.
- **Swing/twist** separates "where the limb points" from "how far the palm is
  rolled."
- **Pole direction** gives an elbow or knee a bend plane without keying every
  component.
- **Tangent bulge** gives a rotation path an authored arc without exposing raw
  quaternion components.

So the "bonus axis" is best modeled as an **authoring/constraint axis**, not a
new physical DOF. That is enough to solve the practical complaint: arcs and
bends become direct controls instead of component-level workarounds.

## Why motors benefit

Motors are a good substrate for this because they preserve relative frame
semantics:

- a child target is expressed in its parent's frame;
- moving a parent naturally drags descendants in FK order;
- collision and solver views are derived from the relation store, not bypassed;
- speed can be expressed as drive targets and limits instead of teleporting
  poses.

Modern frontends that expose absolute `CFrame`s are convenient for placement,
but they hide the joint frame that makes flow composable. Loom should keep the
motor/relation view authoritative and treat absolute poses as a consumer
projection. That also keeps collision, interpolation, and capability checks in
one place.

## Compatibility and non-goals

This layer must not change:

- exact legacy R6 clips, IDs, timers, or 2016 source-shaped motion;
- the `sabre.late` / `sabre.json` parity oracle;
- current `AnimationClip` sampling when no transition spec is present;
- the rule that state transitions commit only on simulation ticks;
- the generic-engine boundary: no FNF, Sabre, or character-kind branches in
  shared code.

It does **not** try to be:

- an IK authoring tool;
- a physics ragdoll;
- a motion-capture retargeter;
- a general scripting system;
- a replacement for existing clips.

Consumers such as a rhythm pose pack, a held-item pose layer, or a cinematic
tool can supply `TransitionSpec` profiles as data. Their semantics stay in
their own definitions.

## Prototype plan

The pure sampler is in place. The remaining visual proof should avoid Sabre
and legacy animation entirely.

1. Add a read-only demo rig with two poses:
   - elbow low, palm up, hand pointing one way;
   - elbow out, palm down, hand pointing the other way.
2. Render three lanes side by side:
   - a deliberately naive per-component/normalized quaternion lerp baseline;
   - current `prim-anim` behavior (linear position channels + slerp rotations);
   - `arc + elbow lead + palm twist lag` flow.
3. Compare them under:
   - zero previous velocity;
   - entering from a fast pose with the opposite direction;
   - repeated toggling between the two poses.
4. Keep the spec in a small JSON/authoring file so it can later lower into
   library data, without adding a new registry kind yet.

## Acceptance checks

The pure sampler is kept only if:

- identical inputs at the same tick produce identical output poses;
- all rotations remain finite and normalized;
- the flow lane shows a visible arc and elbow lead while the linear lane does
  not;
- nonzero previous velocity changes the early path but not the final pose;
- transitions never write absolute body/joint transforms behind the solver;
- existing clip samples are byte-for-byte unchanged when the layer is absent;
- no shared module contains a game-kind ID or consumer name.

## Open questions

- Should `PoseVelocity` be retained per semantic target, per joint chain, or
  both?
- Is the pole hint a world direction, a parent-local direction, or an anchor
  reference? Parent-local is likely the safest default.
- Should lead/lag be expressed as tick offsets or as phase fractions of the
  transition duration?
- Which paths need arc directives first: root translation, joint rotation, or
  palm twist?
- How should a transition be cancelled when its source state changes mid-flow?
  The existing `Faulted` / recovery pattern is a likely model.

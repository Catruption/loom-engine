# Ensemble animation

> Status: **design note**. This describes a generic composition for animating
> multiple rigs/props/attachments with one clock. No implementation, no
> gameplay/game-kind systems, and no legacy clip rewrites.

## The problem

Some authored motions involve more than one rig:

- two copies of the same rig performing the same or related motion;
- multiple different rigs interacting;
- props/accessories that follow mounts;
- props that need their own motion while still being placed relative to a rig.

Putting all of that into one clip creates identity collisions and ownership
confusion. Putting links inside rig definitions makes immutable definitions
stateful. Blender-style object names are not stable runtime identity.

## Decision

Use a **composition** that references separate definitions.

- Clips own tracks.
- Rigs/models own structure and hardpoints.
- Ensembles own roles, references, timing, and scope.
- Runtime instances own per-member state.

The composition is data. It does not create a new engine kind.

## Core model

```text
EnsembleDef (library root, stable ID)
  clock policy / tick source
  members[]
  attachments[]
  events/markers? (future, explicit)
```

### Member

```text
MemberDef {
  role:       stable role ID,           // "dancer/a", "prop/door", not a DCC name
  rig:        LibraryId<RigDef|ModelDef>,
  clip:       LibraryId<AnimationClip>? // optional
  transition: LibraryId<TransitionSpec>?// optional pose-flow profile
  placement:  Pose,                     // initial local/world placement by policy
  phase:      Tick/AnimTime offset,     // optional
  enabled:    bool/capability gate,
}
```

A member is a role binding, not a spawned object hidden inside another
definition. Two members may reference the same rig and same clip.

### Attachment

```text
AttachmentDef {
  role:       stable role ID,
  model:      LibraryId<ModelDef>,
  mount:      scoped hardpoint ref,     // member/.../hardpoint/...
  offset:     Pose,
  requires:   [CapabilityId],
}
```

Passive attachments have no independent animation tracks. They derive pose from
the mount each tick. See [HARDPOINTS.md](HARDPOINTS.md).

## Scoping rule

The same semantic target name may appear in many members. It must be scoped by
member role before binding:

```text
clip target:    arm.right.rotation
member role:    dancer/a
bound target:   member/dancer/a/arm.right.rotation
```

Bindings resolve scoped targets to concrete runtime sinks (`PropertySink`s,
drives, generic values). The clip remains reusable and unaware of instance IDs.

This is the core fix for "two copies of the same rig": same clip, same rig
definition, different member scopes, different runtime state.

## Ownership

| Data | Owner | Mutable at runtime? |
| --- | --- | --- |
| Rig/model definition | Library root | No |
| Clip definition | Library root | No |
| Ensemble definition | Library root | No |
| Member instance state | Ensemble runtime | Yes, only as internal runtime state |
| Pose/velocity caches | Ensemble runtime | Yes, per member, per tick |
| Attachment derived pose | Derived view | No authoritative mutable state |

No definition stores spawned instance IDs. No clip stores accessory links.
No public `set_pose`/`set_state` API bypasses the ticked runtime.

## Runtime shape

```text
EnsembleInstance {
  def_id,
  member_state[role] = {
    entity/body binding scope,
    playback phase,
    active transition machine,
    pose velocity,
    enabled/capability status,
  }
}
```

Per simulation tick:

1. Resolve which members are enabled (capability/config/guard checks).
2. Sample each active member's clip/flow in deterministic role order.
3. Emit scoped values through existing bindings/property application.
4. Resolve hardpoint mounts and attachment poses from current parent poses.
5. Stage any declared effects/events; commit at tick boundary.

Rules carried over from existing Loom constraints:

- one transition per member machine per tick;
- deterministic ordering by stable role ID;
- pure guards;
- no out-of-tick side effects;
- missing capability/mount fails before load/commit, not by hidden fallback.

## Accessories and props

### Passive accessory

Use an attachment:

- follows a hardpoint;
- no clip;
- no bones required;
- variant swap is a library/profile override.

### Active prop

Use a member:

- has its own clip or `TransitionSpec`;
- may also mount to another member's hardpoint;
- has its own scoped state and velocity.

### Shared prop

If two members hold one prop, model the prop as its own member/attachment with
an explicit relation or constraint policy. Do not duplicate authority by giving
both rigs ownership of the same mutable prop pose.

## Multi-rig timing

The ensemble provides one clock source (`Tick`-derived playback), with optional
per-member phase offsets. This keeps "same master animation" as shared timing
data rather than file-linking hacks.

Examples:

- same clip, phase 0 and phase 12 ticks for mirrored dancers;
- different clips, same start tick for an interaction;
- one member delayed by a deterministic offset.

## Authoring format

Authoring can lower from `late`-style data into the same library-document/oracle
path used by other Loom definitions. DCC object names may appear only as
provenance metadata.

The DCC is not runtime source. A Blender scene may contain helper empties/bones
for hardpoints and separate actions for clips, but the runtime consumes lowered
definitions with stable IDs.

## Compatibility

- Existing `AnimationClip`, `Track`, `PropertyBindings`, and `Playback` remain
  valid.
- Existing pose-flow prototype can drive one member's transition state.
- Legacy R6/Sabre remain unchanged.
- No RBXL runtime source, no game-kind branches, no "two rigs" special case in
  shared engine code.

## Minimal proof

The first proof should avoid Sabre and legacy fixtures:

1. One simple rig definition instantiated twice (`member/a`, `member/b`).
2. One clip reused by both members.
3. One passive accessory attached to `member/a` head hardpoint.
4. One optional phase offset for `member/b`.
5. Visual check: both rigs animate independently; accessory follows only A.

## Acceptance checks

- same clip can drive two instances without target collision;
- member state is isolated (velocity/transition/phase);
- attachments derive from hardpoints with no clip edits;
- missing refs/capabilities/cycles fail at load;
- deterministic output for same tick/input/config;
- no DCC/runtime object names used as authoritative IDs;
- no game-kind or accessory-kind branches in shared code.

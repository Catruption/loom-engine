# Hardpoints and anchors

> Status: **design note**. This describes a generic mount/socket pattern built
> on `AnchorSet`. No implementation, no game-kind IDs, and no animation-system
> behavior changes.

## The problem

Characters, tools, accessories, vehicles, and authored props need stable mount
frames: a hand grip, a head-top socket, a wear point, a latch, or a docking
point. Animation also needs to attach separate definitions to those frames
without baking accessories into a clip or making a clip own external objects.

The tempting model is "bone without a tail." That is the right mental model for
authoring, but the wrong runtime primitive.

## Decision

Runtime hardpoints are **anchors**, not a new bone type.

- Engine term: `Anchor` / `AnchorSet`.
- Authoring/UI term: hardpoint, socket, mount point.
- Runtime authority: a stable ID plus a parent frame plus a local `Pose`.

A hardpoint has:

- no tail;
- no length;
- no deform weights;
- no IK/FK chain semantics;
- no drive or joint state;
- no hidden mutable runtime pose.

It is a named frame that other data can reference.

## Data shape

The exact Rust names are not fixed yet. The contract is:

```text
HardpointDef {
  id:          stable ID,               // library-root definition identity
  parent:      stable parent ref,       // body part, rig role, model part, member frame
  local_pose:  Pose,                    // position + orientation; no scale
  labels:      [text],                  // optional open-ended tags
  accepts:     [CapabilityId],          // generic mount capability refs
  provenance:  SourceProvenance,        // DCC object/helper name, file hash, etc.
}
```

Resolved runtime view:

```text
ResolvedHardpoint {
  id,
  owner,                     // entity/member instance scope
  parent_entity_or_frame,
  local_pose,
  accepts,
  provenance,
}
```

Derived pose each tick:

```text
world_pose = parent_pose.compose(local_pose)
```

The pose is derived, not stored as mutable authority. If a mount needs to move
independently, that motion is an explicit value/drive channel in a composition,
not a public setter on the hardpoint.

## Why not a bone primitive

A bone-like DCC helper is useful while authoring because a tail makes direction
visible. But the tail is an authoring gizmo, not runtime data.

| DCC bone/helper | Runtime hardpoint |
| --- | --- |
| Head and tail | Parent frame + local `Pose` |
| Roll/length for display | Explicit orientation quaternion/frame |
| May deform mesh | Never deforms mesh |
| May participate in IK/FK | Never solves IK/FK |
| Scene object identity | Stable library ID + scope |

If a DCC export contains a tail, the exporter/lowering step bakes the rest
frame into `local_pose` and records provenance. The runtime never guesses
direction from segment length.

## Ownership and composition

Hardpoints follow the existing Loom ownership rules:

- definitions live at library root and are referenced by stable ID;
- instances reference definitions; placement is data;
- overrides are sparse deltas with visible provenance;
- derived poses are regenerable views, not authored authority;
- no DCC file path or object name becomes runtime identity.

Attachments reference hardpoints:

```text
AttachmentDef {
  id:        attachment/member-a-headwear,
  model:     model/headwear/example,
  mount:     member/a/hardpoint/head-top,
  offset:    Pose,                     // optional sparse override
  requires:  [cap/attach/wear],
}
```

The clip animating the parent rig does not know about the attachment. The
attachment follows the resolved hardpoint pose.

If an attached object needs its own motion (a dangling charm, floppy cloth, a
reactive prop), promote it to a real member/instance with its own clip, flow
state, or physics body. That promotion is explicit data.

## Chaining

Hardpoints may form chains through references:

```text
rig head -> head-top hardpoint -> accessory mount -> accessory charm hardpoint
```

This is allowed only as derived reference resolution. It must not become a
hidden ownership graph.

Load-time checks reject:

- missing parent/mount references;
- cycles;
- depth overflow;
- missing required capabilities;
- duplicate hardpoint IDs in one scope.

## Capabilities

Hardpoints use generic capability refs. Shared code must not branch on "hat",
"weapon", "tool", or game kind.

Examples of generic capability shape:

```text
cap/attach/wear
cap/attach/grip
cap/mount/vehicle
cap/mount/prop
```

The consumer definition may describe a cosmetic or prop. The runtime sees only a
model, a mount, and capabilities.

## Multi-instance safety

The same rig definition may be instantiated many times. Hardpoint IDs are stable
inside the definition, but resolved hardpoints are scoped to the instance/member:

```text
member/a/hardpoint/head-top
member/b/hardpoint/head-top
```

Same definition, different resolved frames, no collision.

## Compatibility

- Existing `AnchorSet` remains the primitive.
- Existing clips and `MotionBindings` are unchanged.
- Legacy rigs and Sabre data are unchanged.
- No DCC runtime dependency is introduced.

## Acceptance checks

An implementation is acceptable only if:

- hardpoint resolution is pure derivation from parent pose + local pose;
- two instances of one definition resolve distinct hardpoint poses;
- attachments follow mounts without clip edits;
- missing mount/capability/cycle fails before runtime commit;
- provenance is visible for lowered DCC helpers;
- no public mutable hardpoint pose API exists;
- no shared code contains a game-kind or accessory-kind branch.

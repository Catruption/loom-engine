# Scene classification as editable views

> Design contract. Classification must not become ownership. This document
> defines how readable scene instances, facets, and derived views fit together.
> The current importers still produce runtime scene data; this is the target
> shape for the authored library layer.

## The claim

A sub-area should be openable, readable, and editable with no questions asked.

The Lego Island `SI` files had a property worth keeping: an instanced object was
plain, self-describing data. Its definition, position, rotation, and placement
could be read directly. Changing a room layout meant changing records, not
convincing a DCC tool or an engine subtype to regenerate the world.

Loom should preserve that property:

- definitions live at the library root;
- instances reference definitions by stable ID;
- placement is data, not ownership;
- transforms are explicit;
- overrides are sparse;
- classification is a facet/index, not a folder;
- derived views are disposable and regenerable.

The RenderWare clump is the same lesson from the opposite direction. Decode the
opaque source into definitions, instances, transforms, material references, and
provenance. Keep the original clump as provenance, not as the sole authority.

## Non-goals

- No scene hierarchy that owns instance identity.
- No destructive flattening/export as the only editable representation.
- No "interior" and "exterior" engine object kinds.
- No classification folder that must be moved to reclassify an object.
- No DCC round trip required to rotate one chair.
- No hidden generator between the authored record and the runtime view.

## Authoring records

### Definition

A definition is reusable and lives at the library root.

```text
λdef/chair
  mesh : λmesh/chair-seat
  material : λmat/wood-oak
  bounds : Box
  facets :
    - object/furniture
```

Definitions may compose other definitions. They do not contain unique placement
or scene-local overrides.

### Instance

An instance is a complete, readable record with a stable ID.

```text
λinst/room-a/chair-03
  definition : λdef/chair
  transform :
    position : [3.25, 0.00, -1.50]
    rotation : [0.00, 1.5708, 0.00]
    scale    : [1, 1, 1]
  parent : λinst/room-a
  overrides :
    color : [0.55, 0.35, 0.20]
  facets :
    - space/interior
    - source/garfield-2004
    - renderer/opaque
    - authorship/original
  provenance :
    source : source/garfield-2004/scenes/room-a
    original-transform : [3.25, 0.00, -1.50]
```

The instance's parent is a relation, not an ownership claim. Reparenting changes
one field. It does not copy geometry or change the instance ID.

`overrides` are sparse. If a field is absent, resolution continues to the
selected profile, referenced config defaults, then the definition.

## Facets are questions, not containers

A facet is an index term used for filtering, querying, and capability checks.

```text
space/interior
space/exterior
source/garfield-2004
renderer/opaque
renderer/translucent
authorship/original
authorship/derived
```

Membership is data on the instance. Reclassifying an object edits its facet
list, not its filesystem path. A single instance may belong to many facets.

Facets are not authority for gameplay state. They describe authored facts and
views. A boolean-like facet must never be the sole authority for a state
machine; use `state_id()`, `dispatch(event)`, and resolved state definitions.

## Derived views

A sub-area is a derived view over instances.

```text
λview/subarea/kitchen
  filter :
    instance ∈ spatial-region(kitchen)
  include :
    - parent relations
    - authored overrides
    - referenced definitions
  editable : true
```

Opening the view resolves:

1. instances matching the filter;
2. their parent relations;
3. their sparse overrides;
4. referenced definitions and configs;
5. provenance for each field.

The view is not a copied scene. It does not become the owner of the instances it
shows. Edits inside the view are sparse deltas keyed by stable instance ID.

```text
λedit/room-a/chair-03
  target : λinst/room-a/chair-03
  patch :
    transform.rotation : [0.00, 2.3562, 0.00]
  rationale :
    auth : "turn chair toward table"
  provenance :
    author : user
    view : λview/subarea/kitchen
```

This keeps the "open a sub-area and change it" experience while retaining exact
provenance and deterministic write-back.

## Resolution order

Scene records follow Loom's general sparse resolution rule:

```text
instance override
  > selected profile / preset
    > referenced config defaults
      > definition defaults
```

Resolution is not mutation of the source records. The compiler produces an
immutable derived scene view. Runtime batches, physics bodies, render objects,
and animation views are disposable projections of that resolved view.

## Mirrors are not the source

Binary packages, indexed scene caches, and runtime batches are mirrors. They
must be regenerable from readable authored data.

The authoritative form is the readable instance/definition/override data,
preferably in the `late` Loom profile. A binary artifact may accelerate loading,
but it must not be the only place where placement, rotation, provenance, or
material reference survives.

Accepted cycle:

```text
readable authored records
  -> resolved immutable scene view
    -> disposable runtime projections
      -> optional binary mirror/cache
```

Rejected cycle:

```text
runtime batch -> destructive export -> flattened scene
```

## Importing RenderWare and similar sources

An importer decodes an opaque source into self-describing Loom records.

For a RenderWare clump, preserve:

- clump/source identity and original file offset in provenance;
- geometry definitions;
- material definitions and texture references;
- instance transforms;
- hierarchy relations without making them ownership;
- authored facet hints;
- unknown fields preserved verbatim.

The original clump remains provenance and an audit source. It is not the edited
authoring surface.

## Lighting, shaders, and scenes

Scene records reference lighting and material presets by stable ID. They do not
embed renderer internals.

- `λlight/roblox-2016` resolves authored source fields into `LightingView`.
- `λshader/toon-keyed` declares typed inputs, capabilities, and backend source
  files.
- Scene instances reference those IDs and may override resolved values sparsely.

See [LIGHTING_PRESETS.md](LIGHTING_PRESETS.md) and
[NATIVE_SHADERS.md](NATIVE_SHADERS.md) for the companion contracts.

## Editor behavior

A scene editor should be able to:

- open a sub-area by predicate/view without extracting a copy;
- list every instance with definition, transform, parent, facets, and provenance;
- rotate, translate, scale, reclassify, or override one instance;
- write a sparse edit delta;
- regenerate runtime views without touching authored records;
- report exact missing assets or unsupported capabilities.

It should not require a genre-specific scene type, a DCC rebuild, or a script
hook to perform those operations.

## Acceptance criteria

Scene classification is complete when:

1. every authored instance is readable without running the engine;
2. placement data references a definition by stable ID;
3. parent/hierarchy relations do not transfer ownership;
4. facets can be changed without moving records between containers;
5. sub-area views are non-destructive and regenerable;
6. edits are sparse, stable-ID keyed, and reviewable;
7. runtime batches/physics/render objects are disposable projections;
8. binary mirrors can be regenerated from the readable form;
9. a missing exact source or capability fails explicitly and is never faked.

# Prim project package format, version 1

A `.prim.zip` file is a standard ZIP archive with a UTF-8 JSON manifest at `manifest.json` and project files at manifest-declared relative paths. Keeping `.zip` as the final extension lets ordinary archive tools recognize and open the project. The archive is a portable container; the manifest is the semantic index.

```json
{
  "formatVersion": 1,
  "projectId": "sample-world",
  "name": "Sample World",
  "defaultScene": "scene-start",
  "entries": [
    {
      "id": "asset-cross",
      "path": "assets/cross.glb",
      "mediaType": "model/gltf-binary",
      "sizeBytes": 1280,
      "capabilities": ["render.mesh", "collision.convex", "fracture.authored"],
      "dependencies": [],
      "metadata": {
        "displayName": "Cross",
        "preview": { "camera": "bounds" }
      }
    },
    {
      "id": "scene-start",
      "path": "scenes/start.json",
      "mediaType": "application/vnd.prim.scene+json",
      "sizeBytes": 240,
      "capabilities": ["scene"],
      "dependencies": ["asset-cross"]
    }
  ]
}
```

## Rules

- `formatVersion` selects the package schema. Version 1 readers reject unsupported versions rather than guessing.
- `projectId` and entry `id` values are stable identifiers within the project. Entry IDs and paths must be unique.
- `path` uses forward slashes and is relative to the ZIP root. Absolute paths, drive prefixes, backslashes, empty path segments, `.` and `..` segments are invalid.
- `mediaType` and `capabilities` are open strings. Readers can register codecs and viewers for the values they understand; unknown values remain valid and must be preserved.
- `dependencies` lists entry IDs required to interpret this entry. All references must resolve.
- `sizeBytes` is the uncompressed byte length and is checked when reading or writing.
- `metadata` carries namespaced, non-core hints such as preview settings. Unknown manifest and entry fields are retained as extensions when round-tripped.
- `manifest.json` is reserved. ZIP entries not listed by the manifest may be preserved by tooling but are not project assets.

V1 provides structural validation and ZIP CRC validation through the archive reader. A cryptographic content hash, signatures, and remote asset resolution are intentionally left for later format revisions.

## Viewer discovery

A minimal viewer reads the manifest, selects an entry by ID, and asks registered readers/viewers to handle its `mediaType` and `capabilities`. For example, `render.mesh` makes an entry eligible for a mesh preview, while optional `collision.*`, `animation.*`, `environment.*`, or `fracture.*` capabilities can add inspection panels. Version 1 generic animation clips use `application/vnd.prim.animation+json` with the `animation.tracks` capability. They expose property tracks and can name a suggested target map in metadata; a viewer can inspect or preview their curves without assuming a humanoid skeleton. An entry is not required to match a built-in engine class, and viewers should keep unknown metadata intact when saving.

The current `prim-viewer` crate provides the discovery registry and a generic data-inspector fallback. A windowed viewer and concrete format decoders remain separate, registerable layers.

## Scene entry schema (`application/vnd.prim.scene+json`)

The legacy Roblox importer emits a scene entry whose root object uses `formatVersion: 2`. Version 1 had no `joints` array; readers should reject version 2 they do not understand rather than guess. The root fields are:

- `formatVersion` — `2` for scenes with relation data.
- `lighting` — ambient, sun, fog, and clock state from the source place.
- `parts` — geometry and pose per part. Each part has `name`, `path`, `referent`, `shape` (`box` with `size`, `sphere` with `radius`, `wedge` with `size`, or `cylinder` with `radius`, `height`, and `segments`), `position`, `rotation` (quaternion `[x,y,z,w]`), `colorRgb`, `transparency`, `anchored`, `canCollide`, and `isSpawn`.
- `joints` — typed relations, one per legacy joint. See below.
- `surfaceLayers` — inlined generic surface marks: `parentPath`, `parentReferent`, `face`, `textureUri`, `opacity`, `tiled`, `studsPerTileU/V`, `offsetStudsU/V`, `zIndex`, and `sourceClass` provenance. `Decal` stretches once; `Texture` tiles by studs. The runtime resolves these against parent parts; no Roblox-specific runtime class is created.
- `scripts`, `tools`, `decals`, `meshes`, `skies` — arrays of entry IDs for the other package assets.

A joint record has: `name`, `path`, `class` (source provenance), `kind` (`weld`, `motor`, `snap`, or `constraint`), `part0` / `part1` (resolved instance paths, or `null`), `part0Referent` / `part1Referent` (unique source IDs — authoritative when paths are ambiguous), `c0Position` / `c0Rotation` / `c1Position` / `c1Rotation` (local frames), `enabled`, and optional `desiredAngle` / `maxVelocity` for motors. The `relations` capability on the scene entry signals that this array is present. Joints are source data; `prim-scene` converts them into live relations and constraint bindings.

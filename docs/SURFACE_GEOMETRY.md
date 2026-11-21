# Surface geometry sources

Surface assets keep their authoring representation and derive renderer geometry from it. Generated triangles are an output, not a destructive conversion of the source.

| Source | Retained data | Generated view |
| --- | --- | --- |
| `BezierPatch` | 16 cubic patch control points and sample density | Sampled grid with analytic tangent normals |
| `BSplineSurface` | Rectangular control net and per-span sample density | Continuous multi-span sampled grid |
| `SubdivisionCage` | Polygon points, face loops, and Catmull–Clark level | Subdivided polygon cage, then triangle indices |

These sources serialize as data and can be stored in a `.prim.zip`. Reopening the asset can show the evaluated surface while preserving its control data for editing or regeneration. The current `MeshData` has 16-bit indices, which bounds generated vertex counts. `SubdivisionCage` rejects edges shared by more than two faces and uses smooth boundary rules. Authored UV seams, creases, adaptive GPU tessellation, and collision surfaces are separate follow-up capabilities.

The polygon control cage is especially useful where visible smoothness and collision or fracture topology should differ. A low-resolution cage can remain editable while a chosen subdivision level produces a dense render view; physics can continue using its own representation.

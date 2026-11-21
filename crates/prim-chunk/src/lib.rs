//! Chunk primitives: the math-based shape definitions.
//!
//! A `Chunk` is the *source of truth* for a piece of geometry. It holds
//! a typed shape (Box, Sphere, etc.) and derives a mesh from it on demand.
//! The renderer consumes `MeshData`; the physics engine consumes the
//! shape parameters directly (analytic collision).
//!
//! The mesh is a *view*. The chunk is the primitive.

pub mod mesh;
pub mod spline;
pub mod shapes;
pub mod subdivision;

pub use mesh::{MeshData, VertexData};
pub use spline::{BezierPatch, BSplineSurface, SplineError};
pub use subdivision::{SubdivisionCage, SubdivisionError};
pub use shapes::{AnalyticShape, BoxChunk, Chunk, CylinderChunk, SphereChunk, WedgeChunk};

#[cfg(test)]
mod tests {
    use super::*;
    use prim_math::Vec3;

    #[test]
    fn box_mesh_has_expected_vertex_count() {
        let chunk = Chunk::Box(BoxChunk::new(Vec3::new(1.0, 1.0, 1.0)));
        let mesh = chunk.to_mesh();
        // 6 faces × 4 vertices each (no vertex sharing across seams)
        assert_eq!(mesh.vertices.len(), 24);
        // 6 faces × 2 triangles × 3 indices
        assert_eq!(mesh.indices.len(), 36);
    }

    #[test]
    fn wedge_mesh_is_a_triangular_prism() {
        let mesh = Chunk::Wedge(WedgeChunk::new(Vec3::new(2.0, 2.0, 4.0))).to_mesh();
        assert_eq!(mesh.vertices.len(), 18);
        assert_eq!(mesh.indices.len(), 24);
        // The front and back caps are the only triangles whose normal points
        // straight down the local Z axis.
        let z_caps = mesh.indices.chunks(3).filter(|tri| {
            let a = mesh.vertices[tri[0] as usize].position;
            let b = mesh.vertices[tri[1] as usize].position;
            let c = mesh.vertices[tri[2] as usize].position;
            let normal = (b - a).cross(c - a);
            normal.x.abs() < 1e-5 && normal.y.abs() < 1e-5 && normal.z.abs() > 1e-5
        }).count();
        assert_eq!(z_caps, 2);
    }

    #[test]
    fn cylinder_mesh_is_bounded_by_its_radius_and_height() {
        let mesh = Chunk::Cylinder(CylinderChunk::new(2.0, 4.0, 12)).to_mesh();
        assert_eq!(mesh.vertices.len(), 120);
        assert_eq!(mesh.indices.len(), 144);
        for vertex in &mesh.vertices {
            let p = vertex.position;
            assert!(p.y.abs() <= 2.0 + 1e-5);
            assert!((p.x * p.x + p.z * p.z).sqrt() <= 2.0 + 1e-5);
        }
    }

    #[test]
    fn box_mesh_is_centered() {
        let chunk = Chunk::Box(BoxChunk::new(Vec3::new(2.0, 4.0, 6.0)));
        let mesh = chunk.to_mesh();
        // Every vertex should be on the surface of the half-extent box.
        for v in &mesh.vertices {
            let p = v.position;
            assert!(
                (p.x.abs() - 1.0).abs() < 1e-5
                || (p.y.abs() - 2.0).abs() < 1e-5
                || (p.z.abs() - 3.0).abs() < 1e-5
            );
        }
    }
}

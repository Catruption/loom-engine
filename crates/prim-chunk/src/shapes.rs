use prim_math::{Vec2, Vec3};
use crate::mesh::{MeshData, VertexData};

/// A box chunk. Defined by its full size (not half-extents).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BoxChunk {
    pub size: Vec3,
}

impl BoxChunk {
    pub fn new(size: Vec3) -> Self {
        Self { size }
    }

    pub fn cube(size: f32) -> Self {
        Self::new(Vec3::splat(size))
    }

    /// Derive the mesh. Six faces, four vertices each, two triangles
    /// per face. No vertex sharing across faces (each face has its
    /// own normal). CCW winding when viewed from outside.
    pub fn to_mesh(&self) -> MeshData {
        let h = self.size * 0.5;
        let mut v = Vec::with_capacity(24);
        let mut idx = Vec::with_capacity(36);

        let mut face = |corners: [Vec3; 4], normal: Vec3, base: u16| {
            let uvs = [
                Vec2::new(0.0, 0.0),
                Vec2::new(1.0, 0.0),
                Vec2::new(1.0, 1.0),
                Vec2::new(0.0, 1.0),
            ];
            for (c, uv) in corners.iter().zip(uvs.iter()) {
                v.push(VertexData { position: *c, normal, uv: *uv });
            }
            idx.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
        };

        // +Z (front)
        face([
            Vec3::new(-h.x, -h.y, h.z),
             Vec3::new( h.x, -h.y, h.z),
             Vec3::new( h.x,  h.y, h.z),
             Vec3::new(-h.x,  h.y, h.z),
        ], Vec3::Z, 0);

        // -Z (back)
        face([
            Vec3::new( h.x, -h.y, -h.z),
             Vec3::new(-h.x, -h.y, -h.z),
             Vec3::new(-h.x,  h.y, -h.z),
             Vec3::new( h.x,  h.y, -h.z),
        ], Vec3::NEG_Z, 4);

        // +X (right)
        face([
            Vec3::new(h.x, -h.y,  h.z),
             Vec3::new(h.x, -h.y, -h.z),
             Vec3::new(h.x,  h.y, -h.z),
             Vec3::new(h.x,  h.y,  h.z),
        ], Vec3::X, 8);

        // -X (left)
        face([
            Vec3::new(-h.x, -h.y, -h.z),
             Vec3::new(-h.x, -h.y,  h.z),
             Vec3::new(-h.x,  h.y,  h.z),
             Vec3::new(-h.x,  h.y, -h.z),
        ], Vec3::NEG_X, 12);

        // +Y (top)
        face([
            Vec3::new(-h.x, h.y,  h.z),
             Vec3::new( h.x, h.y,  h.z),
             Vec3::new( h.x, h.y, -h.z),
             Vec3::new(-h.x, h.y, -h.z),
        ], Vec3::Y, 16);

        // -Y (bottom)
        face([
            Vec3::new(-h.x, -h.y, -h.z),
             Vec3::new( h.x, -h.y, -h.z),
             Vec3::new( h.x, -h.y,  h.z),
             Vec3::new(-h.x, -h.y,  h.z),
        ], Vec3::NEG_Y, 20);

        MeshData { vertices: v, indices: idx }
    }
}

/// A sphere chunk. UV sphere parameterization, so it can be textured
/// like classic plastic. `segments` is longitude divisions, `rings`
/// is latitude divisions.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SphereChunk {
    pub radius: f32,
    pub segments: u32,
    pub rings: u32,
}

impl SphereChunk {
    pub fn new(radius: f32, segments: u32, rings: u32) -> Self {
        Self { radius, segments, rings }
    }

    pub fn to_mesh(&self) -> MeshData {
        use std::f32::consts::{PI, TAU};

        let seg = self.segments.max(3);
        let ring = self.rings.max(2);
        let r = self.radius;

        let mut vertices = Vec::with_capacity(((seg + 1) * (ring + 1)) as usize);
        let mut indices = Vec::with_capacity((seg * ring * 6) as usize);

        for y in 0..=ring {
            let v = y as f32 / ring as f32;
            let phi = v * PI;
            let sin_phi = phi.sin();
            let cos_phi = phi.cos();

            for x in 0..=seg {
                let u = x as f32 / seg as f32;
                let theta = u * TAU;
                let sin_theta = theta.sin();
                let cos_theta = theta.cos();

                let nx = sin_phi * cos_theta;
                let ny = cos_phi;
                let nz = sin_phi * sin_theta;

                vertices.push(VertexData {
                    position: Vec3::new(nx * r, ny * r, nz * r),
                              normal: Vec3::new(nx, ny, nz),
                              uv: Vec2::new(u, 1.0 - v),
                });
            }
        }

        for y in 0..ring {
            for x in 0..seg {
                let a = (y * (seg + 1) + x) as u16;
                let b = a + 1;
                let c = a + (seg + 1) as u16;
                let d = c + 1;

                // Skip the degenerate triangle at each pole
                if y != 0 {
                    indices.extend_from_slice(&[a, c, b]);
                }
                if y != ring - 1 {
                    indices.extend_from_slice(&[b, c, d]);
                }
            }
        }

        MeshData { vertices, indices }
    }
}

/// A right triangular prism. The mesh is a true wedge; its analytical shape is
/// currently the bounding box, so imported ramps render correctly without
/// pretending the solver has arbitrary convex-hull collision.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WedgeChunk {
    pub size: Vec3,
}

impl WedgeChunk {
    pub fn new(size: Vec3) -> Self {
        Self { size }
    }

    pub fn to_mesh(&self) -> MeshData {
        let h = self.size * 0.5;
        let a = Vec3::new(-h.x, -h.y, h.z);
        let b = Vec3::new(h.x, -h.y, h.z);
        let c = Vec3::new(h.x, h.y, h.z);
        let d = Vec3::new(-h.x, -h.y, -h.z);
        let e = Vec3::new(h.x, -h.y, -h.z);
        let f = Vec3::new(h.x, h.y, -h.z);

        let mut vertices = Vec::with_capacity(18);
        let mut indices = Vec::with_capacity(30);
        let mut face = |corners: &[Vec3], normal: Vec3| {
            let base = vertices.len() as u16;
            let uvs = if corners.len() == 3 {
                vec![Vec2::new(0.0, 0.0), Vec2::new(1.0, 0.0), Vec2::new(0.0, 1.0)]
            } else {
                vec![Vec2::new(0.0, 0.0), Vec2::new(1.0, 0.0), Vec2::new(1.0, 1.0), Vec2::new(0.0, 1.0)]
            };
            for (corner, uv) in corners.iter().zip(uvs.iter()) {
                vertices.push(VertexData { position: *corner, normal, uv: *uv });
            }
            for index in 1..corners.len() - 1 {
                indices.extend_from_slice(&[base, base + index as u16, base + index as u16 + 1]);
            }
        };

        face(&[a, b, c], Vec3::Z);
        face(&[d, f, e], Vec3::NEG_Z);
        face(&[a, d, e, b], Vec3::NEG_Y);
        face(&[b, e, f, c], Vec3::X);
        let slope = if h.x.abs() + h.y.abs() > 1e-6 {
            Vec3::new(-h.y, h.x, 0.0).normalize()
        } else {
            Vec3::Y
        };
        face(&[a, c, f, d], slope);

        MeshData { vertices, indices }
    }
}

/// A vertical cylinder. The mesh is a true cylinder; like wedges, its
/// analytical shape is currently its bounding box so the existing contact
/// solver can consume it without pretending arbitrary hull collision exists.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CylinderChunk {
    pub radius: f32,
    pub height: f32,
    pub segments: u32,
}

impl CylinderChunk {
    pub fn new(radius: f32, height: f32, segments: u32) -> Self {
        Self { radius, height, segments }
    }

    pub fn to_mesh(&self) -> MeshData {
        use std::f32::consts::TAU;

        let seg = self.segments.max(3);
        let r = self.radius.abs();
        let half_height = self.height.abs() * 0.5;
        let mut vertices = Vec::with_capacity((seg as usize) * 10);
        let mut indices = Vec::with_capacity((seg as usize) * 12);
        let mut face = |corners: &[Vec3], uvs: &[Vec2], normal: Vec3| {
            let base = vertices.len() as u16;
            for (corner, uv) in corners.iter().zip(uvs.iter()) {
                vertices.push(VertexData { position: *corner, normal, uv: *uv });
            }
            for index in 1..corners.len() - 1 {
                indices.extend_from_slice(&[base, base + index as u16, base + index as u16 + 1]);
            }
        };

        for index in 0..seg {
            let a = index as f32 / seg as f32 * TAU;
            let b = (index + 1) as f32 / seg as f32 * TAU;
            let mid = (a + b) * 0.5;
            let normal = Vec3::new(mid.cos(), 0.0, mid.sin());

            let bottom_a = Vec3::new(a.cos() * r, -half_height, a.sin() * r);
            let top_a = Vec3::new(a.cos() * r, half_height, a.sin() * r);
            let top_b = Vec3::new(b.cos() * r, half_height, b.sin() * r);
            let bottom_b = Vec3::new(b.cos() * r, -half_height, b.sin() * r);
            face(
                &[bottom_a, top_a, top_b, bottom_b],
                &[Vec2::new(index as f32 / seg as f32, 0.0), Vec2::new(index as f32 / seg as f32, 1.0),
                  Vec2::new((index + 1) as f32 / seg as f32, 1.0), Vec2::new((index + 1) as f32 / seg as f32, 0.0)],
                normal,
            );

            let center_top = Vec3::new(0.0, half_height, 0.0);
            let rim_top_b = Vec3::new(b.cos() * r, half_height, b.sin() * r);
            let rim_top_a = Vec3::new(a.cos() * r, half_height, a.sin() * r);
            face(
                &[center_top, rim_top_b, rim_top_a],
                &[Vec2::new(0.5, 0.5), Vec2::new((b.cos() + 1.0) * 0.5, (b.sin() + 1.0) * 0.5),
                  Vec2::new((a.cos() + 1.0) * 0.5, (a.sin() + 1.0) * 0.5)],
                Vec3::Y,
            );

            let center_bottom = Vec3::new(0.0, -half_height, 0.0);
            let rim_bottom_a = Vec3::new(a.cos() * r, -half_height, a.sin() * r);
            let rim_bottom_b = Vec3::new(b.cos() * r, -half_height, b.sin() * r);
            face(
                &[center_bottom, rim_bottom_a, rim_bottom_b],
                &[Vec2::new(0.5, 0.5), Vec2::new((a.cos() + 1.0) * 0.5, (a.sin() + 1.0) * 0.5),
                  Vec2::new((b.cos() + 1.0) * 0.5, (b.sin() + 1.0) * 0.5)],
                Vec3::NEG_Y,
            );
        }

        MeshData { vertices, indices }
    }
}

/// A chunk is one of the typed shape primitives. This is the enum
/// that grows as we add Sphere, Cylinder, Wedge, etc.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Chunk {
    Box(BoxChunk),
    Sphere(SphereChunk),
    Wedge(WedgeChunk),
    Cylinder(CylinderChunk),
}

impl Chunk {
    pub fn to_mesh(&self) -> MeshData {
        match self {
            Chunk::Box(b) => b.to_mesh(),
            Chunk::Sphere(s) => s.to_mesh(),
            Chunk::Wedge(w) => w.to_mesh(),
            Chunk::Cylinder(c) => c.to_mesh(),
        }
    }

    /// The primitive's analytical shape. The physics engine will
    /// consume this directly for collision; the renderer consumes
    /// the mesh. Same source of truth, two views.
    pub fn analytic_shape(&self) -> AnalyticShape {
        match self {
            Chunk::Box(b) => AnalyticShape::Box { half_extents: b.size * 0.5 },
            Chunk::Sphere(s) => AnalyticShape::Sphere { radius: s.radius },
            // A wedge's collision proxy is its bounding box. Its mesh stays a
            // true wedge; the proxy is a documented approximation, not a claim
            // that the solver handles triangular hulls yet.
            Chunk::Wedge(w) => AnalyticShape::Box { half_extents: w.size * 0.5 },
            Chunk::Cylinder(c) => AnalyticShape::Box {
                half_extents: Vec3::new(c.radius.abs(), c.height.abs() * 0.5, c.radius.abs()),
            },
        }
    }
}

/// The shape as the physics engine sees it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum AnalyticShape {
    Box { half_extents: Vec3 },
    Sphere { radius: f32 },
}

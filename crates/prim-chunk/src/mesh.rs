use prim_math::{Vec2, Vec3};

/// A single vertex. Position, normal, UV. No color — that comes from
/// the material, not the geometry.
#[derive(Clone, Copy, Debug)]
pub struct VertexData {
    pub position: Vec3,
    pub normal: Vec3,
    pub uv: Vec2,
}

/// Derived mesh geometry. This is what a `Chunk` produces. It's a
/// pure data structure; nothing here knows about `wgpu`, `macroquad`,
/// or any other renderer.
#[derive(Clone, Debug, Default)]
pub struct MeshData {
    pub vertices: Vec<VertexData>,
    pub indices: Vec<u16>,
}
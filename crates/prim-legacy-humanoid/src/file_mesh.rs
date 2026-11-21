//! Reader for the legacy `version 2.00` FileMesh payload.
//!
//! This is a compatibility boundary, not a new character primitive. The source
//! head is an exact Roblox asset (`12221462`, `rbxasset://fonts/head.mesh`);
//! this reader turns that retained source into a disposable render mesh. The
//! body collision shape stays the ordinary authored box, so geometry remains a
//! replaceable view rather than a privileged game kind.

use prim_chunk::{MeshData, VertexData};
use prim_math::{Vec2, Vec3};
use std::fmt;

const MAGIC: &[u8; 12] = b"version 2.00";
const HEADER_START: usize = 13;
const HEADER_SIZE: usize = 12;
/// `GeometryGenerator.cpp:618-621`: the default head mesh is baked with a
/// 0.625 half-extent and uniform scale 1.25.
const HEAD_BAKED_HALF_EXTENT: f32 = 0.625;
const HEAD_BAKED_SCALE: f32 = 1.25;

/// Extract only the front-cap triangles that carry the source Decal's UVs.
/// Roblox applies `face.png` as a separate Front-face decal, not as a
/// full-head texture; every other head vertex has zero UVs. Rendering the
/// whole head with that texture would make its transparent corner erase the
/// back of the head and show the face through it.
pub fn head_face_decal(mesh: &MeshData, offset: f32) -> MeshData {
    let mut vertices = Vec::new();
    for triangle in mesh.indices.chunks_exact(3) {
        let points: Vec<_> = triangle.iter().map(|index| mesh.vertices[*index as usize]).collect();
        let on_front_cap = points.iter().all(|vertex| vertex.position.z < -0.55);
        let has_face_uv = points.iter().any(|vertex| vertex.uv.x != 0.0 || vertex.uv.y != 0.0);
        if !on_front_cap || !has_face_uv {
            continue;
        }
        for mut vertex in points {
            vertex.position += vertex.normal.normalize_or_zero() * offset;
            vertices.push(vertex);
        }
    }
    let indices = (0..vertices.len() as u16).collect();
    MeshData { vertices, indices }
}

/// Reproduce `GeometryGenerator::getMeshScale()` for `SpecialShape::HEAD_MESH`.
/// The classic head part is 2x1x1 with a 1.25 mesh scale, so this is identity;
/// keeping the derivation in code prevents a future guess from creeping in.
pub fn head_mesh_scale(part_size: Vec3, mesh_scale: Vec3) -> Vec3 {
    let size = part_size * mesh_scale;
    let scale_xz = size.x.min(size.z);
    Vec3::new(scale_xz, size.y, scale_xz) / HEAD_BAKED_SCALE
}

/// Reproduce the renderer's head-specific vertex transform. X/Z scale the
/// baked caps; Y scales the caps and extrudes the cylinder between them so the
/// final half-extent stays `0.625 * scale.y`.
pub fn scale_head_mesh(mesh: &mut MeshData, scale: Vec3) {
    let cylinder_extents = HEAD_BAKED_HALF_EXTENT * (scale.y - scale.x);
    for vertex in &mut mesh.vertices {
        let head_y = if vertex.position.y > 0.0 {
            vertex.position.y * scale.x + cylinder_extents
        } else {
            vertex.position.y * scale.x - cylinder_extents
        };
        vertex.position = Vec3::new(
            vertex.position.x * scale.x,
            head_y,
            vertex.position.z * scale.z,
        );
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileMeshError {
    TooShort,
    UnsupportedVersion,
    InvalidHeader,
    TooManyVertices,
    InvalidFaceIndex,
    Truncated,
}

impl fmt::Display for FileMeshError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let message = match self {
            Self::TooShort => "FileMesh payload is too short",
            Self::UnsupportedVersion => "unsupported FileMesh version; expected version 2.00",
            Self::InvalidHeader => "invalid FileMesh v2 header",
            Self::TooManyVertices => "FileMesh vertex count exceeds 16-bit index range",
            Self::InvalidFaceIndex => "FileMesh face references a missing vertex",
            Self::Truncated => "FileMesh payload ends before its vertex or face table",
        };
        f.write_str(message)
    }
}

impl std::error::Error for FileMeshError {}

fn read_f32(bytes: &[u8], offset: usize) -> f32 {
    let slice: [u8; 4] = bytes[offset..offset + 4].try_into().expect("checked slice");
    f32::from_le_bytes(slice)
}

fn read_u32(bytes: &[u8], offset: usize) -> u32 {
    let slice: [u8; 4] = bytes[offset..offset + 4].try_into().expect("checked slice");
    u32::from_le_bytes(slice)
}

/// Parse a Roblox FileMesh v2 record into a renderer-independent mesh view.
pub fn parse_file_mesh_v2(bytes: &[u8]) -> Result<MeshData, FileMeshError> {
    if bytes.len() < HEADER_START + HEADER_SIZE {
        return Err(FileMeshError::TooShort);
    }
    if &bytes[..MAGIC.len()] != MAGIC || bytes[MAGIC.len()] != b'\n' {
        return Err(FileMeshError::UnsupportedVersion);
    }

    let header_size = u16::from_le_bytes([bytes[13], bytes[14]]) as usize;
    let vertex_stride = bytes[15] as usize;
    let face_stride = bytes[16] as usize;
    if header_size != HEADER_SIZE || face_stride != 12 || !matches!(vertex_stride, 36 | 40) {
        return Err(FileMeshError::InvalidHeader);
    }

    let vertex_count = read_u32(bytes, 17) as usize;
    let face_count = read_u32(bytes, 21) as usize;
    if vertex_count == 0 || face_count == 0 {
        return Err(FileMeshError::InvalidHeader);
    }
    if vertex_count > u16::MAX as usize {
        return Err(FileMeshError::TooManyVertices);
    }

    let vertices_start = HEADER_START + header_size;
    let faces_start = vertices_start
        .checked_add(vertex_count.checked_mul(vertex_stride).ok_or(FileMeshError::Truncated)?)
        .ok_or(FileMeshError::Truncated)?;
    let faces_end = faces_start
        .checked_add(face_count.checked_mul(face_stride).ok_or(FileMeshError::Truncated)?)
        .ok_or(FileMeshError::Truncated)?;
    if faces_end > bytes.len() {
        return Err(FileMeshError::Truncated);
    }

    let mut vertices = Vec::with_capacity(vertex_count);
    for index in 0..vertex_count {
        let base = vertices_start + index * vertex_stride;
        vertices.push(VertexData {
            position: Vec3::new(read_f32(bytes, base), read_f32(bytes, base + 4), read_f32(bytes, base + 8)),
            normal: Vec3::new(read_f32(bytes, base + 12), read_f32(bytes, base + 16), read_f32(bytes, base + 20)),
            uv: Vec2::new(read_f32(bytes, base + 24), read_f32(bytes, base + 28)),
        });
    }

    let mut indices = Vec::with_capacity(face_count * 3);
    for index in 0..face_count {
        let base = faces_start + index * face_stride;
        for corner in 0..3 {
            let vertex = read_u32(bytes, base + corner * 4);
            if vertex as usize >= vertex_count {
                return Err(FileMeshError::InvalidFaceIndex);
            }
            indices.push(vertex as u16);
        }
    }

    Ok(MeshData { vertices, indices })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mesh_bytes(vertex_count: u32, face_count: u32) -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(MAGIC);
        bytes.push(b'\n');
        bytes.extend_from_slice(&(HEADER_SIZE as u16).to_le_bytes());
        bytes.push(36);
        bytes.push(12);
        bytes.extend_from_slice(&vertex_count.to_le_bytes());
        bytes.extend_from_slice(&face_count.to_le_bytes());
        bytes
    }

    fn push_vertex(bytes: &mut Vec<u8>, position: [f32; 3], normal: [f32; 3], uv: [f32; 2]) {
        for value in position { bytes.extend_from_slice(&value.to_le_bytes()); }
        for value in normal { bytes.extend_from_slice(&value.to_le_bytes()); }
        for value in uv { bytes.extend_from_slice(&value.to_le_bytes()); }
        bytes.extend_from_slice(&[0; 4]);
    }

    #[test]
    fn parses_v2_positions_normals_uvs_and_faces() {
        let mut bytes = mesh_bytes(3, 1);
        push_vertex(&mut bytes, [1.0, 2.0, 3.0], [0.0, 1.0, 0.0], [0.25, 0.75]);
        push_vertex(&mut bytes, [4.0, 5.0, 6.0], [0.0, 0.0, 1.0], [0.5, 0.5]);
        push_vertex(&mut bytes, [7.0, 8.0, 9.0], [1.0, 0.0, 0.0], [1.0, 0.0]);
        for index in [0_u32, 2, 1] { bytes.extend_from_slice(&index.to_le_bytes()); }

        let mesh = parse_file_mesh_v2(&bytes).expect("synthetic FileMesh should parse");
        assert_eq!(mesh.vertices.len(), 3);
        assert_eq!(mesh.indices, vec![0, 2, 1]);
        assert_eq!(mesh.vertices[0].position, Vec3::new(1.0, 2.0, 3.0));
        assert_eq!(mesh.vertices[0].normal, Vec3::Y);
        assert_eq!(mesh.vertices[0].uv, Vec2::new(0.25, 0.75));
    }

    #[test]
    fn face_decal_extracts_only_the_uv_mapped_front_cap() {
        let vertex = |z: f32, u: f32, v: f32| VertexData {
            position: Vec3::new(0.0, 0.0, z),
            normal: Vec3::new(0.0, 0.0, z.signum()),
            uv: Vec2::new(u, v),
        };
        let mesh = MeshData {
            vertices: vec![
                vertex(-0.6, 0.4, 0.2),
                vertex(-0.6, 0.6, 0.2),
                vertex(-0.6, 0.5, 0.8),
                vertex(0.6, 0.0, 0.0),
                vertex(0.6, 0.0, 0.0),
                vertex(0.6, 0.0, 0.0),
            ],
            indices: vec![0, 1, 2, 3, 4, 5],
        };
        let decal = head_face_decal(&mesh, 0.01);
        assert_eq!(decal.indices, vec![0, 1, 2]);
        assert_eq!(decal.vertices.len(), 3);
        assert!((decal.vertices[0].position.z + 0.61).abs() < 1.0e-6);
        assert_eq!(decal.vertices[0].uv, Vec2::new(0.4, 0.2));
    }

    #[test]
    fn classic_head_scale_is_the_source_derived_identity() {
        let scale = head_mesh_scale(Vec3::new(2.0, 1.0, 1.0), Vec3::splat(1.25));
        assert!((scale - Vec3::ONE).length() < 1.0e-6, "unexpected head scale {scale:?}");
    }

    #[test]
    fn head_specific_scaling_extrudes_only_the_cylinder() {
        let mut mesh = MeshData {
            vertices: vec![
                VertexData {
                    position: Vec3::new(0.5, HEAD_BAKED_HALF_EXTENT, 0.0),
                    normal: Vec3::Y,
                    uv: Vec2::ZERO,
                },
                VertexData {
                    position: Vec3::new(0.5, -HEAD_BAKED_HALF_EXTENT, 0.0),
                    normal: Vec3::NEG_Y,
                    uv: Vec2::ZERO,
                },
            ],
            indices: vec![0, 1, 0],
        };
        scale_head_mesh(&mut mesh, Vec3::new(1.0, 1.2, 1.0));
        assert!((mesh.vertices[0].position.y - 0.75).abs() < 1.0e-6);
        assert!((mesh.vertices[1].position.y + 0.75).abs() < 1.0e-6);
        assert_eq!(mesh.vertices[0].position.x, 0.5);
    }

    #[test]
    fn rejects_bad_version_and_truncated_payloads() {
        let good = mesh_bytes(3, 1);
        assert!(matches!(parse_file_mesh_v2(&good[..20]), Err(FileMeshError::TooShort)));
        let mut extended = good.clone();
        extended.push(0);
        assert!(matches!(parse_file_mesh_v2(&extended[..26]), Err(FileMeshError::Truncated)));

        let mut bad = good.clone();
        bad[0] = b'X';
        assert!(matches!(parse_file_mesh_v2(&bad), Err(FileMeshError::UnsupportedVersion)));
    }
}

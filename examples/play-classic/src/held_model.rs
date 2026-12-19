//! Harness adapter: turn an authored library model into render objects.
//!
//! This module is the only place in play-classic that knows both
//! `prim-library` model data and `prim-render` objects. It is deliberately
//! generic: parts are shapes, transforms, colors, and optional mesh asset IDs.
//! No item, class, or game-kind branch lives here.
//!
//! Authored mesh bytes are an asset-store capability. When a part requests a
//! mesh the harness does not have, the part is reported through `missing` and
//! drawn as a translucent bounding box, never silently dropped or replaced
//! with a different asset.

use prim_chunk::{BoxChunk, CylinderChunk, SphereChunk, WedgeChunk};
use prim_library::{LoadedModel, ModelPartDef, ModelShape};
use prim_math::{Mat3, Mat4, Pose, Quat, Vec3};
use prim_render::{mesh_from_chunk_tinted, RenderObject, WorldLighting};
use std::collections::BTreeSet;

/// Placeholder tint is the authored part color; the alpha marks a part whose
/// exact authored mesh bytes are unavailable so the silhouette still reads
/// without pretending the real geometry is present.
const PLACEHOLDER_ALPHA: u8 = 150;

/// Unit geometry shared by every model part. Built once per process.
pub struct ModelMeshes {
    box_mesh: prim_chunk::MeshData,
    sphere_mesh: prim_chunk::MeshData,
    cylinder_mesh: prim_chunk::MeshData,
    wedge_mesh: prim_chunk::MeshData,
}

impl ModelMeshes {
    pub fn new() -> Self {
        Self {
            box_mesh: BoxChunk::cube(1.0).to_mesh(),
            sphere_mesh: SphereChunk::new(0.5, 16, 12).to_mesh(),
            cylinder_mesh: CylinderChunk::new(0.5, 1.0, 24).to_mesh(),
            wedge_mesh: WedgeChunk::new(Vec3::ONE).to_mesh(),
        }
    }

    fn shape_mesh(&self, shape: ModelShape) -> Option<&prim_chunk::MeshData> {
        match shape {
            ModelShape::Box => Some(&self.box_mesh),
            ModelShape::Sphere => Some(&self.sphere_mesh),
            ModelShape::Cylinder => Some(&self.cylinder_mesh),
            ModelShape::Wedge => Some(&self.wedge_mesh),
            ModelShape::Mesh => None,
        }
    }
}

impl Default for ModelMeshes {
    fn default() -> Self {
        Self::new()
    }
}

/// Append one frame's worth of render objects for a model whose origin is
/// `origin`. `missing` receives every mesh asset ID the model needs but the
/// harness cannot supply.
pub fn append_model(
    objects: &mut Vec<RenderObject>,
    model: &LoadedModel,
    origin: Pose,
    lighting: WorldLighting,
    meshes: &ModelMeshes,
    missing: &mut BTreeSet<u64>,
) {
    // Authored part transforms are in model space. When an anchor names the
    // grip part, the model origin is that part, so every part is re-expressed
    // relative to it. The consumer supplies the anchor's world pose.
    let anchor_pose = model
        .anchor
        .as_deref()
        .and_then(|name| model.part(name))
        .map(part_pose);
    for part in &model.parts {
        let authored = part_pose(part);
        let local = match anchor_pose {
            Some(anchor) => authored.relative_to(anchor),
            None => authored,
        };
        append_part(objects, part, origin.compose(local), lighting, meshes, missing);
    }
}

fn part_pose(part: &ModelPartDef) -> Pose {
    Pose::from_quat(
        Vec3::from_array(part.offset),
        quat_from_rows(part.rotation),
    )
}

fn append_part(
    objects: &mut Vec<RenderObject>,
    part: &ModelPartDef,
    pose: Pose,
    lighting: WorldLighting,
    meshes: &ModelMeshes,
    missing: &mut BTreeSet<u64>,
) {
    if part.is_invisible() || part.size.iter().any(|size| *size == 0.0) {
        return;
    }
    let size = Vec3::from_array(part.size);
    let shape_scale = Vec3::from_array(part.mesh_scale);

    if part.shape == ModelShape::Mesh {
        if let Some(asset) = part.mesh_asset {
            missing.insert(asset);
        }
        push(
            objects,
            &meshes.box_mesh,
            part.color,
            PLACEHOLDER_ALPHA,
            pose,
            size,
            lighting,
        );
        return;
    }

    let Some(mesh) = meshes.shape_mesh(part.shape) else {
        return;
    };
    let alpha = ((1.0 - part.transparency) * 255.0)
        .round()
        .clamp(0.0, 255.0) as u8;

    if part.shape == ModelShape::Cylinder {
        // Roblox SpecialMesh cylinders run along local X with a Y/Z circular
        // cross-section; the chunk cylinder runs along Y. Rotate the unit mesh
        // into source orientation and swap the scale axes to match.
        let axis = Quat::from_rotation_z(std::f32::consts::FRAC_PI_2);
        let oriented = pose.compose(Pose::from_quat(Vec3::ZERO, axis));
        let scale = Vec3::new(
            size.y * shape_scale.y,
            size.x * shape_scale.x,
            size.z * shape_scale.z,
        );
        push(objects, mesh, part.color, alpha, oriented, scale, lighting);
        return;
    }

    push(
        objects,
        mesh,
        part.color,
        alpha,
        pose,
        size * shape_scale,
        lighting,
    );
}

fn push(
    objects: &mut Vec<RenderObject>,
    mesh_data: &prim_chunk::MeshData,
    color: [u8; 3],
    alpha: u8,
    pose: Pose,
    scale: Vec3,
    lighting: WorldLighting,
) {
    let world_rotation = pose.frame.to_quat();
    let mesh = mesh_from_chunk_tinted(mesh_data, color, alpha, world_rotation, lighting);
    objects.push(RenderObject {
        mesh,
        position: pose.position,
        rotation: Mat4::from_quat(world_rotation),
        scale,
        surface_overlay: false,
        hardware_repeat: false,
    });
}

fn quat_from_rows(rows: [f32; 9]) -> Quat {
    let matrix = Mat3::from_cols(
        Vec3::new(rows[0], rows[3], rows[6]),
        Vec3::new(rows[1], rows[4], rows[7]),
        Vec3::new(rows[2], rows[5], rows[8]),
    );
    let rotation = Quat::from_mat3(&matrix);
    if rotation.is_finite() {
        rotation.normalize()
    } else {
        Quat::IDENTITY
    }
}

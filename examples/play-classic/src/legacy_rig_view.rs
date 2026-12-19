//! Legacy R6 fixture adapter for the play-classic harness.
//!
//! This spawns the deprecated test rig into the imported scene and appends its
//! render objects. It is a harness proof of the old fixture, not an engine
//! character template or a gameplay kind.

use crate::textures::{load_legacy_source_mesh, TextureVault};
use prim_legacy_humanoid::{
    file_mesh::{head_face_decal, head_mesh_scale, scale_head_mesh},
    LegacyHumanoid, LEGACY_FACE_TEXTURE_ASSET_ID, LEGACY_HEAD_MESH_ASSET_ID,
};
use prim_math::{Mat4, Pose, Vec3};
use prim_render::{mesh_from_chunk_lit, mesh_from_textured_surface, RenderObject, WorldLighting};
use prim_scene::LoadedScene;
use std::path::PathBuf;

/// Spawn result kept generic: an optional deprecated rig plus its render
/// object indices. Callers own simulation and HUD policy.
pub(crate) struct LegacyRigView {
    pub(crate) rig: Option<LegacyHumanoid>,
    pub(crate) render_indices: Vec<usize>,
    pub(crate) head_decal_render_index: Option<usize>,
}

pub(crate) fn spawn_legacy_rig_view(
    scene: &mut LoadedScene,
    textures: &mut TextureVault,
    roots: &[PathBuf],
    lighting: WorldLighting,
    start: Vec3,
    rig_start: Vec3,
    enabled: bool,
    dynamic_objects: &mut Vec<RenderObject>,
) -> LegacyRigView {
    if !enabled {
        return LegacyRigView {
            rig: None,
            render_indices: Vec::new(),
            head_decal_render_index: None,
        };
    }

    let rig = LegacyHumanoid::spawn(
        scene,
        Pose {
            position: rig_start,
            frame: prim_math::Frame::IDENTITY,
        },
    );
    let head_mesh = load_legacy_source_mesh(LEGACY_HEAD_MESH_ASSET_ID, roots).map(|mut mesh| {
        // Source part size 2x1x1 with SpecialMesh scale 1.25 resolves to
        // identity here. Keeping the derivation explicit means a future
        // scale change follows GeometryGenerator.cpp rather than a guess.
        scale_head_mesh(
            &mut mesh,
            head_mesh_scale(Vec3::new(2.0, 1.0, 1.0), Vec3::splat(1.25)),
        );
        mesh
    });
    let face_texture = textures.load_uri(&format!(
        "http://www.roblox.com/asset/?id={LEGACY_FACE_TEXTURE_ASSET_ID}"
    ));
    let head_decal_mesh = head_mesh.as_ref().map(|mesh| head_face_decal(mesh, 0.01));
    eprintln!(
        "legacy head assets: mesh {} (exact asset {LEGACY_HEAD_MESH_ASSET_ID}), face {} (exact asset {LEGACY_FACE_TEXTURE_ASSET_ID}), decal {}",
        if head_mesh.is_some() { "loaded" } else { "missing; using box fallback" },
        if face_texture.is_some() { "loaded" } else { "missing; using flat color" },
        if head_decal_mesh.as_ref().is_some_and(|mesh| !mesh.vertices.is_empty()) { "extracted" } else { "missing" },
    );
    let mut indices = Vec::with_capacity(rig.parts.len());
    for part in &rig.parts {
        let source_mesh = part
            .source_mesh_asset
            .filter(|id| *id == LEGACY_HEAD_MESH_ASSET_ID)
            .and_then(|_| head_mesh.as_ref());
        let derived_mesh = source_mesh.map_or_else(|| part.shape.to_mesh(), Clone::clone);
        let mesh = mesh_from_chunk_lit(
            &derived_mesh,
            part.color,
            prim_math::Quat::IDENTITY,
            lighting,
        );
        indices.push(dynamic_objects.len());
        dynamic_objects.push(RenderObject {
            mesh,
            position: start,
            rotation: Mat4::IDENTITY,
            scale: Vec3::ONE,
            surface_overlay: false,
            hardware_repeat: false,
        });
    }
    // The face is a separate Front-face Decal in character3.rbxm. Bind it
    // only to the UV-mapped cap triangles; binding it to the whole head would
    // sample the texture's transparent corner on every other face and show the
    // face through the back of the head.
    let decal_index = match (head_decal_mesh, face_texture) {
        (Some(decal), Some(loaded_texture)) if !decal.vertices.is_empty() => {
            let index = dynamic_objects.len();
            dynamic_objects.push(RenderObject {
                mesh: mesh_from_textured_surface(
                    &decal,
                    loaded_texture.texture(),
                    [255, 255, 255],
                    255,
                    prim_math::Quat::IDENTITY,
                    lighting,
                ),
                position: start,
                rotation: Mat4::IDENTITY,
                scale: Vec3::ONE,
                surface_overlay: false,
                hardware_repeat: loaded_texture.hardware_repeat,
            });
            Some(index)
        }
        _ => None,
    };

    LegacyRigView {
        rig: Some(rig),
        render_indices: indices,
        head_decal_render_index: decal_index,
    }
}

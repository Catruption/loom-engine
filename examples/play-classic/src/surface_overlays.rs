//! Legacy surface overlays for the play-classic harness.
//!
//! Decals and authored `SurfaceType` face patterns are ordinary textured
//! surface quads. This module only translates imported place data into render
//! objects and diagnostic counts; it is harness plumbing, not renderer policy.

use crate::{
    scene_view::{roblox_face_to_chunk_face, surface_face_quad},
    textures::{
        load_surface_pattern_textures, surface_pattern_row, TextureVault,
        LEGACY_SURFACE_STUDS_PER_TILE,
    },
};
use prim_legacy_import::{surface_type_name, ImportedMap};
use prim_math::{Mat4, Vec3};
use prim_render::{mesh_from_textured_surface, RenderObject, WorldLighting};
use prim_scene::LoadedScene;
use std::collections::HashMap;

/// Frame-independent build results. The dynamic index lists are consumed each
/// frame by the harness render-update pass; the counts feed HUD/debug text.
#[derive(Debug, Default)]
pub(crate) struct SurfaceOverlayReport {
    pub(crate) layer_dynamic: Vec<(usize, usize)>,
    pub(crate) pattern_dynamic: Vec<(usize, usize)>,
    pub(crate) layer_total: usize,
    pub(crate) skipped_layers: usize,
    pub(crate) rendered_layers: usize,
    pub(crate) layer_missing_texture: usize,
    pub(crate) layer_missing_geometry: usize,
    pub(crate) layer_zero_alpha: usize,
    pub(crate) pattern_totals: HashMap<u8, usize>,
    pub(crate) rendered_patterns: usize,
    pub(crate) pattern_missing_atlas: usize,
    pub(crate) pattern_missing_geometry: usize,
}

/// Append authored surface layers and `SurfaceType` face overlays to the
/// static/dynamic render object lists, preserving the original build order.
pub(crate) fn build_surface_overlays(
    map: &ImportedMap,
    scene: &LoadedScene,
    textures: &mut TextureVault,
    lighting: WorldLighting,
    static_objects: &mut Vec<RenderObject>,
    dynamic_objects: &mut Vec<RenderObject>,
) -> SurfaceOverlayReport {
    // Legacy face decals become ordinary textured surface quads. The source
    // class is only provenance; runtime sees a parent part, a face, an opacity,
    // and a texture URI. Missing content is skipped, not faked.
    let layer_total = scene.surface_layers.len();
    let skipped_layers = scene.skipped_surface_layers;
    let mut layer_dynamic = Vec::new();
    let mut rendered_layers = 0usize;
    let mut layer_missing_texture = 0usize;
    let mut layer_missing_geometry = 0usize;
    let mut layer_zero_alpha = 0usize;
    for layer in &scene.surface_layers {
        let Some(loaded_texture) = textures.load_uri(&layer.texture_uri) else {
            layer_missing_texture += 1;
            eprintln!("surface texture unavailable: {}", layer.texture_uri);
            continue;
        };
        let Some(parent_part) = map.parts.get(layer.parent_index) else {
            layer_missing_geometry += 1;
            continue;
        };
        let Some(chunk_face) = roblox_face_to_chunk_face(layer.face) else {
            layer_missing_geometry += 1;
            continue;
        };
        let Some(quad) = surface_face_quad(
            parent_part,
            chunk_face,
            layer.tiled,
            layer.studs_per_tile_u,
            layer.studs_per_tile_v,
            layer.offset_studs_u,
            layer.offset_studs_v,
            layer.z_index,
        ) else {
            layer_missing_geometry += 1;
            continue;
        };
        let parent_loaded = &scene.parts[layer.parent_index];
        let parent_body = &scene.bodies[parent_loaded.body_index];
        let pose = parent_body.motion.pose;
        let alpha = (layer.opacity.clamp(0.0, 1.0) * 255.0).round().clamp(0.0, 255.0) as u8;
        if alpha == 0 {
            layer_zero_alpha += 1;
            continue;
        }
        let mesh = mesh_from_textured_surface(
            &quad,
            loaded_texture.texture(),
            [255, 255, 255],
            alpha,
            pose.frame.to_quat(),
            lighting,
        );
        let object = RenderObject {
            mesh,
            position: pose.position,
            rotation: Mat4::from_quat(pose.frame.to_quat()),
            scale: Vec3::ONE,
            surface_overlay: false,
            hardware_repeat: loaded_texture.hardware_repeat,
        };
        if parent_loaded.anchored {
            static_objects.push(object);
        } else {
            layer_dynamic.push((layer.parent_index, dynamic_objects.len()));
            dynamic_objects.push(object);
        }
        rendered_layers += 1;
    }

    // Authored SurfaceType values are the source of studs, inlets, glue/weld
    // crosshatches, and universal connectors. The atlas supplies shading; the
    // face value supplies placement. No substitute texture is generated when
    // the local legacy atlas is absent.
    let surface_patterns = load_surface_pattern_textures(textures);
    let mut pattern_dynamic = Vec::new();
    let mut pattern_totals: HashMap<u8, usize> = HashMap::new();
    let mut rendered_patterns = 0usize;
    let mut pattern_missing_atlas = 0usize;
    let mut pattern_missing_geometry = 0usize;
    for (part_index, part) in map.parts.iter().enumerate() {
        let Some(loaded) = scene.parts.get(part_index) else { continue };
        if !loaded.simulated {
            continue;
        }
        for (face, value) in loaded.surfaces.iter().enumerate() {
            if surface_pattern_row(*value).is_none() {
                continue;
            }
            *pattern_totals.entry(*value).or_insert(0) += 1;
            let Some(loaded_texture) = surface_patterns
                .as_ref()
                .and_then(|patterns| patterns.get(value))
                .cloned()
            else {
                pattern_missing_atlas += 1;
                continue;
            };
            let Some(chunk_face) = roblox_face_to_chunk_face(face as u8) else {
                pattern_missing_geometry += 1;
                continue;
            };
            let Some(quad) = surface_face_quad(
                part,
                chunk_face,
                true,
                LEGACY_SURFACE_STUDS_PER_TILE,
                LEGACY_SURFACE_STUDS_PER_TILE,
                0.0,
                0.0,
                0,
            ) else {
                pattern_missing_geometry += 1;
                continue;
            };
            let pose = scene.bodies[loaded.body_index].motion.pose;
            let mesh = mesh_from_textured_surface(
                &quad,
                loaded_texture.texture(),
                part.color_rgb,
                255,
                pose.frame.to_quat(),
                lighting,
            );
            let object = RenderObject {
                mesh,
                position: pose.position,
                rotation: Mat4::from_quat(pose.frame.to_quat()),
                scale: Vec3::ONE,
                surface_overlay: true,
                hardware_repeat: loaded_texture.hardware_repeat,
            };
            if loaded.anchored {
                static_objects.push(object);
            } else {
                pattern_dynamic.push((part_index, dynamic_objects.len()));
                dynamic_objects.push(object);
            }
            rendered_patterns += 1;
        }
    }
    let mut pattern_report: Vec<_> = pattern_totals
        .iter()
        .map(|(value, count)| format!("{}={}", surface_type_name(*value), count))
        .collect();
    pattern_report.sort();
    eprintln!(
        "SurfaceType faces: {} authored, {} rendered, {} missing atlas, {} missing geometry ({})",
        pattern_totals.values().sum::<usize>(),
        rendered_patterns,
        pattern_missing_atlas,
        pattern_missing_geometry,
        pattern_report.join(" ")
    );

    SurfaceOverlayReport {
        layer_dynamic,
        pattern_dynamic,
        layer_total,
        skipped_layers,
        rendered_layers,
        layer_missing_texture,
        layer_missing_geometry,
        layer_zero_alpha,
        pattern_totals,
        rendered_patterns,
        pattern_missing_atlas,
        pattern_missing_geometry,
    }
}

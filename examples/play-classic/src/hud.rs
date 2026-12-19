//! Read-only HUD helpers for the play-classic harness.
//!
//! Presentation only: this draws already-committed trace data and never mutates
//! library, physics, animation, or world state.

use macroquad::prelude::{draw_rectangle, draw_text, measure_text, screen_width, Color, WHITE};
use prim_camera::PlayerSlot;

use crate::surface_overlays::SurfaceOverlayReport;

#[cfg(feature = "library-runtime")]
use crate::library_runtime::LibraryTrace;

#[cfg(feature = "library-runtime")]
pub(crate) fn draw_trace_bar(trace: &LibraryTrace) {
    let bar_width = (screen_width() - 16.0).max(120.0);
    draw_rectangle(8.0, 4.0, bar_width, 24.0, Color::new(0.0, 0.0, 0.0, 0.65));
    let summary = fit_hud_text(&trace.summary(), bar_width - 8.0, 20.0);
    draw_text(&summary, 12.0, 22.0, 20.0, WHITE);
    draw_inventory_hud(trace);
}

/// Read-only inventory HUD. Generic slot/item/state IDs only; the harness
/// decides the digit order (loaded slot order), not the library.
#[cfg(feature = "library-runtime")]
pub(crate) fn draw_inventory_hud(trace: &LibraryTrace) {
    if trace.inventory.is_empty() {
        return;
    }
    const FONT_SIZE: f32 = 15.0;
    const LINE_HEIGHT: f32 = 18.0;
    let mut lines: Vec<(String, Color)> = Vec::new();
    lines.push((
        "inventory  [1-0] equip/unequip".to_owned(),
        Color::new(0.78, 0.84, 0.92, 1.0),
    ));
    for (index, slot) in trace.inventory.iter().enumerate() {
        let digit = if index < 10 {
            ((index + 1) % 10).to_string()
        } else {
            "-".to_owned()
        };
        let item = slot.item.as_ref().map(|id| id.as_str()).unwrap_or("-");
        let state = slot.state.as_ref().map(|id| id.as_str()).unwrap_or("-");
        let marker = if slot.item_changed { "*" } else { "" };
        let color = if slot.item_changed {
            Color::new(0.96, 0.86, 0.52, 1.0)
        } else if slot.item.is_some() {
            Color::new(0.90, 0.92, 0.94, 1.0)
        } else {
            Color::new(0.58, 0.62, 0.66, 1.0)
        };
        lines.push((
            format!("[{digit}] {} = {item}  {state}{marker}", slot.slot.as_str()),
            color,
        ));
    }
    let max_width = (screen_width() - 32.0).max(120.0);
    let width = lines
        .iter()
        .map(|(line, _)| measure_text(line, None, FONT_SIZE as u16, 1.0).width)
        .fold(0.0f32, f32::max)
        .min(max_width);
    let height = lines.len() as f32 * LINE_HEIGHT + 10.0;
    let top = 32.0;
    draw_rectangle(
        8.0,
        top,
        width + 14.0,
        height,
        Color::new(0.0, 0.0, 0.0, 0.66),
    );
    for (index, (line, color)) in lines.iter().enumerate() {
        let line = fit_hud_text(line, max_width, FONT_SIZE);
        draw_text(
            &line,
            15.0,
            top + 17.0 + index as f32 * LINE_HEIGHT,
            FONT_SIZE,
            *color,
        );
    }
}

#[cfg(feature = "library-runtime")]
pub(crate) fn fit_hud_text(text: &str, max_width: f32, font_size: f32) -> String {
    if measure_text(text, None, font_size as u16, 1.0).width <= max_width {
        return text.to_owned();
    }
    let mut fitted = String::new();
    for character in text.chars() {
        let mut candidate = fitted.clone();
        candidate.push(character);
        if measure_text(&candidate, None, font_size as u16, 1.0).width > max_width {
            break;
        }
        fitted.push(character);
    }
    fitted.push_str("...");
    fitted
}

pub(crate) struct StatusLineArgs<'a> {
    pub map_name: &'a str,
    pub part_count: usize,
    pub anchored_part_count: usize,
    pub loose_part_count: usize,
    pub joint_count: usize,
    pub skipped_joint_count: usize,
    pub surface: &'a SurfaceOverlayReport,
    pub animated_bindings: usize,
    pub effect_count: usize,
    pub skipped_classes: usize,
    pub legacy_rig: bool,
}

pub(crate) fn status_line(args: &StatusLineArgs<'_>) -> String {
    format!(
        "{} | parts: {} (static {}, loose {}) | joints: {} ({} skipped) | surfaces: {} rendered / {} total (importer {} unresolved, texture {}, geometry {}, alpha {}), types {} / {} | animated: {} | effects: {} | skipped classes: {}\n{}WASD move  Space jump  arrows turn  PageUp/PageDown pitch  I/O or wheel zoom  right-drag look  Shift shoulder  V freecam  R respawn",
        args.map_name,
        args.part_count,
        args.anchored_part_count,
        args.loose_part_count,
        args.joint_count,
        args.skipped_joint_count,
        args.surface.rendered_layers,
        args.surface.layer_total,
        args.surface.skipped_layers,
        args.surface.layer_missing_texture,
        args.surface.layer_missing_geometry,
        args.surface.layer_zero_alpha,
        args.surface.rendered_patterns,
        args.surface.pattern_totals.values().sum::<usize>(),
        args.animated_bindings,
        args.effect_count,
        args.skipped_classes,
        if args.legacy_rig { "[DEPRECATED legacy humanoid] " } else { "[plain body] " }
    )
}

pub(crate) struct WheelHudArgs<'a> {
    pub player_slot: &'a PlayerSlot,
    pub zoom_change_count: u64,
    pub last_rendered_camera_distance: f32,
    pub wheel_raw: f32,
    pub wheel_event_count: u64,
    pub library_hud: &'a str,
}

pub(crate) fn wheel_hud_text(args: &WheelHudArgs<'_>) -> String {
    format!(
        "ZOOM {:.2} ZCHG {} | dist {:.2} | yaw {:.2} pitch {:.2} | raw {:.2} evt {}{}",
        args.player_slot.view().behavior.zoom,
        args.zoom_change_count,
        args.last_rendered_camera_distance,
        args.player_slot.view().behavior.yaw,
        args.player_slot.view().behavior.pitch,
        args.wheel_raw,
        args.wheel_event_count,
        args.library_hud,
    )
}

pub(crate) fn draw_wheel_hud(text: &str) {
    let font_size = 22.0;
    let width = measure_text(text, None, font_size as u16, 1.0).width;
    let x = (screen_width() - width - 12.0).max(8.0);
    draw_rectangle(x - 6.0, 4.0, width + 12.0, 30.0, Color::new(0.0, 0.0, 0.0, 0.72));
    draw_text(text, x, 26.0, font_size, WHITE);
}

pub(crate) fn draw_debug_text(text: &str) {
    draw_text(text, 10.0, 64.0, 16.0, WHITE);
}

pub(crate) struct DebugHudArgs<'a> {
    pub physics_ms: f32,
    pub last_physics_steps: u32,
    pub last_contact_count: usize,
    pub render_ms: f32,
    pub frame_dt: f32,
    pub body_count: usize,
    pub constraint_count: usize,
    pub static_batch_count: usize,
    pub dynamic_object_count: usize,
    pub ground: &'a str,
    pub seam: &'a str,
    pub library_line: &'a str,
    pub wish_x: f32,
    pub wish_y: f32,
    pub wish_z: f32,
    pub forward: bool,
    pub left: bool,
    pub back: bool,
    pub right: bool,
    pub camera_left: bool,
    pub camera_right: bool,
    pub freecam: bool,
    pub grounded: bool,
    pub sky_textures_loaded: usize,
    pub surface: &'a SurfaceOverlayReport,
    pub textures_mipmapped: usize,
    pub textures_npot_mipmapped: usize,
    pub textures_source_default: usize,
    pub textures_rejected: usize,
    pub textures_cached: usize,
    pub ambient: [f32; 3],
    pub key_color: [f32; 3],
    pub fill_color: [f32; 3],
    pub light_direction: [f32; 3],
    pub brightness: f32,
    pub clock_time: f32,
    pub geographic_latitude: f32,
    pub global_shadows: bool,
    pub fog_start: f32,
    pub fog_end: f32,
    pub occlusion_pop: f32,
    pub local_fade: f32,
    pub shift_locked: bool,
    pub mouse_behavior: &'a str,
    pub wheel_raw: f32,
    pub wheel_notches: f32,
    pub wheel_step: f32,
    pub zoom: f32,
    pub rendered_camera_distance: f32,
    pub wheel_event_count: u64,
}

pub(crate) fn debug_hud_text(args: &DebugHudArgs<'_>) -> String {
    format!(
        "perf: {:.1} ms physics ({} steps, {} contacts), {:.1} ms render, {:.1} fps\nscene: {} bodies, {} constraints, {} static batches, {} dynamic objects\n{}\n{}\n{}\ninput: wish ({:+.2},{:+.2},{:+.2}) W{} A{} S{} D{} arrows{}{} freecam {} grounded {}\nsurfaces: sky faces {}/6, face layers {} rendered / {} total (importer {}, texture {}, geometry {}, alpha {})\nsurface types: {} rendered / {} authored (atlas {}, geometry {})\ntextures: mipmapped {} (npot {}) source-default {} rejected {} cached {}\nlighting: ambient {:?} key {:?} fill {:?} dir ({:+.2},{:+.2},{:+.2}) brightness {:.2} clock {:.2} lat {:.1} shadows {} fog {:.0}-{:.0}\ncamera: {} pop {:.2} fade {:.2}  V freecam  R reset  shift {} mouse {}  wheel {:.2}/{:.2} step {:.2}  zoom {:.2} dist {:.2} wevts {}",
        args.physics_ms,
        args.last_physics_steps,
        args.last_contact_count,
        args.render_ms,
        1.0 / args.frame_dt.max(1.0e-4),
        args.body_count,
        args.constraint_count,
        args.static_batch_count,
        args.dynamic_object_count,
        args.ground,
        args.seam,
        args.library_line,
        args.wish_x,
        args.wish_y,
        args.wish_z,
        args.forward,
        args.left,
        args.back,
        args.right,
        args.camera_left,
        args.camera_right,
        args.freecam,
        args.grounded,
        args.sky_textures_loaded,
        args.surface.rendered_layers,
        args.surface.layer_total,
        args.surface.skipped_layers,
        args.surface.layer_missing_texture,
        args.surface.layer_missing_geometry,
        args.surface.layer_zero_alpha,
        args.surface.rendered_patterns,
        args.surface.pattern_totals.values().sum::<usize>(),
        args.surface.pattern_missing_atlas,
        args.surface.pattern_missing_geometry,
        args.textures_mipmapped,
        args.textures_npot_mipmapped,
        args.textures_source_default,
        args.textures_rejected,
        args.textures_cached,
        args.ambient,
        args.key_color,
        args.fill_color,
        args.light_direction[0],
        args.light_direction[1],
        args.light_direction[2],
        args.brightness,
        args.clock_time,
        args.geographic_latitude,
        args.global_shadows,
        args.fog_start,
        args.fog_end,
        if args.freecam { "freecam" } else { "follow" },
        args.occlusion_pop,
        args.local_fade,
        args.shift_locked,
        args.mouse_behavior,
        args.wheel_raw,
        args.wheel_notches,
        args.wheel_step,
        args.zoom,
        args.rendered_camera_distance,
        args.wheel_event_count,
    )
}

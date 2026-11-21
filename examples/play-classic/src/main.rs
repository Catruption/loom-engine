// play-classic is a legacy-place harness. Its deprecated humanoid is a test
// fixture, not the engine's character model; allowing the attribute here keeps
// that boundary explicit instead of hiding it.
#![allow(deprecated)]

use macroquad::input::utils::{register_input_subscriber, repeat_all_miniquad_input};
use macroquad::miniquad::EventHandler;
use macroquad::prelude::{
    clear_background, draw_rectangle, draw_text, get_frame_time, is_mouse_button_down, measure_text,
    mouse_position, next_frame, screen_height, screen_width, set_cursor_grab, show_mouse, Color,
    Image, MouseButton, Texture2D, WHITE,
};
use prim_anim::{
    AnimationClip, AnimationLayer, AnimTime, BlendMode, ChannelValue, Keyframe, TargetPath,
    Track,
};
use prim_chunk::{BoxChunk, Chunk, MeshData};
use prim_body::{Body, CollisionSettings};
use prim_camera::{
    classic_mouse_behavior, local_subject_transparency, step_local_subject_fade,
    wheel_zoom_notches, CameraInput, MouseBehavior, OcclusionRay, PlayerSlot, ViewTarget,
    ROBLOX_WHEEL_ZOOM_PER_NOTCH,
};
use prim_effect::{
    EffectChannel, EffectDefinition, EffectOrigin, EffectRuntime, RenderAspect,
};
use prim_core::{ComponentStore, Tick};
use prim_legacy_humanoid::{
    file_mesh::{head_face_decal, head_mesh_scale, parse_file_mesh_v2, scale_head_mesh},
    LegacyHumanoid, LegacyMotionState, LegacyPart, LEGACY_FACE_TEXTURE_ASSET_ID,
    LEGACY_HEAD_MESH_ASSET_ID,
};
use prim_legacy_import::{
    import_roblox_xml, legacy_asset_cache_root, resolve_legacy_asset_bytes, ImportedPart,
    ImportedSky,
};
use prim_math::{Mat4, Pose, Quat, Vec2, Vec3};
use prim_physics::{
    raycast_bodies_filtered, step_world, AxisConstraint, Constraint, ConstraintAxis,
    ConstraintBinding, Ray,
};
use prim_render::{
    bake_static_batches, draw_frame_batched, mesh_from_chunk_lit, mesh_from_chunk_tinted,
    mesh_from_textured_surface, RenderObject, RenderView, SkyDetails, SkyEnvironment, WorldLighting,
};
use prim_property::{
    apply_animation_at_tick, Playback, PropertyBindings, PropertySink, PropertySources,
    PropertyWorld,
};
use prim_scene::{constraint_bindings_from, load_scene_json, AnimatedRelations, JointKind};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::Instant;

mod layout_input;

use layout_input::{Action, LayoutInput};

const PLAYER_SIZE: Vec3 = Vec3::new(2.0, 3.0, 1.0);
// Classic R6/Humanoid defaults. The legacy fixture is meant to reproduce the
// reference feel first, so these are Roblox's numbers rather than tuned Prim
// movement values.
const WALK_SPEED: f32 = 16.0;
const JUMP_SPEED: f32 = 50.0;
const GRAVITY: f32 = 196.2;
const PHYSICS_STEP: f32 = 1.0 / 60.0;
// Device calibration only. `prim-camera` keeps the traced source sensitivity;
// pixel deltas arrive unscaled by default. Override only for unusual pointers.
const DEFAULT_CAMERA_MOUSE_SCALE: f32 = 1.0;
// Wayland/KDE can deliver a wheel notch as several small fractional events.
// This is how much raw axis value equals one source-style notch. Fractional
// events zoom immediately; they are not held until a threshold is reached.
const DEFAULT_WHEEL_STEP: f32 = 0.25;

/// macroquad's `mouse_wheel()` overwrites its value for every queued wheel
/// event, so two events in one frame become one zoom step. This subscriber
/// keeps the individual events, which source `OnMouseWheel` handles separately.
#[derive(Default)]
struct WheelSink {
    events: Vec<(f32, f32)>,
}

impl EventHandler for WheelSink {
    fn update(&mut self) {}

    fn draw(&mut self) {}

    fn mouse_wheel_event(&mut self, x: f32, y: f32) {
        self.events.push((x, y));
    }
}

thread_local! {
    static TEXTURE_DEBUG_SEEN: RefCell<Option<HashSet<String>>> = const { RefCell::new(None) };
}

/// Prefer the compositor's native pointer path on Wayland sessions. X11 clients
/// only receive synthesized button 4/5 events from XWayland; the Wayland backend
/// receives `wl_pointer.axis` and preserves the compositor's scroll deltas.
fn window_conf() -> macroquad::window::Conf {
    use macroquad::miniquad::conf::{LinuxBackend, Platform};

    let sample_count = std::env::var("PRIM_MSAA")
        .ok()
        .and_then(|value| value.parse::<i32>().ok())
        .unwrap_or(4);
    let backend = match std::env::var("PRIM_LINUX_BACKEND").as_deref() {
        Ok("x11") | Ok("x11-only") => LinuxBackend::X11Only,
        Ok("wayland") | Ok("wayland-only") => LinuxBackend::WaylandOnly,
        Ok("x11-fallback") => LinuxBackend::X11WithWaylandFallback,
        Ok("wayland-fallback") | Err(_)
            if std::env::var_os("WAYLAND_DISPLAY").is_some() =>
        {
            LinuxBackend::WaylandWithX11Fallback
        }
        _ => LinuxBackend::X11Only,
    };

    macroquad::window::Conf {
        window_title: "Classic Map".to_owned(),
        // Wayland scales the surface by the compositor's output factor. Without
        // this, the framebuffer stays at logical resolution and is upscaled,
        // which is the jagged rendering seen on HiDPI KDE sessions.
        high_dpi: true,
        // X11's default GLX context and the Wayland EGL context do not always
        // resolve edges identically. Request explicit multisampling so the
        // native Wayland path does not fall back to raw 1x edge aliases.
        sample_count,
        platform: Platform {
            linux_backend: backend,
            ..Default::default()
        },
        ..Default::default()
    }
}

#[macroquad::main(window_conf)]
async fn main() {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let path = match args.first().filter(|arg| !arg.to_string_lossy().starts_with("--")).map(PathBuf::from) {
        Some(path) => path,
        None => {
            eprintln!("Usage: play-classic <map.rbxl-or-rbxlx> [--asset-root directory ...] [--animate-joints N] [--effects] [--no-legacy-rig]");
            return;
        }
    };
    let (fb_width, fb_height) = macroquad::miniquad::window::screen_size();
    eprintln!(
        "window: fb {:.0}x{:.0} dpi {:.2}",
        fb_width,
        fb_height,
        macroquad::miniquad::window::dpi_scale()
    );
    unsafe {
        // GL_SAMPLES/GL_SAMPLE_BUFFERS and GL_RENDERER. Verify that the EGL
        // config actually granted MSAA instead of assuming sample_count did.
        let mut samples = 0i32;
        let mut sample_buffers = 0i32;
        macroquad::miniquad::gl::glGetIntegerv(0x80A9, &mut samples);
        macroquad::miniquad::gl::glGetIntegerv(0x80A8, &mut sample_buffers);
        let renderer_ptr = macroquad::miniquad::gl::glGetString(0x1F01);
        let renderer = if renderer_ptr.is_null() {
            "?".to_owned()
        } else {
            std::ffi::CStr::from_ptr(renderer_ptr as *const std::os::raw::c_char)
                .to_string_lossy()
                .into_owned()
        };
        eprintln!(
            "gl: samples={} sample_buffers={} renderer={}",
            samples, sample_buffers, renderer
        );
    }
    let mut roots = discover_asset_roots(&path);
    let mut animate_joints = 0usize;
    let mut show_effects = false;
    let mut legacy_rig = true;
    let mut arg_index = 1;
    while arg_index < args.len() {
        if args[arg_index] == "--asset-root" {
            if let Some(root) = args.get(arg_index + 1) {
                roots.push(PathBuf::from(root));
                arg_index += 2;
                continue;
            }
            eprintln!("--asset-root requires a directory");
            return;
        }
        if args[arg_index] == "--animate-joints" {
            if let Some(value) = args.get(arg_index + 1).and_then(|value| value.to_str()) {
                if let Ok(count) = value.parse::<usize>() {
                    animate_joints = count;
                    arg_index += 2;
                    continue;
                }
            }
            eprintln!("--animate-joints requires a non-negative integer");
            return;
        }
        if args[arg_index] == "--effects" {
            show_effects = true;
            arg_index += 1;
            continue;
        }
        if args[arg_index] == "--no-legacy-rig" {
            legacy_rig = false;
            arg_index += 1;
            continue;
        }
        eprintln!("Unknown argument: {}", args[arg_index].to_string_lossy());
        return;
    }

    let xml = match std::fs::read_to_string(&path) {
        Ok(xml) => xml,
        Err(error) => {
            eprintln!("Could not read {}: {error}", path.display());
            return;
        }
    };
    let map = match import_roblox_xml(&xml) {
        Ok(map) => map,
        Err(error) => {
            eprintln!("Could not import {}: {error}", path.display());
            return;
        }
    };
    if map.parts.is_empty() {
        eprintln!("{} contains no supported Part or SpawnLocation geometry", path.display());
        return;
    }

    let lighting = WorldLighting {
        ambient: map.lighting.ambient,
        outdoor_ambient: map.lighting.outdoor_ambient,
        spot_light_color: map.lighting.spot_light_color,
        brightness: map.lighting.brightness,
        clock_time: map.lighting.clock_time,
        geographic_latitude: map.lighting.geographic_latitude,
        color_shift_top: map.lighting.color_shift_top,
        color_shift_bottom: map.lighting.color_shift_bottom,
        global_shadows: map.lighting.global_shadows,
        fog_color: map.lighting.fog_color,
        fog_start: map.lighting.fog_start,
        fog_end: map.lighting.fog_end,
    };
    let sky_textures = load_sky_textures(map.sky.as_ref(), &roots);
    let sky_textures_loaded = sky_textures.iter().filter(|texture| texture.is_some()).count();
    let sky_details = load_sky_details(map.sky.as_ref(), &roots);
    let sky = SkyEnvironment::from_lighting_with_assets(lighting, sky_textures, sky_details);

    let start = spawn_position(&map.parts);

    // Convert the imported place into live stores. Imported joints become
    // relations, their C0/C1 frames become anchors, and the solver bindings
    // are derived from the relation store rather than built by hand.
    let scene_bytes = map.scene_json_bytes().unwrap_or_else(|error| {
        eprintln!("Could not build scene document: {error}");
        std::process::exit(1);
    });
    let mut scene = load_scene_json(&scene_bytes).unwrap_or_else(|error| {
        eprintln!("Could not load scene: {error}");
        std::process::exit(1);
    });
    // Welded parts inherit anchoring from their assembly root. Do this before
    // deriving solver bindings so the map behaves as authored, not as loose
    // bricks held together only by constraints.
    scene.propagate_rigid_anchors();
    let joint_count = scene.constraint_bindings().len();
    let skipped_joint_count = scene.skipped_joints.len();

    // Split authored map geometry after anchoring propagation. A baseplate
    // brick welded into an anchored assembly is static geometry even when its
    // own source flag is false; baking it once matches the physics state.
    let mut static_objects = Vec::new();
    let mut dynamic_objects = Vec::new();
    let mut part_render_indices = vec![None; map.parts.len()];
    for (part_index, part) in map.parts.iter().enumerate() {
        let Some(loaded) = scene.parts.get(part_index) else { continue };
        // StarterPack handles and other non-world assets are authored data, not
        // visible map geometry. They keep their anchors but never enter the
        // rendered or simulated world until something explicitly equips them.
        if !loaded.simulated {
            continue;
        }
        let anchored = loaded.anchored;
        let render_object = render_part(part, lighting);
        if anchored {
            static_objects.push(render_object);
        } else {
            part_render_indices[part_index] = Some(dynamic_objects.len());
            dynamic_objects.push(render_object);
        }
    }
    let anchored_part_count = static_objects.len();
    let loose_part_count = dynamic_objects.len();

    // Legacy face decals become ordinary textured surface quads. The source
    // class is only provenance; runtime sees a parent part, a face, an opacity,
    // and a texture URI. Missing content is skipped, not faked.
    let surface_layer_total = scene.surface_layers.len();
    let skipped_surface_layers = scene.skipped_surface_layers;
    let mut texture_cache: HashMap<String, Option<Texture2D>> = HashMap::new();
    let mut surface_layer_dynamic: Vec<(usize, usize)> = Vec::new();
    let mut rendered_surface_layers = 0usize;
    let mut surface_missing_texture = 0usize;
    let mut surface_missing_geometry = 0usize;
    let mut surface_zero_alpha = 0usize;
    for layer in &scene.surface_layers {
        let Some(texture) = texture_cache
            .entry(layer.texture_uri.clone())
            .or_insert_with(|| load_texture_uri(&layer.texture_uri, &roots))
            .clone()
        else {
            surface_missing_texture += 1;
            continue;
        };
        let Some(parent_part) = map.parts.get(layer.parent_index) else {
            surface_missing_geometry += 1;
            continue;
        };
        let Some(chunk_face) = roblox_face_to_chunk_face(layer.face) else {
            surface_missing_geometry += 1;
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
            surface_missing_geometry += 1;
            continue;
        };
        let parent_loaded = &scene.parts[layer.parent_index];
        let parent_body = &scene.bodies[parent_loaded.body_index];
        let pose = parent_body.motion.pose;
        let alpha = (layer.opacity.clamp(0.0, 1.0) * 255.0).round().clamp(0.0, 255.0) as u8;
        if alpha == 0 {
            surface_zero_alpha += 1;
            continue;
        }
        let mesh = mesh_from_textured_surface(
            &quad,
            texture,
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
        };
        if parent_loaded.anchored {
            static_objects.push(object);
        } else {
            surface_layer_dynamic.push((layer.parent_index, dynamic_objects.len()));
            dynamic_objects.push(object);
        }
        rendered_surface_layers += 1;
    }
    let static_batches = bake_static_batches(&static_objects);

    // Opt-in demo: sweep the first N imported motor joints. Animation only
    // writes drive targets. The relation store stays authoritative, and the
    // solver view is rebuilt from it after every application.
    let (demo_sources, demo_bindings, demo_base, demo_layers) =
        build_joint_demo(&scene, animate_joints);
    let demo_active = !demo_layers.is_empty();
    let demo_playback = Playback::new(AnimTime(3_000_000));
    let mut demo_bodies = ComponentStore::new();
    let mut demo_values = HashMap::new();
    let mut sim_tick = 0u64;

    // Deprecated legacy humanoid: appended to the same stores as the imported
    // place. Relations stay authoritative, so the solver view is derived from
    // them below. This is a test fixture, not a character template.
    // The single-body harness centers a 3-stud player above the ground. The
    // six-block rig hangs three studs below its torso, so lift the torso by the
    // difference to keep the feet at the same contact height.
    let rig_start = start + Vec3::Y * 1.5;
    let (mut rig, rig_render_indices, head_decal_render_index) = if legacy_rig {
        let rig = LegacyHumanoid::spawn(
            &mut scene,
            Pose { position: rig_start, frame: prim_math::Frame::IDENTITY },
        );
        let head_mesh = load_legacy_source_mesh(LEGACY_HEAD_MESH_ASSET_ID, &roots).map(|mut mesh| {
            // Source part size 2x1x1 with SpecialMesh scale 1.25 resolves to
            // identity here. Keeping the derivation explicit means a future
            // scale change follows GeometryGenerator.cpp rather than a guess.
            scale_head_mesh(
                &mut mesh,
                head_mesh_scale(Vec3::new(2.0, 1.0, 1.0), Vec3::splat(1.25)),
            );
            mesh
        });
        let face_texture = load_texture_uri(
            &format!("http://www.roblox.com/asset/?id={LEGACY_FACE_TEXTURE_ASSET_ID}"),
            &roots,
        );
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
            });
        }
        // The face is a separate Front-face Decal in character3.rbxm. Bind it
        // only to the UV-mapped cap triangles; binding it to the whole head
        // would sample the texture's transparent corner on every other face
        // and show the face through the back of the head.
        let decal_index = match (head_decal_mesh, face_texture) {
            (Some(decal), Some(texture)) if !decal.vertices.is_empty() => {
                let index = dynamic_objects.len();
                dynamic_objects.push(RenderObject {
                    mesh: mesh_from_textured_surface(
                        &decal,
                        texture,
                        [255, 255, 255],
                        255,
                        prim_math::Quat::IDENTITY,
                        lighting,
                    ),
                    position: start,
                    rotation: Mat4::IDENTITY,
                    scale: Vec3::ONE,
                });
                Some(index)
            }
            _ => None,
        };
        (Some(rig), indices, decal_index)
    } else {
        (None, Vec::new(), None)
    };
    // Keep the authored rig alpha before any local fade modifies it. Source
    // LocalTransparencyModifier stacks on top of the original part alpha.
    let rig_fade_indices: Vec<usize> = rig_render_indices
        .iter()
        .copied()
        .chain(head_decal_render_index)
        .collect();
    let rig_base_alpha: Vec<u8> = rig_fade_indices
        .iter()
        .map(|index| {
            dynamic_objects[*index]
                .mesh
                .vertices
                .first()
                .map(|vertex| vertex.color[3])
                .unwrap_or(255)
        })
        .collect();
    part_render_indices.resize(scene.parts.len(), None);

    let mut constraints = scene.constraint_bindings();
    let mut bodies = std::mem::take(&mut scene.bodies);
    let loaded_parts = std::mem::take(&mut scene.parts);

    // Roblox's Humanoid actuates the hidden root assembly body, not the
    // visible torso or the individual limbs.
    let player_body_index = rig.as_ref().map(|rig| rig.root_body_index).unwrap_or_else(|| {
        let shape = Chunk::Box(BoxChunk::new(PLAYER_SIZE));
        let mesh = mesh_from_chunk_lit(&shape.to_mesh(), [45, 115, 230], prim_math::Quat::IDENTITY, lighting);
        dynamic_objects.push(RenderObject {
            mesh,
            position: start,
            rotation: Mat4::IDENTITY,
            scale: Vec3::ONE,
        });
        let index = bodies.len();
        let mut body = Body::with_mass(shape, 1.0).unwrap();
        body.motion.pose = Pose { position: start, frame: prim_math::Frame::IDENTITY };
        bodies.push(body);
        index
    });
    let player_object_index = rig_render_indices
        .first()
        .copied()
        .unwrap_or_else(|| dynamic_objects.len() - 1);

    let world_body_index = bodies.len();
    let mut world_body = Body::immovable(Chunk::Box(BoxChunk::cube(1.0))).unwrap();
    world_body.collision = CollisionSettings { solve_contacts: false, queryable: false, report_overlaps: false, friction: 0.0, group: 0 };
    bodies.push(world_body);
    // Hold the root upright in pitch/roll only. Roblox's autorotate servo owns
    // yaw through bounded torque, so locking AngularY prevents the character
    // from ever facing its movement direction.
    let upright_constraint = Constraint::free(Pose::IDENTITY, Pose::IDENTITY)
        .with_axis(ConstraintAxis::AngularX, AxisConstraint::Locked)
        .with_axis(ConstraintAxis::AngularZ, AxisConstraint::Locked);
    let upright_binding = ConstraintBinding {
        body_a: player_body_index,
        body_b: world_body_index,
        constraint: upright_constraint,
    };
    constraints.push(upright_binding.clone());
    let mut respawn_indices: Vec<usize> = rig
        .as_ref()
        .map(|rig| rig.body_indices().collect())
        .unwrap_or_default();
    if !respawn_indices.contains(&player_body_index) {
        respawn_indices.push(player_body_index);
    }
    // Source PopperCam ignores the followed character and any transparent or
    // non-collidable hit. This is generic owner data: a body set plus authored
    // opacity, never a camera-side character class.
    let occlusion_ignore: HashSet<usize> = respawn_indices.iter().copied().collect();
    let mut body_transparency = vec![0.0_f32; bodies.len()];
    for (part_index, part) in loaded_parts.iter().enumerate() {
        if let Some(source) = map.parts.get(part_index) {
            if part.body_index < body_transparency.len() {
                body_transparency[part.body_index] = source.transparency;
            }
        }
    }
    // The viewpoint belongs to the player slot, not to the world or to a
    // competing camera stack. Retargeting this one relation is enough to
    // follow another entity, ride a body, or switch to freecam.
    let player_slot_entity = scene.entities.spawn();
    let mut player_slot = PlayerSlot::new(
        player_slot_entity,
        ViewTarget::Body(player_body_index),
    );
    let mut freecam_pose = None;
    let mut shift_locked = false;
    let mut mouse_behavior: MouseBehavior;
    // miniquad implements `set_cursor_grab` as XUngrabPointer + XGrabPointer.
    // Calling it every frame opens a window where wheel events are lost, so only
    // change the grab when the source MouseBehavior actually transitions.
    let mut last_cursor_locked: Option<bool> = None;
    let mut last_mouse_position = {
        let (x, y) = mouse_position();
        Vec2::new(x, y)
    };
    let mut wheel_raw: f32;
    let mut wheel_notches: f32;
    let mut wheel_event_count = 0_u64;
    let mut zoom_change_count = 0_u64;
    let mut last_hud_zoom = player_slot.view().behavior.zoom;
    let mut last_rendered_camera_distance = 0.0_f32;
    let camera_mouse_scale = std::env::var("PRIM_CAMERA_MOUSE_SCALE")
        .ok()
        .and_then(|value| value.parse::<f32>().ok())
        .filter(|value| value.is_finite() && *value > 0.0)
        .unwrap_or(DEFAULT_CAMERA_MOUSE_SCALE);
    let wheel_step = std::env::var("PRIM_WHEEL_STEP")
        .ok()
        .and_then(|value| value.parse::<f32>().ok())
        .filter(|value| value.is_finite() && *value > 0.0)
        .unwrap_or(DEFAULT_WHEEL_STEP);
    let debug_hud = !matches!(
        std::env::var("PRIM_DEBUG_HUD").ok().as_deref(),
        Some("0") | Some("false") | Some("off")
    );
    let debug_wheel = matches!(
        std::env::var("PRIM_DEBUG_WHEEL").ok().as_deref(),
        Some("1") | Some("true") | Some("yes") | Some("on")
    );
    let wheel_subscriber = register_input_subscriber();
    let mut wheel_sink = WheelSink::default();
    let mut input = LayoutInput::new();
    let mut physics_ms = 0.0_f32;
    let mut render_ms = 0.0_f32;
    let mut last_physics_steps: usize;
    let mut last_contact_count = 0usize;
    let mut last_debug_log = Instant::now();

    let mut rig_values = HashMap::new();
    // Opt-in consumer demo: landing contacts spawn a temporary seam mark.
    // The runtime only writes generic channels; the renderer reads them below.
    let mut effects = EffectRuntime::new(60);
    let seam_mark = effects.define(seam_mark_definition()).unwrap();
    let dynamic_base = dynamic_objects.len();
    let mut was_grounded = false;
    let mut grounded = false;
    let mut local_fade = 0.0_f32;
    let mut physics_accumulator = 0.0_f32;
    let mut frame_index = 0_u64;
    loop {
        frame_index += 1;
        repeat_all_miniquad_input(&mut wheel_sink, wheel_subscriber);
        input.update();
        let wheel_events = std::mem::take(&mut wheel_sink.events);
        wheel_raw = 0.0;
        wheel_notches = 0.0;
        let frame_dt = get_frame_time().min(0.1);
        physics_accumulator = (physics_accumulator + frame_dt).min(0.25);
        let dt = PHYSICS_STEP;
        let mut camera_input = CameraInput::default();
        // Source ShiftLockController toggles on Shift *press*, not while held.
        if input.pressed(Action::ShiftLock) {
            shift_locked = !shift_locked;
        }
        camera_input.shift_lock = shift_locked;
        // Source ClassicCamera arrow keys turn at 120 degrees per second.
        let key_turn = 120.0_f32.to_radians() * frame_dt;
        if input.down(Action::CameraLeft) {
            camera_input.yaw_delta -= key_turn;
        }
        if input.down(Action::CameraRight) {
            camera_input.yaw_delta += key_turn;
        }
        if input.pressed(Action::PitchUp) {
            camera_input.pitch_delta += 15.0_f32.to_radians();
        }
        if input.pressed(Action::PitchDown) {
            camera_input.pitch_delta -= 15.0_f32.to_radians();
        }
        if input.pressed(Action::ZoomIn) {
            camera_input.zoom_delta -= 5.0;
        }
        if input.pressed(Action::ZoomOut) {
            camera_input.zoom_delta += 5.0;
        }
        let mouse_panning =
            is_mouse_button_down(MouseButton::Right) || is_mouse_button_down(MouseButton::Middle);
        let first_person_before_input = player_slot.view().behavior.is_first_person();
        let (mouse_x, mouse_y) = mouse_position();
        let current_mouse = Vec2::new(mouse_x, mouse_y);
        let pixel_delta = current_mouse - last_mouse_position;
        last_mouse_position = current_mouse;
        // Source OnMouseMoved accepts movement while right/middle panning, in
        // first person, or in shift lock. macroquad's mouse_delta_position is
        // normalized and inverted, so keep our own pixel-space Delta.
        if mouse_panning || first_person_before_input || shift_locked {
            camera_input.mouse_delta = pixel_delta * camera_mouse_scale;
        }
        // Rotation and keyboard zoom are one frame input. Wheel events are
        // applied separately below because each one is its own source
        // `OnMouseWheel` call and therefore its own RK4 zoom step.
        player_slot
            .view_mut()
            .apply_input_with_actual_zoom(camera_input, last_rendered_camera_distance);
        for (_, wheel_y) in wheel_events {
            if wheel_y == 0.0 {
                continue;
            }
            wheel_raw = wheel_y;
            wheel_notches = wheel_zoom_notches(wheel_raw, wheel_step);
            wheel_event_count += 1;
            let zoom_before_wheel = player_slot.view().behavior.zoom;
            let mut wheel_input = CameraInput::default();
            // Fractional KDE/Wayland events contribute on every event. Only
            // whole X11 notches are ±1, so both paths reach source scale.
            wheel_input.zoom_delta = -wheel_notches * ROBLOX_WHEEL_ZOOM_PER_NOTCH;
            player_slot
                .view_mut()
                .apply_input_with_actual_zoom(wheel_input, last_rendered_camera_distance);
            if debug_wheel {
                let zoom_after_wheel = player_slot.view().behavior.zoom;
                eprintln!(
                    "wheel: frame {} raw {:+.4} notches {:+.4} step {:.4} zoom {:.4} -> {:.4} delta {:+.4} rendered_dist {:.4} yaw {:.4} pitch {:.4}",
                    frame_index,
                    wheel_raw,
                    wheel_notches,
                    wheel_step,
                    zoom_before_wheel,
                    zoom_after_wheel,
                    zoom_after_wheel - zoom_before_wheel,
                    last_rendered_camera_distance,
                    player_slot.view().behavior.yaw,
                    player_slot.view().behavior.pitch,
                );
            }
        }

        mouse_behavior = classic_mouse_behavior(
            player_slot.view().behavior.is_first_person(),
            shift_locked,
            mouse_panning,
        );
        let cursor_locked = mouse_behavior != MouseBehavior::Default;
        if last_cursor_locked != Some(cursor_locked) {
            set_cursor_grab(cursor_locked);
            show_mouse(!cursor_locked);
            last_cursor_locked = Some(cursor_locked);
        }

        let look = player_slot.view().look();
        let forward = Vec3::new(look.x, 0.0, look.z).normalize_or_zero();
        let right = forward.cross(Vec3::Y).normalize_or_zero();
        let mut wish = Vec3::ZERO;
        if input.down(Action::Forward) {
            wish += forward;
        }
        if input.down(Action::Back) {
            wish -= forward;
        }
        if input.down(Action::Right) {
            wish += right;
        }
        if input.down(Action::Left) {
            wish -= right;
        }
        if wish.length_squared() > 0.0 {
            wish = wish.normalize() * WALK_SPEED;
        }

        // Freecam is the same player-owned viewpoint with a different target
        // relation, not a second camera or a special render path.
        if input.pressed(Action::ToggleFreecam) {
            if freecam_pose.take().is_some() {
                player_slot.view_mut().retarget(ViewTarget::Body(player_body_index));
                player_slot.view_mut().set_occlusion_enabled(true);
            } else {
                let pose = bodies[player_body_index].motion.pose;
                freecam_pose = Some(pose);
                player_slot.view_mut().retarget(ViewTarget::Free(pose));
                player_slot.view_mut().set_occlusion_enabled(false);
            }
        }
        if let Some(pose) = &mut freecam_pose {
            pose.position += wish * frame_dt * 2.0;
            player_slot.view_mut().retarget(ViewTarget::Free(*pose));
        }
        let control_wish = if freecam_pose.is_some() { Vec3::ZERO } else { wish };

        grounded = if let Some(rig) = &rig {
            rig.floor_ray(&bodies).is_some()
        } else {
            grounded
        };
        if freecam_pose.is_none() {
            if rig.is_none() {
                bodies[player_body_index].motion.linear_velocity.x = wish.x;
                bodies[player_body_index].motion.linear_velocity.z = wish.z;
            }
            if grounded && input.pressed(Action::Jump) {
                if let Some(rig) = &mut rig {
                    // Source `Jumping` ramps the whole branch toward JumpPower
                    // under `kJumpP`, and selects the exact jump animation. The
                    // old instantaneous velocity skipped both source paths.
                    rig.begin_jump();
                } else {
                    bodies[player_body_index].motion.linear_velocity.y = JUMP_SPEED;
                }
            }
        }
        if input.pressed(Action::Reset) || bodies[player_body_index].motion.pose.position.y < -250.0 {
            // Move the whole rig together. Respawning only the torso would
            // leave its limbs behind and tear the attachment relations apart.
            let delta = if rig.is_some() { rig_start } else { start }
                - bodies[player_body_index].motion.pose.position;
            for index in &respawn_indices {
                bodies[*index].motion.pose.position += delta;
                bodies[*index].motion.linear_velocity = Vec3::ZERO;
                bodies[*index].motion.angular_velocity = Vec3::ZERO;
            }
            if let Some(rig) = &mut rig {
                rig.reset_motion();
            }
            // A reset restores the whole player relation, not just the body.
            // Without this, freecam could be mistaken for a detached camera.
            freecam_pose = None;
            player_slot.view_mut().retarget(ViewTarget::Body(player_body_index));
            player_slot.view_mut().set_occlusion_enabled(true);
        }

        let physics_start = Instant::now();
        let mut physics_steps_this_frame = 0usize;
        while physics_accumulator >= PHYSICS_STEP {
            physics_steps_this_frame += 1;
            if demo_active {
                apply_animation_at_tick(
                    &demo_base,
                    &demo_layers,
                    &demo_bindings,
                    &demo_sources,
                    &mut PropertyWorld {
                        bodies: &mut demo_bodies,
                        constraints: &mut AnimatedRelations(&mut scene.relations),
                        values: &mut demo_values,
                    },
                    Tick(sim_tick),
                    60,
                    demo_playback,
                )
                .unwrap_or_else(|error| {
                    eprintln!("Joint animation failed: {error}");
                    std::process::exit(1);
                });
            }
            let legacy_floor_hit = rig
                .as_ref()
                .is_some_and(|rig| rig.floor_ray(&bodies).is_some());
            if let Some(rig) = &mut rig {
                // Fixed-step state first: the C++ state table owns timers, and
                // the Lua Animate script owns the 0.3s jump-to-fall clip switch.
                rig.step_motion(dt, legacy_floor_hit);
                match rig.motion_state() {
                    LegacyMotionState::Jumping => {
                        // Source Jumping only supplies the vertical branch
                        // force; no RunningBase altitude servo is active. When
                        // its velocity target is reached, setFinished(true)
                        // hands off to FreeFall instead of holding the force.
                        if rig.service_jump_force(&mut bodies, JUMP_SPEED) {
                            rig.finish_jump();
                        }
                    }
                    LegacyMotionState::FreeFall => {
                        // Source Freefall explicitly zeroes the Y force but
                        // keeps horizontal and yaw control.
                        rig.service_air_motion(&mut bodies, control_wish);
                    }
                    LegacyMotionState::Running | LegacyMotionState::Landed => {
                        let _ = rig.service_ground_motion(&mut bodies, control_wish);
                    }
                }
                // The deprecated rig plays its state-selected clip through the
                // same value pipeline: a clip writes axis-drive targets, never
                // physics state.
                let speed = wish.length() / WALK_SPEED;
                rig.apply_motion(
                    Tick(sim_tick),
                    60,
                    speed,
                    &mut ComponentStore::new(),
                    &mut AnimatedRelations(&mut scene.relations),
                    &mut rig_values,
                )
                .unwrap_or_else(|error| {
                    eprintln!("Legacy rig animation failed: {error}");
                    std::process::exit(1);
                });
            }
            if demo_active || rig.is_some() {
                // Relations are the source; the solver sees a fresh derived view.
                constraints.clear();
                constraints.extend(constraint_bindings_from(&loaded_parts, &scene.relations));
                constraints.push(upright_binding.clone());
            }
            let contacts = step_world(&mut bodies, &constraints, dt, Vec3::new(0.0, -GRAVITY, 0.0), 8);
            if let Some(rig) = &rig {
                rig.stabilize_assembly(&mut bodies);
            }
            last_contact_count = contacts.len();
            let landing = contacts.iter().find(|contact| {
                respawn_indices.iter().any(|index| {
                    (contact.body_a == *index && contact.normal.dot(Vec3::Y) < -0.5)
                        || (contact.body_b == *index && contact.normal.dot(Vec3::Y) > 0.5)
                })
            });
            grounded = if let Some(rig) = &rig {
                // Non-colliding R6 legs cannot report ground contacts; the
                // source Humanoid uses a downward ray instead.
                rig.floor_ray(&bodies).is_some()
            } else {
                landing.is_some()
            };
            if show_effects && grounded && !was_grounded {
                // The contact record is the origin when one exists. No particle
                // gets invented at an arbitrary offset; the effect is a trace
                // of the landing.
                if let Some(contact) = landing {
                    effects.emit(seam_mark, EffectOrigin::Contact(*contact), None, Tick(sim_tick));
                }
            }
            was_grounded = grounded;
            physics_accumulator -= PHYSICS_STEP;
            sim_tick += 1;
            if show_effects {
                effects.step(Tick(sim_tick)).unwrap_or_else(|error| {
                    eprintln!("Effect playback failed: {error}");
                    std::process::exit(1);
                });
            }
        }
        let physics_sample = physics_start.elapsed().as_secs_f32() * 1_000.0;
        physics_ms = physics_ms * 0.9 + physics_sample * 0.1;
        last_physics_steps = physics_steps_this_frame;
        let player_position = bodies[player_body_index].motion.pose.position;
        for (part_index, part) in loaded_parts.iter().enumerate() {
            let body = &bodies[part.body_index];
            if let Some(render_index) = part_render_indices[part_index] {
                dynamic_objects[render_index].position = body.motion.pose.position;
                dynamic_objects[render_index].rotation = Mat4::from_quat(body.motion.pose.frame.to_quat());
            }
        }
        for (parent_part_index, render_index) in &surface_layer_dynamic {
            let parent = &loaded_parts[*parent_part_index];
            let body = &bodies[parent.body_index];
            dynamic_objects[*render_index].position = body.motion.pose.position;
            dynamic_objects[*render_index].rotation = Mat4::from_quat(body.motion.pose.frame.to_quat());
        }

        if let Some(rig) = &rig {
            for (part, render_index) in rig.parts.iter().zip(&rig_render_indices) {
                let body = &bodies[part.body_index];
                dynamic_objects[*render_index].position = body.motion.pose.position;
                dynamic_objects[*render_index].rotation =
                    Mat4::from_quat(body.motion.pose.frame.to_quat());
            }
            if let (Some(decal_index), Some(head)) = (
                head_decal_render_index,
                rig.parts.iter().find(|part| part.name == "Head"),
            ) {
                let body = &bodies[head.body_index];
                dynamic_objects[decal_index].position = body.motion.pose.position;
                dynamic_objects[decal_index].rotation =
                    Mat4::from_quat(body.motion.pose.frame.to_quat());
            }
        }
        dynamic_objects[player_object_index].position = player_position;
        dynamic_objects[player_object_index].rotation = Mat4::from_quat(bodies[player_body_index].motion.pose.frame.to_quat());
        // Render passes borrow this slot's single output. They never own or
        // compete for a camera of their own.
        let screen_size = Vec2::new(screen_width(), screen_height());
        let output = player_slot
            .view_mut()
            .output_with_occlusion(
                |target| match target {
                    ViewTarget::Body(index) => bodies.get(*index).map(|body| body.motion.pose),
                    ViewTarget::Entity(entity) => loaded_parts
                        .iter()
                        .find(|part| part.entity == *entity)
                        .map(|part| bodies[part.body_index].motion.pose),
                    ViewTarget::Anchor(entity, id) => loaded_parts
                        .iter()
                        .find(|part| part.entity == *entity)
                        .and_then(|part| {
                            part.anchors.get(id).map(|anchor| {
                                bodies[part.body_index].motion.pose.compose(anchor.pose)
                            })
                        }),
                    ViewTarget::Free(pose) => Some(*pose),
                },
                camera_input.shift_lock,
                screen_size,
                |ray: OcclusionRay| {
                    let physics_ray = Ray::new(ray.origin, ray.direction)?;
                    raycast_bodies_filtered(
                        &bodies,
                        physics_ray,
                        ray.max_distance,
                        |index, body| {
                            !occlusion_ignore.contains(&index)
                                && body.collision.solve_contacts
                                && body.collision.queryable
                                && body_transparency
                                    .get(index)
                                    .copied()
                                    .unwrap_or(0.0)
                                    <= 0.95
                        },
                    )
                    .map(|hit| hit.distance)
                },
            )
            .unwrap_or_else(|| panic!("player slot view target did not resolve"));
        last_rendered_camera_distance = (output.focus - output.position).length();
        let view = RenderView::perspective(output.position, output.focus, output.fov_degrees);

        // Source TransparencyController: the local subject fades as the camera
        // approaches. It stacks on the authored mesh alpha, which is why the
        // original values were snapshotted before the rig was spawned.
        let fade_target = local_subject_transparency((output.focus - output.position).length());
        local_fade = step_local_subject_fade(local_fade, fade_target, frame_dt);
        for (render_index, base_alpha) in rig_fade_indices.iter().zip(&rig_base_alpha) {
            let alpha = ((*base_alpha as f32) * (1.0 - local_fade))
                .round()
                .clamp(0.0, 255.0) as u8;
            for vertex in &mut dynamic_objects[*render_index].mesh.vertices {
                vertex.color[3] = alpha;
            }
        }

        if show_effects {
            // This is the read side of the seam: an ordinary renderer turns
            // channel values into a mesh. It never learns what an effect is.
            for presentation in effects.presentations() {
                let mesh = mesh_from_chunk_tinted(
                    &presentation.shape.to_mesh(),
                    presentation.color,
                    (presentation.opacity * 255.0).round().clamp(0.0, 255.0) as u8,
                    presentation.pose.frame.to_quat(),
                    lighting,
                );
                dynamic_objects.push(RenderObject {
                    mesh,
                    position: presentation.pose.position,
                    rotation: Mat4::from_quat(presentation.pose.frame.to_quat()),
                    scale: presentation.scale,
                });
            }
        }

        let sky_rgb = lighting.sky_color();
        let render_start = Instant::now();
        clear_background(Color::new(sky_rgb[0], sky_rgb[1], sky_rgb[2], 1.0));
        draw_frame_batched(&view, &static_batches, &dynamic_objects, lighting, &sky);
        let render_sample = render_start.elapsed().as_secs_f32() * 1_000.0;
        render_ms = render_ms * 0.9 + render_sample * 0.1;
        dynamic_objects.truncate(dynamic_base);
        let debug_text = if debug_hud {
            let ground = rig
                .as_ref()
                .map(|rig| legacy_ground_diagnostics(rig, &bodies))
                .unwrap_or_else(|| "ground: legacy rig disabled".to_string());
            let seam = rig
                .as_ref()
                .map(|rig| legacy_seam_diagnostics(rig, &bodies))
                .unwrap_or_default();
            let (key_color, fill_color) = lighting.key_fill_colors();
            let light_direction = lighting.light_direction();
            format!(
                "perf: {:.1} ms physics ({} steps, {} contacts), {:.1} ms render, {:.1} fps\nscene: {} bodies, {} constraints, {} static batches, {} dynamic objects\n{}\n{}\ninput: wish ({:+.2},{:+.2},{:+.2}) W{} A{} S{} D{} arrows{}{} freecam {} grounded {}\nsurfaces: sky faces {}/6, face layers {} rendered / {} total (importer {}, texture {}, geometry {}, alpha {})\nlighting: ambient {:?} key {:?} fill {:?} dir ({:+.2},{:+.2},{:+.2}) brightness {:.2} clock {:.2} lat {:.1} shadows {} fog {:.0}-{:.0}\ncamera: {} pop {:.2} fade {:.2}  V freecam  R reset  shift {} mouse {:?}  wheel {:.2}/{:.2} step {:.2}  zoom {:.2} dist {:.2} wevts {}",
                physics_ms,
                last_physics_steps,
                last_contact_count,
                render_ms,
                1.0 / frame_dt.max(1.0e-4),
                bodies.len(),
                constraints.len(),
                static_batches.len(),
                dynamic_objects.len(),
                ground,
                seam,
                wish.x,
                wish.y,
                wish.z,
                input.down(Action::Forward),
                input.down(Action::Left),
                input.down(Action::Back),
                input.down(Action::Right),
                input.down(Action::CameraLeft),
                input.down(Action::CameraRight),
                freecam_pose.is_some(),
                grounded,
                sky_textures_loaded,
                rendered_surface_layers,
                surface_layer_total,
                skipped_surface_layers,
                surface_missing_texture,
                surface_missing_geometry,
                surface_zero_alpha,
                lighting.ambient,
                key_color,
                fill_color,
                light_direction.x,
                light_direction.y,
                light_direction.z,
                lighting.brightness,
                lighting.clock_time,
                lighting.geographic_latitude,
                lighting.global_shadows,
                lighting.fog_start,
                lighting.fog_end,
                if freecam_pose.is_some() { "freecam" } else { "follow" },
                player_slot.view().occlusion.last_pop,
                local_fade,
                shift_locked,
                mouse_behavior,
                wheel_raw,
                wheel_notches,
                wheel_step,
                player_slot.view().behavior.zoom,
                last_rendered_camera_distance,
                wheel_event_count,
            )
        } else {
            String::new()
        };
        if debug_hud && last_debug_log.elapsed().as_secs() >= 1 {
            eprintln!("{}", debug_text);
            last_debug_log = Instant::now();
        }
        draw_text(
            &format!(
                "{} | parts: {} (static {}, loose {}) | joints: {} ({} skipped) | surfaces: {} rendered / {} total (importer {} unresolved, texture {}, geometry {}, alpha {}) | animated: {} | effects: {} | skipped classes: {}\n{}WASD move  Space jump  arrows turn  PageUp/PageDown pitch  I/O or wheel zoom  right-drag look  Shift shoulder  V freecam  R respawn",
                path.file_name().and_then(|name| name.to_str()).unwrap_or("classic map"),
                map.parts.len(),
                anchored_part_count,
                loose_part_count,
                joint_count,
                skipped_joint_count,
                rendered_surface_layers,
                surface_layer_total,
                skipped_surface_layers,
                surface_missing_texture,
                surface_missing_geometry,
                surface_zero_alpha,
                demo_bindings.len(),
                effects.live_count(),
                map.skipped_classes.values().sum::<usize>(),
                if legacy_rig { "[DEPRECATED legacy humanoid] " } else { "[plain body] " }
            ),
            12.0,
            screen_height() - 18.0,
            18.0,
            WHITE,
        );
        if debug_hud {
            let current_zoom = player_slot.view().behavior.zoom;
            if (current_zoom - last_hud_zoom).abs() > 0.01 {
                zoom_change_count += 1;
                last_hud_zoom = current_zoom;
            }
            let wheel_hud = format!(
                "ZOOM {:.2} ZCHG {} | dist {:.2} | yaw {:.2} pitch {:.2} | raw {:.2} evt {}",
                current_zoom,
                zoom_change_count,
                last_rendered_camera_distance,
                player_slot.view().behavior.yaw,
                player_slot.view().behavior.pitch,
                wheel_raw,
                wheel_event_count,
            );
            let font_size = 22.0;
            let wheel_width = measure_text(&wheel_hud, None, font_size as u16, 1.0).width;
            let wheel_x = (screen_width() - wheel_width - 12.0).max(8.0);
            draw_rectangle(wheel_x - 6.0, 4.0, wheel_width + 12.0, 30.0, Color::new(0.0, 0.0, 0.0, 0.72));
            draw_text(&wheel_hud, wheel_x, 26.0, font_size, WHITE);
            if debug_wheel {
                eprintln!("hud: {}", wheel_hud);
            }
            draw_text(&debug_text, 10.0, 64.0, 16.0, WHITE);
        }
        next_frame().await;
    }
}

/// A retained trace source: a thin sliver in the world's own seam vocabulary.
/// Fading opacity and growing scale are generic channels, so this one definition
/// could mark any contact, not just a landing. No fire, no magic referent.
fn seam_mark_definition() -> EffectDefinition {
    let fade = TargetPath::new("fade").unwrap();
    let grow = TargetPath::new("grow").unwrap();
    let clip = AnimationClip::new(vec![
        Track::new(
            fade.clone(),
            vec![
                Keyframe::new(AnimTime(0), ChannelValue::Scalar(0.9)),
                Keyframe::new(AnimTime(400_000), ChannelValue::Scalar(0.0)),
            ],
        )
        .unwrap(),
        Track::new(
            grow.clone(),
            vec![
                Keyframe::new(AnimTime(0), ChannelValue::Scalar(0.35)),
                Keyframe::new(AnimTime(400_000), ChannelValue::Scalar(1.6)),
            ],
        )
        .unwrap(),
    ])
    .unwrap();
    EffectDefinition {
        id: 1,
        name: "seam-mark".into(),
        shape: Chunk::Box(BoxChunk::new(Vec3::new(0.12, 0.6, 0.12))),
        base_color: [235, 190, 110],
        lifetime: AnimTime(400_000),
        channels: vec![
            EffectChannel {
                semantic: fade,
                property: TargetPath::new("opacity").unwrap(),
                fallback: ChannelValue::Scalar(0.9),
                aspect: RenderAspect::Opacity,
            },
            EffectChannel {
                semantic: grow,
                property: TargetPath::new("scale").unwrap(),
                fallback: ChannelValue::Scalar(1.0),
                aspect: RenderAspect::Scale,
            },
        ],
        clip,
    }
}

/// Build a procedural sweep over the first `limit` imported motor joints.
/// It uses the same semantic-channel path an authored clip would use; the
/// only difference is where the keyframes come from.
fn build_joint_demo(
    scene: &prim_scene::LoadedScene,
    limit: usize,
) -> (
    PropertySources,
    PropertyBindings,
    std::collections::BTreeMap<TargetPath, ChannelValue>,
    Vec<AnimationLayer>,
) {
    let mut sources = PropertySources::new();
    let mut bindings = PropertyBindings::new();
    let mut base = std::collections::BTreeMap::new();
    let mut tracks = Vec::new();

    for relation in scene.relations.iter() {
        if relation.data.kind != JointKind::Motor || tracks.len() >= limit {
            continue;
        }
        let axis = ConstraintAxis::AngularZ;
        let Some(drive) = relation.data.constraint.drives[axis as usize] else {
            continue;
        };
        sources.set_axis(relation.id, axis, drive);
        let semantic = TargetPath::new(format!("joint:{}", relation.id.value())).unwrap();
        base.insert(semantic.clone(), ChannelValue::Scalar(drive.target));
        bindings.bind(
            semantic.clone(),
            relation.source,
            PropertySink::axis_drive(relation.id, axis),
        );
        tracks.push(
            Track::new(
                semantic,
                vec![
                    Keyframe::new(AnimTime(0), ChannelValue::Scalar(drive.target)),
                    Keyframe::new(AnimTime(1_000_000), ChannelValue::Scalar(drive.target + 0.8)),
                    Keyframe::new(AnimTime(2_000_000), ChannelValue::Scalar(drive.target - 0.8)),
                    Keyframe::new(AnimTime(3_000_000), ChannelValue::Scalar(drive.target)),
                ],
            )
            .unwrap(),
        );
    }

    let layers = if tracks.is_empty() {
        Vec::new()
    } else {
        vec![AnimationLayer::new(AnimationClip::new(tracks).unwrap(), BlendMode::Override)]
    };
    (sources, bindings, base, layers)
}

/// Roblox `NormalId` values (Right, Top, Back, Left, Bottom, Front) mapped to
/// the chunk face order (+Z, -Z, +X, -X, +Y, -Y).
fn roblox_face_to_chunk_face(face: u8) -> Option<usize> {
    match face {
        0 => Some(2), // Right -> +X
        1 => Some(4), // Top -> +Y
        2 => Some(0), // Back -> +Z
        3 => Some(3), // Left -> -X
        4 => Some(5), // Bottom -> -Y
        5 => Some(1), // Front -> -Z
        _ => None,
    }
}

/// Build a full-face decal quad from the parent's bounding-box face. Non-box
/// parents use the same proxy the collision solver already uses, which keeps
/// the translation conservative instead of inventing a curved decal system.
fn surface_face_quad(
    part: &ImportedPart,
    face: usize,
    tiled: bool,
    studs_per_tile_u: f32,
    studs_per_tile_v: f32,
    offset_studs_u: f32,
    offset_studs_v: f32,
    z_index: i32,
) -> Option<MeshData> {
    if face >= 6 {
        return None;
    }
    let size = bounds_for(part) * 2.0;
    let proxy = BoxChunk::new(size).to_mesh();
    let start = face * 4;
    let mut vertices = proxy.vertices.get(start..start + 4)?.to_vec();
    let depth = 0.01 + (z_index.max(0) as f32) * 0.001;
    for vertex in &mut vertices {
        vertex.position += vertex.normal * depth;
    }
    if tiled {
        let (span_u, span_v) = match face {
            0 | 1 => (size.x, size.y),
            2 | 3 => (size.z, size.y),
            4 | 5 => (size.x, size.z),
            _ => return None,
        };
        let tile_u = studs_per_tile_u.abs().max(0.01);
        let tile_v = studs_per_tile_v.abs().max(0.01);
        let repeat_u = span_u / tile_u;
        let repeat_v = span_v / tile_v;
        let offset_u = offset_studs_u / tile_u;
        let offset_v = offset_studs_v / tile_v;
        for vertex in &mut vertices {
            vertex.uv.x = vertex.uv.x * repeat_u + offset_u;
            vertex.uv.y = vertex.uv.y * repeat_v + offset_v;
        }
    }
    Some(MeshData {
        vertices,
        indices: vec![0, 1, 2, 0, 2, 3],
    })
}

fn chunk_half_y(shape: &Chunk) -> f32 {
    match shape {
        Chunk::Box(shape) => shape.size.y * 0.5,
        Chunk::Sphere(shape) => shape.radius,
        Chunk::Wedge(shape) => shape.size.y * 0.5,
        Chunk::Cylinder(shape) => shape.height * 0.5,
    }
}

fn part_extreme_y(part: &LegacyPart, bodies: &[Body], direction: f32) -> Option<f32> {
    let half = chunk_half_y(&part.shape);
    let pose = bodies[part.body_index].motion.pose;
    Some(
        pose.compose(Pose::from_quat(Vec3::new(0.0, direction * half, 0.0), Quat::IDENTITY))
            .position
            .y,
    )
}

fn legacy_ground_diagnostics(rig: &LegacyHumanoid, bodies: &[Body]) -> String {
    let root = &bodies[rig.root_body_index].motion;
    let linear_speed = Vec3::new(root.linear_velocity.x, 0.0, root.linear_velocity.z).length();
    let yaw_rate = root.angular_velocity.y;
    let motion = format!(
        "state {:?} anim {:?}",
        rig.motion_state(),
        rig.active_animation_asset_id()
    );
    let Some(hit) = rig.floor_ray(bodies) else {
        return format!(
            "ground: {motion}  no hit within {:.1}  lin {:.2} yaw {:.2}",
            rig.floor_ray_max_distance(), linear_speed, yaw_rate
        );
    };
    let root_y = root.pose.position.y;
    let target_y = hit.position.y + rig.desired_floor_altitude();
    let feet = rig
        .parts
        .iter()
        .filter(|part| part.name == "LeftLeg" || part.name == "RightLeg")
        .filter_map(|part| part_extreme_y(part, bodies, -1.0))
        .fold(f32::INFINITY, f32::min);
    format!(
        "ground: {motion}  hit {:.2}  root {:.2}/{:.2}  feet {:.2} ({:+.2})  lin {:.2} yaw {:.2}",
        hit.position.y,
        root_y,
        target_y,
        feet,
        feet - hit.position.y,
        linear_speed,
        yaw_rate
    )
}

fn legacy_seam_diagnostics(rig: &LegacyHumanoid, bodies: &[Body]) -> String {
    let torso_top = rig
        .parts
        .iter()
        .find(|part| part.name == "Torso")
        .and_then(|part| part_extreme_y(part, bodies, 1.0));
    let head_bottom = rig
        .parts
        .iter()
        .find(|part| part.name == "Head")
        .and_then(|part| part_extreme_y(part, bodies, -1.0));
    match (torso_top, head_bottom) {
        (Some(top), Some(bottom)) => format!("torso/head seam {:+.3}", bottom - top),
        _ => "torso/head seam unavailable".to_string(),
    }
}

fn render_part(part: &ImportedPart, lighting: WorldLighting) -> RenderObject {
    // The exact 2016 diffuse maps are recorded by asset ID but current asset
    // delivery requires authentication for them. Until they are available, the
    // source shader configurations still decide which authored color survives:
    // diffuse-const materials use BrickColor directly and every other material
    // retains BrickColor rather than a generic grey stand-in.
    let albedo = part.material.albedo_rgb(part.color_rgb, None);
    let mesh = mesh_from_chunk_lit(&part.shape.to_mesh(), albedo, part.pose.frame.to_quat(), lighting);
    let alpha = ((1.0 - part.transparency.clamp(0.0, 1.0)) * 255.0).round() as u8;
    let mut mesh = mesh;
    for vertex in &mut mesh.vertices {
        vertex.color[3] = alpha;
    }
    RenderObject {
        mesh,
        position: part.pose.position,
        rotation: Mat4::from_quat(part.pose.frame.to_quat()),
        scale: Vec3::ONE,
    }
}

fn spawn_position(parts: &[ImportedPart]) -> Vec3 {
    parts
        .iter()
        .find(|part| part.is_spawn)
        .map(|part| {
            let half_height = bounds_for(part).y;
            part.pose.position + Vec3::Y * (half_height + PLAYER_SIZE.y * 0.5 + 0.2)
        })
        .unwrap_or(Vec3::new(0.0, 8.0, 0.0))
}

fn bounds_for(part: &ImportedPart) -> Vec3 {
    match part.shape {
        Chunk::Box(shape) => shape.size * 0.5,
        Chunk::Sphere(shape) => Vec3::splat(shape.radius),
        Chunk::Wedge(shape) => shape.size * 0.5,
        Chunk::Cylinder(shape) => Vec3::new(shape.radius, shape.height * 0.5, shape.radius),
    }
}

fn discover_asset_roots(map_path: &std::path::Path) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    let cache = legacy_asset_cache_root(map_path);
    if cache.is_dir() { roots.push(cache); }
    for ancestor in map_path.ancestors() {
        for relative in ["shareddata", "bin/preview/content"] {
            let candidate = ancestor.join(relative);
            if candidate.is_dir() && !roots.contains(&candidate) { roots.push(candidate); }
        }
    }
    roots
}

fn load_legacy_source_mesh(asset_id: u64, roots: &[PathBuf]) -> Option<MeshData> {
    let uri = format!("http://www.roblox.com/asset/?id={asset_id}");
    let bytes = resolve_legacy_asset_bytes(&uri, roots)?;
    match parse_file_mesh_v2(&bytes) {
        Ok(mesh) => Some(mesh),
        Err(error) => {
            eprintln!("legacy mesh load failed: {asset_id} -> {error}");
            None
        }
    }
}

fn load_sky_textures(sky: Option<&ImportedSky>, roots: &[PathBuf]) -> [Option<Texture2D>; 6] {
    let fallback_uris = [
        "rbxasset://sky/plainsky512_bk.jpg", "rbxasset://sky/plainsky512_dn.jpg",
        "rbxasset://sky/plainsky512_ft.jpg", "rbxasset://sky/plainsky512_lf.jpg",
        "rbxasset://sky/plainsky512_rt.jpg", "rbxasset://sky/plainsky512_up.jpg",
    ];
    let face_uris = sky.map(|sky| [
        sky.skybox_bk.as_str(), sky.skybox_dn.as_str(), sky.skybox_ft.as_str(),
        sky.skybox_lf.as_str(), sky.skybox_rt.as_str(), sky.skybox_up.as_str(),
    ]);
    std::array::from_fn(|index| {
        let uri = face_uris.map(|faces| faces[index]).unwrap_or(fallback_uris[index]);
        let legacy_alias = format!("rbxasset://sky/plainsky512_{}.jpg", ["bk", "dn", "ft", "lf", "rt", "up"][index]);
        load_texture_uri(uri, roots).or_else(|| load_texture_uri(&legacy_alias, roots))
    })
}

fn load_sky_details(sky: Option<&ImportedSky>, roots: &[PathBuf]) -> SkyDetails {
    let default_sun = "rbxasset://sky/sun.jpg";
    let default_moon = "rbxasset://sky/moon.jpg";
    let sun_uri = sky.map_or(default_sun, |sky| sky.sun_texture.as_str());
    let moon_uri = sky.map_or(default_moon, |sky| sky.moon_texture.as_str());
    SkyDetails {
        sun: load_texture_uri(sun_uri, roots).or_else(|| load_texture_uri(default_sun, roots)),
        moon: load_texture_uri(moon_uri, roots).or_else(|| load_texture_uri(default_moon, roots)),
        show_celestial_bodies: sky.map_or(true, |sky| sky.celestial_bodies_shown),
        star_count: sky.map_or(3000, |sky| sky.star_count),
        sun_angular_size: sky.map_or(21.0, |sky| sky.sun_angular_size),
        moon_angular_size: sky.map_or(11.0, |sky| sky.moon_angular_size),
    }
}

fn texture_load_debug(uri: &str, reason: &str) {
    if std::env::var_os("PRIM_TEXTURE_DEBUG").is_none() {
        return;
    }
    let key = format!("{uri} -> {reason}");
    let newly_seen = TEXTURE_DEBUG_SEEN.with(|slot| {
        let mut slot = slot.borrow_mut();
        slot.get_or_insert_with(HashSet::new).insert(key.clone())
    });
    if newly_seen {
        eprintln!("texture load failed: {key}");
    }
}

fn load_texture_uri(uri: &str, roots: &[PathBuf]) -> Option<Texture2D> {
    let bytes = match resolve_legacy_asset_bytes(uri, roots) {
        Some(bytes) => bytes,
        None => {
            texture_load_debug(uri, "asset not resolved");
            return None;
        }
    };
    let image = match Image::from_file_with_format(&bytes, None) {
        Ok(image) => image,
        Err(error) => {
            texture_load_debug(uri, &format!("decode failed: {error}"));
            return None;
        }
    };
    Some(Texture2D::from_image(&image))
}

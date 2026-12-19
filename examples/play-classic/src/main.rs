// play-classic is a legacy-place harness. Its deprecated humanoid is a test
// fixture, not the engine's character model; allowing the attribute here keeps
// that boundary explicit instead of hiding it.
#![allow(deprecated)]

use macroquad::input::utils::{register_input_subscriber, repeat_all_miniquad_input};
use macroquad::prelude::{
    clear_background, draw_text, get_frame_time, is_mouse_button_down, mouse_position, next_frame,
    screen_height, screen_width, set_cursor_grab, show_mouse, Color, MouseButton, WHITE,
};
use prim_anim::AnimTime;
use prim_chunk::{BoxChunk, Chunk};
use prim_body::{Body, CollisionSettings};
use prim_camera::{
    classic_mouse_behavior, local_subject_transparency, step_local_subject_fade,
    wheel_zoom_notches, CameraInput, MouseBehavior, OcclusionRay, PlayerSlot, ViewTarget,
    ROBLOX_WHEEL_ZOOM_PER_NOTCH,
};
use prim_effect::{EffectOrigin, EffectRuntime};
use prim_core::{ComponentStore, Tick};
use prim_legacy_humanoid::LegacyMotionState;
use prim_legacy_import::import_roblox_xml;
use prim_math::{Mat4, Pose, Vec2, Vec3};
use prim_physics::{
    raycast_bodies_filtered, step_world, AxisConstraint, Constraint, ConstraintAxis, ConstraintBinding, Ray,
};
use prim_render::{
    bake_static_batches, draw_frame_batched, mesh_from_chunk_lit, mesh_from_chunk_tinted,
    NpotMipmapSupport, RenderObject, RenderView, SkyEnvironment, WorldLighting,
};
use prim_property::{
    apply_animation_at_tick, Playback, PropertyWorld,
};
use prim_scene::{constraint_bindings_from, load_scene_json, AnimatedRelations};
use std::collections::{HashMap, HashSet};
use std::time::Instant;

mod args;
mod layout_input;
mod legacy_rig_view;
mod scene_view;
mod surface_overlays;
mod textures;
mod wheel;

mod hud;

#[cfg(feature = "library-runtime")]
mod held_model;
#[cfg(feature = "library-runtime")]
mod library_harness;
#[cfg(feature = "library-runtime")]
mod library_runtime;
#[cfg(feature = "library-runtime")]
mod text_console;

use layout_input::{Action, LayoutInput};
use legacy_rig_view::spawn_legacy_rig_view;
use scene_view::{
    build_joint_demo, legacy_ground_diagnostics, legacy_seam_diagnostics, seam_mark_definition,
    spawn_position, split_render_parts,
};
use surface_overlays::build_surface_overlays;
use textures::{discover_asset_roots, load_sky_details, load_sky_textures, TextureVault};
use wheel::{window_conf, WheelSink};

#[cfg(feature = "library-runtime")]
use library_harness::LibraryHarness;

pub(crate) const PLAYER_SIZE: Vec3 = Vec3::new(2.0, 3.0, 1.0);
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

#[macroquad::main(window_conf)]
async fn main() {
    let (raw_args, path) = match args::parse_path() {
        Ok(parsed) => parsed,
        Err(error) => {
            eprintln!("{error}");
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
    let cli = match args::parse_flags(&raw_args) {
        Ok(cli) => cli,
        Err(error) => {
            eprintln!("{error}");
            return;
        }
    };
    let mut roots = discover_asset_roots(&path);
    roots.extend(cli.asset_roots);
    let animate_joints = cli.animate_joints;
    let show_effects = cli.show_effects;
    let legacy_rig = cli.legacy_rig;
    let shadow_override = cli.shadow_override;
    let texture_sampling = cli.texture_sampling;
    #[cfg(feature = "library-runtime")]
    let library_options = cli.library;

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

    let mut lighting = WorldLighting {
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
    // The source place has no GlobalShadows node, so authored data alone leaves
    // the generic engine pass off. This explicit harness override lets the
    // shadow map be exercised without pretending the place authored it.
    if let Some(enabled) = shadow_override {
        lighting.global_shadows = enabled;
        eprintln!(
            "shadow override: {} (source GlobalShadows was {})",
            if enabled { "enabled" } else { "disabled" },
            map.lighting.global_shadows
        );
    }
    if let Some(sampling) = texture_sampling {
        eprintln!(
            "texture sampling override: mipmap on all compatible scene textures (capabilities {:?}, npot support {:?})",
            sampling.required_capabilities(),
            NpotMipmapSupport::detect()
        );
    }
    let mut textures = TextureVault::new(roots.clone(), texture_sampling);
    let sky_textures = load_sky_textures(map.sky.as_ref(), &mut textures);
    let sky_textures_loaded = sky_textures.iter().filter(|texture| texture.is_some()).count();
    let sky_details = load_sky_details(map.sky.as_ref(), &mut textures);
    let sky = SkyEnvironment::from_lighting_with_assets(
        lighting,
        sky_textures.map(|texture| texture.map(|loaded| loaded.texture())),
        sky_details,
    );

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
    let split = split_render_parts(&map, &scene, lighting);
    let mut static_objects = split.static_objects;
    let mut dynamic_objects = split.dynamic_objects;
    let mut part_render_indices = split.part_render_indices;
    let anchored_part_count = static_objects.len();
    let loose_part_count = dynamic_objects.len();

    let surface = build_surface_overlays(
        &map,
        &scene,
        &mut textures,
        lighting,
        &mut static_objects,
        &mut dynamic_objects,
    );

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
    let rig_view = spawn_legacy_rig_view(
        &mut scene,
        &mut textures,
        &roots,
        lighting,
        start,
        rig_start,
        legacy_rig,
        &mut dynamic_objects,
    );
    let mut rig = rig_view.rig;
    let rig_render_indices = rig_view.render_indices;
    let head_decal_render_index = rig_view.head_decal_render_index;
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
            surface_overlay: false,
            hardware_repeat: false,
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
    #[cfg(feature = "library-runtime")]
    let mut library = match LibraryHarness::load(library_options.as_ref(), player_slot_entity) {
        Ok(library) => library,
        Err(error) => {
            eprintln!("{error}");
            return;
        }
    };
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
        #[cfg(feature = "library-runtime")]
        library.update_input(player_slot_entity, &mut input, Tick(sim_tick));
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
            #[cfg(feature = "library-runtime")]
            library.respawn(player_slot_entity);
        }

        let physics_start = Instant::now();
        let mut physics_steps_this_frame = 0usize;
        while physics_accumulator >= PHYSICS_STEP {
            physics_steps_this_frame += 1;
            #[cfg(feature = "library-runtime")]
            library.step_owner(player_slot_entity, Tick(sim_tick));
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
                #[cfg(feature = "library-runtime")]
                library.preview_action(rig, sim_tick);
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
        #[cfg(feature = "library-runtime")]
        {
            // Equipped authored models are a frame-scoped render append, not
            // persistent body/bookkeeping state.
            let arm_pose = rig.as_ref().and_then(|rig| {
                let arm = rig.parts.iter().find(|part| part.name == "RightArm")?;
                bodies.get(arm.body_index).map(|body| body.motion.pose)
            });
            library.append_equipped_models(
                player_slot_entity,
                arm_pose,
                &mut dynamic_objects,
                lighting,
            );
        }
        for (part_index, part) in loaded_parts.iter().enumerate() {
            let body = &bodies[part.body_index];
            if let Some(render_index) = part_render_indices[part_index] {
                dynamic_objects[render_index].position = body.motion.pose.position;
                dynamic_objects[render_index].rotation = Mat4::from_quat(body.motion.pose.frame.to_quat());
            }
        }
        for (parent_part_index, render_index) in &surface.layer_dynamic {
            let parent = &loaded_parts[*parent_part_index];
            let body = &bodies[parent.body_index];
            dynamic_objects[*render_index].position = body.motion.pose.position;
            dynamic_objects[*render_index].rotation = Mat4::from_quat(body.motion.pose.frame.to_quat());
        }
        for (part_index, render_index) in &surface.pattern_dynamic {
            let part = &loaded_parts[*part_index];
            let body = &bodies[part.body_index];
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
                    surface_overlay: false,
                    hardware_repeat: false,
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
            #[cfg(feature = "library-runtime")]
            let library_line = library.debug_summary();
            #[cfg(not(feature = "library-runtime"))]
            let library_line = String::new();
            let (key_color, fill_color) = lighting.key_fill_colors();
            let light_direction = lighting.light_direction();
            let mouse_behavior = format!("{:?}", mouse_behavior);
            hud::debug_hud_text(&hud::DebugHudArgs {
                physics_ms,
                last_physics_steps: last_physics_steps as u32,
                last_contact_count,
                render_ms,
                frame_dt,
                body_count: bodies.len(),
                constraint_count: constraints.len(),
                static_batch_count: static_batches.len(),
                dynamic_object_count: dynamic_objects.len(),
                ground: &ground,
                seam: &seam,
                library_line: &library_line,
                wish_x: wish.x,
                wish_y: wish.y,
                wish_z: wish.z,
                forward: input.down(Action::Forward),
                left: input.down(Action::Left),
                back: input.down(Action::Back),
                right: input.down(Action::Right),
                camera_left: input.down(Action::CameraLeft),
                camera_right: input.down(Action::CameraRight),
                freecam: freecam_pose.is_some(),
                grounded,
                sky_textures_loaded,
                surface: &surface,
                textures_mipmapped: textures.stats().mipmapped,
                textures_npot_mipmapped: textures.stats().npot_mipmapped,
                textures_source_default: textures.stats().source_default,
                textures_rejected: textures.stats().rejected,
                textures_cached: textures.owned_count(),
                ambient: lighting.ambient,
                key_color,
                fill_color,
                light_direction: [light_direction.x, light_direction.y, light_direction.z],
                brightness: lighting.brightness,
                clock_time: lighting.clock_time,
                geographic_latitude: lighting.geographic_latitude,
                global_shadows: lighting.global_shadows,
                fog_start: lighting.fog_start,
                fog_end: lighting.fog_end,
                occlusion_pop: player_slot.view().occlusion.last_pop,
                local_fade,
                shift_locked,
                mouse_behavior: &mouse_behavior,
                wheel_raw,
                wheel_notches,
                wheel_step,
                zoom: player_slot.view().behavior.zoom,
                rendered_camera_distance: last_rendered_camera_distance,
                wheel_event_count,
            })
        } else {
            String::new()
        };
        if debug_hud && last_debug_log.elapsed().as_secs() >= 1 {
            eprintln!("{}", debug_text);
            last_debug_log = Instant::now();
        }
        draw_text(
            &hud::status_line(&hud::StatusLineArgs {
                map_name: path.file_name().and_then(|name| name.to_str()).unwrap_or("classic map"),
                part_count: map.parts.len(),
                anchored_part_count,
                loose_part_count,
                joint_count,
                skipped_joint_count,
                surface: &surface,
                animated_bindings: demo_bindings.len(),
                effect_count: effects.live_count(),
                skipped_classes: map.skipped_classes.values().sum::<usize>(),
                legacy_rig,
            }),
            12.0,
            screen_height() - 18.0,
            18.0,
            WHITE,
        );
        #[cfg(feature = "library-runtime")]
        if let Some(trace) = library.trace() {
            hud::draw_trace_bar(trace);
        }
        if debug_hud {
            let current_zoom = player_slot.view().behavior.zoom;
            if (current_zoom - last_hud_zoom).abs() > 0.01 {
                zoom_change_count += 1;
                last_hud_zoom = current_zoom;
            }
            #[cfg(feature = "library-runtime")]
            let library_hud = library.hud_suffix();
            #[cfg(not(feature = "library-runtime"))]
            let library_hud = String::new();
            let wheel_hud = hud::wheel_hud_text(&hud::WheelHudArgs {
                player_slot: &player_slot,
                zoom_change_count,
                last_rendered_camera_distance,
                wheel_raw,
                wheel_event_count,
                library_hud: &library_hud,
            });
            hud::draw_wheel_hud(&wheel_hud);
            if debug_wheel {
                eprintln!("hud: {}", wheel_hud);
            }
            hud::draw_debug_text(&debug_text);
        }
        #[cfg(feature = "library-runtime")]
        library.draw_console();
        next_frame().await;
    }
}

// The legacy humanoid is a source-backed compatibility fixture, not Loom's
// character primitive. Allowing the deprecation here keeps that boundary
// visible instead of hiding it behind a wrapper crate.
#![allow(deprecated)]

use macroquad::input::{is_key_pressed, mouse_wheel, KeyCode};
use macroquad::prelude::{
    clear_background, draw_rectangle, draw_text, get_frame_time, is_mouse_button_down,
    mouse_position, next_frame, screen_height, Color, Image, MouseButton, Texture2D, WHITE,
};
use prim_body::Body;
use prim_chunk::{BoxChunk, Chunk, MeshData};
use prim_core::{ComponentStore, RelationId, Tick};
use prim_legacy_humanoid::{
    file_mesh::{head_face_decal, head_mesh_scale, parse_file_mesh_v2, scale_head_mesh},
    LegacyAnimation, LegacyHumanoid, LEGACY_FACE_TEXTURE_ASSET_ID, LEGACY_HEAD_MESH_ASSET_ID,
};
use prim_legacy_import::{import_roblox_xml, resolve_legacy_asset_bytes};
use prim_math::{Mat4, Pose, Quat, Vec3};
use prim_physics::{
    step_world, AxisConstraint, Constraint, ConstraintAxis, ConstraintBinding,
};
use prim_render::{
    bake_static_batches, draw_frame_batched, mesh_from_chunk_lit, mesh_from_textured_surface,
    RenderObject, RenderView, SampledTexture, SkyEnvironment, TextureSampling, WorldLighting,
};
use prim_scene::{load_scene_json, AnimatedRelations, LoadedScene};
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;

const STEP_SECONDS: f32 = 1.0 / 60.0;
const STEP_MICROS: u64 = 16_667;
const GRAVITY: f32 = 196.2;

// The watch is a diagnostic, not an automatic correction. It stays silent while
// the fixture is stable and dumps only the recent window that led to a fault.
const COMPAT_TRACE_TICKS: usize = 120;
const COMPAT_WARMUP_TICKS: u64 = 30;
const COMPAT_REARM_TICKS: u64 = 180;
const COMPAT_ROOT_TILT_COS: f32 = 0.995;
const COMPAT_ROOT_ANGULAR_SPEED: f32 = 0.75;
const COMPAT_VELOCITY_MISMATCH: f32 = 1.0;
const COMPAT_ROOT_HORIZONTAL_SPEED: f32 = 3.0;
const COMPAT_ROOT_HORIZONTAL_DRIFT: f32 = 2.0;
const COMPAT_JOINT_ERROR: f32 = 0.35;
const COMPAT_JOINT_GROWTH: f32 = 0.25;
const COMPAT_FLOOR_TOGGLES: usize = 10;
const COMPAT_BODY_SPEED: f32 = 40.0;

// Manual clip switching is a viewer action, not a source animation event. Ramp
// the new setpoint from the limb's measured angle so switching clips cannot
// inject a full target error into a motor in one tick. Source clip times and
// gameplay motion state are unchanged.
const PREVIEW_TRANSITION_TICKS: u32 = 12;

// A minimal container for the generic solver stores. It is not a substitute
// place file: the viewer only needs an anchored floor and an entity allocator
// before the exact R6 fixture is appended to the same stores.
const VIEWER_SCENE: &str = r#"
<roblox>
  <Item class="Workspace" referent="VIEWER_WORKSPACE">
    <Properties>
      <string name="Name">Workspace</string>
    </Properties>
    <Item class="Part" referent="VIEWER_GROUND">
      <Properties>
        <string name="Name">ViewerGround</string>
        <Vector3 name="size"><X>40</X><Y>1</Y><Z>40</Z></Vector3>
        <CFrame name="CFrame"><X>0</X><Y>-1</Y><Z>0</Z></CFrame>
        <bool name="Anchored">true</bool>
        <bool name="CanCollide">true</bool>
      </Properties>
    </Item>
  </Item>
</roblox>
"#;

const USAGE: &str = "Usage: definition-viewer [--asset-root directory ...] [--clip rest|walk|jump|fall] [--compat-watch]\n\nAsset roots must contain the exact legacy files, for example legacy-assets/12221462.mesh and legacy-assets/12222850.png. Missing files are reported; no substitutes are generated.\n--compat-watch silently records a rolling 120-tick physics trace and dumps it only when tilt, root drift, contact, velocity, or joint setpoint divergence crosses a threshold.";

struct Args {
    roots: Vec<PathBuf>,
    initial_clip: Option<LegacyAnimation>,
    compat_watch: bool,
}

fn parse_args() -> Args {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut roots = Vec::new();
    let mut initial_clip = Some(LegacyAnimation::Walk);
    let mut compat_watch = false;
    let mut index = 0;

    while index < args.len() {
        match args[index].as_str() {
            "--help" | "-h" => {
                println!("{USAGE}");
                std::process::exit(0);
            }
            "--asset-root" | "--content" => {
                let Some(value) = args.get(index + 1) else {
                    eprintln!("{USAGE}");
                    std::process::exit(2);
                };
                roots.push(PathBuf::from(value));
                index += 2;
            }
            "--compat-watch" => {
                compat_watch = true;
                index += 1;
            }
            "--clip" => {
                let Some(value) = args.get(index + 1) else {
                    eprintln!("{USAGE}");
                    std::process::exit(2);
                };
                initial_clip = match value.as_str() {
                    "rest" => None,
                    "walk" => Some(LegacyAnimation::Walk),
                    "jump" => Some(LegacyAnimation::Jump),
                    "fall" => Some(LegacyAnimation::Fall),
                    other => {
                        eprintln!("unknown clip {other:?}");
                        eprintln!("{USAGE}");
                        std::process::exit(2);
                    }
                };
                index += 2;
            }
            other => {
                eprintln!("ignoring unknown argument {other:?}");
                index += 1;
            }
        }
    }

    if roots.is_empty() {
        if let Ok(root) = std::env::var("LOOM_ASSET_ROOT") {
            roots.push(PathBuf::from(root));
        } else {
            roots.push(PathBuf::from("."));
        }
    }

    Args { roots, initial_clip, compat_watch }
}

fn window_conf() -> macroquad::window::Conf {
    use macroquad::miniquad::conf::{LinuxBackend, Platform};

    let backend = match std::env::var("PRIM_LINUX_BACKEND").as_deref() {
        Ok("x11") | Ok("x11-only") => LinuxBackend::X11Only,
        Ok("wayland") | Ok("wayland-only") => LinuxBackend::WaylandOnly,
        Ok("x11-fallback") => LinuxBackend::X11WithWaylandFallback,
        Ok("wayland-fallback") | Err(_) if std::env::var_os("WAYLAND_DISPLAY").is_some() => {
            LinuxBackend::WaylandWithX11Fallback
        }
        _ => LinuxBackend::X11Only,
    };

    macroquad::window::Conf {
        window_title: "Loom Definition Viewer".to_owned(),
        high_dpi: true,
        sample_count: 4,
        platform: Platform {
            linux_backend: backend,
            ..Default::default()
        },
        ..Default::default()
    }
}

/// Keeps every GPU texture owner alive for the run. `Texture2D` values are
/// views; dropping the owner deletes the texture, which would make the face
/// decal black.
struct ViewerTextures {
    roots: Vec<PathBuf>,
    owners: HashMap<String, SampledTexture>,
}

impl ViewerTextures {
    fn new(roots: Vec<PathBuf>) -> Self {
        Self { roots, owners: HashMap::new() }
    }

    fn load_uri(&mut self, uri: &str) -> Option<Texture2D> {
        if let Some(owner) = self.owners.get(uri) {
            return Some(owner.texture());
        }
        let bytes = resolve_legacy_asset_bytes(uri, &self.roots)?;
        let image = Image::from_file_with_format(&bytes, None).ok()?;
        let owner = SampledTexture::new(&image, TextureSampling::default()).ok()?;
        let texture = owner.texture();
        self.owners.insert(uri.to_owned(), owner);
        Some(texture)
    }
}

fn empty_scene() -> LoadedScene {
    let map = import_roblox_xml(VIEWER_SCENE).expect("viewer container scene is valid XML");
    let bytes = map.scene_json_bytes().expect("viewer container scene serializes");
    load_scene_json(&bytes).expect("viewer container scene loads")
}

fn load_head_mesh(roots: &[PathBuf]) -> Option<MeshData> {
    let uri = format!("http://www.roblox.com/asset/?id={LEGACY_HEAD_MESH_ASSET_ID}");
    let bytes = resolve_legacy_asset_bytes(&uri, roots)?;
    let mut mesh = parse_file_mesh_v2(&bytes).ok()?;
    scale_head_mesh(
        &mut mesh,
        head_mesh_scale(Vec3::new(2.0, 1.0, 1.0), Vec3::splat(1.25)),
    );
    Some(mesh)
}

struct RigView {
    part_indices: Vec<usize>,
    decal_index: Option<usize>,
}

fn build_rig_view(
    rig: &LegacyHumanoid,
    head_mesh: Option<&MeshData>,
    face_texture: Option<Texture2D>,
    lighting: WorldLighting,
    objects: &mut Vec<RenderObject>,
) -> RigView {
    let mut part_indices = Vec::with_capacity(rig.parts.len());
    for part in &rig.parts {
        let derived = part
            .source_mesh_asset
            .filter(|id| *id == LEGACY_HEAD_MESH_ASSET_ID)
            .and_then(|_| head_mesh)
            .cloned()
            .unwrap_or_else(|| part.shape.to_mesh());
        let mesh = mesh_from_chunk_lit(&derived, part.color, Quat::IDENTITY, lighting);
        part_indices.push(objects.len());
        objects.push(RenderObject {
            mesh,
            position: Vec3::new(0.0, 0.0, 0.0),
            rotation: Mat4::IDENTITY,
            scale: Vec3::ONE,
            surface_overlay: false,
            hardware_repeat: false,
        });
    }

    let decal_index = match (head_mesh, face_texture) {
        (Some(mesh), Some(texture)) => {
            let decal = head_face_decal(mesh, 0.01);
            if decal.vertices.is_empty() {
                eprintln!("face decal: no UV-mapped cap triangles in exact head mesh");
                None
            } else {
                let index = objects.len();
                objects.push(RenderObject {
                    mesh: mesh_from_textured_surface(
                        &decal,
                        texture,
                        [255, 255, 255],
                        255,
                        Quat::IDENTITY,
                        lighting,
                    ),
                    position: Vec3::new(0.0, 0.0, 0.0),
                    rotation: Mat4::IDENTITY,
                    scale: Vec3::ONE,
                    surface_overlay: false,
                    hardware_repeat: false,
                });
                Some(index)
            }
        }
        _ => None,
    };

    RigView { part_indices, decal_index }
}

fn ground_object(scene: &LoadedScene, lighting: WorldLighting) -> RenderObject {
    let part = &scene.parts[0];
    let body = &scene.bodies[part.body_index];
    let pose = body.motion.pose;
    let mesh = mesh_from_chunk_lit(&body.shape.to_mesh(), [92, 96, 108], Quat::IDENTITY, lighting);
    RenderObject {
        mesh,
        position: pose.position,
        rotation: Mat4::from_quat(pose.frame.to_quat()),
        scale: Vec3::ONE,
        surface_overlay: false,
        hardware_repeat: false,
    }
}

fn clip_line(key: &str, selected: Option<LegacyAnimation>, clip: Option<LegacyAnimation>) -> String {
    let marker = if selected == clip { ">" } else { " " };
    let (label, asset, seconds) = match clip {
        None => ("rest", "no asset".to_owned(), 0.0),
        Some(animation) => {
            let name = match animation {
                LegacyAnimation::Walk => "walk",
                LegacyAnimation::Jump => "jump",
                LegacyAnimation::Fall => "fall",
            };
            (name, animation.asset_id().to_string(), animation.duration_micros() as f32 / 1_000_000.0)
        }
    };
    format!("{marker} [{key}] {label:<5} asset {asset:>10}  {seconds:>6.3}s")
}

fn draw_hud(
    selected: Option<LegacyAnimation>,
    time_micros: u64,
    playing: bool,
    looping: bool,
    mesh_loaded: bool,
    face_loaded: bool,
    orbit_distance: f32,
    root_angular_speed: f32,
    root_heading: f32,
) {
    draw_rectangle(10.0, 10.0, 500.0, 336.0, Color::new(0.015, 0.018, 0.028, 0.78));

    let mut y = 30.0;
    let mut line = |text: &str, size: f32, step: f32| {
        draw_text(text, 22.0, y, size, WHITE);
        y += step;
    };

    line("LOOM DEFINITION VIEWER - legacy R6 humanoid fixture", 18.0, 26.0);
    line("definition space only: placement and world state are not edited here", 14.0, 22.0);
    line(
        &format!(
            "head mesh {LEGACY_HEAD_MESH_ASSET_ID}: {}",
            if mesh_loaded { "loaded" } else { "missing (box fallback, no substitute)" }
        ),
        14.0,
        19.0,
    );
    line(
        &format!(
            "face texture {LEGACY_FACE_TEXTURE_ASSET_ID}: {}",
            if face_loaded { "loaded" } else { "missing (flat color, no substitute)" }
        ),
        14.0,
        24.0,
    );
    line("clips (exact derived KeyframeSequence assets):", 15.0, 21.0);
    line(&clip_line("1", selected, None), 14.0, 19.0);
    line(&clip_line("2", selected, Some(LegacyAnimation::Walk)), 14.0, 19.0);
    line(&clip_line("3", selected, Some(LegacyAnimation::Jump)), 14.0, 19.0);
    line(&clip_line("4", selected, Some(LegacyAnimation::Fall)), 14.0, 24.0);

    let time_text = match selected {
        Some(animation) => format!(
            "time {:.3} / {:.3}s  {}  loop {}",
            time_micros as f32 / 1_000_000.0,
            animation.duration_micros() as f32 / 1_000_000.0,
            if playing { "playing" } else { "paused" },
            if looping { "on" } else { "off" },
        ),
        None => "time n/a (source zero-weight rest)".to_owned(),
    };
    line(&time_text, 14.0, 20.0);
    line(
        &format!(
            "root attitude locked: angular speed {root_angular_speed:.4} rad/s, heading {root_heading:.3} rad"
        ),
        13.0,
        18.0,
    );
    line(
        &format!("camera distance {orbit_distance:.1} studs - left-drag orbit, wheel zoom"),
        14.0,
        20.0,
    );
    line("space play/pause  L loop  left/right scrub  R restart", 14.0, 20.0);
    line("animation writes joint drive targets; physics and relations stay authoritative", 13.0, 18.0);

    draw_text(
        "definition -> derived render view; no game kind, no renderer preset, no substituted asset",
        12.0,
        screen_height() - 16.0,
        13.0,
        WHITE,
    );
}

fn clip_name(clip: Option<LegacyAnimation>) -> &'static str {
    match clip {
        None => "rest",
        Some(LegacyAnimation::Walk) => "walk",
        Some(LegacyAnimation::Jump) => "jump",
        Some(LegacyAnimation::Fall) => "fall",
    }
}

fn body_index_for_entity(scene: &LoadedScene, entity: prim_core::Entity) -> Option<usize> {
    scene
        .parts
        .iter()
        .find(|part| part.entity == entity)
        .map(|part| part.body_index)
}

fn axis_component(vector: Vec3, axis: ConstraintAxis) -> f32 {
    match axis {
        ConstraintAxis::LinearX | ConstraintAxis::AngularX => vector.x,
        ConstraintAxis::LinearY | ConstraintAxis::AngularY => vector.y,
        ConstraintAxis::LinearZ | ConstraintAxis::AngularZ => vector.z,
    }
}

fn viewer_shortest_axis_angle(rotation: Quat) -> (Vec3, f32) {
    if !rotation.is_finite() || rotation.length_squared() <= 1.0e-12 {
        return (Vec3::X, 0.0);
    }
    let mut rotation = rotation.normalize();
    if rotation.w < 0.0 {
        rotation = -rotation;
    }
    rotation.to_axis_angle()
}

fn constraint_axis_value(a: &Body, b: &Body, constraint: &Constraint, axis: ConstraintAxis) -> f32 {
    let anchor_a = a.motion.pose.compose(constraint.source_anchor);
    let anchor_b = b.motion.pose.compose(constraint.target_anchor);
    let rotation_a = anchor_a.frame.to_quat();
    match axis {
        ConstraintAxis::LinearX | ConstraintAxis::LinearY | ConstraintAxis::LinearZ => {
            let local_offset = rotation_a.conjugate() * (anchor_b.position - anchor_a.position);
            axis_component(local_offset, axis)
        }
        ConstraintAxis::AngularX | ConstraintAxis::AngularY | ConstraintAxis::AngularZ => {
            let local_rotation = rotation_a.conjugate() * anchor_b.frame.to_quat();
            let (axis_vector, angle) = viewer_shortest_axis_angle(local_rotation);
            axis_component(axis_vector * angle, axis)
        }
    }
}

fn sample_max_joint_error(rig: &LegacyHumanoid, scene: &LoadedScene) -> (&'static str, f32) {
    let mut best = ("none", 0.0_f32);
    for joint in &rig.joints {
        let Some(relation) = scene.relations.get(joint.relation) else {
            continue;
        };
        let Some(drive) = relation.data.constraint.drives[joint.axis as usize] else {
            continue;
        };
        let Some(source) = body_index_for_entity(scene, relation.source) else {
            continue;
        };
        let Some(target) = body_index_for_entity(scene, relation.target) else {
            continue;
        };
        if source >= scene.bodies.len() || target >= scene.bodies.len() || source == target {
            continue;
        }
        let measured = constraint_axis_value(
            &scene.bodies[source],
            &scene.bodies[target],
            &relation.data.constraint,
            joint.axis,
        );
        let error = (drive.target - measured).abs();
        if error > best.1 {
            best = (joint.name, error);
        }
    }
    best
}

#[derive(Clone, Copy)]
struct PreviewTransitionEntry {
    relation: RelationId,
    axis: ConstraintAxis,
    from: f32,
}

#[derive(Default)]
struct PreviewTransition {
    entries: Vec<PreviewTransitionEntry>,
    elapsed: u32,
}

impl PreviewTransition {
    fn snapshot(rig: &LegacyHumanoid, scene: &LoadedScene) -> Self {
        let mut entries = Vec::new();
        for joint in &rig.joints {
            let Some(relation) = scene.relations.get(joint.relation) else {
                continue;
            };
            let Some(drive) = relation.data.constraint.drives[joint.axis as usize] else {
                continue;
            };
            let _ = drive;
            let Some(source) = body_index_for_entity(scene, relation.source) else {
                continue;
            };
            let Some(target) = body_index_for_entity(scene, relation.target) else {
                continue;
            };
            if source >= scene.bodies.len() || target >= scene.bodies.len() || source == target {
                continue;
            }
            let measured = constraint_axis_value(
                &scene.bodies[source],
                &scene.bodies[target],
                &relation.data.constraint,
                joint.axis,
            );
            if !measured.is_finite() {
                continue;
            }
            entries.push(PreviewTransitionEntry {
                relation: joint.relation,
                axis: joint.axis,
                from: measured,
            });
        }
        Self { entries, elapsed: 0 }
    }

    /// Rewrites only drive targets after `apply_motion`. The ramp starts at the
    /// measured joint angle, so the first transition tick has zero setpoint
    /// error, then approaches the authored clip target quadratically.
    fn apply(&mut self, scene: &mut LoadedScene) {
        if self.entries.is_empty() {
            return;
        }
        let denominator = PREVIEW_TRANSITION_TICKS.saturating_sub(1).max(1);
        let alpha = (self.elapsed as f32 / denominator as f32)
            .clamp(0.0, 1.0)
            .powi(2);
        for entry in &self.entries {
            let Some(relation) = scene.relations.get_mut(entry.relation) else {
                continue;
            };
            let Some(drive) = relation.data.constraint.drives[entry.axis as usize].as_mut() else {
                continue;
            };
            let authored = drive.target;
            drive.target = entry.from + (authored - entry.from) * alpha;
        }
        self.elapsed += 1;
        if self.elapsed >= PREVIEW_TRANSITION_TICKS {
            self.entries.clear();
        }
    }
}

#[derive(Clone, Copy)]
struct CompatSample {
    tick: u64,
    clip: &'static str,
    time_micros: u64,
    transitioning: bool,
    floor_hit: bool,
    contacts: usize,
    root_up_y: f32,
    root_linear_speed: f32,
    root_horizontal_drift: f32,
    root_angular_speed: f32,
    velocity_mismatch: f32,
    max_joint_error: f32,
    max_joint_name: &'static str,
    max_body_speed: f32,
}

fn build_compat_sample(
    tick: u64,
    selected: Option<LegacyAnimation>,
    time_micros: u64,
    transitioning: bool,
    floor_hit: bool,
    contacts: usize,
    rig: &LegacyHumanoid,
    scene: &LoadedScene,
) -> CompatSample {
    let root = scene.bodies[rig.root_body_index].motion;
    let torso_velocity = rig
        .parts
        .iter()
        .find(|part| part.name == "Torso")
        .map(|part| scene.bodies[part.body_index].motion.linear_velocity)
        .unwrap_or(root.linear_velocity);
    let mismatch = root.linear_velocity - torso_velocity;
    let (max_joint_name, max_joint_error) = sample_max_joint_error(rig, scene);
    let mut max_body_speed = 0.0_f32;
    for index in rig.body_indices() {
        if let Some(motion) = scene.bodies.get(index).map(|body| body.motion) {
            max_body_speed = max_body_speed
                .max(motion.linear_velocity.length())
                .max(motion.angular_velocity.length());
        }
    }
    CompatSample {
        tick,
        clip: clip_name(selected),
        time_micros,
        transitioning,
        floor_hit,
        contacts,
        root_up_y: root.pose.frame.up.y,
        root_linear_speed: Vec3::new(root.linear_velocity.x, 0.0, root.linear_velocity.z).length(),
        root_horizontal_drift: Vec3::new(root.pose.position.x, 0.0, root.pose.position.z).length(),
        root_angular_speed: root.angular_velocity.length(),
        velocity_mismatch: Vec3::new(mismatch.x, 0.0, mismatch.z).length(),
        max_joint_error,
        max_joint_name,
        max_body_speed,
    }
}

impl CompatSample {
    fn finite(&self) -> bool {
        [
            self.root_up_y,
            self.root_linear_speed,
            self.root_horizontal_drift,
            self.root_angular_speed,
            self.velocity_mismatch,
            self.max_joint_error,
            self.max_body_speed,
        ]
        .iter()
        .all(|value| value.is_finite())
    }
}

struct CompatWatch {
    enabled: bool,
    samples: VecDeque<CompatSample>,
    floor_toggles: VecDeque<bool>,
    last_floor_hit: Option<bool>,
    last_dump_tick: Option<u64>,
}

impl CompatWatch {
    fn new(enabled: bool) -> Self {
        Self {
            enabled,
            samples: VecDeque::with_capacity(COMPAT_TRACE_TICKS),
            floor_toggles: VecDeque::with_capacity(COMPAT_TRACE_TICKS),
            last_floor_hit: None,
            last_dump_tick: None,
        }
    }

    fn push(&mut self, sample: CompatSample) -> Option<String> {
        if !self.enabled {
            return None;
        }

        let toggled = self.last_floor_hit.is_some_and(|last| last != sample.floor_hit);
        self.floor_toggles.push_back(toggled);
        while self.floor_toggles.len() > 30 {
            self.floor_toggles.pop_front();
        }
        self.last_floor_hit = Some(sample.floor_hit);

        self.samples.push_back(sample);
        while self.samples.len() > COMPAT_TRACE_TICKS {
            self.samples.pop_front();
        }

        let reasons = self.reasons(&sample);
        if reasons.is_empty() || sample.tick < COMPAT_WARMUP_TICKS {
            return None;
        }
        if self
            .last_dump_tick
            .is_some_and(|last| sample.tick.saturating_sub(last) < COMPAT_REARM_TICKS)
        {
            return None;
        }
        self.last_dump_tick = Some(sample.tick);
        Some(self.report(&reasons))
    }

    fn reasons(&self, sample: &CompatSample) -> Vec<&'static str> {
        let mut reasons = Vec::new();
        if !sample.finite() {
            reasons.push("non-finite physics state");
        }
        if sample.root_up_y < COMPAT_ROOT_TILT_COS {
            reasons.push("root tilt");
        }
        if sample.root_linear_speed > COMPAT_ROOT_HORIZONTAL_SPEED {
            reasons.push("root horizontal speed");
        }
        if sample.root_horizontal_drift > COMPAT_ROOT_HORIZONTAL_DRIFT {
            reasons.push("animation-driven root drift");
        }
        if sample.root_angular_speed > COMPAT_ROOT_ANGULAR_SPEED {
            reasons.push("root angular speed");
        }
        if sample.velocity_mismatch > COMPAT_VELOCITY_MISMATCH {
            reasons.push("root/torso XZ velocity mismatch");
        }
        // A setpoint ramp deliberately holds a measured angle while the clip
        // catches up, so its error is not a fault by itself. Trace it with the
        // `ramp` flag, but do not report it unless the same divergence persists
        // outside the ramp.
        if !sample.transitioning && sample.max_joint_error > COMPAT_JOINT_ERROR {
            reasons.push("joint setpoint error");
        }
        if !sample.transitioning {
            if let Some(previous) = self.samples.iter().find(|previous| {
                !previous.transitioning && previous.tick.saturating_add(60) == sample.tick
            }) {
                if sample.max_joint_error > previous.max_joint_error + COMPAT_JOINT_GROWTH
                    && sample.max_joint_error > COMPAT_JOINT_ERROR * 0.5
                {
                    reasons.push("joint setpoint divergence");
                }
            }
        }
        if self.floor_toggles.iter().filter(|toggle| **toggle).count() >= COMPAT_FLOOR_TOGGLES {
            reasons.push("floor contact oscillation");
        }
        if sample.max_body_speed > COMPAT_BODY_SPEED {
            reasons.push("body speed runaway");
        }
        reasons
    }

    fn report(&self, reasons: &[&'static str]) -> String {
        let mut report = format!(
            "definition viewer compat watch tick {}: {}\n",
            self.samples.back().map(|sample| sample.tick).unwrap_or(0),
            reasons.join(", ")
        );
        report.push_str("rolling trace (oldest first):\n");
        for sample in &self.samples {
            report.push_str(&format!(
                "  tick {} clip {} time {}us ramp {} floor {} contacts {} up_y {:.4} root_vxz {:.3} root_xy {:.3} root_w {:.4} mismatch {:.3} joint {}:{:.4} max_v {:.3}\n",
                sample.tick,
                sample.clip,
                sample.time_micros,
                sample.transitioning,
                sample.floor_hit,
                sample.contacts,
                sample.root_up_y,
                sample.root_linear_speed,
                sample.root_horizontal_drift,
                sample.root_angular_speed,
                sample.velocity_mismatch,
                sample.max_joint_name,
                sample.max_joint_error,
                sample.max_body_speed
            ));
        }
        report
    }
}

#[macroquad::main(window_conf)]
async fn main() {
    let args = parse_args();
    let mut compat_watch = CompatWatch::new(args.compat_watch);
    let lighting = WorldLighting::default();
    let sky = SkyEnvironment::from_lighting(lighting);

    let mut textures = ViewerTextures::new(args.roots.clone());
    let head_mesh = load_head_mesh(&args.roots);
    let face_uri = format!("http://www.roblox.com/asset/?id={LEGACY_FACE_TEXTURE_ASSET_ID}");
    let face_texture = textures.load_uri(&face_uri);
    let mesh_loaded = head_mesh.is_some();
    let face_loaded = face_texture.is_some();

    eprintln!("definition viewer: generic legacy R6 humanoid");
    eprintln!(
        "head mesh asset {LEGACY_HEAD_MESH_ASSET_ID}: {}",
        if mesh_loaded { "loaded" } else { "missing; box fallback" }
    );
    eprintln!(
        "face texture asset {LEGACY_FACE_TEXTURE_ASSET_ID}: {}",
        if face_loaded { "loaded" } else { "missing; flat color" }
    );
    eprintln!(
        "animation assets: walk {}, jump {}, fall {}",
        LegacyAnimation::Walk.asset_id(),
        LegacyAnimation::Jump.asset_id(),
        LegacyAnimation::Fall.asset_id()
    );
    eprintln!("definition viewer ready");
    if args.compat_watch {
        eprintln!("compat watch armed: silent 120-tick rolling physics trace");
    }

    let mut scene = empty_scene();
    let ground = ground_object(&scene, lighting);
    let static_batches = bake_static_batches(&[ground]);

    let rig = LegacyHumanoid::spawn(
        &mut scene,
        Pose::from_quat(Vec3::new(0.0, 3.0, 0.0), Quat::IDENTITY),
    );
    let mut rig = rig;

    // Definition inspection holds the root's pitch and roll to the authored
    // upright frame. Only yaw stays free, so a previewed clip cannot tumble the
    // fixture while the viewer is inspecting its exact joint angles. This is a
    // generic two-axis angular constraint against a non-rendered mount, not a
    // character-kind special case in the renderer or solver.
    let upright_body_index = scene.bodies.len();
    let mut upright_body = Body::immovable(Chunk::Box(BoxChunk::cube(1.0))).unwrap();
    upright_body.collision.solve_contacts = false;
    upright_body.collision.queryable = false;
    upright_body.collision.report_overlaps = false;
    scene.bodies.push(upright_body);
    let upright = ConstraintBinding {
        body_a: rig.root_body_index,
        body_b: upright_body_index,
        constraint: Constraint::free(Pose::IDENTITY, Pose::IDENTITY)
            .with_axis(ConstraintAxis::AngularX, AxisConstraint::Locked)
            .with_axis(ConstraintAxis::AngularZ, AxisConstraint::Locked),
    };

    let mut rig_objects = Vec::new();
    let rig_view = build_rig_view(&rig, head_mesh.as_ref(), face_texture, lighting, &mut rig_objects);

    let mut empty_bodies: ComponentStore<Body> = ComponentStore::new();
    let mut rig_values = HashMap::new();
    let mut selected = args.initial_clip;
    let mut last_selected = args.initial_clip;
    let mut transition_pending = false;
    let mut preview_transition = PreviewTransition::default();
    let mut time_micros = 0u64;
    let mut playing = true;
    let mut looping = true;
    let mut tick = 0u64;
    let mut accumulator = 0.0f32;

    let mut yaw = 0.55f32;
    let mut pitch = 0.12f32;
    let mut orbit_distance = 14.0f32;
    let mut last_mouse = (0.0f32, 0.0f32);
    let mut dragging = false;

    loop {
        let frame_dt = get_frame_time().min(0.1);
        accumulator += frame_dt;

        if is_key_pressed(KeyCode::Key1) {
            selected = None;
            time_micros = 0;
            playing = true;
        }
        if is_key_pressed(KeyCode::Key2) {
            selected = Some(LegacyAnimation::Walk);
            time_micros = 0;
            playing = true;
        }
        if is_key_pressed(KeyCode::Key3) {
            selected = Some(LegacyAnimation::Jump);
            time_micros = 0;
            playing = true;
        }
        if is_key_pressed(KeyCode::Key4) {
            selected = Some(LegacyAnimation::Fall);
            time_micros = 0;
            playing = true;
        }
        if is_key_pressed(KeyCode::Space) {
            playing = !playing;
        }
        if is_key_pressed(KeyCode::L) {
            looping = !looping;
        }
        if is_key_pressed(KeyCode::R) {
            time_micros = 0;
            transition_pending = true;
        }
        if is_key_pressed(KeyCode::Left) {
            playing = false;
            time_micros = time_micros.saturating_sub(STEP_MICROS);
        }
        if is_key_pressed(KeyCode::Right) {
            playing = false;
            if let Some(animation) = selected {
                time_micros = (time_micros + STEP_MICROS).min(animation.duration_micros());
            }
        }
        if selected != last_selected {
            transition_pending = true;
            last_selected = selected;
        }

        let mouse = mouse_position();
        if is_mouse_button_down(MouseButton::Left) {
            if dragging {
                yaw -= (mouse.0 - last_mouse.0) * 0.01;
                pitch = (pitch + (mouse.1 - last_mouse.1) * 0.01).clamp(-1.35, 1.35);
            }
            dragging = true;
        } else {
            dragging = false;
        }
        last_mouse = mouse;
        orbit_distance = (orbit_distance - mouse_wheel().1 * 0.6).clamp(6.0, 40.0);

        while accumulator >= STEP_SECONDS {
            let mut loop_wrapped = false;
            match selected {
                Some(animation) => {
                    if playing {
                        let duration = animation.duration_micros();
                        time_micros += STEP_MICROS;
                        if time_micros >= duration {
                            if looping {
                                time_micros %= duration;
                                loop_wrapped = true;
                            } else {
                                time_micros = duration;
                                playing = false;
                            }
                        }
                    }
                    // A loop seam is the same setpoint discontinuity as a manual
                    // clip switch: the last keyframe and first keyframe can be
                    // far apart. Ramp it from the measured angle too, instead of
                    // letting a repeating preview inject a motor impulse every
                    // cycle.
                    if transition_pending || loop_wrapped {
                        preview_transition = PreviewTransition::snapshot(&rig, &scene);
                        transition_pending = false;
                    }
                    rig.preview_animation(animation, time_micros);
                }
                None => {
                    if transition_pending {
                        preview_transition = PreviewTransition::snapshot(&rig, &scene);
                        transition_pending = false;
                    }
                    rig.reset_motion();
                }
            }

            let speed = if selected.is_some() { 1.0 } else { 0.0 };
            rig.apply_motion(
                Tick(tick),
                60,
                speed,
                &mut empty_bodies,
                &mut AnimatedRelations(&mut scene.relations),
                &mut rig_values,
            )
            .unwrap_or_else(|error| {
                eprintln!("definition viewer animation failed: {error}");
                std::process::exit(1);
            });
            preview_transition.apply(&mut scene);

            // The source fixture's feet are non-colliding; the gameplay ground
            // servo holds the visible assembly at the authored floor altitude.
            // Use that same source-shaped support here so definition inspection
            // does not sink until the solid torso touches the floor. No motion
            // state advances: `preview_animation` still owns the clip clock.
            let floor_hit = rig.floor_ray(&scene.bodies).is_some();
            rig.service_motion(&mut scene.bodies, Vec3::ZERO, floor_hit);

            let mut constraints = scene.constraint_bindings();
            constraints.push(upright);
            let contacts = step_world(
                &mut scene.bodies,
                &constraints,
                STEP_SECONDS,
                Vec3::new(0.0, -GRAVITY, 0.0),
                8,
            );
            rig.stabilize_assembly(&mut scene.bodies);

            if args.compat_watch {
                let sample = build_compat_sample(
                    tick,
                    selected,
                    time_micros,
                    !preview_transition.entries.is_empty(),
                    floor_hit,
                    contacts.len(),
                    &rig,
                    &scene,
                );
                if let Some(report) = compat_watch.push(sample) {
                    eprint!("{report}");
                }
            }

            tick += 1;
            accumulator -= STEP_SECONDS;
        }

        for (part, render_index) in rig.parts.iter().zip(&rig_view.part_indices) {
            let pose = scene.bodies[part.body_index].motion.pose;
            rig_objects[*render_index].position = pose.position;
            rig_objects[*render_index].rotation = Mat4::from_quat(pose.frame.to_quat());
        }
        if let Some(decal_index) = rig_view.decal_index {
            if let Some(head) = rig.parts.iter().find(|part| part.name == "Head") {
                let pose = scene.bodies[head.body_index].motion.pose;
                rig_objects[decal_index].position = pose.position;
                rig_objects[decal_index].rotation = Mat4::from_quat(pose.frame.to_quat());
            }
        }

        let target = rig
            .parts
            .iter()
            .find(|part| part.name == "Torso")
            .map(|part| scene.bodies[part.body_index].motion.pose.position)
            .unwrap_or_else(|| Vec3::new(0.0, 3.0, 0.0));
        let horizontal = orbit_distance * pitch.cos();
        let camera_position = Vec3::new(
            target.x + horizontal * yaw.sin(),
            target.y + orbit_distance * pitch.sin(),
            target.z + horizontal * yaw.cos(),
        );
        let view = RenderView::perspective(camera_position, target, 55.0);

        let sky_rgb = lighting.sky_color();
        clear_background(Color::new(sky_rgb[0], sky_rgb[1], sky_rgb[2], 1.0));
        draw_frame_batched(&view, &static_batches, &rig_objects, lighting, &sky);

        let root_motion = &scene.bodies[rig.root_body_index].motion;
        let root_angular_speed = root_motion.angular_velocity.length();
        let root_forward = root_motion.pose.frame.forward;
        let root_heading = root_forward.x.atan2(-root_forward.z);
        if root_motion.pose.frame.up.y < 0.8 {
            eprintln!(
                "definition viewer root tilt at tick {tick}: up {:?}, forward {:?}, angular {:?}",
                root_motion.pose.frame.up,
                root_forward,
                root_motion.angular_velocity
            );
        }

        draw_hud(
            selected,
            time_micros,
            playing,
            looping,
            mesh_loaded,
            face_loaded,
            orbit_distance,
            root_angular_speed,
            root_heading,
        );

        next_frame().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stable_sample(tick: u64) -> CompatSample {
        CompatSample {
            tick,
            clip: "walk",
            time_micros: tick * STEP_MICROS,
            transitioning: false,
            floor_hit: true,
            contacts: 2,
            root_up_y: 1.0,
            root_linear_speed: 0.0,
            root_horizontal_drift: 0.0,
            root_angular_speed: 0.0,
            velocity_mismatch: 0.0,
            max_joint_error: 0.01,
            max_joint_name: "LeftLeg",
            max_body_speed: 0.1,
        }
    }

    #[test]
    fn compat_watch_stays_silent_for_stable_samples() {
        let mut watch = CompatWatch::new(true);
        for tick in 0..100 {
            assert!(watch.push(stable_sample(tick)).is_none());
        }
    }

    #[test]
    fn compat_watch_dumps_recent_trace_on_tilt() {
        let mut watch = CompatWatch::new(true);
        for tick in 0..50 {
            assert!(watch.push(stable_sample(tick)).is_none());
        }
        let mut bad = stable_sample(50);
        bad.root_up_y = 0.8;
        let report = watch.push(bad).expect("tilt should arm the trace dump");
        assert!(report.contains("root tilt"));
        assert!(report.contains("rolling trace (oldest first)"));
        assert!(report.contains("tick 0 clip walk"));
    }

    #[test]
    fn compat_watch_detects_animation_driven_root_drift() {
        let mut watch = CompatWatch::new(true);
        for tick in 0..50 {
            assert!(watch.push(stable_sample(tick)).is_none());
        }
        let mut bad = stable_sample(50);
        bad.root_horizontal_drift = 3.0;
        let report = watch.push(bad).expect("root drift should arm the trace dump");
        assert!(report.contains("animation-driven root drift"));
        assert!(report.contains("root_xy 3.000"));
    }

    #[test]
    fn compat_watch_detects_contact_oscillation() {
        let mut watch = CompatWatch::new(true);
        for tick in 0..50 {
            let mut sample = stable_sample(tick);
            sample.floor_hit = tick % 2 == 0;
            if tick < 30 {
                assert!(watch.push(sample).is_none());
            } else if let Some(report) = watch.push(sample) {
                assert!(report.contains("floor contact oscillation"));
                return;
            }
        }
        panic!("oscillation should arm the trace dump");
    }

    #[test]
    fn compat_watch_ignores_joint_error_during_a_setpoint_ramp() {
        let mut watch = CompatWatch::new(true);
        for tick in 0..60 {
            let mut sample = stable_sample(tick);
            sample.transitioning = true;
            sample.max_joint_error = 1.5;
            assert!(watch.push(sample).is_none());
        }
    }

    #[test]
    fn compat_watch_disabled_never_reports() {
        let mut watch = CompatWatch::new(false);
        let mut bad = stable_sample(90);
        bad.root_up_y = 0.1;
        bad.max_joint_error = 3.0;
        assert!(watch.push(bad).is_none());
    }

    fn authored_drive_key(rig: &LegacyHumanoid, scene: &LoadedScene) -> (RelationId, ConstraintAxis) {
        for joint in &rig.joints {
            let has_drive = scene
                .relations
                .get(joint.relation)
                .and_then(|relation| relation.data.constraint.drives[joint.axis as usize])
                .is_some();
            if has_drive {
                return (joint.relation, joint.axis);
            }
        }
        panic!("legacy fixture must have at least one animated drive");
    }

    fn set_drive_target(scene: &mut LoadedScene, relation: RelationId, axis: ConstraintAxis, target: f32) {
        let relation_data = scene
            .relations
            .get_mut(relation)
            .expect("drive relation exists");
        relation_data.data.constraint.drives[axis as usize]
            .as_mut()
            .expect("drive exists")
            .target = target;
    }

    fn drive_target(scene: &LoadedScene, relation: RelationId, axis: ConstraintAxis) -> f32 {
        scene
            .relations
            .get(relation)
            .and_then(|relation| relation.data.constraint.drives[axis as usize])
            .expect("drive exists")
            .target
    }

    #[test]
    fn preview_transition_starts_at_the_measured_joint_angle() {
        let mut scene = empty_scene();
        let rig = LegacyHumanoid::spawn(&mut scene, Pose::IDENTITY);
        let (relation, axis) = authored_drive_key(&rig, &scene);
        let from = {
            let relation_data = scene.relations.get(relation).expect("drive relation exists");
            constraint_axis_value(
                &scene.bodies[body_index_for_entity(&scene, relation_data.source).unwrap()],
                &scene.bodies[body_index_for_entity(&scene, relation_data.target).unwrap()],
                &relation_data.data.constraint,
                axis,
            )
        };
        let mut transition = PreviewTransition::snapshot(&rig, &scene);
        set_drive_target(&mut scene, relation, axis, from + 1.5);

        transition.apply(&mut scene);
        let first = drive_target(&scene, relation, axis);
        assert!(
            (first - from).abs() < 1.0e-6,
            "first transition tick must preserve the measured angle"
        );

        for _ in 1..PREVIEW_TRANSITION_TICKS {
            set_drive_target(&mut scene, relation, axis, from + 1.5);
            transition.apply(&mut scene);
        }
        let final_target = drive_target(&scene, relation, axis);
        assert!(
            (final_target - (from + 1.5)).abs() < 1.0e-6,
            "transition must finish on the authored target"
        );
    }
}

//! The first render backend: macroquad.

pub use macroquad;

use macroquad::prelude::{
    draw_mesh, gl_use_default_material, gl_use_material, load_material, set_camera,
    set_default_camera, vec3, Camera3D, Material, MaterialParams, ShaderSource, Texture2D,
    UniformDesc, UniformType, Vertex, WHITE,
};
use macroquad::window::get_internal_gl;
use macroquad::window::miniquad::{Backend, BlendFactor, BlendState, BlendValue, Comparison, Equation, PipelineParams};
use prim_chunk::MeshData;
use prim_math::{Mat4, Quat, Vec3, Vec4};
use std::cell::RefCell;

/// macroquad 0.4's default per-draw-call capacities. A batch larger than these
/// is silently clamped by `geometry()`, which drops the tail of the mesh. Keep
/// baked batches inside the defaults so the renderer is correct without an
/// application-specific `Conf` override.
const MAX_DRAW_CALL_VERTICES: usize = 10_000;
const MAX_DRAW_CALL_INDICES: usize = 5_000;

thread_local! {
    static WHITE_TEXTURE: RefCell<Option<Texture2D>> = const { RefCell::new(None) };
    static FOG_MATERIAL: RefCell<Option<Material>> = const { RefCell::new(None) };
    static TRANSPARENT_FOG_MATERIAL: RefCell<Option<Material>> = const { RefCell::new(None) };
    static SKY_MATERIAL: RefCell<Option<Material>> = const { RefCell::new(None) };
    static CELESTIAL_MATERIAL: RefCell<Option<Material>> = const { RefCell::new(None) };
    static STAR_MATERIAL: RefCell<Option<Material>> = const { RefCell::new(None) };
}

pub struct RenderView {
    pub position: Vec3,
    pub forward: Vec3,
    pub up: Vec3,
    pub fov_y_radians: f32,
}

/// Backend-neutral rendering view of authored legacy Lighting state.
///
/// The key/fill model is traced from `RenderView::presetLighting()` and
/// `shaders/source/default.hlsl`: `ambient + saturate(n·L)*key +
/// max(-n·L,0)*fill`, with key/fill from the clock-driven light color. Nothing
/// here is a renderer-specific Lighting class.
#[derive(Clone, Copy, Debug)]
pub struct WorldLighting {
    pub ambient: [f32; 3],
    pub outdoor_ambient: [f32; 3],
    /// Retained `SpotLightV9` provenance, not the key light color.
    pub spot_light_color: [f32; 3],
    pub brightness: f32,
    pub clock_time: f32,
    pub geographic_latitude: f32,
    pub color_shift_top: [f32; 3],
    pub color_shift_bottom: [f32; 3],
    pub global_shadows: bool,
    pub fog_color: [f32; 3],
    pub fog_start: f32,
    pub fog_end: f32,
}

impl Default for WorldLighting {
    fn default() -> Self {
        Self {
            ambient: [0.5; 3],
            outdoor_ambient: [0.5; 3],
            spot_light_color: [0.75; 3],
            brightness: 1.0,
            clock_time: 14.0,
            geographic_latitude: 41.7333,
            color_shift_top: [0.0; 3],
            color_shift_bottom: [0.0; 3],
            global_shadows: false,
            fog_color: [0.75; 3],
            fog_start: 0.0,
            fog_end: 100_000.0,
        }
    }
}

impl WorldLighting {
    /// Surface-to-light direction from `LightingParameters::setTime()`. The
    /// date-dependent solar term is unavailable from a place's TimeOfDay, so
    /// the day-of-year offset is the source epoch default (0).
    pub fn light_direction(self) -> Vec3 {
        source_light_direction(self.clock_time, self.geographic_latitude)
    }

    /// The key and fill colors set by `RenderView::presetLighting()`.
    pub fn key_fill_colors(self) -> ([f32; 3], [f32; 3]) {
        let hour = self.clock_time.rem_euclid(24.0);
        let brightness = self.brightness.clamp(0.05, 5.0);
        let key_base = source_light_color(hour).map(|channel| channel * 0.9 * brightness);
        let fill_base = key_base.map(|channel| channel * 0.4);
        let key = add_color_chroma(key_base, self.color_shift_top);
        let fill = add_color_chroma(fill_base, self.color_shift_bottom);
        (key.map(|channel| channel.min(1.0)), fill.map(|channel| channel.min(1.0)))
    }

    /// Source default shader diffuse term before albedo multiplication.
    pub fn illumination(self, normal: Vec3) -> [f32; 3] {
        let ndotl = normal.dot(self.light_direction());
        let (key, fill) = self.key_fill_colors();
        let ambient = if self.global_shadows {
            std::array::from_fn(|channel| self.ambient[channel].max(self.outdoor_ambient[channel]))
        } else {
            self.ambient
        };
        let positive = ndotl.max(0.0);
        let negative = (-ndotl).max(0.0);
        std::array::from_fn(|channel| {
            (ambient[channel] + positive * key[channel] + negative * fill[channel]).clamp(0.0, 1.0)
        })
    }

    /// Derived procedural sky palette. Authored cubemap faces replace it in
    /// `SkyEnvironment` without changing this object-lighting model.
    pub fn sky_color(self) -> [f32; 3] {
        let keys = [
            (0.0, [0.025, 0.035, 0.10]), (5.0, [0.10, 0.10, 0.20]),
            (6.0, [0.62, 0.31, 0.20]), (8.0, [0.34, 0.61, 0.88]),
            (14.0, [0.38, 0.68, 0.94]), (17.0, [0.85, 0.42, 0.24]),
            (19.0, [0.10, 0.09, 0.19]), (24.0, [0.025, 0.035, 0.10]),
        ];
        let hour = self.clock_time.rem_euclid(24.0);
        for pair in keys.windows(2) {
            if hour >= pair[0].0 && hour <= pair[1].0 {
                let t = (hour - pair[0].0) / (pair[1].0 - pair[0].0);
                return std::array::from_fn(|i| pair[0].1[i] * (1.0 - t) + pair[1].1[i] * t);
            }
        }
        keys[0].1
    }
}

/// A camera-centered six-face environment. Its procedural colors are a
/// derived sky source; authored cubemap faces can replace it without changing
/// the camera or object renderer.
pub struct SkyEnvironment {
    faces: Vec<macroquad::models::Mesh>,
    sun: Option<Texture2D>,
    moon: Option<Texture2D>,
    stars: Vec<(Vec3, f32, [f32; 3])>,
    show_celestial_bodies: bool,
    sun_size: f32,
    moon_size: f32,
}

pub struct SkyDetails {
    pub sun: Option<Texture2D>,
    pub moon: Option<Texture2D>,
    pub show_celestial_bodies: bool,
    pub star_count: u32,
    pub sun_angular_size: f32,
    pub moon_angular_size: f32,
}

impl Default for SkyDetails {
    fn default() -> Self {
        Self { sun: None, moon: None, show_celestial_bodies: true, star_count: 3000, sun_angular_size: 21.0, moon_angular_size: 11.0 }
    }
}

impl SkyEnvironment {
    pub fn from_lighting(lighting: WorldLighting) -> Self {
        Self::from_lighting_with_faces(lighting, [None, None, None, None, None, None])
    }

    pub fn from_lighting_with_faces(lighting: WorldLighting, textures: [Option<Texture2D>; 6]) -> Self {
        Self::from_lighting_with_assets(lighting, textures, SkyDetails::default())
    }

    pub fn from_lighting_with_assets(lighting: WorldLighting, textures: [Option<Texture2D>; 6], details: SkyDetails) -> Self {
        const GRID: usize = 16;
        const RADIUS: f32 = 5_000.0;
        let top = lighting.sky_color();
        let warm = sunset_strength(lighting.clock_time);
        let day = (1.0 - night_strength(lighting.clock_time)).clamp(0.0, 1.0);
        let day_horizon = [0.62, 0.76, 0.91];
        let warm_horizon = [1.0, 0.48, 0.24];
        let night_horizon = [0.025, 0.035, 0.10];
        let horizon = mix_color(mix_color(night_horizon, day_horizon, day), warm_horizon, warm);
        let ground = mix_color([0.012, 0.018, 0.035], horizon, day * 0.75);
        // Roblox order: Back, Down, Front, Left, Right, Up.
        let face_frames = [
            (Vec3::Z, Vec3::X, Vec3::Y), (Vec3::NEG_Y, Vec3::X, Vec3::Z),
            (Vec3::NEG_Z, Vec3::NEG_X, Vec3::Y), (Vec3::NEG_X, Vec3::Z, Vec3::Y),
            (Vec3::X, Vec3::NEG_Z, Vec3::Y), (Vec3::Y, Vec3::X, Vec3::NEG_Z),
        ];
        let white = shared_white_texture();
        let mut faces = Vec::with_capacity(6);
        for (face_index, (normal, right, up)) in face_frames.into_iter().enumerate() {
            let mut vertices = Vec::new();
            let mut indices = Vec::new();
            for y in 0..=GRID {
                for x in 0..=GRID {
                    let du = x as f32 / GRID as f32 * 2.0 - 1.0;
                    let dv = y as f32 / GRID as f32 * 2.0 - 1.0;
                    // Texture UVs must stay in [0, 1]: macroquad's default
                    // sampler clamps out-of-range coordinates to the edge,
                    // which smears the fallback sky into a flat blue blur.
                    let u = x as f32 / GRID as f32;
                    let v = y as f32 / GRID as f32;
                    let direction = (normal + right * du + up * dv).normalize_or_zero();
                    let color = if direction.y >= 0.0 {
                        mix_color(horizon, top, smoothstep(direction.y * 1.3))
                    } else {
                        mix_color(ground, horizon, smoothstep(direction.y + 1.0))
                    };
                    let color = if textures[face_index].is_some() { [1.0; 3] } else { color };
                    let color = macroquad::prelude::Color::new(color[0], color[1], color[2], 1.0);
                    let point = direction * RADIUS;
                    vertices.push(Vertex::new(point.x, point.y, point.z, u, v, color.into()));
                }
            }
            for y in 0..GRID {
                for x in 0..GRID {
                    let a = (y * (GRID + 1) + x) as u16;
                    let b = a + 1;
                    let c = a + (GRID + 1) as u16;
                    let d = c + 1;
                    indices.extend_from_slice(&[a, b, d, a, d, c]);
                }
            }
            faces.push(macroquad::models::Mesh {
                vertices,
                indices,
                texture: Some(textures[face_index].clone().unwrap_or_else(|| white.clone())),
            });
        }
        let stars = make_stars(details.star_count);
        Self {
            faces,
            sun: details.sun,
            moon: details.moon,
            stars,
            show_celestial_bodies: details.show_celestial_bodies,
            sun_size: 500.0 * (details.sun_angular_size / 21.0).clamp(0.1, 4.0),
            moon_size: 250.0 * (details.moon_angular_size / 11.0).clamp(0.1, 4.0),
        }
    }

    /// Fallback for callers that have no separate sky/celestial/star pipeline.
    fn draw_at(&self, view: &RenderView, lighting: WorldLighting) {
        self.draw_skybox(view, lighting);
        self.draw_celestial(view, lighting);
        self.draw_stars(view, lighting);
    }

    fn draw_skybox(&self, view: &RenderView, _lighting: WorldLighting) {
        let center = view.position;
        for face in &self.faces {
            let vertices = face.vertices.iter().map(|vertex| {
                Vertex::new(vertex.position.x + center.x, vertex.position.y + center.y, vertex.position.z + center.z,
                    vertex.uv.x, vertex.uv.y, vertex.color.into())
            }).collect();
            draw_mesh(&macroquad::models::Mesh { vertices, indices: face.indices.clone(), texture: face.texture.clone() });
        }
    }

    fn draw_celestial(&self, view: &RenderView, lighting: WorldLighting) {
        if !self.show_celestial_bodies {
            return;
        }
        let center = view.position;
        let sun_direction = lighting.light_direction();
        if let Some(texture) = &self.sun {
            // `Sky.cpp:270-278` sets the sun color from the solar elevation and
            // draws the additive sun quad three times. Additive blending makes
            // the JPEG's black surround contribute nothing; alpha blending
            // would leave a black square because those pixels are opaque black.
            let tint = ((sun_direction.y + 0.1) * 10.0).clamp(0.0, 1.0) * 0.8;
            for _ in 0..3 {
                draw_billboard(center + sun_direction * 2_500.0, view, self.sun_size,
                    [tint, tint * 0.96, tint * 0.82, 1.0], texture);
            }
        }
        if let Some(texture) = &self.moon {
            let night = night_strength(lighting.clock_time);
            draw_billboard(center - sun_direction * 2_500.0, view, self.moon_size,
                [0.64 * night, 0.73 * night, night, 1.0], texture);
        }
    }

    fn draw_stars(&self, view: &RenderView, lighting: WorldLighting) {
        let star_alpha = night_strength(lighting.clock_time);
        if star_alpha <= 0.0 || self.stars.is_empty() {
            return;
        }
        let center = view.position;
        let mut vertices = Vec::with_capacity(self.stars.len() * 4);
        let mut indices = Vec::with_capacity(self.stars.len() * 6);
        let right = view.forward.cross(view.up).normalize_or_zero();
        let up = right.cross(view.forward).normalize_or_zero();
        for (direction, intensity, color) in &self.stars {
            let half = 2.0;
            let point = center + *direction * 2_500.0;
            let rgba = macroquad::prelude::Color::new(color[0], color[1], color[2], intensity * star_alpha);
            let base = vertices.len() as u16;
            for (offset, uv) in [
                (-right - up, (0.0, 1.0)), (-right + up, (0.0, 0.0)),
                (right + up, (1.0, 0.0)), (right - up, (1.0, 1.0)),
            ] {
                let pos = point + offset * half;
                vertices.push(Vertex::new(pos.x, pos.y, pos.z, uv.0, uv.1, rgba));
            }
            indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
        }
        draw_mesh(&macroquad::models::Mesh { vertices, indices, texture: Some(shared_white_texture()) });
    }
}

fn draw_billboard(center: Vec3, view: &RenderView, size: f32, tint: [f32; 4], texture: &Texture2D) {
    let right = view.forward.cross(view.up).normalize_or_zero();
    let up = right.cross(view.forward).normalize_or_zero();
    let half = size * 0.5;
    let corners = [center - right * half - up * half, center - right * half + up * half,
        center + right * half + up * half, center + right * half - up * half];
    let color = macroquad::prelude::Color::new(tint[0], tint[1], tint[2], tint[3]);
    let vertices = corners.into_iter().zip([(0.0, 1.0), (0.0, 0.0), (1.0, 0.0), (1.0, 1.0)])
        .map(|(point, uv)| Vertex::new(point.x, point.y, point.z, uv.0, uv.1, color)).collect();
    draw_mesh(&macroquad::models::Mesh { vertices, indices: vec![0, 1, 2, 0, 2, 3], texture: Some(texture.clone()) });
}

fn make_stars(requested: u32) -> Vec<(Vec3, f32, [f32; 3])> {
    let count = requested.min(16_000) as usize;
    let mut state = 0xA341_316Cu32;
    let mut next = || {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        state as f32 / u32::MAX as f32
    };
    (0..count).map(|_| {
        let y = next() * 2.0 - 1.0;
        let angle = next() * std::f32::consts::TAU;
        let radial = (1.0 - y * y).sqrt();
        let direction = Vec3::new(radial * angle.cos(), y, radial * angle.sin());
        let intensity = 0.25 + next() * 0.65;
        let hue = next();
        let color = if hue < 0.15 { [1.0, 0.80, 0.70] }
            else if hue < 0.55 { [1.0, 1.0, 1.0] }
            else if hue < 0.80 { [0.70, 0.80, 1.0] }
            else { [0.75, 0.50, 1.0] };
        (direction, intensity * intensity, color)
    }).collect()
}

fn mix_color(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    std::array::from_fn(|i| a[i] * (1.0 - t) + b[i] * t)
}

fn smoothstep(value: f32) -> f32 {
    let t = value.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn sunset_strength(clock_time: f32) -> f32 {
    let hour = clock_time.rem_euclid(24.0);
    let dawn = (1.0 - ((hour - 6.5) / 1.5).abs()).clamp(0.0, 1.0);
    let dusk = (1.0 - ((hour - 17.5) / 1.5).abs()).clamp(0.0, 1.0);
    dawn.max(dusk)
}

fn night_strength(clock_time: f32) -> f32 {
    let hour = clock_time.rem_euclid(24.0);
    if hour < 5.0 { 1.0 }
    else if hour < 7.0 { 1.0 - (hour - 5.0) / 2.0 }
    else if hour < 18.0 { 0.0 }
    else if hour < 20.0 { (hour - 18.0) / 2.0 }
    else { 1.0 }
}

impl RenderView {
    pub fn perspective(position: Vec3, target: Vec3, fov_deg: f32) -> Self {
        let forward = (target - position).normalize_or_zero();
        Self {
            position,
            forward,
                up: Vec3::Y,
                fov_y_radians: fov_deg.to_radians(),
        }
    }
}

pub struct RenderObject {
    pub mesh: macroquad::models::Mesh,
    pub position: Vec3,
    pub rotation: Mat4,
    pub scale: Vec3,
}

/// A world-space mesh baked once from static render objects.
pub struct BakedBatch {
    pub mesh: macroquad::models::Mesh,
    /// Textured surface marks and translucent parts draw in the alpha pass.
    pub transparent: bool,
    /// World-space centroid used to sort translucent batches back-to-front.
    pub center: Vec3,
}

enum TransparentItem<'a> {
    Batch(&'a BakedBatch),
    Dynamic(&'a RenderObject),
}

impl TransparentItem<'_> {
    fn distance_squared(&self, eye: Vec3) -> f32 {
        let center = match self {
            Self::Batch(batch) => batch.center,
            Self::Dynamic(object) => object.position,
        };
        (center - eye).length_squared()
    }
}

impl RenderObject {
    pub fn transform_matrix(&self) -> Mat4 {
        Mat4::from_translation(self.position)
        * self.rotation
        * Mat4::from_scale(self.scale)
    }
}

pub fn draw_frame(view: &RenderView, objects: &[RenderObject]) {
    set_view(view);

    for obj in objects {
        draw_dynamic_object(obj);
    }

    set_default_camera();
}

/// Transform static geometry into world space once and combine it into mesh
/// batches that fit both macroquad's 16-bit indices and its default draw-call
/// vertex/index capacities.
pub fn bake_static_batches(objects: &[RenderObject]) -> Vec<BakedBatch> {
    let mut batches = Vec::new();
    let mut vertices = Vec::new();
    let mut indices = Vec::new();
    let mut texture = None;
    let mut transparent = false;

    for object in objects {
        let object_vertices = object.mesh.vertices.len();
        if object_vertices > u16::MAX as usize + 1 {
            continue;
        }
        let object_transparent = object_is_transparent(object);
        let same_texture = match (&texture, &object.mesh.texture) {
            (Some(current), Some(next)) => current == next,
            (None, None) => true,
            _ => false,
        };
        let object_indices = object.mesh.indices.len();
        if !vertices.is_empty()
            && (object_transparent != transparent
                || !same_texture
                || vertices.len() + object_vertices > MAX_DRAW_CALL_VERTICES
                || indices.len() + object_indices > MAX_DRAW_CALL_INDICES)
        {
            flush_batch(
                &mut batches,
                &mut vertices,
                &mut indices,
                &mut texture,
                transparent,
            );
        }
        transparent = object_transparent;
        let base = vertices.len() as u32;
        let transform = object.transform_matrix();
        for vertex in &object.mesh.vertices {
            let position = transform * Vec4::new(vertex.position.x, vertex.position.y, vertex.position.z, 1.0);
            vertices.push(Vertex::new(position.x, position.y, position.z, vertex.uv.x, vertex.uv.y, vertex.color.into()));
        }
        for &index in &object.mesh.indices {
            indices.push((base + index as u32) as u16);
        }
        if texture.is_none() {
            texture = object.mesh.texture.clone();
        }
    }
    flush_batch(
        &mut batches,
        &mut vertices,
        &mut indices,
        &mut texture,
        transparent,
    );
    batches
}

fn object_is_transparent(object: &RenderObject) -> bool {
    // Every derived chunk mesh carries the renderer's 1x1 white texture so a
    // single shader can sample `Texture`. That is not an authored surface mark:
    // only a real texture or a non-opaque vertex alpha belongs in the alpha
    // pass. Treating the white placeholder as transparent drew back faces over
    // front faces and made ordinary parts look inside-out.
    let has_authored_texture = object
        .mesh
        .texture
        .as_ref()
        .is_some_and(|texture| !is_white_placeholder(texture));
    has_authored_texture
        || object
            .mesh
            .vertices
            .iter()
            .any(|vertex| vertex.color[3] < 255)
}

/// Draw baked static batches and transform only the dynamic objects each
/// frame. This keeps large authored maps out of the per-frame CPU path.
pub fn draw_frame_batched(view: &RenderView, batches: &[BakedBatch], dynamic: &[RenderObject], lighting: WorldLighting, sky: &SkyEnvironment) {
    set_view(view);
    if let (Some(opaque), Some(translucent), Some(sky_shader), Some(celestial), Some(stars)) =
        (fog_material(), transparent_fog_material(), sky_material(), celestial_material(), star_material())
    {
        // Source Sky.cpp renders the sky dome with no blending, sun/moon with
        // additive blending, and stars with alpha blending. Splitting the
        // passes is also what removes the opaque black border in the JPEG
        // celestial textures: additive black contributes nothing.
        set_view(view);
        gl_use_material(&sky_shader);
        set_sky_uniforms(&sky_shader, view);
        sky.draw_skybox(view, lighting);

        gl_use_material(&celestial);
        set_sky_uniforms(&celestial, view);
        sky.draw_celestial(view, lighting);

        gl_use_material(&stars);
        set_sky_uniforms(&stars, view);
        sky.draw_stars(view, lighting);

        gl_use_material(&opaque);
        set_fog_uniforms(&opaque, view, lighting);
        for batch in batches.iter().filter(|batch| !batch.transparent) {
            draw_mesh(&batch.mesh);
        }
        for object in dynamic.iter().filter(|object| !object_is_transparent(object)) {
            draw_dynamic_object(object);
        }

        // Source transparent surfaces are alpha blended after opaque geometry.
        // Miniquad's GL backend disables depth testing entirely whenever a
        // pipeline has depth writes off, so an on-top alpha pass cannot be
        // expressed directly. Keep depth writes on for this material and sort
        // every translucent item back-to-front: opaque geometry still occludes
        // correctly, and nearer transparent layers blend over farther ones.
        gl_use_material(&translucent);
        set_fog_uniforms(&translucent, view, lighting);
        let mut transparent_items: Vec<TransparentItem> = batches
            .iter()
            .filter(|batch| batch.transparent)
            .map(TransparentItem::Batch)
            .chain(
                dynamic
                    .iter()
                    .filter(|object| object_is_transparent(object))
                    .map(TransparentItem::Dynamic),
            )
            .collect();
        transparent_items.sort_by(|a, b| {
            b.distance_squared(view.position)
                .total_cmp(&a.distance_squared(view.position))
        });
        for item in transparent_items {
            match item {
                TransparentItem::Batch(batch) => draw_mesh(&batch.mesh),
                TransparentItem::Dynamic(object) => draw_dynamic_object(object),
            }
        }
        gl_use_default_material();
    } else {
        sky.draw_at(view, lighting);
        for batch in batches { draw_mesh(&batch.mesh); }
        for object in dynamic { draw_dynamic_object(object); }
    }
    set_default_camera();
}

fn set_fog_uniforms(material: &Material, view: &RenderView, lighting: WorldLighting) {
    material.set_uniform("u_camera_position", [view.position.x, view.position.y, view.position.z]);
    material.set_uniform("u_fog_color", [lighting.fog_color[0], lighting.fog_color[1], lighting.fog_color[2], 1.0]);
    material.set_uniform("u_fog_range", [lighting.fog_start, lighting.fog_end]);
}

fn set_sky_uniforms(material: &Material, view: &RenderView) {
    material.set_uniform("u_camera_position", [view.position.x, view.position.y, view.position.z]);
    material.set_uniform("u_fog_color", [0.0_f32, 0.0, 0.0, 1.0]);
    material.set_uniform("u_fog_range", [1_000_000.0_f32, 1_000_001.0]);
}

fn alpha_blend() -> BlendState {
    BlendState::new(
        Equation::Add,
        BlendFactor::Value(BlendValue::SourceAlpha),
        BlendFactor::OneMinusValue(BlendValue::SourceAlpha),
    )
}

/// `BlendState::Mode_Additive` in `GfxCore/States.h:108` is `One, One`.
fn additive_blend() -> BlendState {
    BlendState::new(Equation::Add, BlendFactor::One, BlendFactor::One)
}

fn fog_material() -> Option<Material> {
    FOG_MATERIAL.with(|slot| {
        if slot.borrow().is_none() {
            *slot.borrow_mut() = make_fog_material(fog_pipeline_params(true, None));
        }
        slot.borrow().clone()
    })
}

fn transparent_fog_material() -> Option<Material> {
    TRANSPARENT_FOG_MATERIAL.with(|slot| {
        if slot.borrow().is_none() {
            // Miniquad disables the depth test whenever depth writes are off.
            // A transparent material must therefore keep depth writes on or
            // every decal and glass part draws over the entire world.
            *slot.borrow_mut() = make_fog_material(fog_pipeline_params(true, Some(alpha_blend())));
        }
        slot.borrow().clone()
    })
}

fn sky_material() -> Option<Material> {
    SKY_MATERIAL.with(|slot| {
        if slot.borrow().is_none() {
            *slot.borrow_mut() = make_fog_material(fog_pipeline_params(false, None));
        }
        slot.borrow().clone()
    })
}

fn celestial_material() -> Option<Material> {
    CELESTIAL_MATERIAL.with(|slot| {
        if slot.borrow().is_none() {
            *slot.borrow_mut() = make_fog_material(fog_pipeline_params(false, Some(additive_blend())));
        }
        slot.borrow().clone()
    })
}

fn star_material() -> Option<Material> {
    STAR_MATERIAL.with(|slot| {
        if slot.borrow().is_none() {
            *slot.borrow_mut() = make_fog_material(fog_pipeline_params(false, Some(alpha_blend())));
        }
        slot.borrow().clone()
    })
}

fn fog_pipeline_params(depth_write: bool, color_blend: Option<BlendState>) -> PipelineParams {
    PipelineParams {
        depth_test: Comparison::LessOrEqual,
        depth_write,
        color_blend,
        ..Default::default()
    }
}

fn make_fog_material(pipeline_params: PipelineParams) -> Option<Material> {
    let backend = unsafe { get_internal_gl().quad_context.info().backend };
    let shader = match backend {
        Backend::OpenGl => ShaderSource::Glsl { vertex: FOG_VERTEX_GLSL, fragment: FOG_FRAGMENT_GLSL },
        Backend::Metal => ShaderSource::Msl { program: FOG_METAL },
    };
    load_material(shader, MaterialParams {
        uniforms: vec![
            UniformDesc::new("u_camera_position", UniformType::Float3),
            UniformDesc::new("u_fog_color", UniformType::Float4),
            UniformDesc::new("u_fog_range", UniformType::Float2),
        ],
        pipeline_params,
        ..Default::default()
    }).ok()
}

const FOG_VERTEX_GLSL: &str = r#"#version 100
attribute vec3 position;
attribute vec2 texcoord;
attribute vec4 color0;
uniform mat4 Model;
uniform mat4 Projection;
varying mediump vec2 v_uv;
varying mediump vec4 v_color;
varying mediump vec3 v_world_position;
void main() {
    vec4 world = Model * vec4(position, 1.0);
    gl_Position = Projection * world;
    v_world_position = world.xyz;
    v_uv = texcoord;
    v_color = color0 / 255.0;
}"#;

const FOG_FRAGMENT_GLSL: &str = r#"#version 100
precision mediump float;
varying mediump vec2 v_uv;
varying mediump vec4 v_color;
varying mediump vec3 v_world_position;
uniform sampler2D Texture;
uniform vec3 u_camera_position;
uniform vec4 u_fog_color;
uniform vec2 u_fog_range;
void main() {
    vec4 surface = texture2D(Texture, v_uv) * v_color;
    float fog = clamp((distance(v_world_position, u_camera_position) - u_fog_range.x) / max(u_fog_range.y - u_fog_range.x, 0.001), 0.0, 1.0);
    gl_FragColor = vec4(mix(surface.rgb, u_fog_color.rgb, fog), surface.a);
}"#;

const FOG_METAL: &str = r#"#include <metal_stdlib>
using namespace metal;
struct Uniforms { float4x4 Model; float4x4 Projection; float4 _Time; float3 u_camera_position; float4 u_fog_color; float2 u_fog_range; };
struct Vertex { float3 position [[attribute(0)]]; float2 texcoord [[attribute(1)]]; float4 color0 [[attribute(2)]]; };
struct Varying { float4 position [[position]]; float2 uv [[user(locn0)]]; float4 color [[user(locn1)]]; float3 world [[user(locn2)]]; };
vertex Varying vertexShader(Vertex v [[stage_in]], constant Uniforms& u [[buffer(0)]]) { Varying o; float4 world = u.Model * float4(v.position, 1.0); o.position = u.Projection * world; o.world = world.xyz; o.uv = v.texcoord; o.color = v.color0 / 255.0; return o; }
fragment float4 fragmentShader(Varying in [[stage_in]], constant Uniforms& u [[buffer(0)]], texture2d<float> Texture [[texture(0)]], sampler TextureSmplr [[sampler(0)]]) { float4 surface = Texture.sample(TextureSmplr, in.uv) * in.color; float fog = clamp((distance(in.world, u.u_camera_position) - u.u_fog_range.x) / max(u.u_fog_range.y - u.u_fog_range.x, 0.001), 0.0, 1.0); return float4(mix(surface.rgb, u.u_fog_color.rgb, fog), surface.a); }
"#;

fn set_view(view: &RenderView) {
    set_camera(&Camera3D {
        position: vec3(view.position.x, view.position.y, view.position.z),
               up: vec3(view.up.x, view.up.y, view.up.z),
               target: vec3(
                   view.position.x + view.forward.x,
                   view.position.y + view.forward.y,
                   view.position.z + view.forward.z,
               ),
               // macroquad's Camera3D.fovy is radians, not degrees.
               fovy: view.fov_y_radians,
               // Source Camera.cpp: nearPlaneZ() == -0.5f and
               // Camera.h: farPlaneZ() == -5e3f. macroquad's defaults
               // (0.01/10000) waste depth precision and cause z-fighting.
               z_near: 0.5,
               z_far: 5000.0,
               ..Default::default()
    });
}

fn draw_dynamic_object(object: &RenderObject) {
    let transform = object.transform_matrix();
    let world_vertices: Vec<Vertex> = object.mesh
        .vertices
        .iter()
        .map(|v| {
            let p = transform * Vec4::new(v.position.x, v.position.y, v.position.z, 1.0);
            Vertex::new(p.x, p.y, p.z, v.uv.x, v.uv.y, v.color.into())
        })
        .collect();

    let world_mesh = macroquad::models::Mesh {
            vertices: world_vertices,
            indices: object.mesh.indices.clone(),
            texture: object.mesh.texture.clone(),
        };
    draw_mesh(&world_mesh);
}

fn flush_batch(
    batches: &mut Vec<BakedBatch>,
    vertices: &mut Vec<Vertex>,
    indices: &mut Vec<u16>,
    texture: &mut Option<Texture2D>,
    transparent: bool,
) {
    if vertices.is_empty() {
        return;
    }
    let center = vertices.iter().fold(Vec3::ZERO, |sum, vertex| {
        sum + Vec3::new(vertex.position.x, vertex.position.y, vertex.position.z)
    }) / vertices.len() as f32;
    batches.push(BakedBatch {
        mesh: macroquad::models::Mesh {
            vertices: std::mem::take(vertices),
            indices: std::mem::take(indices),
            texture: texture.take(),
        },
        transparent,
        center,
    });
}

/// Convert a derived chunk mesh to a macroquad mesh. This is the seam:
/// `prim-chunk` doesn't know about macroquad, and this is where the
/// two meet. Swapping to wgpu means writing a different converter,
/// not rewriting the chunk.
pub fn mesh_from_chunk(data: &MeshData) -> macroquad::models::Mesh {
    let vertices: Vec<Vertex> = data
    .vertices
    .iter()
    .map(|v| {
        Vertex::new(
            v.position.x,
            v.position.y,
            v.position.z,
            v.uv.x,
            v.uv.y,
            WHITE.into(),
        )
    })
    .collect();
    macroquad::models::Mesh {
        vertices,
        indices: data.indices.clone(),
        texture: Some(shared_white_texture()),
    }
}

/// Bake lighting, an explicit tint, and an explicit alpha into a derived mesh.
/// The geometry keeps its source color; this is a render view, not a mutation.
/// A renderer can read animated opacity/color channels and hand them here
/// without knowing what kind of entity produced them.
pub fn mesh_from_chunk_tinted(
    data: &MeshData,
    color_rgb: [u8; 3],
    alpha: u8,
    world_rotation: Quat,
    lighting: WorldLighting,
) -> macroquad::models::Mesh {
    let mut mesh = mesh_from_chunk(data);
    for (vertex, source) in mesh.vertices.iter_mut().zip(&data.vertices) {
        let normal = (world_rotation * source.normal).normalize_or_zero();
        let illumination = lighting.illumination(normal);
        for channel in 0..3 {
            vertex.color[channel] = (color_rgb[channel] as f32 * illumination[channel]).round().clamp(0.0, 255.0) as u8;
        }
        vertex.color[3] = alpha;
    }
    mesh
}

/// Bind an ordinary texture to a derived surface mesh. Surface marks are just
/// quads with a texture and opacity; this is the only renderer-specific seam
/// they need.
pub fn mesh_from_textured_surface(
    data: &MeshData,
    texture: Texture2D,
    color_rgb: [u8; 3],
    alpha: u8,
    world_rotation: Quat,
    lighting: WorldLighting,
) -> macroquad::models::Mesh {
    let mut mesh = mesh_from_chunk_tinted(data, color_rgb, alpha, world_rotation, lighting);
    mesh.texture = Some(texture);
    mesh
}

/// Bake classic ambient and clock-driven directional lighting into vertex
/// colors, with full opacity. The geometry keeps its source color; this is a
/// derived render mesh.
pub fn mesh_from_chunk_lit(
    data: &MeshData,
    color_rgb: [u8; 3],
    world_rotation: Quat,
    lighting: WorldLighting,
) -> macroquad::models::Mesh {
    mesh_from_chunk_tinted(data, color_rgb, 255, world_rotation, lighting)
}

const EARTH_TILT_DEGREES: f32 = 23.5;
const MOON_TILT_DEGREES: f32 = 5.0;
const SUNRISE: f32 = 6.0;
const SUNSET: f32 = 18.0;

/// `LightingParameters::setTime()` sun/moon direction reduced to the values a
/// place file can carry. Date-dependent moon phase is not stored in TimeOfDay,
/// so night uses the opposite fake solar direction with the same tilt law.
fn source_light_direction(clock_time: f32, latitude: f32) -> Vec3 {
    let hour = clock_time.rem_euclid(24.0);
    let angle = hour * std::f32::consts::TAU / 24.0;
    let sun = Vec3::new(angle.sin(), -angle.cos(), 0.0);
    let solar_tilt = (EARTH_TILT_DEGREES - latitude).to_radians();
    let true_sun = rotate_around_axis(sun, Vec3::Z.cross(sun).normalize_or_zero(), solar_tilt);
    if true_sun.y > -0.3 {
        return true_sun.normalize_or_zero();
    }
    let moon_angle = angle + std::f32::consts::PI;
    let moon = Vec3::new(moon_angle.sin(), -moon_angle.cos(), 0.0);
    let lunar_tilt = (-EARTH_TILT_DEGREES + MOON_TILT_DEGREES - latitude).to_radians();
    rotate_around_axis(moon, Vec3::Z.cross(moon).normalize_or_zero(), lunar_tilt).normalize_or_zero()
}

fn rotate_around_axis(vector: Vec3, axis: Vec3, angle: f32) -> Vec3 {
    let cos = angle.cos();
    let sin = angle.sin();
    vector * cos + axis.cross(vector) * sin + axis * axis.dot(vector) * (1.0 - cos)
}

/// `LightingParameters::lightColor` spline, with times expressed in hours.
fn source_light_color(hour: f32) -> [f32; 3] {
    const KEYS: [(f32, [f32; 3]); 10] = [
        (0.0, [0.2, 0.2, 0.2]),
        (SUNRISE - 1.0, [0.1, 0.1, 0.1]),
        (SUNRISE, [0.0, 0.0, 0.0]),
        (SUNRISE + 0.125, [0.6, 0.6, 0.0]),
        (SUNRISE + 0.5, [0.75, 0.75, 0.75]),
        (SUNSET - 0.5, [0.75, 0.75, 0.75]),
        (SUNSET - 0.25, [0.1, 0.1, 0.075]),
        (SUNSET, [0.1, 0.05, 0.05]),
        (SUNSET + 0.5, [0.1, 0.1, 0.1]),
        (24.0, [0.2, 0.2, 0.2]),
    ];
    linear_color_spline(hour, &KEYS)
}

fn linear_color_spline(hour: f32, keys: &[(f32, [f32; 3])]) -> [f32; 3] {
    for pair in keys.windows(2) {
        if hour >= pair[0].0 && hour <= pair[1].0 {
            let t = (hour - pair[0].0) / (pair[1].0 - pair[0].0);
            return std::array::from_fn(|channel| pair[0].1[channel] * (1.0 - t) + pair[1].1[channel] * t);
        }
    }
    keys.last().map(|key| key.1).unwrap_or([0.0; 3])
}

/// `RenderView::presetLighting()` removes the gray component of ColorShift;
/// only chroma survives, scaled by the unshifted light color's length.
fn add_color_chroma(base: [f32; 3], shift: [f32; 3]) -> [f32; 3] {
    let mean = (shift[0] + shift[1] + shift[2]) / 3.0;
    let length = base.iter().map(|channel| channel * channel).sum::<f32>().sqrt();
    std::array::from_fn(|channel| base[channel] + (shift[channel] - mean) * length)
}

/// Check the cached placeholder without creating a GPU texture. Unit tests can
/// call the batching logic outside a macroquad context; the runtime has already
/// initialized the slot before any derived mesh exists.
fn is_white_placeholder(texture: &Texture2D) -> bool {
    WHITE_TEXTURE.with(|slot| {
        slot.borrow()
            .as_ref()
            .is_some_and(|white| white == texture)
    })
}

fn shared_white_texture() -> Texture2D {
    WHITE_TEXTURE.with(|slot| {
        if slot.borrow().is_none() {
            *slot.borrow_mut() = Some(Texture2D::from_rgba8(1, 1, &[255, 255, 255, 255]));
        }
        slot.borrow().as_ref().unwrap().clone()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn box_object(x: f32) -> RenderObject {
        let corners = [
            [-0.5, -0.5, -0.5], [0.5, -0.5, -0.5], [0.5, 0.5, -0.5], [-0.5, 0.5, -0.5],
            [-0.5, -0.5, 0.5], [0.5, -0.5, 0.5], [0.5, 0.5, 0.5], [-0.5, 0.5, 0.5],
        ];
        let vertices = corners
            .iter()
            .map(|[dx, dy, dz]| Vertex::new(*dx, *dy, *dz, 0.0, 0.0, WHITE))
            .collect();
        let indices = vec![
            0, 2, 1, 0, 3, 2, 4, 5, 6, 4, 6, 7,
            0, 1, 5, 0, 5, 4, 3, 7, 6, 3, 6, 2,
            0, 4, 7, 0, 7, 3, 1, 2, 6, 1, 6, 5,
        ];
        RenderObject {
            mesh: macroquad::models::Mesh { vertices, indices, texture: None },
            position: Vec3::new(x, 0.0, 0.0),
            rotation: Mat4::IDENTITY,
            scale: Vec3::ONE,
        }
    }

    #[test]
    fn translucent_objects_bake_into_a_separate_alpha_pass() {
        let opaque = box_object(0.0);
        let mut translucent = box_object(2.0);
        for vertex in &mut translucent.mesh.vertices {
            vertex.color[3] = 128;
        }
        let batches = bake_static_batches(&[opaque, translucent]);
        assert_eq!(batches.len(), 2);
        assert!(!batches[0].transparent);
        assert!(batches[1].transparent);
    }

    #[test]
    fn translucent_surfaces_keep_depth_testing() {
        let transparent = fog_pipeline_params(true, Some(alpha_blend()));
        assert!(transparent.depth_write);
        assert_eq!(transparent.depth_test, Comparison::LessOrEqual);
        assert_eq!(transparent.color_blend, Some(alpha_blend()));

        let opaque = fog_pipeline_params(true, None);
        assert!(opaque.depth_write);
        assert!(opaque.color_blend.is_none());

        let sky = fog_pipeline_params(false, None);
        assert!(!sky.depth_write);
        assert!(sky.color_blend.is_none());
    }

    #[test]
    fn celestial_billboards_use_source_additive_blending() {
        let celestial = fog_pipeline_params(false, Some(additive_blend()));
        assert_eq!(celestial.color_blend, Some(additive_blend()));
        assert_ne!(celestial.color_blend, Some(alpha_blend()));
        assert!(!celestial.depth_write);
    }

    #[test]
    fn static_batches_fit_default_draw_call_limits() {
        let objects: Vec<_> = (0..400).map(|index| box_object(index as f32)).collect();
        let batches = bake_static_batches(&objects);

        assert!(batches.len() > 1, "400 boxes should require multiple batches");
        for batch in &batches {
            assert!(batch.mesh.vertices.len() <= MAX_DRAW_CALL_VERTICES);
            assert!(batch.mesh.indices.len() <= MAX_DRAW_CALL_INDICES);
        }
        let total_indices: usize = batches.iter().map(|batch| batch.mesh.indices.len()).sum();
        assert_eq!(total_indices, 400 * 36, "batching must not drop geometry");
    }

    #[test]
    fn noon_light_matches_source_direction_and_key_fill() {
        let lighting = WorldLighting { clock_time: 12.0, ..WorldLighting::default() };
        let direction = lighting.light_direction();
        assert!(direction.y > 0.9, "noon sun should be overhead, got {direction:?}");
        assert!(direction.z > 0.25, "source latitude tilts noon sun toward +Z, got {direction:?}");
        assert!(direction.x.abs() < 0.05, "noon sun should stay in the YZ plane, got {direction:?}");

        let (key, fill) = lighting.key_fill_colors();
        assert!((key[0] - 0.675).abs() < 0.01, "source noon key is 0.75*0.9, got {key:?}");
        assert!((fill[0] - 0.27).abs() < 0.01, "source fill is 0.4*key, got {fill:?}");

        let top = lighting.illumination(Vec3::Y);
        let front = lighting.illumination(Vec3::Z);
        let back = lighting.illumination(Vec3::NEG_Z);
        assert!(top[0] > front[0], "top face must read brighter than a side");
        assert!(front[0] > back[0], "opposed sides must differ because key and fill differ");
    }

    #[test]
    fn color_shift_keeps_only_chroma() {
        let base = WorldLighting::default();
        let gray = WorldLighting { color_shift_top: [0.4; 3], ..base };
        assert_eq!(base.key_fill_colors().0, gray.key_fill_colors().0);

        let warm = WorldLighting { color_shift_top: [0.8, 0.2, 0.2], ..base };
        let (key, _) = warm.key_fill_colors();
        assert!(key[0] > key[1] && key[0] > key[2], "warm chroma should tint only the key");
    }
}

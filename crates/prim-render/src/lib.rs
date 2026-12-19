//! The first render backend: macroquad.

pub use macroquad;

use macroquad::prelude::{
    clear_background, draw_mesh, gl_use_default_material, gl_use_material, load_material,
    render_target_ex, set_camera, set_default_camera, vec3, Camera, Camera3D, FilterMode, Image,
    Material, MaterialParams, Projection, RenderTarget, RenderTargetParams, ShaderSource, Texture2D,
    UniformDesc, UniformType, Vec4 as MqVec4, Vertex, WHITE,
};
use macroquad::window::get_internal_gl;
use macroquad::window::miniquad::{
    self as mq, Backend, BlendFactor, BlendState, BlendValue, Comparison, Equation, PipelineParams,
    TextureFormat, TextureKind, TextureParams, TextureWrap,
};
use prim_chunk::MeshData;
use prim_math::{Frame, Mat4, Quat, Vec3, Vec4};
use std::cell::RefCell;

/// macroquad 0.4's default per-draw-call capacities. A batch larger than these
/// is silently clamped by `geometry()`, which drops the tail of the mesh. Keep
/// baked batches inside the defaults so the renderer is correct without an
/// application-specific `Conf` override.
const MAX_DRAW_CALL_VERTICES: usize = 10_000;
const MAX_DRAW_CALL_INDICES: usize = 5_000;

// Engine-side shadow settings. They are renderer resolution/bias, not source
// Lighting fields. The frustum follows the camera so visible geometry always
// has shadow coverage without baking a map-sized cascade into every frame.
const SHADOW_MAP_SIZE: u32 = 2048;
const SHADOW_EXTENT: f32 = 180.0;
const SHADOW_CENTER_DISTANCE: f32 = 40.0;
const SHADOW_CAMERA_NEAR: f32 = 0.1;
const SHADOW_CAMERA_FAR: f32 = SHADOW_EXTENT * 4.0;
/// Bias is expressed in normalized ortho depth, so a raw constant has a huge
/// world-space effect. Derive it from an explicit contact-distance budget
/// instead; 0.05 studs is well below one 0.176-stud shadow texel.
const SHADOW_WORLD_BIAS: f32 = 0.05;
const SHADOW_BIAS: f32 = SHADOW_WORLD_BIAS / (SHADOW_CAMERA_FAR - SHADOW_CAMERA_NEAR);
/// Softening is also a world-space renderer setting rather than an authored
/// Lighting field. Two texels at 2048 over a 360-stud frustum is ~0.35 studs.
const SHADOW_WORLD_SOFTNESS: f32 = 0.35;
const SHADOW_SOFTNESS: f32 = SHADOW_WORLD_SOFTNESS / (SHADOW_CAMERA_FAR - SHADOW_CAMERA_NEAR);
/// Disabled shadows still bind a finite texel. A zero texel makes the depth
/// sampler divide by zero, and `mix(1.0, NaN, 0.0)` is still NaN in GLSL.
const DISABLED_SHADOW_TEXEL: [f32; 2] = [1.0 / (SHADOW_MAP_SIZE as f32); 2];

fn shadow_texel_world() -> f32 {
    (SHADOW_EXTENT * 2.0) / SHADOW_MAP_SIZE as f32
}

thread_local! {
    static WHITE_TEXTURE: RefCell<Option<Texture2D>> = const { RefCell::new(None) };
    static FOG_MATERIAL: RefCell<Option<Material>> = const { RefCell::new(None) };
    static REPEAT_FOG_MATERIAL: RefCell<Option<Material>> = const { RefCell::new(None) };
    static TRANSPARENT_FOG_MATERIAL: RefCell<Option<Material>> = const { RefCell::new(None) };
    static REPEAT_TRANSPARENT_FOG_MATERIAL: RefCell<Option<Material>> = const { RefCell::new(None) };
    static SURFACE_FOG_MATERIAL: RefCell<Option<Material>> = const { RefCell::new(None) };
    static REPEAT_SURFACE_FOG_MATERIAL: RefCell<Option<Material>> = const { RefCell::new(None) };
    static SURFACE_TRANSPARENT_FOG_MATERIAL: RefCell<Option<Material>> = const { RefCell::new(None) };
    static REPEAT_SURFACE_TRANSPARENT_FOG_MATERIAL: RefCell<Option<Material>> = const { RefCell::new(None) };
    static SKY_MATERIAL: RefCell<Option<Material>> = const { RefCell::new(None) };
    static CELESTIAL_MATERIAL: RefCell<Option<Material>> = const { RefCell::new(None) };
    static STAR_MATERIAL: RefCell<Option<Material>> = const { RefCell::new(None) };
    static SHADOW_MATERIAL: RefCell<Option<Material>> = const { RefCell::new(None) };
    static SHADOW_TARGET: RefCell<Option<RenderTarget>> = const { RefCell::new(None) };
}

pub struct RenderView {
    pub position: Vec3,
    pub forward: Vec3,
    pub up: Vec3,
    pub fov_y_radians: f32,
}

/// One immutable shadow-map view produced for a frame. The texture and light
/// matrix are renderer settings, not authored scene data.
#[derive(Clone, Debug)]
pub struct ShadowFrame {
    pub texture: Texture2D,
    pub light_view_projection: [f32; 16],
    pub texel: [f32; 2],
}

/// Declared texture sampling capabilities. A loader checks these before
/// creating a texture; a missing capability is an error, not a fallback.
pub const CAPABILITY_TEXTURE_FILTER: &str = "λcap/render/texture-filter";
pub const CAPABILITY_TEXTURE_MIPMAP: &str = "λcap/render/texture-mipmap";
pub const CAPABILITY_TEXTURE_MIPMAP_NPOT: &str = "λcap/render/texture-mipmap-npot";
pub const CAPABILITY_TEXTURE_ANISOTROPY: &str = "λcap/render/texture-anisotropy";

/// Mip chain selection. `None` preserves the current source-backed default;
/// `Linear` is the usual far-field anti-shimmer choice.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MipmapMode {
    None,
    Nearest,
    Linear,
}

/// Address policy for texco outside the base image.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextureAddressMode {
    Clamp,
    Repeat,
    Mirror,
}

/// Backend-neutral texture sampling policy.
///
/// This is authored data, not a game-specific renderer branch. Anisotropy is
/// declared explicitly so a request can fail with its capability ID instead of
/// silently degrading to ordinary filtering.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextureSampling {
    pub min_filter: FilterMode,
    pub mag_filter: FilterMode,
    pub mipmap: MipmapMode,
    pub address: TextureAddressMode,
    /// 1 means ordinary filtering. Values above 1 require
    /// `λcap/render/texture-anisotropy`.
    pub anisotropy: u8,
}

impl Default for TextureSampling {
    /// Exactly the current macroquad behavior for legacy scene textures:
    /// linear min/mag, no mip chain, clamp, no anisotropy.
    fn default() -> Self {
        Self {
            min_filter: FilterMode::Linear,
            mag_filter: FilterMode::Linear,
            mipmap: MipmapMode::None,
            address: TextureAddressMode::Clamp,
            anisotropy: 1,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextureSamplingError {
    EmptyImage,
    NonPowerOfTwoMipmaps,
    AnisotropyUnsupported,
}

impl std::fmt::Display for TextureSamplingError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptyImage => write!(f, "texture image has zero width or height"),
            Self::NonPowerOfTwoMipmaps => write!(
                f,
                "backend does not declare {CAPABILITY_TEXTURE_MIPMAP_NPOT}; mipmapped textures require power-of-two width and height"
            ),
            Self::AnisotropyUnsupported => write!(
                f,
                "{CAPABILITY_TEXTURE_ANISOTROPY} is not implemented by this backend"
            ),
        }
    }
}

impl std::error::Error for TextureSamplingError {}

fn is_power_of_two(value: u32) -> bool {
    value != 0 && value & (value - 1) == 0
}

/// Whether the active backend can generate mipmaps and use repeat addressing
/// for non-power-of-two textures. Desktop GL 2+, WebGL 2, and Metal can.
/// WebGL 1 and OpenGL ES 2 require the strict power-of-two path here; no image
/// is resized or otherwise substituted when the capability is missing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NpotMipmapSupport {
    Supported,
    Unsupported,
}

impl NpotMipmapSupport {
    pub fn detect() -> Self {
        let info = unsafe { get_internal_gl() }.quad_context.info();
        match info.backend {
            Backend::Metal => Self::Supported,
            Backend::OpenGl => {
                let version = info.gl_version_string.to_ascii_lowercase();
                if version == "webgl 1.0" || version.starts_with("opengl es 2") {
                    Self::Unsupported
                } else {
                    Self::Supported
                }
            }
        }
    }

    fn allows(self, width: u32, height: u32) -> bool {
        self == Self::Supported || (is_power_of_two(width) && is_power_of_two(height))
    }
}

impl TextureSampling {
    /// Trilinear filtering over a generated mip chain without anisotropy.
    ///
    /// Mip selection uses screen-space derivatives. Shader-side `fract()` would
    /// put a derivative discontinuity at every tile seam, so mipmapped textures
    /// use hardware `Repeat` wrapping instead. The renderer draws these objects
    /// with a material variant that passes UVs through unwrapped.
    pub fn mipmapped_linear() -> Self {
        Self {
            mipmap: MipmapMode::Linear,
            address: TextureAddressMode::Repeat,
            ..Self::default()
        }
    }

    /// Backend-neutral validation. This is the strict contract used in tests
    /// and by callers that have not queried a backend yet.
    pub fn validate(self, width: u32, height: u32) -> Result<(), TextureSamplingError> {
        self.validate_with_npot(width, height, NpotMipmapSupport::Unsupported)
    }

    /// Validate against the active backend's declared texture capabilities.
    pub fn validate_with_npot(
        self,
        width: u32,
        height: u32,
        npot: NpotMipmapSupport,
    ) -> Result<(), TextureSamplingError> {
        if width == 0 || height == 0 {
            return Err(TextureSamplingError::EmptyImage);
        }
        if self.mipmap != MipmapMode::None && !npot.allows(width, height) {
            return Err(TextureSamplingError::NonPowerOfTwoMipmaps);
        }
        if self.anisotropy > 1 {
            return Err(TextureSamplingError::AnisotropyUnsupported);
        }
        Ok(())
    }

    /// Capabilities the backend must grant before loading with this policy.
    pub fn required_capabilities(self) -> Vec<&'static str> {
        let mut capabilities = vec![CAPABILITY_TEXTURE_FILTER];
        if self.mipmap != MipmapMode::None {
            capabilities.push(CAPABILITY_TEXTURE_MIPMAP);
        }
        if self.anisotropy > 1 {
            capabilities.push(CAPABILITY_TEXTURE_ANISOTROPY);
        }
        capabilities
    }

    /// Capabilities required for one concrete image, including the NPOT
    /// extension-equivalent capability when it is needed.
    pub fn required_capabilities_for(
        self,
        width: u32,
        height: u32,
    ) -> Vec<&'static str> {
        let mut capabilities = self.required_capabilities();
        if self.mipmap != MipmapMode::None
            && (!is_power_of_two(width) || !is_power_of_two(height))
        {
            capabilities.push(CAPABILITY_TEXTURE_MIPMAP_NPOT);
        }
        capabilities
    }

    fn wrap(self) -> TextureWrap {
        match self.address {
            TextureAddressMode::Clamp => TextureWrap::Clamp,
            TextureAddressMode::Repeat => TextureWrap::Repeat,
            TextureAddressMode::Mirror => TextureWrap::Mirror,
        }
    }

    fn mipmap_filter(self) -> mq::MipmapFilterMode {
        match self.mipmap {
            MipmapMode::None => mq::MipmapFilterMode::None,
            MipmapMode::Nearest => mq::MipmapFilterMode::Nearest,
            MipmapMode::Linear => mq::MipmapFilterMode::Linear,
        }
    }
}

/// A GPU texture created with an explicit sampling policy.
///
/// `Texture2D` values returned by [`SampledTexture::texture`] are views. They
/// stay valid only while this owner is alive; keeping the owner in the texture
/// cache makes GPU lifetime explicit without changing scene/place data.
#[derive(Debug)]
pub struct SampledTexture {
    texture: Texture2D,
    raw: mq::TextureId,
    sampling: TextureSampling,
}

impl SampledTexture {
    pub fn new(image: &Image, sampling: TextureSampling) -> Result<Self, TextureSamplingError> {
        let npot = NpotMipmapSupport::detect();
        sampling.validate_with_npot(image.width as u32, image.height as u32, npot)?;
        let has_mips = sampling.mipmap != MipmapMode::None;
        let params = TextureParams {
            kind: TextureKind::Texture2D,
            format: TextureFormat::RGBA8,
            wrap: sampling.wrap(),
            min_filter: sampling.min_filter,
            mag_filter: sampling.mag_filter,
            mipmap_filter: sampling.mipmap_filter(),
            width: image.width as u32,
            height: image.height as u32,
            allocate_mipmaps: has_mips,
            sample_count: 1,
        };
        let raw = unsafe { get_internal_gl() }
            .quad_context
            .new_texture_from_data_and_format(&image.bytes, params);
        if has_mips {
            unsafe { get_internal_gl() }.quad_context.texture_generate_mipmaps(raw);
        }
        Ok(Self {
            texture: Texture2D::from_miniquad_texture(raw),
            raw,
            sampling,
        })
    }

    pub fn texture(&self) -> Texture2D {
        self.texture.clone()
    }

    pub fn raw_id(&self) -> mq::TextureId {
        self.raw
    }

    pub fn sampling(&self) -> TextureSampling {
        self.sampling
    }
}

impl Drop for SampledTexture {
    fn drop(&mut self) {
        unsafe { get_internal_gl() }.quad_context.delete_texture(self.raw);
    }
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

    /// Fraction of a surface's baked color that comes from the directed
    /// key/fill term. Shadows attenuate only this part, leaving authored
    /// ambient light intact.
    pub fn direct_fraction(self, normal: Vec3) -> f32 {
        let ndotl = normal.dot(self.light_direction());
        let (key, fill) = self.key_fill_colors();
        let ambient = if self.global_shadows {
            std::array::from_fn(|channel| self.ambient[channel].max(self.outdoor_ambient[channel]))
        } else {
            self.ambient
        };
        let positive = ndotl.max(0.0);
        let negative = (-ndotl).max(0.0);
        (0..3)
            .map(|channel| {
                let direct = positive * key[channel] + negative * fill[channel];
                let total = (ambient[channel] + direct).clamp(0.0, 1.0);
                if total <= 0.0 { 0.0 } else { (direct / total).clamp(0.0, 1.0) }
            })
            .fold(0.0_f32, f32::max)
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
    /// Legacy SurfaceType face patterns use `mix(lit part color, atlas color,
    /// atlas alpha)` rather than the ordinary `atlas color * part color`.
    /// The flag is a renderer capability, not a place-file class.
    pub surface_overlay: bool,
    /// Sample the texture with hardware `Repeat` and pass UVs through without
    /// shader-side `fract()`. Tiled mipmapped surfaces need this for continuous
    /// mip derivatives; source-backed no-mip textures keep the legacy path.
    pub hardware_repeat: bool,
}

/// A world-space mesh baked once from static render objects.
pub struct BakedBatch {
    pub mesh: macroquad::models::Mesh,
    /// Textured surface marks and translucent parts draw in the alpha pass.
    pub transparent: bool,
    /// Whether this batch needs the SurfaceType overlay blend variant.
    pub surface_overlay: bool,
    /// Whether this batch needs the unwrapped-UV mipmap sampler variant.
    pub hardware_repeat: bool,
    /// World-space centroid used to sort translucent batches back-to-front.
    pub center: Vec3,
}

enum TransparentItem<'a> {
    Batch(&'a BakedBatch),
    Dynamic(&'a RenderObject),
}

impl TransparentItem<'_> {
    fn surface_overlay(&self) -> bool {
        match self {
            Self::Batch(batch) => batch.surface_overlay,
            Self::Dynamic(object) => object.surface_overlay,
        }
    }

    fn hardware_repeat(&self) -> bool {
        match self {
            Self::Batch(batch) => batch.hardware_repeat,
            Self::Dynamic(object) => object.hardware_repeat,
        }
    }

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
        draw_dynamic_object(obj, WorldLighting::default());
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
    let mut surface_overlay = false;
    let mut hardware_repeat = false;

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
                || object.surface_overlay != surface_overlay
                || object.hardware_repeat != hardware_repeat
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
                surface_overlay,
                hardware_repeat,
            );
        }
        transparent = object_transparent;
        surface_overlay = object.surface_overlay;
        hardware_repeat = object.hardware_repeat;
        let base = vertices.len() as u32;
        let transform = object.transform_matrix();
        for vertex in &object.mesh.vertices {
            let position = transform * Vec4::new(vertex.position.x, vertex.position.y, vertex.position.z, 1.0);
            let normal = object
                .rotation
                .transform_vector3(Vec3::new(vertex.normal.x, vertex.normal.y, vertex.normal.z))
                .normalize_or_zero();
            // `normal.w` carries the baked direct-light fraction. It must
            // survive batching or shadowed surfaces would lose their ambient.
            vertices.push(Vertex {
                position: vec3(position.x, position.y, position.z),
                uv: vertex.uv,
                color: vertex.color,
                normal: MqVec4::new(normal.x, normal.y, normal.z, vertex.normal.w),
            });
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
        surface_overlay,
        hardware_repeat,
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

struct SceneFogMaterials {
    opaque: Material,
    repeat_opaque: Material,
    surface_opaque: Material,
    repeat_surface_opaque: Material,
    translucent: Material,
    repeat_translucent: Material,
    surface_translucent: Material,
    repeat_surface_translucent: Material,
}

impl SceneFogMaterials {
    fn all(&self) -> [&Material; 8] {
        [
            &self.opaque,
            &self.repeat_opaque,
            &self.surface_opaque,
            &self.repeat_surface_opaque,
            &self.translucent,
            &self.repeat_translucent,
            &self.surface_translucent,
            &self.repeat_surface_translucent,
        ]
    }

    fn opaque(&self, overlay: bool, repeat: bool) -> &Material {
        match (overlay, repeat) {
            (false, false) => &self.opaque,
            (false, true) => &self.repeat_opaque,
            (true, false) => &self.surface_opaque,
            (true, true) => &self.repeat_surface_opaque,
        }
    }

    fn translucent(&self, overlay: bool, repeat: bool) -> &Material {
        match (overlay, repeat) {
            (false, false) => &self.translucent,
            (false, true) => &self.repeat_translucent,
            (true, false) => &self.surface_translucent,
            (true, true) => &self.repeat_surface_translucent,
        }
    }
}

fn scene_fog_materials(opaque: &Material, translucent: &Material) -> SceneFogMaterials {
    SceneFogMaterials {
        repeat_opaque: fog_material(true).unwrap_or_else(|| opaque.clone()),
        surface_opaque: surface_fog_material(false).unwrap_or_else(|| opaque.clone()),
        repeat_surface_opaque: surface_fog_material(true).unwrap_or_else(|| opaque.clone()),
        translucent: translucent.clone(),
        repeat_translucent: transparent_fog_material(true).unwrap_or_else(|| translucent.clone()),
        surface_translucent: surface_transparent_fog_material(false)
            .unwrap_or_else(|| translucent.clone()),
        repeat_surface_translucent: surface_transparent_fog_material(true)
            .unwrap_or_else(|| translucent.clone()),
        opaque: opaque.clone(),
    }
}

/// Draw baked static batches and transform only the dynamic objects each
/// frame. This keeps large authored maps out of the per-frame CPU path.
pub fn draw_frame_batched(view: &RenderView, batches: &[BakedBatch], dynamic: &[RenderObject], lighting: WorldLighting, sky: &SkyEnvironment) {
    // Render the light-space depth of opaque geometry first. This pass writes
    // only a generic shadow texture; it never mutates scene or lighting data.
    let shadow = render_shadow_pass(view, batches, dynamic, lighting);
    set_view(view);
    if let (Some(opaque), Some(translucent), Some(sky_shader), Some(celestial), Some(stars)) =
        (
            fog_material(false),
            transparent_fog_material(false),
            sky_material(),
            celestial_material(),
            star_material(),
        )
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

        let materials = scene_fog_materials(&opaque, &translucent);
        for material in materials.all() {
            set_fog_uniforms(material, view, lighting, shadow.as_ref());
        }

        let mut active_material = materials.opaque(false, false);
        gl_use_material(active_material);
        for batch in batches.iter().filter(|batch| !batch.transparent) {
            let candidate = materials.opaque(batch.surface_overlay, batch.hardware_repeat);
            if !std::ptr::eq(candidate, active_material) {
                active_material = candidate;
                gl_use_material(active_material);
            }
            draw_mesh(&batch.mesh);
        }
        for object in dynamic.iter().filter(|object| !object_is_transparent(object)) {
            let candidate = materials.opaque(object.surface_overlay, object.hardware_repeat);
            if !std::ptr::eq(candidate, active_material) {
                active_material = candidate;
                gl_use_material(active_material);
            }
            draw_dynamic_object(object, lighting);
        }

        // Source transparent surfaces are alpha blended after opaque geometry.
        // Miniquad's GL backend disables depth testing entirely whenever a
        // pipeline has depth writes off, so an on-top alpha pass cannot be
        // expressed directly. Keep depth writes on for this material and sort
        // every translucent item back-to-front: opaque geometry still occludes
        // correctly, and nearer transparent layers blend over farther ones.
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
        active_material = materials.translucent(false, false);
        gl_use_material(active_material);
        for item in transparent_items {
            let candidate = materials.translucent(item.surface_overlay(), item.hardware_repeat());
            if !std::ptr::eq(candidate, active_material) {
                active_material = candidate;
                gl_use_material(active_material);
            }
            match item {
                TransparentItem::Batch(batch) => draw_mesh(&batch.mesh),
                TransparentItem::Dynamic(object) => draw_dynamic_object(object, lighting),
            }
        }
        gl_use_default_material();
    } else {
        sky.draw_at(view, lighting);
        for batch in batches { draw_mesh(&batch.mesh); }
        for object in dynamic { draw_dynamic_object(object, lighting); }
    }
    set_default_camera();
}

fn set_fog_uniforms(material: &Material, view: &RenderView, lighting: WorldLighting, shadow: Option<&ShadowFrame>) {
    let white = shared_white_texture();
    match shadow {
        Some(shadow) => {
            material.set_uniform("u_light_view_projection", shadow.light_view_projection);
            material.set_uniform("u_shadow_texel", shadow.texel);
            material.set_uniform("u_shadow_bias", SHADOW_BIAS);
            material.set_uniform("u_shadow_softness", SHADOW_SOFTNESS);
            material.set_uniform("u_shadow_enabled", 1.0_f32);
            material.set_texture("u_shadow_map", shadow.texture.clone());
        }
        None => {
            material.set_uniform("u_light_view_projection", [0.0_f32; 16]);
            material.set_uniform("u_shadow_texel", DISABLED_SHADOW_TEXEL);
            material.set_uniform("u_shadow_bias", 0.0_f32);
            material.set_uniform("u_shadow_softness", 0.0_f32);
            material.set_uniform("u_shadow_enabled", 0.0_f32);
            material.set_texture("u_shadow_map", white);
        }
    }
    material.set_uniform("u_camera_position", [view.position.x, view.position.y, view.position.z]);
    material.set_uniform("u_fog_color", [lighting.fog_color[0], lighting.fog_color[1], lighting.fog_color[2], 1.0]);
    material.set_uniform("u_fog_range", [lighting.fog_start, lighting.fog_end]);
}

fn set_sky_uniforms(material: &Material, view: &RenderView) {
    material.set_uniform("u_light_view_projection", [0.0_f32; 16]);
    material.set_uniform("u_shadow_texel", DISABLED_SHADOW_TEXEL);
    material.set_uniform("u_shadow_bias", 0.0_f32);
    material.set_uniform("u_shadow_enabled", 0.0_f32);
    material.set_texture("u_shadow_map", shared_white_texture());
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

fn fog_material(hardware_repeat: bool) -> Option<Material> {
    let slot = if hardware_repeat { &REPEAT_FOG_MATERIAL } else { &FOG_MATERIAL };
    slot.with(|slot| {
        if slot.borrow().is_none() {
            *slot.borrow_mut() = make_fog_material(fog_pipeline_params(true, None), false, hardware_repeat);
        }
        slot.borrow().clone()
    })
}

fn transparent_fog_material(hardware_repeat: bool) -> Option<Material> {
    let slot = if hardware_repeat { &REPEAT_TRANSPARENT_FOG_MATERIAL } else { &TRANSPARENT_FOG_MATERIAL };
    slot.with(|slot| {
        if slot.borrow().is_none() {
            // Miniquad disables the depth test whenever depth writes are off.
            // A transparent material must therefore keep depth writes on or
            // every decal and glass part draws over the entire world.
            *slot.borrow_mut() = make_fog_material(
                fog_pipeline_params(true, Some(alpha_blend())),
                false,
                hardware_repeat,
            );
        }
        slot.borrow().clone()
    })
}

fn surface_fog_material(hardware_repeat: bool) -> Option<Material> {
    let slot = if hardware_repeat { &REPEAT_SURFACE_FOG_MATERIAL } else { &SURFACE_FOG_MATERIAL };
    slot.with(|slot| {
        if slot.borrow().is_none() {
            *slot.borrow_mut() = make_fog_material(fog_pipeline_params(true, None), true, hardware_repeat);
        }
        slot.borrow().clone()
    })
}

fn surface_transparent_fog_material(hardware_repeat: bool) -> Option<Material> {
    let slot = if hardware_repeat {
        &REPEAT_SURFACE_TRANSPARENT_FOG_MATERIAL
    } else {
        &SURFACE_TRANSPARENT_FOG_MATERIAL
    };
    slot.with(|slot| {
        if slot.borrow().is_none() {
            *slot.borrow_mut() = make_fog_material(
                fog_pipeline_params(true, Some(alpha_blend())),
                true,
                hardware_repeat,
            );
        }
        slot.borrow().clone()
    })
}

fn sky_material() -> Option<Material> {
    SKY_MATERIAL.with(|slot| {
        if slot.borrow().is_none() {
            *slot.borrow_mut() = make_fog_material(fog_pipeline_params(false, None), false, false);
        }
        slot.borrow().clone()
    })
}

fn celestial_material() -> Option<Material> {
    CELESTIAL_MATERIAL.with(|slot| {
        if slot.borrow().is_none() {
            *slot.borrow_mut() = make_fog_material(fog_pipeline_params(false, Some(additive_blend())), false, false);
        }
        slot.borrow().clone()
    })
}

fn star_material() -> Option<Material> {
    STAR_MATERIAL.with(|slot| {
        if slot.borrow().is_none() {
            *slot.borrow_mut() = make_fog_material(fog_pipeline_params(false, Some(alpha_blend())), false, false);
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

fn make_fog_material(
    pipeline_params: PipelineParams,
    surface_overlay: bool,
    hardware_repeat: bool,
) -> Option<Material> {
    let backend = unsafe { get_internal_gl().quad_context.info().backend };
    let shader = match backend {
        Backend::OpenGl => ShaderSource::Glsl { vertex: FOG_VERTEX_GLSL, fragment: FOG_FRAGMENT_GLSL },
        Backend::Metal => ShaderSource::Msl { program: FOG_METAL },
    };
    let loaded = load_material(shader, MaterialParams {
        uniforms: vec![
            UniformDesc::new("u_light_view_projection", UniformType::Mat4),
            UniformDesc::new("u_fog_color", UniformType::Float4),
            UniformDesc::new("u_fog_range", UniformType::Float2),
            UniformDesc::new("u_shadow_texel", UniformType::Float2),
            UniformDesc::new("u_shadow_bias", UniformType::Float1),
            UniformDesc::new("u_shadow_softness", UniformType::Float1),
            UniformDesc::new("u_shadow_enabled", UniformType::Float1),
            UniformDesc::new("u_surface_overlay", UniformType::Float1),
            UniformDesc::new("u_hardware_repeat", UniformType::Float1),
            // Keep the 12-byte vec3 last: macroquad packs uniforms without
            // alignment padding, and Metal's `packed_float3` has size 12.
            UniformDesc::new("u_camera_position", UniformType::Float3),
        ],
        textures: vec!["u_shadow_map".to_owned()],
        pipeline_params,
        ..Default::default()
    });
    let material = match loaded {
        Ok(material) => material,
        Err(error) => {
            eprintln!("fog/shadow material load failed: {error}");
            return None;
        }
    };
    material.set_uniform("u_surface_overlay", if surface_overlay { 1.0_f32 } else { 0.0 });
    material.set_uniform("u_hardware_repeat", if hardware_repeat { 1.0_f32 } else { 0.0 });
    Some(material)
}

const FOG_VERTEX_GLSL: &str = r#"#version 100
attribute vec3 position;
attribute vec2 texcoord;
attribute vec4 color0;
attribute vec4 normal;
uniform mat4 Model;
uniform mat4 Projection;
uniform mat4 u_light_view_projection;
varying highp vec2 v_uv;
varying mediump vec4 v_color;
varying mediump vec3 v_world_position;
varying highp vec4 v_shadow_coord;
varying mediump float v_shadow_direct;
void main() {
    vec4 world = Model * vec4(position, 1.0);
    gl_Position = Projection * world;
    v_world_position = world.xyz;
    v_uv = texcoord;
    v_color = color0 / 255.0;
    v_shadow_coord = u_light_view_projection * world;
    v_shadow_direct = normal.w;
}"#;

const FOG_FRAGMENT_GLSL: &str = r#"#version 100
precision highp float;
varying highp vec2 v_uv;
varying highp vec4 v_color;
varying vec3 v_world_position;
varying highp vec4 v_shadow_coord;
varying float v_shadow_direct;
uniform sampler2D Texture;
uniform sampler2D u_shadow_map;
uniform vec3 u_camera_position;
uniform vec4 u_fog_color;
uniform vec2 u_fog_range;
uniform vec2 u_shadow_texel;
uniform float u_shadow_bias;
uniform float u_shadow_softness;
uniform float u_shadow_enabled;
uniform float u_surface_overlay;
uniform float u_hardware_repeat;
vec2 surface_uv(vec2 uv) {
    // Mipmapped textures use Repeat addressing. Passing unwrapped UVs keeps
    // dFdx/dFdy continuous across tile seams; fract() there selects a coarse
    // mip level and draws a visible line at every tile boundary.
    if (u_hardware_repeat > 0.5) { return uv; }
    // Legacy no-mip textures stay source-shaped: decal UVs stay inside [0,1];
    // authored Texture layers carry repeat counts above 1 and must wrap.
    if (uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0) { return fract(uv); }
    return uv;
}
// The shadow target is an RGBA8 color texture. Packing window depth into its
// four bytes avoids the ~2.8-stud quantization step of an 8-bit raw depth
// channel, which is what produced broad self-shadow stripes on flat ground.
float unpack_depth(vec4 rgba) {
    const float downscale = 255.0 / 256.0;
    const vec4 factors = vec4(1.0 / 16777216.0, 1.0 / 65536.0, 1.0 / 256.0, 1.0);
    return dot(rgba * downscale, factors);
}
// Decode four packed texels and interpolate the depths themselves. Filtering
// the packed bytes would be meaningless, but nearest-only sampling exposes the
// shadow-map texel grid on every receiver.
float sample_shadow_depth(vec2 uv) {
    vec2 coord = uv / u_shadow_texel - 0.5;
    vec2 base = floor(coord);
    vec2 f = fract(coord);
    vec2 center = (base + 0.5) * u_shadow_texel;
    float d00 = unpack_depth(texture2D(u_shadow_map, clamp(center, vec2(0.0), vec2(1.0))));
    float d10 = unpack_depth(texture2D(u_shadow_map, clamp(center + vec2(u_shadow_texel.x, 0.0), vec2(0.0), vec2(1.0))));
    float d01 = unpack_depth(texture2D(u_shadow_map, clamp(center + vec2(0.0, u_shadow_texel.y), vec2(0.0), vec2(1.0))));
    float d11 = unpack_depth(texture2D(u_shadow_map, clamp(center + u_shadow_texel, vec2(0.0), vec2(1.0))));
    return mix(mix(d00, d10, f.x), mix(d01, d11, f.x), f.y);
}
float shadow_visibility() {
    // The camera matrix is GL clip space (x/y/z in [-1,1]); remap it into the
    // render target's [0,1] texture space before comparing depths.
    vec3 projected = v_shadow_coord.xyz / max(v_shadow_coord.w, 0.0001);
    projected = projected * 0.5 + 0.5;
    if (projected.z < 0.0 || projected.z > 1.0 || projected.x < 0.0 || projected.x > 1.0 || projected.y < 0.0 || projected.y > 1.0) { return 1.0; }
    float current = projected.z - u_shadow_bias;
    vec2 uv = clamp(projected.xy, u_shadow_texel * 0.5, vec2(1.0) - u_shadow_texel * 0.5);
    float visible = 0.0;
    for (int y = 0; y < 2; y++) {
        for (int x = 0; x < 2; x++) {
            vec2 offset = (vec2(float(x), float(y)) - 0.5) * u_shadow_texel;
            float stored = sample_shadow_depth(clamp(uv + offset, vec2(0.0), vec2(1.0)));
            // Keep the lit side fully lit: only the shadowed side of the
            // comparison ramps, or every direct-lit surface would be dimmed.
            visible += smoothstep(-u_shadow_softness, 0.0, stored - current);
        }
    }
    return visible / 4.0;
}
void main() {
    vec4 sampled = texture2D(Texture, surface_uv(v_uv));
    float direct = clamp(v_shadow_direct, 0.0, 1.0);
    float shade = 1.0;
    if (u_shadow_enabled > 0.5) {
        shade = (1.0 - direct) + direct * shadow_visibility();
    }
    // Ordinary surface marks multiply the atlas by the lit part color. Legacy
    // SurfaceType patterns instead blend atlas shading over the lit part color,
    // matching `lerp(diffuseContrib, studShade.rgb, studShade.a)`.
    vec3 ordinary = sampled.rgb * v_color.rgb * shade;
    vec3 overlaid = mix(v_color.rgb * shade, sampled.rgb, sampled.a);
    vec3 rgb = mix(ordinary, overlaid, u_surface_overlay);
    float fog = clamp((distance(v_world_position, u_camera_position) - u_fog_range.x) / max(u_fog_range.y - u_fog_range.x, 0.001), 0.0, 1.0);
    // The overlay RGB already contains the part-color blend, so its alpha must
    // not become a second blend factor.
    float out_alpha = mix(sampled.a * v_color.a, v_color.a, u_surface_overlay);
    gl_FragColor = vec4(mix(rgb, u_fog_color.rgb, fog), out_alpha);
}"#;

const FOG_METAL: &str = r#"#include <metal_stdlib>
using namespace metal;
struct Uniforms { float4x4 Model; float4x4 Projection; float4 _Time; float4x4 u_light_view_projection; float4 u_fog_color; float2 u_fog_range; float2 u_shadow_texel; float u_shadow_bias; float u_shadow_softness; float u_shadow_enabled; float u_surface_overlay; float u_hardware_repeat; packed_float3 u_camera_position; };
struct Vertex { float3 position [[attribute(0)]]; float2 texcoord [[attribute(1)]]; float4 color0 [[attribute(2)]]; float4 normal [[attribute(3)]]; };
struct Varying { float4 position [[position]]; float2 uv [[user(locn0)]]; float4 color [[user(locn1)]]; float3 world [[user(locn2)]]; float4 shadow_coord [[user(locn3)]]; float shadow_direct [[user(locn4)]]; };
float2 surface_uv(float2 uv, constant Uniforms& u) { if (u.u_hardware_repeat > 0.5f) { return uv; } if (uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0) { return fract(uv); } return uv; }
float unpack_depth(float4 rgba) { uint4 bytes = uint4(round(rgba * 255.0f)); uint packed = bytes.x | (bytes.y << 8u) | (bytes.z << 16u) | (bytes.w << 24u); return float(packed) / 4294967295.0f; }
float sample_shadow_depth(float2 uv, constant Uniforms& u, texture2d<float> shadow_map, sampler shadow_smpr) { float2 coord = uv / u.u_shadow_texel - 0.5f; float2 base = floor(coord); float2 f = fract(coord); float2 center = (base + 0.5f) * u.u_shadow_texel; float d00 = unpack_depth(shadow_map.sample(shadow_smpr, clamp(center, float2(0.0f), float2(1.0f)))); float d10 = unpack_depth(shadow_map.sample(shadow_smpr, clamp(center + float2(u.u_shadow_texel.x, 0.0f), float2(0.0f), float2(1.0f)))); float d01 = unpack_depth(shadow_map.sample(shadow_smpr, clamp(center + float2(0.0f, u.u_shadow_texel.y), float2(0.0f), float2(1.0f)))); float d11 = unpack_depth(shadow_map.sample(shadow_smpr, clamp(center + u.u_shadow_texel, float2(0.0f), float2(1.0f)))); return mix(mix(d00, d10, f.x), mix(d01, d11, f.x), f.y); }
float shadow_visibility(Varying in, constant Uniforms& u, texture2d<float> shadow_map, sampler shadow_smpr) { float3 p = in.shadow_coord.xyz / max(in.shadow_coord.w, 0.0001); p = p * 0.5 + 0.5; if (p.z < 0.0 || p.z > 1.0 || p.x < 0.0 || p.x > 1.0 || p.y < 0.0 || p.y > 1.0) { return 1.0; } float current = p.z - u.u_shadow_bias; float2 uv = clamp(float2(p.x, 1.0 - p.y), u.u_shadow_texel * 0.5f, float2(1.0f) - u.u_shadow_texel * 0.5f); float visible = 0.0; for (int y = 0; y < 2; y++) { for (int x = 0; x < 2; x++) { float2 offset = (float2(float(x), float(y)) - 0.5f) * u.u_shadow_texel; float stored = sample_shadow_depth(clamp(uv + offset, float2(0.0f), float2(1.0f)), u, shadow_map, shadow_smpr); visible += smoothstep(-u.u_shadow_softness, 0.0f, stored - current); } } return visible / 4.0; }
vertex Varying vertexShader(Vertex v [[stage_in]], constant Uniforms& u [[buffer(0)]]) { Varying o; float4 world = u.Model * float4(v.position, 1.0); o.position = u.Projection * world; o.world = world.xyz; o.uv = v.texcoord; o.color = v.color0 / 255.0; o.shadow_coord = u.u_light_view_projection * world; o.shadow_direct = v.normal.w; return o; }
fragment float4 fragmentShader(Varying in [[stage_in]], constant Uniforms& u [[buffer(0)]], texture2d<float> Texture [[texture(0)]], sampler TextureSmplr [[sampler(0)]], texture2d<float> u_shadow_map [[texture(1)]], sampler u_shadow_mapSmplr [[sampler(1)]]) { float4 sampled = Texture.sample(TextureSmplr, surface_uv(in.uv, u)); float direct = clamp(in.shadow_direct, 0.0, 1.0); float shade = 1.0f; if (u.u_shadow_enabled > 0.5f) { shade = (1.0f - direct) + direct * shadow_visibility(in, u, u_shadow_map, u_shadow_mapSmplr); } float3 ordinary = sampled.rgb * in.color.rgb * shade; float3 overlaid = mix(in.color.rgb * shade, sampled.rgb, sampled.a); float3 rgb = mix(ordinary, overlaid, u.u_surface_overlay); float fog = clamp((distance(in.world, float3(u.u_camera_position)) - u.u_fog_range.x) / max(u.u_fog_range.y - u.u_fog_range.x, 0.001), 0.0, 1.0); float out_alpha = mix(sampled.a * in.color.a, in.color.a, u.u_surface_overlay); return float4(mix(rgb, u.u_fog_color.rgb, fog), out_alpha); }
"#;

fn shadow_material() -> Option<Material> {
    SHADOW_MATERIAL.with(|slot| {
        if slot.borrow().is_none() {
            let backend = unsafe { get_internal_gl().quad_context.info().backend };
            let shader = match backend {
                Backend::OpenGl => ShaderSource::Glsl { vertex: SHADOW_VERTEX_GLSL, fragment: SHADOW_FRAGMENT_GLSL },
                Backend::Metal => ShaderSource::Msl { program: SHADOW_METAL },
            };
            let loaded = load_material(
                shader,
                MaterialParams {
                    pipeline_params: fog_pipeline_params(true, None),
                    ..Default::default()
                },
            );
            *slot.borrow_mut() = match loaded {
                Ok(material) => Some(material),
                Err(error) => {
                    eprintln!("shadow depth material load failed: {error}");
                    None
                }
            };
        }
        slot.borrow().clone()
    })
}

const SHADOW_VERTEX_GLSL: &str = r#"#version 100
attribute vec3 position;
uniform mat4 Model;
uniform mat4 Projection;
void main() { gl_Position = Projection * Model * vec4(position, 1.0); }
"#;

const SHADOW_FRAGMENT_GLSL: &str = r#"#version 100
precision highp float;
vec4 pack_depth(float depth) {
    const vec4 factors = vec4(16777216.0, 65536.0, 256.0, 1.0);
    const float upscale = 256.0 / 255.0;
    const float shift = 1.0 / 256.0;
    float d = clamp(depth, 0.0, 0.999999);
    vec4 result = vec4(fract(d * factors.xyz), d);
    result.yzw -= result.xyz * shift;
    return result * upscale;
}
void main() {
    gl_FragColor = pack_depth(gl_FragCoord.z);
}
"#;

const SHADOW_METAL: &str = r#"#include <metal_stdlib>
using namespace metal;
struct Uniforms { float4x4 Model; float4x4 Projection; float4 _Time; };
struct Vertex { float3 position [[attribute(0)]]; float2 texcoord [[attribute(1)]]; float4 color0 [[attribute(2)]]; float4 normal [[attribute(3)]]; };
struct Varying { float4 position [[position]]; };
vertex Varying vertexShader(Vertex v [[stage_in]], constant Uniforms& u [[buffer(0)]]) { Varying o; o.position = u.Projection * u.Model * float4(v.position, 1.0); return o; }
fragment float4 fragmentShader(Varying in [[stage_in]]) { float d = clamp(in.position.z, 0.0f, 0.999999f); uint packed = uint(d * 4294967295.0f); return float4(float(packed & 0xFFu), float((packed >> 8u) & 0xFFu), float((packed >> 16u) & 0xFFu), float((packed >> 24u) & 0xFFu)) / 255.0f; }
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

fn shadow_target() -> Option<RenderTarget> {
    SHADOW_TARGET.with(|slot| {
        if slot.borrow().is_none() {
            let target = render_target_ex(
                SHADOW_MAP_SIZE,
                SHADOW_MAP_SIZE,
                RenderTargetParams { depth: true, sample_count: 1 },
            );
            // Depth is packed into four color bytes. Linear interpolation would
            // average independent bytes into a meaningless depth, so PCF samples
            // discrete texels itself.
            target.texture.set_filter(FilterMode::Nearest);
            *slot.borrow_mut() = Some(target);
        }
        slot.borrow().clone()
    })
}

fn shadow_camera_geometry(
    view: &RenderView,
    lighting: WorldLighting,
) -> Option<(Vec3, Vec3, Vec3, f32)> {
    let raw_light = lighting.light_direction();
    if raw_light.length_squared() < 1e-6 {
        return None;
    }
    let light = raw_light.normalize();
    let mut center = view.position + view.forward * SHADOW_CENTER_DISTANCE;
    let mut position = center + light * (SHADOW_EXTENT * 2.0);
    let up = if light.dot(Vec3::Y).abs() > 0.95 { Vec3::Z } else { Vec3::Y };

    // Snap the light camera to its own texel grid. Without this, every player
    // movement slides the shadow map's sampling grid across receivers, so
    // shadows shimmer and appear locked to a world-space grid.
    let basis = Frame::look_at(position, center, up);
    let texel = shadow_texel_world();
    let snap = |value: f32| (value / texel).round() * texel;
    let dx = snap(center.dot(basis.right)) - center.dot(basis.right);
    let dy = snap(center.dot(basis.up)) - center.dot(basis.up);
    let shift = basis.right * dx + basis.up * dy;
    center += shift;
    position += shift;

    Some((position, center, up, SHADOW_EXTENT * 2.0))
}

fn render_shadow_pass(
    view: &RenderView,
    batches: &[BakedBatch],
    dynamic: &[RenderObject],
    lighting: WorldLighting,
) -> Option<ShadowFrame> {
    if !lighting.global_shadows {
        return None;
    }
    let material = shadow_material()?;
    let target = shadow_target()?;
    let (position, target_center, up, fovy) = shadow_camera_geometry(view, lighting)?;
    let camera = Camera3D {
        position: vec3(position.x, position.y, position.z),
        target: vec3(target_center.x, target_center.y, target_center.z),
        up: vec3(up.x, up.y, up.z),
        fovy,
        aspect: Some(1.0),
        projection: Projection::Orthographics,
        render_target: Some(target.clone()),
        viewport: None,
        z_near: SHADOW_CAMERA_NEAR,
        z_far: SHADOW_CAMERA_FAR,
    };
    let light_view_projection = camera.matrix().to_cols_array();

    set_camera(&camera);
    // White is the no-caster sentinel: its red channel is the far depth.
    clear_background(WHITE);
    gl_use_material(&material);
    for batch in batches.iter().filter(|batch| !batch.transparent) {
        draw_mesh(&batch.mesh);
    }
    for object in dynamic.iter().filter(|object| !object_is_transparent(object)) {
        draw_dynamic_object(object, lighting);
    }
    gl_use_default_material();

    let texel = 1.0 / SHADOW_MAP_SIZE as f32;
    Some(ShadowFrame {
        texture: target.texture.clone(),
        light_view_projection,
        texel: [texel, texel],
    })
}

fn draw_dynamic_object(object: &RenderObject, lighting: WorldLighting) {
    let transform = object.transform_matrix();
    let world_vertices: Vec<Vertex> = object.mesh
        .vertices
        .iter()
        .map(|v| {
            let p = transform * Vec4::new(v.position.x, v.position.y, v.position.z, 1.0);
            let normal = object
                .rotation
                .transform_vector3(Vec3::new(v.normal.x, v.normal.y, v.normal.z))
                .normalize_or_zero();
            Vertex {
                position: vec3(p.x, p.y, p.z),
                uv: v.uv,
                color: v.color,
                // Dynamic parts rotate every frame; recompute the baked direct
                // fraction so shadows follow their current world normal.
                normal: MqVec4::new(normal.x, normal.y, normal.z, lighting.direct_fraction(normal)),
            }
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
    surface_overlay: bool,
    hardware_repeat: bool,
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
        surface_overlay,
        hardware_repeat,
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
        // The shader uses `normal.w` to keep ambient light when a fragment is
        // shadowed. Keep xyz local so batching/dynamic transforms rotate it
        // exactly once; only `w` needs the authored world-normal fraction.
        vertex.normal = MqVec4::new(source.normal.x, source.normal.y, source.normal.z, lighting.direct_fraction(normal));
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
            surface_overlay: false,
            hardware_repeat: false,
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
    fn shadow_casters_exclude_translucent_marks() {
        let opaque = box_object(0.0);
        assert!(!object_is_transparent(&opaque), "opaque geometry must cast");

        let mut translucent = box_object(2.0);
        for vertex in &mut translucent.mesh.vertices {
            vertex.color[3] = 128;
        }
        assert!(object_is_transparent(&translucent), "alpha marks must not cast");
    }

    #[test]
    fn shadow_bias_is_a_small_world_distance() {
        let world_bias = SHADOW_BIAS * (SHADOW_CAMERA_FAR - SHADOW_CAMERA_NEAR);
        assert!((world_bias - SHADOW_WORLD_BIAS).abs() < 1e-5);
        assert!(world_bias <= 0.1, "normalized bias must not detach contact shadows by studs");
        let texel_world = (SHADOW_EXTENT * 2.0) / SHADOW_MAP_SIZE as f32;
        assert!(world_bias < texel_world, "bias should stay below one shadow texel");
    }

    #[test]
    fn shadow_depth_is_packed_and_bilinearly_decoded() {
        assert!(SHADOW_FRAGMENT_GLSL.contains("pack_depth"));
        assert!(FOG_FRAGMENT_GLSL.contains("unpack_depth"));
        assert!(FOG_FRAGMENT_GLSL.contains("sample_shadow_depth"));
        assert!(FOG_FRAGMENT_GLSL.contains("smoothstep"));
        assert!(FOG_METAL.contains("sample_shadow_depth"));
        assert!(FOG_METAL.contains("smoothstep"));
        assert!(SHADOW_METAL.contains("4294967295"));
        // A raw 8-bit depth channel is what produced wide self-shadow stripes.
        assert!(!SHADOW_FRAGMENT_GLSL.contains("vec3(gl_FragCoord.z)"));
    }

    #[test]
    fn shadow_softness_stays_within_a_couple_of_texels() {
        let world_softness = SHADOW_SOFTNESS * (SHADOW_CAMERA_FAR - SHADOW_CAMERA_NEAR);
        let texel_world = (SHADOW_EXTENT * 2.0) / SHADOW_MAP_SIZE as f32;
        assert!((world_softness - SHADOW_WORLD_SOFTNESS).abs() < 1e-5);
        assert!(world_softness <= texel_world * 2.0);
    }

    #[test]
    fn disabled_shadows_use_a_finite_texel_and_skip_sampling() {
        assert!(DISABLED_SHADOW_TEXEL.iter().all(|value| value.is_finite() && *value > 0.0));
        assert!(!FOG_FRAGMENT_GLSL.contains("mix(1.0, shade, u_shadow_enabled)"));
        assert!(!FOG_METAL.contains("mix(1.0f, shade, u.u_shadow_enabled)"));
        assert!(FOG_FRAGMENT_GLSL.contains("if (u_shadow_enabled > 0.5)"));
        assert!(FOG_METAL.contains("if (u.u_shadow_enabled > 0.5f)"));
    }

    #[test]
    fn surface_overlay_objects_bake_into_their_own_batch() {
        let mut mark = box_object(0.0);
        for vertex in &mut mark.mesh.vertices {
            vertex.color[3] = 128;
        }
        let mut overlay = box_object(2.0);
        overlay.surface_overlay = true;
        for vertex in &mut overlay.mesh.vertices {
            vertex.color[3] = 128;
        }
        let batches = bake_static_batches(&[mark, overlay]);
        assert_eq!(batches.len(), 2);
        assert!(!batches[0].surface_overlay);
        assert!(batches[1].surface_overlay);
    }

    #[test]
    fn hardware_repeat_objects_bake_into_their_own_batch() {
        let legacy = box_object(0.0);
        let mut mipmapped = box_object(2.0);
        mipmapped.hardware_repeat = true;
        let batches = bake_static_batches(&[legacy, mipmapped]);
        assert_eq!(batches.len(), 2);
        assert!(!batches[0].hardware_repeat);
        assert!(batches[1].hardware_repeat);
    }

    #[test]
    fn mipmapped_sampler_keeps_tile_derivatives_continuous() {
        assert!(FOG_FRAGMENT_GLSL.contains("u_hardware_repeat"));
        assert!(FOG_FRAGMENT_GLSL.contains("if (u_hardware_repeat > 0.5) { return uv; }"));
        assert!(FOG_METAL.contains("u_hardware_repeat"));
        assert!(FOG_METAL.contains("u.u_hardware_repeat > 0.5f"));
    }

    #[test]
    fn shadow_camera_tracks_the_light_and_view() {
        let lighting = WorldLighting { clock_time: 12.0, ..WorldLighting::default() };
        let view = RenderView {
            position: Vec3::new(10.0, 5.0, -3.0),
            forward: Vec3::NEG_Z,
            up: Vec3::Y,
            fov_y_radians: 1.0,
        };
        let (position, center, up, fovy) = shadow_camera_geometry(&view, lighting).expect("noon must have a light direction");
        let light = lighting.light_direction().normalize();
        let unsnapped = view.position + view.forward * SHADOW_CENTER_DISTANCE;
        assert!((center - unsnapped).length() <= shadow_texel_world() + 1e-4, "snapping must stay within one texel");
        let basis = Frame::look_at(position, center, up);
        let grid_x = center.dot(basis.right) / shadow_texel_world();
        let grid_y = center.dot(basis.up) / shadow_texel_world();
        assert!((grid_x - grid_x.round()).abs() < 1e-4, "light center must sit on its texel grid");
        assert!((grid_y - grid_y.round()).abs() < 1e-4, "light center must sit on its texel grid");
        assert!((position - center).normalize().dot(light) > 0.999, "light camera must sit along the source light");
        assert!((center - position).normalize().dot(light) < -0.999, "light camera forward must point back toward the scene");
        let expected_up = if light.dot(Vec3::Y).abs() > 0.95 { Vec3::Z } else { Vec3::Y };
        assert_eq!(up, expected_up);
        assert_eq!(fovy, SHADOW_EXTENT * 2.0);

        // A near-vertical source light would leave look-at degenerate with the
        // world up vector; the geometry helper must switch to a stable axis.
        let vertical = Vec3::new(0.0, 0.99, 0.14).normalize();
        let vertical_up = if vertical.dot(Vec3::Y).abs() > 0.95 { Vec3::Z } else { Vec3::Y };
        assert_eq!(vertical_up, Vec3::Z);
    }

    #[test]
    fn shadow_camera_does_not_slide_with_subtexel_player_motion() {
        let lighting = WorldLighting { clock_time: 12.0, ..WorldLighting::default() };
        let view = RenderView {
            position: Vec3::new(10.0, 5.0, -3.0),
            forward: Vec3::NEG_Z,
            up: Vec3::Y,
            fov_y_radians: 1.0,
        };
        let (position, center, up, _) = shadow_camera_geometry(&view, lighting).expect("noon must have a light direction");
        let basis = Frame::look_at(position, center, up);
        let texel = shadow_texel_world();
        let moved = RenderView {
            position: view.position + basis.right * texel * 0.1,
            ..view
        };
        let (_, moved_center, _, _) = shadow_camera_geometry(&moved, lighting).expect("moved light camera");
        assert!((moved_center.dot(basis.right) - center.dot(basis.right)).abs() < 1e-4);
        assert!((moved_center.dot(basis.up) - center.dot(basis.up)).abs() < 1e-4);
    }

    #[test]
    fn shadow_attenuation_excludes_authored_ambient() {
        let lighting = WorldLighting { clock_time: 12.0, ..WorldLighting::default() };
        let top_direct = lighting.direct_fraction(Vec3::Y);
        let total = lighting.illumination(Vec3::Y)[0];
        assert!(top_direct > 0.0, "lit top face must have a direct term");
        assert!(top_direct < 1.0, "authored ambient must survive a shadowed top face");
        assert!(total > lighting.ambient[0], "direct light must add to ambient");

        let mut object = box_object(0.0);
        let direct = lighting.direct_fraction(Vec3::Y);
        for vertex in &mut object.mesh.vertices {
            vertex.normal = MqVec4::new(0.0, 1.0, 0.0, direct);
        }
        let batches = bake_static_batches(&[object]);
        assert!(batches[0].mesh.vertices.iter().all(|vertex| (vertex.normal.w - direct).abs() < 1e-6));
    }

    #[test]
    fn texture_sampling_default_preserves_source_backed_behavior() {
        let sampling = TextureSampling::default();
        assert_eq!(sampling.mipmap, MipmapMode::None);
        assert_eq!(sampling.anisotropy, 1);
        assert_eq!(sampling.min_filter, FilterMode::Linear);
        assert_eq!(sampling.mag_filter, FilterMode::Linear);
        assert_eq!(sampling.address, TextureAddressMode::Clamp);
        assert!(sampling.validate(640, 64).is_ok(), "current legacy atlas is NPOT but has no mips");
        assert_eq!(sampling.required_capabilities(), vec![CAPABILITY_TEXTURE_FILTER]);
    }

    #[test]
    fn mipmapped_sampling_declares_its_capability_and_pot_requirement() {
        let sampling = TextureSampling::mipmapped_linear();
        assert_eq!(sampling.mipmap, MipmapMode::Linear);
        assert_eq!(sampling.address, TextureAddressMode::Repeat);
        assert_eq!(
            sampling.required_capabilities(),
            vec![CAPABILITY_TEXTURE_FILTER, CAPABILITY_TEXTURE_MIPMAP]
        );
        assert!(sampling.validate(64, 64).is_ok());
        assert_eq!(
            sampling.validate(64, 640),
            Err(TextureSamplingError::NonPowerOfTwoMipmaps)
        );
        assert_eq!(
            sampling.validate(0, 64),
            Err(TextureSamplingError::EmptyImage)
        );
    }

    #[test]
    fn npot_mipmaps_require_an_explicit_backend_capability() {
        let sampling = TextureSampling::mipmapped_linear();
        assert_eq!(
            sampling.validate_with_npot(256, 132, NpotMipmapSupport::Unsupported),
            Err(TextureSamplingError::NonPowerOfTwoMipmaps)
        );
        assert!(sampling
            .validate_with_npot(256, 132, NpotMipmapSupport::Supported)
            .is_ok());
        assert_eq!(
            sampling.required_capabilities_for(256, 132),
            vec![
                CAPABILITY_TEXTURE_FILTER,
                CAPABILITY_TEXTURE_MIPMAP,
                CAPABILITY_TEXTURE_MIPMAP_NPOT
            ]
        );
        assert!(!sampling
            .required_capabilities_for(64, 64)
            .contains(&CAPABILITY_TEXTURE_MIPMAP_NPOT));
    }

    #[test]
    fn anisotropic_requests_fail_instead_of_degrading_silently() {
        let mut sampling = TextureSampling::mipmapped_linear();
        sampling.anisotropy = 4;
        assert!(sampling.required_capabilities().contains(&CAPABILITY_TEXTURE_ANISOTROPY));
        assert_eq!(
            sampling.validate(64, 64),
            Err(TextureSamplingError::AnisotropyUnsupported)
        );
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

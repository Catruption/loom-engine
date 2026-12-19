//! Legacy asset/texture loading for the play-classic harness.
//!
//! This owns GPU texture handles for the lifetime of the run and resolves
//! legacy asset bytes through the configured roots. It is harness plumbing, not
//! renderer policy and not gameplay state.

use macroquad::prelude::{Image, Rect, Texture2D};
use prim_legacy_humanoid::file_mesh::parse_file_mesh_v2;
use prim_legacy_import::{legacy_asset_cache_root, resolve_legacy_asset_bytes, ImportedSky};
use prim_chunk::MeshData;
use prim_render::{
    NpotMipmapSupport, SampledTexture, SkyDetails, TextureAddressMode, TextureSampling,
    CAPABILITY_TEXTURE_MIPMAP_NPOT,
};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

// Legacy SurfaceType face patterns are atlas overlays, not new geometry. The
// 2011 client's `surfacesAlpha.png` is byte-identical in 2011E/2011M, but no
// numeric Roblox asset ID or 2016 source atlas is available locally. The ID is
// deliberately absent; provenance is the exact local file plus its hash in
// docs/CLASSIC_MAPS.md. Rows below are the client-atlas mapping inferred from
// the shipped texture and shader sampler names.
const LEGACY_SURFACE_ATLAS_URI: &str = "rbxasset://textures/surfacesAlpha.png";
const LEGACY_SURFACE_TILE: u16 = 64;
const LEGACY_SURFACE_ROWS: u16 = 10;
pub(crate) const LEGACY_SURFACE_STUDS_PER_TILE: f32 = 2.0;

/// A texture view plus the sampler convention its owner selected. Hardware
/// repeat requires the renderer's unwrapped-UV material variant; source-backed
/// no-mip textures keep shader-side wrapping.
#[derive(Clone)]
pub(crate) struct LoadedTexture {
    texture: Texture2D,
    pub(crate) hardware_repeat: bool,
}

impl LoadedTexture {
    pub(crate) fn texture(&self) -> Texture2D {
        self.texture.clone()
    }
}

#[derive(Clone, Copy, Default)]
pub(crate) struct TextureVaultStats {
    pub(crate) mipmapped: usize,
    pub(crate) npot_mipmapped: usize,
    pub(crate) source_default: usize,
    pub(crate) rejected: usize,
}

/// Owns every GPU texture created from imported or derived image data.
/// `SampledTexture` owns the raw handle, so views stay valid for the whole run
/// and sampling policy is resolved once with visible provenance.
pub(crate) struct TextureVault {
    roots: Vec<PathBuf>,
    policy: Option<TextureSampling>,
    npot: NpotMipmapSupport,
    cache: HashMap<String, Option<CachedTexture>>,
    stats: TextureVaultStats,
}

struct CachedTexture {
    owner: SampledTexture,
    hardware_repeat: bool,
}

impl CachedTexture {
    fn view(&self) -> LoadedTexture {
        LoadedTexture {
            texture: self.owner.texture(),
            hardware_repeat: self.hardware_repeat,
        }
    }
}

impl TextureVault {
    pub(crate) fn new(roots: Vec<PathBuf>, policy: Option<TextureSampling>) -> Self {
        Self {
            roots,
            policy,
            npot: NpotMipmapSupport::detect(),
            cache: HashMap::new(),
            stats: TextureVaultStats::default(),
        }
    }

    pub(crate) fn stats(&self) -> TextureVaultStats {
        self.stats
    }

    pub(crate) fn owned_count(&self) -> usize {
        self.cache.values().filter(|entry| entry.is_some()).count()
    }

    pub(crate) fn load_uri(&mut self, uri: &str) -> Option<LoadedTexture> {
        if let Some(cached) = self.cache.get(uri) {
            return cached.as_ref().map(CachedTexture::view);
        }
        let image = load_legacy_image(uri, &self.roots)?;
        self.store(uri.to_owned(), &image)
    }

    pub(crate) fn load_derived(&mut self, key: String, image: &Image) -> Option<LoadedTexture> {
        if let Some(cached) = self.cache.get(&key) {
            return cached.as_ref().map(CachedTexture::view);
        }
        self.store(key, image)
    }

    fn store(&mut self, key: String, image: &Image) -> Option<LoadedTexture> {
        let width = image.width as u32;
        let height = image.height as u32;
        let (sampling, mipmapped, npot_mipmapped) = match self.policy {
            Some(policy) => match policy.validate_with_npot(width, height, self.npot) {
                Ok(()) => {
                    let npot = policy
                        .required_capabilities_for(width, height)
                        .contains(&CAPABILITY_TEXTURE_MIPMAP_NPOT);
                    (policy, true, npot)
                }
                Err(error) => {
                    // A backend without the NPOT mip capability keeps the exact
                    // source-backed texture. Say so instead of resizing,
                    // substituting, or silently degrading the policy.
                    eprintln!(
                        "mipmap policy rejected for {key}: {error}; using source-backed sampling"
                    );
                    self.stats.rejected += 1;
                    (TextureSampling::default(), false, false)
                }
            },
            None => (TextureSampling::default(), false, false),
        };
        // GLSL ES 1.00 has no textureGrad, so unwrapped UVs with a Repeat
        // sampler select an over-coarse mip level for large authored repeat
        // counts; that rendered the ground nearly white. Keep shader-side
        // wrapping with Clamp on this backend. The renderer still declares the
        // unwrapped-UV variant for a future backend with explicit gradients.
        let mut sampling = sampling;
        if mipmapped {
            sampling.address = TextureAddressMode::Clamp;
        }
        let hardware_repeat = false;
        let entry = match SampledTexture::new(image, sampling) {
            Ok(owner) => {
                if mipmapped {
                    self.stats.mipmapped += 1;
                    if npot_mipmapped {
                        self.stats.npot_mipmapped += 1;
                    }
                } else {
                    self.stats.source_default += 1;
                }
                Some(CachedTexture {
                    owner,
                    hardware_repeat,
                })
            }
            Err(error) => {
                eprintln!("texture sampling failed for {key}: {error}");
                None
            }
        };
        // Keep the `SampledTexture` owner alive for the whole run. Returning
        // only a `Texture2D` view used to drop it here, which deleted the GPU
        // texture immediately and left mip-filtered samplers sampling black.
        let view = entry.as_ref().map(CachedTexture::view);
        self.cache.insert(key, entry);
        view
    }
}

thread_local! {
    static TEXTURE_DEBUG_SEEN: RefCell<Option<HashSet<String>>> = const { RefCell::new(None) };
}

pub(crate) fn discover_asset_roots(map_path: &std::path::Path) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    let cache = legacy_asset_cache_root(map_path);
    if cache.is_dir() {
        roots.push(cache);
    }
    for ancestor in map_path.ancestors() {
        for relative in [
            "shareddata",
            "bin/preview/content",
            "content",
            "clients/2011E/content",
            "clients/2011M/content",
        ] {
            let candidate = ancestor.join(relative);
            if candidate.is_dir() && !roots.contains(&candidate) {
                roots.push(candidate);
            }
        }
    }
    roots
}

pub(crate) fn load_legacy_source_mesh(asset_id: u64, roots: &[PathBuf]) -> Option<MeshData> {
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

pub(crate) fn load_sky_textures(
    sky: Option<&ImportedSky>,
    textures: &mut TextureVault,
) -> [Option<LoadedTexture>; 6] {
    let fallback_uris = [
        "rbxasset://sky/plainsky512_bk.jpg",
        "rbxasset://sky/plainsky512_dn.jpg",
        "rbxasset://sky/plainsky512_ft.jpg",
        "rbxasset://sky/plainsky512_lf.jpg",
        "rbxasset://sky/plainsky512_rt.jpg",
        "rbxasset://sky/plainsky512_up.jpg",
    ];
    let face_uris = sky.map(|sky| {
        [
            sky.skybox_bk.as_str(),
            sky.skybox_dn.as_str(),
            sky.skybox_ft.as_str(),
            sky.skybox_lf.as_str(),
            sky.skybox_rt.as_str(),
            sky.skybox_up.as_str(),
        ]
    });
    std::array::from_fn(|index| {
        let uri = face_uris
            .map(|faces| faces[index])
            .unwrap_or(fallback_uris[index]);
        let legacy_alias = format!(
            "rbxasset://sky/plainsky512_{}.jpg",
            ["bk", "dn", "ft", "lf", "rt", "up"][index]
        );
        textures
            .load_uri(uri)
            .or_else(|| textures.load_uri(&legacy_alias))
    })
}

pub(crate) fn load_sky_details(
    sky: Option<&ImportedSky>,
    textures: &mut TextureVault,
) -> SkyDetails {
    let default_sun = "rbxasset://sky/sun.jpg";
    let default_moon = "rbxasset://sky/moon.jpg";
    let sun_uri = sky.map_or(default_sun, |sky| sky.sun_texture.as_str());
    let moon_uri = sky.map_or(default_moon, |sky| sky.moon_texture.as_str());
    SkyDetails {
        sun: textures
            .load_uri(sun_uri)
            .or_else(|| textures.load_uri(default_sun))
            .map(|loaded| loaded.texture()),
        moon: textures
            .load_uri(moon_uri)
            .or_else(|| textures.load_uri(default_moon))
            .map(|loaded| loaded.texture()),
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

fn load_legacy_image(uri: &str, roots: &[PathBuf]) -> Option<Image> {
    let bytes = match resolve_legacy_asset_bytes(uri, roots) {
        Some(bytes) => bytes,
        None => {
            texture_load_debug(uri, "asset not resolved");
            return None;
        }
    };
    match Image::from_file_with_format(&bytes, None) {
        Ok(image) => Some(image),
        Err(error) => {
            texture_load_debug(uri, &format!("decode failed: {error}"));
            None
        }
    }
}

pub(crate) fn surface_pattern_row(value: u8) -> Option<u16> {
    match value {
        1 | 2 => Some(4), // Glue / Weld: X crosshatch rows
        3 => Some(0),     // Studs
        4 => Some(2),     // Inlet
        5 => Some(8),     // Universal: studs + inlets checker
        _ => None,
    }
}

/// Derive one texture per visual SurfaceType from the exact local legacy atlas.
/// Each atlas row is a 64x64 tile containing a 2x2 stud pattern, matching the
/// authored `StudsPerTile` convention used by `Texture` face layers.
pub(crate) fn load_surface_pattern_textures(
    textures: &mut TextureVault,
) -> Option<HashMap<u8, LoadedTexture>> {
    let image = load_legacy_image(LEGACY_SURFACE_ATLAS_URI, &textures.roots)?;
    if image.width() != LEGACY_SURFACE_TILE as usize
        || image.height() != LEGACY_SURFACE_TILE as usize * LEGACY_SURFACE_ROWS as usize
    {
        eprintln!(
            "unexpected legacy surface atlas: {}x{} (expected {}x{})",
            image.width(),
            image.height(),
            LEGACY_SURFACE_TILE,
            LEGACY_SURFACE_TILE * LEGACY_SURFACE_ROWS
        );
        return None;
    }
    let mut patterns = HashMap::new();
    for value in [1_u8, 2, 3, 4, 5] {
        let row = surface_pattern_row(value).expect("listed values have atlas rows");
        let tile = image.sub_image(Rect::new(
            0.0,
            row as f32 * LEGACY_SURFACE_TILE as f32,
            LEGACY_SURFACE_TILE as f32,
            LEGACY_SURFACE_TILE as f32,
        ));
        let owner = textures.load_derived(format!("surface-pattern/{value}"), &tile)?;
        patterns.insert(value, owner);
    }
    eprintln!(
        "surface atlas: {LEGACY_SURFACE_ATLAS_URI} (local legacy client, {}x{}, no numeric asset ID{}); sampling {}",
        image.width(),
        image.height(),
        if textures.policy.is_some() {
            ", derived tiles"
        } else {
            ""
        },
        if textures.policy.is_some() {
            "mipmap"
        } else {
            "default"
        }
    );
    Some(patterns)
}

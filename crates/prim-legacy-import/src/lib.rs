//! A deliberately narrow importer for readable Roblox XML places.
//!
//! It converts block/sphere geometry and stores script source as inert project
//! data. Unsupported instance classes are reported; scripts are never executed.

use prim_chunk::{BoxChunk, Chunk, CylinderChunk, SphereChunk, WedgeChunk};
use prim_asset::{write_project, AssetEntry, AssetError, PackageFile, ProjectManifest};
use prim_math::{Mat3, Pose, Quat, Vec3};
use quick_xml::events::{BytesStart, Event};
use quick_xml::Reader;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::io::{Seek, Write};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq)]
pub struct ImportedPart {
    pub name: String,
    pub path: Vec<String>,
    /// Roblox instance referent, used to resolve joint endpoints to parts.
    pub referent: String,
    pub shape: Chunk,
    pub pose: Pose,
    pub color_rgb: [u8; 3],
    /// Authored `Material` token from `App/include/util/PartMaterial.h`. This
    /// is provenance: it selects the source shader config and exact diffuse
    /// map, never a guessed texture.
    pub material: LegacyMaterial,
    /// Authored `Friction` property. Source `PartInstance::defaultFriction()`
    /// is 0.3; Chaos Canyon writes 0.3 explicitly on its parts.
    pub friction: f32,
    pub transparency: f32,
    pub anchored: bool,
    pub can_collide: bool,
    pub is_spawn: bool,
    /// Whether this instance lives in the simulated world. StarterPack tools
    /// are retained as authored assets and anchor sources, but are not world
    /// bodies; Roblox does not simulate them until a character equips them.
    pub simulated: bool,
    /// Legacy `SurfaceType` per face, in `NormalId` order:
    /// Right, Top, Back, Left, Bottom, Front. Weld-like surfaces form authored
    /// joints with a touching neighbour even without an explicit `Weld` item.
    pub surfaces: [u8; 6],
}

/// The source `PartMaterial` values used by classic places. Values are exact
/// hex constants from `App/include/util/PartMaterial.h`; no adjacent value is
/// treated as a substitute.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LegacyMaterial {
    Plastic,
    Wood,
    Slate,
    DiamondPlate,
    Aluminum,
    Grass,
    Ice,
    Other(u16),
}

impl LegacyMaterial {
    pub const PLASTIC: u16 = 0x0100;
    pub const WOOD: u16 = 0x0200;
    pub const SLATE: u16 = 0x0320;
    pub const DIAMONDPLATE: u16 = 0x0420;
    pub const ALUMINUM: u16 = 0x0430;
    pub const GRASS: u16 = 0x0500;
    pub const ICE: u16 = 0x0600;

    pub fn from_source(value: u16) -> Self {
        match value {
            Self::PLASTIC => Self::Plastic,
            Self::WOOD => Self::Wood,
            Self::SLATE => Self::Slate,
            Self::DIAMONDPLATE => Self::DiamondPlate,
            Self::ALUMINUM => Self::Aluminum,
            Self::GRASS => Self::Grass,
            Self::ICE => Self::Ice,
            other => Self::Other(other),
        }
    }

    pub fn source_value(self) -> u16 {
        match self {
            Self::Plastic => Self::PLASTIC,
            Self::Wood => Self::WOOD,
            Self::Slate => Self::SLATE,
            Self::DiamondPlate => Self::DIAMONDPLATE,
            Self::Aluminum => Self::ALUMINUM,
            Self::Grass => Self::GRASS,
            Self::Ice => Self::ICE,
            Self::Other(value) => value,
        }
    }

    /// Exact diffuse-map IDs from `App/util/LegacyContentTable.cpp`. `None`
    /// means the source material has no diffuse map in that table.
    pub fn diffuse_asset_id(self) -> Option<u64> {
        match self {
            Self::Plastic => Some(153_465_628),
            Self::Wood => Some(153_465_837),
            Self::Slate => Some(153_465_732),
            Self::DiamondPlate => Some(153_465_505),
            // The 2016 content table maps both paths to one ID.
            Self::Aluminum | Self::Ice => Some(153_465_459),
            Self::Grass => Some(153_465_576),
            Self::Other(_) => None,
        }
    }

    /// Source `shaders/source/material.hlsl` albedo term. `diffuse` is the
    /// sampled `[r, g, b, a]` map; `None` records that the exact map was not
    /// retrievable, so the authored BrickColor is retained instead of a grey
    /// fallback. `CFG_OPT_DIFFUSE_CONST` (Ice/Aluminum) ignores the map entirely.
    pub fn albedo_rgb(self, brick: [u8; 3], diffuse: Option<[u8; 4]>) -> [u8; 3] {
        let sample = |channel: usize| -> u8 {
            let base = brick[channel] as u32;
            match (self, diffuse) {
                (Self::Ice | Self::Aluminum, _) => base as u8,
                (Self::Grass, Some(diffuse)) => {
                    let alpha = diffuse[3] as u32;
                    let tinted = (255 * (255 - alpha) + base * alpha + 127) / 255;
                    ((tinted * diffuse[channel] as u32 + 127) / 255) as u8
                }
                (_, Some(diffuse)) => ((base * diffuse[channel] as u32 + 127) / 255) as u8,
                (_, None) => base as u8,
            }
        };
        [sample(0), sample(1), sample(2)]
    }
}

/// The general relation kind behind a legacy joint class. This is the data the
/// runtime will turn into a `RelationStore` link; the source class is retained
/// separately for provenance.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ImportedJointKind {
    Weld,
    Motor,
    Snap,
    Constraint,
}

/// A legacy `JointInstance` (or `WeldConstraint`) reduced to typed relation
/// data: two endpoint paths and two local frames. No engine class is created.
#[derive(Clone, Debug, PartialEq)]
pub struct ImportedJoint {
    pub name: String,
    pub path: Vec<String>,
    /// Source Roblox class, kept as provenance rather than as an engine type.
    pub class: String,
    pub kind: ImportedJointKind,
    pub part0_referent: String,
    pub part1_referent: String,
    /// Resolved endpoint paths, `None` when the referenced instance is absent
    /// or `null` (common for `Snap` joints that attach at runtime).
    pub part0_path: Option<Vec<String>>,
    pub part1_path: Option<Vec<String>>,
    pub c0: Pose,
    pub c1: Pose,
    pub enabled: bool,
    pub desired_angle: Option<f32>,
    pub max_velocity: Option<f32>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ImportedMap {
    pub parts: Vec<ImportedPart>,
    pub joints: Vec<ImportedJoint>,
    pub scripts: Vec<ImportedScript>,
    pub tools: Vec<ImportedTool>,
    pub decals: Vec<ImportedDecal>,
    pub meshes: Vec<ImportedMesh>,
    pub lighting: LegacyLighting,
    pub sky: Option<ImportedSky>,
    pub skipped_classes: BTreeMap<String, usize>,
    /// Joint endpoints whose referent did not resolve to an instance in the place.
    pub unresolved_joint_endpoints: usize,
    /// Rigid relations derived from touching legacy `SurfaceType` faces.
    pub derived_surface_welds: usize,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportedSky {
    pub skybox_bk: String,
    pub skybox_dn: String,
    pub skybox_ft: String,
    pub skybox_lf: String,
    pub skybox_rt: String,
    pub skybox_up: String,
    pub sun_texture: String,
    pub moon_texture: String,
    pub celestial_bodies_shown: bool,
    pub star_count: u32,
    pub sun_angular_size: f32,
    pub moon_angular_size: f32,
}

/// The small, old-style world lighting state retained from source places.
/// The renderer derives key/fill direction and color from the clock, latitude,
/// and color shifts exactly as the traced default shader does; this structure
/// only carries authored values and provenance.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LegacyLighting {
    pub ambient: [f32; 3],
    pub outdoor_ambient: [f32; 3],
    /// Legacy `SpotLightV9` provenance. The default shader derives its key and
    /// fill from `clock_time`, so this is retained but not treated as the sun.
    #[serde(default, alias = "sunColor")]
    pub spot_light_color: [f32; 3],
    pub brightness: f32,
    pub clock_time: f32,
    /// Source `LightingParameters::BROWN_UNIVERSITY_LATITUDE`.
    #[serde(default = "default_geographic_latitude")]
    pub geographic_latitude: f32,
    #[serde(default)]
    pub color_shift_top: [f32; 3],
    #[serde(default)]
    pub color_shift_bottom: [f32; 3],
    #[serde(default)]
    pub global_shadows: bool,
    pub fog_color: [f32; 3],
    pub fog_start: f32,
    pub fog_end: f32,
}

fn default_geographic_latitude() -> f32 {
    41.7333
}

impl Default for LegacyLighting {
    fn default() -> Self {
        Self {
            ambient: [0.5; 3],
            outdoor_ambient: [0.5; 3],
            spot_light_color: [0.75; 3],
            brightness: 1.0,
            clock_time: 14.0,
            geographic_latitude: default_geographic_latitude(),
            color_shift_top: [0.0; 3],
            color_shift_bottom: [0.0; 3],
            global_shadows: false,
            fog_color: [0.75; 3],
            fog_start: 0.0,
            fog_end: 100_000.0,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ImportedMesh {
    pub path: Vec<String>,
    pub parent_path: Vec<String>,
    /// Authoritative parent identity; instance paths can repeat in old places.
    pub parent_referent: String,
    /// Source class provenance: `CylinderMesh` or `SpecialMesh`.
    pub class: String,
    pub mesh_id: String,
    pub texture_id: String,
    /// Roblox `SpecialMesh.MeshType`; primitive cylinders use `4`.
    pub mesh_type: u8,
    pub scale: Vec3,
    pub offset: Vec3,
    pub vertex_color: Vec3,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ImportedTool {
    pub name: String,
    pub path: Vec<String>,
    /// Descendant `Handle` part, resolved after the full instance tree is read.
    pub handle_path: Option<Vec<String>>,
    pub handle_referent: Option<String>,
    pub grip: Pose,
    pub texture_id: String,
    pub requires_handle: bool,
    pub enabled: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportedDecal {
    pub name: String,
    pub path: Vec<String>,
    pub parent_path: Vec<String>,
    /// Authoritative parent identity; instance paths can repeat in old places.
    pub parent_referent: String,
    /// Source class provenance: `Decal` or `Texture`.
    pub class: String,
    pub face: u8,
    pub texture: String,
    pub transparency: f32,
    /// `Texture` tiles; `Decal` stretches once across the face.
    pub tiled: bool,
    pub studs_per_tile_u: f32,
    pub studs_per_tile_v: f32,
    pub offset_studs_u: f32,
    pub offset_studs_v: f32,
    pub z_index: i32,
}

impl ImportedMap {
    /// Serialize just the scene document. This is the interchange payload a
    /// runtime loader consumes; the `.prim.zip` writer stores the same bytes
    /// alongside scripts and assets.
    pub fn scene_json_bytes(&self) -> Result<Vec<u8>, LegacyPackageError> {
        let script_ids: Vec<_> = self.scripts.iter().enumerate().map(|(index, _)| format!("script-{index:04}")).collect();
        let tool_ids: Vec<_> = self.tools.iter().enumerate().map(|(index, _)| format!("tool-{index:04}")).collect();
        let decal_ids: Vec<_> = self.decals.iter().enumerate().map(|(index, _)| format!("decal-{index:04}")).collect();
        let mesh_ids: Vec<_> = self.meshes.iter().enumerate().map(|(index, _)| format!("mesh-{index:04}")).collect();
        let sky_ids: Vec<_> = self.sky.iter().enumerate().map(|(index, _)| format!("sky-{index:04}")).collect();
        let scene = build_scene_asset(self, &script_ids, &tool_ids, &decal_ids, &mesh_ids, &sky_ids);
        Ok(serde_json::to_vec_pretty(&scene)?)
    }

    /// Convert the imported geometry and inert scripts into a portable
    /// `.prim.zip` package. Script source is stored as ordinary UTF-8 files;
    /// the scene JSON records typed geometry and references script entries.
    pub fn write_prim_package<W: Write + Seek>(
        &self,
        writer: W,
        project_id: impl Into<String>,
        name: impl Into<String>,
    ) -> Result<W, LegacyPackageError> {
        self.write_prim_package_with_asset_roots(writer, project_id, name, &[])
    }

    pub fn write_prim_package_with_asset_roots<W: Write + Seek>(
        &self,
        writer: W,
        project_id: impl Into<String>,
        name: impl Into<String>,
        asset_roots: &[PathBuf],
    ) -> Result<W, LegacyPackageError> {
        let mut manifest = ProjectManifest::new(project_id, name);
        let mut uris = std::collections::BTreeSet::new();
        for uri in self.tools.iter().map(|tool| tool.texture_id.as_str())
            .chain(self.decals.iter().map(|decal| decal.texture.as_str()))
            .chain(self.meshes.iter().flat_map(|mesh| [mesh.mesh_id.as_str(), mesh.texture_id.as_str()]))
        {
            if !uri.is_empty() { uris.insert(uri.to_owned()); }
        }
        if let Some(sky) = &self.sky {
            for uri in [
                &sky.skybox_bk, &sky.skybox_dn, &sky.skybox_ft, &sky.skybox_lf,
                &sky.skybox_rt, &sky.skybox_up, &sky.sun_texture, &sky.moon_texture,
            ] {
                if !uri.is_empty() { uris.insert(uri.clone()); }
            }
        }
        let resolved_assets = resolve_assets(&uris, asset_roots);
        let resource_ids: BTreeMap<_, _> = resolved_assets.iter().map(|asset| (asset.uri.clone(), asset.id.clone())).collect();
        let script_ids: Vec<_> = self.scripts.iter().enumerate().map(|(index, _)| format!("script-{index:04}")).collect();
        let tool_ids: Vec<_> = self.tools.iter().enumerate().map(|(index, _)| format!("tool-{index:04}")).collect();
        let decal_ids: Vec<_> = self.decals.iter().enumerate().map(|(index, _)| format!("decal-{index:04}")).collect();
        let mesh_ids: Vec<_> = self.meshes.iter().enumerate().map(|(index, _)| format!("mesh-{index:04}")).collect();
        let sky_ids: Vec<_> = self.sky.iter().enumerate().map(|(index, _)| format!("sky-{index:04}")).collect();
        let scene = build_scene_asset(self, &script_ids, &tool_ids, &decal_ids, &mesh_ids, &sky_ids);
        let scene_bytes = serde_json::to_vec_pretty(&scene)?;
        let mut files = vec![PackageFile { path: "scene.json".into(), bytes: scene_bytes.clone() }];
        manifest.entries.push(AssetEntry {
            id: "scene".into(),
            path: "scene.json".into(),
            media_type: "application/vnd.prim.scene+json".into(),
            size_bytes: scene_bytes.len() as u64,
            capabilities: ["scene".into(), "geometry".into(), "relations".into()].into_iter().collect(),
            dependencies: script_ids.iter().chain(&tool_ids).chain(&decal_ids).chain(&mesh_ids).chain(&sky_ids).cloned().collect(),
            metadata: BTreeMap::new(),
            extensions: BTreeMap::new(),
        });
        manifest.default_scene = Some("scene".into());

        for (index, script) in self.scripts.iter().enumerate() {
            let id = &script_ids[index];
            let path = format!("scripts/{index:04}.lua");
            let bytes = script.source.as_bytes().to_vec();
            let mut metadata = BTreeMap::new();
            metadata.insert("instancePath".into(), json!(script.path));
            metadata.insert("scriptKind".into(), json!(script.kind));
            metadata.insert("disabled".into(), Value::Bool(script.disabled));
            files.push(PackageFile { path: path.clone(), bytes: bytes.clone() });
            manifest.entries.push(AssetEntry {
                id: id.clone(),
                path,
                media_type: "text/x-lua".into(),
                size_bytes: bytes.len() as u64,
                capabilities: ["script".into(), "source".into()].into_iter().collect(),
                dependencies: Vec::new(),
                metadata,
                extensions: BTreeMap::new(),
            });
        }
        for (index, tool) in self.tools.iter().enumerate() {
            let id = &tool_ids[index];
            let path = format!("tools/{index:04}.json");
            let data = SceneTool {
                name: tool.name.clone(),
                path: tool.path.clone(),
                handle_path: tool.handle_path.clone(),
                grip_position: tool.grip.position.to_array(),
                grip_rotation: tool.grip.frame.to_quat().to_array(),
                texture_id: tool.texture_id.clone(),
                texture_asset: resource_ids.get(&tool.texture_id).cloned(),
                requires_handle: tool.requires_handle,
                enabled: tool.enabled,
            };
            let bytes = serde_json::to_vec_pretty(&data)?;
            files.push(PackageFile { path: path.clone(), bytes: bytes.clone() });
            manifest.entries.push(AssetEntry {
                id: id.clone(),
                path,
                media_type: "application/vnd.prim.tool+json".into(),
                size_bytes: bytes.len() as u64,
                capabilities: ["tool".into(), "attachable".into()].into_iter().collect(),
                dependencies: resource_ids.get(&tool.texture_id).cloned().into_iter().collect(),
                metadata: BTreeMap::new(),
                extensions: BTreeMap::new(),
            });
        }
        for (index, decal) in self.decals.iter().enumerate() {
            let id = &decal_ids[index];
            let path = format!("decals/{index:04}.json");
            let data = SceneDecal {
                name: decal.name.clone(),
                path: decal.path.clone(),
                parent_path: decal.parent_path.clone(),
                face: decal.face,
                texture: decal.texture.clone(),
                texture_asset: resource_ids.get(&decal.texture).cloned(),
                transparency: decal.transparency,
            };
            let bytes = serde_json::to_vec_pretty(&data)?;
            files.push(PackageFile { path: path.clone(), bytes: bytes.clone() });
            manifest.entries.push(AssetEntry {
                id: id.clone(),
                path,
                media_type: "application/vnd.prim.surface-mark+json".into(),
                size_bytes: bytes.len() as u64,
                capabilities: ["surface-mark".into(), "texture-reference".into()].into_iter().collect(),
                dependencies: resource_ids.get(&decal.texture).cloned().into_iter().collect(),
                metadata: BTreeMap::new(),
                extensions: BTreeMap::new(),
            });
        }
        for (index, mesh) in self.meshes.iter().enumerate() {
            let id = &mesh_ids[index];
            let path = format!("meshes/{index:04}.json");
            let data = SceneMesh {
                path: mesh.path.clone(),
                parent_path: mesh.parent_path.clone(),
                mesh_id: mesh.mesh_id.clone(),
                texture_id: mesh.texture_id.clone(),
                mesh_asset: resource_ids.get(&mesh.mesh_id).cloned(),
                texture_asset: resource_ids.get(&mesh.texture_id).cloned(),
                mesh_type: mesh.mesh_type,
                scale: mesh.scale.to_array(),
                offset: mesh.offset.to_array(),
                vertex_color: mesh.vertex_color.to_array(),
            };
            let bytes = serde_json::to_vec_pretty(&data)?;
            files.push(PackageFile { path: path.clone(), bytes: bytes.clone() });
            manifest.entries.push(AssetEntry {
                id: id.clone(),
                path,
                media_type: "application/vnd.prim.mesh-modifier+json".into(),
                size_bytes: bytes.len() as u64,
                capabilities: ["mesh-modifier".into(), "texture-reference".into()].into_iter().collect(),
                dependencies: [resource_ids.get(&mesh.mesh_id), resource_ids.get(&mesh.texture_id)]
                    .into_iter().flatten().cloned().collect(),
                metadata: BTreeMap::new(),
                extensions: BTreeMap::new(),
            });
        }
        if let Some(sky) = &self.sky {
            let path = "environment/sky.json".to_owned();
            let texture_asset = |uri: &str| resource_ids.get(uri).cloned();
            let data = SceneSky {
                skybox_bk: sky.skybox_bk.clone(), skybox_dn: sky.skybox_dn.clone(),
                skybox_ft: sky.skybox_ft.clone(), skybox_lf: sky.skybox_lf.clone(),
                skybox_rt: sky.skybox_rt.clone(), skybox_up: sky.skybox_up.clone(),
                face_assets: [
                    texture_asset(&sky.skybox_bk), texture_asset(&sky.skybox_dn),
                    texture_asset(&sky.skybox_ft), texture_asset(&sky.skybox_lf),
                    texture_asset(&sky.skybox_rt), texture_asset(&sky.skybox_up),
                ],
                sun_texture: sky.sun_texture.clone(), moon_texture: sky.moon_texture.clone(),
                sun_texture_asset: texture_asset(&sky.sun_texture), moon_texture_asset: texture_asset(&sky.moon_texture),
                celestial_bodies_shown: sky.celestial_bodies_shown, star_count: sky.star_count,
                sun_angular_size: sky.sun_angular_size, moon_angular_size: sky.moon_angular_size,
            };
            let bytes = serde_json::to_vec_pretty(&data)?;
            files.push(PackageFile { path: path.clone(), bytes: bytes.clone() });
            manifest.entries.push(AssetEntry {
                id: sky_ids[0].clone(), path, media_type: "application/vnd.prim.sky-environment+json".into(),
                size_bytes: bytes.len() as u64,
                capabilities: ["environment".into(), "cubemap".into(), "celestial".into()].into_iter().collect(),
                dependencies: data.face_assets.iter().chain([&data.sun_texture_asset, &data.moon_texture_asset]).flatten().cloned().collect(),
                metadata: BTreeMap::new(), extensions: BTreeMap::new(),
            });
        }
        let mut written_asset_paths = std::collections::BTreeSet::new();
        for asset in &resolved_assets {
            // The same exact ID can appear under several legacy URL spellings;
            // keep every URI dependency while writing one package entry.
            if !written_asset_paths.insert(asset.path.clone()) { continue; }
            files.push(PackageFile { path: asset.path.clone(), bytes: asset.bytes.clone() });
            let mut metadata = BTreeMap::new();
            metadata.insert("sourceUri".into(), Value::String(asset.uri.clone()));
            manifest.entries.push(AssetEntry {
                id: asset.id.clone(),
                path: asset.path.clone(),
                media_type: asset.media_type.clone(),
                size_bytes: asset.bytes.len() as u64,
                capabilities: [asset.capability.clone(), "legacy-source".into()].into_iter().collect(),
                dependencies: Vec::new(),
                metadata,
                extensions: BTreeMap::new(),
            });
        }
        Ok(write_project(writer, &manifest, &files)?)
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SceneAsset {
    format_version: u32,
    lighting: LegacyLighting,
    parts: Vec<ScenePart>,
    /// Joint data expressed as typed relations over part paths. This is the
    /// source form the relation runtime consumes in slice 2.
    joints: Vec<SceneJoint>,
    scripts: Vec<String>,
    tools: Vec<String>,
    decals: Vec<String>,
    meshes: Vec<String>,
    skies: Vec<String>,
    /// Generic inlined surface layers, resolved to parent parts by the runtime.
    surface_layers: Vec<SceneSurfaceLayer>,
    /// Generic grip frames, resolved to `AnchorSet` entries on handle parts.
    attachments: Vec<SceneAttachment>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SceneSurfaceLayer {
    parent_path: Vec<String>,
    parent_referent: String,
    /// Roblox `NormalId` face: Right, Top, Back, Left, Bottom, Front.
    face: u8,
    texture_uri: String,
    opacity: f32,
    tiled: bool,
    studs_per_tile_u: f32,
    studs_per_tile_v: f32,
    offset_studs_u: f32,
    offset_studs_v: f32,
    z_index: i32,
    source_class: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SceneAttachment {
    parent_path: Vec<String>,
    parent_referent: String,
    label: String,
    position: [f32; 3],
    rotation: [f32; 4],
    source_class: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ScenePart {
    name: String,
    path: Vec<String>,
    referent: String,
    shape: SceneShape,
    position: [f32; 3],
    rotation: [f32; 4],
    color_rgb: [u8; 3],
    friction: f32,
    transparency: f32,
    anchored: bool,
    can_collide: bool,
    is_spawn: bool,
    simulated: bool,
    /// Authored legacy `SurfaceType` per face in `NormalId` order. This is
    /// source data used for both surface joints and visual surface patterns.
    surfaces: [u8; 6],
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SceneJoint {
    name: String,
    path: Vec<String>,
    class: String,
    kind: ImportedJointKind,
    part0: Option<Vec<String>>,
    part1: Option<Vec<String>>,
    /// Unique instance IDs. Paths can repeat in Roblox; referents cannot, so
    /// the runtime prefers these when resolving endpoints.
    part0_referent: String,
    part1_referent: String,
    c0_position: [f32; 3],
    c0_rotation: [f32; 4],
    c1_position: [f32; 3],
    c1_rotation: [f32; 4],
    enabled: bool,
    desired_angle: Option<f32>,
    max_velocity: Option<f32>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SceneTool {
    name: String,
    path: Vec<String>,
    handle_path: Option<Vec<String>>,
    grip_position: [f32; 3],
    grip_rotation: [f32; 4],
    texture_id: String,
    texture_asset: Option<String>,
    requires_handle: bool,
    enabled: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SceneMesh {
    path: Vec<String>,
    parent_path: Vec<String>,
    mesh_id: String,
    texture_id: String,
    mesh_asset: Option<String>,
    texture_asset: Option<String>,
    mesh_type: u8,
    scale: [f32; 3],
    offset: [f32; 3],
    vertex_color: [f32; 3],
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SceneDecal {
    name: String,
    path: Vec<String>,
    parent_path: Vec<String>,
    face: u8,
    texture: String,
    texture_asset: Option<String>,
    transparency: f32,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SceneSky {
    skybox_bk: String,
    skybox_dn: String,
    skybox_ft: String,
    skybox_lf: String,
    skybox_rt: String,
    skybox_up: String,
    face_assets: [Option<String>; 6],
    sun_texture: String,
    moon_texture: String,
    sun_texture_asset: Option<String>,
    moon_texture_asset: Option<String>,
    celestial_bodies_shown: bool,
    star_count: u32,
    sun_angular_size: f32,
    moon_angular_size: f32,
}

struct ResolvedAsset {
    id: String,
    uri: String,
    path: String,
    media_type: String,
    capability: String,
    bytes: Vec<u8>,
}

fn resolve_assets(uris: &std::collections::BTreeSet<String>, roots: &[PathBuf]) -> Vec<ResolvedAsset> {
    uris.iter().enumerate().filter_map(|(index, uri)| resolve_one(uri, roots, index)).collect()
}

/// Extract the exact numeric ID from a legacy Roblox Content URI.
///
/// This deliberately accepts only forms that identify one asset:
/// `rbxassetid://1234` and the URL query forms used by old place files, such
/// as `http://www.roblox.com/asset/?version=1&id=1234`.
pub fn legacy_asset_id(uri: &str) -> Option<u64> {
    let uri = uri.trim();
    if let Some(rest) = uri.strip_prefix("rbxassetid://") {
        return rest.split(|ch| matches!(ch, '?' | '&' | '/')).next()?.parse().ok();
    }
    let (_, query) = uri.split_once('?')?;
    query
        .split(|ch| matches!(ch, '?' | '&'))
        .filter_map(|part| part.split_once('='))
        .find(|(key, _)| key.eq_ignore_ascii_case("id"))
        .and_then(|(_, value)| value.parse().ok())
}

/// Source `rbxasset://textures/SpawnLocation.png` from
/// `App/util/LegacyContentTable.cpp`. The place file uses the rbxasset path,
/// so resolution needs the same exact-ID mapping the 2016 client applied.
pub const LEGACY_SPAWN_LOCATION_TEXTURE_ASSET_ID: u64 = 12224170;

/// Map source-content paths to their exact 2016 asset IDs. This is deliberately
/// a small provenance table: no path gets a guessed or adjacent ID.
pub fn legacy_content_asset_id(uri: &str) -> Option<u64> {
    match uri.trim().to_ascii_lowercase().as_str() {
        "rbxasset://textures/spawnlocation.png" => Some(LEGACY_SPAWN_LOCATION_TEXTURE_ASSET_ID),
        _ => None,
    }
}

/// The default cache directory used by the exact-ID asset fetcher. Keeping it
/// beside the map avoids writing retrieved binaries into the source tree.
pub fn legacy_asset_cache_root(map_path: &Path) -> PathBuf {
    map_path.parent().unwrap_or_else(|| Path::new(".")).join("legacy-assets")
}

fn media_type_for_extension(extension: &str) -> (&'static str, &'static str) {
    match extension {
        "png" => ("image/png", "texture"),
        "jpg" | "jpeg" => ("image/jpeg", "texture"),
        "tga" => ("image/x-tga", "texture"),
        "mesh" => ("application/vnd.roblox.legacy-mesh", "mesh-source"),
        "rbxm" => ("application/vnd.roblox.binary-model", "keyframe-sequence"),
        "rbxmx" => ("application/vnd.roblox.xml-model", "keyframe-sequence"),
        _ => ("application/octet-stream", "legacy-resource"),
    }
}

fn find_in_roots(roots: &[PathBuf], candidates: &[Vec<String>]) -> Option<(PathBuf, Vec<u8>)> {
    for root in roots {
        for candidate in candidates {
            if let Some(path) = resolve_case_insensitive(root, candidate) {
                if let Ok(bytes) = fs::read(&path) {
                    return Some((path, bytes));
                }
            }
        }
    }
    None
}

fn resolve_numeric_asset(uri: &str, id: u64, roots: &[PathBuf]) -> Option<ResolvedAsset> {
    let mut candidates = Vec::new();
    for directory in ["", "legacy-assets", "legacy"] {
        for extension in ["png", "jpg", "jpeg", "tga", "mesh", "rbxm", "rbxmx"] {
            let file = format!("{id}.{extension}");
            candidates.push(if directory.is_empty() {
                vec![file]
            } else {
                vec![directory.to_owned(), file]
            });
        }
    }
    let (source, bytes) = find_in_roots(roots, &candidates)?;
    let extension = source.extension().and_then(|ext| ext.to_str()).unwrap_or("bin").to_ascii_lowercase();
    let (media_type, capability) = media_type_for_extension(&extension);
    Some(ResolvedAsset {
        id: format!("legacy-asset-{id}"),
        uri: uri.to_owned(),
        path: format!("legacy-assets/{id}.{extension}"),
        media_type: media_type.into(),
        capability: capability.into(),
        bytes,
    })
}

fn resolve_one(uri: &str, roots: &[PathBuf], index: usize) -> Option<ResolvedAsset> {
    if let Some(id) = legacy_asset_id(uri) {
        return resolve_numeric_asset(uri, id, roots);
    }
    if let Some(id) = legacy_content_asset_id(uri) {
        if let Some(asset) = resolve_numeric_asset(uri, id, roots) {
            return Some(asset);
        }
    }

    let raw = uri.strip_prefix("rbxasset://")?;
    let components: Vec<_> = raw.replace('\\', "/").split('/')
        .filter(|part| !part.is_empty() && *part != "." && *part != "..")
        .map(str::to_owned).collect();
    if components.is_empty() { return None; }

    // Search full safe path first, then useful suffixes for legacy URIs that
    // climb from a client content directory into shareddata.
    let mut candidates = vec![components.clone()];
    for marker in ["shareddata", "content"] {
        if let Some(position) = components.iter().position(|part| part.eq_ignore_ascii_case(marker)) {
            if position + 1 < components.len() { candidates.push(components[position + 1..].to_vec()); }
        }
    }
    let (source, bytes) = find_in_roots(roots, &candidates)?;
    let extension = source.extension().and_then(|ext| ext.to_str()).unwrap_or("bin").to_ascii_lowercase();
    let (media_type, capability) = media_type_for_extension(&extension);
    Some(ResolvedAsset {
        id: format!("legacy-resource-{index:04}"),
        uri: uri.to_owned(),
        path: format!("legacy-assets/{index:04}.{extension}"),
        media_type: media_type.into(),
        capability: capability.into(),
        bytes,
    })
}

/// Resolve one local Roblox content URI against caller-supplied roots. This is
/// shared by package import and lightweight viewers that load source content.
pub fn resolve_legacy_asset_bytes(uri: &str, roots: &[PathBuf]) -> Option<Vec<u8>> {
    resolve_one(uri, roots, 0).map(|asset| asset.bytes)
}

fn resolve_case_insensitive(root: &PathBuf, components: &[String]) -> Option<PathBuf> {
    let mut current = root.clone();
    for component in components {
        let direct = current.join(component);
        if direct.exists() {
            current = direct;
            continue;
        }
        let match_path = fs::read_dir(&current).ok()?.filter_map(Result::ok)
            .find(|entry| entry.file_name().to_string_lossy().eq_ignore_ascii_case(component))?
            .path();
        current = match_path;
    }
    current.is_file().then_some(current)
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
enum SceneShape {
    Box { size: [f32; 3] },
    Sphere { radius: f32 },
    Wedge { size: [f32; 3] },
    Cylinder { radius: f32, height: f32, segments: u32 },
}

fn build_scene_asset(map: &ImportedMap, script_ids: &[String], tool_ids: &[String], decal_ids: &[String], mesh_ids: &[String], sky_ids: &[String]) -> SceneAsset {
    let parts = map.parts.iter().map(|part| {
        let shape = match part.shape {
            Chunk::Box(shape) => SceneShape::Box { size: shape.size.to_array() },
            Chunk::Sphere(shape) => SceneShape::Sphere { radius: shape.radius },
            Chunk::Wedge(shape) => SceneShape::Wedge { size: shape.size.to_array() },
            Chunk::Cylinder(shape) => SceneShape::Cylinder {
                radius: shape.radius,
                height: shape.height,
                segments: shape.segments,
            },
        };
        ScenePart {
            name: part.name.clone(),
            path: part.path.clone(),
            referent: part.referent.clone(),
            shape,
            position: part.pose.position.to_array(),
            rotation: part.pose.frame.to_quat().to_array(),
            color_rgb: part.color_rgb,
            friction: part.friction,
            transparency: part.transparency,
            anchored: part.anchored,
            can_collide: part.can_collide,
            is_spawn: part.is_spawn,
            simulated: part.simulated,
            surfaces: part.surfaces,
        }
    }).collect();
    let joints = map.joints.iter().map(|joint| SceneJoint {
        name: joint.name.clone(),
        path: joint.path.clone(),
        class: joint.class.clone(),
        kind: joint.kind,
        part0: joint.part0_path.clone(),
        part1: joint.part1_path.clone(),
        part0_referent: joint.part0_referent.clone(),
        part1_referent: joint.part1_referent.clone(),
        c0_position: joint.c0.position.to_array(),
        c0_rotation: joint.c0.frame.to_quat().to_array(),
        c1_position: joint.c1.position.to_array(),
        c1_rotation: joint.c1.frame.to_quat().to_array(),
        enabled: joint.enabled,
        desired_angle: joint.desired_angle,
        max_velocity: joint.max_velocity,
    }).collect();
    SceneAsset {
        format_version: 2,
        lighting: map.lighting,
        parts,
        joints,
        scripts: script_ids.to_vec(),
        tools: tool_ids.to_vec(),
        decals: decal_ids.to_vec(),
        meshes: mesh_ids.to_vec(),
        skies: sky_ids.to_vec(),
        surface_layers: map.decals.iter().map(|decal| SceneSurfaceLayer {
            parent_path: decal.parent_path.clone(),
            parent_referent: decal.parent_referent.clone(),
            face: decal.face,
            texture_uri: decal.texture.clone(),
            opacity: (1.0 - decal.transparency.clamp(0.0, 1.0)).max(0.0),
            tiled: decal.tiled,
            studs_per_tile_u: decal.studs_per_tile_u.abs().max(0.01),
            studs_per_tile_v: decal.studs_per_tile_v.abs().max(0.01),
            offset_studs_u: decal.offset_studs_u,
            offset_studs_v: decal.offset_studs_v,
            z_index: decal.z_index,
            source_class: decal.class.clone(),
        }).collect(),
        attachments: map.tools.iter()
            .filter_map(|tool| tool.handle_path.as_ref().map(|handle_path| SceneAttachment {
                parent_path: handle_path.clone(),
                parent_referent: tool.handle_referent.clone().unwrap_or_default(),
                label: "grip.hand".into(),
                position: tool.grip.position.to_array(),
                rotation: tool.grip.frame.to_quat().to_array(),
                source_class: "Tool".into(),
            }))
            .collect(),
    }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ImportedScriptKind {
    Server,
    Client,
    Module,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportedScript {
    pub name: String,
    /// Instance path from the place root, including this script's name.
    pub path: Vec<String>,
    pub kind: ImportedScriptKind,
    pub source: String,
    pub disabled: bool,
}

/// Parse Roblox XML (`.rbxlx` and XML-encoded `.rbxl`) into ordinary engine
/// shape, pose, and material data. Binary RBXL chunks are not handled yet.
pub fn import_roblox_xml(xml: &str) -> Result<ImportedMap, ImportError> {
    let root = parse_xml(xml)?;
    let mut map = ImportedMap::default();
    let mut referents = BTreeMap::new();
    collect_items(&root, &mut map, &mut Vec::new(), "", &mut referents)?;
    resolve_tool_handles(&mut map);
    apply_primitive_mesh_modifiers(&mut map);
    derive_surface_welds(&mut map);
    // Joints are resolved in a second pass because Part0/Part1 may point to an
    // instance that appears later in the XML than the joint itself.
    for joint in &mut map.joints {
        joint.part0_path = referents.get(&joint.part0_referent).cloned();
        joint.part1_path = referents.get(&joint.part1_referent).cloned();
        if !joint.part0_referent.is_empty() && joint.part0_path.is_none() {
            map.unresolved_joint_endpoints += 1;
        }
        if !joint.part1_referent.is_empty() && joint.part1_path.is_none() {
            map.unresolved_joint_endpoints += 1;
        }
    }
    Ok(map)
}

#[derive(Clone, Copy, Debug)]
struct WeldFace {
    surface: u8,
    normal: Vec3,
    plane: Vec3,
}

#[derive(Clone, Copy, Debug)]
struct WeldGeometry {
    center: Vec3,
    extents: Vec3,
    axes: [Vec3; 3],
    half: [f32; 3],
    faces: [WeldFace; 6],
}

/// Legacy surface joints are authored data, not a simulation trick: a
/// `SurfaceType` of Weld/Glue/Studs/Inlet/Universal joins two touching faces
/// even when the place has no explicit `Weld` instance. Classic places rely on
/// this to hold assembled structures together, so derive rigid relations from
/// it while keeping the source faces on each part as provenance.
fn derive_surface_welds(map: &mut ImportedMap) {
    use std::collections::BTreeSet;

    let explicit: BTreeSet<(String, String)> = map
        .joints
        .iter()
        .filter(|joint| !joint.part0_referent.is_empty() && !joint.part1_referent.is_empty())
        .map(|joint| {
            let first = joint.part0_referent.as_str();
            let second = joint.part1_referent.as_str();
            if first <= second {
                (first.to_owned(), second.to_owned())
            } else {
                (second.to_owned(), first.to_owned())
            }
        })
        .collect();

    let geometries: Vec<WeldGeometry> = map
        .parts
        .iter()
        .map(|part| {
            let rotation = part.pose.frame.to_quat();
            let axes = [rotation * Vec3::X, rotation * Vec3::Y, rotation * Vec3::Z];
            let half = match &part.shape {
                Chunk::Box(shape) => shape.size * 0.5,
                Chunk::Sphere(shape) => Vec3::splat(shape.radius),
                Chunk::Wedge(shape) => shape.size * 0.5,
                Chunk::Cylinder(shape) => {
                    Vec3::new(shape.radius.abs(), shape.height.abs() * 0.5, shape.radius.abs())
                }
            };
            let extents = axes[0] * half.x.abs() + axes[1] * half.y.abs() + axes[2] * half.z.abs();
            let half_axes = [half.x, half.y, half.z];
            let faces = std::array::from_fn(|face| {
                // NormalId order, not a simple face/2 split:
                // Right +X, Top +Y, Back +Z, Left -X, Bottom -Y, Front -Z.
                let axis = if face < 3 { face } else { face - 3 };
                let sign = if face < 3 { 1.0 } else { -1.0 };
                let normal = axes[axis] * sign;
                WeldFace {
                    surface: part.surfaces[face],
                    normal,
                    plane: part.pose.position + normal * half_axes[axis],
                }
            });
            WeldGeometry { center: part.pose.position, extents: extents.abs(), axes, half: half_axes, faces }
        })
        .collect();

    const PLANE_TOLERANCE: f32 = 0.1;
    const OVERLAP_TOLERANCE: f32 = 0.05;

    for (index, first) in map.parts.iter().enumerate() {
        for (other_index, second) in map.parts.iter().enumerate().skip(index + 1) {
            // Legacy surface joining only runs inside the Workspace. StarterPack
            // tools are authored asset definitions, not world geometry.
            if !first.path.first().is_some_and(|root| root == "Workspace")
                || !second.path.first().is_some_and(|root| root == "Workspace")
            {
                continue;
            }
            if explicit.contains(&pair_key(&first.referent, &second.referent)) {
                continue;
            }
            let geometry_a = &geometries[index];
            let geometry_b = &geometries[other_index];
            if !aabb_touches(geometry_a, geometry_b, PLANE_TOLERANCE) {
                continue;
            }
            let Some((face_a, face_b, point)) = touching_face_pair(
                geometry_a,
                geometry_b,
                PLANE_TOLERANCE,
                OVERLAP_TOLERANCE,
            ) else {
                continue;
            };

            let rotation_a = first.pose.frame.to_quat().conjugate();
            let rotation_b = second.pose.frame.to_quat().conjugate();
            let local_a = rotation_a * (point - geometry_a.center);
            let local_b = rotation_b * (point - geometry_b.center);
            map.joints.push(ImportedJoint {
                name: format!("surface-weld-{index}-{other_index}"),
                path: vec!["DerivedSurfaceJoint".into(), format!("Face{face_a}ToFace{face_b}")],
                class: "SurfaceWeld (from legacy SurfaceType)".into(),
                kind: ImportedJointKind::Weld,
                part0_referent: first.referent.clone(),
                part1_referent: second.referent.clone(),
                part0_path: Some(first.path.clone()),
                part1_path: Some(second.path.clone()),
                c0: Pose::from_quat(local_a, rotation_a),
                c1: Pose::from_quat(local_b, rotation_b),
                enabled: true,
                desired_angle: None,
                max_velocity: None,
            });
        }
    }
    map.derived_surface_welds = map
        .joints
        .iter()
        .filter(|joint| joint.class.starts_with("SurfaceWeld"))
        .count();
}

fn pair_key(first: &str, second: &str) -> (String, String) {
    if first <= second {
        (first.to_owned(), second.to_owned())
    } else {
        (second.to_owned(), first.to_owned())
    }
}

fn aabb_touches(a: &WeldGeometry, b: &WeldGeometry, tolerance: f32) -> bool {
    (a.center.x - a.extents.x) <= b.center.x + b.extents.x + tolerance
        && (a.center.x + a.extents.x) >= b.center.x - b.extents.x - tolerance
        && (a.center.y - a.extents.y) <= b.center.y + b.extents.y + tolerance
        && (a.center.y + a.extents.y) >= b.center.y - b.extents.y - tolerance
        && (a.center.z - a.extents.z) <= b.center.z + b.extents.z + tolerance
        && (a.center.z + a.extents.z) >= b.center.z - b.extents.z - tolerance
}

/// Stable names for the authored legacy `SurfaceType` numeric values.
/// Values 6-9 are preserved as provenance but have no derived visual pass.
pub fn surface_type_name(value: u8) -> &'static str {
    match value {
        0 => "Smooth",
        1 => "Glue",
        2 => "Weld",
        3 => "Studs",
        4 => "Inlet",
        5 => "Universal",
        6 => "Hinge",
        7 => "Motor",
        8 => "SteppingMotor",
        9 => "Unjoinable",
        10 => "SmoothNoOutlines",
        _ => "Unknown",
    }
}

fn surfaces_weld(first: u8, second: u8) -> bool {
    // Legacy `SurfaceType`: 0 Smooth, 1 Glue, 2 Weld, 3 Studs, 4 Inlet,
    // 5 Universal, 6 Hinge, 7 Motor, 8 SteppingMotor, 9 Unjoinable. Only the
    // first six are static source data here; Hinge/Motor need their own joint
    // classes and are deliberately not collapsed into rigid welds.
    const GLUE: u8 = 1;
    const WELD: u8 = 2;
    const SNAP: [u8; 3] = [3, 4, 5];
    if first == WELD || second == WELD {
        return true;
    }
    if first == GLUE || second == GLUE {
        return true;
    }
    SNAP.contains(&first) && SNAP.contains(&second)
}

fn projected_extent(geometry: &WeldGeometry, tangent: Vec3) -> f32 {
    (0..3)
        .map(|axis| geometry.half[axis].abs() * geometry.axes[axis].dot(tangent).abs())
        .sum()
}

fn touching_face_pair(
    a: &WeldGeometry,
    b: &WeldGeometry,
    plane_tolerance: f32,
    overlap_tolerance: f32,
) -> Option<(usize, usize, Vec3)> {
    for (face_a, face) in a.faces.iter().enumerate() {
        let helper = if face.normal.abs().x < 0.9 { Vec3::X } else { Vec3::Y };
        let tangent_u = (helper - face.normal * helper.dot(face.normal)).normalize();
        let tangent_v = face.normal.cross(tangent_u);
        let tangents = [tangent_u, tangent_v];
        let center_a = [a.center.dot(tangent_u), a.center.dot(tangent_v)];
        let center_b = [b.center.dot(tangent_u), b.center.dot(tangent_v)];
        let radius_a = [projected_extent(a, tangent_u), projected_extent(a, tangent_v)];
        let radius_b = [projected_extent(b, tangent_u), projected_extent(b, tangent_v)];

        for (face_b, other) in b.faces.iter().enumerate() {
            if !surfaces_weld(face.surface, other.surface) || face.normal.dot(other.normal) > -0.99 {
                continue;
            }
            let plane_gap = (other.plane - face.plane).dot(face.normal);
            if plane_gap.abs() > plane_tolerance {
                continue;
            }
            let mut coordinates = [0.0; 2];
            let mut valid = true;
            for tangent in 0..2 {
                let lower = (center_a[tangent] - radius_a[tangent])
                    .max(center_b[tangent] - radius_b[tangent]);
                let upper = (center_a[tangent] + radius_a[tangent])
                    .min(center_b[tangent] + radius_b[tangent]);
                if upper - lower <= overlap_tolerance {
                    valid = false;
                    break;
                }
                coordinates[tangent] = (lower + upper) * 0.5;
            }
            if !valid {
                continue;
            }
            let mut point = face.plane;
            for tangent in 0..2 {
                point += tangents[tangent] * (coordinates[tangent] - center_a[tangent]);
            }
            point += face.normal * (plane_gap * 0.5);
            return Some((face_a, face_b, point));
        }
    }
    None
}

#[derive(Clone, Debug, Default)]
struct XmlNode {
    name: String,
    attributes: BTreeMap<String, String>,
    text: String,
    children: Vec<XmlNode>,
}

impl XmlNode {
    fn child(&self, name: &str) -> Option<&Self> {
        self.children.iter().find(|child| child.name == name)
    }

    fn children_named<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Self> + 'a {
        self.children.iter().filter(move |child| child.name == name)
    }

    fn attr(&self, name: &str) -> Option<&str> {
        self.attributes.get(name).map(String::as_str)
    }

    fn named_property<'a>(&'a self, name: &str) -> Option<&'a Self> {
        self.children
            .iter()
            .find(|child| child.attr("name") == Some(name))
    }

    fn scalar(&self, name: &str) -> Option<f32> {
        self.child(name)?.text.trim().parse().ok()
    }

    fn content_text(&self) -> String {
        let mut text = self.text.clone();
        for child in &self.children {
            text.push_str(&child.content_text());
        }
        text
    }
}

fn parse_xml(xml: &str) -> Result<XmlNode, ImportError> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);
    let mut roots = Vec::new();
    let mut stack: Vec<XmlNode> = Vec::new();

    loop {
        let event = reader
            .read_event()
            .map_err(|error| ImportError::InvalidXml(error.to_string()))?;
        match event {
            Event::Start(element) => stack.push(node_from_start(&element, &reader)?),
            Event::Empty(element) => {
                let node = node_from_start(&element, &reader)?;
                append_node(&mut stack, &mut roots, node);
            }
            Event::Text(text) => {
                if let Some(node) = stack.last_mut() {
                    let decoded = text
                        .decode()
                        .map_err(|error| ImportError::InvalidXml(error.to_string()))?;
                    let unescaped = quick_xml::escape::unescape(&decoded)
                        .map_err(|error| ImportError::InvalidXml(error.to_string()))?;
                    node.text.push_str(&unescaped);
                }
            }
            Event::GeneralRef(reference) => {
                // quick-xml 0.41 emits entity references as their own event.
                // Dropping them mangled URLs like `?version=1&amp;id=...`
                // into `?version=1id=...`.
                if let Some(node) = stack.last_mut() {
                    let name = reference
                        .decode()
                        .map_err(|error| ImportError::InvalidXml(error.to_string()))?;
                    let wrapped = format!("&{name};");
                    let unescaped = quick_xml::escape::unescape(&wrapped)
                        .map_err(|error| ImportError::InvalidXml(error.to_string()))?;
                    node.text.push_str(&unescaped);
                }
            }
            Event::CData(text) => {
                if let Some(node) = stack.last_mut() {
                    node.text.push_str(
                        &text
                            .decode()
                            .map_err(|error| ImportError::InvalidXml(error.to_string()))?,
                    );
                }
            }
            Event::End(_) => {
                let node = stack
                    .pop()
                    .ok_or_else(|| ImportError::InvalidXml("unexpected closing element".into()))?;
                append_node(&mut stack, &mut roots, node);
            }
            Event::Eof => break,
            _ => {}
        }
    }

    if !stack.is_empty() {
        return Err(ImportError::InvalidXml("unclosed element".into()));
    }
    roots
        .into_iter()
        .find(|node| node.name == "roblox")
        .ok_or_else(|| ImportError::InvalidXml("missing roblox root element".into()))
}

fn node_from_start(
    element: &BytesStart<'_>,
    reader: &Reader<&[u8]>,
) -> Result<XmlNode, ImportError> {
    let name = String::from_utf8_lossy(element.name().as_ref()).into_owned();
    let mut attributes = BTreeMap::new();
    for attribute in element.attributes().with_checks(false) {
        let attribute = attribute.map_err(|error| ImportError::InvalidXml(error.to_string()))?;
        let key = String::from_utf8_lossy(attribute.key.as_ref()).into_owned();
        let value = attribute
            .decoded_and_normalized_value(quick_xml::XmlVersion::Implicit1_0, reader.decoder())
            .map_err(|error| ImportError::InvalidXml(error.to_string()))?
            .into_owned();
        attributes.insert(key, value);
    }
    Ok(XmlNode {
        name,
        attributes,
        text: String::new(),
        children: Vec::new(),
    })
}

fn append_node(stack: &mut [XmlNode], roots: &mut Vec<XmlNode>, node: XmlNode) {
    if let Some(parent) = stack.last_mut() {
        parent.children.push(node);
    } else {
        roots.push(node);
    }
}

fn collect_items(
    node: &XmlNode,
    map: &mut ImportedMap,
    path: &mut Vec<String>,
    parent_referent: &str,
    referents: &mut BTreeMap<String, Vec<String>>,
) -> Result<(), ImportError> {
    for item in node.children_named("Item") {
        let class = item.attr("class").unwrap_or("<unknown>");
        let name = item
            .child("Properties")
            .and_then(|properties| properties.named_property("Name"))
            .map(|name| name.text.clone())
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| class.to_owned());
        path.push(name.clone());
        // Every item carries a referent, not just parts. Recording the full set
        // lets joint endpoints resolve to any instance path in the place.
        if let Some(referent) = item.attr("referent") {
            if !referent.is_empty() {
                referents.insert(referent.to_owned(), path.clone());
            }
        }
        match class {
            "Part" | "SpawnLocation" | "WedgePart" => {
                map.parts.push(parse_part(item, class, class == "SpawnLocation", path)?)
            }
            "JointInstance" | "Weld" | "ManualWeld" | "RotateP" | "RotateV" => {
                map.joints.push(parse_joint(item, class, path, ImportedJointKind::Weld)?)
            }
            "Motor6D" => map.joints.push(parse_joint(item, class, path, ImportedJointKind::Motor)?),
            "Snap" => map.joints.push(parse_joint(item, class, path, ImportedJointKind::Snap)?),
            "WeldConstraint" => map.joints.push(parse_joint(item, class, path, ImportedJointKind::Constraint)?),
            "Lighting" => map.lighting = parse_lighting(item),
            "Sky" => map.sky = Some(parse_sky(item)),
            "Script" | "LocalScript" | "ModuleScript" => map.scripts.push(parse_script(item, class, path)),
            "Tool" => map.tools.push(parse_tool(item, path)),
            "Decal" | "Texture" => map.decals.push(parse_decal(item, class, path, parent_referent)),
            "CylinderMesh" | "SpecialMesh" => map.meshes.push(parse_mesh(item, class, path, parent_referent)),
            _ => *map.skipped_classes.entry(class.to_owned()).or_default() += 1,
        }
        collect_items(item, map, path, item.attr("referent").unwrap_or(""), referents)?;
        path.pop();
    }
    Ok(())
}

fn parse_lighting(item: &XmlNode) -> LegacyLighting {
    let properties = item.child("Properties");
    let get = |name: &str| properties.and_then(|properties| properties.named_property(name));
    let mut lighting = LegacyLighting::default();
    if let Some(node) = get("Ambient") { lighting.ambient = color3_array(node, lighting.ambient); }
    if let Some(node) = get("OutdoorAmbient") { lighting.outdoor_ambient = color3_array(node, lighting.outdoor_ambient); }
    else if let Some(node) = get("TopAmbientV9") { lighting.outdoor_ambient = color3_array(node, lighting.outdoor_ambient); }
    if let Some(node) = get("BottomAmbientV9") { lighting.ambient = color3_array(node, lighting.ambient); }
    if let Some(node) = get("SpotLightV9") { lighting.spot_light_color = color3_array(node, lighting.spot_light_color); }
    if let Some(node) = get("Brightness").and_then(|node| node.text.trim().parse::<f32>().ok()) { lighting.brightness = node.clamp(0.05, 5.0); }
    if let Some(node) = get("ClockTime").and_then(|node| node.text.trim().parse::<f32>().ok()) { lighting.clock_time = node.clamp(0.0, 24.0).rem_euclid(24.0); }
    else if let Some(node) = get("TimeOfDay") { lighting.clock_time = parse_clock_time(&node.text).unwrap_or(lighting.clock_time); }
    if let Some(node) = get("GeographicLatitude").and_then(|node| node.text.trim().parse::<f32>().ok()) { lighting.geographic_latitude = node; }
    if let Some(node) = get("ColorShift_Top") { lighting.color_shift_top = color3_array(node, lighting.color_shift_top); }
    if let Some(node) = get("ColorShift_Bottom") { lighting.color_shift_bottom = color3_array(node, lighting.color_shift_bottom); }
    if let Some(node) = get("GlobalShadows") { lighting.global_shadows = node.text.trim() == "true"; }
    if let Some(node) = get("FogColor") { lighting.fog_color = color3_array(node, lighting.fog_color); }
    if let Some(node) = get("FogStart").and_then(|node| node.text.trim().parse::<f32>().ok()) { lighting.fog_start = node.max(0.0); }
    if let Some(node) = get("FogEnd").and_then(|node| node.text.trim().parse::<f32>().ok()) { lighting.fog_end = node.max(lighting.fog_start + 0.001); }
    lighting
}

fn parse_sky(item: &XmlNode) -> ImportedSky {
    let properties = item.child("Properties");
    let content = |name: &str, fallback: &str| properties
        .and_then(|properties| properties.named_property(name))
        .map(XmlNode::content_text)
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| fallback.to_owned());
    let number = |name: &str, fallback: f32| properties
        .and_then(|properties| properties.named_property(name))
        .and_then(|node| node.text.trim().parse::<f32>().ok())
        .unwrap_or(fallback);
    ImportedSky {
        skybox_bk: content("SkyboxBk", "rbxasset://textures/sky/sky512_bk.tex"),
        skybox_dn: content("SkyboxDn", "rbxasset://textures/sky/sky512_dn.tex"),
        skybox_ft: content("SkyboxFt", "rbxasset://textures/sky/sky512_ft.tex"),
        skybox_lf: content("SkyboxLf", "rbxasset://textures/sky/sky512_lf.tex"),
        skybox_rt: content("SkyboxRt", "rbxasset://textures/sky/sky512_rt.tex"),
        skybox_up: content("SkyboxUp", "rbxasset://textures/sky/sky512_up.tex"),
        sun_texture: content("SunTextureId", "rbxasset://sky/sun.jpg"),
        moon_texture: content("MoonTextureId", "rbxasset://sky/moon.jpg"),
        celestial_bodies_shown: properties
            .and_then(|properties| properties.named_property("CelestialBodiesShown"))
            .map_or(true, |node| node.text.trim() != "false"),
        star_count: number("StarCount", 3000.0).max(0.0) as u32,
        sun_angular_size: number("SunAngularSize", 21.0),
        moon_angular_size: number("MoonAngularSize", 11.0),
    }
}

fn color3_array(node: &XmlNode, fallback: [f32; 3]) -> [f32; 3] {
    let components = [node.scalar("R"), node.scalar("G"), node.scalar("B")];
    if components.iter().all(Option::is_some) {
        return components.map(|component| component.unwrap().clamp(0.0, 1.0));
    }
    if let Ok(packed) = node.text.trim().parse::<u32>() {
        return [((packed >> 16) & 255) as f32 / 255.0, ((packed >> 8) & 255) as f32 / 255.0, (packed & 255) as f32 / 255.0];
    }
    fallback
}

fn parse_clock_time(value: &str) -> Option<f32> {
    let mut parts = value.trim().split(':');
    let hour: f32 = parts.next()?.parse().ok()?;
    let minute: f32 = parts.next()?.parse().ok()?;
    let second: f32 = parts.next().unwrap_or("0").parse().ok()?;
    if parts.next().is_some() { return None; }
    Some((hour + minute / 60.0 + second / 3600.0).rem_euclid(24.0))
}

fn parse_mesh(item: &XmlNode, class: &str, path: &[String], parent_referent: &str) -> ImportedMesh {
    let properties = item.child("Properties");
    let property = |name: &str| properties.and_then(|properties| properties.named_property(name));
    let content = |name: &str| property(name).map(XmlNode::content_text).unwrap_or_default().trim().to_owned();
    let vector = |name: &str| property(name).map(vector3).unwrap_or(Vec3::ONE);
    // `CylinderMesh` is the old primitive modifier and has no MeshType property.
    // Roblox `MeshType.Cylinder` is 4; 5 is FileMesh and 6 is Brick.
    let mesh_type = if class == "CylinderMesh" {
        4
    } else {
        content("MeshType").parse().unwrap_or(0)
    };
    ImportedMesh {
        path: path.to_vec(),
        parent_path: path[..path.len().saturating_sub(1)].to_vec(),
        parent_referent: parent_referent.to_owned(),
        class: class.to_owned(),
        mesh_id: content("MeshId"),
        texture_id: content("TextureId"),
        mesh_type,
        scale: vector("Scale"),
        offset: property("Offset").map(vector3).unwrap_or(Vec3::ZERO),
        vertex_color: property("VertexColor").map(vector3).unwrap_or(Vec3::ONE),
    }
}

/// Resolve a tool's `Handle` descendant to its part path. The grip frame stays
/// on the tool in the source data; at load time it becomes an ordinary anchor
/// on the handle part, not a runtime tool object.
fn resolve_tool_handles(map: &mut ImportedMap) {
    for tool in &mut map.tools {
        let handle = map.parts.iter()
            .find(|part| {
                part.path.len() > tool.path.len()
                    && part.path.starts_with(&tool.path)
                    && part.name.eq_ignore_ascii_case("Handle")
            });
        if let Some(handle) = handle {
            tool.handle_path = Some(handle.path.clone());
            tool.handle_referent = Some(handle.referent.clone());
        }
    }
}

/// Primitive mesh modifiers are the closest legacy equivalent of a derived
/// shape view: the parent part remains the retained source, and its geometry is
/// translated into an ordinary `Cylinder` chunk. File meshes stay inert because
/// decoding `.mesh` assets is a separate problem.
fn apply_primitive_mesh_modifiers(map: &mut ImportedMap) {
    for mesh in &map.meshes {
        if mesh.mesh_type != 4 {
            continue;
        }
        let Some(part) = map.parts.iter_mut().find(|part| {
            if !mesh.parent_referent.is_empty() {
                part.referent == mesh.parent_referent
            } else {
                part.path == mesh.parent_path
            }
        }) else {
            continue;
        };
        let size = full_shape_size(&part.shape);
        let scale_x = mesh.scale.x.abs().max(0.01);
        let scale_y = mesh.scale.y.abs().max(0.01);
        let scale_z = mesh.scale.z.abs().max(0.01);
        let radius = (size.x * 0.5 * scale_x).min(size.z * 0.5 * scale_z).max(0.01);
        let height = (size.y * scale_y).max(0.01);
        part.shape = Chunk::Cylinder(CylinderChunk::new(radius, height, 24));
    }
}

fn full_shape_size(shape: &Chunk) -> Vec3 {
    match shape {
        Chunk::Box(box_shape) => box_shape.size,
        Chunk::Sphere(sphere) => Vec3::splat(sphere.radius * 2.0),
        Chunk::Wedge(wedge) => wedge.size,
        Chunk::Cylinder(cylinder) => {
            Vec3::new(cylinder.radius * 2.0, cylinder.height, cylinder.radius * 2.0)
        }
    }
}

fn parse_tool(item: &XmlNode, path: &[String]) -> ImportedTool {
    let properties = item.child("Properties");
    let property = |name: &str| properties.and_then(|properties| properties.named_property(name));
    let read = |name: &str| property(name).map(XmlNode::content_text).unwrap_or_default();
    ImportedTool {
        name: path.last().cloned().unwrap_or_else(|| "Tool".into()),
        path: path.to_vec(),
        handle_path: None,
        handle_referent: None,
        grip: property("Grip").map(cframe).unwrap_or(Pose::IDENTITY),
        texture_id: read("TextureId"),
        requires_handle: property("RequiresHandle").map_or(true, |node| node.text.trim() != "false"),
        enabled: property("Enabled").map_or(true, |node| node.text.trim() != "false"),
    }
}

fn parse_decal(item: &XmlNode, class: &str, path: &[String], parent_referent: &str) -> ImportedDecal {
    let properties = item.child("Properties");
    let property = |name: &str| properties.and_then(|properties| properties.named_property(name));
    ImportedDecal {
        name: path.last().cloned().unwrap_or_else(|| "Decal".into()),
        path: path.to_vec(),
        parent_path: path[..path.len().saturating_sub(1)].to_vec(),
        parent_referent: parent_referent.to_owned(),
        class: class.to_owned(),
        face: property("Face").and_then(|node| node.text.trim().parse().ok()).unwrap_or(0),
        texture: property("Texture").map(XmlNode::content_text).unwrap_or_default().trim().to_owned(),
        transparency: property("Transparency").and_then(|node| node.text.trim().parse().ok()).unwrap_or(0.0),
        tiled: class == "Texture",
        studs_per_tile_u: property("StudsPerTileU").and_then(|node| node.text.trim().parse().ok()).unwrap_or(2.0),
        studs_per_tile_v: property("StudsPerTileV").and_then(|node| node.text.trim().parse().ok()).unwrap_or(2.0),
        offset_studs_u: property("OffsetStudsU").and_then(|node| node.text.trim().parse().ok()).unwrap_or(0.0),
        offset_studs_v: property("OffsetStudsV").and_then(|node| node.text.trim().parse().ok()).unwrap_or(0.0),
        z_index: property("ZIndex").and_then(|node| node.text.trim().parse().ok()).unwrap_or(1),
    }
}

fn parse_script(item: &XmlNode, class: &str, path: &[String]) -> ImportedScript {
    let properties = item.child("Properties");
    let read_property = |name: &str| {
        properties
            .and_then(|properties| properties.named_property(name))
            .map(|node| node.text.clone())
            .unwrap_or_default()
    };
    let kind = match class {
        "LocalScript" => ImportedScriptKind::Client,
        "ModuleScript" => ImportedScriptKind::Module,
        _ => ImportedScriptKind::Server,
    };
    ImportedScript {
        name: path.last().cloned().unwrap_or_else(|| class.to_owned()),
        path: path.to_vec(),
        kind,
        source: read_property("Source"),
        disabled: read_property("Disabled").trim() == "true",
    }
}

fn parse_joint(item: &XmlNode, class: &str, path: &[String], kind: ImportedJointKind) -> Result<ImportedJoint, ImportError> {
    let properties = item
        .child("Properties")
        .ok_or_else(|| ImportError::MissingProperty("Properties".into()))?;
    let property = |name: &str| properties.named_property(name);
    let ref_value = |name: &str| {
        property(name)
            .map(XmlNode::content_text)
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty() && value != "null")
            .unwrap_or_default()
    };
    // `WeldConstraint` stores its endpoints as `Part0Internal`/`Part1Internal`;
    // every `JointInstance` subclass uses `Part0`/`Part1`.
    let part0_referent = {
        let value = ref_value("Part0");
        if value.is_empty() { ref_value("Part0Internal") } else { value }
    };
    let part1_referent = {
        let value = ref_value("Part1");
        if value.is_empty() { ref_value("Part1Internal") } else { value }
    };
    let enabled = property("Enabled")
        .map_or(true, |node| node.text.trim() != "false");
    Ok(ImportedJoint {
        name: path.last().cloned().unwrap_or_else(|| class.to_owned()),
        path: path.to_vec(),
        class: class.to_owned(),
        kind,
        part0_referent,
        part1_referent,
        part0_path: None,
        part1_path: None,
        c0: property("C0").map(cframe).unwrap_or(Pose::IDENTITY),
        c1: property("C1").map(cframe).unwrap_or(Pose::IDENTITY),
        enabled,
        desired_angle: property("DesiredAngle").and_then(|node| node.text.trim().parse().ok()),
        max_velocity: property("MaxVelocity").and_then(|node| node.text.trim().parse().ok()),
    })
}

fn parse_part(item: &XmlNode, class: &str, is_spawn: bool, path: &[String]) -> Result<ImportedPart, ImportError> {
    let properties = item
        .child("Properties")
        .ok_or_else(|| ImportError::MissingProperty("Properties".into()))?;
    let size = properties
        .named_property("size")
        .map(vector3)
        .unwrap_or(Vec3::new(4.0, 1.0, 2.0));
    let pose = properties
        .named_property("CFrame")
        .map(cframe)
        .unwrap_or(Pose::IDENTITY);
    let shape_token = properties
        .named_property("shape")
        .and_then(|node| node.text.trim().parse::<u32>().ok())
        .unwrap_or(1);
    let shape = if class == "WedgePart" {
        Chunk::Wedge(WedgeChunk::new(size))
    } else if shape_token == 0 && (size.x - size.y).abs() < 1e-4 && (size.x - size.z).abs() < 1e-4 {
        Chunk::Sphere(SphereChunk::new(size.x * 0.5, 16, 12))
    } else {
        Chunk::Box(BoxChunk::new(size))
    };
    let color = properties
        .named_property("Color3uint8")
        .map(rgb)
        .or_else(|| properties.named_property("Color3").map(color3))
        .or_else(|| {
            properties
                .named_property("BrickColor")
                .and_then(|node| node.text.trim().parse::<u16>().ok())
                .map(brick_color_rgb)
        })
        .unwrap_or([163, 162, 165]);
    let material = properties
        .named_property("Material")
        .and_then(|node| node.text.trim().parse::<u16>().ok())
        .map(LegacyMaterial::from_source)
        .unwrap_or(LegacyMaterial::Plastic);
    let friction = properties
        .named_property("Friction")
        .and_then(|node| node.text.trim().parse::<f32>().ok())
        .unwrap_or(0.3);
    let name = properties
        .named_property("Name")
        .map(|node| node.text.clone())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| class.to_owned());
    let surfaces = [
        "RightSurface",
        "TopSurface",
        "BackSurface",
        "LeftSurface",
        "BottomSurface",
        "FrontSurface",
    ]
    .map(|property| {
        properties
            .named_property(property)
            .and_then(|node| node.text.trim().parse::<u8>().ok())
            .unwrap_or(0)
    });

    let simulated = path.first().map_or(true, |root| root == "Workspace");

    Ok(ImportedPart {
        name,
        path: path.to_vec(),
        referent: item.attr("referent").unwrap_or("").to_owned(),
        shape,
        pose,
        color_rgb: color,
        material,
        friction,
        transparency: properties
            .named_property("Transparency")
            .and_then(|node| node.text.trim().parse().ok())
            .unwrap_or(0.0),
        anchored: properties
            .named_property("Anchored")
            .is_some_and(|node| node.text.trim() == "true"),
        can_collide: properties
            .named_property("CanCollide")
            .map_or(true, |node| node.text.trim() == "true"),
        is_spawn,
        simulated,
        surfaces,
    })
}

fn vector3(node: &XmlNode) -> Vec3 {
    Vec3::new(
        node.scalar("X").unwrap_or(0.0),
        node.scalar("Y").unwrap_or(0.0),
        node.scalar("Z").unwrap_or(0.0),
    )
}

fn cframe(node: &XmlNode) -> Pose {
    let position = vector3(node);
    let values = [
        node.scalar("R00").unwrap_or(1.0),
        node.scalar("R01").unwrap_or(0.0),
        node.scalar("R02").unwrap_or(0.0),
        node.scalar("R10").unwrap_or(0.0),
        node.scalar("R11").unwrap_or(1.0),
        node.scalar("R12").unwrap_or(0.0),
        node.scalar("R20").unwrap_or(0.0),
        node.scalar("R21").unwrap_or(0.0),
        node.scalar("R22").unwrap_or(1.0),
    ];
    let matrix = Mat3::from_cols(
        Vec3::new(values[0], values[3], values[6]),
        Vec3::new(values[1], values[4], values[7]),
        Vec3::new(values[2], values[5], values[8]),
    );
    Pose::from_quat(position, Quat::from_mat3(&matrix).normalize())
}

fn rgb(node: &XmlNode) -> [u8; 3] {
    [
        node.scalar("R").unwrap_or(255.0).round() as u8,
        node.scalar("G").unwrap_or(255.0).round() as u8,
        node.scalar("B").unwrap_or(255.0).round() as u8,
    ]
}

fn color3(node: &XmlNode) -> [u8; 3] {
    [
        (node.scalar("R").unwrap_or(0.64) * 255.0).round() as u8,
        (node.scalar("G").unwrap_or(0.64) * 255.0).round() as u8,
        (node.scalar("B").unwrap_or(0.64) * 255.0).round() as u8,
    ]
}

fn brick_color_rgb(id: u16) -> [u8; 3] {
    match id {
        1 => [242, 243, 243],
        2 => [161, 165, 162],
        3 => [249, 233, 153],
        5 => [215, 197, 154],
        6 => [194, 218, 184],
        9 => [232, 186, 200],
        11 => [128, 187, 219],
        12 => [203, 132, 66],
        18 => [204, 142, 105],
        21 => [196, 40, 28],
        22 => [196, 112, 160],
        23 => [13, 105, 172],
        24 => [245, 205, 48],
        25 => [98, 71, 50],
        26 => [27, 42, 53],
        27 => [109, 110, 108],
        28 => [40, 127, 71],
        29 => [161, 196, 140],
        36 => [243, 207, 155],
        37 => [75, 151, 75],
        38 => [160, 95, 53],
        39 => [193, 202, 222],
        40 => [236, 236, 236],
        41 => [205, 84, 75],
        42 => [193, 223, 240],
        43 => [123, 182, 232],
        44 => [247, 241, 141],
        45 => [180, 210, 228],
        47 => [217, 133, 108],
        48 => [132, 182, 141],
        49 => [248, 241, 132],
        50 => [236, 232, 222],
        100 => [238, 196, 182],
        101 => [218, 134, 122],
        102 => [110, 153, 202],
        103 => [199, 193, 183],
        104 => [107, 50, 124],
        105 => [226, 155, 64],
        106 => [218, 133, 65],
        107 => [0, 143, 156],
        108 => [104, 92, 67],
        110 => [67, 84, 147],
        111 => [191, 183, 177],
        112 => [104, 116, 172],
        113 => [228, 173, 200],
        115 => [199, 210, 60],
        116 => [85, 165, 175],
        118 => [183, 215, 213],
        119 => [164, 189, 71],
        120 => [217, 228, 167],
        121 => [231, 172, 88],
        123 => [211, 111, 76],
        124 => [146, 57, 120],
        125 => [234, 184, 146],
        126 => [165, 165, 203],
        127 => [220, 188, 129],
        128 => [174, 122, 89],
        131 => [156, 163, 168],
        133 => [213, 115, 61],
        134 => [216, 221, 86],
        135 => [116, 134, 157],
        136 => [135, 124, 144],
        137 => [224, 152, 100],
        138 => [149, 138, 115],
        140 => [32, 58, 86],
        141 => [39, 70, 45],
        143 => [207, 226, 247],
        145 => [121, 136, 161],
        146 => [149, 142, 163],
        147 => [147, 135, 103],
        148 => [87, 88, 87],
        149 => [22, 29, 50],
        150 => [171, 173, 172],
        151 => [120, 144, 130],
        153 => [149, 121, 119],
        154 => [123, 46, 47],
        157 => [255, 246, 123],
        158 => [225, 164, 194],
        168 => [117, 108, 98],
        176 => [151, 105, 91],
        178 => [180, 132, 85],
        179 => [137, 135, 136],
        180 => [215, 169, 75],
        190 => [249, 214, 46],
        191 => [232, 171, 45],
        192 => [105, 64, 40],
        193 => [207, 96, 36],
        194 => [163, 162, 165],
        195 => [70, 103, 164],
        196 => [35, 71, 139],
        198 => [142, 66, 133],
        199 => [99, 95, 98],
        200 => [130, 138, 93],
        208 => [229, 228, 223],
        209 => [176, 142, 68],
        210 => [112, 149, 120],
        211 => [121, 181, 181],
        212 => [159, 195, 233],
        213 => [108, 129, 183],
        216 => [143, 76, 42],
        217 => [124, 92, 70],
        218 => [150, 112, 159],
        219 => [107, 98, 155],
        220 => [167, 169, 206],
        221 => [205, 98, 152],
        222 => [228, 173, 200],
        223 => [220, 144, 149],
        224 => [240, 213, 160],
        225 => [235, 184, 127],
        226 => [253, 234, 141],
        232 => [125, 187, 221],
        268 => [52, 43, 117],
        301 => [80, 109, 84],
        302 => [91, 93, 105],
        303 => [0, 16, 176],
        304 => [44, 101, 29],
        305 => [82, 124, 174],
        306 => [51, 88, 130],
        307 => [16, 42, 220],
        308 => [61, 21, 133],
        309 => [52, 142, 64],
        310 => [91, 154, 76],
        311 => [159, 161, 172],
        312 => [89, 34, 89],
        313 => [31, 128, 29],
        314 => [159, 173, 192],
        315 => [9, 137, 207],
        316 => [123, 0, 123],
        317 => [124, 156, 107],
        318 => [138, 171, 133],
        319 => [185, 196, 177],
        320 => [202, 203, 209],
        321 => [167, 94, 155],
        322 => [123, 47, 123],
        323 => [148, 190, 129],
        324 => [168, 189, 153],
        325 => [223, 223, 222],
        326 => [218, 220, 225],
        327 => [151, 0, 0],
        328 => [177, 229, 166],
        329 => [152, 194, 219],
        330 => [255, 152, 220],
        331 => [255, 89, 89],
        332 => [117, 0, 0],
        333 => [239, 184, 56],
        334 => [248, 217, 109],
        335 => [231, 231, 236],
        336 => [199, 212, 228],
        337 => [255, 148, 148],
        338 => [190, 104, 98],
        339 => [86, 36, 36],
        340 => [241, 231, 199],
        341 => [254, 243, 187],
        342 => [224, 178, 208],
        343 => [212, 144, 189],
        344 => [150, 85, 85],
        345 => [143, 76, 42],
        346 => [211, 190, 150],
        347 => [226, 220, 188],
        348 => [237, 234, 234],
        349 => [233, 218, 218],
        350 => [136, 62, 62],
        351 => [188, 155, 93],
        352 => [199, 172, 120],
        353 => [202, 191, 163],
        354 => [187, 179, 178],
        355 => [108, 88, 75],
        356 => [160, 132, 79],
        357 => [149, 137, 136],
        358 => [171, 168, 158],
        359 => [175, 148, 131],
        360 => [150, 103, 102],
        361 => [86, 66, 54],
        362 => [126, 104, 63],
        363 => [105, 102, 92],
        364 => [90, 76, 66],
        365 => [106, 57, 9],
        // App/util/BrickColor.cpp `roblox_*` entries. Chaos Canyon uses these
        // heavily; treating them as unknown made most of the map medium grey.
        1001 => [248, 248, 248],
        1002 => [205, 205, 205],
        1003 => [17, 17, 17],
        1004 => [255, 0, 0],
        1005 => [255, 175, 0],
        1006 => [180, 128, 255],
        1007 => [163, 75, 75],
        1008 => [193, 190, 66],
        1009 => [255, 255, 0],
        1010 => [0, 0, 255],
        1011 => [0, 32, 96],
        1012 => [33, 84, 185],
        1013 => [4, 175, 236],
        1014 => [170, 85, 0],
        1015 => [170, 0, 170],
        1016 => [255, 102, 204],
        1017 => [255, 175, 0],
        1018 => [18, 238, 212],
        1019 => [0, 255, 255],
        1020 => [0, 255, 0],
        1021 => [58, 125, 21],
        1022 => [127, 142, 100],
        1023 => [140, 91, 159],
        1024 => [175, 221, 255],
        1025 => [255, 201, 201],
        1026 => [177, 167, 255],
        1027 => [159, 243, 233],
        1028 => [204, 255, 204],
        1029 => [255, 255, 204],
        1030 => [255, 204, 153],
        1031 => [98, 37, 209],
        1032 => [255, 0, 191],
        _ => [163, 162, 165],
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ImportError {
    InvalidXml(String),
    MissingProperty(String),
}

impl fmt::Display for ImportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidXml(message) => write!(f, "invalid Roblox XML place: {message}"),
            Self::MissingProperty(name) => write!(f, "Roblox part is missing {name}"),
        }
    }
}

impl std::error::Error for ImportError {}

#[derive(Debug)]
pub enum LegacyPackageError {
    Asset(AssetError),
    Json(serde_json::Error),
}

impl fmt::Display for LegacyPackageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Asset(error) => write!(f, "could not write legacy project package: {error}"),
            Self::Json(error) => write!(f, "could not serialize imported scene: {error}"),
        }
    }
}

impl std::error::Error for LegacyPackageError {}

impl From<AssetError> for LegacyPackageError {
    fn from(error: AssetError) -> Self { Self::Asset(error) }
}

impl From<serde_json::Error> for LegacyPackageError {
    fn from(error: serde_json::Error) -> Self { Self::Json(error) }
}

#[cfg(test)]
mod tests {
    use super::*;

    const JOINT_FIXTURE: &str = r#"
<roblox>
  <Item class="Model" referent="RBXMODEL">
    <Properties><string name="Name">Rig</string></Properties>
    <Item class="Weld" referent="RBXWELD">
      <Properties>
        <string name="Name">TorsoArmWeld</string>
        <CoordinateFrame name="C0">
          <X>0</X><Y>2</Y><Z>0</Z>
          <R00>1</R00><R01>0</R01><R02>0</R02>
          <R10>0</R10><R11>1</R11><R12>0</R12>
          <R20>0</R20><R21>0</R21><R22>1</R22>
        </CoordinateFrame>
        <CoordinateFrame name="C1">
          <X>1</X><Y>0</Y><Z>0</Z>
          <R00>0</R00><R01>-1</R01><R02>0</R02>
          <R10>1</R10><R11>0</R11><R12>0</R12>
          <R20>0</R20><R21>0</R21><R22>1</R22>
        </CoordinateFrame>
        <bool name="Enabled">true</bool>
        <Ref name="Part0">RBXTORSO</Ref>
        <Ref name="Part1">RBXARM</Ref>
      </Properties>
    </Item>
    <Item class="Motor6D" referent="RBXMOTOR">
      <Properties>
        <string name="Name">NeckMotor</string>
        <float name="DesiredAngle">0.25</float>
        <float name="MaxVelocity">3.5</float>
        <bool name="Enabled">true</bool>
        <Ref name="Part0">RBXTORSO</Ref>
        <Ref name="Part1">RBXHEAD</Ref>
      </Properties>
    </Item>
    <Item class="WeldConstraint" referent="RBXCONSTRAINT">
      <Properties>
        <string name="Name">HatConstraint</string>
        <Ref name="Part0Internal">RBXHEAD</Ref>
        <Ref name="Part1Internal">RBXHAT</Ref>
        <int name="State">3</int>
      </Properties>
    </Item>
    <Item class="Snap" referent="RBXSNAP">
      <Properties>
        <string name="Name">RuntimeSnap</string>
        <bool name="Enabled">false</bool>
        <Ref name="Part0">RBXTORSO</Ref>
        <Ref name="Part1">null</Ref>
      </Properties>
    </Item>
    <Item class="Part" referent="RBXTORSO">
      <Properties>
        <string name="Name">Torso</string>
        <Vector3 name="size"><X>2</X><Y>2</Y><Z>1</Z></Vector3>
      </Properties>
    </Item>
    <Item class="Part" referent="RBXARM">
      <Properties>
        <string name="Name">Arm</string>
        <Vector3 name="size"><X>1</X><Y>2</Y><Z>1</Z></Vector3>
      </Properties>
    </Item>
    <Item class="Part" referent="RBXHEAD">
      <Properties>
        <string name="Name">Head</string>
        <Vector3 name="size"><X>1</X><Y>1</Y><Z>1</Z></Vector3>
      </Properties>
    </Item>
    <Item class="Part" referent="RBXHAT">
      <Properties>
        <string name="Name">Hat</string>
        <Vector3 name="size"><X>1</X><Y>0.5</Y><Z>1</Z></Vector3>
      </Properties>
    </Item>
  </Item>
</roblox>
"#;

    #[test]
    fn joints_are_imported_as_typed_relations() {
        let map = import_roblox_xml(JOINT_FIXTURE).expect("fixture should parse");
        assert_eq!(map.joints.len(), 4);
        assert_eq!(map.unresolved_joint_endpoints, 0);

        let weld = map.joints.iter().find(|joint| joint.name == "TorsoArmWeld").unwrap();
        assert_eq!(weld.kind, ImportedJointKind::Weld);
        assert_eq!(weld.class, "Weld");
        assert_eq!(weld.part0_path.as_deref(), Some(&["Rig".into(), "Torso".into()][..]));
        assert_eq!(weld.part1_path.as_deref(), Some(&["Rig".into(), "Arm".into()][..]));
        assert!((weld.c0.position.y - 2.0).abs() < 1e-5);
        assert!((weld.c1.position.x - 1.0).abs() < 1e-5);

        let motor = map.joints.iter().find(|joint| joint.name == "NeckMotor").unwrap();
        assert_eq!(motor.kind, ImportedJointKind::Motor);
        assert_eq!(motor.desired_angle, Some(0.25));
        assert_eq!(motor.max_velocity, Some(3.5));

        let constraint = map.joints.iter().find(|joint| joint.name == "HatConstraint").unwrap();
        assert_eq!(constraint.kind, ImportedJointKind::Constraint);
        assert_eq!(constraint.part0_path.as_deref(), Some(&["Rig".into(), "Head".into()][..]));
        assert_eq!(constraint.part1_path.as_deref(), Some(&["Rig".into(), "Hat".into()][..]));

        let snap = map.joints.iter().find(|joint| joint.name == "RuntimeSnap").unwrap();
        assert_eq!(snap.kind, ImportedJointKind::Snap);
        assert!(!snap.enabled);
        assert!(snap.part1_path.is_none());
    }

    #[test]
    fn wedge_parts_are_imported_with_their_anchored_flag() {
        let xml = r#"
<roblox>
  <Item class="WedgePart" referent="RBXRAMP">
    <Properties>
      <string name="Name">Ramp</string>
      <Vector3 name="size"><X>4</X><Y>2</Y><Z>6</Z></Vector3>
      <bool name="Anchored">true</bool>
    </Properties>
  </Item>
</roblox>
"#;
        let map = import_roblox_xml(xml).expect("fixture should parse");
        assert_eq!(map.parts.len(), 1);
        assert_eq!(map.skipped_classes.values().sum::<usize>(), 0);
        let ramp = &map.parts[0];
        assert!(ramp.anchored);
        assert!(matches!(ramp.shape, Chunk::Wedge(_)));
        assert_eq!(ramp.name, "Ramp");
    }

    #[test]
    fn cylinder_mesh_modifier_becomes_a_primitive_cylinder() {
        let xml = r#"
<roblox>
  <Item class="Part" referent="RBXPILLAR">
    <Properties>
      <string name="Name">Pillar</string>
      <Vector3 name="size"><X>4</X><Y>6</Y><Z>2</Z></Vector3>
    </Properties>
    <Item class="CylinderMesh" referent="RBXCYLINDER">
      <Properties><string name="Name">CylinderMesh</string></Properties>
    </Item>
  </Item>
</roblox>
"#;
        let map = import_roblox_xml(xml).expect("fixture should parse");
        assert_eq!(map.meshes.len(), 1);
        assert_eq!(map.meshes[0].class, "CylinderMesh");
        assert_eq!(map.meshes[0].parent_referent, "RBXPILLAR");
        assert_eq!(map.meshes[0].mesh_type, 4);
        assert_eq!(map.skipped_classes.values().sum::<usize>(), 0);
        let Chunk::Cylinder(cylinder) = map.parts[0].shape else {
            panic!("parent shape should be derived as a cylinder");
        };
        assert!((cylinder.radius - 1.0).abs() < 1e-5);
        assert!((cylinder.height - 6.0).abs() < 1e-5);
        assert_eq!(cylinder.segments, 24);

        let scene: Value = serde_json::from_slice(&map.scene_json_bytes().unwrap()).unwrap();
        assert_eq!(scene["parts"][0]["shape"]["kind"], "cylinder");
    }

    #[test]
    fn roblox_brick_colors_use_the_2016_source_table() {
        let xml = r#"
<roblox>
  <Item class="Part" referent="RBXORANGE"><Properties><int name="BrickColor">1005</int></Properties></Item>
  <Item class="Part" referent="RBXCYAN"><Properties><int name="BrickColor">1013</int></Properties></Item>
  <Item class="Part" referent="RBXCAMO"><Properties><int name="BrickColor">1021</int></Properties></Item>
</roblox>
"#;
        let map = import_roblox_xml(xml).expect("fixture should parse");
        let colors: Vec<_> = map.parts.iter().map(|part| part.color_rgb).collect();
        assert_eq!(
            colors,
            vec![[255, 175, 0], [4, 175, 236], [58, 125, 21]]
        );
    }

    #[test]
    fn authored_part_friction_survives_the_scene_round_trip() {
        let xml = r#"
<roblox>
  <Item class="Part" referent="RBXDEFAULT"><Properties><string name="Name">Default</string></Properties></Item>
  <Item class="Part" referent="RBXICE"><Properties>
    <string name="Name">Ice</string>
    <float name="Friction">0.02</float>
  </Properties></Item>
</roblox>
"#;
        let map = import_roblox_xml(xml).expect("fixture should parse");
        assert!((map.parts[0].friction - 0.3).abs() < 1.0e-6);
        assert!((map.parts[1].friction - 0.02).abs() < 1.0e-6);

        let scene: Value = serde_json::from_slice(&map.scene_json_bytes().unwrap()).unwrap();
        assert!((scene["parts"][1]["friction"].as_f64().unwrap() - 0.02).abs() < 1.0e-6);
    }

    #[test]
    fn part_materials_keep_source_enum_values_and_exact_diffuse_ids() {
        let xml = r#"
<roblox>
  <Item class="Part" referent="RBXWOOD"><Properties><token name="Material">512</token></Properties></Item>
  <Item class="Part" referent="RBXSLATE"><Properties><token name="Material">800</token></Properties></Item>
  <Item class="Part" referent="RBXALUMINUM"><Properties><token name="Material">1072</token></Properties></Item>
  <Item class="Part" referent="RBXICE"><Properties><token name="Material">1536</token></Properties></Item>
  <Item class="Part" referent="RBXOTHER"><Properties><token name="Material">12345</token></Properties></Item>
</roblox>
"#;
        let map = import_roblox_xml(xml).expect("fixture should parse");
        let materials: Vec<_> = map.parts.iter().map(|part| part.material).collect();
        assert_eq!(
            materials,
            vec![
                LegacyMaterial::Wood,
                LegacyMaterial::Slate,
                LegacyMaterial::Aluminum,
                LegacyMaterial::Ice,
                LegacyMaterial::Other(12345),
            ]
        );
        assert_eq!(LegacyMaterial::Wood.diffuse_asset_id(), Some(153_465_837));
        assert_eq!(LegacyMaterial::Slate.diffuse_asset_id(), Some(153_465_732));
        assert_eq!(LegacyMaterial::Aluminum.diffuse_asset_id(), Some(153_465_459));
        assert_eq!(LegacyMaterial::Ice.diffuse_asset_id(), Some(153_465_459));
        assert_eq!(LegacyMaterial::Other(12345).diffuse_asset_id(), None);
    }

    #[test]
    fn material_albedo_follows_source_shader_configs() {
        let brick = [255, 128, 0];
        // CFG_OPT_DIFFUSE_CONST: diffuse = 1, so Ice/Aluminum keep BrickColor.
        assert_eq!(
            LegacyMaterial::Ice.albedo_rgb(brick, Some([0, 0, 0, 255])),
            brick
        );
        // Default materials multiply BrickColor by diffuse.rgb.
        assert_eq!(
            LegacyMaterial::Wood.albedo_rgb(brick, Some([128, 64, 32, 255])),
            [128, 32, 0]
        );
        // CFG_OPT_BLEND_COLOR: lerp(white, BrickColor, diffuse.a) * diffuse.rgb.
        assert_eq!(
            LegacyMaterial::Grass.albedo_rgb(brick, Some([255, 255, 255, 128])),
            [255, 191, 127]
        );
        // A missing exact map retains authored color instead of a grey fallback.
        assert_eq!(
            LegacyMaterial::Slate.albedo_rgb(brick, None),
            brick
        );
    }

    #[test]
    fn decals_are_emitted_as_generic_surface_layers() {
        let xml = r#"
<roblox>
  <Item class="Part" referent="RBXWALL">
    <Properties>
      <string name="Name">Wall</string>
      <Vector3 name="size"><X>4</X><Y>2</Y><Z>1</Z></Vector3>
    </Properties>
    <Item class="Decal" referent="RBXDECALSIGN">
      <Properties>
        <string name="Name">Sign</string>
        <int name="Face">5</int>
        <Content name="Texture"><url>rbxassetid://1234</url></Content>
        <float name="Transparency">0.25</float>
      </Properties>
    </Item>
  </Item>
</roblox>
"#;
        let map = import_roblox_xml(xml).expect("fixture should parse");
        assert_eq!(map.decals.len(), 1);
        assert_eq!(map.decals[0].class, "Decal");
        assert_eq!(map.decals[0].face, 5);
        assert_eq!(map.decals[0].parent_referent, "RBXWALL");
        let scene: Value = serde_json::from_slice(&map.scene_json_bytes().unwrap()).unwrap();
        let layer = &scene["surfaceLayers"][0];
        assert_eq!(layer["face"], 5);
        assert_eq!(layer["parentReferent"], "RBXWALL");
        assert_eq!(layer["textureUri"], "rbxassetid://1234");
        assert!((layer["opacity"].as_f64().unwrap() - 0.75).abs() < 1e-5);
        assert_eq!(layer["sourceClass"], "Decal");
        assert_eq!(layer["parentPath"][0], "Wall");
    }

    #[test]
    fn tool_grips_resolve_to_handle_part_attachments() {
        let xml = r#"
<roblox>
  <Item class="Tool" referent="RBXTOOL">
    <Properties>
      <string name="Name">Sword</string>
      <CoordinateFrame name="Grip">
        <X>1</X><Y>0</Y><Z>0</Z>
        <R00>1</R00><R01>0</R01><R02>0</R02>
        <R10>0</R10><R11>1</R11><R12>0</R12>
        <R20>0</R20><R21>0</R21><R22>1</R22>
      </CoordinateFrame>
    </Properties>
    <Item class="Part" referent="RBXHANDLE">
      <Properties>
        <string name="Name">Handle</string>
        <Vector3 name="size"><X>1</X><Y>4</Y><Z>1</Z></Vector3>
      </Properties>
    </Item>
  </Item>
</roblox>
"#;
        let map = import_roblox_xml(xml).expect("fixture should parse");
        assert_eq!(map.tools.len(), 1);
        assert_eq!(map.tools[0].handle_path.as_deref(), Some(&["Sword".into(), "Handle".into()][..]));
        assert_eq!(map.tools[0].handle_referent.as_deref(), Some("RBXHANDLE"));
        let scene: Value = serde_json::from_slice(&map.scene_json_bytes().unwrap()).unwrap();
        let attachment = &scene["attachments"][0];
        assert_eq!(attachment["label"], "grip.hand");
        assert_eq!(attachment["parentPath"][1], "Handle");
        assert_eq!(attachment["parentReferent"], "RBXHANDLE");
        assert_eq!(attachment["position"][0], 1.0);
        assert_eq!(attachment["sourceClass"], "Tool");
    }

    #[test]
    fn part_referents_are_retained_for_runtime_resolution() {
        let map = import_roblox_xml(JOINT_FIXTURE).expect("fixture should parse");
        let torso = map.parts.iter().find(|part| part.name == "Torso").unwrap();
        assert_eq!(torso.referent, "RBXTORSO");
    }

    #[test]
    fn unresolved_referents_are_counted_not_dropped() {
        let xml = JOINT_FIXTURE.replace("<Ref name=\"Part1\">RBXARM</Ref>", "<Ref name=\"Part1\">RBXMISSING</Ref>");
        let map = import_roblox_xml(&xml).expect("fixture should parse");
        assert_eq!(map.unresolved_joint_endpoints, 1);
        let weld = map.joints.iter().find(|joint| joint.name == "TorsoArmWeld").unwrap();
        assert!(weld.part1_path.is_none());
    }

    #[test]
    fn joints_are_emitted_into_the_package_scene() {
        let map = import_roblox_xml(JOINT_FIXTURE).expect("fixture should parse");
        let buffer = std::io::Cursor::new(Vec::new());
        let buffer = map.write_prim_package(buffer, "test", "JointFixture").expect("package should write");
        let mut package = prim_asset::ProjectPackage::open(buffer).expect("package should open");
        let scene = package.read_entry("scene").expect("scene entry should exist");
        let scene: Value = serde_json::from_slice(&scene).expect("scene should be JSON");
        assert_eq!(scene["formatVersion"], 2);
        assert_eq!(scene["joints"].as_array().unwrap().len(), 4);
        let weld = scene["joints"].as_array().unwrap().iter()
            .find(|joint| joint["name"] == "TorsoArmWeld").unwrap();
        assert_eq!(weld["kind"], "weld");
        assert_eq!(weld["part0"][1], "Torso");
        assert_eq!(weld["part1"][1], "Arm");
        assert_eq!(weld["c0Position"][1], 2.0);
        let manifest = package.manifest();
        let scene_entry = manifest.entry("scene").unwrap();
        assert!(scene_entry.capabilities.contains("relations"));
    }

    #[test]
    fn lighting_carries_clock_latitude_and_chroma_into_the_render_view() {
        let xml = r#"
<roblox>
  <Item class="Lighting" referent="RBXLIGHT">
    <Properties>
      <Color3 name="Ambient"><R>0.25</R><G>0.5</G><B>0.75</B></Color3>
      <float name="Brightness">1.5</float>
      <string name="TimeOfDay">12:30:00</string>
      <float name="GeographicLatitude">10</float>
      <Color3 name="ColorShift_Top"><R>0.8</R><G>0.2</G><B>0.2</B></Color3>
      <bool name="GlobalShadows">true</bool>
    </Properties>
  </Item>
  <Item class="Part" referent="RBXGROUND">
    <Properties>
      <string name="Name">Ground</string>
      <Vector3 name="size"><X>4</X><Y>1</Y><Z>4</Z></Vector3>
    </Properties>
  </Item>
</roblox>
"#;
        let map = import_roblox_xml(xml).expect("fixture should parse");
        assert_eq!(map.lighting.ambient, [0.25, 0.5, 0.75]);
        assert!((map.lighting.clock_time - 12.5).abs() < 1.0e-4);
        assert_eq!(map.lighting.geographic_latitude, 10.0);
        assert_eq!(map.lighting.color_shift_top, [0.8, 0.2, 0.2]);
        assert!(map.lighting.global_shadows);
        assert_eq!(map.lighting.brightness, 1.5);
    }

    #[test]
    fn content_urls_keep_query_separators() {
        let xml = r#"
<roblox>
  <Item class="Sky" referent="RBXSKY">
    <Properties>
      <Content name="SkyboxBk"><url>http://www.roblox.com/asset/?version=1&amp;id=1327340</url></Content>
    </Properties>
  </Item>
</roblox>
"#;
        let map = import_roblox_xml(xml).expect("fixture should parse");
        assert_eq!(
            map.sky.expect("sky should import").skybox_bk,
            "http://www.roblox.com/asset/?version=1&id=1327340"
        );
    }

    #[test]
    fn legacy_asset_id_accepts_exact_uri_forms() {
        assert_eq!(legacy_asset_id("rbxassetid://1234"), Some(1234));
        assert_eq!(
            legacy_asset_id("http://www.roblox.com/asset/?version=1&id=1327340"),
            Some(1327340)
        );
        assert_eq!(
            legacy_asset_id("http://www.roblox.com/asset/?id=1017347"),
            Some(1017347)
        );
        assert_eq!(legacy_asset_id("rbxasset://sky/plainsky512_bk.jpg"), None);
    }

    #[test]
    fn spawn_location_content_path_resolves_to_its_exact_asset_id() {
        assert_eq!(
            legacy_content_asset_id("rbxasset://Textures/SpawnLocation.png"),
            Some(LEGACY_SPAWN_LOCATION_TEXTURE_ASSET_ID)
        );
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("prim-spawn-asset-cache-{unique}"));
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("12224170.png"), b"spawn-png-bytes").unwrap();
        assert_eq!(
            resolve_legacy_asset_bytes(
                "rbxasset://Textures/SpawnLocation.png",
                &[root.clone()]
            ),
            Some(b"spawn-png-bytes".to_vec())
        );
        fs::remove_dir_all(root).ok();
    }

    #[test]
    fn numeric_asset_uris_resolve_from_the_exact_id_cache() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("prim-asset-cache-{unique}"));
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("1327340.png"), b"exact-png-bytes").unwrap();

        let asset = resolve_one(
            "http://www.roblox.com/asset/?version=1&id=1327340",
            &[root.clone()],
            7,
        )
        .expect("numeric URI should resolve from cache");
        assert_eq!(asset.id, "legacy-asset-1327340");
        assert_eq!(asset.path, "legacy-assets/1327340.png");
        assert_eq!(asset.media_type, "image/png");
        assert_eq!(asset.bytes, b"exact-png-bytes");

        fs::remove_dir_all(root).ok();
    }
}

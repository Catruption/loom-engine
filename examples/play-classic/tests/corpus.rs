//! Environment-gated fidelity checks against real legacy places.
//!
//! Set `PRIM_CHAOS_CANYON` to the path of `2011 - Chaos Canyon.rbxl` to run
//! these. They are skipped by default because the corpus is not shipped with
//! the repository.

#![allow(deprecated)]

use prim_chunk::Chunk;
use prim_legacy_humanoid::{
    file_mesh::parse_file_mesh_v2, FALL_ANIMATION_ASSET_ID, JUMP_ANIMATION_ASSET_ID,
    LEGACY_FACE_TEXTURE_ASSET_ID, LEGACY_HEAD_MESH_ASSET_ID, WALK_ANIMATION_ASSET_ID,
};
use prim_legacy_import::{
    import_roblox_xml, legacy_asset_cache_root, legacy_asset_id, legacy_content_asset_id,
    LegacyMaterial, LEGACY_SPAWN_LOCATION_TEXTURE_ASSET_ID,
};
use prim_scene::load_scene_json;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

fn corpus_path(variable: &str) -> Option<PathBuf> {
    let value = std::env::var_os(variable)?;
    let path = PathBuf::from(value);
    assert!(path.exists(), "{variable} points to a missing file: {}", path.display());
    Some(path)
}

fn load_chaos_canyon() -> Option<prim_legacy_import::ImportedMap> {
    let path = corpus_path("PRIM_CHAOS_CANYON")?;
    let xml = std::fs::read_to_string(&path).expect("map should be readable UTF-8 XML");
    Some(import_roblox_xml(&xml).expect("map should import"))
}

#[test]
fn chaos_canyon_keeps_legacy_fidelity_counts() {
    let Some(map) = load_chaos_canyon() else { return };

    assert_eq!(map.parts.len(), 2101);
    // 604 explicit legacy joints plus 2545 relations derived from touching
    // SurfaceType faces. These are authored source data, not simulation hacks.
    assert_eq!(map.joints.len(), 3149);
    assert_eq!(map.derived_surface_welds, 2545);

    // Exact authored SurfaceType values in NormalId order:
    // Right, Top, Back, Left, Bottom, Front. These are source data, not a
    // renderer heuristic; each face's value drives both derived welds and the
    // derived visual surface pattern.
    let mut surfaces: [BTreeMap<u8, usize>; 6] = std::array::from_fn(|_| BTreeMap::new());
    for part in &map.parts {
        for (face, value) in part.surfaces.iter().enumerate() {
            *surfaces[face].entry(*value).or_insert(0usize) += 1;
        }
    }
    assert_eq!(surfaces[0], BTreeMap::from([(0, 2004), (1, 4), (2, 93)]));
    assert_eq!(surfaces[1], BTreeMap::from([(0, 503), (2, 675), (3, 923)]));
    assert_eq!(surfaces[2], BTreeMap::from([(0, 1995), (1, 13), (2, 93)]));
    assert_eq!(surfaces[3], BTreeMap::from([(0, 1994), (1, 7), (2, 100)]));
    assert_eq!(
        surfaces[4],
        BTreeMap::from([(0, 443), (1, 12), (2, 28), (3, 8), (4, 1610)])
    );
    assert_eq!(surfaces[5], BTreeMap::from([(0, 2012), (1, 18), (2, 71)]));

    assert_eq!(map.scripts.len(), 47);
    assert_eq!(map.tools.len(), 6);
    assert_eq!(map.decals.len(), 23);
    assert_eq!(map.meshes.len(), 26);
    assert!(map.sky.is_some());

    let cylinders = map
        .parts
        .iter()
        .filter(|part| matches!(part.shape, Chunk::Cylinder(_)))
        .count();
    assert_eq!(cylinders, 21, "CylinderMesh parents should resolve by referent");

    let mut faces = BTreeMap::new();
    for decal in &map.decals {
        assert_eq!(decal.class, "Decal");
        *faces.entry(decal.face).or_insert(0usize) += 1;
    }
    assert_eq!(faces.get(&5), Some(&12), "NormalId 5 is Front (-Z)");
    assert_eq!(faces.get(&1), Some(&11), "NormalId 1 is Top (+Y)");

    let scene_bytes = map.scene_json_bytes().expect("scene document should build");
    let mut scene = load_scene_json(&scene_bytes).expect("scene document should load");
    assert_eq!(scene.parts.len(), 2101);
    assert_eq!(scene.relations.len(), 3149);
    assert_eq!(scene.skipped_joints.len(), 0);
    assert_eq!(scene.surface_layers.len(), 16);
    assert_eq!(scene.skipped_surface_layers, 7);
    assert_eq!(scene.attachment_count, 6, "each tool grip becomes a generic anchor");
    assert!(
        scene.parts.iter().zip(&map.parts).all(|(loaded, source)| loaded.surfaces == source.surfaces),
        "authored SurfaceType values must survive the scene document"
    );

    let authored = scene.parts.iter().filter(|part| part.anchored).count();
    assert_eq!(authored, 489);
    scene.propagate_rigid_anchors();
    let propagated = scene.parts.iter().filter(|part| part.anchored).count();
    let movable = scene.bodies.iter().filter(|body| body.mass.inverse_mass > 0.0).count();
    assert_eq!(propagated, 2068);
    assert_eq!(movable, 27);
}

#[test]
fn chaos_canyon_keeps_exact_authored_asset_ids() {
    let Some(map) = load_chaos_canyon() else { return };
    let sky = map.sky.as_ref().expect("Chaos Canyon should import its Sky");

    let sky_faces = [
        (&sky.skybox_bk, 1327340_u64),
        (&sky.skybox_dn, 1327341),
        (&sky.skybox_ft, 1327338),
        (&sky.skybox_lf, 1327339),
        (&sky.skybox_rt, 1327337),
        (&sky.skybox_up, 1327342),
    ];
    for (uri, id) in sky_faces {
        assert_eq!(
            uri,
            &format!("http://www.roblox.com/asset/?version=1&id={id}"),
            "XML entity references must survive importer parsing"
        );
        assert_eq!(legacy_asset_id(uri), Some(id));
    }

    let decal_ids: BTreeSet<u64> = map.decals.iter()
        .filter_map(|decal| legacy_asset_id(&decal.texture))
        .collect();
    assert_eq!(
        decal_ids,
        BTreeSet::from([1010893, 1017341, 1017343, 1017345, 1017347])
    );

    let spawn_decals: Vec<_> = map
        .decals
        .iter()
        .filter(|decal| decal.texture.to_ascii_lowercase().contains("spawnlocation.png"))
        .collect();
    assert_eq!(spawn_decals.len(), 11);
    for decal in spawn_decals {
        assert_eq!(
            legacy_content_asset_id(&decal.texture),
            Some(LEGACY_SPAWN_LOCATION_TEXTURE_ASSET_ID)
        );
    }
}

#[test]
fn chaos_canyon_uses_the_exact_2016_roblox_brick_colors() {
    let Some(map) = load_chaos_canyon() else { return };
    let count_color = |rgb: [u8; 3]| {
        map.parts.iter().filter(|part| part.color_rgb == rgb).count()
    };
    // BrickColor.cpp roblox_1005/1013/1019/1021. A missing table entry used to
    // flatten all of these to the importer's [163, 162, 165] fallback.
    assert_eq!(count_color([255, 175, 0]), 243);
    assert_eq!(count_color([4, 175, 236]), 103);
    assert_eq!(count_color([0, 255, 255]), 90);
    assert_eq!(count_color([58, 125, 21]), 38);
}

#[test]
fn chaos_canyon_materials_follow_the_source_part_material_table() {
    let Some(map) = load_chaos_canyon() else { return };
    let count = |material: LegacyMaterial| {
        map.parts.iter().filter(|part| part.material == material).count()
    };
    assert_eq!(count(LegacyMaterial::Ice), 660);
    assert_eq!(count(LegacyMaterial::DiamondPlate), 498);
    assert_eq!(count(LegacyMaterial::Wood), 477);
    assert_eq!(count(LegacyMaterial::Slate), 371);
    // The place has 68 Plastic tokens, but one belongs to Terrain, which is
    // not a Part and is reported as an unsupported class rather than invented.
    assert_eq!(count(LegacyMaterial::Plastic), 67);
    assert_eq!(map.skipped_classes.get("Terrain").copied(), Some(1));
    assert_eq!(count(LegacyMaterial::Aluminum), 21);
    assert_eq!(count(LegacyMaterial::Grass), 7);

    let expected_diffuse_ids = [
        (LegacyMaterial::Ice, 153_465_459),
        (LegacyMaterial::Aluminum, 153_465_459),
        (LegacyMaterial::DiamondPlate, 153_465_505),
        (LegacyMaterial::Wood, 153_465_837),
        (LegacyMaterial::Slate, 153_465_732),
        (LegacyMaterial::Plastic, 153_465_628),
        (LegacyMaterial::Grass, 153_465_576),
    ];
    for (material, id) in expected_diffuse_ids {
        assert_eq!(material.diffuse_asset_id(), Some(id));
    }
}

#[test]
fn chaos_canyon_exact_asset_cache_matches_the_authored_ids() {
    let Some(path) = corpus_path("PRIM_CHAOS_CANYON") else { return };
    let cache = legacy_asset_cache_root(&path);
    if !cache.is_dir() { return; }

    for id in [1017341, 1017343, 1017345, 1017347, 1327337, 1327338, 1327339, 1327340, 1327341, 1327342] {
        let file = cache.join(format!("{id}.png"));
        assert!(file.is_file(), "missing exact-ID asset {id}; run tools/fetch-legacy-assets.py");
        assert!(std::fs::metadata(&file).map(|meta| meta.len() > 0).unwrap_or(false));
    }
    let head_mesh = cache.join(format!("{LEGACY_HEAD_MESH_ASSET_ID}.mesh"));
    assert!(head_mesh.is_file(), "missing exact head mesh; run tools/fetch-legacy-assets.py");
    let face_texture = cache.join(format!("{LEGACY_FACE_TEXTURE_ASSET_ID}.png"));
    assert!(face_texture.is_file(), "missing exact face texture; run tools/fetch-legacy-assets.py");
    let spawn_texture = cache.join(format!("{LEGACY_SPAWN_LOCATION_TEXTURE_ASSET_ID}.png"));
    assert!(spawn_texture.is_file(), "missing exact spawn-location texture; run tools/fetch-legacy-assets.py");
    for (id, extension) in [
        (WALK_ANIMATION_ASSET_ID, "rbxm"),
        (JUMP_ANIMATION_ASSET_ID, "rbxmx"),
        (FALL_ANIMATION_ASSET_ID, "rbxm"),
    ] {
        let file = cache.join(format!("{id}.{extension}"));
        assert!(file.is_file(), "missing exact animation asset {id}; run tools/fetch-legacy-assets.py");
        assert!(std::fs::metadata(&file).map(|meta| meta.len() > 0).unwrap_or(false));
    }

    let manifest = std::fs::read_to_string(cache.join("manifest.json"))
        .expect("asset cache should have a provenance manifest");
    for id in [1010893, 1017341, 1017343, 1017345, 1017347, 12224170, 1327337, 1327338, 1327339, 1327340, 1327341, 1327342, 153465459, 153465505, 153465576, 153465628, 153465732, 153465837, LEGACY_HEAD_MESH_ASSET_ID, LEGACY_FACE_TEXTURE_ASSET_ID, WALK_ANIMATION_ASSET_ID, JUMP_ANIMATION_ASSET_ID, FALL_ANIMATION_ASSET_ID] {
        assert!(manifest.contains(&format!("\"id\": \"{id}\"")), "manifest should report {id}");
    }
    assert!(manifest.contains("\"status\": \"authentication_required\""));
    assert!(manifest.contains("rbxasset://fonts/head.mesh"));
    assert!(manifest.contains("rbxasset://textures/face.png"));
}

#[test]
fn chaos_canyon_head_mesh_is_the_exact_source_asset() {
    let Some(path) = corpus_path("PRIM_CHAOS_CANYON") else { return };
    let cache = legacy_asset_cache_root(&path);
    if !cache.is_dir() { return; }
    let bytes = std::fs::read(cache.join(format!("{LEGACY_HEAD_MESH_ASSET_ID}.mesh")))
        .expect("exact head mesh should be cached");
    let mesh = parse_file_mesh_v2(&bytes).expect("exact head mesh should parse");
    assert_eq!(mesh.vertices.len(), 517);
    assert_eq!(mesh.indices.len(), 846 * 3);
}


#[test]
fn chaos_canyon_stairs_inherit_anchoring_through_rigid_welds() {
    let Some(map) = load_chaos_canyon() else { return };
    let scene_bytes = map.scene_json_bytes().expect("scene document should build");
    let mut scene = load_scene_json(&scene_bytes).expect("scene document should load");

    // These are leaf parts named `stairs`, not a model named `Stairs`:
    // 63 Part + 56 WedgePart, 8 of which are unanchored in the source.
    let stairs: Vec<_> = scene
        .parts
        .iter()
        .enumerate()
        .filter(|(_, part)| part.name == "stairs")
        .map(|(index, _)| index)
        .collect();
    assert_eq!(stairs.len(), 119);

    let authored = stairs.iter().filter(|&&index| scene.parts[index].anchored).count();
    assert_eq!(authored, 111);
    assert!(stairs.iter().any(|&index| !scene.parts[index].anchored));

    scene.propagate_rigid_anchors();

    for &index in &stairs {
        assert!(scene.parts[index].anchored, "stair part {} should inherit anchoring", index);
        assert_eq!(scene.bodies[index].mass.inverse_mass, 0.0);
    }
    assert_eq!(
        scene.parts.iter().filter(|part| part.anchored).count(),
        2068,
        "surface-derived rigid welds legally anchor their whole assemblies"
    );
}

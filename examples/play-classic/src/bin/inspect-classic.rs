use prim_chunk::Chunk;
use prim_legacy_import::import_roblox_xml;
use prim_scene::load_scene_json;
use std::fs::File;
use std::io::BufWriter;
use std::path::PathBuf;

fn main() {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let path = match args.first().filter(|arg| !arg.to_string_lossy().starts_with("--")).map(PathBuf::from) {
        Some(path) => path,
        None => {
            eprintln!("Usage: inspect-classic <map.rbxl-or-rbxlx> [--prim-zip output.prim.zip] [--asset-root directory ...]");
            std::process::exit(2);
        }
    };
    let xml = std::fs::read_to_string(&path).unwrap_or_else(|error| {
        eprintln!("Could not read {}: {error}", path.display());
        std::process::exit(1);
    });
    let map = import_roblox_xml(&xml).unwrap_or_else(|error| {
        eprintln!("Could not import {}: {error}", path.display());
        std::process::exit(1);
    });
    println!(
        "{}: {} parts, {} joints, {} stored scripts (inert), {} tools, {} surface marks, {} mesh modifiers, {} sky environments",
        path.display(),
        map.parts.len(),
        map.joints.len(),
        map.scripts.len(),
        map.tools.len(),
        map.decals.len(),
        map.meshes.len(),
        usize::from(map.sky.is_some())
    );
    if map.unresolved_joint_endpoints > 0 {
        println!("  {} unresolved joint endpoints", map.unresolved_joint_endpoints);
    }
    let mut by_kind = std::collections::BTreeMap::new();
    for joint in &map.joints {
        *by_kind.entry(format!("{:?}", joint.kind)).or_insert(0usize) += 1;
    }
    for (kind, count) in by_kind {
        println!("  joint kind {kind}: {count}");
    }
    for (class, count) in &map.skipped_classes {
        println!("  skipped {class}: {count}");
    }
    let primitive_cylinders = map.parts.iter()
        .filter(|part| matches!(part.shape, Chunk::Cylinder(_)))
        .count();
    println!("  derived primitive shapes: {primitive_cylinders} cylinders");

    // Authored SurfaceType values in NormalId order. The visual surface pass
    // derives patterns from these exact values rather than guessing from
    // material colors or decal textures.
    let face_names = ["Right", "Top", "Back", "Left", "Bottom", "Front"];
    for (face, name) in face_names.iter().enumerate() {
        let mut counts = std::collections::BTreeMap::new();
        for part in &map.parts {
            *counts.entry(part.surfaces[face]).or_insert(0usize) += 1;
        }
        let rendered: Vec<_> = counts.iter()
            .map(|(value, count)| format!("{}={}", prim_legacy_import::surface_type_name(*value), count))
            .collect();
        println!("  SurfaceType {name}: {}", rendered.join(" "));
    }

    // Validate the full boundary: importer source data -> scene document ->
    // live stores -> derived solver bindings.
    let scene_bytes = map.scene_json_bytes().expect("scene document should build");
    let mut scene = load_scene_json(&scene_bytes).expect("scene document should load");
    let source_anchored = scene.parts.iter().filter(|part| part.anchored).count();
    scene.propagate_rigid_anchors();
    let propagated_anchored = scene.parts.iter().filter(|part| part.anchored).count();
    let movable_bodies = scene.bodies.iter().filter(|body| body.mass.inverse_mass > 0.0).count();
    println!(
        "  loaded: {} entities, {} bodies, {} live relations, {} solver bindings, {} skipped joints",
        scene.entities.len(),
        scene.bodies.len(),
        scene.relations.len(),
        scene.constraint_bindings().len(),
        scene.skipped_joints.len(),
    );
    println!(
        "  anchoring: {} authored anchored, {} after rigid-weld propagation, {} movable bodies",
        source_anchored, propagated_anchored, movable_bodies,
    );
    println!(
        "  surface layers: {} loaded, {} skipped; {} grip anchors",
        scene.surface_layers.len(),
        scene.skipped_surface_layers,
        scene.attachment_count,
    );
    println!(
        "  lighting: GlobalShadows {}; clock {:.2}; latitude {:.4}; brightness {:.2}",
        map.lighting.global_shadows,
        map.lighting.clock_time,
        map.lighting.geographic_latitude,
        map.lighting.brightness,
    );
    for layer in &scene.surface_layers {
        println!("  surface layer face {} texture {}", layer.face, layer.texture_uri);
    }

    let mut output = None;
    let mut asset_roots = Vec::new();
    let mut index = 1;
    while index < args.len() {
        match args[index].to_string_lossy().as_ref() {
            "--prim-zip" | "--asset-root" => {
                let flag = args[index].to_string_lossy().into_owned();
                let Some(value) = args.get(index + 1) else {
                    eprintln!("{flag} requires a value");
                    std::process::exit(2);
                };
                if flag == "--prim-zip" { output = Some(PathBuf::from(value)); }
                else { asset_roots.push(PathBuf::from(value)); }
                index += 2;
            }
            other => {
                eprintln!("Unknown argument: {other}");
                std::process::exit(2);
            }
        }
    }
    let cache = prim_legacy_import::legacy_asset_cache_root(&path);
    if cache.is_dir() && !asset_roots.contains(&cache) {
        asset_roots.insert(0, cache);
    }
    if let Some(output) = output {
        let name = path.file_stem().and_then(|stem| stem.to_str()).unwrap_or("Imported Roblox Place");
        let file = File::create(&output).unwrap_or_else(|error| {
            eprintln!("Could not create {}: {error}", output.display());
            std::process::exit(1);
        });
        map.write_prim_package_with_asset_roots(BufWriter::new(file), "roblox-legacy-import", name, &asset_roots)
            .unwrap_or_else(|error| {
                eprintln!("Could not package {}: {error}", path.display());
                std::process::exit(1);
            });
        println!("wrote {}", output.display());
    }
}

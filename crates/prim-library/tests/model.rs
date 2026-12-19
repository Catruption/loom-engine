use prim_library::*;
use std::collections::BTreeSet;

const SABRE_JSON: &str = include_str!("../data/class/sabre.json");

fn sabre_registry() -> FrameworkRegistry {
    FrameworkRegistry::from_json(SABRE_JSON).expect("Sabre document must load")
}

#[test]
fn sabre_model_loads_exact_authored_parts() {
    let registry = sabre_registry();
    let model = registry
        .load_model(
            &LibraryId::new("model/sabre/tool"),
            &RegistryHandle::new(),
        )
        .expect("model/sabre/tool must load");

    assert_eq!(model.anchor.as_deref(), Some("Handle"));
    assert_eq!(model.parts.len(), 17);
    assert_eq!(
        model
            .parts
            .iter()
            .filter(|part| part.shape == ModelShape::Sphere)
            .count(),
        6
    );
    assert_eq!(
        model
            .parts
            .iter()
            .filter(|part| part.shape == ModelShape::Cylinder)
            .count(),
        4
    );
    assert_eq!(
        model
            .parts
            .iter()
            .filter(|part| part.shape == ModelShape::Box)
            .count(),
        1
    );
    assert_eq!(
        model
            .parts
            .iter()
            .filter(|part| part.shape == ModelShape::Mesh)
            .count(),
        6
    );

    let handle = model.part("Handle").expect("authored handle part");
    assert_eq!(handle.shape, ModelShape::Sphere);
    assert_eq!(handle.offset, [0.0, 0.0, 0.0]);
    assert!((handle.size[0] - 0.6).abs() < 1e-6);
    assert!((handle.size[2] - 2.8).abs() < 1e-6);
    assert_eq!(handle.color, [128, 187, 219]);
    assert_eq!(handle.transparency, 0.0);

    let bigsword = model.part("Bigsword").expect("authored blade part");
    assert_eq!(bigsword.shape, ModelShape::Mesh);
    assert_eq!(bigsword.mesh_asset, Some(11_442_510));
    assert_eq!(bigsword.offset, [0.0, 0.300_006_4, -4.25]);
    assert!((bigsword.size[0] - 1.25175595).abs() < 1e-6);
    assert!((bigsword.size[2] - 11.71492).abs() < 1e-5);

    let range = model.part("SwordRange").expect("authored range helper");
    assert!(range.is_invisible(), "zero-scale helper must not render");
}

#[test]
fn sabre_model_reports_the_exact_mesh_asset_ids_it_needs() {
    let registry = sabre_registry();
    let model = registry
        .load_model(
            &LibraryId::new("model/sabre/tool"),
            &RegistryHandle::new(),
        )
        .expect("model/sabre/tool must load");

    let expected: BTreeSet<u64> = [1_125_478, 9_753_878, 3_270_017, 11_376_946, 1_031_410, 11_442_510]
        .into_iter()
        .collect();
    assert_eq!(model.mesh_assets(), expected);
    assert!(model.mesh_assets().iter().all(|id| *id > 0));
}

#[test]
fn model_validation_rejects_ambiguous_or_incomplete_data() {
    let part = |name: &str, shape: ModelShape, mesh: Option<u64>| ModelPartDef {
        name: name.to_owned(),
        shape,
        size: [1.0, 1.0, 1.0],
        offset: [0.0, 0.0, 0.0],
        rotation: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0],
        color: [255, 255, 255],
        transparency: 0.0,
        reflectance: 0.0,
        mesh_asset: mesh,
        mesh_scale: [1.0, 1.0, 1.0],
    };

    let mut ambiguous = ModelDef::new("model/test");
    ambiguous.anchor = Some("Handle".to_owned());
    ambiguous.parts = vec![
        part("Handle", ModelShape::Box, None),
        part("Handle", ModelShape::Box, None),
    ];
    assert!(ambiguous.validate().is_err());

    let mut missing = ModelDef::new("model/test");
    missing.parts = vec![part("Blade", ModelShape::Mesh, None)];
    assert!(missing.validate().is_err());

    let mut wrong = ModelDef::new("model/test");
    wrong.parts = vec![part("Blade", ModelShape::Box, Some(1))];
    assert!(wrong.validate().is_err());

    let mut transparent = ModelDef::new("model/test");
    let mut invalid_part = part("Handle", ModelShape::Box, None);
    invalid_part.transparency = 1.5;
    transparent.parts = vec![invalid_part];
    assert!(transparent.validate().is_err());
}

#[test]
fn model_registry_entry_requires_a_definition() {
    let mut entry = RegistryEntry::class("model/test");
    entry.kind = RegistryKind::Model;
    let document = LibraryDocument {
        capabilities: Vec::new(),
        entries: vec![entry],
    };
    let json = serde_json::to_string(&document).expect("document serializes");
    assert!(FrameworkRegistry::from_json(&json).is_err());
}

//! Command-line parsing for the play-classic harness.
//!
//! This is harness configuration only: it gathers generic render/import flags
//! and optional library-runtime options. It never interprets class or item
//! semantics.

use prim_render::TextureSampling;
use std::ffi::OsString;
use std::path::PathBuf;

#[cfg(feature = "library-runtime")]
use crate::library_runtime::LibraryRuntimeOptions;
#[cfg(feature = "library-runtime")]
use prim_library::{Capability, LibraryId};
#[cfg(feature = "library-runtime")]
use std::collections::BTreeSet;

#[cfg(feature = "library-runtime")]
const USAGE: &str = "Usage: play-classic <map.rbxl-or-rbxlx> [--asset-root directory ...] [--animate-joints N] [--effects] [--no-legacy-rig] [--shadows|--no-shadows] [--texture-sampling default|mipmap] [--library-json path --library-class id [--library-inventory id] [--library-text-channel id] --library-capability id ... --library-profile id ...]";

#[cfg(not(feature = "library-runtime"))]
const USAGE: &str = "Usage: play-classic <map.rbxl-or-rbxlx> [--asset-root directory ...] [--animate-joints N] [--effects] [--no-legacy-rig] [--shadows|--no-shadows] [--texture-sampling default|mipmap]";

pub(crate) struct HarnessArgs {
    /// Explicit `--asset-root` values. Automatic discovery stays in `main`
    /// so its relative-to-map behavior remains unchanged.
    pub(crate) asset_roots: Vec<PathBuf>,
    pub(crate) animate_joints: usize,
    pub(crate) show_effects: bool,
    pub(crate) legacy_rig: bool,
    pub(crate) shadow_override: Option<bool>,
    pub(crate) texture_sampling: Option<TextureSampling>,
    #[cfg(feature = "library-runtime")]
    pub(crate) library: Option<LibraryRuntimeOptions>,
}

fn path_from(args: &[OsString]) -> Result<PathBuf, String> {
    args.first()
        .filter(|arg| !arg.to_string_lossy().starts_with("--"))
        .cloned()
        .map(PathBuf::from)
        .ok_or_else(|| USAGE.to_owned())
}

/// Read only the map path. `main` logs GL state between this and flag parsing,
/// so keeping the two steps separate preserves the original startup order.
pub(crate) fn parse_path() -> Result<(Vec<OsString>, PathBuf), String> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let path = path_from(&args)?;
    Ok((args, path))
}

pub(crate) fn parse_flags(args: &[OsString]) -> Result<HarnessArgs, String> {
    let mut asset_roots = Vec::new();
    let mut animate_joints = 0usize;
    let mut show_effects = false;
    let mut legacy_rig = true;
    let mut shadow_override = None;
    let mut texture_sampling = None;
    #[cfg(feature = "library-runtime")]
    let mut library_json: Option<PathBuf> = None;
    #[cfg(feature = "library-runtime")]
    let mut library_class: Option<LibraryId> = None;
    #[cfg(feature = "library-runtime")]
    let mut library_inventory: Option<LibraryId> = None;
    #[cfg(feature = "library-runtime")]
    let mut library_text_channel: Option<LibraryId> = None;
    #[cfg(feature = "library-runtime")]
    let mut library_capabilities = BTreeSet::new();
    #[cfg(feature = "library-runtime")]
    let mut library_profiles = Vec::new();

    let mut arg_index = 1;
    while arg_index < args.len() {
        if args[arg_index] == "--asset-root" {
            let Some(root) = args.get(arg_index + 1) else {
                return Err("--asset-root requires a directory".to_owned());
            };
            asset_roots.push(PathBuf::from(root));
            arg_index += 2;
            continue;
        }
        if args[arg_index] == "--animate-joints" {
            let Some(value) = args.get(arg_index + 1).and_then(|value| value.to_str()) else {
                return Err("--animate-joints requires a non-negative integer".to_owned());
            };
            let Ok(count) = value.parse::<usize>() else {
                return Err("--animate-joints requires a non-negative integer".to_owned());
            };
            animate_joints = count;
            arg_index += 2;
            continue;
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
        if args[arg_index] == "--shadows" {
            shadow_override = Some(true);
            arg_index += 1;
            continue;
        }
        if args[arg_index] == "--no-shadows" {
            shadow_override = Some(false);
            arg_index += 1;
            continue;
        }
        if args[arg_index] == "--texture-sampling" {
            let Some(value) = args.get(arg_index + 1).and_then(|value| value.to_str()) else {
                return Err("--texture-sampling requires default or mipmap".to_owned());
            };
            texture_sampling = match value {
                "default" => None,
                "mipmap" => Some(TextureSampling::mipmapped_linear()),
                _ => return Err(format!("--texture-sampling requires default or mipmap, got {value}")),
            };
            arg_index += 2;
            continue;
        }

        #[cfg(feature = "library-runtime")]
        if args[arg_index] == "--library-json" {
            let Some(value) = args.get(arg_index + 1) else {
                return Err("--library-json requires a library document path".to_owned());
            };
            library_json = Some(PathBuf::from(value));
            arg_index += 2;
            continue;
        }
        #[cfg(feature = "library-runtime")]
        if args[arg_index] == "--library-class" {
            let Some(value) = args.get(arg_index + 1).and_then(|value| value.to_str()) else {
                return Err("--library-class requires a library class ID".to_owned());
            };
            library_class = Some(LibraryId::new(value));
            arg_index += 2;
            continue;
        }
        #[cfg(feature = "library-runtime")]
        if args[arg_index] == "--library-inventory" {
            let Some(value) = args.get(arg_index + 1).and_then(|value| value.to_str()) else {
                return Err("--library-inventory requires an inventory ID".to_owned());
            };
            library_inventory = Some(LibraryId::new(value));
            arg_index += 2;
            continue;
        }
        #[cfg(feature = "library-runtime")]
        if args[arg_index] == "--library-text-channel" {
            let Some(value) = args.get(arg_index + 1).and_then(|value| value.to_str()) else {
                return Err("--library-text-channel requires a text channel ID".to_owned());
            };
            library_text_channel = Some(LibraryId::new(value));
            arg_index += 2;
            continue;
        }
        #[cfg(feature = "library-runtime")]
        if args[arg_index] == "--library-capability" {
            let Some(value) = args.get(arg_index + 1).and_then(|value| value.to_str()) else {
                return Err("--library-capability requires a capability ID".to_owned());
            };
            library_capabilities.insert(Capability::new(value));
            arg_index += 2;
            continue;
        }
        #[cfg(feature = "library-runtime")]
        if args[arg_index] == "--library-profile" {
            let Some(value) = args.get(arg_index + 1).and_then(|value| value.to_str()) else {
                return Err("--library-profile requires a config profile ID".to_owned());
            };
            library_profiles.push(LibraryId::new(value));
            arg_index += 2;
            continue;
        }

        return Err(format!(
            "Unknown argument: {}",
            args[arg_index].to_string_lossy()
        ));
    }

    #[cfg(feature = "library-runtime")]
    if library_json.is_some() != library_class.is_some() {
        return Err("--library-json and --library-class must be supplied together".to_owned());
    }
    #[cfg(feature = "library-runtime")]
    if library_inventory.is_some() && library_json.is_none() {
        return Err("--library-inventory requires --library-json and --library-class".to_owned());
    }
    #[cfg(feature = "library-runtime")]
    if library_text_channel.is_some() && library_json.is_none() {
        return Err("--library-text-channel requires --library-json and --library-class".to_owned());
    }

    #[cfg(feature = "library-runtime")]
    let library = match (library_json, library_class) {
        (Some(document), Some(class)) => Some(LibraryRuntimeOptions {
            document,
            class,
            inventory: library_inventory,
            text_channel: library_text_channel,
            capabilities: library_capabilities,
            profiles: library_profiles,
        }),
        _ => None,
    };

    Ok(HarnessArgs {
        asset_roots,
        animate_joints,
        show_effects,
        legacy_rig,
        shadow_override,
        texture_sampling,
        #[cfg(feature = "library-runtime")]
        library,
    })
}

#[cfg(test)]
#[allow(dead_code)]
fn parse_from(args: &[OsString]) -> Result<HarnessArgs, String> {
    path_from(args)?;
    parse_flags(args)
}

#[cfg(test)]
mod tests {
    use super::parse_from;
    use std::ffi::OsString;

    fn args(values: &[&str]) -> Vec<OsString> {
        values.iter().map(OsString::from).collect()
    }

    #[test]
    fn parse_requires_a_map_path() {
        assert_eq!(parse_from(&args(&[])).err().unwrap(), super::USAGE);
    }

    #[test]
    fn parse_reads_generic_harness_flags() {
        let parsed = parse_from(&args(&[
            "map.rbxlx",
            "--asset-root",
            "assets",
            "--animate-joints",
            "3",
            "--effects",
            "--no-legacy-rig",
            "--no-shadows",
            "--texture-sampling",
            "mipmap",
        ]))
        .unwrap();
        assert_eq!(parsed.asset_roots, vec![std::path::PathBuf::from("assets")]);
        assert_eq!(parsed.animate_joints, 3);
        assert!(parsed.show_effects);
        assert!(!parsed.legacy_rig);
        assert_eq!(parsed.shadow_override, Some(false));
        assert!(parsed.texture_sampling.is_some());
    }

    #[test]
    fn parse_rejects_unknown_flags() {
        let error = parse_from(&args(&["map.rbxlx", "--unknown"]))
            .err()
            .unwrap();
        assert_eq!(error, "Unknown argument: --unknown");
    }

    #[cfg(feature = "library-runtime")]
    #[test]
    fn parse_requires_library_document_and_class_together() {
        let error = parse_from(&args(&["map.rbxlx", "--library-class", "class/example"]))
            .err()
            .unwrap();
        assert_eq!(
            error,
            "--library-json and --library-class must be supplied together"
        );
    }
}

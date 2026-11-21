//! Self-describing assets and portable project packages.
//!
//! A project is a ZIP archive with a human-readable `manifest.json` at its
//! root. The manifest identifies files by stable IDs and open media types and
//! capabilities. The engine can therefore select readers and viewers from the
//! data an asset actually contains, without requiring a closed class list.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::io::{Read, Seek, Write};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

pub const MANIFEST_PATH: &str = "manifest.json";
pub const PROJECT_FORMAT_VERSION: u32 = 1;
const MAX_MANIFEST_BYTES: u64 = 4 * 1024 * 1024;
const MAX_IN_MEMORY_ENTRY_BYTES: u64 = 512 * 1024 * 1024;

/// Project-level metadata and the inventory of files in the package.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ProjectManifest {
    pub format_version: u32,
    pub project_id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_scene: Option<String>,
    #[serde(default)]
    pub entries: Vec<AssetEntry>,
    /// Unknown fields are retained so older tools can round-trip newer data.
    #[serde(default, flatten)]
    pub extensions: BTreeMap<String, Value>,
}

/// A file in a project, described by what it contains rather than a required
/// engine class. Capability names and media types are intentionally extensible.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AssetEntry {
    pub id: String,
    pub path: String,
    pub media_type: String,
    pub size_bytes: u64,
    #[serde(default)]
    pub capabilities: BTreeSet<String>,
    #[serde(default)]
    pub dependencies: Vec<String>,
    #[serde(default)]
    pub metadata: BTreeMap<String, Value>,
    /// Preserve asset-specific fields that this version does not understand.
    #[serde(default, flatten)]
    pub extensions: BTreeMap<String, Value>,
}

impl ProjectManifest {
    pub fn new(project_id: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            format_version: PROJECT_FORMAT_VERSION,
            project_id: project_id.into(),
            name: name.into(),
            default_scene: None,
            entries: Vec::new(),
            extensions: BTreeMap::new(),
        }
    }

    /// Check structural invariants before opening or writing a package.
    pub fn validate(&self) -> Result<(), AssetError> {
        if self.format_version != PROJECT_FORMAT_VERSION {
            return Err(AssetError::UnsupportedFormatVersion(self.format_version));
        }
        if self.project_id.trim().is_empty() || self.name.trim().is_empty() {
            return Err(AssetError::InvalidManifest(
                "projectId and name must be non-empty".into(),
            ));
        }

        let mut ids = BTreeSet::new();
        let mut paths = BTreeSet::new();
        for entry in &self.entries {
            if entry.id.trim().is_empty() || entry.media_type.trim().is_empty() {
                return Err(AssetError::InvalidManifest(
                    "entry id and mediaType must be non-empty".into(),
                ));
            }
            validate_package_path(&entry.path)?;
            if entry.path == MANIFEST_PATH {
                return Err(AssetError::InvalidManifest(
                    "manifest.json is reserved for the project manifest".into(),
                ));
            }
            if !ids.insert(entry.id.as_str()) {
                return Err(AssetError::DuplicateEntryId(entry.id.clone()));
            }
            if !paths.insert(entry.path.as_str()) {
                return Err(AssetError::DuplicateEntryPath(entry.path.clone()));
            }
        }

        for entry in &self.entries {
            for dependency in &entry.dependencies {
                if !ids.contains(dependency.as_str()) {
                    return Err(AssetError::UnknownDependency {
                        entry: entry.id.clone(),
                        dependency: dependency.clone(),
                    });
                }
            }
        }

        if let Some(scene_id) = &self.default_scene {
            match self.entry(scene_id) {
                None => return Err(AssetError::UnknownDefaultScene(scene_id.clone())),
                Some(entry) if !entry.capabilities.contains("scene") => {
                    return Err(AssetError::DefaultSceneCapabilityMissing(scene_id.clone()));
                }
                Some(_) => {}
            }
        }
        Ok(())
    }

    pub fn entry(&self, id: &str) -> Option<&AssetEntry> {
        self.entries.iter().find(|entry| entry.id == id)
    }
}

/// A validated package archive. Files remain in the ZIP until requested.
pub struct ProjectPackage<R: Read + Seek> {
    archive: ZipArchive<R>,
    manifest: ProjectManifest,
}

impl<R: Read + Seek> ProjectPackage<R> {
    pub fn open(reader: R) -> Result<Self, AssetError> {
        let mut archive = ZipArchive::new(reader)?;
        let manifest_bytes = {
            let mut file = archive
                .by_name(MANIFEST_PATH)
                .map_err(|_| AssetError::MissingManifest)?;
            if file.size() > MAX_MANIFEST_BYTES {
                return Err(AssetError::ManifestTooLarge(file.size()));
            }
            let mut bytes = Vec::with_capacity(file.size() as usize);
            file.read_to_end(&mut bytes)?;
            bytes
        };

        let manifest: ProjectManifest = serde_json::from_slice(&manifest_bytes)?;
        manifest.validate()?;

        // Require every declared file to exist. Unlisted archive entries are
        // allowed for forward-compatible tools and ancillary package data.
        for entry in &manifest.entries {
            let file = archive
                .by_name(&entry.path)
                .map_err(|_| AssetError::MissingEntry(entry.path.clone()))?;
            if file.size() != entry.size_bytes {
                return Err(AssetError::SizeMismatch {
                    path: entry.path.clone(),
                    expected: entry.size_bytes,
                    actual: file.size(),
                });
            }
        }

        Ok(Self { archive, manifest })
    }

    pub fn manifest(&self) -> &ProjectManifest {
        &self.manifest
    }

    pub fn read_entry(&mut self, id: &str) -> Result<Vec<u8>, AssetError> {
        let entry = self
            .manifest
            .entry(id)
            .ok_or_else(|| AssetError::UnknownEntryId(id.to_owned()))?;
        if entry.size_bytes > MAX_IN_MEMORY_ENTRY_BYTES {
            return Err(AssetError::EntryTooLarge(entry.size_bytes));
        }
        let path = entry.path.clone();
        let expected_size = entry.size_bytes;
        let file = self
            .archive
            .by_name(&path)
            .map_err(|_| AssetError::MissingEntry(path.clone()))?;
        let mut bytes = Vec::with_capacity(
            usize::try_from(expected_size).map_err(|_| AssetError::EntryTooLarge(expected_size))?,
        );
        file.take(expected_size.saturating_add(1)).read_to_end(&mut bytes)?;
        if bytes.len() as u64 != expected_size {
            return Err(AssetError::SizeMismatch {
                path,
                expected: expected_size,
                actual: bytes.len() as u64,
            });
        }
        Ok(bytes)
    }

    /// Stream an entry to a sink without allocating its full size in memory.
    pub fn copy_entry_to<W: Write>(&mut self, id: &str, mut output: W) -> Result<u64, AssetError> {
        let entry = self
            .manifest
            .entry(id)
            .ok_or_else(|| AssetError::UnknownEntryId(id.to_owned()))?;
        let path = entry.path.clone();
        let expected_size = entry.size_bytes;
        let file = self
            .archive
            .by_name(&path)
            .map_err(|_| AssetError::MissingEntry(path.clone()))?;
        let actual = std::io::copy(&mut file.take(expected_size.saturating_add(1)), &mut output)?;
        if actual != expected_size {
            return Err(AssetError::SizeMismatch {
                path,
                expected: expected_size,
                actual,
            });
        }
        Ok(actual)
    }
}

/// Bytes supplied when creating a project package.
#[derive(Clone, Debug)]
pub struct PackageFile {
    pub path: String,
    pub bytes: Vec<u8>,
}

/// Write a manifest and its declared files as a portable ZIP package.
///
/// The manifest must describe exactly the supplied files. Compression uses
/// ZIP's stored mode because many asset formats are already compressed.
pub fn write_project<W: Write + Seek>(
    writer: W,
    manifest: &ProjectManifest,
    files: &[PackageFile],
) -> Result<W, AssetError> {
    manifest.validate()?;

    let mut supplied = BTreeMap::new();
    for file in files {
        validate_package_path(&file.path)?;
        if file.path == MANIFEST_PATH {
            return Err(AssetError::InvalidManifest(
                "manifest.json is written from ProjectManifest".into(),
            ));
        }
        if supplied.insert(file.path.as_str(), file.bytes.len() as u64).is_some() {
            return Err(AssetError::DuplicateEntryPath(file.path.clone()));
        }
    }

    if supplied.len() != manifest.entries.len() {
        return Err(AssetError::PackageFileSetMismatch);
    }
    for entry in &manifest.entries {
        match supplied.get(entry.path.as_str()) {
            Some(size) if *size == entry.size_bytes => {}
            Some(size) => {
                return Err(AssetError::SizeMismatch {
                    path: entry.path.clone(),
                    expected: entry.size_bytes,
                    actual: *size,
                });
            }
            None => return Err(AssetError::MissingEntry(entry.path.clone())),
        }
    }

    let mut archive = ZipWriter::new(writer);
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    archive.start_file(MANIFEST_PATH, options)?;
    archive.write_all(&serde_json::to_vec_pretty(manifest)?)?;
    for file in files {
        archive.start_file(&file.path, options)?;
        archive.write_all(&file.bytes)?;
    }
    Ok(archive.finish()?)
}

fn validate_package_path(path: &str) -> Result<(), AssetError> {
    if path.is_empty() || path.contains('\\') || path.starts_with('/') {
        return Err(AssetError::InvalidPackagePath(path.to_owned()));
    }
    let mut components = path.split('/');
    let first = components.next().unwrap_or_default();
    if first.is_empty() || first.contains(':') {
        return Err(AssetError::InvalidPackagePath(path.to_owned()));
    }
    if std::iter::once(first)
        .chain(components)
        .any(|part| part.is_empty() || part == "." || part == "..")
    {
        return Err(AssetError::InvalidPackagePath(path.to_owned()));
    }
    Ok(())
}

#[derive(Debug)]
pub enum AssetError {
    Io(std::io::Error),
    Json(serde_json::Error),
    Zip(zip::result::ZipError),
    MissingManifest,
    ManifestTooLarge(u64),
    UnsupportedFormatVersion(u32),
    InvalidManifest(String),
    InvalidPackagePath(String),
    DuplicateEntryId(String),
    DuplicateEntryPath(String),
    UnknownDependency { entry: String, dependency: String },
    UnknownDefaultScene(String),
    DefaultSceneCapabilityMissing(String),
    UnknownEntryId(String),
    MissingEntry(String),
    EntryTooLarge(u64),
    SizeMismatch { path: String, expected: u64, actual: u64 },
    PackageFileSetMismatch,
}

impl fmt::Display for AssetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(f, "package I/O error: {error}"),
            Self::Json(error) => write!(f, "invalid project manifest: {error}"),
            Self::Zip(error) => write!(f, "invalid project ZIP: {error}"),
            Self::MissingManifest => write!(f, "project package has no {MANIFEST_PATH}"),
            Self::ManifestTooLarge(size) => write!(f, "manifest is too large ({size} bytes)"),
            Self::UnsupportedFormatVersion(version) => {
                write!(f, "unsupported project format version {version}")
            }
            Self::InvalidManifest(message) => write!(f, "invalid project manifest: {message}"),
            Self::InvalidPackagePath(path) => write!(f, "unsafe package path: {path}"),
            Self::DuplicateEntryId(id) => write!(f, "duplicate entry id: {id}"),
            Self::DuplicateEntryPath(path) => write!(f, "duplicate package path: {path}"),
            Self::UnknownDependency { entry, dependency } => {
                write!(f, "entry {entry} depends on unknown entry {dependency}")
            }
            Self::UnknownDefaultScene(id) => write!(f, "unknown default scene entry: {id}"),
            Self::DefaultSceneCapabilityMissing(id) => {
                write!(f, "default scene entry {id} does not declare the scene capability")
            }
            Self::UnknownEntryId(id) => write!(f, "unknown asset entry id: {id}"),
            Self::MissingEntry(path) => write!(f, "package is missing declared file: {path}"),
            Self::EntryTooLarge(size) => write!(f, "entry is too large to read on this platform: {size}"),
            Self::SizeMismatch { path, expected, actual } => write!(
                f,
                "size mismatch for {path}: manifest says {expected} bytes, package has {actual}"
            ),
            Self::PackageFileSetMismatch => {
                write!(f, "supplied package files do not match the manifest")
            }
        }
    }
}

impl std::error::Error for AssetError {}

impl From<std::io::Error> for AssetError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<serde_json::Error> for AssetError {
    fn from(error: serde_json::Error) -> Self {
        Self::Json(error)
    }
}

impl From<zip::result::ZipError> for AssetError {
    fn from(error: zip::result::ZipError) -> Self {
        Self::Zip(error)
    }
}

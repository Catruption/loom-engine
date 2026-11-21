//! Capability-based viewer discovery.
//!
//! A small viewer should choose inspectors from an asset's declared media
//! type and capabilities. It should not need to know whether the source was a
//! Tool, Vehicle, Part, or any other engine class.

use prim_asset::AssetEntry;
use std::cmp::Reverse;
use std::collections::BTreeSet;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ViewerDescriptor {
    /// Stable plugin identifier, such as `prim.mesh-preview`.
    pub id: String,
    pub label: String,
    /// Exact media types, top-level wildcards (`model/*`), or `*/*`. An empty
    /// list accepts any media type and is useful for a generic inspector.
    pub media_types: Vec<String>,
    /// All listed capabilities must be present for the viewer to apply.
    pub required_capabilities: BTreeSet<String>,
    /// Higher-priority viewers are offered first.
    pub priority: i32,
}

impl ViewerDescriptor {
    pub fn new(id: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            media_types: Vec::new(),
            required_capabilities: BTreeSet::new(),
            priority: 0,
        }
    }

    pub fn for_media_type(mut self, media_type: impl Into<String>) -> Self {
        self.media_types.push(media_type.into());
        self
    }

    pub fn requiring(mut self, capability: impl Into<String>) -> Self {
        self.required_capabilities.insert(capability.into());
        self
    }

    pub fn with_priority(mut self, priority: i32) -> Self {
        self.priority = priority;
        self
    }

    pub fn supports(&self, entry: &AssetEntry) -> bool {
        let media_match = self.media_types.is_empty()
            || self
                .media_types
                .iter()
                .any(|pattern| media_type_matches(pattern, &entry.media_type));
        let capabilities_match = self
            .required_capabilities
            .iter()
            .all(|capability| entry.capabilities.contains(capability));
        media_match && capabilities_match
    }
}

#[derive(Clone, Debug, Default)]
pub struct ViewerRegistry {
    viewers: Vec<ViewerDescriptor>,
}

impl ViewerRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Register a viewer once by stable ID.
    pub fn register(&mut self, viewer: ViewerDescriptor) -> Result<(), ViewerRegistryError> {
        if viewer.id.trim().is_empty() {
            return Err(ViewerRegistryError::EmptyId);
        }
        if self.viewers.iter().any(|existing| existing.id == viewer.id) {
            return Err(ViewerRegistryError::DuplicateId(viewer.id));
        }
        self.viewers.push(viewer);
        Ok(())
    }

    /// Return compatible viewers by descending priority.
    pub fn for_entry(&self, entry: &AssetEntry) -> Vec<&ViewerDescriptor> {
        let mut matches: Vec<_> = self
            .viewers
            .iter()
            .filter(|viewer| viewer.supports(entry))
            .collect();
        matches.sort_by_key(|viewer| Reverse(viewer.priority));
        matches
    }

    pub fn iter(&self) -> impl Iterator<Item = &ViewerDescriptor> {
        self.viewers.iter()
    }
}

/// A starter registry of general inspectors. Applications can add format
/// readers and specialized viewers without changing the asset schema.
pub fn default_registry() -> ViewerRegistry {
    ViewerRegistry {
        viewers: vec![
            ViewerDescriptor::new("prim.scene-inspector", "Scene")
                .requiring("scene")
                .with_priority(100),
            ViewerDescriptor::new("prim.mesh-inspector", "Mesh")
                .requiring("render.mesh")
                .with_priority(50),
            ViewerDescriptor::new("prim.animation-inspector", "Animation")
                .requiring("animation.tracks")
                .with_priority(60),
            ViewerDescriptor::new("prim.motion-inspector", "Motion")
                .requiring("motion.tracks")
                .with_priority(60),
            ViewerDescriptor::new("prim.data-inspector", "Data").with_priority(-100),
        ],
    }
}

fn media_type_matches(pattern: &str, media_type: &str) -> bool {
    if pattern == "*/*" || pattern == media_type {
        return true;
    }
    pattern.strip_suffix("/*").is_some_and(|prefix| {
        media_type.starts_with(prefix) && media_type[prefix.len()..].starts_with('/')
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ViewerRegistryError {
    EmptyId,
    DuplicateId(String),
}

impl std::fmt::Display for ViewerRegistryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptyId => write!(f, "viewer ID must be non-empty"),
            Self::DuplicateId(id) => write!(f, "viewer ID is already registered: {id}"),
        }
    }
}

impl std::error::Error for ViewerRegistryError {}

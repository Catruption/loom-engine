//! Generic renderable model definitions.
//!
//! A model is data: an ordered set of parts. Each part names a shape, a local
//! transform relative to the model origin, a size, a color, and optional
//! authored mesh identity. The library owns the immutable definition and the
//! capability-checked load; attaching a model to a slot, a hand, or a world
//! position is a consumer decision.
//!
//! Nothing here knows about tools, characters, Sabre, or a renderer. A part's
//! transform is relative to the model origin, so the consumer chooses where the
//! origin sits. Mesh parts carry the exact authored asset ID; whether those
//! bytes exist is a capability of the consumer's asset store, not a property of
//! the model.

use crate::error::{LibraryError, LibraryResult};
use crate::ids::{Capability, LibraryId};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// The primitive geometry a part requests.
///
/// `Mesh` means "use the authored mesh asset"; the other variants are shape
/// kinds an ordinary renderer can synthesize without external bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelShape {
    Box,
    Sphere,
    Cylinder,
    Wedge,
    Mesh,
}

impl ModelShape {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Box => "box",
            Self::Sphere => "sphere",
            Self::Cylinder => "cylinder",
            Self::Wedge => "wedge",
            Self::Mesh => "mesh",
        }
    }
}

fn unit_scale() -> [f32; 3] {
    [1.0, 1.0, 1.0]
}

/// One authored part of a model.
///
/// `name` is source provenance, not identity: legacy models legitimately
/// contain several parts named `Part`. Order in [`ModelDef::parts`] is the
/// identity. `rotation` is row-major because it is transcribed from an authored
/// CFrame.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ModelPartDef {
    pub name: String,
    pub shape: ModelShape,
    pub size: [f32; 3],
    /// Translation relative to the model origin.
    pub offset: [f32; 3],
    /// Row-major 3x3 rotation relative to the model origin.
    pub rotation: [f32; 9],
    pub color: [u8; 3],
    #[serde(default)]
    pub transparency: f32,
    #[serde(default)]
    pub reflectance: f32,
    /// Exact authored mesh asset ID, present only for [`ModelShape::Mesh`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mesh_asset: Option<u64>,
    /// Authored shape-scale multiplier. Zero on any axis means the source part
    /// has no visible geometry (for example an invisible range helper).
    #[serde(default = "unit_scale")]
    pub mesh_scale: [f32; 3],
}

impl ModelPartDef {
    fn validate(&self, model: &LibraryId, index: usize) -> LibraryResult<()> {
        let context = format!("model {model} part {index}");
        for (label, value) in [("size", self.size), ("mesh scale", self.mesh_scale)] {
            if value.iter().any(|component| !component.is_finite() || *component < 0.0) {
                return Err(LibraryError::InvalidDocument(format!(
                    "{context}: {label} must be finite and non-negative"
                )));
            }
        }
        if self.offset.iter().any(|component| !component.is_finite()) {
            return Err(LibraryError::InvalidDocument(format!(
                "{context}: offset must be finite"
            )));
        }
        if self.rotation.iter().any(|component| !component.is_finite()) {
            return Err(LibraryError::InvalidDocument(format!(
                "{context}: rotation must be finite"
            )));
        }
        if !self.transparency.is_finite() || !(0.0..=1.0).contains(&self.transparency) {
            return Err(LibraryError::InvalidDocument(format!(
                "{context}: transparency must be between 0 and 1"
            )));
        }
        if !self.reflectance.is_finite() || !(0.0..=1.0).contains(&self.reflectance) {
            return Err(LibraryError::InvalidDocument(format!(
                "{context}: reflectance must be between 0 and 1"
            )));
        }
        match (self.shape, self.mesh_asset) {
            (ModelShape::Mesh, None) => Err(LibraryError::InvalidDocument(format!(
                "{context}: mesh part requires an authored mesh asset id"
            ))),
            (shape, Some(_)) if shape != ModelShape::Mesh => {
                Err(LibraryError::InvalidDocument(format!(
                    "{context}: only mesh parts may carry a mesh asset id"
                )))
            }
            _ => Ok(()),
        }
    }

    /// True when the authored source scale collapses the part to nothing.
    pub fn is_invisible(&self) -> bool {
        self.mesh_scale.iter().any(|scale| *scale == 0.0)
    }
}

/// Immutable authored model geometry.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ModelDef {
    pub id: LibraryId,
    /// Part name that defines the model origin/attachment anchor. When absent,
    /// the model origin is the authored origin.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor: Option<String>,
    #[serde(default)]
    pub parts: Vec<ModelPartDef>,
}

impl ModelDef {
    pub fn new(id: impl Into<LibraryId>) -> Self {
        Self {
            id: id.into(),
            anchor: None,
            parts: Vec::new(),
        }
    }

    pub fn with_part(mut self, part: ModelPartDef) -> Self {
        self.parts.push(part);
        self
    }

    pub fn validate(&self) -> LibraryResult<()> {
        if let Some(anchor) = &self.anchor {
            let matches = self
                .parts
                .iter()
                .filter(|part| &part.name == anchor)
                .count();
            if matches == 0 {
                return Err(LibraryError::InvalidDocument(format!(
                    "model {} anchor `{anchor}` names no part",
                    self.id
                )));
            }
            if matches > 1 {
                return Err(LibraryError::InvalidDocument(format!(
                    "model {} anchor `{anchor}` is ambiguous",
                    self.id
                )));
            }
        }
        for (index, part) in self.parts.iter().enumerate() {
            part.validate(&self.id, index)?;
        }
        Ok(())
    }

    /// Exact authored mesh asset IDs referenced by this model.
    pub fn mesh_assets(&self) -> BTreeSet<u64> {
        self.parts
            .iter()
            .filter_map(|part| part.mesh_asset)
            .collect()
    }
}

/// A capability-checked, shared model load. Parts are a read-only view of the
/// authored definition; no runtime instance state lives here.
#[derive(Clone, Debug, PartialEq)]
pub struct LoadedModel {
    pub id: LibraryId,
    pub anchor: Option<String>,
    pub parts: Vec<ModelPartDef>,
    pub requirements: BTreeSet<Capability>,
}

impl LoadedModel {
    pub fn part(&self, name: &str) -> Option<&ModelPartDef> {
        self.parts.iter().find(|part| part.name == name)
    }

    /// Exact authored mesh asset IDs this load needs from an asset store.
    pub fn mesh_assets(&self) -> BTreeSet<u64> {
        self.parts
            .iter()
            .filter_map(|part| part.mesh_asset)
            .collect()
    }
}

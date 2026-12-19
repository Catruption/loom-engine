//! Library definitions, slots, and instance references.
//!
//! A prefab definition is authored at library root. Instances reference stable
//! IDs and carry sparse overrides; nothing here copies the referenced class or
//! model. Attachments are data, not ownership.

use crate::action::ActionRuntime;
use crate::config::ConfigMap;
use crate::error::{LibraryError, LibraryResult};
use crate::ids::LibraryId;
use crate::registry::LoadedClass;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PrefabDef {
    pub id: LibraryId,
    /// Stable class definition this instance references.
    pub class: LibraryId,
    #[serde(default)]
    pub config_defaults: ConfigMap,
    /// Slot ID -> stable definition ID attached to that slot.
    #[serde(default)]
    pub slots: BTreeMap<LibraryId, LibraryId>,
}

#[derive(Clone, Debug)]
pub struct LoadedPrefab {
    pub id: LibraryId,
    pub class: LibraryId,
    pub loaded: LoadedClass,
    pub attachments: BTreeMap<LibraryId, LibraryId>,
}

impl LoadedPrefab {
    pub fn attachment(&self, slot: &LibraryId) -> Option<&LibraryId> {
        self.attachments.get(slot)
    }

    pub fn action_runtime(&self) -> LibraryResult<ActionRuntime> {
        ActionRuntime::new(self.loaded.clone())
    }

    pub fn validate_attachment(&self, slot: &LibraryId, definition: &LibraryId) -> bool {
        self.attachments.get(slot) == Some(definition)
    }

    pub fn require_attachment(&self, slot: &LibraryId) -> LibraryResult<&LibraryId> {
        self.attachment(slot).ok_or_else(|| LibraryError::MissingReference {
            owner: self.id.clone(),
            key: crate::ids::ConfigPath::new(format!("slot/{slot}")),
            target: slot.clone(),
        })
    }
}

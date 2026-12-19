//! Immutable framework catalog and per-holder registry handles.

use crate::action::ActionDef;
use crate::config::{
    ConfigLayer, ConfigMap, ConfigValue, ResolvedConfig, CONFIG_INSTANCE_OVERRIDES,
};
use crate::effect::EffectDef;
use crate::error::{LibraryError, LibraryResult};
use crate::inventory::{
    resolve_inventory_config, InventoryDef, LoadedInventory, LoadedInventorySlot,
};
use crate::model::{LoadedModel, ModelDef};
use crate::prefab::{LoadedPrefab, PrefabDef};
use crate::ids::{Capability, ConfigPath, LibraryId};
use crate::state::{StateMachineDef, StateMachineInstance};
use crate::text::{resolve_text_config, LoadedTextChannel, TextChannelDef};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum RegistryKind {
    Class,
    Config,
    StateMachine,
    Action,
    Effect,
    Model,
    Slot,
    Prefab,
    Inventory,
    TextChannel,
}

impl RegistryKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Class => "class",
            Self::Config => "config",
            Self::StateMachine => "state machine",
            Self::Action => "action",
            Self::Effect => "effect",
            Self::Model => "model",
            Self::Slot => "slot",
            Self::Prefab => "prefab",
            Self::Inventory => "inventory",
            Self::TextChannel => "text channel",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RegistryDescriptor {
    pub id: LibraryId,
    pub kind: RegistryKind,
    #[serde(default)]
    pub provides: BTreeSet<Capability>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RegistryEntry {
    pub id: LibraryId,
    pub kind: RegistryKind,
    #[serde(default)]
    pub requirements: BTreeSet<Capability>,
    #[serde(default)]
    pub provides: BTreeSet<Capability>,
    #[serde(default)]
    pub config_defaults: ConfigMap,
    /// Stable references to other library entries: config, prefab, assets,
    /// state machines, effects, slots, palettes.
    #[serde(default)]
    pub references: BTreeMap<ConfigPath, LibraryId>,
    #[serde(default)]
    pub state_machine: Option<LibraryId>,
    #[serde(default)]
    pub effects: Vec<LibraryId>,
    #[serde(default)]
    pub actions: Vec<LibraryId>,
    #[serde(default)]
    state_machine_def: Option<StateMachineDef>,
    #[serde(default)]
    effect_def: Option<EffectDef>,
    #[serde(default)]
    action_def: Option<ActionDef>,
    #[serde(default)]
    prefab_def: Option<PrefabDef>,
    #[serde(default)]
    model_def: Option<ModelDef>,
    #[serde(default)]
    inventory_def: Option<InventoryDef>,
    #[serde(default)]
    text_channel_def: Option<TextChannelDef>,
}

impl RegistryEntry {
    pub fn class(id: impl Into<LibraryId>) -> Self {
        Self::new(id.into(), RegistryKind::Class)
    }

    pub fn config(id: impl Into<LibraryId>, values: ConfigMap) -> Self {
        let mut entry = Self::new(id, RegistryKind::Config);
        entry.config_defaults = values;
        entry
    }

    pub fn state_machine(id: impl Into<LibraryId>, def: StateMachineDef) -> Self {
        let mut entry = Self::new(id, RegistryKind::StateMachine);
        entry.state_machine_def = Some(def);
        entry
    }

    pub fn effect(id: impl Into<LibraryId>, def: EffectDef) -> Self {
        let mut entry = Self::new(id, RegistryKind::Effect);
        entry.effect_def = Some(def);
        entry
    }

    pub fn action(id: impl Into<LibraryId>, def: ActionDef) -> Self {
        let mut entry = Self::new(id, RegistryKind::Action);
        entry.action_def = Some(def);
        entry
    }

    pub fn prefab(id: impl Into<LibraryId>, def: PrefabDef) -> Self {
        let mut entry = Self::new(id, RegistryKind::Prefab);
        entry.prefab_def = Some(def);
        entry
    }

    pub fn model(id: impl Into<LibraryId>, def: ModelDef) -> Self {
        let mut entry = Self::new(id, RegistryKind::Model);
        entry.model_def = Some(def);
        entry
    }

    pub fn slot(id: impl Into<LibraryId>) -> Self {
        Self::new(id, RegistryKind::Slot)
    }

    pub fn inventory(id: impl Into<LibraryId>, def: InventoryDef) -> Self {
        let mut entry = Self::new(id.into(), RegistryKind::Inventory);
        entry.inventory_def = Some(def);
        entry
    }

    pub fn text_channel(id: impl Into<LibraryId>, def: TextChannelDef) -> Self {
        let mut entry = Self::new(id.into(), RegistryKind::TextChannel);
        entry.text_channel_def = Some(def);
        entry
    }

    fn new(id: impl Into<LibraryId>, kind: RegistryKind) -> Self {
        Self {
            id: id.into(),
            kind,
            requirements: BTreeSet::new(),
            provides: BTreeSet::new(),
            config_defaults: ConfigMap::new(),
            references: BTreeMap::new(),
            state_machine: None,
            effects: Vec::new(),
            actions: Vec::new(),
            state_machine_def: None,
            effect_def: None,
            action_def: None,
            prefab_def: None,
            model_def: None,
            inventory_def: None,
            text_channel_def: None,
        }
    }

    pub fn requires(mut self, capability: impl Into<Capability>) -> Self {
        self.requirements.insert(capability.into());
        self
    }

    pub fn provides(mut self, capability: impl Into<Capability>) -> Self {
        self.provides.insert(capability.into());
        self
    }

    pub fn reference(
        mut self,
        key: impl Into<ConfigPath>,
        target: impl Into<LibraryId>,
    ) -> Self {
        self.references.insert(key.into(), target.into());
        self
    }

    pub fn with_state_machine(mut self, id: impl Into<LibraryId>) -> Self {
        self.state_machine = Some(id.into());
        self
    }

    pub fn with_effect(mut self, id: impl Into<LibraryId>) -> Self {
        self.effects.push(id.into());
        self
    }

    pub fn with_action(mut self, id: impl Into<LibraryId>) -> Self {
        self.actions.push(id.into());
        self
    }

    /// Replace the entry's config defaults. Used by format lowering and by
    /// library authors building documents without struct-literal access.
    pub fn with_config_defaults(mut self, values: ConfigMap) -> Self {
        self.config_defaults = values;
        self
    }

    pub fn with_reference(
        mut self,
        key: impl Into<ConfigPath>,
        target: impl Into<LibraryId>,
    ) -> Self {
        self.references.insert(key.into(), target.into());
        self
    }

    pub fn with_state_machine_def(mut self, def: StateMachineDef) -> Self {
        self.state_machine_def = Some(def);
        self
    }

    pub fn with_effect_def(mut self, def: EffectDef) -> Self {
        self.effect_def = Some(def);
        self
    }

    pub fn with_action_def(mut self, def: ActionDef) -> Self {
        self.action_def = Some(def);
        self
    }

    pub fn with_prefab_def(mut self, def: PrefabDef) -> Self {
        self.prefab_def = Some(def);
        self
    }

    pub fn with_model_def(mut self, def: ModelDef) -> Self {
        self.model_def = Some(def);
        self
    }

    pub fn with_inventory_def(mut self, def: InventoryDef) -> Self {
        self.inventory_def = Some(def);
        self
    }

    pub fn with_text_channel_def(mut self, def: TextChannelDef) -> Self {
        self.text_channel_def = Some(def);
        self
    }

    fn descriptor(&self) -> RegistryDescriptor {
        RegistryDescriptor {
            id: self.id.clone(),
            kind: self.kind,
            provides: self.provides.clone(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LibraryDocument {
    #[serde(default)]
    pub capabilities: Vec<Capability>,
    pub entries: Vec<RegistryEntry>,
}

pub struct FrameworkRegistry {
    capabilities: BTreeSet<Capability>,
    entries: BTreeMap<LibraryId, Arc<RegistryEntry>>,
    descriptors: Vec<RegistryDescriptor>,
    state_machines: BTreeMap<LibraryId, Arc<StateMachineDef>>,
    effects: BTreeMap<LibraryId, Arc<EffectDef>>,
    actions: BTreeMap<LibraryId, Arc<ActionDef>>,
    prefabs: BTreeMap<LibraryId, Arc<PrefabDef>>,
    models: BTreeMap<LibraryId, Arc<ModelDef>>,
    inventories: BTreeMap<LibraryId, Arc<InventoryDef>>,
    text_channels: BTreeMap<LibraryId, Arc<TextChannelDef>>,
    build_errors: Vec<LibraryError>,
}

impl FrameworkRegistry {
    pub fn new(capabilities: impl IntoIterator<Item = Capability>) -> Self {
        Self {
            capabilities: capabilities.into_iter().collect(),
            entries: BTreeMap::new(),
            descriptors: Vec::new(),
            state_machines: BTreeMap::new(),
            effects: BTreeMap::new(),
            actions: BTreeMap::new(),
            prefabs: BTreeMap::new(),
            models: BTreeMap::new(),
            inventories: BTreeMap::new(),
            text_channels: BTreeMap::new(),
            build_errors: Vec::new(),
        }
    }

    /// Builder-style insertion. Validation errors are deferred to `finish`, so
    /// a whole catalog can be assembled before any of it becomes runtime data.
    pub fn with_entry(mut self, entry: RegistryEntry) -> Self {
        if let Err(error) = self.insert_entry(entry) {
            self.build_errors.push(error);
        }
        self
    }

    pub fn try_with_entry(mut self, entry: RegistryEntry) -> LibraryResult<Self> {
        self.insert_entry(entry)?;
        Ok(self)
    }

    /// Freeze the builder. There is deliberately no mutable registry API after
    /// this point; normal runtime only reads the catalog.
    pub fn finish(mut self) -> LibraryResult<Self> {
        if let Some(error) = self.build_errors.drain(..).next() {
            return Err(error);
        }
        Ok(self)
    }

    fn insert_entry(&mut self, entry: RegistryEntry) -> LibraryResult<()> {
        if self.entries.contains_key(&entry.id) {
            return Err(LibraryError::DuplicateEntry(entry.id));
        }

        let mut entry = entry;
        let state_machine_def = entry.state_machine_def.take().map(Arc::new);
        let effect_def = entry.effect_def.take().map(Arc::new);
        let action_def = entry.action_def.take().map(Arc::new);
        let prefab_def = entry.prefab_def.take().map(Arc::new);
        let model_def = entry.model_def.take().map(Arc::new);
        let inventory_def = entry.inventory_def.take().map(Arc::new);
        let text_channel_def = entry.text_channel_def.take().map(Arc::new);

        if entry.kind == RegistryKind::StateMachine && state_machine_def.is_none() {
            return Err(LibraryError::MissingDefinition {
                id: entry.id.clone(),
                expected: "state machine",
            });
        }
        if entry.kind == RegistryKind::Effect && effect_def.is_none() {
            return Err(LibraryError::MissingDefinition {
                id: entry.id.clone(),
                expected: "effect",
            });
        }
        if entry.kind == RegistryKind::Action && action_def.is_none() {
            return Err(LibraryError::MissingDefinition {
                id: entry.id.clone(),
                expected: "action",
            });
        }
        if entry.kind == RegistryKind::Prefab && prefab_def.is_none() {
            return Err(LibraryError::MissingDefinition {
                id: entry.id.clone(),
                expected: "prefab",
            });
        }
        if entry.kind == RegistryKind::Model && model_def.is_none() {
            return Err(LibraryError::MissingDefinition {
                id: entry.id.clone(),
                expected: "model",
            });
        }
        if entry.kind == RegistryKind::Inventory && inventory_def.is_none() {
            return Err(LibraryError::MissingDefinition {
                id: entry.id.clone(),
                expected: "inventory",
            });
        }
        if entry.kind == RegistryKind::TextChannel && text_channel_def.is_none() {
            return Err(LibraryError::MissingDefinition {
                id: entry.id.clone(),
                expected: "text channel",
            });
        }

        if let Some(def) = &state_machine_def {
            def.validate()?;
            self.state_machines.insert(entry.id.clone(), def.clone());
        }
        if let Some(def) = &effect_def {
            self.effects.insert(entry.id.clone(), def.clone());
        }
        if let Some(def) = &action_def {
            def.validate()?;
            self.actions.insert(entry.id.clone(), def.clone());
        }
        if let Some(def) = &prefab_def {
            self.prefabs.insert(entry.id.clone(), def.clone());
        }
        if let Some(def) = &model_def {
            def.validate()?;
            self.models.insert(entry.id.clone(), def.clone());
        }
        if let Some(def) = &inventory_def {
            def.validate()?;
            self.inventories.insert(entry.id.clone(), def.clone());
        }
        if let Some(def) = &text_channel_def {
            def.validate()?;
            self.text_channels.insert(entry.id.clone(), def.clone());
        }

        self.descriptors.push(entry.descriptor());
        self.entries.insert(entry.id.clone(), Arc::new(entry));
        Ok(())
    }

    pub fn entry(&self, id: &LibraryId) -> LibraryResult<&Arc<RegistryEntry>> {
        self.entries.get(id).ok_or_else(|| LibraryError::UnknownEntry(id.clone()))
    }

    pub fn descriptors(&self, kind: Option<RegistryKind>) -> Vec<RegistryDescriptor> {
        let mut descriptors: Vec<RegistryDescriptor> = self
            .descriptors
            .iter()
            .filter(|descriptor| kind.map_or(true, |wanted| descriptor.kind == wanted))
            .cloned()
            .collect();
        descriptors.sort_by(|a, b| a.id.cmp(&b.id));
        descriptors
    }

    pub fn capabilities(&self) -> &BTreeSet<Capability> {
        &self.capabilities
    }

    pub fn has_capability(&self, capability: &Capability) -> bool {
        self.capabilities.contains(capability)
    }

    pub fn state_machine_def(&self, id: &LibraryId) -> Option<&Arc<StateMachineDef>> {
        self.state_machines.get(id)
    }

    pub fn effect_def(&self, id: &LibraryId) -> Option<&Arc<EffectDef>> {
        self.effects.get(id)
    }

    pub fn effect_defs(&self) -> &BTreeMap<LibraryId, Arc<EffectDef>> {
        &self.effects
    }

    pub fn action_def(&self, id: &LibraryId) -> Option<&Arc<ActionDef>> {
        self.actions.get(id)
    }

    pub fn action_defs(&self) -> &BTreeMap<LibraryId, Arc<ActionDef>> {
        &self.actions
    }

    pub fn prefab_def(&self, id: &LibraryId) -> Option<&Arc<PrefabDef>> {
        self.prefabs.get(id)
    }

    pub fn model_def(&self, id: &LibraryId) -> Option<&Arc<ModelDef>> {
        self.models.get(id)
    }

    pub fn model_defs(&self) -> &BTreeMap<LibraryId, Arc<ModelDef>> {
        &self.models
    }

    pub fn inventory_def(&self, id: &LibraryId) -> Option<&Arc<InventoryDef>> {
        self.inventories.get(id)
    }

    pub fn text_channel_def(&self, id: &LibraryId) -> Option<&Arc<TextChannelDef>> {
        self.text_channels.get(id)
    }

    /// Resolve an inventory definition into a shared, capability-checked load.
    /// Item references are validated here, before any runtime instance exists.
    pub fn load_inventory(
        &self,
        id: &LibraryId,
        handle: &RegistryHandle,
    ) -> LibraryResult<LoadedInventory> {
        let entry = self.entry(id)?;
        if entry.kind != RegistryKind::Inventory {
            return Err(LibraryError::WrongKind {
                id: id.clone(),
                expected: RegistryKind::Inventory.as_str(),
                found: entry.kind.as_str(),
            });
        }
        let def = self.inventory_def(id).ok_or_else(|| LibraryError::MissingDefinition {
            id: id.clone(),
            expected: "inventory",
        })?;

        let mut requirements = entry.requirements.clone();
        check_requirements(id, &requirements, self, handle)?;
        for (key, target) in &entry.references {
            let target_entry = self.entry(target).map_err(|_| LibraryError::MissingReference {
                owner: id.clone(),
                key: key.clone(),
                target: target.clone(),
            })?;
            if target_entry.kind == RegistryKind::Config {
                continue;
            }
        }

        let config = resolve_inventory_config(
            id,
            &entry.config_defaults,
            &entry.references,
            &handle.profiles,
            handle,
            self,
        )?;

        let state_machine_id = entry.state_machine.clone().or_else(|| {
            entry
                .references
                .get(&ConfigPath::new("state_machine"))
                .cloned()
        });
        let state_machine_id = state_machine_id.ok_or_else(|| LibraryError::MissingStateMachine {
            class: id.clone(),
            machine: LibraryId::new("<none>"),
        })?;
        let state_machine_entry = self.entry(&state_machine_id)?;
        if state_machine_entry.kind != RegistryKind::StateMachine {
            return Err(LibraryError::WrongKind {
                id: state_machine_id.clone(),
                expected: RegistryKind::StateMachine.as_str(),
                found: state_machine_entry.kind.as_str(),
            });
        }
        let state_machine = self
            .state_machine_def(&state_machine_id)
            .cloned()
            .ok_or_else(|| LibraryError::MissingStateMachine {
                class: id.clone(),
                machine: state_machine_id.clone(),
            })?;

        let mut slots = BTreeMap::new();
        for (slot_id, slot) in &def.slots {
            let slot_entry = self.entry(slot_id)?;
            if slot_entry.kind != RegistryKind::Slot {
                return Err(LibraryError::WrongKind {
                    id: slot_id.clone(),
                    expected: RegistryKind::Slot.as_str(),
                    found: slot_entry.kind.as_str(),
                });
            }
            requirements.extend(slot_entry.provides.iter().cloned());

            let mut allowed = BTreeSet::new();
            for item in slot.allowed.iter().chain(slot.initial.iter()) {
                let item_entry = self.entry(item)?;
                if !item_entry.provides.contains(&slot.accepts) {
                    return Err(LibraryError::MissingCapability {
                        entry: item.clone(),
                        capability: slot.accepts.clone(),
                    });
                }
                allowed.insert(item.clone());
            }
            if let Some(state) = &slot.initial_state {
                if !state_machine.states.contains_key(state) {
                    return Err(LibraryError::UnknownState {
                        machine: state_machine_id.clone(),
                        state: state.clone(),
                    });
                }
            }
            slots.insert(
                slot_id.clone(),
                LoadedInventorySlot {
                    id: slot_id.clone(),
                    accepts: slot.accepts.clone(),
                    initial: slot.initial.clone(),
                    initial_state: slot.initial_state.clone(),
                    allowed,
                    definition: Arc::new(slot.clone()),
                },
            );
        }

        check_requirements(id, &requirements, self, handle)?;
        Ok(LoadedInventory {
            id: id.clone(),
            config,
            state_machine_id,
            state_machine,
            slots,
            references: entry.references.clone(),
            requirements,
        })
    }

    /// Resolve a text channel into a shared, capability-checked load. Command
    /// names and retention limits are validated before any runtime exists.
    pub fn load_text_channel(
        &self,
        id: &LibraryId,
        handle: &RegistryHandle,
    ) -> LibraryResult<LoadedTextChannel> {
        let entry = self.entry(id)?;
        if entry.kind != RegistryKind::TextChannel {
            return Err(LibraryError::WrongKind {
                id: id.clone(),
                expected: RegistryKind::TextChannel.as_str(),
                found: entry.kind.as_str(),
            });
        }
        let def = self
            .text_channel_def(id)
            .cloned()
            .ok_or_else(|| LibraryError::MissingDefinition {
                id: id.clone(),
                expected: "text channel",
            })?;

        let requirements = entry.requirements.clone();
        check_requirements(id, &requirements, self, handle)?;
        for (key, target) in &entry.references {
            let target_entry = self.entry(target).map_err(|_| LibraryError::MissingReference {
                owner: id.clone(),
                key: key.clone(),
                target: target.clone(),
            })?;
            if target_entry.kind == RegistryKind::Config {
                continue;
            }
        }

        let config = resolve_text_config(
            id,
            &entry.config_defaults,
            &entry.references,
            &handle.profiles,
            handle,
            self,
        )?;
        LoadedTextChannel::from_parts(id.clone(), config, def, requirements)
    }

    /// Resolve a model into a shared, capability-checked load. Part geometry
    /// and authored mesh IDs are validated when the catalog is built, before
    /// any consumer can reference them.
    pub fn load_model(
        &self,
        id: &LibraryId,
        handle: &RegistryHandle,
    ) -> LibraryResult<LoadedModel> {
        let entry = self.entry(id)?;
        if entry.kind != RegistryKind::Model {
            return Err(LibraryError::WrongKind {
                id: id.clone(),
                expected: RegistryKind::Model.as_str(),
                found: entry.kind.as_str(),
            });
        }
        let def = self.model_def(id).ok_or_else(|| LibraryError::MissingDefinition {
            id: id.clone(),
            expected: "model",
        })?;
        let requirements = entry.requirements.clone();
        check_requirements(id, &requirements, self, handle)?;
        Ok(LoadedModel {
            id: id.clone(),
            anchor: def.anchor.clone(),
            parts: def.parts.clone(),
            requirements,
        })
    }

    /// Resolve an instance reference into a loaded class plus its authored
    /// slot attachments. The class definition is shared, never copied.
    pub fn load_prefab(
        &self,
        id: &LibraryId,
        handle: &RegistryHandle,
    ) -> LibraryResult<LoadedPrefab> {
        let entry = self.entry(id)?;
        if entry.kind != RegistryKind::Prefab {
            return Err(LibraryError::WrongKind {
                id: id.clone(),
                expected: RegistryKind::Prefab.as_str(),
                found: entry.kind.as_str(),
            });
        }
        let def = self.prefab_def(id).ok_or_else(|| LibraryError::MissingDefinition {
            id: id.clone(),
            expected: "prefab",
        })?;

        let class_entry = self.entry(&def.class)?;
        if class_entry.kind != RegistryKind::Class {
            return Err(LibraryError::WrongKind {
                id: def.class.clone(),
                expected: RegistryKind::Class.as_str(),
                found: class_entry.kind.as_str(),
            });
        }

        let mut attachments = BTreeMap::new();
        for (slot, target) in &def.slots {
            let slot_entry = self.entry(slot)?;
            if slot_entry.kind != RegistryKind::Slot {
                return Err(LibraryError::WrongKind {
                    id: slot.clone(),
                    expected: RegistryKind::Slot.as_str(),
                    found: slot_entry.kind.as_str(),
                });
            }
            self.entry(target)?;
            attachments.insert(slot.clone(), target.clone());
        }

        let class_handle = handle
            .clone()
            .select_class(def.class.clone())
            .with_layer(id.clone(), def.config_defaults.clone());
        let loaded = class_handle.load(self)?;
        Ok(LoadedPrefab {
            id: id.clone(),
            class: def.class.clone(),
            loaded,
            attachments,
        })
    }

    pub fn from_json(json: &str) -> LibraryResult<Self> {
        let document: LibraryDocument = serde_json::from_str(json)
            .map_err(|error| LibraryError::InvalidDocument(error.to_string()))?;
        let mut registry = Self::new(document.capabilities);
        for entry in document.entries {
            registry = registry.with_entry(entry);
        }
        registry.finish()
    }
}

#[derive(Clone, Debug, Default)]
pub struct RegistryHandle {
    selected_class: Option<LibraryId>,
    profiles: Vec<LibraryId>,
    overrides: ConfigMap,
    extra_layers: Vec<ConfigLayer>,
    /// Explicit per-holder capability grants. `None` is an unrestricted
    /// authoring/tooling handle; engine callers should always set this.
    capabilities: Option<BTreeSet<Capability>>,
}

impl RegistryHandle {
    pub fn new() -> Self {
        Self::default()
    }

    /// A handle that grants nothing until capabilities are explicitly given.
    /// Runtime owners should start here; `new()` is for unrestricted authoring
    /// and parity tooling.
    pub fn restricted() -> Self {
        Self {
            capabilities: Some(BTreeSet::new()),
            ..Self::default()
        }
    }

    /// Restrict this handle to an explicit capability set. A class cannot be
    /// loaded through the handle unless every requirement is granted here and
    /// declared by the registry.
    pub fn with_capabilities(
        mut self,
        capabilities: impl IntoIterator<Item = Capability>,
    ) -> Self {
        self.capabilities = Some(capabilities.into_iter().collect());
        self
    }

    pub fn grant_capability(mut self, capability: impl Into<Capability>) -> Self {
        self.capabilities
            .get_or_insert_with(BTreeSet::new)
            .insert(capability.into());
        self
    }

    pub fn capabilities(&self) -> Option<&BTreeSet<Capability>> {
        self.capabilities.as_ref()
    }

    pub fn select_class(mut self, id: impl Into<LibraryId>) -> Self {
        self.selected_class = Some(id.into());
        self
    }

    pub fn class_id(&self) -> Option<&LibraryId> {
        self.selected_class.as_ref()
    }

    pub fn select_profile(mut self, id: impl Into<LibraryId>) -> Self {
        self.profiles.push(id.into());
        self
    }

    pub fn profiles(&self) -> &[LibraryId] {
        &self.profiles
    }

    pub fn set_override(
        mut self,
        path: impl Into<ConfigPath>,
        value: impl Into<ConfigValue>,
    ) -> Self {
        self.overrides.insert(path.into(), value.into());
        self
    }

    pub fn overrides(&self) -> &ConfigMap {
        &self.overrides
    }

    /// Named config layers added by prefabs or other authoring owners.
    pub fn layers(&self) -> &[ConfigLayer] {
        &self.extra_layers
    }

    /// Add a named config layer between referenced configs and profiles.
    /// Library prefabs use this so their provenance remains visible.
    pub fn with_layer(mut self, source: impl Into<LibraryId>, values: ConfigMap) -> Self {
        self.extra_layers.push(ConfigLayer::new(source, values));
        self
    }

    pub fn query(
        &self,
        registry: &FrameworkRegistry,
        kind: Option<RegistryKind>,
    ) -> Vec<RegistryDescriptor> {
        registry.descriptors(kind)
    }

    pub fn load(&self, registry: &FrameworkRegistry) -> LibraryResult<LoadedClass> {
        let class_id = self.selected_class.as_ref().ok_or(LibraryError::NoClassSelected)?;
        let class_entry = registry.entry(class_id)?;
        if class_entry.kind != RegistryKind::Class {
            return Err(LibraryError::WrongKind {
                id: class_id.clone(),
                expected: RegistryKind::Class.as_str(),
                found: class_entry.kind.as_str(),
            });
        }

        let mut requirements = class_entry.requirements.clone();
        check_requirements(class_id, &requirements, registry, self)?;

        for (key, target) in &class_entry.references {
            let target_entry = registry.entry(target).map_err(|_| {
                LibraryError::MissingReference {
                    owner: class_id.clone(),
                    key: key.clone(),
                    target: target.clone(),
                }
            })?;
            if target_entry.kind == RegistryKind::Config {
                continue;
            }
        }

        let mut layers = vec![ConfigLayer::new(
            class_id.clone(),
            class_entry.config_defaults.clone(),
        )];
        for (key, target) in &class_entry.references {
            let target_entry = registry.entry(target).map_err(|_| {
                LibraryError::MissingReference {
                    owner: class_id.clone(),
                    key: key.clone(),
                    target: target.clone(),
                }
            })?;
            if target_entry.kind == RegistryKind::Config {
                layers.push(ConfigLayer::new(
                    target.clone(),
                    target_entry.config_defaults.clone(),
                ));
            }
        }
        layers.extend(self.extra_layers.iter().cloned());
        for profile in &self.profiles {
            let profile_entry = registry.entry(profile)?;
            if profile_entry.kind != RegistryKind::Config {
                return Err(LibraryError::WrongKind {
                    id: profile.clone(),
                    expected: RegistryKind::Config.as_str(),
                    found: profile_entry.kind.as_str(),
                });
            }
            layers.push(ConfigLayer::new(
                profile.clone(),
                profile_entry.config_defaults.clone(),
            ));
        }
        layers.push(ConfigLayer::new(
            LibraryId::new(CONFIG_INSTANCE_OVERRIDES),
            self.overrides.clone(),
        ));
        let config = ResolvedConfig::resolve(&layers);

        let state_machine_id = class_entry.state_machine.clone().or_else(|| {
            class_entry
                .references
                .get(&ConfigPath::new("state_machine"))
                .cloned()
        });
        let state_machine_id = state_machine_id.ok_or_else(|| LibraryError::MissingStateMachine {
            class: class_id.clone(),
            machine: LibraryId::new("<none>"),
        })?;
        let state_machine = registry.state_machine_def(&state_machine_id).cloned().ok_or_else(
            || LibraryError::MissingStateMachine {
                class: class_id.clone(),
                machine: state_machine_id.clone(),
            },
        )?;

        let mut effect_ids: BTreeSet<LibraryId> = class_entry.effects.iter().cloned().collect();
        for (key, target) in &class_entry.references {
            if key.as_str().starts_with("effect/") {
                effect_ids.insert(target.clone());
            }
        }
        let mut effects = BTreeMap::new();
        for effect_id in &effect_ids {
            let def = registry.effect_def(effect_id).cloned().ok_or_else(|| {
                LibraryError::MissingEffect {
                    class: class_id.clone(),
                    effect: effect_id.clone(),
                }
            })?;
            requirements.extend(def.required_capabilities.iter().cloned());
            effects.insert(effect_id.clone(), def);
        }
        let mut action_ids: BTreeSet<LibraryId> = class_entry.actions.iter().cloned().collect();
        for (key, target) in &class_entry.references {
            if key.as_str().starts_with("action/") {
                action_ids.insert(target.clone());
            }
        }
        let mut actions = BTreeMap::new();
        for action_id in &action_ids {
            let def = registry.action_def(action_id).cloned().ok_or_else(|| {
                LibraryError::MissingAction {
                    class: class_id.clone(),
                    action: action_id.clone(),
                }
            })?;
            actions.insert(action_id.clone(), def);
        }

        check_requirements(class_id, &requirements, registry, self)?;

        Ok(LoadedClass {
            class_id: class_id.clone(),
            config,
            state_machine_id,
            state_machine,
            effect_ids: effect_ids.into_iter().collect(),
            effects,
            action_ids: action_ids.into_iter().collect(),
            actions,
            references: class_entry.references.clone(),
            requirements,
        })
    }
}

#[derive(Clone, Debug)]
pub struct LoadedClass {
    pub class_id: LibraryId,
    pub config: ResolvedConfig,
    pub state_machine_id: LibraryId,
    pub state_machine: Arc<StateMachineDef>,
    pub effect_ids: Vec<LibraryId>,
    pub effects: BTreeMap<LibraryId, Arc<EffectDef>>,
    pub action_ids: Vec<LibraryId>,
    pub actions: BTreeMap<LibraryId, Arc<ActionDef>>,
    pub references: BTreeMap<ConfigPath, LibraryId>,
    pub requirements: BTreeSet<Capability>,
}

impl LoadedClass {
    pub fn new_machine(&self) -> LibraryResult<StateMachineInstance> {
        StateMachineInstance::new(self.state_machine.clone())
    }
}

fn check_requirements(
    entry: &LibraryId,
    requirements: &BTreeSet<Capability>,
    registry: &FrameworkRegistry,
    handle: &RegistryHandle,
) -> LibraryResult<()> {
    for capability in requirements {
        if !registry.has_capability(capability) {
            return Err(LibraryError::MissingCapability {
                entry: entry.clone(),
                capability: capability.clone(),
            });
        }
        if handle
            .capabilities
            .as_ref()
            .is_some_and(|granted| !granted.contains(capability))
        {
            return Err(LibraryError::CapabilityDenied {
                entry: entry.clone(),
                capability: capability.clone(),
            });
        }
    }
    Ok(())
}

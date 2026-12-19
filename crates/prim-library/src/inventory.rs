//! Generic, event-driven inventory containers.
//!
//! Inventory is library data, not an engine kind. A definition names stable
//! slot IDs, the capability an item must provide to occupy each slot, and the
//! stable item IDs that may be stored there. Runtime state is authoritative
//! and private: callers queue semantic events, and one simulation tick commits
//! at most one transition per slot. No caller can write an item or state
//! directly.

use crate::config::{ConfigLayer, ConfigMap, ResolvedConfig};
use crate::error::{LibraryError, LibraryResult};
use crate::ids::{Capability, ConfigPath, EventId, LibraryId, StateId};
use crate::state::{
    RejectedEvent, StateContext, StateMachineDef, StateMachineInstance, StateMachineStep,
    TransitionRecord,
};
use prim_core::Tick;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

pub const STORE_EVENT: &str = "inventory/store";
pub const EQUIP_EVENT: &str = "inventory/equip";
pub const UNEQUIP_EVENT: &str = "inventory/unequip";
pub const REMOVE_EVENT: &str = "inventory/remove";
pub const RECOVER_EVENT: &str = "inventory/recover";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct InventorySlotDef {
    pub id: LibraryId,
    /// Item definitions must provide this capability to enter the slot.
    pub accepts: Capability,
    /// Authored initial item. Construction places it; runtime only events move it.
    #[serde(default)]
    pub initial: Option<LibraryId>,
    /// State the slot machine is seeded into when `initial` is present.
    #[serde(default)]
    pub initial_state: Option<StateId>,
    /// Stable IDs this slot may accept through `store`.
    #[serde(default)]
    pub allowed: Vec<LibraryId>,
}

impl InventorySlotDef {
    pub fn new(
        id: impl Into<LibraryId>,
        accepts: impl Into<Capability>,
    ) -> Self {
        Self {
            id: id.into(),
            accepts: accepts.into(),
            initial: None,
            initial_state: None,
            allowed: Vec::new(),
        }
    }

    fn validate(&self, slot_key: &LibraryId) -> LibraryResult<()> {
        if self.id != *slot_key {
            // The slot key is the stable reference; the embedded ID is only a
            // readability aid and must agree with it.
            return Err(LibraryError::InvalidDocument(format!(
                "inventory slot key {slot_key} does not match slot id {}",
                self.id
            )));
        }
        if self.initial.is_some() && self.initial_state.is_none() {
            return Err(LibraryError::InvalidDocument(format!(
                "inventory slot {} has an initial item but no initial state",
                self.id
            )));
        }
        if self.initial_state.is_some() && self.initial.is_none() {
            return Err(LibraryError::InvalidDocument(format!(
                "inventory slot {} has an initial state but no initial item",
                self.id
            )));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct InventoryDef {
    pub id: LibraryId,
    pub slots: BTreeMap<LibraryId, InventorySlotDef>,
}

impl InventoryDef {
    pub fn new(id: impl Into<LibraryId>) -> Self {
        Self {
            id: id.into(),
            slots: BTreeMap::new(),
        }
    }

    pub fn with_slot(mut self, slot: InventorySlotDef) -> Self {
        self.slots.insert(slot.id.clone(), slot);
        self
    }

    pub fn validate(&self) -> LibraryResult<()> {
        for (slot_id, slot) in &self.slots {
            slot.validate(slot_id)?;
        }
        Ok(())
    }
}

#[derive(Clone, Debug)]
pub struct LoadedInventorySlot {
    pub id: LibraryId,
    pub accepts: Capability,
    pub initial: Option<LibraryId>,
    pub initial_state: Option<StateId>,
    pub allowed: BTreeSet<LibraryId>,
    pub definition: Arc<InventorySlotDef>,
}

#[derive(Clone, Debug)]
pub struct LoadedInventory {
    pub id: LibraryId,
    pub config: ResolvedConfig,
    pub state_machine_id: LibraryId,
    pub state_machine: Arc<StateMachineDef>,
    pub slots: BTreeMap<LibraryId, LoadedInventorySlot>,
    pub references: BTreeMap<ConfigPath, LibraryId>,
    pub requirements: BTreeSet<Capability>,
}

impl LoadedInventory {
    pub fn instantiate(self) -> LibraryResult<InventoryInstance> {
        InventoryInstance::new(Arc::new(self))
    }

    pub fn instantiate_shared(self: Arc<Self>) -> LibraryResult<InventoryInstance> {
        InventoryInstance::new(self)
    }
}

#[derive(Clone, Debug, PartialEq)]
enum PendingItem {
    Store(LibraryId),
    Remove,
}

struct SlotRuntime {
    item: Option<LibraryId>,
    machine: StateMachineInstance,
    pending: Option<PendingItem>,
    queued: usize,
}

/// Per-holder authoritative inventory state. The definition stays shared.
pub struct InventoryInstance {
    definition: Arc<LoadedInventory>,
    slots: BTreeMap<LibraryId, SlotRuntime>,
}

impl InventoryInstance {
    pub fn new(definition: Arc<LoadedInventory>) -> LibraryResult<Self> {
        let mut slots = BTreeMap::new();
        for (id, slot) in &definition.slots {
            let mut machine = StateMachineInstance::new(definition.state_machine.clone())?;
            if let Some(state) = &slot.initial_state {
                machine.seed_state(state, Tick::ZERO)?;
            }
            slots.insert(
                id.clone(),
                SlotRuntime {
                    item: slot.initial.clone(),
                    machine,
                    pending: None,
                    queued: 0,
                },
            );
        }
        Ok(Self { definition, slots })
    }

    pub fn definition_id(&self) -> &LibraryId {
        &self.definition.id
    }

    pub fn config(&self) -> &ResolvedConfig {
        &self.definition.config
    }

    pub fn slot_ids(&self) -> impl Iterator<Item = &LibraryId> {
        self.slots.keys()
    }

    pub fn item(&self, slot: &LibraryId) -> Option<&LibraryId> {
        self.slots.get(slot).and_then(|runtime| runtime.item.as_ref())
    }

    pub fn state_id(&self, slot: &LibraryId) -> Option<&StateId> {
        self.slots.get(slot).map(|runtime| runtime.machine.state_id())
    }

    pub fn store(&mut self, slot: &LibraryId, item: &LibraryId) -> LibraryResult<()> {
        let allowed = self
            .definition
            .slots
            .get(slot)
            .ok_or_else(|| self.unknown_slot(slot))?
            .allowed
            .contains(item);
        if !allowed {
            return Err(LibraryError::ItemNotAllowed {
                inventory: self.definition.id.clone(),
                slot: slot.clone(),
                item: item.clone(),
                capability: self.definition.slots[slot].accepts.clone(),
            });
        }
        let runtime = self.runtime(slot)?;
        if runtime.pending.is_some() || runtime.queued != 0 {
            return Err(self.busy(slot));
        }
        runtime.pending = Some(PendingItem::Store(item.clone()));
        runtime.queued += 1;
        Self::finish_dispatch(runtime, EventId::new(STORE_EVENT))
    }

    pub fn equip(&mut self, slot: &LibraryId) -> LibraryResult<()> {
        self.dispatch_state_event(slot, EQUIP_EVENT)
    }

    pub fn unequip(&mut self, slot: &LibraryId) -> LibraryResult<()> {
        self.dispatch_state_event(slot, UNEQUIP_EVENT)
    }

    pub fn remove(&mut self, slot: &LibraryId) -> LibraryResult<()> {
        let runtime = self.runtime(slot)?;
        if runtime.pending.is_some() || runtime.queued != 0 {
            return Err(self.busy(slot));
        }
        runtime.pending = Some(PendingItem::Remove);
        runtime.queued += 1;
        Self::finish_dispatch(runtime, EventId::new(REMOVE_EVENT))
    }

    pub fn fault(&mut self, slot: &LibraryId, reason: impl Into<String>) -> LibraryResult<()> {
        let runtime = self.runtime(slot)?;
        if runtime.queued != 0 {
            return Err(self.busy(slot));
        }
        runtime.queued += 1;
        let result = runtime.machine.fault(reason);
        Self::rollback_or_clear(runtime, result)
    }

    pub fn recover(&mut self, slot: &LibraryId) -> LibraryResult<()> {
        self.dispatch_state_event(slot, RECOVER_EVENT)
    }

    /// Commit queued requests. Item writes happen only after a transition is
    /// committed, from the staged request, and never before guard rechecks.
    pub fn step(
        &mut self,
        tick: Tick,
        states: &BTreeMap<LibraryId, StateId>,
        capabilities: &BTreeSet<Capability>,
    ) -> InventoryStep {
        let context = StateContext::new(&self.definition.config, states, capabilities);
        let mut result = InventoryStep {
            tick,
            ..InventoryStep::default()
        };

        for (slot_id, runtime) in &mut self.slots {
            let mut slot_step = SlotInventoryStep {
                slot: slot_id.clone(),
                item: runtime.item.clone(),
                ..SlotInventoryStep::default()
            };
            let machine_step: StateMachineStep = runtime.machine.step(tick, &context);

            let transition_event = machine_step
                .transition
                .as_ref()
                .map(|transition| transition.event.as_str());
            match runtime.pending.take() {
                Some(PendingItem::Store(item))
                    if transition_event == Some(STORE_EVENT) =>
                {
                    runtime.item = Some(item);
                    slot_step.item_changed = true;
                }
                Some(PendingItem::Remove) if transition_event == Some(REMOVE_EVENT) => {
                    runtime.item = None;
                    slot_step.item_changed = true;
                }
                _ => {}
            }
            runtime.queued = 0;
            slot_step.item = runtime.item.clone();
            slot_step.transition = machine_step.transition;
            slot_step.spawn_effects = machine_step.spawn_effects;
            slot_step.cleanup_effects = machine_step.cleanup_effects;
            slot_step.emitted_events = machine_step.emitted_events;
            slot_step.rejected = machine_step.rejected;

            result.spawn_effects.extend(slot_step.spawn_effects.iter().cloned());
            result.cleanup_effects.extend(slot_step.cleanup_effects.iter().cloned());
            result.emitted_events.extend(slot_step.emitted_events.iter().cloned());
            result.slots.push(slot_step);
        }

        result
    }

    fn dispatch_state_event(
        &mut self,
        slot: &LibraryId,
        event: &'static str,
    ) -> LibraryResult<()> {
        let runtime = self.runtime(slot)?;
        if runtime.queued != 0 {
            return Err(self.busy(slot));
        }
        runtime.queued += 1;
        Self::finish_dispatch(runtime, EventId::new(event))
    }

    fn runtime(&mut self, slot: &LibraryId) -> LibraryResult<&mut SlotRuntime> {
        if !self.slots.contains_key(slot) {
            return Err(self.unknown_slot(slot));
        }
        Ok(self.slots.get_mut(slot).expect("slot was just checked"))
    }

    fn unknown_slot(&self, slot: &LibraryId) -> LibraryError {
        LibraryError::UnknownSlot {
            inventory: self.definition.id.clone(),
            slot: slot.clone(),
        }
    }

    fn busy(&self, slot: &LibraryId) -> LibraryError {
        LibraryError::InvalidInventoryRequest {
            inventory: self.definition.id.clone(),
            slot: slot.clone(),
            reason: "another event is already queued for this slot",
        }
    }

    fn finish_dispatch(runtime: &mut SlotRuntime, event: EventId) -> LibraryResult<()> {
        let result = runtime.machine.dispatch(event);
        Self::rollback_or_clear(runtime, result)
    }

    fn rollback_or_clear<T>(runtime: &mut SlotRuntime, result: LibraryResult<T>) -> LibraryResult<T> {
        match result {
            Ok(value) => Ok(value),
            Err(error) => {
                runtime.pending = None;
                runtime.queued = runtime.queued.saturating_sub(1);
                Err(error)
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct SlotInventoryStep {
    pub slot: LibraryId,
    pub transition: Option<TransitionRecord>,
    pub item: Option<LibraryId>,
    pub item_changed: bool,
    pub spawn_effects: Vec<LibraryId>,
    pub cleanup_effects: Vec<LibraryId>,
    pub emitted_events: Vec<EventId>,
    pub rejected: Vec<RejectedEvent>,
}

impl Default for SlotInventoryStep {
    fn default() -> Self {
        Self {
            slot: LibraryId::new("<none>"),
            transition: None,
            item: None,
            item_changed: false,
            spawn_effects: Vec::new(),
            cleanup_effects: Vec::new(),
            emitted_events: Vec::new(),
            rejected: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct InventoryStep {
    pub tick: Tick,
    pub slots: Vec<SlotInventoryStep>,
    pub spawn_effects: Vec<LibraryId>,
    pub cleanup_effects: Vec<LibraryId>,
    pub emitted_events: Vec<EventId>,
}

/// Build the resolved config layers shared by class and inventory loads.
pub(crate) fn resolve_inventory_config(
    entry_id: &LibraryId,
    entry_defaults: &ConfigMap,
    references: &BTreeMap<ConfigPath, LibraryId>,
    profiles: &[LibraryId],
    handle: &crate::RegistryHandle,
    registry: &crate::FrameworkRegistry,
) -> LibraryResult<ResolvedConfig> {
    let mut layers = vec![ConfigLayer::new(entry_id.clone(), entry_defaults.clone())];
    for (key, target) in references {
        let target_entry = registry.entry(target)?;
        if target_entry.kind == crate::RegistryKind::Config {
            let _ = key;
            layers.push(ConfigLayer::new(target.clone(), target_entry.config_defaults.clone()));
        }
    }
    layers.extend(handle.layers().iter().cloned());
    for profile in profiles {
        let profile_entry = registry.entry(profile)?;
        if profile_entry.kind != crate::RegistryKind::Config {
            return Err(LibraryError::WrongKind {
                id: profile.clone(),
                expected: crate::RegistryKind::Config.as_str(),
                found: profile_entry.kind.as_str(),
            });
        }
        layers.push(ConfigLayer::new(
            profile.clone(),
            profile_entry.config_defaults.clone(),
        ));
    }
    layers.push(ConfigLayer::new(
        LibraryId::new(crate::CONFIG_INSTANCE_OVERRIDES),
        handle.overrides().clone(),
    ));
    Ok(ResolvedConfig::resolve(&layers))
}

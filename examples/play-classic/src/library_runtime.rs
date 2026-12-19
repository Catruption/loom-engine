//! Opt-in harness adapter for `prim-library`.
//!
//! This module is the only place in play-classic that knows library types. It
//! keeps the catalog immutable and shared, keeps mutable runtime state per
//! owner entity, and never writes bodies, joints, animation, or render state.

use prim_core::{ComponentStore, Entity, Tick};
use prim_input::KeyboardEvent;
use prim_library::{
    ActionEffectBridge, ActionEffectStep, ActionRuntime, ActionRuntimeStep, Capability,
    EffectCleanupEvent, EventId, FrameworkRegistry, InventoryInstance, InventoryStep, LibraryError,
    LibraryId, LibraryResult, LoadedInventory, LoadedModel, RegistryHandle, RegistryKind, StateId,
    TextRejectionReason, TextRuntime, TextStep, TransitionRecord, TAG_USER,
};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Arc;

/// What a local text line queued. Data only; the commit happens on the next
/// simulation tick.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueuedText {
    Message,
    Command,
}

/// Map a physical digit identity to loaded inventory slot order.
///
/// This is a generic harness convention: `1` selects the first slot and `0`
/// the tenth. It uses the physical ID, never the active-layout label, and has
/// no class or item kind semantics.
pub(crate) fn inventory_slot_index(physical: &str) -> Option<usize> {
    match physical.strip_prefix("qwerty.") {
        Some("1") => Some(0),
        Some("2") => Some(1),
        Some("3") => Some(2),
        Some("4") => Some(3),
        Some("5") => Some(4),
        Some("6") => Some(5),
        Some("7") => Some(6),
        Some("8") => Some(7),
        Some("9") => Some(8),
        Some("0") => Some(9),
        _ => None,
    }
}

/// Caller-supplied, game-kind-neutral library selection.
pub struct LibraryRuntimeOptions {
    pub document: PathBuf,
    pub class: LibraryId,
    /// Optional generic inventory container from the same library document.
    pub inventory: Option<LibraryId>,
    /// Optional generic text channel from the same library document.
    pub text_channel: Option<LibraryId>,
    pub capabilities: BTreeSet<Capability>,
    pub profiles: Vec<LibraryId>,
}

/// One owner's explicit handle and authoritative runtime state.
pub struct LibraryOwner {
    pub handle: RegistryHandle,
    pub runtime: ActionRuntime,
    pub effects: ActionEffectBridge,
    pub inventory: Option<InventoryInstance>,
    pub text: Option<TextRuntime>,
    pub epoch: u64,
    pub external_states: BTreeMap<LibraryId, StateId>,
}

/// Reported to the harness as data. The harness deliberately does not turn
/// these tokens into body, joint, animation, or render writes yet.
#[derive(Clone, Debug)]
pub struct LibraryOwnerStep {
    pub runtime: ActionRuntimeStep,
    pub effects: ActionEffectStep,
    pub inventory: Option<InventoryStep>,
    pub text: Option<TextStep>,
}

/// One slot's committed inventory state for the read-only HUD.
#[derive(Clone, Debug, PartialEq)]
pub struct InventorySlotTrace {
    pub slot: LibraryId,
    pub item: Option<LibraryId>,
    pub state: Option<StateId>,
    pub item_changed: bool,
    pub transition: Option<TransitionRecord>,
}

/// One equipped item's authored model, resolved through the item's prefab slot
/// attachments. Shared immutable data; the harness only reads it.
#[derive(Clone, Debug)]
pub struct EquippedModelTrace {
    pub slot: LibraryId,
    pub item: LibraryId,
    pub model: Arc<LoadedModel>,
}

/// One retained text message as the harness sees it. Presentation stays out of
/// the library primitive; this trace is already shaped for a local view.
#[derive(Clone, Debug, PartialEq)]
pub struct TextMessageTrace {
    pub sender: LibraryId,
    pub body: String,
    pub changed: bool,
}

/// One permitted command committed on this tick.
#[derive(Clone, Debug, PartialEq)]
pub struct TextCommandTrace {
    pub command: LibraryId,
    pub event: EventId,
    pub sender: LibraryId,
    pub text: String,
}

/// One capability-denied command. The caller may render or ignore it.
#[derive(Clone, Debug, PartialEq)]
pub struct TextRejectionTrace {
    pub sender: LibraryId,
    pub text: String,
    pub command: LibraryId,
    pub capability: Capability,
}

/// Read-only text state for one owner and one committed tick.
#[derive(Clone, Debug, PartialEq)]
pub struct TextChannelTrace {
    pub channel: LibraryId,
    pub transcript: Vec<TextMessageTrace>,
    pub commands: Vec<TextCommandTrace>,
    pub rejected: Vec<TextRejectionTrace>,
}

/// A read-only view of one committed library tick.
///
/// This is observation, not control. It never exposes mutable state and never
/// writes bodies, joints, animation, or render state.
#[derive(Clone, Debug, PartialEq)]
pub struct LibraryTrace {
    pub tick: Tick,
    pub state: StateId,
    pub action: Option<LibraryId>,
    pub variant: Option<LibraryId>,
    pub queued: Option<LibraryId>,
    pub mode: String,
    pub form: String,
    pub transition: Option<TransitionRecord>,
    pub launched: Option<LibraryId>,
    pub events: Vec<EventId>,
    pub effects_spawned: Vec<LibraryId>,
    pub effects_cleaned: Vec<EffectCleanupEvent>,
    pub cooldowns: Vec<(LibraryId, Tick)>,
    pub inventory: Vec<InventorySlotTrace>,
    pub text: Option<TextChannelTrace>,
}

impl LibraryTrace {
    pub fn from_step(owner: &LibraryOwner, step: &LibraryOwnerStep, tick: Tick) -> Self {
        let runtime = &owner.runtime;
        let effects_spawned = step
            .effects
            .spawned
            .iter()
            .filter_map(|token| {
                owner
                    .effects
                    .effects()
                    .get(*token)
                    .map(|instance| instance.definition.clone())
            })
            .collect();
        let cooldowns = runtime
            .loaded()
            .actions
            .keys()
            .filter_map(|action| {
                runtime
                    .cooldown_ready_at(action)
                    .map(|ready| (action.clone(), ready))
            })
            .collect();
        let inventory = match (&owner.inventory, &step.inventory) {
            (Some(instance), Some(inventory_step)) => inventory_step
                .slots
                .iter()
                .map(|slot| InventorySlotTrace {
                    slot: slot.slot.clone(),
                    item: slot.item.clone(),
                    state: instance.state_id(&slot.slot).cloned(),
                    item_changed: slot.item_changed,
                    transition: slot.transition.clone(),
                })
                .collect(),
            _ => Vec::new(),
        };
        let text = match (&owner.text, &step.text) {
            (Some(instance), Some(text_step)) => {
                let transcript = instance
                    .messages()
                    .iter()
                    .map(|message| TextMessageTrace {
                        sender: message.sender.clone(),
                        body: message.body.clone(),
                        changed: text_step
                            .committed
                            .iter()
                            .any(|committed| committed.id == message.id),
                    })
                    .collect();
                let commands = text_step
                    .commands
                    .iter()
                    .map(|command| TextCommandTrace {
                        command: command.command.clone(),
                        event: command.event.clone(),
                        sender: command.sender.clone(),
                        text: command.text.clone(),
                    })
                    .collect();
                let rejected = text_step
                    .rejected
                    .iter()
                    .map(|rejection| {
                        let (command, capability) = match &rejection.reason {
                            TextRejectionReason::MissingCapability {
                                command,
                                capability,
                            } => (command.clone(), capability.clone()),
                        };
                        TextRejectionTrace {
                            sender: rejection.sender.clone(),
                            text: rejection.text.clone(),
                            command,
                            capability,
                        }
                    })
                    .collect();
                Some(TextChannelTrace {
                    channel: instance.definition_id().clone(),
                    transcript,
                    commands,
                    rejected,
                })
            }
            _ => None,
        };

        Self {
            tick,
            state: runtime.state_id().clone(),
            action: runtime.current_action().cloned(),
            variant: runtime.current_variant().cloned(),
            queued: runtime.queued_action().cloned(),
            mode: runtime.mode().to_owned(),
            form: runtime.form().to_owned(),
            transition: step.runtime.state.transition.clone(),
            launched: step.runtime.launched.clone(),
            events: step.runtime.events.clone(),
            effects_spawned,
            effects_cleaned: step.effects.cleaned.clone(),
            cooldowns,
            inventory,
            text,
        }
    }

    /// Compact one-line report for a debug HUD or log. The structured fields
    /// remain available to callers that need exact data.
    pub fn summary(&self) -> String {
        let action = self
            .action
            .as_ref()
            .map(|id| id.as_str())
            .unwrap_or("-");
        let variant = self
            .variant
            .as_ref()
            .map(|id| id.as_str())
            .unwrap_or("-");
        let queued = self
            .queued
            .as_ref()
            .map(|id| id.as_str())
            .unwrap_or("-");
        let transition = match &self.transition {
            Some(record) => format!("{}->{}", record.from.as_str(), record.to.as_str()),
            None => "none".to_owned(),
        };
        let spawned = join_ids(&self.effects_spawned);
        let cleaned = self
            .effects_cleaned
            .iter()
            .map(|event| event.definition.as_str())
            .collect::<Vec<_>>()
            .join(",");
        let cooldowns = self
            .cooldowns
            .iter()
            .map(|(action, ready)| format!("{}@{}", action.as_str(), ready.0))
            .collect::<Vec<_>>()
            .join(",");
        let inventory = self
            .inventory
            .iter()
            .map(|slot| {
                format!(
                    "{}={}@{}{}",
                    slot.slot.as_str(),
                    slot.item.as_ref().map(|id| id.as_str()).unwrap_or("-"),
                    slot.state.as_ref().map(|id| id.as_str()).unwrap_or("-"),
                    if slot.item_changed { "*" } else { "" },
                )
            })
            .collect::<Vec<_>>()
            .join(",");
        let text = self
            .text
            .as_ref()
            .map(|text| {
                format!(
                    "{} msgs {} cmd {} reject {}",
                    text.channel.as_str(),
                    text.transcript.len(),
                    text.commands.len(),
                    text.rejected.len()
                )
            })
            .unwrap_or_else(|| "-".to_owned());
        format!(
            "library: t{} {} {} action {} variant {} queued {} transition {} events {} fx+{} fx-{} cd {} inventory {} text {}",
            self.tick.0,
            self.state.as_str(),
            self.mode,
            action,
            variant,
            queued,
            transition,
            self.events
                .iter()
                .map(|event| event.as_str())
                .collect::<Vec<_>>()
                .join(","),
            if spawned.is_empty() { "-".to_owned() } else { spawned },
            if cleaned.is_empty() { "-".to_owned() } else { cleaned },
            if cooldowns.is_empty() { "-".to_owned() } else { cooldowns },
            if inventory.is_empty() { "-".to_owned() } else { inventory },
            text,
        )
    }
}

fn join_ids(ids: &[LibraryId]) -> String {
    ids.iter()
        .map(|id| id.as_str())
        .collect::<Vec<_>>()
        .join(",")
}

pub struct LibraryRuntime {
    /// Immutable catalog. Shared by every owner and never wrapped in a mutex.
    pub registry: Arc<FrameworkRegistry>,
    /// Per-owner mutable views, keyed by generational entity identity.
    pub owners: ComponentStore<LibraryOwner>,
    /// Item ID -> slot ID -> authored model. Resolved once from prefab slot
    /// attachments; shared across owners because it is immutable data.
    models: BTreeMap<LibraryId, BTreeMap<LibraryId, Arc<LoadedModel>>>,
}

impl LibraryRuntime {
    pub fn load(options: &LibraryRuntimeOptions) -> LibraryResult<Self> {
        let json = std::fs::read_to_string(&options.document).map_err(|error| {
            LibraryError::InvalidDocument(format!(
                "{}: {error}",
                options.document.display()
            ))
        })?;
        Self::from_json(&json)
    }

    pub fn from_json(json: &str) -> LibraryResult<Self> {
        Ok(Self {
            registry: Arc::new(FrameworkRegistry::from_json(json)?),
            owners: ComponentStore::new(),
            models: BTreeMap::new(),
        })
    }

    /// Create one restricted handle per owner. Failed capability checks return
    /// before any owner state is inserted.
    pub fn attach(
        &mut self,
        owner: Entity,
        options: &LibraryRuntimeOptions,
    ) -> LibraryResult<()> {
        let mut handle = RegistryHandle::restricted()
            .with_capabilities(options.capabilities.iter().cloned());
        for profile in &options.profiles {
            handle = handle.select_profile(profile.clone());
        }
        handle = handle.select_class(options.class.clone());

        let loaded = handle.load(&self.registry)?;
        let runtime = ActionRuntime::with_tick_rate(loaded.clone(), 60)?;
        let effects = ActionEffectBridge::from_class(owner, 0, &loaded);
        let inventory = match &options.inventory {
            Some(id) => {
                let loaded = self.registry.load_inventory(id, &handle)?;
                self.resolve_inventory_models(&handle, &loaded)?;
                Some(loaded.instantiate()?)
            }
            None => None,
        };
        let text = match &options.text_channel {
            Some(id) => Some(
                self.registry
                    .load_text_channel(id, &handle)?
                    .instantiate()?,
            ),
            None => None,
        };
        let external_states = BTreeMap::from([(
            loaded.state_machine_id.clone(),
            runtime.state_id().clone(),
        )]);

        self.owners.insert(
            owner,
            LibraryOwner {
                handle,
                runtime,
                effects,
                inventory,
                text,
                epoch: 0,
                external_states,
            },
        );
        Ok(())
    }

    pub fn has_text_channel(&self, owner: Entity) -> bool {
        self.owners
            .get(owner)
            .map(|state| state.text.is_some())
            .unwrap_or(false)
    }

    /// Queue one line from a local input consumer. A leading `/` selects an
    /// authored command; every other line is a plain message. This policy lives
    /// in the harness adapter, not in the library channel primitive.
    pub fn queue_text(
        &mut self,
        owner: Entity,
        sender: &LibraryId,
        text: &str,
    ) -> LibraryResult<QueuedText> {
        let state = self
            .owners
            .get_mut(owner)
            .ok_or(LibraryError::EffectOwnerDestroyed)?;
        let channel = state.text.as_mut().ok_or_else(|| {
            LibraryError::InvalidDocument("owner has no text channel".to_owned())
        })?;
        if text.trim_start().starts_with('/') {
            channel.queue_command(sender, text)?;
            Ok(QueuedText::Command)
        } else {
            channel.queue_message(sender, text, &[LibraryId::new(TAG_USER)])?;
            Ok(QueuedText::Message)
        }
    }

    pub fn observe_keyboard(
        &mut self,
        owner: Entity,
        events: &[KeyboardEvent],
        tick: Tick,
    ) -> LibraryResult<()> {
        let state = self
            .owners
            .get_mut(owner)
            .ok_or(LibraryError::EffectOwnerDestroyed)?;
        for event in events {
            let _ = state.runtime.observe_keyboard(event, tick)?;
        }
        Ok(())
    }

    /// Queue a generic inventory equip for one slot. The actual transition
    /// commits on the next simulation tick.
    pub fn queue_inventory_equip(&mut self, owner: Entity, slot: &LibraryId) -> LibraryResult<()> {
        let state = self
            .owners
            .get_mut(owner)
            .ok_or(LibraryError::EffectOwnerDestroyed)?;
        let inventory = state.inventory.as_mut().ok_or_else(|| {
            LibraryError::InvalidDocument("owner has no inventory".to_owned())
        })?;
        inventory.equip(slot)
    }

    /// Queue a generic inventory unequip for one slot. The actual transition
    /// commits on the next simulation tick.
    #[allow(dead_code)]
    pub fn queue_inventory_unequip(&mut self, owner: Entity, slot: &LibraryId) -> LibraryResult<()> {
        let state = self
            .owners
            .get_mut(owner)
            .ok_or(LibraryError::EffectOwnerDestroyed)?;
        let inventory = state.inventory.as_mut().ok_or_else(|| {
            LibraryError::InvalidDocument("owner has no inventory".to_owned())
        })?;
        inventory.unequip(slot)
    }

    /// Stable slot IDs for an owner's loaded inventory, in authored order.
    /// Read-only; does not mutate inventory state.
    pub fn inventory_slot_ids(&self, owner: Entity) -> LibraryResult<Vec<LibraryId>> {
        let state = self
            .owners
            .get(owner)
            .ok_or(LibraryError::EffectOwnerDestroyed)?;
        let inventory = state.inventory.as_ref().ok_or_else(|| {
            LibraryError::InvalidDocument("owner has no inventory".to_owned())
        })?;
        Ok(inventory.slot_ids().cloned().collect())
    }

    /// Authoritative equipped state for a slot, if the owner has an inventory.
    pub fn inventory_slot_state(&self, owner: Entity, slot: &LibraryId) -> Option<StateId> {
        let state = self.owners.get(owner)?;
        let inventory = state.inventory.as_ref()?;
        inventory.state_id(slot).cloned()
    }

    /// Toggle one inventory slot by loaded slot order (0-based). Generic
    /// harness convenience: queues equip when not Equipped, unequip when
    /// Equipped. Commits on next simulation tick.
    pub fn toggle_inventory_slot(&mut self, owner: Entity, index: usize) -> LibraryResult<Option<LibraryId>> {
        let slot_ids = self.inventory_slot_ids(owner)?;
        let Some(slot) = slot_ids.get(index).cloned() else {
            return Ok(None);
        };
        let equipped = self
            .inventory_slot_state(owner, &slot)
            .map(|s| s.as_str() == "Equipped")
            .unwrap_or(false);
        if equipped {
            self.queue_inventory_unequip(owner, &slot)?;
        } else {
            self.queue_inventory_equip(owner, &slot)?;
        }
        Ok(Some(slot))
    }

    /// Resolve every allowed/initial item's prefab slot attachments into shared
    /// model loads. Items without a prefab or without an attachment simply do
    /// not contribute a renderable model; they remain ordinary inventory data.
    fn resolve_inventory_models(
        &mut self,
        handle: &RegistryHandle,
        inventory: &LoadedInventory,
    ) -> LibraryResult<()> {
        for (slot_id, slot) in &inventory.slots {
            let mut items: BTreeSet<&LibraryId> = slot.allowed.iter().collect();
            if let Some(initial) = &slot.initial {
                items.insert(initial);
            }
            for item in items {
                let already_loaded = self
                    .models
                    .get(item)
                    .map_or(false, |by_slot| by_slot.contains_key(slot_id));
                if already_loaded {
                    continue;
                }
                if self.registry.entry(item)?.kind != RegistryKind::Prefab {
                    continue;
                }
                let prefab = self.registry.load_prefab(item, handle)?;
                let Some(model_id) = prefab.attachment(slot_id) else {
                    continue;
                };
                let model = self.registry.load_model(model_id, handle)?;
                self.models
                    .entry(item.clone())
                    .or_default()
                    .insert(slot_id.clone(), Arc::new(model));
            }
        }
        Ok(())
    }

    /// Read-only view of every equipped slot whose item resolves to an authored
    /// model. The harness decides how to present it; the library only reports
    /// committed inventory state and shared model data.
    pub fn equipped_models(&self, owner: Entity) -> Vec<EquippedModelTrace> {
        let Some(state) = self.owners.get(owner) else {
            return Vec::new();
        };
        let Some(inventory) = state.inventory.as_ref() else {
            return Vec::new();
        };
        let mut equipped = Vec::new();
        for slot in inventory.slot_ids() {
            let Some(item) = inventory.item(slot) else {
                continue;
            };
            let is_equipped = inventory
                .state_id(slot)
                .map(|state| state.as_str() == "Equipped")
                .unwrap_or(false);
            if !is_equipped {
                continue;
            }
            let Some(model) = self.models.get(item).and_then(|by_slot| by_slot.get(slot)) else {
                continue;
            };
            equipped.push(EquippedModelTrace {
                slot: slot.clone(),
                item: item.clone(),
                model: model.clone(),
            });
        }
        equipped
    }

    /// Advance one authoritative owner tick. The result is reported only; no
    /// engine component is mutated from it.
    pub fn step_owner(&mut self, owner: Entity, tick: Tick) -> LibraryResult<LibraryOwnerStep> {
        let state = self
            .owners
            .get_mut(owner)
            .ok_or(LibraryError::EffectOwnerDestroyed)?;
        let capabilities = explicit_capabilities(&state.handle)?;
        let machine = state.runtime.loaded().state_machine_id.clone();

        let runtime = state.runtime.step(tick, &state.external_states, &capabilities)?;
        state
            .external_states
            .insert(machine, state.runtime.state_id().clone());
        let effects = state.effects.apply(
            &state.runtime,
            &runtime,
            tick,
            &state.external_states,
            &capabilities,
        )?;
        let inventory = match state.inventory.as_mut() {
            Some(inventory) => Some(inventory.step(tick, &state.external_states, &capabilities)),
            None => None,
        };
        let text = match state.text.as_mut() {
            Some(text) => Some(text.step(tick, &capabilities)),
            None => None,
        };

        Ok(LibraryOwnerStep {
            runtime,
            effects,
            inventory,
            text,
        })
    }

    /// Advance an owner's respawn epoch so epoch-scoped effects clean up on the
    /// next tick without affecting any other owner.
    pub fn respawn(&mut self, owner: Entity) {
        if let Some(state) = self.owners.get_mut(owner) {
            state.epoch = state.epoch.wrapping_add(1);
            state.effects.set_owner_epoch(state.epoch);
        }
    }
}

fn explicit_capabilities(handle: &RegistryHandle) -> LibraryResult<BTreeSet<Capability>> {
    handle.capabilities().cloned().ok_or_else(|| {
        LibraryError::InvalidDocument(
            "engine library handles must have explicit capability grants".to_owned(),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use prim_core::EntityAllocator;

    const DOCUMENT: &str = r#"{
        "capabilities": ["cap/test"],
        "entries": [
            {
                "id": "state/test/machine",
                "kind": "StateMachine",
                "state_machine_def": {
                    "id": "state/test/machine",
                    "initial": "Idle",
                    "states": {
                        "Idle": { "id": "Idle", "kind": "Traversal", "timeout_ticks": 1 },
                        "Faulted": { "id": "Faulted", "kind": "Traversal", "timeout_ticks": 1 }
                    },
                    "transitions": [
                        { "event": "event/fault", "from": "Idle", "to": "Faulted", "priority": 100 },
                        { "event": "event/timeout", "from": "Faulted", "to": "Idle", "priority": 100 }
                    ]
                }
            },
            {
                "id": "class/test",
                "kind": "Class",
                "requirements": ["cap/test"],
                "state_machine": "state/test/machine"
            },
            {
                "id": "channel/test",
                "kind": "TextChannel",
                "requirements": ["cap/test"],
                "text_channel_def": {
                    "id": "channel/test",
                    "capacity": 4,
                    "max_text_bytes": 64,
                    "commands": [
                        {
                            "id": "command/test/help",
                            "names": ["help", "/h"],
                            "event": "event/test/help"
                        }
                    ]
                }
            }
        ]
    }"#;

    fn options(capabilities: BTreeSet<Capability>) -> LibraryRuntimeOptions {
        LibraryRuntimeOptions {
            document: PathBuf::from("unused.json"),
            class: LibraryId::new("class/test"),
            inventory: None,
            text_channel: None,
            capabilities,
            profiles: Vec::new(),
        }
    }

    #[test]
    fn adapter_attaches_only_when_capabilities_are_granted() {
        let mut runtime = LibraryRuntime::from_json(DOCUMENT).unwrap();
        let owner = EntityAllocator::new().spawn();
        let granted = options(BTreeSet::from([Capability::new("cap/test")]));
        let denied = options(BTreeSet::new());

        assert_eq!(
            runtime.attach(owner, &denied).unwrap_err(),
            LibraryError::CapabilityDenied {
                entry: LibraryId::new("class/test"),
                capability: Capability::new("cap/test"),
            }
        );
        assert!(runtime.attach(owner, &granted).is_ok());
        assert!(runtime.step_owner(owner, Tick(1)).is_ok());
        runtime.respawn(owner);
    }

    #[test]
    fn trace_reports_committed_action_effects_and_inventory_as_data() {
        const SABRE_DOCUMENT: &str =
            include_str!("../../../crates/prim-library/data/class/sabre.json");

        let mut runtime = LibraryRuntime::from_json(SABRE_DOCUMENT).unwrap();
        let owner = EntityAllocator::new().spawn();
        let options = LibraryRuntimeOptions {
            document: PathBuf::from("unused.json"),
            class: LibraryId::new("class/sabre"),
            inventory: Some(LibraryId::new("inventory/sabre/hands")),
            text_channel: None,
            capabilities: BTreeSet::from([
                Capability::new("cap/action"),
                Capability::new("cap/effect"),
                Capability::new("cap/inventory"),
                Capability::new("cap/slot/hand"),
            ]),
            profiles: Vec::new(),
        };
        runtime.attach(owner, &options).unwrap();
        runtime.step_owner(owner, Tick(1)).unwrap();

        runtime
            .owners
            .get_mut(owner)
            .unwrap()
            .runtime
            .request_action("action/Dreaming", Tick(1))
            .unwrap();
        let step = runtime.step_owner(owner, Tick(2)).unwrap();
        let trace = LibraryTrace::from_step(runtime.owners.get(owner).unwrap(), &step, Tick(2));

        assert_eq!(trace.tick, Tick(2));
        assert_eq!(trace.state.as_str(), "Startup");
        assert_eq!(
            trace.launched.as_ref().map(|id| id.as_str()),
            Some("action/Dreaming")
        );
        assert!(trace.summary().contains("action/Dreaming"));
        assert!(trace.summary().contains("Startup"));

        assert_eq!(trace.inventory.len(), 1);
        let hand = &trace.inventory[0];
        assert_eq!(hand.slot.as_str(), "slot/hand/right");
        assert_eq!(
            hand.item.as_ref().map(|id| id.as_str()),
            Some("instance/sabre/tool")
        );
        assert_eq!(hand.state.as_ref().map(|id| id.as_str()), Some("Stowed"));
        assert!(trace.summary().contains("inventory slot/hand/right=instance/sabre/tool@Stowed"));

        let slot = LibraryId::new("slot/hand/right");
        assert!(runtime.equipped_models(owner).is_empty());
        runtime
            .owners
            .get_mut(owner)
            .unwrap()
            .inventory
            .as_mut()
            .unwrap()
            .equip(&slot)
            .unwrap();
        let step = runtime.step_owner(owner, Tick(3)).unwrap();
        let trace = LibraryTrace::from_step(runtime.owners.get(owner).unwrap(), &step, Tick(3));
        assert_eq!(
            trace.inventory[0].state.as_ref().map(|id| id.as_str()),
            Some("Equipped")
        );
        assert!(!trace.inventory[0].item_changed);
        assert!(trace.summary().contains("inventory slot/hand/right=instance/sabre/tool@Equipped"));

        let equipped = runtime.equipped_models(owner);
        assert_eq!(equipped.len(), 1);
        assert_eq!(equipped[0].slot.as_str(), "slot/hand/right");
        assert_eq!(equipped[0].item.as_str(), "instance/sabre/tool");
        assert_eq!(equipped[0].model.id.as_str(), "model/sabre/tool");
        assert_eq!(equipped[0].model.parts.len(), 17);

        runtime
            .owners
            .get_mut(owner)
            .unwrap()
            .inventory
            .as_mut()
            .unwrap()
            .remove(&slot)
            .unwrap();
        let step = runtime.step_owner(owner, Tick(4)).unwrap();
        let trace = LibraryTrace::from_step(runtime.owners.get(owner).unwrap(), &step, Tick(4));
        assert!(trace.inventory[0].item.is_none());
        assert_eq!(
            trace.inventory[0].state.as_ref().map(|id| id.as_str()),
            Some("Empty")
        );
        assert!(trace.inventory[0].item_changed);
        assert!(trace.summary().contains("inventory slot/hand/right=-@Empty*"));
    }

    #[test]
    fn text_channel_commits_local_messages_and_reports_commands() {
        let mut runtime = LibraryRuntime::from_json(DOCUMENT).unwrap();
        let owner = EntityAllocator::new().spawn();
        let options = LibraryRuntimeOptions {
            document: PathBuf::from("unused.json"),
            class: LibraryId::new("class/test"),
            inventory: None,
            text_channel: Some(LibraryId::new("channel/test")),
            capabilities: BTreeSet::from([Capability::new("cap/test")]),
            profiles: Vec::new(),
        };
        runtime.attach(owner, &options).unwrap();
        assert!(runtime.has_text_channel(owner));

        let sender = LibraryId::new("principal/local");
        assert_eq!(
            runtime.queue_text(owner, &sender, "hello").unwrap(),
            QueuedText::Message
        );
        let step = runtime.step_owner(owner, Tick(1)).unwrap();
        let trace = LibraryTrace::from_step(runtime.owners.get(owner).unwrap(), &step, Tick(1));
        let text = trace.text.as_ref().unwrap();
        assert_eq!(text.channel.as_str(), "channel/test");
        assert_eq!(text.transcript.len(), 1);
        assert_eq!(text.transcript[0].body, "hello");
        assert!(text.transcript[0].changed);
        assert!(trace.summary().contains("text channel/test msgs 1 cmd 0 reject 0"));

        assert_eq!(
            runtime.queue_text(owner, &sender, "/help now").unwrap(),
            QueuedText::Command
        );
        let step = runtime.step_owner(owner, Tick(2)).unwrap();
        let trace = LibraryTrace::from_step(runtime.owners.get(owner).unwrap(), &step, Tick(2));
        let text = trace.text.as_ref().unwrap();
        assert_eq!(text.transcript.len(), 1);
        assert!(!text.transcript[0].changed);
        assert_eq!(text.commands.len(), 1);
        assert_eq!(text.commands[0].event.as_str(), "event/test/help");
        assert_eq!(text.commands[0].text, "/help now");
    }
}

//! Temporary, state-aware instances. Effects are never state.

use crate::error::{LibraryError, LibraryResult};
use crate::ids::{Capability, LibraryId, StateId};
use prim_core::{Entity, Tick};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct EffectToken(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum EffectCleanup {
    OnOwnerDestroyed,
    OnOwnerEpochChange,
    OnSourceStateExit,
    OnTtlExpired,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StateGuard {
    /// The authoritative machine this effect observes.
    pub machine: LibraryId,
    /// The effect may only live while the machine's state is in this set.
    pub states: Vec<StateId>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EffectDef {
    pub id: LibraryId,
    #[serde(default)]
    pub ttl_ticks: Option<u32>,
    #[serde(default)]
    pub cleanup: Vec<EffectCleanup>,
    #[serde(default)]
    pub state_guards: Vec<StateGuard>,
    #[serde(default)]
    pub required_capabilities: BTreeSet<Capability>,
    #[serde(default)]
    pub max_instances: Option<usize>,
}

impl EffectDef {
    pub fn new(id: impl Into<LibraryId>) -> Self {
        Self {
            id: id.into(),
            ttl_ticks: None,
            cleanup: Vec::new(),
            state_guards: Vec::new(),
            required_capabilities: BTreeSet::new(),
            max_instances: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct EffectInstance {
    pub token: EffectToken,
    pub definition: LibraryId,
    pub owner: Entity,
    pub owner_epoch: u64,
    pub source_machine: LibraryId,
    pub source_state: StateId,
    pub source_transition: Option<u64>,
    pub spawned_at: Tick,
}

#[derive(Clone, Debug, PartialEq)]
pub struct EffectRequest {
    pub definition: LibraryId,
    pub owner: Entity,
    pub owner_epoch: u64,
    pub source_machine: LibraryId,
    pub source_state: StateId,
    pub source_transition: Option<u64>,
}

impl EffectRequest {
    pub fn new(
        definition: impl Into<LibraryId>,
        owner: Entity,
        owner_epoch: u64,
        source_machine: impl Into<LibraryId>,
        source_state: impl Into<StateId>,
    ) -> Self {
        Self {
            definition: definition.into(),
            owner,
            owner_epoch,
            source_machine: source_machine.into(),
            source_state: source_state.into(),
            source_transition: None,
        }
    }

    pub fn from_transition(mut self, sequence: u64) -> Self {
        self.source_transition = Some(sequence);
        self
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum EffectCleanupReason {
    OwnerDestroyed,
    OwnerEpochChanged,
    TtlExpired,
    SourceStateExited,
    StateGuardFailed {
        machine: LibraryId,
        found: StateId,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct EffectCleanupEvent {
    pub token: EffectToken,
    pub definition: LibraryId,
    pub owner: Entity,
    pub reason: EffectCleanupReason,
    pub tick: Tick,
}

pub struct EffectContext<'a> {
    pub states: &'a BTreeMap<LibraryId, StateId>,
    pub owner_epochs: &'a HashMap<Entity, u64>,
    pub capabilities: &'a BTreeSet<Capability>,
}

impl<'a> EffectContext<'a> {
    pub fn new(
        states: &'a BTreeMap<LibraryId, StateId>,
        owner_epochs: &'a HashMap<Entity, u64>,
        capabilities: &'a BTreeSet<Capability>,
    ) -> Self {
        Self {
            states,
            owner_epochs,
            capabilities,
        }
    }
}

pub struct EffectRuntime {
    next_token: u64,
    instances: BTreeMap<EffectToken, EffectInstance>,
    by_owner: HashMap<Entity, Vec<EffectToken>>,
}

impl EffectRuntime {
    pub fn new() -> Self {
        Self {
            next_token: 1,
            instances: BTreeMap::new(),
            by_owner: HashMap::new(),
        }
    }

    pub fn spawn(
        &mut self,
        request: EffectRequest,
        defs: &BTreeMap<LibraryId, Arc<EffectDef>>,
        context: &EffectContext<'_>,
        tick: Tick,
    ) -> LibraryResult<EffectToken> {
        let def = defs.get(&request.definition).ok_or_else(|| {
            LibraryError::MissingDefinition {
                id: request.definition.clone(),
                expected: "effect",
            }
        })?;

        let current_epoch = context.owner_epochs.get(&request.owner).copied().ok_or(
            LibraryError::EffectOwnerDestroyed,
        )?;
        if current_epoch != request.owner_epoch {
            return Err(LibraryError::EffectOwnerDestroyed);
        }

        for capability in &def.required_capabilities {
            if !context.capabilities.contains(capability) {
                return Err(LibraryError::MissingCapability {
                    entry: request.definition.clone(),
                    capability: capability.clone(),
                });
            }
        }

        if let Some(limit) = def.max_instances {
            let live = self
                .instances
                .values()
                .filter(|instance| instance.definition == request.definition)
                .count();
            if live >= limit {
                return Err(LibraryError::EffectLimitReached {
                    definition: request.definition.clone(),
                    limit,
                });
            }
        }

        let token = EffectToken(self.next_token);
        self.next_token += 1;
        let instance = EffectInstance {
            token,
            definition: request.definition,
            owner: request.owner,
            owner_epoch: request.owner_epoch,
            source_machine: request.source_machine,
            source_state: request.source_state,
            source_transition: request.source_transition,
            spawned_at: tick,
        };
        self.instances.insert(token, instance);
        self.by_owner.entry(request.owner).or_default().push(token);
        Ok(token)
    }

    pub fn get(&self, token: EffectToken) -> Option<&EffectInstance> {
        self.instances.get(&token)
    }

    pub fn len(&self) -> usize {
        self.instances.len()
    }

    pub fn is_empty(&self) -> bool {
        self.instances.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = &EffectInstance> {
        self.instances.values()
    }

    pub fn tick(
        &mut self,
        defs: &BTreeMap<LibraryId, Arc<EffectDef>>,
        context: &EffectContext<'_>,
        tick: Tick,
    ) -> Vec<EffectCleanupEvent> {
        let mut due = Vec::new();

        for (token, instance) in &self.instances {
            let def = match defs.get(&instance.definition) {
                Some(def) => def,
                None => {
                    due.push((*token, EffectCleanupReason::SourceStateExited));
                    continue;
                }
            };

            if def.cleanup.contains(&EffectCleanup::OnOwnerDestroyed)
                && !context.owner_epochs.contains_key(&instance.owner)
            {
                due.push((*token, EffectCleanupReason::OwnerDestroyed));
                continue;
            }
            if def.cleanup.contains(&EffectCleanup::OnOwnerEpochChange)
                && context.owner_epochs.get(&instance.owner) != Some(&instance.owner_epoch)
            {
                due.push((*token, EffectCleanupReason::OwnerEpochChanged));
                continue;
            }
            if def.cleanup.contains(&EffectCleanup::OnSourceStateExit) {
                let current = context.states.get(&instance.source_machine);
                if current != Some(&instance.source_state) {
                    due.push((*token, EffectCleanupReason::SourceStateExited));
                    continue;
                }
            }
            for guard in &def.state_guards {
                let found = context.states.get(&guard.machine);
                if found.map_or(true, |state| !guard.states.contains(state)) {
                    due.push((
                        *token,
                        EffectCleanupReason::StateGuardFailed {
                            machine: guard.machine.clone(),
                            found: found.cloned().unwrap_or_else(|| StateId::new("Missing")),
                        },
                    ));
                    break;
                }
            }
            if def.cleanup.contains(&EffectCleanup::OnTtlExpired) {
                if let Some(ttl) = def.ttl_ticks {
                    if tick.0 >= instance.spawned_at.0.saturating_add(u64::from(ttl)) {
                        due.push((*token, EffectCleanupReason::TtlExpired));
                    }
                }
            }
        }

        let mut events = Vec::new();
        for (token, reason) in due {
            if let Some(event) = self.cleanup_token(token, reason, tick) {
                events.push(event);
            }
        }
        events
    }

    /// Cleanup requested by a state definition's `cleanup_effects`. The
    /// definition remains authored data; this only removes live instances.
    pub fn cleanup_definition(
        &mut self,
        definition: &LibraryId,
        tick: Tick,
    ) -> Vec<EffectCleanupEvent> {
        let tokens: Vec<EffectToken> = self
            .instances
            .values()
            .filter(|instance| instance.definition == *definition)
            .map(|instance| instance.token)
            .collect();
        let mut events = Vec::new();
        for token in tokens {
            if let Some(event) =
                self.cleanup_token(token, EffectCleanupReason::SourceStateExited, tick)
            {
                events.push(event);
            }
        }
        events
    }

    pub fn cleanup_owner(
        &mut self,
        owner: Entity,
        tick: Tick,
    ) -> Vec<EffectCleanupEvent> {
        let tokens = self.by_owner.remove(&owner).unwrap_or_default();
        let mut events = Vec::new();
        for token in tokens {
            if let Some(event) =
                self.cleanup_token(token, EffectCleanupReason::OwnerDestroyed, tick)
            {
                events.push(event);
            }
        }
        events
    }

    pub fn cleanup_epoch(
        &mut self,
        owner: Entity,
        epoch: u64,
        tick: Tick,
    ) -> Vec<EffectCleanupEvent> {
        let tokens: Vec<EffectToken> = self
            .instances
            .values()
            .filter(|instance| instance.owner == owner && instance.owner_epoch != epoch)
            .map(|instance| instance.token)
            .collect();
        let mut events = Vec::new();
        for token in tokens {
            if let Some(event) =
                self.cleanup_token(token, EffectCleanupReason::OwnerEpochChanged, tick)
            {
                events.push(event);
            }
        }
        events
    }

    pub fn cleanup_source_state(
        &mut self,
        machine: &LibraryId,
        state: &StateId,
        tick: Tick,
    ) -> Vec<EffectCleanupEvent> {
        let tokens: Vec<EffectToken> = self
            .instances
            .values()
            .filter(|instance| {
                instance.source_machine == *machine && instance.source_state != *state
            })
            .map(|instance| instance.token)
            .collect();
        let mut events = Vec::new();
        for token in tokens {
            if let Some(event) =
                self.cleanup_token(token, EffectCleanupReason::SourceStateExited, tick)
            {
                events.push(event);
            }
        }
        events
    }

    fn cleanup_token(
        &mut self,
        token: EffectToken,
        reason: EffectCleanupReason,
        tick: Tick,
    ) -> Option<EffectCleanupEvent> {
        let instance = self.instances.remove(&token)?;
        if let Some(tokens) = self.by_owner.get_mut(&instance.owner) {
            tokens.retain(|candidate| *candidate != token);
            if tokens.is_empty() {
                self.by_owner.remove(&instance.owner);
            }
        }
        Some(EffectCleanupEvent {
            token,
            definition: instance.definition,
            owner: instance.owner,
            reason,
            tick,
        })
    }
}

impl Default for EffectRuntime {
    fn default() -> Self {
        Self::new()
    }
}

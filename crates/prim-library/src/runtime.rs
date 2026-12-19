//! Bridge from committed action steps into temporary effect instances.
//!
//! The action runtime owns authoritative state. This module only observes
//! committed steps and spawns cleanup-aware effects. It never writes state, and
//! effect failures are reported as data rather than allowed to fault the
//! action machine.

use crate::action::{ActionRuntime, ActionRuntimeStep};
use crate::effect::{
    EffectCleanupEvent, EffectContext, EffectDef, EffectRequest, EffectRuntime, EffectToken,
};
use crate::error::{LibraryError, LibraryResult};
use crate::ids::{Capability, LibraryId, StateId};
use crate::registry::LoadedClass;
use prim_core::{Entity, Tick};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq)]
pub struct EffectSpawnFailure {
    pub definition: LibraryId,
    pub error: LibraryError,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ActionEffectStep {
    pub spawned: Vec<EffectToken>,
    pub cleaned: Vec<EffectCleanupEvent>,
    pub failed: Vec<EffectSpawnFailure>,
}

/// One owner's view of action-driven effects.
///
/// The effect runtime is owned here so owner/epoch cleanup cannot affect
/// another entity's effects. Definitions come from the loaded class and are
/// shared, never copied into the runtime.
pub struct ActionEffectBridge {
    owner: Entity,
    owner_epoch: u64,
    source_machine: LibraryId,
    defs: BTreeMap<LibraryId, Arc<EffectDef>>,
    effects: EffectRuntime,
}

impl ActionEffectBridge {
    pub fn new(
        owner: Entity,
        owner_epoch: u64,
        source_machine: impl Into<LibraryId>,
        defs: BTreeMap<LibraryId, Arc<EffectDef>>,
    ) -> Self {
        Self {
            owner,
            owner_epoch,
            source_machine: source_machine.into(),
            defs,
            effects: EffectRuntime::new(),
        }
    }

    pub fn from_class(owner: Entity, owner_epoch: u64, loaded: &LoadedClass) -> Self {
        Self::new(
            owner,
            owner_epoch,
            loaded.state_machine_id.clone(),
            loaded.effects.clone(),
        )
    }

    pub fn owner(&self) -> Entity {
        self.owner
    }

    pub fn owner_epoch(&self) -> u64 {
        self.owner_epoch
    }

    pub fn source_machine(&self) -> &LibraryId {
        &self.source_machine
    }

    pub fn effects(&self) -> &EffectRuntime {
        &self.effects
    }

    pub fn effects_mut(&mut self) -> &mut EffectRuntime {
        &mut self.effects
    }

    /// Advance the respawn epoch. Already-live instances are cleaned on the
    /// next `apply` or `tick` when their definition requests epoch cleanup.
    pub fn set_owner_epoch(&mut self, epoch: u64) {
        self.owner_epoch = epoch;
    }

    pub fn cleanup_owner(&mut self, tick: Tick) -> Vec<EffectCleanupEvent> {
        self.effects.cleanup_owner(self.owner, tick)
    }

    /// Tick cleanup without spawning. Useful when an owner is idle but its
    /// effects still need TTL or state-guard observation.
    pub fn tick(
        &mut self,
        tick: Tick,
        external_states: &BTreeMap<LibraryId, StateId>,
        capabilities: &BTreeSet<Capability>,
    ) -> Vec<EffectCleanupEvent> {
        let source_state = external_states
            .get(&self.source_machine)
            .cloned()
            .unwrap_or_else(|| StateId::new("Missing"));
        let observed = observed_states(external_states, &self.source_machine, &source_state);
        let owner_epochs = HashMap::from([(self.owner, self.owner_epoch)]);
        let context = EffectContext::new(&observed, &owner_epochs, capabilities);
        self.effects.tick(&self.defs, &context, tick)
    }

    /// Apply one committed action step. Cleanup runs before spawn so a state
    /// transition cannot leave the previous scope's effects alive.
    pub fn apply(
        &mut self,
        runtime: &ActionRuntime,
        step: &ActionRuntimeStep,
        tick: Tick,
        external_states: &BTreeMap<LibraryId, StateId>,
        capabilities: &BTreeSet<Capability>,
    ) -> LibraryResult<ActionEffectStep> {
        let source_state = runtime.state_id().clone();
        let observed = observed_states(external_states, &self.source_machine, &source_state);
        let owner_epochs = HashMap::from([(self.owner, self.owner_epoch)]);
        let context = EffectContext::new(&observed, &owner_epochs, capabilities);

        let mut cleaned = self.effects.tick(&self.defs, &context, tick);
        for definition in &step.state.cleanup_effects {
            cleaned.extend(self.effects.cleanup_definition(definition, tick));
        }

        let mut definitions = BTreeSet::new();
        definitions.extend(step.state.spawn_effects.iter().cloned());
        definitions.extend(step.effects.iter().cloned());

        let transition = runtime.machine().transition_sequence();
        let mut spawned = Vec::new();
        let mut failed = Vec::new();
        for definition in definitions {
            let request = EffectRequest::new(
                definition.clone(),
                self.owner,
                self.owner_epoch,
                self.source_machine.clone(),
                source_state.clone(),
            )
            .from_transition(transition);
            match self.effects.spawn(request, &self.defs, &context, tick) {
                Ok(token) => spawned.push(token),
                Err(error) => failed.push(EffectSpawnFailure { definition, error }),
            }
        }

        Ok(ActionEffectStep {
            spawned,
            cleaned,
            failed,
        })
    }
}

fn observed_states(
    external: &BTreeMap<LibraryId, StateId>,
    machine: &LibraryId,
    current: &StateId,
) -> BTreeMap<LibraryId, StateId> {
    let mut observed = external.clone();
    observed.insert(machine.clone(), current.clone());
    observed
}

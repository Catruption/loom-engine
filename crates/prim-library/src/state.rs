//! Authoritative, event-driven state machines.
//!
//! A `StateMachineInstance` owns exactly one current state. Callers cannot
//! write it. They dispatch events; the machine selects at most one transition
//! per tick, rechecks pure guards before commit, and returns staged effects.

use crate::config::{ConfigLayer, ConfigMap, ConfigValue, ResolvedConfig};
use crate::error::{LibraryError, LibraryResult};
use crate::ids::{Capability, ConfigPath, EventId, LibraryId, StateId};
use prim_core::Tick;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;

pub const DISPATCH_EVENT: &str = "event/dispatched";
pub const TIMEOUT_EVENT: &str = "event/timeout";
pub const FAULT_EVENT: &str = "event/fault";

const MAX_QUEUED_EVENTS: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum StateKind {
    /// Describes how an entity may traverse the state graph.
    Traversal,
    /// Describes an ownership/existence context that traversal states guard on.
    Property,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StateDef {
    pub id: StateId,
    pub kind: StateKind,
    /// Config active while this state is authoritative.
    #[serde(default)]
    pub profile: ConfigMap,
    /// Simulation-tick deadline. Never wall-clock time.
    #[serde(default)]
    pub timeout_ticks: Option<u32>,
    /// Terminal states may intentionally wait forever.
    #[serde(default)]
    pub terminal: bool,
    #[serde(default)]
    pub enter_effects: Vec<LibraryId>,
    #[serde(default)]
    pub exit_effects: Vec<LibraryId>,
    /// Effect definitions that must be cancelled when this state exits.
    #[serde(default)]
    pub cleanup_effects: Vec<LibraryId>,
}

impl StateDef {
    pub fn traversal(id: impl Into<StateId>) -> Self {
        Self {
            id: id.into(),
            kind: StateKind::Traversal,
            profile: ConfigMap::new(),
            timeout_ticks: None,
            terminal: false,
            enter_effects: Vec::new(),
            exit_effects: Vec::new(),
            cleanup_effects: Vec::new(),
        }
    }

    pub fn property(id: impl Into<StateId>) -> Self {
        Self {
            id: id.into(),
            kind: StateKind::Property,
            ..Self::traversal("property")
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum TransitionGuard {
    StateEq {
        machine: LibraryId,
        state: StateId,
    },
    StateNotEq {
        machine: LibraryId,
        state: StateId,
    },
    ConfigBool {
        path: ConfigPath,
        value: bool,
    },
    ConfigI64 {
        path: ConfigPath,
        value: i64,
    },
    ConfigText {
        path: ConfigPath,
        value: String,
    },
    ElapsedAtLeast {
        ticks: u32,
    },
    Capability {
        capability: Capability,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TransitionDef {
    pub event: EventId,
    pub from: StateId,
    pub to: StateId,
    /// Higher priority wins. Ambiguous equal priorities are a load error.
    #[serde(default)]
    pub priority: i32,
    #[serde(default)]
    pub guards: Vec<TransitionGuard>,
    #[serde(default)]
    pub effects: Vec<LibraryId>,
    #[serde(default)]
    pub emitted_events: Vec<EventId>,
}

impl TransitionDef {
    pub fn new(
        event: impl Into<EventId>,
        from: impl Into<StateId>,
        to: impl Into<StateId>,
    ) -> Self {
        Self {
            event: event.into(),
            from: from.into(),
            to: to.into(),
            priority: 0,
            guards: Vec::new(),
            effects: Vec::new(),
            emitted_events: Vec::new(),
        }
    }

    pub fn priority(mut self, priority: i32) -> Self {
        self.priority = priority;
        self
    }

    pub fn guard(mut self, guard: TransitionGuard) -> Self {
        self.guards.push(guard);
        self
    }

    pub fn effect(mut self, effect: impl Into<LibraryId>) -> Self {
        self.effects.push(effect.into());
        self
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StateMachineDef {
    pub id: LibraryId,
    pub initial: StateId,
    #[serde(default)]
    pub states: BTreeMap<StateId, StateDef>,
    #[serde(default)]
    pub transitions: Vec<TransitionDef>,
}

impl StateMachineDef {
    pub fn new(id: impl Into<LibraryId>, initial: impl Into<StateId>) -> Self {
        Self {
            id: id.into(),
            initial: initial.into(),
            states: BTreeMap::new(),
            transitions: Vec::new(),
        }
    }

    pub fn with_state(mut self, state: StateDef) -> Self {
        self.states.insert(state.id.clone(), state);
        self
    }

    pub fn with_transition(mut self, transition: TransitionDef) -> Self {
        self.transitions.push(transition);
        self
    }

    pub fn state(&self, id: &StateId) -> Option<&StateDef> {
        self.states.get(id)
    }

    pub fn validate(&self) -> LibraryResult<()> {
        let initial = self.states.get(&self.initial).ok_or_else(|| {
            LibraryError::UnknownState {
                machine: self.id.clone(),
                state: self.initial.clone(),
            }
        })?;
        let _ = initial;

        let mut priorities: BTreeSet<(StateId, EventId, i32)> = BTreeSet::new();
        let mut outgoing: BTreeSet<StateId> = BTreeSet::new();
        let mut reachable: BTreeSet<StateId> = BTreeSet::from([self.initial.clone()]);
        let mut queue: VecDeque<StateId> = VecDeque::from([self.initial.clone()]);

        while let Some(state) = queue.pop_front() {
            for transition in &self.transitions {
                if transition.from == state && reachable.insert(transition.to.clone()) {
                    queue.push_back(transition.to.clone());
                }
            }
        }

        for (id, _state) in &self.states {
            if !reachable.contains(id) {
                return Err(LibraryError::UnreachableState {
                    machine: self.id.clone(),
                    state: id.clone(),
                });
            }
        }

        for transition in &self.transitions {
            if !self.states.contains_key(&transition.from) {
                return Err(LibraryError::UnknownState {
                    machine: self.id.clone(),
                    state: transition.from.clone(),
                });
            }
            if !self.states.contains_key(&transition.to) {
                return Err(LibraryError::UnknownState {
                    machine: self.id.clone(),
                    state: transition.to.clone(),
                });
            }
            outgoing.insert(transition.from.clone());

            let key = (
                transition.from.clone(),
                transition.event.clone(),
                transition.priority,
            );
            if !priorities.insert(key.clone()) {
                return Err(LibraryError::DuplicateEventPriority {
                    machine: self.id.clone(),
                    state: key.0,
                    event: key.1,
                    priority: key.2,
                });
            }
        }

        // Recheck exits after collecting transitions.
        for (id, state) in &self.states {
            if !state.terminal && state.timeout_ticks.is_none() && !outgoing.contains(id) {
                return Err(LibraryError::StateWithoutExit {
                    machine: self.id.clone(),
                    state: id.clone(),
                });
            }
        }

        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum GuardFailure {
    StateMismatch {
        machine: LibraryId,
        expected: StateId,
        found: StateId,
    },
    ConfigMissing(ConfigPath),
    ConfigMismatch {
        path: ConfigPath,
        expected: &'static str,
        found: &'static str,
    },
    TimeNotElapsed {
        required: u32,
        elapsed: u64,
    },
    MissingCapability(Capability),
}

impl TransitionGuard {
    fn check(
        &self,
        active_config: &ResolvedConfig,
        context: &StateContext<'_>,
        entered_tick: Tick,
        tick: Tick,
    ) -> Result<(), GuardFailure> {
        match self {
            Self::StateEq { machine, state } => {
                let found = context.states.get(machine);
                if found == Some(state) {
                    Ok(())
                } else {
                    Err(GuardFailure::StateMismatch {
                        machine: machine.clone(),
                        expected: state.clone(),
                        found: found.cloned().unwrap_or_else(|| StateId::new("Missing")),
                    })
                }
            }
            Self::StateNotEq { machine, state } => {
                let found = context.states.get(machine);
                if found == Some(state) {
                    Err(GuardFailure::StateMismatch {
                        machine: machine.clone(),
                        expected: StateId::new("not that state"),
                        found: state.clone(),
                    })
                } else {
                    Ok(())
                }
            }
            Self::ConfigBool { path, value } => match active_config.get(path) {
                None => Err(GuardFailure::ConfigMissing(path.clone())),
                Some(ConfigValue::Bool(found)) if found == value => Ok(()),
                Some(found) => Err(GuardFailure::ConfigMismatch {
                    path: path.clone(),
                    expected: "bool",
                    found: found.type_name(),
                }),
            },
            Self::ConfigI64 { path, value } => match active_config.get(path) {
                None => Err(GuardFailure::ConfigMissing(path.clone())),
                Some(ConfigValue::I64(found)) if found == value => Ok(()),
                Some(found) => Err(GuardFailure::ConfigMismatch {
                    path: path.clone(),
                    expected: "i64",
                    found: found.type_name(),
                }),
            },
            Self::ConfigText { path, value } => match active_config.get(path) {
                None => Err(GuardFailure::ConfigMissing(path.clone())),
                Some(ConfigValue::Text(found)) if found == value => Ok(()),
                Some(found) => Err(GuardFailure::ConfigMismatch {
                    path: path.clone(),
                    expected: "text",
                    found: found.type_name(),
                }),
            },
            Self::ElapsedAtLeast { ticks } => {
                let elapsed = tick.0.saturating_sub(entered_tick.0);
                if elapsed >= u64::from(*ticks) {
                    Ok(())
                } else {
                    Err(GuardFailure::TimeNotElapsed {
                        required: *ticks,
                        elapsed,
                    })
                }
            }
            Self::Capability { capability } => {
                if context.capabilities.contains(capability) {
                    Ok(())
                } else {
                    Err(GuardFailure::MissingCapability(capability.clone()))
                }
            }
        }
    }
}

pub struct StateContext<'a> {
    pub config: &'a ResolvedConfig,
    pub states: &'a BTreeMap<LibraryId, StateId>,
    pub capabilities: &'a BTreeSet<Capability>,
}

impl<'a> StateContext<'a> {
    pub fn new(
        config: &'a ResolvedConfig,
        states: &'a BTreeMap<LibraryId, StateId>,
        capabilities: &'a BTreeSet<Capability>,
    ) -> Self {
        Self {
            config,
            states,
            capabilities,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
struct QueuedEvent {
    event: EventId,
    priority: i32,
    sequence: u64,
    payload: ConfigMap,
    source: &'static str,
}

#[derive(Clone, Debug, PartialEq)]
pub enum RejectionReason {
    NoMatchingTransition,
    GuardFailed(Vec<GuardFailure>),
    LowerPriorityTransitionCommitted,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RejectedEvent {
    pub event: EventId,
    pub sequence: u64,
    pub source: &'static str,
    pub reason: RejectionReason,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TransitionRecord {
    pub sequence: u64,
    pub tick: Tick,
    pub from: StateId,
    pub to: StateId,
    pub event: EventId,
    pub priority: i32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct StateMachineStep {
    pub tick: Tick,
    pub transition: Option<TransitionRecord>,
    pub spawn_effects: Vec<LibraryId>,
    pub cleanup_effects: Vec<LibraryId>,
    pub emitted_events: Vec<EventId>,
    pub rejected: Vec<RejectedEvent>,
}

pub struct StateView<'a> {
    def: &'a StateDef,
    config: ResolvedConfig,
}

impl<'a> StateView<'a> {
    pub fn state_id(&self) -> &StateId {
        &self.def.id
    }

    pub fn kind(&self) -> StateKind {
        self.def.kind
    }

    pub fn terminal(&self) -> bool {
        self.def.terminal
    }

    pub fn timeout_ticks(&self) -> Option<u32> {
        self.def.timeout_ticks
    }

    pub fn config(&self) -> &ResolvedConfig {
        &self.config
    }

    pub fn profile(&self) -> &ConfigMap {
        &self.def.profile
    }
}

pub struct StateMachineInstance {
    definition: Arc<StateMachineDef>,
    current: StateId,
    entered_tick: Tick,
    epoch: u64,
    transition_sequence: u64,
    event_sequence: u64,
    queued: Vec<QueuedEvent>,
    history: Vec<TransitionRecord>,
}

struct Candidate {
    transition_index: usize,
    event_index: usize,
    priority: i32,
    event_priority: i32,
    sequence: u64,
}

impl StateMachineInstance {
    pub fn new(definition: Arc<StateMachineDef>) -> LibraryResult<Self> {
        definition.validate()?;
        if !definition.states.contains_key(&definition.initial) {
            return Err(LibraryError::UnknownState {
                machine: definition.id.clone(),
                state: definition.initial.clone(),
            });
        }
        let initial = definition.initial.clone();
        Ok(Self {
            definition,
            current: initial,
            entered_tick: Tick::ZERO,
            epoch: 0,
            transition_sequence: 0,
            event_sequence: 0,
            queued: Vec::new(),
            history: Vec::new(),
        })
    }

    /// Place an authored initial state during construction. This is crate-private
    /// so runtime callers still have no state setter; placement is definition
    /// data, not an event or a gameplay transition.
    pub(crate) fn seed_state(&mut self, state: &StateId, tick: Tick) -> LibraryResult<()> {
        if !self.definition.states.contains_key(state) {
            return Err(LibraryError::UnknownState {
                machine: self.definition.id.clone(),
                state: state.clone(),
            });
        }
        self.current = state.clone();
        self.entered_tick = tick;
        Ok(())
    }

    pub fn definition_id(&self) -> &LibraryId {
        &self.definition.id
    }

    pub fn definition(&self) -> &Arc<StateMachineDef> {
        &self.definition
    }

    pub fn state_id(&self) -> &StateId {
        &self.current
    }

    pub fn entered_tick(&self) -> Tick {
        self.entered_tick
    }

    pub fn epoch(&self) -> u64 {
        self.epoch
    }

    pub fn transition_sequence(&self) -> u64 {
        self.transition_sequence
    }

    pub fn history(&self) -> &[TransitionRecord] {
        &self.history
    }

    pub fn dispatch(&mut self, event: impl Into<EventId>) -> LibraryResult<()> {
        self.dispatch_with_priority(event, 0, ConfigMap::new())
    }

    pub fn dispatch_with_priority(
        &mut self,
        event: impl Into<EventId>,
        priority: i32,
        payload: ConfigMap,
    ) -> LibraryResult<()> {
        let event = event.into();
        if self.queued.len() >= MAX_QUEUED_EVENTS {
            return Err(LibraryError::EventQueueFull {
                machine: self.definition.id.clone(),
                event,
            });
        }
        let sequence = self.next_event_sequence();
        self.queued.push(QueuedEvent {
            event,
            priority,
            sequence,
            payload,
            source: DISPATCH_EVENT,
        });
        Ok(())
    }

    /// Queue an explicit failure event. Definitions should give this a recovery
    /// transition instead of leaving the machine stuck in a nonterminal state.
    pub fn fault(&mut self, reason: impl Into<String>) -> LibraryResult<()> {
        let mut payload = ConfigMap::new();
        payload.insert(ConfigPath::new("reason"), ConfigValue::Text(reason.into()));
        self.dispatch_with_priority(EventId::new(FAULT_EVENT), 1_000, payload)
    }

    pub fn view(&self, base_config: &ResolvedConfig) -> StateView<'_> {
        let def = &self.definition.states[&self.current];
        StateView {
            def,
            config: self.active_config(base_config),
        }
    }

    pub fn step(&mut self, tick: Tick, context: &StateContext<'_>) -> StateMachineStep {
        let mut step = StateMachineStep {
            tick,
            ..StateMachineStep::default()
        };

        let mut events = std::mem::take(&mut self.queued);
        if let Some(timeout) = self.definition.states[&self.current].timeout_ticks {
            if tick.0 >= self.entered_tick.0.saturating_add(u64::from(timeout)) {
                let sequence = self.next_event_sequence();
                events.push(QueuedEvent {
                    event: EventId::new(TIMEOUT_EVENT),
                    priority: i32::MIN,
                    sequence,
                    payload: ConfigMap::new(),
                    source: TIMEOUT_EVENT,
                });
            }
        }

        let active_config = self.active_config(context.config);
        let mut candidates = Vec::new();
        let mut matched_events = BTreeSet::new();
        let mut failures_by_event: BTreeMap<usize, Vec<GuardFailure>> = BTreeMap::new();

        for (event_index, event) in events.iter().enumerate() {
            for (transition_index, transition) in self.definition.transitions.iter().enumerate() {
                if transition.from != self.current || transition.event != event.event {
                    continue;
                }
                matched_events.insert(event_index);
                let mut failures = Vec::new();
                for guard in &transition.guards {
                    if let Err(failure) =
                        guard.check(&active_config, context, self.entered_tick, tick)
                    {
                        failures.push(failure);
                    }
                }
                if failures.is_empty() {
                    candidates.push(Candidate {
                        transition_index,
                        event_index,
                        priority: transition.priority,
                        event_priority: event.priority,
                        sequence: event.sequence,
                    });
                } else {
                    failures_by_event.entry(event_index).or_insert(failures);
                }
            }
        }

        candidates.sort_by(|a, b| {
            b.priority
                .cmp(&a.priority)
                .then(b.event_priority.cmp(&a.event_priority))
                .then(a.transition_index.cmp(&b.transition_index))
                .then(a.sequence.cmp(&b.sequence))
        });

        let mut used_events = BTreeSet::new();
        for candidate in &candidates {
            let transition = &self.definition.transitions[candidate.transition_index];
            let mut recheck_failures = Vec::new();
            for guard in &transition.guards {
                if let Err(failure) = guard.check(&active_config, context, self.entered_tick, tick) {
                    recheck_failures.push(failure);
                }
            }
            if !recheck_failures.is_empty() {
                failures_by_event.insert(candidate.event_index, recheck_failures);
                continue;
            }

            let from = self.definition.states[&self.current].clone();
            let to = self.definition.states[&transition.to].clone();

            for effect in from
                .exit_effects
                .iter()
                .chain(transition.effects.iter())
                .chain(to.enter_effects.iter())
            {
                if !step.spawn_effects.contains(effect) {
                    step.spawn_effects.push(effect.clone());
                }
            }
            step.cleanup_effects = from.cleanup_effects.clone();
            step.emitted_events = transition.emitted_events.clone();

            self.current = transition.to.clone();
            self.entered_tick = tick;
            self.epoch = self.epoch.wrapping_add(1);
            self.transition_sequence += 1;
            let record = TransitionRecord {
                sequence: self.transition_sequence,
                tick,
                from: from.id.clone(),
                to: to.id.clone(),
                event: events[candidate.event_index].event.clone(),
                priority: transition.priority,
            };
            self.history.push(record.clone());
            step.transition = Some(record);
            used_events.insert(candidate.event_index);
            break;
        }

        for (event_index, event) in events.iter().enumerate() {
            if used_events.contains(&event_index) {
                continue;
            }
            let reason = if step.transition.is_some() && matched_events.contains(&event_index) {
                RejectionReason::LowerPriorityTransitionCommitted
            } else {
                match failures_by_event.get(&event_index) {
                    Some(failures) if !failures.is_empty() => {
                        RejectionReason::GuardFailed(failures.clone())
                    }
                    _ => RejectionReason::NoMatchingTransition,
                }
            };
            step.rejected.push(RejectedEvent {
                event: event.event.clone(),
                sequence: event.sequence,
                source: event.source,
                reason,
            });
        }

        step
    }

    fn active_config(&self, base: &ResolvedConfig) -> ResolvedConfig {
        let state = &self.definition.states[&self.current];
        let source = LibraryId::new(format!("{}/state/{}", self.definition.id, state.id));
        base.clone().overlay(&ConfigLayer::new(source, state.profile.clone()))
    }

    fn next_event_sequence(&mut self) -> u64 {
        self.event_sequence += 1;
        self.event_sequence
    }
}

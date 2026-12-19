//! Generic action definitions and the registry-handle-owned action runtime.
//!
//! Sabre is data here. The engine owns the runner, cooldown table, one-current
//! / one-queued policy, and the event bridge into the state machine primitive.

use crate::error::{LibraryError, LibraryResult};
use crate::ids::{ConfigPath, EventId, KeyId, LibraryId, StateId};
use crate::registry::LoadedClass;
use crate::state::{StateContext, StateMachineInstance, StateMachineStep};
use prim_core::Tick;
use prim_input::{KeyboardEvent, KeyState};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

pub const IDLE_STATE: &str = "Idle";
pub const STARTUP_STATE: &str = "Startup";
pub const ACTIVE_STATE: &str = "Active";
pub const FAULTED_STATE: &str = "Faulted";
pub const LAUNCH_EVENT: &str = "action/launch";
pub const INTERRUPT_EVENT: &str = "action/interrupt";
pub const TIMELINE_FINISHED_EVENT: &str = "action/timeline_finished";
pub const STARTUP_FINISHED_EVENT: &str = "action/startup_finished";
pub const RECOVERY_FINISHED_EVENT: &str = "action/recovery_finished";

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct BindingScope {
    pub mode: String,
    pub form: String,
}

impl BindingScope {
    pub fn new(mode: impl Into<String>, form: impl Into<String>) -> Self {
        Self { mode: mode.into(), form: form.into() }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct KeyChord {
    pub first: KeyId,
    pub second: KeyId,
}

impl KeyChord {
    /// Ordered input sequence. Sabre PvE binds use direction vectors, so
    /// `S -> A` and `A -> S` are distinct authored actions.
    pub fn new(first: impl Into<KeyId>, second: impl Into<KeyId>) -> Self {
        Self {
            first: first.into(),
            second: second.into(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyChordBinding {
    pub chord: KeyChord,
    pub action: LibraryId,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BindingLayer {
    pub scope: BindingScope,
    #[serde(default)]
    pub singles: BTreeMap<KeyId, LibraryId>,
    #[serde(default)]
    pub chords: Vec<KeyChordBinding>,
}

impl BindingLayer {
    pub fn new(scope: BindingScope) -> Self {
        Self {
            scope,
            singles: BTreeMap::new(),
            chords: Vec::new(),
        }
    }
}

/// Source-shaped action policy: `true`, a single name, an include list, or an
/// exclude list. `None` is the source's `false` default.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum CancelPolicy {
    #[default]
    None,
    Any,
    Only(LibraryId),
    Include(Vec<LibraryId>),
    Exclude(Vec<LibraryId>),
}

impl CancelPolicy {
    pub fn accepts(&self, action: &LibraryId) -> bool {
        match self {
            Self::None => false,
            Self::Any => true,
            Self::Only(id) => id == action,
            Self::Include(ids) => ids.contains(action),
            Self::Exclude(ids) => !ids.contains(action),
        }
    }
}

/// A timeline-authored policy change. Sabre's `CancelInc` / `CancelExc` frames
/// set both policies; the PvE `opencancelwindow` backend sets only `actionable`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ActionCancel {
    #[serde(default)]
    pub cancel: CancelPolicy,
    #[serde(default)]
    pub actionable: CancelPolicy,
    #[serde(default)]
    pub modes: Vec<String>,
    #[serde(default)]
    pub until_request: bool,
    #[serde(default)]
    pub ticks: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ActionKeyframe {
    pub offset_ticks: u32,
    #[serde(default)]
    pub effects: Vec<LibraryId>,
    #[serde(default)]
    pub events: Vec<EventId>,
    #[serde(default)]
    pub config: crate::config::ConfigMap,
    #[serde(default)]
    pub cancel: Option<ActionCancel>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ActionTimeline {
    #[serde(default)]
    pub startup_ticks: u32,
    #[serde(default)]
    pub duration_ticks: u32,
    #[serde(default)]
    pub keyframes: Vec<ActionKeyframe>,
}

impl ActionTimeline {
    pub fn validate(&self) -> LibraryResult<()> {
        if self.startup_ticks > self.duration_ticks {
            return Err(LibraryError::ConfigTypeMismatch {
                path: ConfigPath::new("timeline.startup_ticks"),
                expected: "startup within duration",
                found: "invalid timeline",
            });
        }
        let mut previous = 0u32;
        for keyframe in &self.keyframes {
            if keyframe.offset_ticks < previous || keyframe.offset_ticks > self.duration_ticks {
                return Err(LibraryError::ConfigTypeMismatch {
                    path: ConfigPath::new("timeline.offset_ticks"),
                    expected: "ordered ticks within timeline duration",
                    found: "invalid keyframe",
                });
            }
            previous = keyframe.offset_ticks;
        }
        Ok(())
    }
}

/// A source-backed alternative inside one authored action.
///
/// Variants keep one bind and one cooldown while allowing form-specific or
/// alternating animation/timeline data. Sabre's `Taunt` uses this: the art form
/// always plays `ItemTaunt`; the aberrant form alternates two source taunts.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ActionVariant {
    pub id: LibraryId,
    #[serde(default)]
    pub form: Option<String>,
    #[serde(default)]
    pub alternate_group: Option<String>,
    #[serde(default)]
    pub attack: Option<LibraryId>,
    #[serde(default)]
    pub animation: Option<LibraryId>,
    #[serde(default)]
    pub timeline: ActionTimeline,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ActionDef {
    pub id: LibraryId,
    #[serde(default)]
    pub attack: Option<LibraryId>,
    #[serde(default)]
    pub animation: Option<LibraryId>,
    #[serde(default)]
    pub cooldown_ticks: Option<u32>,
    #[serde(default = "default_queueable")]
    pub queueable: bool,
    #[serde(default)]
    pub manual_cooldown: bool,
    /// When present, this event is the authored result boundary that arms a
    /// manual cooldown. It keeps result-triggered cooldowns in data instead of
    /// adding action-specific Rust branches.
    #[serde(default)]
    pub cooldown_arm_event: Option<EventId>,
    #[serde(default)]
    pub cancel_policy: CancelPolicy,
    #[serde(default)]
    pub actionable_policy: CancelPolicy,
    #[serde(default)]
    pub timeline: ActionTimeline,
    #[serde(default)]
    pub variants: Vec<ActionVariant>,
    #[serde(default)]
    pub tags: BTreeSet<String>,
    #[serde(default)]
    pub bindings: Vec<BindingLayer>,
    #[serde(default)]
    pub shortcuts: BTreeMap<KeyId, LibraryId>,
}

fn default_queueable() -> bool {
    true
}

impl ActionDef {
    pub fn new(id: impl Into<LibraryId>) -> Self {
        Self {
            id: id.into(),
            attack: None,
            animation: None,
            cooldown_ticks: None,
            queueable: true,
            manual_cooldown: false,
            cooldown_arm_event: None,
            cancel_policy: CancelPolicy::None,
            actionable_policy: CancelPolicy::None,
            timeline: ActionTimeline::default(),
            variants: Vec::new(),
            tags: BTreeSet::new(),
            bindings: Vec::new(),
            shortcuts: BTreeMap::new(),
        }
    }

    pub fn validate(&self) -> LibraryResult<()> {
        self.timeline.validate()?;
        let mut ids = BTreeSet::new();
        for variant in &self.variants {
            variant.timeline.validate()?;
            if !ids.insert(variant.id.clone()) {
                return Err(LibraryError::ConfigTypeMismatch {
                    path: ConfigPath::new(format!("{}.variants", self.id.as_str())),
                    expected: "unique variant ids",
                    found: "duplicate variant id",
                });
            }
        }
        Ok(())
    }

    pub fn event(&self) -> EventId {
        EventId::new(format!("action/{}", self.id))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActionOutcome {
    Launched,
    /// Accepted into the current scope's followup request slot.
    AcceptedFollowup,
    /// Accepted into the runner's one-slot queue.
    Queued,
    RejectedCooldown,
    RejectedBusy,
    RejectedUnknown,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ActionRequest {
    pub action: LibraryId,
    pub tick: Tick,
    pub sequence: u64,
    pub outcome: ActionOutcome,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ActionRuntimeStep {
    pub state: StateMachineStep,
    pub effects: Vec<LibraryId>,
    pub events: Vec<EventId>,
    pub configs: Vec<crate::config::ConfigMap>,
    pub launched: Option<LibraryId>,
    pub variant: Option<LibraryId>,
    pub queued_consumed: Option<LibraryId>,
    pub followup_consumed: Option<LibraryId>,
    pub policies_changed: Vec<ActionCancel>,
}

#[derive(Clone, Debug, PartialEq)]
struct QueuedAction {
    action: LibraryId,
    expires_tick: Tick,
    sequence: u64,
}

#[derive(Clone, Debug, PartialEq)]
struct CurrentAction {
    action: LibraryId,
    variant: Option<LibraryId>,
    started_tick: Tick,
    next_keyframe: usize,
    startup_dispatched: bool,
    finish_dispatched: bool,
}

pub struct ActionRuntime {
    loaded: LoadedClass,
    machine: StateMachineInstance,
    mode: String,
    form: String,
    forms: Vec<String>,
    tick_rate: u32,
    cooldown_ready: BTreeMap<LibraryId, Tick>,
    queued: Option<QueuedAction>,
    pending: Option<LibraryId>,
    pending_variant: Option<LibraryId>,
    pending_after_interrupt: Option<LibraryId>,
    current: Option<CurrentAction>,
    cancel_policy: CancelPolicy,
    actionable_policy: CancelPolicy,
    policy_deadline: Option<Tick>,
    policy_until_request: bool,
    followup: Option<LibraryId>,
    followup_sequence: u64,
    variant_counters: BTreeMap<String, usize>,
    held: BTreeSet<KeyId>,
    chord_modifier: KeyId,
    chord_directions: Vec<KeyId>,
    chord_deadline: Option<Tick>,
    sequence: u64,
}

impl ActionRuntime {
    pub fn new(loaded: LoadedClass) -> LibraryResult<Self> {
        Self::with_tick_rate(loaded, 60)
    }

    pub fn with_tick_rate(loaded: LoadedClass, tick_rate: u32) -> LibraryResult<Self> {
        assert!(tick_rate > 0, "action tick rate must be positive");
        let machine = loaded.new_machine()?;
        let mode = loaded
            .config
            .text("mode.default")
            .ok()
            .flatten()
            .unwrap_or("PvP")
            .to_string();
        let form = loaded
            .config
            .text("form.default")
            .ok()
            .flatten()
            .unwrap_or("art")
            .to_string();
        let chord_modifier = loaded
            .config
            .text("input.chord.modifier")
            .ok()
            .flatten()
            .or_else(|| loaded.config.text("input.mouse.primary").ok().flatten())
            .unwrap_or("mouse.M1")
            .to_string();
        let mut forms = Vec::new();
        for index in 0..64 {
            let path = ConfigPath::new(format!("forms.{index}"));
            match loaded.config.text(path.as_str()).ok().flatten() {
                Some(name) => forms.push(name.to_string()),
                None => break,
            }
        }
        if forms.is_empty() {
            forms.push(form.clone());
        }
        Ok(Self {
            loaded,
            machine,
            mode,
            form,
            forms,
            tick_rate,
            cooldown_ready: BTreeMap::new(),
            queued: None,
            pending: None,
            pending_variant: None,
            pending_after_interrupt: None,
            current: None,
            cancel_policy: CancelPolicy::None,
            actionable_policy: CancelPolicy::None,
            policy_deadline: None,
            policy_until_request: false,
            followup: None,
            followup_sequence: 0,
            variant_counters: BTreeMap::new(),
            held: BTreeSet::new(),
            chord_modifier: KeyId::new(chord_modifier),
            chord_directions: Vec::new(),
            chord_deadline: None,
            sequence: 0,
        })
    }

    pub fn loaded(&self) -> &LoadedClass {
        &self.loaded
    }

    pub fn machine(&self) -> &StateMachineInstance {
        &self.machine
    }

    pub fn state_id(&self) -> &StateId {
        self.machine.state_id()
    }

    pub fn mode(&self) -> &str {
        &self.mode
    }

    pub fn form(&self) -> &str {
        &self.form
    }

    pub fn set_mode(&mut self, mode: impl Into<String>) {
        self.mode = mode.into();
        self.reset_chord();
    }

    pub fn set_form(&mut self, form: impl Into<String>) {
        self.form = form.into();
        self.reset_chord();
    }

    pub fn toggle_form(&mut self) {
        if self.forms.len() < 2 {
            return;
        }
        let current = self
            .forms
            .iter()
            .position(|form| form == &self.form)
            .unwrap_or(0);
        self.form = self.forms[(current + 1) % self.forms.len()].clone();
        self.reset_chord();
    }

    pub fn current_action(&self) -> Option<&LibraryId> {
        self.current.as_ref().map(|current| &current.action)
    }

    pub fn current_variant(&self) -> Option<&LibraryId> {
        self.current
            .as_ref()
            .and_then(|current| current.variant.as_ref())
    }

    pub fn current_variant_def(&self) -> Option<&ActionVariant> {
        let current = self.current.as_ref()?;
        let definition = self.loaded.actions.get(&current.action)?;
        current
            .variant
            .as_ref()
            .and_then(|id| definition.variants.iter().find(|variant| &variant.id == id))
    }

    pub fn queued_action(&self) -> Option<&LibraryId> {
        self.queued.as_ref().map(|queued| &queued.action)
    }

    pub fn observe_keyboard(
        &mut self,
        event: &KeyboardEvent,
        tick: Tick,
    ) -> LibraryResult<Option<ActionRequest>> {
        if event.repeat {
            return Ok(None);
        }
        let key = KeyId::new(event.physical.as_str());
        match event.state {
            KeyState::Pressed => self.press(key, tick),
            KeyState::Released => {
                self.release(key);
                Ok(None)
            }
        }
    }

    pub fn press(
        &mut self,
        key: impl Into<KeyId>,
        tick: Tick,
    ) -> LibraryResult<Option<ActionRequest>> {
        let key = key.into();
        if !self.held.insert(key.clone()) {
            return Ok(None);
        }

        let single = self.resolve_single(&key);
        if key == self.chord_modifier {
            self.begin_chord();
            return match single {
                Some(action) => self.request_bound(action, &key, tick).map(Some),
                None => Ok(None),
            };
        }

        self.expire_chord(tick);
        if self.held.contains(&self.chord_modifier) && self.is_chord_key(&key) {
            self.chord_directions.push(key.clone());
            if self.chord_directions.len() == 1 {
                self.chord_deadline = Some(Tick(tick.0.saturating_add(self.chord_reset_ticks())));
                return Ok(None);
            }
            let first = self.chord_directions[0].clone();
            let second = self.chord_directions[1].clone();
            self.reset_chord();
            if let Some(action) = self.resolve_chord(&first, &second) {
                return self.request_bound(action, &key, tick).map(Some);
            }
            return Ok(None);
        }

        match single {
            Some(action) => self.request_bound(action, &key, tick).map(Some),
            None => Ok(None),
        }
    }

    pub fn release(&mut self, key: impl Into<KeyId>) {
        let key = key.into();
        if key == self.chord_modifier {
            self.reset_chord();
        }
        self.held.remove(&key);
    }

    pub fn request_action(
        &mut self,
        action: impl Into<LibraryId>,
        tick: Tick,
    ) -> LibraryResult<ActionRequest> {
        let action = action.into();
        self.sequence += 1;
        let sequence = self.sequence;
        let definition = match self.loaded.actions.get(&action) {
            Some(definition) => definition.clone(),
            None => {
                return Ok(ActionRequest {
                    action,
                    tick,
                    sequence,
                    outcome: ActionOutcome::RejectedUnknown,
                })
            }
        };

        if self.machine.state_id().as_str() != IDLE_STATE || self.pending.is_some() {
            // Source `ActionRunner:request`: a live scope whose CancelInc /
            // CancelExc window accepts this action cancels immediately.
            if self.cancel_policy.accepts(&action) && self.cooldown_ready(&action, tick) {
                return self.request_force_shortcut(definition.id.clone(), tick);
            }
            // Otherwise the scope can accept one followup request through its
            // actionable policy before the runner queue is consulted.
            if self.actionable_policy.accepts(&action)
                && self.followup.is_none()
                && self.cooldown_ready(&action, tick)
            {
                self.followup = Some(definition.id.clone());
                self.followup_sequence = sequence;
                return Ok(ActionRequest {
                    action: definition.id.clone(),
                    tick,
                    sequence,
                    outcome: ActionOutcome::AcceptedFollowup,
                });
            }
            if !definition.queueable {
                return Ok(ActionRequest {
                    action,
                    tick,
                    sequence,
                    outcome: ActionOutcome::RejectedBusy,
                });
            }
            self.queued = Some(QueuedAction {
                action,
                expires_tick: Tick(tick.0.saturating_add(self.queue_window_ticks())),
                sequence,
            });
            return Ok(ActionRequest {
                action: definition.id.clone(),
                tick,
                sequence,
                outcome: ActionOutcome::Queued,
            });
        }

        if !self.cooldown_ready(&definition.id, tick) {
            return Ok(ActionRequest {
                action,
                tick,
                sequence,
                outcome: ActionOutcome::RejectedCooldown,
            });
        }

        let variant = self.select_variant(&definition);
        self.pending = Some(definition.id.clone());
        self.pending_variant = variant;
        self.machine.dispatch(EventId::new(LAUNCH_EVENT))?;
        Ok(ActionRequest {
            action: definition.id.clone(),
            tick,
            sequence,
            outcome: ActionOutcome::Launched,
        })
    }

    /// Abort the current scope. The state machine decides whether the
    /// interrupt commits; the runtime only clears scope data after commit.
    pub fn interrupt(&mut self) -> LibraryResult<()> {
        self.machine.dispatch(EventId::new(INTERRUPT_EVENT))
    }

    /// Queue an explicit failure event. Definitions must provide a `Faulted`
    /// exit so a failed action cannot become a softlock.
    pub fn fault(&mut self, reason: impl Into<String>) -> LibraryResult<()> {
        self.machine.fault(reason)
    }

    /// Source cooldown key: `definition.attack or actionName`. Actions that
    /// share an attack also share a cooldown.
    pub fn cooldown_key(&self, action: &LibraryId) -> LibraryId {
        self.loaded
            .actions
            .get(action)
            .and_then(|definition| definition.attack.clone())
            .unwrap_or_else(|| action.clone())
    }

    pub fn cooldown_ready_at(&self, action: &LibraryId) -> Option<Tick> {
        self.cooldown_ready.get(&self.cooldown_key(action)).copied()
    }

    /// Arm a manual cooldown explicitly. Sabre arms `SalvoMisery` only when the
    /// marked followup lands; automatic arming at launch is disabled for it.
    pub fn arm_cooldown(
        &mut self,
        action: impl Into<LibraryId>,
        tick: Tick,
    ) -> LibraryResult<()> {
        let action = action.into();
        let definition = self
            .loaded
            .actions
            .get(&action)
            .ok_or_else(|| LibraryError::MissingAction {
                class: self.loaded.class_id.clone(),
                action,
            })?;
        if let Some(cooldown) = definition.cooldown_ticks {
            let key = self.cooldown_key(&definition.id);
            self.cooldown_ready
                .insert(key, Tick(tick.0.saturating_add(u64::from(cooldown))));
        }
        Ok(())
    }

    /// Arm every manual-cooldown action whose authored result event fired.
    /// The event is supplied by the owning effect/hit-resolution layer; this
    /// runtime only applies the generic data rule and never names a game action.
    pub fn observe_cooldown_event(&mut self, event: &EventId, tick: Tick) -> Vec<LibraryId> {
        let definitions: Vec<_> = self
            .loaded
            .actions
            .values()
            .filter(|definition| {
                definition.manual_cooldown
                    && definition.cooldown_arm_event.as_ref() == Some(event)
            })
            .cloned()
            .collect();
        let mut armed = Vec::new();
        for definition in definitions {
            if let Some(cooldown) = definition.cooldown_ticks {
                let key = self.cooldown_key(&definition.id);
                self.cooldown_ready
                    .insert(key, Tick(tick.0.saturating_add(u64::from(cooldown))));
                armed.push(definition.id.clone());
            }
        }
        armed
    }

    pub fn cancel_policy(&self) -> &CancelPolicy {
        &self.cancel_policy
    }

    pub fn actionable_policy(&self) -> &CancelPolicy {
        &self.actionable_policy
    }

    pub fn step(
        &mut self,
        tick: Tick,
        external_states: &BTreeMap<LibraryId, StateId>,
        capabilities: &BTreeSet<crate::ids::Capability>,
    ) -> LibraryResult<ActionRuntimeStep> {
        let context = StateContext::new(&self.loaded.config, external_states, capabilities);
        let state = self.machine.step(tick, &context);
        let mut result = ActionRuntimeStep {
            state,
            ..ActionRuntimeStep::default()
        };

        if let Some(transition) = &result.state.transition {
            match transition.to.as_str() {
                STARTUP_STATE => {
                    if let Some(action) = self.pending.take() {
                        let variant = self.pending_variant.take();
                        if let Some(definition) = self.loaded.actions.get(&action) {
                            if !definition.manual_cooldown {
                                if let Some(cooldown) = definition.cooldown_ticks {
                                    let key = definition
                                        .attack
                                        .clone()
                                        .unwrap_or_else(|| definition.id.clone());
                                    self.cooldown_ready
                                        .insert(key, Tick(tick.0.saturating_add(u64::from(cooldown))));
                                }
                            }
                            self.cancel_policy = definition.cancel_policy.clone();
                            self.actionable_policy = definition.actionable_policy.clone();
                        }
                        self.policy_deadline = None;
                        self.policy_until_request = false;
                        self.followup = None;
                        result.launched = Some(action.clone());
                        result.variant = variant.clone();
                        self.current = Some(CurrentAction {
                            action,
                            variant,
                            started_tick: tick,
                            next_keyframe: 0,
                            startup_dispatched: false,
                            finish_dispatched: false,
                        });
                    }
                }
                IDLE_STATE => {
                    self.current = None;
                    self.pending = None;
                    self.pending_variant = None;
                    self.cancel_policy = CancelPolicy::None;
                    self.actionable_policy = CancelPolicy::None;
                    self.policy_deadline = None;
                    self.policy_until_request = false;
                    let followup = self.followup.take();
                    if let Some(action) = self.pending_after_interrupt.take() {
                        if let Some(definition) = self.loaded.actions.get(&action).cloned() {
                            let variant = self.select_variant(&definition);
                            self.pending = Some(action);
                            self.pending_variant = variant;
                            self.machine.dispatch(EventId::new(LAUNCH_EVENT))?;
                        }
                    } else if let Some(action) = followup {
                        if let Some(definition) = self.loaded.actions.get(&action).cloned() {
                            if self.cooldown_ready(&definition.id, tick) {
                                let variant = self.select_variant(&definition);
                                self.pending = Some(action.clone());
                                self.pending_variant = variant;
                                self.machine.dispatch(EventId::new(LAUNCH_EVENT))?;
                                result.followup_consumed = Some(action);
                            }
                        }
                    }
                }
                FAULTED_STATE => {
                    self.current = None;
                    self.pending = None;
                    self.pending_variant = None;
                    self.pending_after_interrupt = None;
                    self.followup = None;
                    self.cancel_policy = CancelPolicy::None;
                    self.actionable_policy = CancelPolicy::None;
                    self.policy_deadline = None;
                    self.policy_until_request = false;
                }
                _ => {}
            }
        }

        let mut startup_event = None;
        let mut finish_event = None;
        let mut cancel_changes = Vec::new();
        if let Some(current) = self.current.as_mut() {
            if let Some(definition) = self.loaded.actions.get(&current.action).cloned() {
                let variant_id = current.variant.clone();
                let timeline = variant_id
                    .as_ref()
                    .and_then(|id| definition.variants.iter().find(|variant| &variant.id == id))
                    .map(|variant| &variant.timeline)
                    .unwrap_or(&definition.timeline);
                let elapsed = tick.0.saturating_sub(current.started_tick.0);
                while current.next_keyframe < timeline.keyframes.len() {
                    let keyframe = &timeline.keyframes[current.next_keyframe];
                    if u64::from(keyframe.offset_ticks) > elapsed {
                        break;
                    }
                    result.effects.extend(keyframe.effects.iter().cloned());
                    result.events.extend(keyframe.events.iter().cloned());
                    result.configs.push(keyframe.config.clone());
                    if let Some(change) = &keyframe.cancel {
                        if change.modes.is_empty() || change.modes.iter().any(|mode| mode == &self.mode) {
                            cancel_changes.push(change.clone());
                        }
                    }
                    current.next_keyframe += 1;
                }
                if !current.startup_dispatched
                    && elapsed >= u64::from(timeline.startup_ticks)
                    && self.machine.state_id().as_str() == STARTUP_STATE
                {
                    current.startup_dispatched = true;
                    startup_event = Some(EventId::new(STARTUP_FINISHED_EVENT));
                }
                if !current.finish_dispatched
                    && elapsed >= u64::from(timeline.duration_ticks)
                    && self.machine.state_id().as_str() == ACTIVE_STATE
                {
                    current.finish_dispatched = true;
                    finish_event = Some(EventId::new(TIMELINE_FINISHED_EVENT));
                }
            }
        }
        for change in &cancel_changes {
            self.cancel_policy = change.cancel.clone();
            self.actionable_policy = change.actionable.clone();
            self.policy_deadline = change.ticks.map(|ticks| Tick(tick.0.saturating_add(u64::from(ticks))));
            self.policy_until_request = change.until_request;
            result.policies_changed.push(change.clone());
        }
        if self
            .policy_deadline
            .is_some_and(|deadline| tick >= deadline)
        {
            self.reset_policies();
        }
        if self.policy_until_request && self.followup.is_some() {
            self.reset_policies();
        }

        if let Some(event) = startup_event {
            self.machine.dispatch(event)?;
        }
        if let Some(event) = finish_event {
            self.machine.dispatch(event)?;
        }

        if self.machine.state_id().as_str() == IDLE_STATE
            && self.current.is_none()
            && self.pending.is_none()
        {
            if let Some(queued) = self.queued.take() {
                if queued.expires_tick >= tick {
                    let request = self.request_action(queued.action.clone(), tick)?;
                    if request.outcome == ActionOutcome::Launched {
                        result.queued_consumed = Some(queued.action);
                    }
                }
            }
        }

        Ok(result)
    }

    fn select_variant(&mut self, definition: &ActionDef) -> Option<LibraryId> {
        if definition.variants.is_empty() {
            return None;
        }
        let mut matching: Vec<&ActionVariant> = definition
            .variants
            .iter()
            .filter(|variant| {
                variant
                    .form
                    .as_ref()
                    .map_or(true, |form| form == &self.form)
            })
            .collect();
        if matching.is_empty() {
            return None;
        }
        let explicit: Vec<&ActionVariant> = matching
            .iter()
            .copied()
            .filter(|variant| variant.form.is_some())
            .collect();
        if !explicit.is_empty() {
            matching = explicit;
        }

        let mut groups: BTreeMap<String, Vec<&ActionVariant>> = BTreeMap::new();
        for variant in &matching {
            let key = variant
                .alternate_group
                .clone()
                .unwrap_or_else(|| variant.id.as_str().to_string());
            groups.entry(key).or_default().push(*variant);
        }

        let mut chosen = None;
        for group in groups.values() {
            if group.len() < 2 {
                continue;
            }
            let key = group[0]
                .alternate_group
                .clone()
                .unwrap_or_else(|| group[0].id.as_str().to_string());
            let counter = self.variant_counters.entry(key).or_insert(0);
            let index = *counter % group.len();
            *counter = index + 1;
            chosen = Some(group[index]);
            break;
        }
        chosen
            .or_else(|| matching.first().copied())
            .map(|variant| variant.id.clone())
    }

    /// Source-shaped resolution: while the bound action is active or cooling,
    /// its static shortcut table may redirect the same input to a fallback.
    /// A fallback from the active scope force-interrupts the current action.
    fn resolve_input_action(
        &self,
        base: LibraryId,
        key: &KeyId,
        tick: Tick,
    ) -> Option<(LibraryId, bool)> {
        let definition = self.loaded.actions.get(&base)?;
        let active = self
            .current
            .as_ref()
            .is_some_and(|current| current.action == base);
        let cooling = !self.cooldown_ready(&base, tick);
        if !active && !cooling {
            return Some((base, false));
        }

        let fallback = definition.shortcuts.get(key).cloned();
        if let Some(fallback) = fallback {
            let target = self.loaded.actions.get(&fallback)?;
            if !self.cooldown_ready(&target.id, tick) {
                return None;
            }
            return Some((target.id.clone(), active));
        }
        if active {
            Some((base, false))
        } else {
            None
        }
    }

    fn request_bound(
        &mut self,
        base: LibraryId,
        key: &KeyId,
        tick: Tick,
    ) -> LibraryResult<ActionRequest> {
        match self.resolve_input_action(base.clone(), key, tick) {
            Some((action, true)) => self.request_force_shortcut(action, tick),
            Some((action, false)) => self.request_action(action, tick),
            None => {
                self.sequence += 1;
                Ok(ActionRequest {
                    action: base,
                    tick,
                    sequence: self.sequence,
                    outcome: ActionOutcome::RejectedCooldown,
                })
            }
        }
    }

    fn request_force_shortcut(
        &mut self,
        action: LibraryId,
        tick: Tick,
    ) -> LibraryResult<ActionRequest> {
        self.sequence += 1;
        let sequence = self.sequence;
        let definition = match self.loaded.actions.get(&action) {
            Some(definition) => definition.clone(),
            None => {
                return Ok(ActionRequest {
                    action,
                    tick,
                    sequence,
                    outcome: ActionOutcome::RejectedUnknown,
                })
            }
        };
        if !self.cooldown_ready(&definition.id, tick) {
            return Ok(ActionRequest {
                action,
                tick,
                sequence,
                outcome: ActionOutcome::RejectedCooldown,
            });
        }
        self.queued = None;
        self.followup = None;
        self.pending_after_interrupt = Some(definition.id.clone());
        self.machine.dispatch(EventId::new(INTERRUPT_EVENT))?;
        Ok(ActionRequest {
            action: definition.id.clone(),
            tick,
            sequence,
            outcome: ActionOutcome::Launched,
        })
    }

    fn begin_chord(&mut self) {
        self.chord_directions.clear();
        self.chord_deadline = None;
    }

    fn reset_chord(&mut self) {
        self.chord_directions.clear();
        self.chord_deadline = None;
    }

    fn expire_chord(&mut self, tick: Tick) {
        let expired = self
            .chord_deadline
            .map_or(false, |deadline| tick > deadline);
        if expired {
            self.reset_chord();
        }
    }

    fn chord_reset_ticks(&self) -> u64 {
        let paths = [
            ConfigPath::new(format!("modes.{}.vectorInput.reset_timeout", self.mode)),
            ConfigPath::new("modes.PvE.vectorInput.reset_timeout"),
        ];
        let seconds = paths
            .iter()
            .find_map(|path| self.loaded.config.f64(path.as_str()).ok().flatten())
            .unwrap_or(0.6);
        (seconds * f64::from(self.tick_rate)).round().max(0.0) as u64
    }

    fn is_chord_key(&self, key: &KeyId) -> bool {
        let scope = BindingScope::new(self.mode.as_str(), self.form.as_str());
        self.loaded
            .actions
            .values()
            .flat_map(|definition| definition.bindings.iter())
            .any(|layer| {
                layer.scope == scope
                    && layer.chords.iter().any(|binding| {
                        binding.chord.first == *key || binding.chord.second == *key
                    })
            })
    }

    fn resolve_chord(&self, first: &KeyId, second: &KeyId) -> Option<LibraryId> {
        let scope = BindingScope::new(self.mode.as_str(), self.form.as_str());
        for definition in self.loaded.actions.values() {
            for layer in &definition.bindings {
                if layer.scope != scope {
                    continue;
                }
                for binding in &layer.chords {
                    if binding.chord.first == *first && binding.chord.second == *second {
                        return Some(binding.action.clone());
                    }
                }
            }
        }
        None
    }

    fn resolve_single(&self, key: &KeyId) -> Option<LibraryId> {
        let scope = BindingScope::new(self.mode.as_str(), self.form.as_str());
        for definition in self.loaded.actions.values() {
            for layer in &definition.bindings {
                if layer.scope == scope {
                    if let Some(action) = layer.singles.get(key) {
                        return Some(action.clone());
                    }
                }
            }
        }
        None
    }

    fn cooldown_ready(&self, action: &LibraryId, tick: Tick) -> bool {
        let key = self.cooldown_key(action);
        self.cooldown_ready
            .get(&key)
            .map_or(true, |ready| tick >= *ready)
    }

    fn reset_policies(&mut self) {
        if let Some(current) = self.current.as_ref() {
            if let Some(definition) = self.loaded.actions.get(&current.action) {
                self.cancel_policy = definition.cancel_policy.clone();
                self.actionable_policy = definition.actionable_policy.clone();
            }
        } else {
            self.cancel_policy = CancelPolicy::None;
            self.actionable_policy = CancelPolicy::None;
        }
        self.policy_deadline = None;
        self.policy_until_request = false;
    }

    fn queue_window_ticks(&self) -> u64 {
        let paths = [
            ConfigPath::new(format!("modes.{}.queue_window", self.mode)),
            ConfigPath::new("queue_window"),
        ];
        let seconds = paths
            .iter()
            .find_map(|path| self.loaded.config.f64(path.as_str()).ok().flatten())
            .unwrap_or(0.4);
        (seconds * f64::from(self.tick_rate)).round().max(0.0) as u64
    }
}

pub fn action_defs(loaded: &LoadedClass) -> Vec<Arc<ActionDef>> {
    loaded.actions.values().cloned().collect()
}

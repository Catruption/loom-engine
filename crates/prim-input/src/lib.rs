//! Device-independent, timestamped input streams.
//!
//! Platform adapters turn keyboard, pointer, touch, controller, or remote
//! packets into named actions. Streams can be assigned to any entity; this
//! crate does not define a privileged Player or Vehicle controller.

use prim_core::{Entity, Tick};
use prim_math::{Vec2, Vec3};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct InputStreamId(pub u64);

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ActionId(String);

impl ActionId {
    pub fn new(value: impl Into<String>) -> Result<Self, InputError> {
        let value = value.into();
        if value.trim().is_empty() {
            return Err(InputError::EmptyActionId);
        }
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum InputValue {
    Digital(bool),
    Scalar(f32),
    Vector2(Vec2),
    Vector3(Vec3),
}

impl InputValue {
    fn is_finite(self) -> bool {
        match self {
            Self::Digital(_) => true,
            Self::Scalar(value) => value.is_finite(),
            Self::Vector2(value) => value.is_finite(),
            Self::Vector3(value) => value.is_finite(),
        }
    }
}

/// Stable physical position identity for a keyboard key. Platform adapters
/// should normalize standard keys to a layout-independent code and may use a
/// namespaced native ID for unusual keys.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PhysicalKeyId(String);

impl PhysicalKeyId {
    pub fn new(value: impl Into<String>) -> Result<Self, InputError> {
        let value = value.into();
        if value.trim().is_empty() {
            return Err(InputError::EmptyPhysicalKeyId);
        }
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The current layout's display label for a physical key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KeyLabel {
    Character(String),
    Named(String),
    /// A dead key used to compose a character; `None` means the platform did
    /// not provide a printable hint for it.
    Dead(Option<char>),
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyState {
    Pressed,
    Released,
}

/// A platform adapter supplies both identities from the same native event:
/// `physical` stays stable across layouts, while `label` reflects the active
/// layout and is used only for display.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyboardEvent {
    pub physical: PhysicalKeyId,
    pub label: KeyLabel,
    pub state: KeyState,
    pub repeat: bool,
}

/// Physical-key bindings with layout-sensitive labels.
#[derive(Clone, Debug, Default)]
pub struct KeyboardBindings {
    bindings: BTreeMap<PhysicalKeyId, ActionId>,
    labels: BTreeMap<PhysicalKeyId, KeyLabel>,
    pressed: BTreeSet<PhysicalKeyId>,
}

impl KeyboardBindings {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn bind(
        &mut self,
        physical: PhysicalKeyId,
        action: ActionId,
    ) -> Option<ActionId> {
        self.bindings.insert(physical, action)
    }

    pub fn unbind(&mut self, physical: &PhysicalKeyId) -> Option<ActionId> {
        self.pressed.remove(physical);
        self.labels.remove(physical);
        self.bindings.remove(physical)
    }

    pub fn observe(&mut self, event: KeyboardEvent) {
        self.labels.insert(event.physical.clone(), event.label);
        match event.state {
            KeyState::Pressed => {
                self.pressed.insert(event.physical);
            }
            KeyState::Released => {
                self.pressed.remove(&event.physical);
            }
        }
    }

    /// Update a label when the platform adapter detects a keyboard-layout
    /// change, even if the physical key has not been pressed since the change.
    pub fn set_layout_label(&mut self, physical: PhysicalKeyId, label: KeyLabel) {
        self.labels.insert(physical, label);
    }

    pub fn label(&self, physical: &PhysicalKeyId) -> Option<&KeyLabel> {
        self.labels.get(physical)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&PhysicalKeyId, &ActionId, Option<&KeyLabel>)> {
        self.bindings
            .iter()
            .map(|(physical, action)| (physical, action, self.labels.get(physical)))
    }

    /// Clear held-key state after focus loss or device disconnection.
    pub fn release_all(&mut self) {
        self.pressed.clear();
    }

    pub fn is_down(&self, physical: &PhysicalKeyId) -> bool {
        self.pressed.contains(physical)
    }

    pub fn action_is_down(&self, action: &ActionId) -> bool {
        self.bindings
            .iter()
            .any(|(physical, bound_action)| bound_action == action && self.is_down(physical))
    }

    pub fn frame(&self, tick: Tick, sequence: u64) -> Result<InputFrame, InputError> {
        let mut frame = InputFrame::new(tick, sequence);
        let actions: BTreeSet<_> = self.bindings.values().cloned().collect();
        for action in actions {
            frame.set(
                action.clone(),
                InputValue::Digital(self.action_is_down(&action)),
            )?;
        }
        Ok(frame)
    }
}

/// One stream's complete action state at a simulation tick.
#[derive(Clone, Debug, PartialEq)]
pub struct InputFrame {
    pub tick: Tick,
    pub sequence: u64,
    actions: BTreeMap<ActionId, InputValue>,
}

impl InputFrame {
    pub fn new(tick: Tick, sequence: u64) -> Self {
        Self {
            tick,
            sequence,
            actions: BTreeMap::new(),
        }
    }

    pub fn set(&mut self, action: ActionId, value: InputValue) -> Result<(), InputError> {
        if !value.is_finite() {
            return Err(InputError::NonFiniteValue(action));
        }
        self.actions.insert(action, value);
        Ok(())
    }

    pub fn get(&self, action: &ActionId) -> Option<InputValue> {
        self.actions.get(action).copied()
    }

    pub fn actions(&self) -> impl Iterator<Item = (&ActionId, InputValue)> {
        self.actions.iter().map(|(id, value)| (id, *value))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct FrameStamp {
    tick: Tick,
    sequence: u64,
}

impl From<&InputFrame> for FrameStamp {
    fn from(frame: &InputFrame) -> Self {
        Self {
            tick: frame.tick,
            sequence: frame.sequence,
        }
    }
}

/// Routes independent input streams to entities and retains each stream's
/// latest accepted frame. Many streams may control one entity, and a stream
/// may be reassigned without changing the entity's type or components.
#[derive(Clone, Debug, Default)]
pub struct InputRouter {
    assignments: BTreeMap<InputStreamId, Entity>,
    frames: BTreeMap<InputStreamId, InputFrame>,
    last_received: BTreeMap<InputStreamId, FrameStamp>,
}

impl InputRouter {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn assign(&mut self, stream: InputStreamId, entity: Entity) {
        if self.assignments.get(&stream) != Some(&entity) {
            self.frames.remove(&stream);
        }
        self.assignments.insert(stream, entity);
    }

    pub fn unassign(&mut self, stream: InputStreamId) -> Option<Entity> {
        self.assignments.remove(&stream)
    }

    pub fn unassign_entity(&mut self, entity: Entity) -> Vec<InputStreamId> {
        let streams: Vec<_> = self
            .assignments
            .iter()
            .filter_map(|(stream, assigned)| (*assigned == entity).then_some(*stream))
            .collect();
        for stream in &streams {
            self.assignments.remove(stream);
        }
        streams
    }

    /// Forget a stream and its frame history completely.
    pub fn remove_stream(&mut self, stream: InputStreamId) {
        self.assignments.remove(&stream);
        self.frames.remove(&stream);
        self.last_received.remove(&stream);
    }

    pub fn owner(&self, stream: InputStreamId) -> Option<Entity> {
        self.assignments.get(&stream).copied()
    }

    pub fn submit(
        &mut self,
        stream: InputStreamId,
        frame: InputFrame,
    ) -> Result<(), InputError> {
        let stamp = FrameStamp::from(&frame);
        if self
            .last_received
            .get(&stream)
            .is_some_and(|last| stamp <= *last)
        {
            return Err(InputError::StaleFrame(stream));
        }
        self.last_received.insert(stream, stamp);
        self.frames.insert(stream, frame);
        Ok(())
    }

    pub fn frame(&self, stream: InputStreamId) -> Option<&InputFrame> {
        self.frames.get(&stream)
    }

    pub fn frames_for(
        &self,
        entity: Entity,
    ) -> impl Iterator<Item = (InputStreamId, &InputFrame)> {
        self.assignments
            .iter()
            .filter(move |(_, assigned)| **assigned == entity)
            .filter_map(|(stream, _)| self.frames.get(stream).map(|frame| (*stream, frame)))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InputError {
    EmptyActionId,
    EmptyPhysicalKeyId,
    NonFiniteValue(ActionId),
    StaleFrame(InputStreamId),
}

impl fmt::Display for InputError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyActionId => write!(f, "input action ID must be non-empty"),
            Self::EmptyPhysicalKeyId => write!(f, "physical key ID must be non-empty"),
            Self::NonFiniteValue(action) => {
                write!(f, "input action {} has a non-finite value", action.as_str())
            }
            Self::StaleFrame(stream) => {
                write!(f, "input frame from stream {} is stale", stream.0)
            }
        }
    }
}

impl std::error::Error for InputError {}

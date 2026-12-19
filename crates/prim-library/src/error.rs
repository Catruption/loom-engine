use crate::ids::{Capability, ConfigPath, EventId, LibraryId, StateId};
use std::fmt;

pub type LibraryResult<T> = Result<T, LibraryError>;

#[derive(Clone, Debug, PartialEq)]
pub enum LibraryError {
    InvalidDocument(String),
    DuplicateEntry(LibraryId),
    UnknownEntry(LibraryId),
    NoClassSelected,
    WrongKind {
        id: LibraryId,
        expected: &'static str,
        found: &'static str,
    },
    MissingDefinition {
        id: LibraryId,
        expected: &'static str,
    },
    MissingCapability {
        entry: LibraryId,
        capability: Capability,
    },
    CapabilityDenied {
        entry: LibraryId,
        capability: Capability,
    },
    MissingReference {
        owner: LibraryId,
        key: ConfigPath,
        target: LibraryId,
    },
    MissingConfig {
        path: ConfigPath,
    },
    ConfigTypeMismatch {
        path: ConfigPath,
        expected: &'static str,
        found: &'static str,
    },
    UnknownState {
        machine: LibraryId,
        state: StateId,
    },
    DuplicateState {
        machine: LibraryId,
        state: StateId,
    },
    UnreachableState {
        machine: LibraryId,
        state: StateId,
    },
    DuplicateEventPriority {
        machine: LibraryId,
        state: StateId,
        event: EventId,
        priority: i32,
    },
    StateWithoutExit {
        machine: LibraryId,
        state: StateId,
    },
    MissingStateMachine {
        class: LibraryId,
        machine: LibraryId,
    },
    MissingEffect {
        class: LibraryId,
        effect: LibraryId,
    },
    MissingAction {
        class: LibraryId,
        action: LibraryId,
    },
    EventQueueFull {
        machine: LibraryId,
        event: EventId,
    },
    UnknownSlot {
        inventory: LibraryId,
        slot: LibraryId,
    },
    ItemNotAllowed {
        inventory: LibraryId,
        slot: LibraryId,
        item: LibraryId,
        capability: Capability,
    },
    InvalidInventoryRequest {
        inventory: LibraryId,
        slot: LibraryId,
        reason: &'static str,
    },
    EmptyText {
        channel: LibraryId,
    },
    TextTooLong {
        channel: LibraryId,
        bytes: usize,
        max: usize,
    },
    UnknownTextCommand {
        channel: LibraryId,
        command: String,
    },
    DuplicateTextCommand {
        channel: LibraryId,
        command: String,
    },
    InvalidTextCommand {
        command: LibraryId,
        reason: &'static str,
    },
    EffectOwnerDestroyed,
    EffectLimitReached {
        definition: LibraryId,
        limit: usize,
    },
}

impl fmt::Display for LibraryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidDocument(message) => write!(f, "invalid library document: {message}"),
            Self::DuplicateEntry(id) => write!(f, "duplicate library entry {id}"),
            Self::UnknownEntry(id) => write!(f, "unknown library entry {id}"),
            Self::NoClassSelected => f.write_str("registry handle has no selected class"),
            Self::WrongKind { id, expected, found } => {
                write!(f, "library entry {id} is {found}, expected {expected}")
            }
            Self::MissingDefinition { id, expected } => {
                write!(f, "library entry {id} is missing a {expected} definition")
            }
            Self::MissingCapability { entry, capability } => {
                write!(f, "{entry} requires missing capability {capability}")
            }
            Self::CapabilityDenied { entry, capability } => {
                write!(f, "registry handle may not load {entry}: capability {capability} was not granted")
            }
            Self::MissingReference { owner, key, target } => {
                write!(f, "{owner} references missing {key} entry {target}")
            }
            Self::MissingConfig { path } => write!(f, "missing config value {path}"),
            Self::ConfigTypeMismatch { path, expected, found } => {
                write!(f, "config {path} expected {expected}, found {found}")
            }
            Self::UnknownState { machine, state } => {
                write!(f, "state machine {machine} has no state {state}")
            }
            Self::DuplicateState { machine, state } => {
                write!(f, "state machine {machine} declares state {state} more than once")
            }
            Self::UnreachableState { machine, state } => {
                write!(f, "state machine {machine} has unreachable state {state}")
            }
            Self::DuplicateEventPriority {
                machine,
                state,
                event,
                priority,
            } => write!(
                f,
                "state machine {machine} state {state} has ambiguous event {event} at priority {priority}"
            ),
            Self::StateWithoutExit { machine, state } => {
                write!(f, "state machine {machine} state {state} has no exit or timeout")
            }
            Self::MissingStateMachine { class, machine } => {
                write!(f, "class {class} requires missing state machine {machine}")
            }
            Self::MissingEffect { class, effect } => {
                write!(f, "class {class} requires missing effect {effect}")
            }
            Self::MissingAction { class, action } => {
                write!(f, "class {class} requires missing action {action}")
            }
            Self::EventQueueFull { machine, event } => {
                write!(f, "state machine {machine} event queue is full while dispatching {event}")
            }
            Self::UnknownSlot { inventory, slot } => {
                write!(f, "inventory {inventory} has no slot {slot}")
            }
            Self::ItemNotAllowed {
                inventory,
                slot,
                item,
                capability,
            } => write!(
                f,
                "inventory {inventory} slot {slot} cannot store {item}: capability {capability} is missing"
            ),
            Self::InvalidInventoryRequest {
                inventory,
                slot,
                reason,
            } => write!(f, "invalid inventory request for {inventory} slot {slot}: {reason}"),
            Self::EmptyText { channel } => write!(f, "text channel {channel} cannot accept empty text"),
            Self::TextTooLong {
                channel,
                bytes,
                max,
            } => write!(
                f,
                "text channel {channel} received {bytes} bytes, limit is {max}"
            ),
            Self::UnknownTextCommand { channel, command } => {
                write!(f, "text channel {channel} has no command {command}")
            }
            Self::DuplicateTextCommand { channel, command } => {
                write!(f, "text channel {channel} already declares command name {command}")
            }
            Self::InvalidTextCommand { command, reason } => {
                write!(f, "text command {command} is invalid: {reason}")
            }
            Self::EffectOwnerDestroyed => f.write_str("effect owner is no longer alive"),
            Self::EffectLimitReached { definition, limit } => {
                write!(f, "effect {definition} reached its instance limit of {limit}")
            }
        }
    }
}

impl std::error::Error for LibraryError {}

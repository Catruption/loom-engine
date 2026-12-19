//! Library-backed definitions and generic logic primitives.
//!
//! This crate is the first small backbone for registry handles, config
//! resolution, state machines, effects, and capability checks. It is
//! deliberately free of game kinds: `class/sabre` is data in a library, not a
//! type in this crate.
//!
//! The important split is:
//!
//! - `FrameworkRegistry` is immutable shared catalog data.
//! - `RegistryHandle` is a per-holder view into that catalog, with selected
//!   config profiles and local overrides.
//! - `LoadedClass` is a resolved view returned by loading a registry entry.
//! - `StateMachineInstance` is authoritative mutable runtime state. Its current
//!   state is read-only to callers and changes only through dispatched events.
//!
//! Nothing here imports, mutates, or replaces the legacy engine paths.

mod action;
mod config;
mod effect;
mod inventory;
mod late;
mod model;
mod prefab;
mod text;
mod runtime;
mod error;
mod ids;
mod registry;
mod state;

pub use action::{
    action_defs, ActionCancel, ActionDef, ActionKeyframe, ActionOutcome, ActionRequest,
    ActionRuntime, ActionRuntimeStep, ActionTimeline, ActionVariant, BindingLayer, BindingScope,
    CancelPolicy, KeyChord, KeyChordBinding, ACTIVE_STATE, FAULTED_STATE, IDLE_STATE,
    INTERRUPT_EVENT, LAUNCH_EVENT, RECOVERY_FINISHED_EVENT, STARTUP_FINISHED_EVENT, STARTUP_STATE,
    TIMELINE_FINISHED_EVENT,
};
pub use config::{
    ConfigKey, ConfigLayer, ConfigMap, ConfigValue, ResolvedConfig, CONFIG_INSTANCE_OVERRIDES,
};
pub use effect::{
    EffectCleanup, EffectCleanupEvent, EffectCleanupReason, EffectContext, EffectDef,
    EffectInstance, EffectRequest, EffectRuntime, EffectToken, StateGuard,
};
pub use inventory::{
    InventoryDef, InventoryInstance, InventorySlotDef, InventoryStep, LoadedInventory,
    LoadedInventorySlot, SlotInventoryStep, EQUIP_EVENT, RECOVER_EVENT, REMOVE_EVENT,
    STORE_EVENT, UNEQUIP_EVENT,
};
pub use model::{LoadedModel, ModelDef, ModelPartDef, ModelShape};
pub use prefab::{LoadedPrefab, PrefabDef};
pub use text::{
    LoadedTextChannel, TextChannelDef, TextCommandDef, TextCommandDispatch, TextMessage,
    TextMessageId, TextRejection, TextRejectionReason, TextRuntime, TextStep, TAG_COMMAND,
    TAG_DIALOGUE, TAG_OBJECT, TAG_SYSTEM, TAG_USER,
};
pub use runtime::{ActionEffectBridge, ActionEffectStep, EffectSpawnFailure};
pub use error::{LibraryError, LibraryResult};
pub use ids::{Capability, ConfigPath, EventId, KeyId, LibraryId, StateId};
pub use late::{lower_late, LateDocument, LatePrimitive, LateValue};
pub use registry::{
    FrameworkRegistry, LibraryDocument, LoadedClass, RegistryDescriptor, RegistryEntry,
    RegistryHandle, RegistryKind,
};
pub use state::{
    GuardFailure, RejectedEvent, RejectionReason, StateContext, StateDef, StateKind,
    StateMachineDef, StateMachineInstance, StateMachineStep, StateView, TransitionDef,
    TransitionGuard, TransitionRecord, DISPATCH_EVENT, FAULT_EVENT, TIMEOUT_EVENT,
};

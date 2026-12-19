//! Timestamped input/state histories, spatial interest management, and wire
//! data for both directions of a shared simulation.
//!
//! This crate stores simulation history, broadphase membership, versioned
//! snapshot diffs with per-connection acknowledgement state, clock samples,
//! and versioned input frames/batches. Shadow lanes and clock offsets are
//! role labels and estimates supplied by the caller. It does not decide which
//! machine is authoritative, open sockets, or how a game corrects clocks and
//! prediction errors.

mod clock;
mod clock_wire;
mod correction;
mod delta;
mod input_wire;
mod relevancy;
mod replay;
mod shadow;

pub use clock::{ClockError, ClockEstimate, ClockSample, ClockWindow};
pub use clock_wire::{
    decode_clock_sample, decode_clock_samples, encode_clock_sample, encode_clock_samples,
    ClockWireError,
};
pub use correction::{
    plan_correction, plan_correction_with_error, pose_error, CorrectionKind, CorrectionPlan,
    CorrectionPolicy,
};
pub use delta::{
    decode_delta, decode_pose, diff, encode_delta, encode_pose, CapabilityChange, CapabilityId,
    read_varint, write_varint, DecodedDelta, DeltaEncoder, DeltaError, RelationChange,
    RelationState, Snapshot, POSE_WIRE_LEN, POSE_POSITION_SCALE,
};
pub use input_wire::{
    decode_input_batch, decode_input_frame, encode_input_batch, encode_input_frame, InputWireError,
};
pub use relevancy::{RelevancyIndex, RelevancyView, ViewDelta};
pub use replay::{
    replay_state, review_claim, ClaimReview, HitClaim, Replay, ReplayError,
};
pub use shadow::{
    reconcile_pose_at, PoseShadowReconciliation, ShadowDifference, ShadowError, ShadowPair,
};

use prim_core::{Entity, Tick};
use prim_input::{InputFrame, InputStreamId};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

/// Ordered input frames retained by stream and simulation tick. Sequence IDs
/// are unique per stream. Packets may arrive late or out of order; tick order,
/// not arrival order, drives replay.
#[derive(Clone, Debug, Default)]
pub struct InputTimeline {
    streams: BTreeMap<InputStreamId, BTreeMap<(Tick, u64), InputFrame>>,
}

impl InputTimeline {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn record(
        &mut self,
        stream: InputStreamId,
        frame: InputFrame,
    ) -> Result<(), TimelineError> {
        let stamp = (frame.tick, frame.sequence);
        let history = self.streams.entry(stream).or_default();
        if history.contains_key(&stamp)
            || history
                .values()
                .any(|existing| existing.sequence == frame.sequence)
        {
            return Err(TimelineError::DuplicateSequence {
                stream,
                sequence: frame.sequence,
            });
        }
        history.insert(stamp, frame);
        Ok(())
    }

    /// Return the highest-sequence frame recorded for exactly this tick.
    pub fn at(&self, stream: InputStreamId, tick: Tick) -> Option<&InputFrame> {
        let history = self.streams.get(&stream)?;
        history
            .range((tick, 0)..=(tick, u64::MAX))
            .next_back()
            .map(|(_, frame)| frame)
    }

    pub fn between(
        &self,
        stream: InputStreamId,
        first: Tick,
        last: Tick,
    ) -> impl Iterator<Item = &InputFrame> {
        self.streams
            .get(&stream)
            .into_iter()
            .flat_map(move |history| {
                history
                    .iter()
                    .filter(move |((tick, _), _)| *tick >= first && *tick <= last)
            })
            .map(|(_, frame)| frame)
    }

    pub fn latest(&self, stream: InputStreamId) -> Option<&InputFrame> {
        self.streams
            .get(&stream)?
            .last_key_value()
            .map(|(_, frame)| frame)
    }

    pub fn discard_before(&mut self, tick: Tick) {
        self.streams.retain(|_, history| {
            history.retain(|(frame_tick, _), _| *frame_tick >= tick);
            !history.is_empty()
        });
    }

    pub fn stream_len(&self, stream: InputStreamId) -> usize {
        self.streams.get(&stream).map_or(0, BTreeMap::len)
    }
}

/// Generic deterministic state snapshots keyed to the same simulation clock.
/// A server can keep authoritative snapshots; a client can keep predicted ones.
#[derive(Clone, Debug)]
pub struct StateHistory<T> {
    states: BTreeMap<Tick, T>,
}

impl<T> Default for StateHistory<T> {
    fn default() -> Self {
        Self {
            states: BTreeMap::new(),
        }
    }
}

impl<T> StateHistory<T> {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn insert(&mut self, tick: Tick, state: T) -> Option<T> {
        self.states.insert(tick, state)
    }

    pub fn at(&self, tick: Tick) -> Option<&T> {
        self.states.get(&tick)
    }

    pub fn last_tick(&self) -> Option<Tick> {
        self.states.last_key_value().map(|(&tick, _)| tick)
    }

    pub fn ticks(&self) -> impl Iterator<Item = Tick> + '_ {
        self.states.keys().copied()
    }

    /// Find the newest snapshot at or before a correction/replay tick.
    pub fn at_or_before(&self, tick: Tick) -> Option<(Tick, &T)> {
        self.states
            .range(..=tick)
            .next_back()
            .map(|(tick, state)| (*tick, state))
    }

    pub fn discard_before(&mut self, tick: Tick) {
        self.states.retain(|state_tick, _| *state_tick >= tick);
    }

    pub fn len(&self) -> usize {
        self.states.len()
    }

    pub fn is_empty(&self) -> bool {
        self.states.is_empty()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TimelineError {
    DuplicateSequence {
        stream: InputStreamId,
        sequence: u64,
    },
}

impl fmt::Display for TimelineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DuplicateSequence { stream, sequence } => write!(
                f,
                "input stream {} already has sequence {}",
                stream.0, sequence
            ),
        }
    }
}

impl std::error::Error for TimelineError {}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TimerId(pub u64);

/// A networkable timer is a pair of simulation ticks, not a repeatedly sent
/// countdown value. Every client can derive the same remaining time locally.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReplicatedTimer {
    pub id: TimerId,
    pub start: Tick,
    pub end: Tick,
}

impl ReplicatedTimer {
    pub fn new(id: TimerId, start: Tick, end: Tick) -> Option<Self> {
        (end > start).then_some(Self { id, start, end })
    }

    pub fn is_active_at(&self, tick: Tick) -> bool {
        tick >= self.start && tick < self.end
    }

    pub fn remaining_ticks_at(&self, tick: Tick) -> u64 {
        self.end.0.saturating_sub(tick.0)
    }

    pub fn progress_at(&self, tick: Tick) -> f32 {
        if tick <= self.start {
            return 0.0;
        }
        if tick >= self.end {
            return 1.0;
        }
        (tick.0 - self.start.0) as f32 / (self.end.0 - self.start.0) as f32
    }
}

#[derive(Clone, Debug, Default)]
pub struct TimerStore {
    timers: BTreeMap<TimerId, ReplicatedTimer>,
}

impl TimerStore {
    pub fn insert(&mut self, timer: ReplicatedTimer) -> Option<ReplicatedTimer> {
        self.timers.insert(timer.id, timer)
    }

    pub fn get(&self, id: TimerId) -> Option<&ReplicatedTimer> {
        self.timers.get(&id)
    }

    pub fn remove(&mut self, id: TimerId) -> Option<ReplicatedTimer> {
        self.timers.remove(&id)
    }

    pub fn active_at(&self, tick: Tick) -> impl Iterator<Item = &ReplicatedTimer> {
        self.timers.values().filter(move |timer| timer.is_active_at(tick))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct EventId(pub u64);

/// A durable marker in simulation time. `kind` is an open event name and
/// `payload` belongs to the system that handles it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScheduledEvent {
    pub id: EventId,
    pub tick: Tick,
    pub kind: String,
    pub payload: Vec<u8>,
}

#[derive(Clone, Debug, Default)]
pub struct EventTimeline {
    events: BTreeMap<(Tick, EventId), ScheduledEvent>,
    ids: BTreeSet<EventId>,
}

impl EventTimeline {
    pub fn insert(&mut self, event: ScheduledEvent) -> Result<(), ScheduledEvent> {
        if self.ids.contains(&event.id) {
            return Err(event);
        }
        self.ids.insert(event.id);
        self.events.insert((event.tick, event.id), event);
        Ok(())
    }

    pub fn at(&self, tick: Tick) -> impl Iterator<Item = &ScheduledEvent> {
        self.events
            .range((tick, EventId(0))..=(tick, EventId(u64::MAX)))
            .map(|(_, event)| event)
    }

    pub fn between(
        &self,
        first: Tick,
        last: Tick,
    ) -> impl Iterator<Item = &ScheduledEvent> {
        self.events
            .iter()
            .filter(move |((tick, _), _)| *tick >= first && *tick <= last)
            .map(|(_, event)| event)
    }

    pub fn discard_before(&mut self, tick: Tick) {
        self.events.retain(|(event_tick, _), _| *event_tick >= tick);
        self.ids = self.events.keys().map(|(_, id)| *id).collect();
    }
}

/// Ownership attached to an input stream is split by purpose. This lets a
/// slot own local UI entities while controlling a separate shared-world entity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SlotEntityRole {
    Controlled,
    Private,
    Interface,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SlotEntity {
    pub entity: Entity,
    pub role: SlotEntityRole,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ControlSlot {
    pub stream: InputStreamId,
    entities: Vec<SlotEntity>,
}

impl ControlSlot {
    pub fn new(stream: InputStreamId) -> Self {
        Self {
            stream,
            entities: Vec::new(),
        }
    }

    pub fn assign(&mut self, entity: Entity, role: SlotEntityRole) -> bool {
        if self.entities.iter().any(|owned| owned.entity == entity && owned.role == role) {
            return false;
        }
        self.entities.push(SlotEntity { entity, role });
        true
    }

    pub fn unassign(&mut self, entity: Entity, role: SlotEntityRole) -> bool {
        let Some(index) = self
            .entities
            .iter()
            .position(|owned| owned.entity == entity && owned.role == role)
        else {
            return false;
        };
        self.entities.remove(index);
        true
    }

    pub fn entities(&self, role: SlotEntityRole) -> impl Iterator<Item = Entity> + '_ {
        self.entities
            .iter()
            .filter(move |owned| owned.role == role)
            .map(|owned| owned.entity)
    }
}

#[derive(Clone, Debug, Default)]
pub struct ControlSlots {
    slots: BTreeMap<InputStreamId, ControlSlot>,
}

impl ControlSlots {
    pub fn insert(&mut self, slot: ControlSlot) -> bool {
        if self.slots.contains_key(&slot.stream) {
            return false;
        }
        self.slots.insert(slot.stream, slot);
        true
    }

    pub fn get(&self, stream: InputStreamId) -> Option<&ControlSlot> {
        self.slots.get(&stream)
    }

    pub fn get_mut(&mut self, stream: InputStreamId) -> Option<&mut ControlSlot> {
        self.slots.get_mut(&stream)
    }

    pub fn remove(&mut self, stream: InputStreamId) -> Option<ControlSlot> {
        self.slots.remove(&stream)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&InputStreamId, &ControlSlot)> {
        self.slots.iter()
    }
}

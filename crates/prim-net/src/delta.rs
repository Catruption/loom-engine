//! Generic snapshot diffs and a versioned wire format.
//!
//! This is data plumbing, not a transport. A caller builds a `Snapshot` from
//! its own authoritative state, asks a `DeltaEncoder` for the bytes owed to
//! one connection, and feeds those bytes to `decode_delta` on the other side.
//! Nothing here opens a socket, decides who is authoritative, or knows what a
//! capability means. Payloads are opaque bytes; a subsystem owns their format.
//!
//! Baseline selection is driven by explicit acknowledgements. Until a tick is
//! acked, the encoder keeps diffing against the last acked snapshot, so a lost
//! ack costs bandwidth but never correctness. Pending snapshots are bounded;
//! an ack for an evicted tick cannot advance the baseline.
//!
//! Wire layout (version 1, little-endian, unsigned LEB128 integers):
//!
//! ```text
//! version:u8, tick, baseline,
//! left_count, [entity...],
//! entered_count, [entity, capability_count, (capability_id, blob)...],
//! capability_count, [entity, capability_id, presence:u8, blob?],
//! relation_count, [relation_id, presence:u8, source, target, blob?]
//! ```
//!
//! `presence` is 0 for a removal and 1 for a value. Entities in `left` are
//! removed wholesale; entities in `entered` carry all of their capabilities
//! in the entered section. Ordering is by `(entity.index, entity.generation)`
//! and then by capability/relation id, so the same diff always encodes to the
//! same bytes.

use prim_core::{Entity, RelationId, Tick};
use prim_math::{Frame, Pose, Quat, Vec3};
use std::collections::{BTreeMap, BTreeSet};

const DELTA_VERSION: u8 = 1;

/// Open identity for one replicated capability. The owning subsystem maps its
/// semantic paths to these numbers; the wire format only sorts and transmits
/// them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CapabilityId(pub u64);

/// The payload of one relationship. Direction and payload meaning belong to
/// the subsystem that created the relation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RelationState {
    pub source: Entity,
    pub target: Entity,
    pub data: Vec<u8>,
}

/// A complete replication state at one simulation tick.
///
/// Entities with no capabilities are absent, so membership and capability
/// data share one structure. Relations are keyed by their stable `RelationId`.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Snapshot {
    pub tick: Tick,
    capabilities: BTreeMap<Entity, BTreeMap<CapabilityId, Vec<u8>>>,
    relations: BTreeMap<RelationId, RelationState>,
}

impl Snapshot {
    pub fn new(tick: Tick) -> Self {
        Self {
            tick,
            ..Self::default()
        }
    }

    pub fn set_capability(
        &mut self,
        entity: Entity,
        capability: CapabilityId,
        value: Vec<u8>,
    ) -> Option<Vec<u8>> {
        self.capabilities
            .entry(entity)
            .or_default()
            .insert(capability, value)
    }

    pub fn remove_capability(
        &mut self,
        entity: Entity,
        capability: CapabilityId,
    ) -> Option<Vec<u8>> {
        let removed = self
            .capabilities
            .get_mut(&entity)
            .and_then(|values| values.remove(&capability));
        if self.capabilities.get(&entity).is_some_and(BTreeMap::is_empty) {
            self.capabilities.remove(&entity);
        }
        removed
    }

    pub fn capability(&self, entity: Entity, capability: CapabilityId) -> Option<&[u8]> {
        self.capabilities
            .get(&entity)
            .and_then(|values| values.get(&capability))
            .map(Vec::as_slice)
    }

    pub fn entities(&self) -> impl Iterator<Item = Entity> + '_ {
        self.capabilities.keys().copied()
    }

    pub fn capabilities(&self, entity: Entity) -> impl Iterator<Item = (CapabilityId, &[u8])> + '_ {
        self.capabilities
            .get(&entity)
            .into_iter()
            .flat_map(|values| {
                values
                    .iter()
                    .map(|(&id, value)| (id, value.as_slice()))
            })
    }

    pub fn set_relation(
        &mut self,
        id: RelationId,
        source: Entity,
        target: Entity,
        data: Vec<u8>,
    ) -> Option<RelationState> {
        self.relations.insert(
            id,
            RelationState {
                source,
                target,
                data,
            },
        )
    }

    pub fn remove_relation(&mut self, id: RelationId) -> Option<RelationState> {
        self.relations.remove(&id)
    }

    pub fn relation(&self, id: RelationId) -> Option<&RelationState> {
        self.relations.get(&id)
    }

    pub fn relations(&self) -> impl Iterator<Item = (RelationId, &RelationState)> + '_ {
        self.relations.iter().map(|(&id, state)| (id, state))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CapabilityChange {
    pub entity: Entity,
    pub capability: CapabilityId,
    /// `None` removes the capability from the entity.
    pub value: Option<Vec<u8>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RelationChange {
    pub id: RelationId,
    /// `None` removes the relation.
    pub state: Option<RelationState>,
}

/// A decoded delta. Applying it to a snapshot whose tick equals `baseline`
/// reconstructs the sender's snapshot exactly.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct DecodedDelta {
    pub tick: Tick,
    pub baseline: Tick,
    pub left: Vec<Entity>,
    pub entered: Vec<Entity>,
    pub capabilities: Vec<CapabilityChange>,
    pub relations: Vec<RelationChange>,
}

impl DecodedDelta {
    pub fn apply(&self, base: &Snapshot) -> Result<Snapshot, DeltaError> {
        if base.tick != self.baseline {
            return Err(DeltaError::BaselineMismatch {
                expected: self.baseline,
                found: base.tick,
            });
        }
        let mut next = base.clone();
        next.tick = self.tick;

        for &entity in &self.left {
            next.capabilities.remove(&entity);
        }
        for &entity in &self.entered {
            next.capabilities.entry(entity).or_default();
        }
        for change in &self.capabilities {
            match &change.value {
                Some(value) => {
                    next.capabilities
                        .entry(change.entity)
                        .or_default()
                        .insert(change.capability, value.clone());
                }
                None => {
                    let mut empty = false;
                    if let Some(values) = next.capabilities.get_mut(&change.entity) {
                        values.remove(&change.capability);
                        empty = values.is_empty();
                    }
                    if empty {
                        next.capabilities.remove(&change.entity);
                    }
                }
            }
        }
        for change in &self.relations {
            match &change.state {
                Some(state) => {
                    next.relations.insert(change.id, state.clone());
                }
                None => {
                    next.relations.remove(&change.id);
                }
            }
        }
        Ok(next)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeltaError {
    UnsupportedVersion(u8),
    Truncated,
    InvalidVarint,
    InvalidLength,
    InvalidPresence,
    TrailingBytes,
    InvalidPose,
    BaselineMismatch { expected: Tick, found: Tick },
}

impl std::fmt::Display for DeltaError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnsupportedVersion(version) => write!(f, "unsupported delta version {version}"),
            Self::Truncated => write!(f, "delta packet ended early"),
            Self::InvalidVarint => write!(f, "invalid varint in delta packet"),
            Self::InvalidLength => write!(f, "length field exceeds remaining delta bytes"),
            Self::InvalidPresence => write!(f, "invalid presence flag in delta packet"),
            Self::TrailingBytes => write!(f, "unread bytes remain after delta packet"),
            Self::InvalidPose => write!(f, "quantized pose has no usable rotation"),
            Self::BaselineMismatch { expected, found } => {
                write!(f, "delta baseline is tick {} but state is tick {}", expected.0, found.0)
            }
        }
    }
}

impl std::error::Error for DeltaError {}

/// Compute the changes from `base` to `next` without encoding them.
///
/// A `None` baseline is treated as an empty snapshot at `Tick(0)`, so the
/// resulting delta carries the whole world.
pub fn diff(base: Option<&Snapshot>, next: &Snapshot) -> DecodedDelta {
    let empty = Snapshot::new(Tick(0));
    let base = base.unwrap_or(&empty);
    let mut delta = DecodedDelta {
        tick: next.tick,
        baseline: base.tick,
        ..DecodedDelta::default()
    };

    for entity in base.capabilities.keys() {
        if !next.capabilities.contains_key(entity) {
            delta.left.push(*entity);
        }
    }
    for (entity, values) in &next.capabilities {
        let old = base.capabilities.get(entity);
        if old.is_none() {
            delta.entered.push(*entity);
        }
        for (&capability, value) in values {
            if old.and_then(|values| values.get(&capability)).map(Vec::as_slice)
                != Some(value.as_slice())
            {
                delta.capabilities.push(CapabilityChange {
                    entity: *entity,
                    capability,
                    value: Some(value.clone()),
                });
            }
        }
        if let Some(old) = old {
            for &capability in old.keys() {
                if !values.contains_key(&capability) {
                    delta.capabilities.push(CapabilityChange {
                        entity: *entity,
                        capability,
                        value: None,
                    });
                }
            }
        }
    }
    for (&id, state) in &next.relations {
        if base.relations.get(&id) != Some(state) {
            delta.relations.push(RelationChange {
                id,
                state: Some(state.clone()),
            });
        }
    }
    for &id in base.relations.keys() {
        if !next.relations.contains_key(&id) {
            delta.relations.push(RelationChange { id, state: None });
        }
    }
    delta
}

/// Serialize a delta. Bytes are deterministic for a given delta.
pub fn encode_delta(delta: &DecodedDelta) -> Vec<u8> {
    let mut bytes = vec![DELTA_VERSION];
    write_varint(&mut bytes, delta.tick.0);
    write_varint(&mut bytes, delta.baseline.0);

    write_varint(&mut bytes, delta.left.len() as u64);
    for &entity in &delta.left {
        write_entity(&mut bytes, entity);
    }

    let entered: BTreeSet<Entity> = delta.entered.iter().copied().collect();
    write_varint(&mut bytes, delta.entered.len() as u64);
    for &entity in &delta.entered {
        write_entity(&mut bytes, entity);
        let values: Vec<_> = delta
            .capabilities
            .iter()
            .filter(|change| change.entity == entity && change.value.is_some())
            .collect();
        write_varint(&mut bytes, values.len() as u64);
        for change in values {
            write_varint(&mut bytes, change.capability.0);
            write_blob(&mut bytes, change.value.as_deref().unwrap_or_default());
        }
    }

    let changes: Vec<_> = delta
        .capabilities
        .iter()
        .filter(|change| !entered.contains(&change.entity))
        .collect();
    write_varint(&mut bytes, changes.len() as u64);
    for change in changes {
        write_entity(&mut bytes, change.entity);
        write_varint(&mut bytes, change.capability.0);
        match &change.value {
            Some(value) => {
                bytes.push(1);
                write_blob(&mut bytes, value);
            }
            None => bytes.push(0),
        }
    }

    write_varint(&mut bytes, delta.relations.len() as u64);
    for change in &delta.relations {
        write_varint(&mut bytes, change.id.value());
        match &change.state {
            Some(state) => {
                bytes.push(1);
                write_entity(&mut bytes, state.source);
                write_entity(&mut bytes, state.target);
                write_blob(&mut bytes, &state.data);
            }
            None => bytes.push(0),
        }
    }
    bytes
}

/// Parse a delta packet. Length fields are checked against the remaining
/// buffer before allocating, so a corrupt packet cannot request huge vectors.
pub fn decode_delta(bytes: &[u8]) -> Result<DecodedDelta, DeltaError> {
    let mut offset = 0;
    let version = *bytes.first().ok_or(DeltaError::Truncated)?;
    offset += 1;
    if version != DELTA_VERSION {
        return Err(DeltaError::UnsupportedVersion(version));
    }
    let tick = Tick(read_varint(bytes, &mut offset)?);
    let baseline = Tick(read_varint(bytes, &mut offset)?);
    let mut delta = DecodedDelta {
        tick,
        baseline,
        ..DecodedDelta::default()
    };

    let left_count = read_count(bytes, &mut offset)?;
    for _ in 0..left_count {
        delta.left.push(read_entity(bytes, &mut offset)?);
    }

    let entered_count = read_count(bytes, &mut offset)?;
    for _ in 0..entered_count {
        let entity = read_entity(bytes, &mut offset)?;
        delta.entered.push(entity);
        let capability_count = read_count(bytes, &mut offset)?;
        for _ in 0..capability_count {
            let capability = CapabilityId(read_varint(bytes, &mut offset)?);
            let value = read_blob(bytes, &mut offset)?.to_vec();
            delta.capabilities.push(CapabilityChange {
                entity,
                capability,
                value: Some(value),
            });
        }
    }

    let capability_count = read_count(bytes, &mut offset)?;
    for _ in 0..capability_count {
        let entity = read_entity(bytes, &mut offset)?;
        let capability = CapabilityId(read_varint(bytes, &mut offset)?);
        let value = match read_presence(bytes, &mut offset)? {
            true => Some(read_blob(bytes, &mut offset)?.to_vec()),
            false => None,
        };
        delta.capabilities.push(CapabilityChange {
            entity,
            capability,
            value,
        });
    }

    let relation_count = read_count(bytes, &mut offset)?;
    for _ in 0..relation_count {
        let id = RelationId::new(read_varint(bytes, &mut offset)?);
        let state = match read_presence(bytes, &mut offset)? {
            true => Some(RelationState {
                source: read_entity(bytes, &mut offset)?,
                target: read_entity(bytes, &mut offset)?,
                data: read_blob(bytes, &mut offset)?.to_vec(),
            }),
            false => None,
        };
        delta.relations.push(RelationChange { id, state });
    }

    if offset != bytes.len() {
        return Err(DeltaError::TrailingBytes);
    }
    Ok(delta)
}

#[derive(Clone, Debug)]
struct ConnectionState {
    baseline: Option<Snapshot>,
    pending: BTreeMap<Tick, Snapshot>,
}

/// Tracks per-connection acknowledgements. `u64` connection IDs are opaque;
/// this type never interprets them as players, clients, or endpoints.
#[derive(Clone, Debug)]
pub struct DeltaEncoder {
    connections: BTreeMap<u64, ConnectionState>,
    max_pending: usize,
}

impl Default for DeltaEncoder {
    fn default() -> Self {
        Self::new()
    }
}

impl DeltaEncoder {
    pub fn new() -> Self {
        Self::with_max_pending(8)
    }

    /// How many unacked snapshots to retain per connection. At least one is
    /// retained, so the most recent sent snapshot can always be acked.
    pub fn with_max_pending(max_pending: usize) -> Self {
        Self {
            connections: BTreeMap::new(),
            max_pending: max_pending.max(1),
        }
    }

    /// Diff `snapshot` against this connection's last acked state and return
    /// the wire bytes. With no acknowledged baseline, the whole world is sent.
    pub fn encode(&mut self, connection: u64, snapshot: &Snapshot) -> Vec<u8> {
        let state = self.connections.entry(connection).or_insert_with(|| ConnectionState {
            baseline: None,
            pending: BTreeMap::new(),
        });
        let delta = diff(state.baseline.as_ref(), snapshot);
        state.pending.insert(snapshot.tick, snapshot.clone());
        while state.pending.len() > self.max_pending {
            let oldest = *state.pending.keys().next().expect("pending is not empty");
            state.pending.remove(&oldest);
        }
        encode_delta(&delta)
    }

    /// Advance the baseline to an acked tick. Returns `false` if that tick was
    /// never sent, was already acked, or was evicted from the pending window.
    pub fn ack(&mut self, connection: u64, tick: Tick) -> bool {
        let Some(state) = self.connections.get_mut(&connection) else {
            return false;
        };
        if state
            .baseline
            .as_ref()
            .is_some_and(|baseline| baseline.tick >= tick)
        {
            return false;
        }
        let Some(snapshot) = state.pending.get(&tick).cloned() else {
            return false;
        };
        state.baseline = Some(snapshot);
        state.pending.retain(|&pending_tick, _| pending_tick > tick);
        true
    }

    /// Set or clear a connection's baseline, for example after a reconnect or
    /// a full resync. Clearing also drops pending snapshots.
    pub fn reset(&mut self, connection: u64, baseline: Option<Snapshot>) {
        match baseline {
            Some(snapshot) => {
                let state = self.connections.entry(connection).or_insert_with(|| ConnectionState {
                    baseline: None,
                    pending: BTreeMap::new(),
                });
                state.baseline = Some(snapshot);
                state.pending.clear();
            }
            None => {
                self.connections.remove(&connection);
            }
        }
    }

    pub fn baseline_tick(&self, connection: u64) -> Option<Tick> {
        self.connections
            .get(&connection)
            .and_then(|state| state.baseline.as_ref())
            .map(|snapshot| snapshot.tick)
    }

    pub fn pending_count(&self, connection: u64) -> usize {
        self.connections
            .get(&connection)
            .map_or(0, |state| state.pending.len())
    }
}

/// Positions are quantized to 1/1024 unit in `i32`; rotations use four `i16`
/// quaternion components, canonicalized so the largest component is positive.
/// Non-finite inputs encode as zero rather than leaking NaN into packets.
pub const POSE_POSITION_SCALE: f32 = 1024.0;
const POSE_QUAT_SCALE: f32 = 32767.0;
pub const POSE_WIRE_LEN: usize = 20;

pub fn encode_pose(pose: Pose) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(POSE_WIRE_LEN);
    for axis in 0..3 {
        let scaled = pose.position[axis] * POSE_POSITION_SCALE;
        let value = if scaled.is_finite() {
            scaled.round().clamp(i32::MIN as f32, i32::MAX as f32) as i32
        } else {
            0
        };
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    let quaternion = pose.frame.to_quat();
    let components = quaternion.to_array();
    let mut largest = 0;
    for index in 1..4 {
        if components[index].abs() > components[largest].abs() {
            largest = index;
        }
    }
    let canonical = if components[largest] < 0.0 {
        Quat::from_xyzw(
            -components[0],
            -components[1],
            -components[2],
            -components[3],
        )
    } else {
        quaternion
    };
    for component in canonical.to_array() {
        let scaled = component * POSE_QUAT_SCALE;
        let value = if scaled.is_finite() {
            scaled.round().clamp(i16::MIN as f32, i16::MAX as f32) as i16
        } else {
            0
        };
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    bytes
}

pub fn decode_pose(bytes: &[u8]) -> Result<Pose, DeltaError> {
    if bytes.len() != POSE_WIRE_LEN {
        return Err(DeltaError::InvalidLength);
    }
    let mut position = Vec3::ZERO;
    for (axis, chunk) in bytes[..12].chunks_exact(4).enumerate() {
        let raw = i32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        position[axis] = raw as f32 / POSE_POSITION_SCALE;
    }
    let mut components = [0.0; 4];
    for (component, chunk) in components.iter_mut().zip(bytes[12..].chunks_exact(2)) {
        let raw = i16::from_le_bytes([chunk[0], chunk[1]]);
        *component = raw as f32 / POSE_QUAT_SCALE;
    }
    let length_squared = components.iter().map(|value| value * value).sum::<f32>();
    let length = length_squared.sqrt();
    if !length.is_finite() || length <= 1.0e-6 {
        return Err(DeltaError::InvalidPose);
    }
    let rotation = Quat::from_xyzw(
        components[0] / length,
        components[1] / length,
        components[2] / length,
        components[3] / length,
    );
    Ok(Pose::new(position, Frame::from_quat(rotation)))
}

/// Append an unsigned LEB128 integer. Shared by every Loom wire format so
/// packet envelopes and delta bodies use the same integer convention.
pub fn write_varint(bytes: &mut Vec<u8>, mut value: u64) {
    while value >= 0x80 {
        bytes.push((value as u8) | 0x80);
        value >>= 7;
    }
    bytes.push(value as u8);
}

/// Read an unsigned LEB128 integer, advancing `offset`.
pub fn read_varint(bytes: &[u8], offset: &mut usize) -> Result<u64, DeltaError> {
    let mut value = 0u64;
    let mut shift = 0u32;
    for _ in 0..10 {
        let byte = *bytes.get(*offset).ok_or(DeltaError::Truncated)?;
        *offset += 1;
        if shift == 63 && byte > 1 {
            return Err(DeltaError::InvalidVarint);
        }
        value |= ((byte & 0x7f) as u64) << shift;
        if byte & 0x80 == 0 {
            return Ok(value);
        }
        shift += 7;
    }
    Err(DeltaError::InvalidVarint)
}

fn read_count(bytes: &[u8], offset: &mut usize) -> Result<usize, DeltaError> {
    let count = read_varint(bytes, offset)?;
    // Every element consumes at least one byte, so this rejects impossible
    // counts before reserving anything.
    if count > bytes.len() as u64 || count > usize::MAX as u64 {
        return Err(DeltaError::InvalidLength);
    }
    Ok(count as usize)
}

fn write_entity(bytes: &mut Vec<u8>, entity: Entity) {
    write_varint(bytes, entity.index() as u64);
    write_varint(bytes, entity.generation() as u64);
}

fn read_entity(bytes: &[u8], offset: &mut usize) -> Result<Entity, DeltaError> {
    let index = read_varint(bytes, offset)?;
    let generation = read_varint(bytes, offset)?;
    if index > u32::MAX as u64 || generation > u32::MAX as u64 {
        return Err(DeltaError::InvalidLength);
    }
    Ok(Entity::from_parts(index as u32, generation as u32))
}

fn write_blob(bytes: &mut Vec<u8>, blob: &[u8]) {
    write_varint(bytes, blob.len() as u64);
    bytes.extend_from_slice(blob);
}

fn read_blob<'a>(bytes: &'a [u8], offset: &mut usize) -> Result<&'a [u8], DeltaError> {
    let length = read_varint(bytes, offset)?;
    if length > bytes.len() as u64 {
        return Err(DeltaError::InvalidLength);
    }
    let end = offset.checked_add(length as usize).ok_or(DeltaError::InvalidLength)?;
    let blob = bytes.get(*offset..end).ok_or(DeltaError::Truncated)?;
    *offset = end;
    Ok(blob)
}

fn read_presence(bytes: &[u8], offset: &mut usize) -> Result<bool, DeltaError> {
    match *bytes.get(*offset).ok_or(DeltaError::Truncated)? {
        0 => {
            *offset += 1;
            Ok(false)
        }
        1 => {
            *offset += 1;
            Ok(true)
        }
        _ => Err(DeltaError::InvalidPresence),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use prim_core::EntityAllocator;

    const POSE_CAP: CapabilityId = CapabilityId(7);
    const HEALTH_CAP: CapabilityId = CapabilityId(9);
    const LINK: RelationId = RelationId::new(42);

    fn world(tick: u64) -> Snapshot {
        let mut allocator = EntityAllocator::new();
        let a = allocator.spawn();
        let b = allocator.spawn();
        let mut snapshot = Snapshot::new(Tick(tick));
        snapshot.set_capability(a, POSE_CAP, encode_pose(Pose::new(
            Vec3::new(3.5, -2.25, 8.0),
            Frame::look_at(Vec3::ZERO, Vec3::new(0.0, 0.0, -1.0), Vec3::Y),
        )));
        snapshot.set_capability(a, HEALTH_CAP, vec![100]);
        snapshot.set_capability(b, POSE_CAP, encode_pose(Pose::IDENTITY));
        snapshot.set_relation(LINK, a, b, vec![1, 2, 3]);
        snapshot
    }

    fn round_trip(base: Option<&Snapshot>, next: &Snapshot) -> Snapshot {
        let delta = diff(base, next);
        let bytes = encode_delta(&delta);
        let decoded = decode_delta(&bytes).expect("encoded delta decodes");
        decoded
            .apply(base.unwrap_or(&Snapshot::new(Tick(0))))
            .expect("baseline matches")
    }

    #[test]
    fn full_snapshot_survives_the_wire() {
        let snapshot = world(12);
        assert_eq!(round_trip(None, &snapshot), snapshot);
    }

    #[test]
    fn unchanged_state_encodes_an_empty_delta() {
        let snapshot = world(12);
        let mut later = snapshot.clone();
        later.tick = Tick(13);
        let delta = diff(Some(&snapshot), &later);
        assert!(delta.left.is_empty());
        assert!(delta.entered.is_empty());
        assert!(delta.capabilities.is_empty());
        assert!(delta.relations.is_empty());
        assert_eq!(round_trip(Some(&snapshot), &later), later);
    }

    #[test]
    fn removals_and_changes_reconstruct_exactly() {
        let snapshot = world(12);
        let mut later = snapshot.clone();
        later.tick = Tick(13);
        let a = Entity::from_parts(0, 1);
        let b = Entity::from_parts(1, 1);
        later.remove_capability(a, HEALTH_CAP);
        later.remove_capability(b, POSE_CAP);
        later.set_capability(a, POSE_CAP, encode_pose(Pose::new(Vec3::X * 2.0, Frame::IDENTITY)));
        later.remove_relation(LINK);
        assert_eq!(round_trip(Some(&snapshot), &later), later);
        assert!(!later.capabilities.contains_key(&b));
    }

    #[test]
    fn encoding_is_deterministic() {
        let delta = diff(None, &world(12));
        assert_eq!(encode_delta(&delta), encode_delta(&delta));
    }

    #[test]
    fn encoder_waits_for_ack_then_uses_the_acked_baseline() {
        let mut encoder = DeltaEncoder::new();
        let first = world(10);
        let second = world(11);
        let mut third = world(12);
        let a = Entity::from_parts(0, 1);
        third.set_capability(a, HEALTH_CAP, vec![17]);

        let first_bytes = encoder.encode(3, &first);
        let second_bytes = encoder.encode(3, &second);
        assert_eq!(decode_delta(&first_bytes).unwrap().baseline, Tick(0));
        assert_eq!(decode_delta(&second_bytes).unwrap().baseline, Tick(0));

        assert!(encoder.ack(3, Tick(10)));
        assert_eq!(encoder.baseline_tick(3), Some(Tick(10)));
        assert!(!encoder.ack(3, Tick(10)), "a duplicate ack must not move the baseline");

        let third_bytes = encoder.encode(3, &third);
        let delta = decode_delta(&third_bytes).unwrap();
        assert_eq!(delta.baseline, Tick(10));
        assert_eq!(delta.capabilities.len(), 1);
        assert_eq!(delta.capabilities[0].value.as_deref(), Some([17].as_slice()));
        assert_eq!(delta.apply(&first).unwrap(), third);
    }

    #[test]
    fn unknown_and_evicted_acks_do_not_advance_the_baseline() {
        let mut encoder = DeltaEncoder::with_max_pending(2);
        for tick in 10..14 {
            encoder.encode(1, &world(tick));
        }
        assert_eq!(encoder.pending_count(1), 2);
        assert!(!encoder.ack(1, Tick(9)), "never sent");
        assert!(!encoder.ack(1, Tick(10)), "evicted from pending window");
        assert_eq!(encoder.baseline_tick(1), None);
        assert!(encoder.ack(1, Tick(13)));
        assert_eq!(encoder.baseline_tick(1), Some(Tick(13)));
    }

    #[test]
    fn reset_drops_old_baseline_and_pending_state() {
        let mut encoder = DeltaEncoder::new();
        encoder.encode(1, &world(10));
        encoder.reset(1, Some(world(20)));
        assert_eq!(encoder.baseline_tick(1), Some(Tick(20)));
        assert_eq!(encoder.pending_count(1), 0);
        let bytes = encoder.encode(1, &world(21));
        assert_eq!(decode_delta(&bytes).unwrap().baseline, Tick(20));
        encoder.reset(1, None);
        assert_eq!(encoder.baseline_tick(1), None);
    }

    #[test]
    fn pose_quantization_keeps_position_and_orientation_close() {
        let poses = [
            Pose::IDENTITY,
            Pose::new(Vec3::new(1234.5, -7.25, 0.001), Frame::look_at(
                Vec3::ZERO,
                Vec3::new(-1.0, 2.0, 3.0),
                Vec3::Y,
            )),
            Pose::from_quat(Vec3::NEG_X * 3.0, Quat::from_xyzw(0.5, -0.5, 0.5, -0.5)),
        ];
        for pose in poses {
            let bytes = encode_pose(pose);
            assert_eq!(bytes.len(), POSE_WIRE_LEN);
            let decoded = decode_pose(&bytes).unwrap();
            assert!(decoded.position.distance(pose.position) < 0.002);
            let a = pose.frame.to_quat();
            let b = decoded.frame.to_quat();
            assert!(a.dot(b).abs() > 0.99999, "rotation drifted: {a:?} vs {b:?}");
        }
    }

    #[test]
    fn pose_decode_rejects_bad_length_and_zero_rotation() {
        assert_eq!(decode_pose(&[0; 8]), Err(DeltaError::InvalidLength));
        assert_eq!(decode_pose(&[0; POSE_WIRE_LEN]), Err(DeltaError::InvalidPose));
    }

    #[test]
    fn decode_rejects_corrupt_packets() {
        let bytes = encode_delta(&diff(None, &world(12)));
        assert_eq!(decode_delta(&[]), Err(DeltaError::Truncated));
        assert_eq!(decode_delta(&[2]), Err(DeltaError::UnsupportedVersion(2)));
        assert_eq!(decode_delta(&bytes[..4]), Err(DeltaError::Truncated));

        let mut trailing = bytes.clone();
        trailing.push(0);
        assert_eq!(decode_delta(&trailing), Err(DeltaError::TrailingBytes));

        let mut oversized = bytes;
        // Second byte is the tick varint; make it claim a huge blob later by
        // corrupting the version-adjacent length region into an endless varint.
        oversized[1] = 0x80;
        oversized.insert(2, 0x80);
        oversized.insert(3, 0x80);
        oversized.insert(4, 0x80);
        oversized.insert(5, 0x80);
        oversized.insert(6, 0x80);
        oversized.insert(7, 0x80);
        oversized.insert(8, 0x80);
        oversized.insert(9, 0x80);
        oversized.insert(10, 0x80);
        oversized.insert(11, 0x80);
        assert_eq!(decode_delta(&oversized), Err(DeltaError::InvalidVarint));
    }

    #[test]
    fn apply_rejects_the_wrong_baseline() {
        let delta = diff(Some(&world(10)), &world(11));
        assert_eq!(
            delta.apply(&world(12)),
            Err(DeltaError::BaselineMismatch {
                expected: Tick(10),
                found: Tick(12),
            })
        );
    }

    #[test]
    fn varints_cover_full_range() {
        let mut bytes = Vec::new();
        write_varint(&mut bytes, 0);
        write_varint(&mut bytes, u64::MAX);
        let mut offset = 0;
        assert_eq!(read_varint(&bytes, &mut offset).unwrap(), 0);
        assert_eq!(read_varint(&bytes, &mut offset).unwrap(), u64::MAX);
        assert_eq!(offset, bytes.len());
    }
}

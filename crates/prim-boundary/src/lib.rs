//! The transport-agnostic network boundary: data, never sockets.
//!
//! An adapter for UDP, QUIC, WebSockets, or an in-process loopback fills in the
//! missing half. This crate owns packet envelopes, fragmentation, acknowledgement
//! bookkeeping, and session records. It does not decide authority, own entity
//! classes, or know which end of a connection is a server. Payloads are opaque
//! bytes; `prim-net` produces and consumes the delta bytes inside them.

use prim_core::Tick;
use prim_net::{read_varint, write_varint, DeltaError};
use std::collections::{BTreeMap, BTreeSet};

const PACKET_VERSION: u8 = 1;
const FRAGMENT_VERSION: u8 = 1;
const HANDSHAKE_VERSION: u8 = 1;

/// Fixed-size nonce length used by handshake messages. Generating the nonce
/// and deciding whether a reply is acceptable are caller responsibilities.
pub const HANDSHAKE_NONCE_LEN: usize = 16;

/// Opaque connection identity. An adapter decides what this maps to; the
/// boundary never interprets it as a player or endpoint type.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ConnectionId(pub u64);

/// Stable identity for one message split across packets.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MessageId(pub u64);

/// Delivery policy selected by the caller. The boundary records it on the wire
/// but never decides which channel a given payload should use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Channel {
    Reliable,
    Unreliable,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Packet {
    pub connection: ConnectionId,
    pub sequence: u64,
    /// Cumulative acknowledgement of the last received sequence, if any.
    pub ack: Option<u64>,
    pub channel: Channel,
    pub payload: Vec<u8>,
}

/// Envelope layout: version, connection, sequence, ack flag, optional ack,
/// channel, length-prefixed payload. Integers are LEB128 as in `prim-net`.
pub fn encode_packet(packet: &Packet) -> Vec<u8> {
    let mut bytes = vec![PACKET_VERSION];
    write_varint(&mut bytes, packet.connection.0);
    write_varint(&mut bytes, packet.sequence);
    bytes.push(u8::from(packet.ack.is_some()));
    if let Some(ack) = packet.ack {
        write_varint(&mut bytes, ack);
    }
    bytes.push(match packet.channel {
        Channel::Reliable => 1,
        Channel::Unreliable => 0,
    });
    write_blob(&mut bytes, &packet.payload);
    bytes
}

pub fn decode_packet(bytes: &[u8]) -> Result<Packet, BoundaryError> {
    let mut offset = 0;
    let version = *bytes.first().ok_or(BoundaryError::Truncated)?;
    offset += 1;
    if version != PACKET_VERSION {
        return Err(BoundaryError::UnsupportedVersion(version));
    }
    let connection = ConnectionId(read_varint(bytes, &mut offset)?);
    let sequence = read_varint(bytes, &mut offset)?;
    let ack = match read_byte(bytes, &mut offset)? {
        0 => None,
        1 => Some(read_varint(bytes, &mut offset)?),
        _ => return Err(BoundaryError::InvalidFlag),
    };
    let channel = match read_byte(bytes, &mut offset)? {
        0 => Channel::Unreliable,
        1 => Channel::Reliable,
        _ => return Err(BoundaryError::InvalidChannel),
    };
    let payload = read_blob(bytes, &mut offset)?.to_vec();
    if offset != bytes.len() {
        return Err(BoundaryError::TrailingBytes);
    }
    Ok(Packet {
        connection,
        sequence,
        ack,
        channel,
        payload,
    })
}

/// Nonce echoed by a reply so an old reply cannot be matched to a new offer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HandshakeNonce(pub [u8; HANDSHAKE_NONCE_LEN]);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HandshakeOffer {
    pub version: u8,
    pub nonce: HandshakeNonce,
    /// Opaque caller data: resume hints, identity claims, capabilities.
    pub payload: Vec<u8>,
}

impl HandshakeOffer {
    pub fn new(nonce: HandshakeNonce, payload: Vec<u8>) -> Self {
        Self {
            version: HANDSHAKE_VERSION,
            nonce,
            payload,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HandshakeReply {
    pub version: u8,
    /// The nonce from the offer this replies to.
    pub nonce: HandshakeNonce,
    /// Opaque connection identity the sender wants the peer to use.
    pub connection: ConnectionId,
    /// Opaque caller data: signed ticket, agreed parameters, etc.
    pub payload: Vec<u8>,
}

impl HandshakeReply {
    pub fn new(offer: &HandshakeOffer, connection: ConnectionId, payload: Vec<u8>) -> Self {
        Self {
            version: HANDSHAKE_VERSION,
            nonce: offer.nonce,
            connection,
            payload,
        }
    }

    /// Pure data check: version and nonce match the offer. Acceptance policy
    /// (identity, ticket validity, timeout) is still the caller's decision.
    pub fn answers(&self, offer: &HandshakeOffer) -> bool {
        self.version == offer.version && self.nonce == offer.nonce
    }
}

pub fn encode_offer(offer: &HandshakeOffer) -> Vec<u8> {
    let mut bytes = vec![offer.version];
    bytes.extend_from_slice(&offer.nonce.0);
    write_blob(&mut bytes, &offer.payload);
    bytes
}

pub fn decode_offer(bytes: &[u8]) -> Result<HandshakeOffer, BoundaryError> {
    let mut offset = 0;
    let version = read_byte(bytes, &mut offset)?;
    if version != HANDSHAKE_VERSION {
        return Err(BoundaryError::UnsupportedVersion(version));
    }
    let nonce = read_nonce(bytes, &mut offset)?;
    let payload = read_blob(bytes, &mut offset)?.to_vec();
    if offset != bytes.len() {
        return Err(BoundaryError::TrailingBytes);
    }
    Ok(HandshakeOffer {
        version,
        nonce,
        payload,
    })
}

pub fn encode_reply(reply: &HandshakeReply) -> Vec<u8> {
    let mut bytes = vec![reply.version];
    bytes.extend_from_slice(&reply.nonce.0);
    write_varint(&mut bytes, reply.connection.0);
    write_blob(&mut bytes, &reply.payload);
    bytes
}

pub fn decode_reply(bytes: &[u8]) -> Result<HandshakeReply, BoundaryError> {
    let mut offset = 0;
    let version = read_byte(bytes, &mut offset)?;
    if version != HANDSHAKE_VERSION {
        return Err(BoundaryError::UnsupportedVersion(version));
    }
    let nonce = read_nonce(bytes, &mut offset)?;
    let connection = ConnectionId(read_varint(bytes, &mut offset)?);
    let payload = read_blob(bytes, &mut offset)?.to_vec();
    if offset != bytes.len() {
        return Err(BoundaryError::TrailingBytes);
    }
    Ok(HandshakeReply {
        version,
        nonce,
        connection,
        payload,
    })
}

/// One piece of a message too large for a single datagram.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fragment {
    pub message: MessageId,
    pub index: u16,
    pub count: u16,
    pub data: Vec<u8>,
}

/// Split a payload so that every encoded fragment fits `mtu` bytes.
///
/// The chunk size is derived from actual encoded sizes, not an assumed
/// header width, so varint growth cannot push a fragment over the limit.
/// Fragment count is bounded by `u16`; callers needing more messages should
/// split their work at a higher level.
pub fn fragment(payload: &[u8], mtu: usize) -> Result<Vec<Fragment>, BoundaryError> {
    if mtu < 24 {
        return Err(BoundaryError::InvalidMtu);
    }
    if payload.is_empty() {
        return Err(BoundaryError::EmptyPayload);
    }
    let mut chunk_len = payload.len();
    loop {
        let count = payload.len().div_ceil(chunk_len);
        if count > u16::MAX as usize {
            return Err(BoundaryError::TooManyFragments);
        }
        let fragments: Vec<_> = payload
            .chunks(chunk_len)
            .enumerate()
            .map(|(index, data)| Fragment {
                message: MessageId(0),
                index: index as u16,
                count: count as u16,
                data: data.to_vec(),
            })
            .collect();
        let largest = fragments
            .iter()
            .map(|fragment| encode_fragment(fragment).len())
            .max()
            .unwrap_or(0);
        if largest <= mtu {
            return Ok(fragments);
        }
        chunk_len = chunk_len.saturating_sub(largest - mtu).max(1);
    }
}

pub fn encode_fragment(fragment: &Fragment) -> Vec<u8> {
    let mut bytes = vec![FRAGMENT_VERSION];
    write_varint(&mut bytes, fragment.message.0);
    write_varint(&mut bytes, fragment.index as u64);
    write_varint(&mut bytes, fragment.count as u64);
    write_blob(&mut bytes, &fragment.data);
    bytes
}

pub fn decode_fragment(bytes: &[u8]) -> Result<Fragment, BoundaryError> {
    let mut offset = 0;
    let version = *bytes.first().ok_or(BoundaryError::Truncated)?;
    offset += 1;
    if version != FRAGMENT_VERSION {
        return Err(BoundaryError::UnsupportedVersion(version));
    }
    let message = MessageId(read_varint(bytes, &mut offset)?);
    let index = read_varint(bytes, &mut offset)?;
    let count = read_varint(bytes, &mut offset)?;
    if count == 0 || index >= count || count > u16::MAX as u64 {
        return Err(BoundaryError::InvalidFragment);
    }
    let data = read_blob(bytes, &mut offset)?.to_vec();
    if offset != bytes.len() {
        return Err(BoundaryError::TrailingBytes);
    }
    Ok(Fragment {
        message,
        index: index as u16,
        count: count as u16,
        data,
    })
}

#[derive(Clone, Debug, Default)]
struct Assembly {
    count: u16,
    parts: BTreeMap<u16, Vec<u8>>,
}

/// Reassembles fragments by `(connection, message)`. Partial messages stay
/// caller-owned state; a disconnect can drop them explicitly.
#[derive(Clone, Debug, Default)]
pub struct Assembler {
    pending: BTreeMap<(ConnectionId, MessageId), Assembly>,
}

impl Assembler {
    /// Push one fragment. Returns the complete payload once every part has
    /// arrived, including when the final fragment is a duplicate.
    pub fn push(
        &mut self,
        connection: ConnectionId,
        fragment: Fragment,
    ) -> Result<Option<Vec<u8>>, BoundaryError> {
        if fragment.count == 0 || fragment.index >= fragment.count {
            return Err(BoundaryError::InvalidFragment);
        }
        let key = (connection, fragment.message);
        let assembly = self
            .pending
            .entry(key)
            .or_insert_with(|| Assembly { count: fragment.count, parts: BTreeMap::new() });
        if assembly.count != fragment.count {
            return Err(BoundaryError::FragmentMismatch);
        }
        assembly.parts.insert(fragment.index, fragment.data);
        if assembly.parts.len() != assembly.count as usize {
            return Ok(None);
        }
        let assembly = self.pending.remove(&key).expect("assembly was just inserted");
        let mut payload = Vec::new();
        for part in assembly.parts.into_values() {
            payload.extend_from_slice(&part);
        }
        Ok(Some(payload))
    }

    pub fn discard(&mut self, connection: ConnectionId, message: MessageId) -> bool {
        self.pending.remove(&(connection, message)).is_some()
    }

    pub fn clear_connection(&mut self, connection: ConnectionId) -> usize {
        let before = self.pending.len();
        self.pending.retain(|&(owner, _), _| owner != connection);
        before - self.pending.len()
    }

    pub fn pending_count(&self) -> usize {
        self.pending.len()
    }
}

/// Sequence bookkeeping for reliable delivery. Resend timing and retransmit
/// counts are policy for the adapter; this only records what is unacknowledged.
#[derive(Clone, Debug, Default)]
pub struct AckTracker {
    next_sequence: u64,
    outstanding: BTreeSet<u64>,
}

impl AckTracker {
    pub fn note_sent(&mut self) -> u64 {
        let sequence = self.next_sequence;
        self.next_sequence = self
            .next_sequence
            .checked_add(1)
            .expect("packet sequence space exhausted");
        self.outstanding.insert(sequence);
        sequence
    }

    pub fn acknowledge(&mut self, sequence: u64) -> bool {
        self.outstanding.remove(&sequence)
    }

    pub fn outstanding(&self) -> impl Iterator<Item = u64> + '_ {
        self.outstanding.iter().copied()
    }

    pub fn clear(&mut self) {
        self.outstanding.clear();
    }
}

/// Pending outbound payloads for retransmission. The caller supplies the
/// current tick and timeout; this only reports which entries are due. It does
/// not start timers, choose a resend count, or decide when to give up.
#[derive(Clone, Debug, Default)]
pub struct RetransmitQueue {
    next_sequence: u64,
    pending: BTreeMap<u64, (Tick, Vec<u8>)>,
}

impl RetransmitQueue {
    /// Register a new payload sent at `at` and return its sequence number.
    pub fn send(&mut self, at: Tick, bytes: impl Into<Vec<u8>>) -> u64 {
        let sequence = self.next_sequence;
        self.next_sequence = self
            .next_sequence
            .checked_add(1)
            .expect("packet sequence space exhausted");
        self.pending.insert(sequence, (at, bytes.into()));
        sequence
    }

    pub fn acknowledge(&mut self, sequence: u64) -> bool {
        self.pending.remove(&sequence).is_some()
    }

    /// Move a pending entry's timer forward, e.g. after sending it again.
    pub fn note_retry(&mut self, sequence: u64, at: Tick) -> bool {
        let Some(entry) = self.pending.get_mut(&sequence) else {
            return false;
        };
        entry.0 = at;
        true
    }

    /// Entries whose last send is at least `timeout` ticks old.
    pub fn due(&self, now: Tick, timeout: u64) -> impl Iterator<Item = (u64, &[u8])> + '_ {
        self.pending.iter().filter_map(move |(&sequence, (sent, bytes))| {
            (now.0.saturating_sub(sent.0) >= timeout).then_some((sequence, bytes.as_slice()))
        })
    }

    pub fn outstanding(&self) -> impl Iterator<Item = u64> + '_ {
        self.pending.keys().copied()
    }

    pub fn len(&self) -> usize {
        self.pending.len()
    }

    pub fn is_empty(&self) -> bool {
        self.pending.is_empty()
    }

    pub fn clear(&mut self) {
        self.pending.clear();
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionState {
    Connecting,
    Active,
    Closing,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Session {
    pub state: SessionState,
    pub last_ack: Option<Tick>,
}

/// Connection records kept by the boundary. States describe transport
/// lifecycle only; they grant no authority over entities or simulation.
#[derive(Clone, Debug, Default)]
pub struct SessionRegistry {
    sessions: BTreeMap<ConnectionId, Session>,
}

impl SessionRegistry {
    pub fn open(&mut self, connection: ConnectionId) -> bool {
        if self.sessions.contains_key(&connection) {
            return false;
        }
        self.sessions.insert(
            connection,
            Session {
                state: SessionState::Connecting,
                last_ack: None,
            },
        );
        true
    }

    pub fn get(&self, connection: ConnectionId) -> Option<&Session> {
        self.sessions.get(&connection)
    }

    pub fn set_state(&mut self, connection: ConnectionId, state: SessionState) -> bool {
        let Some(session) = self.sessions.get_mut(&connection) else {
            return false;
        };
        session.state = state;
        true
    }

    pub fn note_ack(&mut self, connection: ConnectionId, tick: Tick) -> bool {
        let Some(session) = self.sessions.get_mut(&connection) else {
            return false;
        };
        session.last_ack = Some(tick);
        true
    }

    pub fn close(&mut self, connection: ConnectionId) -> Option<Session> {
        self.sessions.remove(&connection)
    }

    pub fn len(&self) -> usize {
        self.sessions.len()
    }

    pub fn is_empty(&self) -> bool {
        self.sessions.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = (ConnectionId, &Session)> + '_ {
        self.sessions.iter().map(|(&id, session)| (id, session))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BoundaryError {
    UnsupportedVersion(u8),
    Truncated,
    InvalidVarint,
    InvalidLength,
    InvalidFlag,
    InvalidChannel,
    InvalidMtu,
    InvalidFragment,
    FragmentMismatch,
    EmptyPayload,
    TooManyFragments,
    TrailingBytes,
}

impl From<DeltaError> for BoundaryError {
    fn from(error: DeltaError) -> Self {
        match error {
            DeltaError::InvalidVarint => Self::InvalidVarint,
            DeltaError::InvalidLength => Self::InvalidLength,
            _ => Self::Truncated,
        }
    }
}

impl std::fmt::Display for BoundaryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnsupportedVersion(version) => write!(f, "unsupported packet version {version}"),
            Self::Truncated => write!(f, "packet ended early"),
            Self::InvalidVarint => write!(f, "invalid varint in packet"),
            Self::InvalidLength => write!(f, "length field exceeds remaining packet bytes"),
            Self::InvalidFlag => write!(f, "invalid acknowledgement flag"),
            Self::InvalidChannel => write!(f, "invalid channel id"),
            Self::InvalidMtu => write!(f, "MTU is too small for a fragment header"),
            Self::InvalidFragment => write!(f, "invalid fragment index or count"),
            Self::FragmentMismatch => write!(f, "fragment count differs from the open message"),
            Self::EmptyPayload => write!(f, "cannot fragment an empty payload"),
            Self::TooManyFragments => write!(f, "message exceeds the u16 fragment limit"),
            Self::TrailingBytes => write!(f, "unread bytes remain after packet"),
        }
    }
}

impl std::error::Error for BoundaryError {}

fn write_blob(bytes: &mut Vec<u8>, blob: &[u8]) {
    write_varint(bytes, blob.len() as u64);
    bytes.extend_from_slice(blob);
}

fn read_blob<'a>(bytes: &'a [u8], offset: &mut usize) -> Result<&'a [u8], BoundaryError> {
    let length = read_varint(bytes, offset)?;
    if length > bytes.len() as u64 {
        return Err(BoundaryError::InvalidLength);
    }
    let end = offset
        .checked_add(length as usize)
        .ok_or(BoundaryError::InvalidLength)?;
    let blob = bytes.get(*offset..end).ok_or(BoundaryError::Truncated)?;
    *offset = end;
    Ok(blob)
}

fn read_byte(bytes: &[u8], offset: &mut usize) -> Result<u8, BoundaryError> {
    let byte = *bytes.get(*offset).ok_or(BoundaryError::Truncated)?;
    *offset += 1;
    Ok(byte)
}

fn read_nonce(bytes: &[u8], offset: &mut usize) -> Result<HandshakeNonce, BoundaryError> {
    let end = offset
        .checked_add(HANDSHAKE_NONCE_LEN)
        .ok_or(BoundaryError::Truncated)?;
    let slice = bytes.get(*offset..end).ok_or(BoundaryError::Truncated)?;
    let mut nonce = [0u8; HANDSHAKE_NONCE_LEN];
    nonce.copy_from_slice(slice);
    *offset = end;
    Ok(HandshakeNonce(nonce))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packet_round_trips_with_and_without_ack() {
        for ack in [None, Some(99)] {
            let packet = Packet {
                connection: ConnectionId(7),
                sequence: 12,
                ack,
                channel: Channel::Reliable,
                payload: vec![1, 2, 3, 4],
            };
            assert_eq!(decode_packet(&encode_packet(&packet)).unwrap(), packet);
        }
    }

    #[test]
    fn packet_decode_rejects_corrupt_bytes() {
        let packet = Packet {
            connection: ConnectionId(1),
            sequence: 2,
            ack: None,
            channel: Channel::Unreliable,
            payload: vec![9],
        };
        let bytes = encode_packet(&packet);
        assert_eq!(decode_packet(&[]), Err(BoundaryError::Truncated));
        assert_eq!(decode_packet(&[2]), Err(BoundaryError::UnsupportedVersion(2)));
        assert_eq!(decode_packet(&bytes[..3]), Err(BoundaryError::Truncated));
        let mut trailing = bytes.clone();
        trailing.push(0);
        assert_eq!(decode_packet(&trailing), Err(BoundaryError::TrailingBytes));
        let mut bad_flag = bytes;
        bad_flag[3] = 2;
        assert_eq!(decode_packet(&bad_flag), Err(BoundaryError::InvalidFlag));
    }

    #[test]
    fn handshake_round_trips_with_opaque_payloads() {
        let nonce = HandshakeNonce([9; HANDSHAKE_NONCE_LEN]);
        let offer = HandshakeOffer::new(nonce, vec![1, 2, 3]);
        let decoded = decode_offer(&encode_offer(&offer)).unwrap();
        assert_eq!(decoded, offer);

        let reply = HandshakeReply::new(&decoded, ConnectionId(12), vec![4, 5]);
        let decoded = decode_reply(&encode_reply(&reply)).unwrap();
        assert_eq!(decoded, reply);
        assert!(decoded.answers(&offer));
        assert!(decoded.connection == ConnectionId(12));
        assert!(!decoded.answers(&HandshakeOffer::new(
            HandshakeNonce([8; HANDSHAKE_NONCE_LEN]),
            Vec::new()
        )));
    }

    #[test]
    fn handshake_decode_rejects_corrupt_bytes() {
        let offer = HandshakeOffer::new(HandshakeNonce([1; HANDSHAKE_NONCE_LEN]), Vec::new());
        let bytes = encode_offer(&offer);
        assert_eq!(decode_offer(&[]), Err(BoundaryError::Truncated));
        assert_eq!(decode_offer(&[2]), Err(BoundaryError::UnsupportedVersion(2)));
        assert_eq!(decode_offer(&bytes[..10]), Err(BoundaryError::Truncated));
        let mut trailing = bytes;
        trailing.push(0);
        assert_eq!(decode_offer(&trailing), Err(BoundaryError::TrailingBytes));

        let reply = HandshakeReply::new(&offer, ConnectionId(1), Vec::new());
        let bytes = encode_reply(&reply);
        assert_eq!(decode_reply(&bytes[..18]), Err(BoundaryError::Truncated));
        let mut bad_version = bytes;
        bad_version[0] = 9;
        assert_eq!(decode_reply(&bad_version), Err(BoundaryError::UnsupportedVersion(9)));
    }

    #[test]
    fn fragmentation_respects_mtu_and_reassembles_out_of_order() {
        let payload: Vec<u8> = (0..500).map(|index| index as u8).collect();
        let mtu = 48;
        let mut parts = fragment(&payload, mtu).unwrap();
        assert!(parts.len() > 1);
        for part in &parts {
            let bytes = encode_fragment(part);
            assert!(bytes.len() <= mtu, "fragment is {} bytes", bytes.len());
        }
        for part in &mut parts {
            part.message = MessageId(3);
        }

        let connection = ConnectionId(4);
        let mut assembler = Assembler::default();
        for part in parts.iter().rev().take(parts.len() - 1) {
            let bytes = encode_fragment(part);
            let decoded = decode_fragment(&bytes).unwrap();
            assert_eq!(assembler.push(connection, decoded).unwrap(), None);
        }
        let first = decode_fragment(&encode_fragment(&parts[0])).unwrap();
        assert_eq!(assembler.push(connection, first).unwrap(), Some(payload));
        assert_eq!(assembler.pending_count(), 0);
    }

    #[test]
    fn assembler_rejects_inconsistent_counts_and_drops_partials() {
        let connection = ConnectionId(1);
        let mut assembler = Assembler::default();
        let first = Fragment { message: MessageId(1), index: 0, count: 2, data: vec![1] };
        assert_eq!(assembler.push(connection, first).unwrap(), None);
        let wrong_count = Fragment { message: MessageId(1), index: 1, count: 3, data: vec![2] };
        assert_eq!(assembler.push(connection, wrong_count), Err(BoundaryError::FragmentMismatch));
        assert_eq!(assembler.pending_count(), 1);
        assert!(assembler.discard(connection, MessageId(1)));
        assert!(!assembler.discard(connection, MessageId(1)));

        let partial = Fragment { message: MessageId(2), index: 0, count: 3, data: vec![3] };
        assembler.push(connection, partial).unwrap();
        assert_eq!(assembler.clear_connection(connection), 1);
        assert_eq!(assembler.pending_count(), 0);
    }

    #[test]
    fn fragment_rejects_bad_mtu_empty_and_invalid_wire_counts() {
        assert_eq!(fragment(&[1], 8), Err(BoundaryError::InvalidMtu));
        assert_eq!(fragment(&[], 64), Err(BoundaryError::EmptyPayload));
        assert_eq!(decode_fragment(&[1, 1, 0, 0, 0]), Err(BoundaryError::InvalidFragment));
    }

    #[test]
    fn ack_tracker_keeps_unacknowledged_sequences() {
        let mut tracker = AckTracker::default();
        let first = tracker.note_sent();
        let second = tracker.note_sent();
        assert_eq!(tracker.outstanding().collect::<Vec<_>>(), vec![first, second]);
        assert!(tracker.acknowledge(first));
        assert!(!tracker.acknowledge(first));
        assert_eq!(tracker.outstanding().collect::<Vec<_>>(), vec![second]);
        tracker.clear();
        assert_eq!(tracker.outstanding().count(), 0);
    }

    #[test]
    fn retransmit_queue_reports_due_entries_without_choosing_policy() {
        let mut queue = RetransmitQueue::default();
        let first = queue.send(Tick(3), vec![1, 2]);
        let second = queue.send(Tick(5), vec![3, 4]);
        assert_eq!(queue.len(), 2);
        assert_eq!(queue.due(Tick(6), 2).map(|(sequence, _)| sequence).collect::<Vec<_>>(), vec![first]);
        assert!(queue.due(Tick(6), 4).next().is_none());

        assert!(queue.note_retry(first, Tick(6)));
        assert!(!queue.note_retry(99, Tick(6)));
        assert_eq!(
            queue.due(Tick(7), 2).map(|(sequence, _)| sequence).collect::<Vec<_>>(),
            vec![second]
        );
        assert_eq!(
            queue.due(Tick(8), 2).map(|(sequence, _)| sequence).collect::<Vec<_>>(),
            vec![first, second]
        );

        assert!(queue.acknowledge(first));
        assert!(!queue.acknowledge(first));
        assert_eq!(queue.outstanding().collect::<Vec<_>>(), vec![second]);
        queue.clear();
        assert!(queue.is_empty());
    }

    #[test]
    fn session_registry_tracks_lifecycle_without_authority() {
        let mut registry = SessionRegistry::default();
        let connection = ConnectionId(5);
        assert!(registry.open(connection));
        assert!(!registry.open(connection));
        assert_eq!(registry.get(connection).unwrap().state, SessionState::Connecting);
        assert!(registry.set_state(connection, SessionState::Active));
        assert!(registry.note_ack(connection, Tick(11)));
        assert_eq!(registry.get(connection).unwrap().last_ack, Some(Tick(11)));
        assert_eq!(registry.iter().count(), 1);
        assert_eq!(registry.close(connection).unwrap().state, SessionState::Active);
        assert!(registry.is_empty());
    }
}

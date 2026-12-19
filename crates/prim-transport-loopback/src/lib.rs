//! Deterministic in-process transport with injectable network faults.
//!
//! Unlike `prim-transport-udp`, this adapter never touches an OS socket. It
//! connects two endpoints through a shared queue and can drop, duplicate, or
//! reorder datagrams from a fixed seed. That makes packet-loss behavior
//! reproducible in tests without sleeping or relying on loopback timing.
//!
//! Like every transport adapter, it moves opaque bytes only. Framing,
//! fragmentation, reassembly, acknowledgement bookkeeping, and authority stay
//! in other crates.

use prim_boundary::ConnectionId;
use std::collections::VecDeque;
use std::io;
use std::sync::{Arc, Mutex};

/// Fault injection settings shared by both ends of a loopback link.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NetworkConditions {
    /// Probability that a send is silently discarded, in `0.0..=1.0`.
    pub drop: f32,
    /// Probability that a send is delivered twice, in `0.0..=1.0`.
    pub duplicate: f32,
    /// How far back a queued datagram may be swapped, in packets.
    pub reorder: usize,
    /// Seed for the deterministic fault generator.
    pub seed: u64,
}

impl Default for NetworkConditions {
    fn default() -> Self {
        Self {
            drop: 0.0,
            duplicate: 0.0,
            reorder: 0,
            seed: 1,
        }
    }
}

impl NetworkConditions {
    fn normalized(self) -> Self {
        Self {
            drop: self.drop.clamp(0.0, 1.0),
            duplicate: self.duplicate.clamp(0.0, 1.0),
            ..self
        }
    }
}

#[derive(Clone, Debug)]
struct InFlight {
    from: ConnectionId,
    bytes: Vec<u8>,
}

#[derive(Debug)]
struct Shared {
    queues: [VecDeque<InFlight>; 2],
    conditions: NetworkConditions,
    rng: u64,
    next_connection: u64,
    dropped: usize,
    reordered: usize,
}

/// Small deterministic LCG; reproducible and dependency-free, not cryptographic.
fn next_u64(state: &mut u64) -> u64 {
    *state = state
        .wrapping_mul(6364136223846793005)
        .wrapping_add(1442695040888963407);
    *state
}

fn roll(state: &mut u64) -> f64 {
    (next_u64(state) >> 11) as f64 / (1u64 << 53) as f64
}

impl Shared {
    fn connection(&mut self) -> ConnectionId {
        let id = ConnectionId(self.next_connection);
        self.next_connection += 1;
        id
    }

    fn deliver(&mut self, from_index: usize, from: ConnectionId, bytes: &[u8]) {
        let conditions = self.conditions.normalized();
        if roll(&mut self.rng) < conditions.drop as f64 {
            self.dropped += 1;
            return;
        }
        let queue = &mut self.queues[1 - from_index];
        queue.push_back(InFlight {
            from,
            bytes: bytes.to_vec(),
        });
        if roll(&mut self.rng) < conditions.duplicate as f64 {
            queue.push_back(InFlight {
                from,
                bytes: bytes.to_vec(),
            });
        }
        if conditions.reorder > 0 && queue.len() > 1 && roll(&mut self.rng) < 0.5 {
            let last = queue.len() - 1;
            let span = conditions.reorder.min(last);
            let target = last - (next_u64(&mut self.rng) as usize % (span + 1));
            queue.swap(last, target);
            self.reordered += 1;
        }
    }
}

/// Builds a two-endpoint in-process link with shared fault conditions.
pub struct LoopbackLink;

impl LoopbackLink {
    pub fn pair(conditions: NetworkConditions) -> (LoopbackEndpoint, LoopbackEndpoint) {
        let mut shared = Shared {
            queues: [VecDeque::new(), VecDeque::new()],
            conditions: conditions.normalized(),
            rng: conditions.seed,
            next_connection: 1,
            dropped: 0,
            reordered: 0,
        };
        let first = shared.connection();
        let second = shared.connection();
        let shared = Arc::new(Mutex::new(shared));
        (
            LoopbackEndpoint {
                index: 0,
                connection: first,
                peer: second,
                shared: shared.clone(),
            },
            LoopbackEndpoint {
                index: 1,
                connection: second,
                peer: first,
                shared,
            },
        )
    }
}

/// One end of a loopback link. Endpoints are cheap to clone and share one
/// queue, so either side can be handed to a different owner.
#[derive(Clone, Debug)]
pub struct LoopbackEndpoint {
    index: usize,
    connection: ConnectionId,
    peer: ConnectionId,
    shared: Arc<Mutex<Shared>>,
}

impl LoopbackEndpoint {
    pub fn connection_id(&self) -> ConnectionId {
        self.connection
    }

    /// The ID the other endpoint sees for this sender.
    pub fn peer_connection(&self) -> ConnectionId {
        self.peer
    }

    /// Enqueue one datagram. Loss and duplication happen here, as on a real
    /// network: the caller still reports the bytes as accepted.
    pub fn send(&self, bytes: &[u8]) -> io::Result<usize> {
        let mut shared = self.shared.lock().expect("loopback lock poisoned");
        shared.deliver(self.index, self.connection, bytes);
        Ok(bytes.len())
    }

    /// Take the next queued datagram, or `WouldBlock` when the link is empty.
    pub fn recv(&self) -> io::Result<(ConnectionId, Vec<u8>)> {
        let mut shared = self.shared.lock().expect("loopback lock poisoned");
        let packet = shared.queues[self.index]
            .pop_front()
            .ok_or_else(|| io::Error::new(io::ErrorKind::WouldBlock, "no queued datagram"))?;
        Ok((packet.from, packet.bytes))
    }

    /// Change faults for both endpoints mid-run, e.g. to model recovery after
    /// a lossy period.
    pub fn set_conditions(&self, conditions: NetworkConditions) {
        let mut shared = self.shared.lock().expect("loopback lock poisoned");
        shared.conditions = conditions.normalized();
    }

    pub fn dropped_count(&self) -> usize {
        self.shared.lock().expect("loopback lock poisoned").dropped
    }

    /// How many sends actually swapped positions in the peer's queue.
    pub fn reorder_count(&self) -> usize {
        self.shared.lock().expect("loopback lock poisoned").reordered
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use prim_boundary::{
        decode_fragment, decode_packet, encode_fragment, encode_packet, fragment, Assembler, Channel,
        MessageId, Packet, RetransmitQueue,
    };
    use prim_core::Tick;

    fn sequence_of(bytes: &[u8]) -> u64 {
        let bytes: [u8; 8] = bytes[..8].try_into().expect("sequence datagram is eight bytes");
        u64::from_le_bytes(bytes)
    }

    #[test]
    fn clean_link_preserves_order_and_connection_ids() {
        let (a, b) = LoopbackLink::pair(NetworkConditions::default());
        a.send(b"first").unwrap();
        a.send(b"second").unwrap();
        assert_eq!(b.recv().unwrap(), (a.connection_id(), b"first".to_vec()));
        assert_eq!(b.recv().unwrap(), (a.connection_id(), b"second".to_vec()));
        assert_eq!(
            b.recv().unwrap_err().kind(),
            io::ErrorKind::WouldBlock,
            "an empty link must not block or invent data"
        );
        assert_eq!(a.peer_connection(), b.connection_id());
        assert_eq!(b.peer_connection(), a.connection_id());
    }

    #[test]
    fn extreme_faults_drop_and_duplicate_exactly() {
        let (a, b) = LoopbackLink::pair(NetworkConditions {
            drop: 1.0,
            ..NetworkConditions::default()
        });
        for _ in 0..3 {
            a.send(b"gone").unwrap();
        }
        assert_eq!(a.dropped_count(), 3);
        assert!(b.recv().is_err());

        let (a, b) = LoopbackLink::pair(NetworkConditions {
            duplicate: 1.0,
            ..NetworkConditions::default()
        });
        a.send(b"twice").unwrap();
        assert_eq!(b.recv().unwrap().1, b"twice");
        assert_eq!(b.recv().unwrap().1, b"twice");
        assert!(b.recv().is_err());
    }

    #[test]
    fn reordered_fragments_still_reassemble_a_packet() {
        let (a, b) = LoopbackLink::pair(NetworkConditions {
            reorder: 8,
            seed: 11,
            ..NetworkConditions::default()
        });
        let payload: Vec<u8> = (0..160).map(|index| index as u8).collect();
        let packet = Packet {
            connection: a.connection_id(),
            sequence: 1,
            ack: None,
            channel: Channel::Reliable,
            payload,
        };
        let mut parts = fragment(&encode_packet(&packet), 40).unwrap();
        assert!(parts.len() > 1);
        for part in &mut parts {
            part.message = MessageId(7);
        }
        for part in &parts {
            a.send(&encode_fragment(part)).unwrap();
        }
        assert!(a.reorder_count() > 0, "test needs a link that actually reorders");

        let mut assembler = Assembler::default();
        let mut assembled = None;
        for _ in 0..parts.len() {
            let (from, bytes) = b.recv().unwrap();
            assert_eq!(from, a.connection_id());
            let part = decode_fragment(&bytes).unwrap();
            assembled = assembler.push(from, part).unwrap();
        }
        let received = decode_packet(&assembled.expect("all fragments arrived")).unwrap();
        assert_eq!(received.payload, packet.payload);
        assert_eq!(assembler.pending_count(), 0);
    }

    #[test]
    fn loss_leaves_sequences_outstanding_until_reacked() {
        let (a, b) = LoopbackLink::pair(NetworkConditions {
            drop: 0.5,
            seed: 7,
            ..NetworkConditions::default()
        });
        let mut queue = RetransmitQueue::default();
        let mut sent = Vec::new();
        for tick in 0..24 {
            let bytes = (tick as u64).to_le_bytes();
            let sequence = queue.send(Tick(tick), bytes);
            assert_eq!(sequence, tick);
            sent.push(sequence);
            a.send(&bytes).unwrap();
        }

        // The receiver acks whatever arrived; some acks will be lost too.
        while let Ok((_, bytes)) = b.recv() {
            let sequence = sequence_of(&bytes);
            b.send(&sequence.to_le_bytes()).unwrap();
        }
        while let Ok((_, bytes)) = a.recv() {
            queue.acknowledge(sequence_of(&bytes));
        }
        let outstanding: Vec<u64> = queue.outstanding().collect();
        assert!(!outstanding.is_empty(), "loss must leave work unacknowledged");
        assert!(outstanding.iter().all(|sequence| sent.contains(sequence)));

        // Recovery: resend due entries over a clean link. The caller chooses
        // the tick and timeout; no new sequence numbers are allocated.
        a.set_conditions(NetworkConditions::default());
        let now = Tick(100);
        let retries: Vec<(u64, Vec<u8>)> = queue
            .due(now, 1)
            .map(|(sequence, bytes)| (sequence, bytes.to_vec()))
            .collect();
        assert_eq!(retries.len(), outstanding.len());
        for (sequence, bytes) in retries {
            a.send(&bytes).unwrap();
            assert!(queue.note_retry(sequence, now));
        }
        while let Ok((_, bytes)) = b.recv() {
            let sequence = sequence_of(&bytes);
            b.send(&sequence.to_le_bytes()).unwrap();
        }
        while let Ok((_, bytes)) = a.recv() {
            queue.acknowledge(sequence_of(&bytes));
        }
        assert_eq!(queue.outstanding().count(), 0);
    }

    #[test]
    fn faults_are_reproducible_for_the_same_seed() {
        fn deliveries(seed: u64) -> Vec<Vec<u8>> {
            let (a, b) = LoopbackLink::pair(NetworkConditions {
                drop: 0.4,
                duplicate: 0.4,
                reorder: 4,
                seed,
            });
            for index in 0..12u8 {
                a.send(&[index]).unwrap();
            }
            let mut received = Vec::new();
            while let Ok((_, bytes)) = b.recv() {
                received.push(bytes);
            }
            received
        }
        assert_eq!(deliveries(42), deliveries(42));
        assert_ne!(deliveries(42), deliveries(43));
    }
}

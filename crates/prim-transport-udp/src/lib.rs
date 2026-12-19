//! A UDP adapter for the transport-agnostic boundary.
//!
//! This is the first concrete socket half. It maps peer addresses to opaque
//! `ConnectionId`s and moves byte arrays; it never inspects payloads, decides
//! authority, or knows what an entity is. Packet envelopes, fragmentation,
//! acks, and session policy stay in `prim-boundary`, and delta/input formats
//! stay in `prim-net`.
//!
//! A real deployment can wrap the returned bytes in `prim_boundary::Packet`
//! and feed them through the same assembler the headless harness uses.

use prim_boundary::ConnectionId;
use std::collections::BTreeMap;
use std::io;
use std::net::{SocketAddr, UdpSocket};
use std::time::Duration;

/// Largest datagram this adapter will accept. Payloads larger than this must
/// be fragmented by `prim_boundary::fragment` before being sent.
pub const MAX_DATAGRAM: usize = u16::MAX as usize;

pub struct UdpAdapter {
    socket: UdpSocket,
    by_addr: BTreeMap<SocketAddr, ConnectionId>,
    by_connection: BTreeMap<ConnectionId, SocketAddr>,
    next_connection: u64,
}

impl UdpAdapter {
    pub fn bind(address: &str) -> io::Result<Self> {
        Ok(Self {
            socket: UdpSocket::bind(address)?,
            by_addr: BTreeMap::new(),
            by_connection: BTreeMap::new(),
            next_connection: 1,
        })
    }

    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.socket.local_addr()
    }

    pub fn set_read_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        self.socket.set_read_timeout(timeout)
    }

    pub fn socket(&self) -> &UdpSocket {
        &self.socket
    }

    /// Assign or look up the stable connection ID for a peer address.
    pub fn connection_for(&mut self, peer: SocketAddr) -> ConnectionId {
        if let Some(&connection) = self.by_addr.get(&peer) {
            return connection;
        }
        let connection = ConnectionId(self.next_connection);
        self.next_connection = self
            .next_connection
            .checked_add(1)
            .expect("connection ID space exhausted");
        self.by_addr.insert(peer, connection);
        self.by_connection.insert(connection, peer);
        connection
    }

    pub fn peer_for(&self, connection: ConnectionId) -> Option<SocketAddr> {
        self.by_connection.get(&connection).copied()
    }

    pub fn connection_count(&self) -> usize {
        self.by_connection.len()
    }

    /// Send already-framed bytes to a known peer. Unknown IDs are an error;
    /// callers must register a peer with `connection_for` first.
    pub fn send(&self, connection: ConnectionId, bytes: &[u8]) -> io::Result<usize> {
        let peer = self
            .by_connection
            .get(&connection)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "unknown connection"))?;
        self.socket.send_to(bytes, peer)
    }

    /// Receive one datagram, registering a previously unseen peer. The
    /// returned ID is stable for subsequent packets from the same address.
    pub fn recv(&mut self) -> io::Result<(ConnectionId, Vec<u8>)> {
        let mut buffer = vec![0u8; MAX_DATAGRAM];
        let (length, peer) = self.socket.recv_from(&mut buffer)?;
        buffer.truncate(length);
        let connection = self.connection_for(peer);
        Ok((connection, buffer))
    }

    /// Drop a peer mapping, e.g. after a timeout. The next datagram from that
    /// address is treated as a new connection.
    pub fn forget(&mut self, connection: ConnectionId) -> bool {
        let Some(peer) = self.by_connection.remove(&connection) else {
            return false;
        };
        self.by_addr.remove(&peer);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use prim_boundary::{
        decode_fragment, decode_offer, decode_packet, decode_reply, encode_fragment, encode_offer,
        encode_packet, encode_reply, fragment, Assembler, Channel, HandshakeNonce, HandshakeOffer,
        HandshakeReply, MessageId, Packet, SessionRegistry, SessionState, HANDSHAKE_NONCE_LEN,
    };
    use prim_core::{EntityAllocator, Tick};
    use prim_math::{Frame, Pose, Vec3};
    use prim_net::{decode_delta, diff, encode_delta, encode_pose, CapabilityId, Snapshot};

    #[test]
    fn datagrams_round_trip_and_peer_ids_are_stable() {
        let mut server = UdpAdapter::bind("127.0.0.1:0").expect("bind server");
        let mut client = UdpAdapter::bind("127.0.0.1:0").expect("bind client");
        let server_addr = server.local_addr().unwrap();
        let client_addr = client.local_addr().unwrap();

        let server_id = client.connection_for(server_addr);
        assert_eq!(server_id, client.connection_for(server_addr));
        assert_eq!(client.peer_for(server_id), Some(server_addr));
        assert_eq!(client.send(server_id, b"input frame").unwrap(), b"input frame".len());

        let (from_client, bytes) = server.recv().unwrap();
        assert_eq!(bytes, b"input frame");
        assert_eq!(server.peer_for(from_client), Some(client_addr));

        server.send(from_client, b"delta").unwrap();
        let (from_server, bytes) = client.recv().unwrap();
        assert_eq!(bytes, b"delta");
        assert_eq!(from_server, server_id);
    }

    #[test]
    fn recv_registers_unknown_peers_and_forget_reassigns() {
        let mut receiver = UdpAdapter::bind("127.0.0.1:0").unwrap();
        let mut sender = UdpAdapter::bind("127.0.0.1:0").unwrap();
        let receiver_addr = receiver.local_addr().unwrap();

        let connection = sender.connection_for(receiver_addr);
        sender.send(connection, b"first").unwrap();
        let (first, bytes) = receiver.recv().unwrap();
        assert_eq!(bytes, b"first");

        let connection = sender.connection_for(receiver_addr);
        sender.send(connection, b"second").unwrap();
        let (same, bytes) = receiver.recv().unwrap();
        assert_eq!(bytes, b"second");
        assert_eq!(same, first);

        assert!(receiver.forget(first));
        assert!(!receiver.forget(first));
        let connection = sender.connection_for(receiver_addr);
        sender.send(connection, b"third").unwrap();
        let (reassigned, bytes) = receiver.recv().unwrap();
        assert_eq!(bytes, b"third");
        assert_ne!(reassigned, first);
        assert_eq!(receiver.connection_count(), 1);
    }

    #[test]
    fn send_to_unknown_connection_fails() {
        let adapter = UdpAdapter::bind("127.0.0.1:0").unwrap();
        let error = adapter.send(ConnectionId(99), b"x").unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
    }

    #[test]
    fn delta_survives_udp_fragments_and_reassembly() {
        let mut server = UdpAdapter::bind("127.0.0.1:0").unwrap();
        let mut client = UdpAdapter::bind("127.0.0.1:0").unwrap();
        let timeout = Some(Duration::from_secs(2));
        server.set_read_timeout(timeout).unwrap();
        client.set_read_timeout(timeout).unwrap();
        let client_id = client.connection_for(server.local_addr().unwrap());

        let mut allocator = EntityAllocator::new();
        let entity = allocator.spawn();
        let capability = CapabilityId(1);
        let pose = Pose::new(Vec3::new(1.0, 2.0, 3.0), Frame::IDENTITY);
        let mut authoritative = Snapshot::new(Tick(7));
        authoritative.set_capability(entity, capability, encode_pose(pose));
        let bytes = encode_delta(&diff(None, &authoritative));

        let packet = Packet {
            connection: client_id,
            sequence: 1,
            ack: None,
            channel: Channel::Reliable,
            payload: bytes,
        };
        let mut parts = fragment(&encode_packet(&packet), 24).unwrap();
        assert!(parts.len() > 1, "a 24-byte MTU must force fragmentation");
        for part in &mut parts {
            part.message = MessageId(1);
        }
        for part in parts.iter().rev() {
            let bytes = encode_fragment(part);
            assert!(bytes.len() <= 24);
            client.send(client_id, &bytes).unwrap();
        }

        let mut assembler = Assembler::default();
        let mut assembled = None;
        for _ in 0..parts.len() {
            let (connection, bytes) = server.recv().unwrap();
            let part = decode_fragment(&bytes).unwrap();
            assembled = assembler.push(connection, part).unwrap();
        }
        let received = decode_packet(&assembled.expect("all fragments arrived")).unwrap();
        let delta = decode_delta(&received.payload).unwrap();
        let restored = delta.apply(&Snapshot::new(Tick(0))).unwrap();
        assert_eq!(restored, authoritative);
    }

    #[test]
    fn handshake_over_udp_opens_a_session() {
        let mut server = UdpAdapter::bind("127.0.0.1:0").unwrap();
        let mut client = UdpAdapter::bind("127.0.0.1:0").unwrap();
        let timeout = Some(Duration::from_secs(2));
        server.set_read_timeout(timeout).unwrap();
        client.set_read_timeout(timeout).unwrap();
        let client_id = client.connection_for(server.local_addr().unwrap());

        let offer = HandshakeOffer::new(
            HandshakeNonce([3; HANDSHAKE_NONCE_LEN]),
            b"resume-hint".to_vec(),
        );
        client.send(client_id, &encode_offer(&offer)).unwrap();
        let (from_client, bytes) = server.recv().unwrap();
        let received = decode_offer(&bytes).unwrap();
        assert_eq!(received, offer);

        let mut sessions = SessionRegistry::default();
        assert!(sessions.open(from_client));
        assert_eq!(sessions.get(from_client).unwrap().state, SessionState::Connecting);

        let reply = HandshakeReply::new(&received, from_client, b"ticket".to_vec());
        server.send(from_client, &encode_reply(&reply)).unwrap();
        let (from_server, bytes) = client.recv().unwrap();
        assert_eq!(from_server, client_id);
        let decoded = decode_reply(&bytes).unwrap();
        assert!(decoded.answers(&offer));
        assert_eq!(decoded.connection, from_client);
        assert_eq!(decoded.payload, b"ticket");

        assert!(sessions.set_state(from_client, SessionState::Active));
        assert_eq!(sessions.get(from_client).unwrap().state, SessionState::Active);
    }
}

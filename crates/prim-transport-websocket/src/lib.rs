//! A minimal, std-only WebSocket adapter for the transport-agnostic boundary.
//!
//! This crate performs the RFC 6455 opening handshake and moves opaque bytes
//! in binary frames over TCP. It maps sockets to `ConnectionId`s and knows
//! nothing about entities, authority, delta payloads, or game rules. Packet
//! envelopes, fragmentation, acks, and session policy stay in `prim-boundary`.
//!
//! Boundary payloads are already fragmented when needed, so WebSocket message
//! fragmentation is rejected rather than silently adding a second ownership
//! layer. Ping frames are answered with pong; close frames end the endpoint's
//! view of the peer. Text frames are accepted as validated UTF-8 bytes, while
//! all sends use binary frames.

mod frame;
mod handshake;

pub use frame::{Role, OPCODE_BINARY, OPCODE_CLOSE, OPCODE_PING, OPCODE_PONG};
pub use handshake::{
    accept_token, client_request, generate_key, parse_client_request, parse_server_response,
    server_response,
};

use prim_boundary::ConnectionId;
use std::collections::BTreeMap;
use std::io;
use std::io::Write;
use std::net::{TcpListener, TcpStream};
use std::time::Duration;

/// Default largest WebSocket payload accepted by an endpoint. Callers can
/// lower it; raising the limit is also a caller decision.
pub const DEFAULT_MAX_PAYLOAD: usize = 16 * 1024 * 1024;

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_HANDSHAKE_HEADER: usize = 8 * 1024;

enum DataRead {
    Data(Vec<u8>),
    NoData,
    Closed,
}

/// Accepting side of one or more WebSocket peers.
pub struct WebSocketServer {
    listener: TcpListener,
    peers: BTreeMap<ConnectionId, TcpStream>,
    next_connection: u64,
    read_timeout: Option<Duration>,
    max_payload: usize,
}

impl WebSocketServer {
    pub fn bind(address: &str) -> io::Result<Self> {
        Ok(Self {
            listener: TcpListener::bind(address)?,
            peers: BTreeMap::new(),
            next_connection: 1,
            read_timeout: None,
            max_payload: DEFAULT_MAX_PAYLOAD,
        })
    }

    pub fn local_addr(&self) -> io::Result<std::net::SocketAddr> {
        self.listener.local_addr()
    }

    pub fn set_read_timeout(&mut self, timeout: Option<Duration>) -> io::Result<()> {
        self.read_timeout = timeout;
        for stream in self.peers.values_mut() {
            stream.set_read_timeout(timeout)?;
        }
        Ok(())
    }

    pub fn set_max_payload(&mut self, max_payload: usize) {
        self.max_payload = max_payload;
    }

    /// Complete one upgrade and assign it a stable opaque connection ID.
    pub fn accept(&mut self) -> io::Result<ConnectionId> {
        let (mut stream, _) = self.listener.accept()?;
        let request = handshake::read_headers(&mut stream, MAX_HANDSHAKE_HEADER, HANDSHAKE_TIMEOUT)?;
        let key = parse_client_request(&request)?;
        stream.write_all(server_response(&key).as_bytes())?;
        stream.set_read_timeout(self.read_timeout)?;

        let connection = ConnectionId(self.next_connection);
        self.next_connection = self
            .next_connection
            .checked_add(1)
            .ok_or_else(|| io::Error::new(io::ErrorKind::Other, "connection ID space exhausted"))?;
        self.peers.insert(connection, stream);
        Ok(connection)
    }

    pub fn peer_count(&self) -> usize {
        self.peers.len()
    }

    pub fn send(&self, connection: ConnectionId, bytes: &[u8]) -> io::Result<usize> {
        let stream = self
            .peers
            .get(&connection)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "unknown connection"))?;
        frame::write_frame(
            &mut &*stream,
            Role::Server,
            OPCODE_BINARY,
            bytes,
            self.max_payload,
        )
    }

    /// Receive one binary payload from any peer. A read timeout yields
    /// `WouldBlock` after all peers have been checked. Closed peers are
    /// removed; later accepts receive a fresh ID.
    pub fn recv(&mut self) -> io::Result<(ConnectionId, Vec<u8>)> {
        let ids: Vec<ConnectionId> = self.peers.keys().copied().collect();
        let mut closed = Vec::new();
        let mut received = None;
        for id in ids {
            let Some(stream) = self.peers.get_mut(&id) else {
                continue;
            };
            match next_data(stream, Role::Server, self.max_payload)? {
                DataRead::Data(payload) => {
                    received = Some((id, payload));
                    break;
                }
                DataRead::NoData => {}
                DataRead::Closed => closed.push(id),
            }
        }
        for id in closed {
            self.peers.remove(&id);
        }
        received.ok_or_else(|| io::Error::new(io::ErrorKind::WouldBlock, "no WebSocket frame available"))
    }

    pub fn forget(&mut self, connection: ConnectionId) -> bool {
        self.peers.remove(&connection).is_some()
    }
}

/// Connecting side of one WebSocket peer.
pub struct WebSocketClient {
    stream: TcpStream,
    connection: ConnectionId,
    read_timeout: Option<Duration>,
    max_payload: usize,
}

impl WebSocketClient {
    pub fn connect(address: &str, host: &str) -> io::Result<Self> {
        let mut stream = TcpStream::connect(address)?;
        let key = generate_key();
        let request = client_request(host, &key)?;
        stream.write_all(request.as_bytes())?;
        let response = handshake::read_headers(&mut stream, MAX_HANDSHAKE_HEADER, HANDSHAKE_TIMEOUT)?;
        parse_server_response(&response, &key)?;
        stream.set_read_timeout(None)?;
        Ok(Self {
            stream,
            connection: ConnectionId(1),
            read_timeout: None,
            max_payload: DEFAULT_MAX_PAYLOAD,
        })
    }

    pub fn connection(&self) -> ConnectionId {
        self.connection
    }

    pub fn set_read_timeout(&mut self, timeout: Option<Duration>) -> io::Result<()> {
        self.read_timeout = timeout;
        self.stream.set_read_timeout(timeout)
    }

    pub fn set_max_payload(&mut self, max_payload: usize) {
        self.max_payload = max_payload;
    }

    pub fn send(&self, bytes: &[u8]) -> io::Result<usize> {
        frame::write_frame(
            &mut &self.stream,
            Role::Client,
            OPCODE_BINARY,
            bytes,
            self.max_payload,
        )
    }

    pub fn recv(&mut self) -> io::Result<Vec<u8>> {
        match next_data(&mut self.stream, Role::Client, self.max_payload)? {
            DataRead::Data(payload) => Ok(payload),
            DataRead::NoData => Err(io::Error::new(io::ErrorKind::WouldBlock, "no WebSocket frame available")),
            DataRead::Closed => Err(io::Error::new(io::ErrorKind::ConnectionAborted, "WebSocket closed")),
        }
    }
}

fn next_data(stream: &mut TcpStream, role: Role, max_payload: usize) -> io::Result<DataRead> {
    loop {
        match frame::read_frame(stream, role, max_payload)? {
            frame::FrameRead::Frame(frame::Frame::Binary(payload)) => return Ok(DataRead::Data(payload)),
            frame::FrameRead::Frame(frame::Frame::Ping(payload)) => {
                frame::write_frame(stream, role, OPCODE_PONG, &payload, max_payload)?;
            }
            frame::FrameRead::Frame(frame::Frame::Pong(_)) => {}
            frame::FrameRead::Frame(frame::Frame::Close(payload)) => {
                frame::write_frame(stream, role, OPCODE_CLOSE, &payload, max_payload)?;
                return Ok(DataRead::Closed);
            }
            frame::FrameRead::NoData => return Ok(DataRead::NoData),
            frame::FrameRead::Closed => return Ok(DataRead::Closed),
        }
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
    use prim_net::{
        decode_clock_sample, decode_delta, encode_clock_sample, encode_delta, encode_pose,
        CapabilityId, ClockSample, Snapshot,
    };
    use std::sync::mpsc;
    use std::thread;

    fn connect_client(
        mut server: WebSocketServer,
    ) -> (WebSocketServer, WebSocketClient, ConnectionId) {
        let address = server.local_addr().unwrap();
        let host = address.to_string();
        let (sender, receiver) = mpsc::channel();
        let acceptor = thread::spawn(move || {
            let connection = server.accept().unwrap();
            sender.send((server, connection)).unwrap();
        });
        let client = WebSocketClient::connect(&address.to_string(), &host).unwrap();
        let (server, connection) = receiver.recv().unwrap();
        acceptor.join().unwrap();
        (server, client, connection)
    }

    fn pair() -> (WebSocketServer, WebSocketClient, ConnectionId) {
        let server = WebSocketServer::bind("127.0.0.1:0").unwrap();
        let (mut server, mut client, connection) = connect_client(server);
        let timeout = Some(Duration::from_secs(2));
        server.set_read_timeout(timeout).unwrap();
        client.set_read_timeout(timeout).unwrap();
        (server, client, connection)
    }

    #[test]
    fn binary_payloads_round_trip_over_websocket() {
        let (mut server, mut client, connection) = pair();
        assert_eq!(server.peer_count(), 1);
        assert_eq!(client.send(b"client bytes").unwrap(), b"client bytes".len() + 6);
        assert_eq!(server.recv().unwrap(), (connection, b"client bytes".to_vec()));
        server.send(connection, b"server bytes").unwrap();
        assert_eq!(client.recv().unwrap(), b"server bytes");

        assert!(server.forget(connection));
        assert_eq!(server.peer_count(), 0);
    }

    #[test]
    fn boundary_delta_survives_websocket_fragments() {
        let (mut server, client, connection) = pair();
        let mut allocator = EntityAllocator::new();
        let entity = allocator.spawn();
        let capability = CapabilityId(1);
        let pose = Pose::new(Vec3::new(1.0, 2.0, 3.0), Frame::IDENTITY);
        let mut authoritative = Snapshot::new(Tick(7));
        authoritative.set_capability(entity, capability, encode_pose(pose));
        let bytes = encode_delta(&prim_net::diff(None, &authoritative));

        let packet = Packet {
            connection,
            sequence: 1,
            ack: None,
            channel: Channel::Reliable,
            payload: bytes,
        };
        let mut parts = fragment(&encode_packet(&packet), 24).unwrap();
        assert!(parts.len() > 1);
        for part in &mut parts {
            part.message = MessageId(1);
        }
        for part in parts.iter().rev() {
            client.send(&encode_fragment(part)).unwrap();
        }

        let mut assembler = Assembler::default();
        let mut assembled = None;
        for _ in 0..parts.len() {
            let (from, bytes) = server.recv().unwrap();
            assert_eq!(from, connection);
            let part = decode_fragment(&bytes).unwrap();
            assembled = assembler.push(from, part).unwrap();
        }
        let received = decode_packet(&assembled.unwrap()).unwrap();
        let restored = decode_delta(&received.payload)
            .unwrap()
            .apply(&Snapshot::new(Tick(0)))
            .unwrap();
        assert_eq!(restored, authoritative);
    }

    #[test]
    fn clock_sample_and_handshake_messages_cross_websocket() {
        let (mut server, mut client, connection) = pair();
        let sample = ClockSample {
            local_send: Tick(100),
            remote_receive: Tick(110),
            remote_send: Tick(112),
            local_receive: Tick(118),
        };
        client.send(&encode_clock_sample(&sample)).unwrap();
        let (_, bytes) = server.recv().unwrap();
        assert_eq!(decode_clock_sample(&bytes).unwrap(), sample);

        let offer = HandshakeOffer::new(
            HandshakeNonce([4; HANDSHAKE_NONCE_LEN]),
            b"resume-hint".to_vec(),
        );
        client.send(&encode_offer(&offer)).unwrap();
        let (from, bytes) = server.recv().unwrap();
        let received = decode_offer(&bytes).unwrap();
        assert_eq!(received, offer);

        let mut sessions = SessionRegistry::default();
        assert!(sessions.open(from));
        let reply = HandshakeReply::new(&received, from, b"ticket".to_vec());
        server.send(connection, &encode_reply(&reply)).unwrap();
        let bytes = client.recv().unwrap();
        let decoded = decode_reply(&bytes).unwrap();
        assert!(decoded.answers(&offer));
        assert!(sessions.set_state(from, SessionState::Active));
    }

    #[test]
    fn read_timeout_does_not_block_other_peers() {
        let (server, client, connection) = pair();
        let (mut server, mut second, second_connection) = connect_client(server);
        server.set_read_timeout(Some(Duration::from_millis(10))).unwrap();
        second.set_read_timeout(Some(Duration::from_millis(10))).unwrap();

        second.send(b"second").unwrap();
        assert_eq!(server.recv().unwrap(), (second_connection, b"second".to_vec()));
        assert!(client.send(b"first").is_ok());
        assert_eq!(server.recv().unwrap(), (connection, b"first".to_vec()));
    }
}

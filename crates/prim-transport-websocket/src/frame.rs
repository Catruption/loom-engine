//! Minimal RFC 6455 binary frame codec over `TcpStream`.
//!
//! Boundary payloads are opaque bytes, so this codec carries binary frames and
//! treats text frames as validated UTF-8 byte payloads. WebSocket message
//! fragmentation is rejected because `prim_boundary` already owns message
//! fragmentation and reassembly; two layers of it would hide ownership.

use std::io;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

pub const OPCODE_BINARY: u8 = 0x2;
pub const OPCODE_CLOSE: u8 = 0x8;
pub const OPCODE_PING: u8 = 0x9;
pub const OPCODE_PONG: u8 = 0xA;

const FIN: u8 = 0x80;
const MASK: u8 = 0x80;

static MASK_COUNTER: AtomicU64 = AtomicU64::new(1);

/// Which side of an RFC 6455 connection owns this endpoint.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    /// Client frames must be masked.
    Client,
    /// Server frames must not be masked.
    Server,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Frame {
    Binary(Vec<u8>),
    Ping(Vec<u8>),
    Pong(Vec<u8>),
    Close(Vec<u8>),
}

pub enum FrameRead {
    Frame(Frame),
    NoData,
    Closed,
}

pub fn encode_frame(role: Role, opcode: u8, payload: &[u8], max_payload: usize) -> io::Result<Vec<u8>> {
    if payload.len() > max_payload {
        return Err(invalid("WebSocket frame exceeds the configured payload limit"));
    }
    if opcode >= OPCODE_CLOSE && payload.len() > 125 {
        return Err(invalid("WebSocket control frame exceeds 125 bytes"));
    }
    let masked = matches!(role, Role::Client);
    let mut bytes = Vec::with_capacity(payload.len() + 14);
    bytes.push(FIN | opcode);
    write_length(&mut bytes, payload.len(), masked);
    if masked {
        let key = next_mask();
        bytes.extend_from_slice(&key);
        bytes.extend(payload.iter().enumerate().map(|(index, byte)| byte ^ key[index % 4]));
    } else {
        bytes.extend_from_slice(payload);
    }
    Ok(bytes)
}

pub fn decode_frame(role: Role, bytes: &[u8], max_payload: usize) -> io::Result<Frame> {
    if bytes.len() < 2 {
        return Err(invalid("WebSocket frame header is truncated"));
    }
    if bytes[0] & 0x70 != 0 {
        return Err(invalid("WebSocket reserved bits must be zero"));
    }
    if bytes[0] & FIN == 0 {
        return Err(invalid("fragmented WebSocket messages are not supported"));
    }
    let opcode = bytes[0] & 0x0f;
    let masked = bytes[1] & MASK != 0;
    if masked != matches!(role, Role::Server) {
        return Err(invalid("WebSocket frame has the wrong masking direction"));
    }
    let (payload_len, mut offset) = read_length(bytes)?;
    if payload_len > max_payload {
        return Err(invalid("WebSocket frame exceeds the configured payload limit"));
    }
    if opcode >= OPCODE_CLOSE && payload_len > 125 {
        return Err(invalid("WebSocket control frame exceeds 125 bytes"));
    }
    let mask = if masked {
        let key: [u8; 4] = bytes
            .get(offset..offset + 4)
            .ok_or_else(|| invalid("WebSocket mask key is truncated"))?
            .try_into()
            .expect("slice has four bytes");
        offset += 4;
        Some(key)
    } else {
        None
    };
    let encoded = bytes
        .get(offset..offset + payload_len)
        .ok_or_else(|| invalid("WebSocket payload is truncated"))?;
    let payload = match mask {
        Some(key) => encoded
            .iter()
            .enumerate()
            .map(|(index, byte)| byte ^ key[index % 4])
            .collect(),
        None => encoded.to_vec(),
    };

    match opcode {
        OPCODE_BINARY => Ok(Frame::Binary(payload)),
        0x1 => {
            std::str::from_utf8(&payload).map_err(|_| invalid("WebSocket text is not UTF-8"))?;
            Ok(Frame::Binary(payload))
        }
        OPCODE_PING => Ok(Frame::Ping(payload)),
        OPCODE_PONG => Ok(Frame::Pong(payload)),
        OPCODE_CLOSE => Ok(Frame::Close(payload)),
        _ => Err(invalid("unsupported WebSocket opcode")),
    }
}

/// Read one frame from a stream. `NoData` means the read timeout elapsed
/// before a first header byte arrived; a timeout after the first byte is an
/// error because part of a frame has already been consumed.
pub fn read_frame(stream: &mut TcpStream, role: Role, max_payload: usize) -> io::Result<FrameRead> {
    let mut head = [0u8; 2];
    match stream.read(&mut head[..1]) {
        Ok(0) => return Ok(FrameRead::Closed),
        Ok(_) => {}
        Err(error)
            if matches!(error.kind(), io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock) =>
        {
            return Ok(FrameRead::NoData)
        }
        Err(error) => return Err(error),
    }
    stream.read_exact(&mut head[1..])?;

    let len_code = head[1] & 0x7f;
    let extension = match len_code {
        126 => 2,
        127 => 8,
        _ => 0,
    };
    let mut bytes = head.to_vec();
    if extension > 0 {
        let mut extra = vec![0u8; extension];
        stream.read_exact(&mut extra)?;
        bytes.extend_from_slice(&extra);
    }
    let (payload_len, _) = read_length(&bytes)?;
    if payload_len > max_payload {
        return Err(invalid("WebSocket frame exceeds the configured payload limit"));
    }
    if head[1] & MASK != 0 {
        let mut key = [0u8; 4];
        stream.read_exact(&mut key)?;
        bytes.extend_from_slice(&key);
    }
    let mut payload = vec![0u8; payload_len];
    stream.read_exact(&mut payload)?;
    bytes.extend_from_slice(&payload);
    decode_frame(role, &bytes, max_payload).map(FrameRead::Frame)
}

pub fn write_frame<W: Write>(
    writer: &mut W,
    role: Role,
    opcode: u8,
    payload: &[u8],
    max_payload: usize,
) -> io::Result<usize> {
    let bytes = encode_frame(role, opcode, payload, max_payload)?;
    let length = bytes.len();
    writer.write_all(&bytes)?;
    Ok(length)
}

fn write_length(bytes: &mut Vec<u8>, length: usize, masked: bool) {
    let mask_bit = if masked { MASK } else { 0 };
    if length < 126 {
        bytes.push(mask_bit | length as u8);
    } else if length <= u16::MAX as usize {
        bytes.push(mask_bit | 126);
        bytes.extend_from_slice(&(length as u16).to_be_bytes());
    } else {
        bytes.push(mask_bit | 127);
        bytes.extend_from_slice(&(length as u64).to_be_bytes());
    }
}

fn read_length(bytes: &[u8]) -> io::Result<(usize, usize)> {
    let code = bytes.get(1).map(|byte| byte & 0x7f).ok_or_else(|| invalid("WebSocket frame header is truncated"))?;
    match code {
        0..=125 => Ok((code as usize, 2)),
        126 => {
            let raw = bytes
                .get(2..4)
                .ok_or_else(|| invalid("WebSocket 16-bit length is truncated"))?;
            Ok((u16::from_be_bytes([raw[0], raw[1]]) as usize, 4))
        }
        127 => {
            let raw = bytes
                .get(2..10)
                .ok_or_else(|| invalid("WebSocket 64-bit length is truncated"))?;
            let length = u64::from_be_bytes([
                raw[0], raw[1], raw[2], raw[3], raw[4], raw[5], raw[6], raw[7],
            ]);
            let length = usize::try_from(length)
                .map_err(|_| invalid("WebSocket frame length exceeds this platform"))?;
            Ok((length, 10))
        }
        _ => Err(invalid("invalid WebSocket length code")),
    }
}

fn next_mask() -> [u8; 4] {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .subsec_nanos() as u64;
    let mut seed = nanos ^ MASK_COUNTER.fetch_add(1, Ordering::Relaxed).wrapping_mul(0x9e3779b97f4a7c15);
    seed ^= seed >> 16;
    seed.to_le_bytes()[..4]
        .try_into()
        .expect("slice has four bytes")
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn client_frames_are_masked_and_decode_on_the_server() {
        let bytes = encode_frame(Role::Client, OPCODE_BINARY, b"hello", 64).unwrap();
        assert_ne!(bytes[1] & MASK, 0);
        assert_eq!(
            decode_frame(Role::Server, &bytes, 64).unwrap(),
            Frame::Binary(b"hello".to_vec())
        );
        assert!(decode_frame(Role::Client, &bytes, 64).is_err());
    }

    #[test]
    fn server_frames_are_unmasked_and_decode_on_the_client() {
        let bytes = encode_frame(Role::Server, OPCODE_BINARY, &[7, 8, 9], 64).unwrap();
        assert_eq!(bytes[1] & MASK, 0);
        assert_eq!(
            decode_frame(Role::Client, &bytes, 64).unwrap(),
            Frame::Binary(vec![7, 8, 9])
        );
        assert!(decode_frame(Role::Server, &bytes, 64).is_err());
    }

    #[test]
    fn control_frames_round_trip_but_fragmentation_and_limits_are_rejected() {
        let ping = encode_frame(Role::Server, OPCODE_PING, b"ping", 64).unwrap();
        assert_eq!(decode_frame(Role::Client, &ping, 64).unwrap(), Frame::Ping(b"ping".to_vec()));

        let fragmented = vec![0x02, 0x02, b'a', b'b'];
        assert!(decode_frame(Role::Client, &fragmented, 64).is_err());
        assert!(encode_frame(Role::Server, OPCODE_BINARY, &[0; 20], 16).is_err());
        assert!(encode_frame(Role::Server, OPCODE_PING, &[0; 126], 1024).is_err());
    }
}

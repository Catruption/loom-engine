//! Minimal RFC 6455 opening handshake helpers.
//!
//! This is transport plumbing, not game logic: it proves the HTTP upgrade
//! shape and echoes the accept token. Tickets, identity, and whether a peer
//! should be allowed in remain caller policy and opaque payload data.

use std::io;
use std::io::Read;
use std::net::TcpStream;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const GUID: &[u8] = b"258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn generate_key() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos() as u64;
    let pid = std::process::id() as u64;
    let mut seed = nanos ^ pid.rotate_left(17);
    let mut raw = [0u8; 16];
    for chunk in raw.chunks_exact_mut(8) {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        chunk.copy_from_slice(&seed.to_le_bytes());
    }
    base64_encode(&raw)
}

pub fn accept_token(key: &str) -> String {
    let mut input = key.as_bytes().to_vec();
    input.extend_from_slice(GUID);
    base64_encode(&sha1(&input))
}

pub fn client_request(host: &str, key: &str) -> io::Result<String> {
    if host.is_empty() || host.contains('\r') || host.contains('\n') {
        return Err(invalid("invalid WebSocket Host header"));
    }
    if key.is_empty() || key.contains('\r') || key.contains('\n') {
        return Err(invalid("invalid WebSocket key"));
    }
    Ok(format!(
        "GET / HTTP/1.1\r\n\
         Host: {host}\r\n\
         Upgrade: websocket\r\n\
         Connection: Upgrade\r\n\
         Sec-WebSocket-Key: {key}\r\n\
         Sec-WebSocket-Version: 13\r\n\
         \r\n"
    ))
}

/// Parse a client upgrade request and return its key for the accept token.
pub fn parse_client_request(bytes: &[u8]) -> io::Result<String> {
    let lines = header_lines(bytes)?;
    let request = lines.first().copied().unwrap_or("");
    if !request.starts_with("GET ") || !request.ends_with(" HTTP/1.1") {
        return Err(invalid("expected an HTTP/1.1 GET upgrade request"));
    }
    let key = header_value(&lines, "Sec-WebSocket-Key")
        .ok_or_else(|| invalid("missing Sec-WebSocket-Key"))?;
    let decoded = base64_decode(key)
        .ok_or_else(|| invalid("Sec-WebSocket-Key is not base64"))?;
    if decoded.len() != 16 {
        return Err(invalid("Sec-WebSocket-Key must decode to 16 bytes"));
    }
    if !header_value(&lines, "Upgrade")
        .is_some_and(|value| value.eq_ignore_ascii_case("websocket"))
    {
        return Err(invalid("missing websocket Upgrade header"));
    }
    if !header_value(&lines, "Connection")
        .is_some_and(|value| contains_ignore_ascii_case(value, "upgrade"))
    {
        return Err(invalid("missing Upgrade connection header"));
    }
    if header_value(&lines, "Sec-WebSocket-Version") != Some("13") {
        return Err(invalid("unsupported WebSocket version"));
    }
    Ok(key.to_owned())
}

pub fn server_response(key: &str) -> String {
    format!(
        "HTTP/1.1 101 Switching Protocols\r\n\
         Upgrade: websocket\r\n\
         Connection: Upgrade\r\n\
         Sec-WebSocket-Accept: {}\r\n\
         \r\n",
        accept_token(key)
    )
}

pub fn parse_server_response(bytes: &[u8], key: &str) -> io::Result<()> {
    let lines = header_lines(bytes)?;
    let status = lines.first().copied().unwrap_or("");
    if !status.starts_with("HTTP/1.1 101") && !status.starts_with("HTTP/1.0 101") {
        return Err(invalid("WebSocket upgrade was not accepted"));
    }
    if !header_value(&lines, "Upgrade")
        .is_some_and(|value| value.eq_ignore_ascii_case("websocket"))
    {
        return Err(invalid("missing websocket Upgrade header"));
    }
    if !header_value(&lines, "Connection")
        .is_some_and(|value| contains_ignore_ascii_case(value, "upgrade"))
    {
        return Err(invalid("missing Upgrade connection header"));
    }
    let accept = header_value(&lines, "Sec-WebSocket-Accept")
        .ok_or_else(|| invalid("missing Sec-WebSocket-Accept"))?;
    if accept != accept_token(key) {
        return Err(invalid("Sec-WebSocket-Accept does not match the key"));
    }
    Ok(())
}

/// Read one HTTP header block, including its terminating blank line.
pub fn read_headers(
    stream: &mut TcpStream,
    max_len: usize,
    timeout: Duration,
) -> io::Result<Vec<u8>> {
    stream.set_read_timeout(Some(timeout))?;
    let mut bytes = Vec::new();
    let mut byte = [0u8; 1];
    while bytes.len() < max_len {
        match stream.read(&mut byte) {
            Ok(0) => return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "handshake closed")),
            Ok(_) => {
                bytes.push(byte[0]);
                if bytes.ends_with(b"\r\n\r\n") {
                    return Ok(bytes);
                }
            }
            Err(error)
                if matches!(error.kind(), io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock) =>
            {
                return Err(io::Error::new(io::ErrorKind::TimedOut, "handshake timed out"));
            }
            Err(error) => return Err(error),
        }
    }
    Err(invalid("WebSocket headers exceed the configured limit"))
}

fn header_lines(bytes: &[u8]) -> io::Result<Vec<&str>> {
    let text = std::str::from_utf8(bytes).map_err(|_| invalid("handshake is not UTF-8"))?;
    let end = text
        .find("\r\n\r\n")
        .ok_or_else(|| invalid("handshake header block is incomplete"))?;
    let head = &text[..end];
    let lines: Vec<&str> = head.split("\r\n").collect();
    if lines.is_empty() {
        return Err(invalid("empty handshake"));
    }
    Ok(lines)
}

fn header_value<'a>(lines: &'a [&'a str], name: &str) -> Option<&'a str> {
    lines.iter().skip(1).find_map(|line| {
        let (key, value) = line.split_once(':')?;
        key.trim().eq_ignore_ascii_case(name).then(|| value.trim())
    })
}

fn contains_ignore_ascii_case(haystack: &str, needle: &str) -> bool {
    haystack
        .to_ascii_lowercase()
        .split(|ch| ch == ',' || ch == ' ')
        .any(|part| part == needle)
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn base64_encode(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let a = chunk[0];
        let b = *chunk.get(1).unwrap_or(&0);
        let c = *chunk.get(2).unwrap_or(&0);
        out.push(B64[(a >> 2) as usize] as char);
        out.push(B64[(((a & 0x03) << 4) | (b >> 4)) as usize] as char);
        if chunk.len() > 1 {
            out.push(B64[(((b & 0x0f) << 2) | (c >> 6)) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(B64[(c & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

fn base64_decode(text: &str) -> Option<Vec<u8>> {
    if text.len() % 4 != 0 {
        return None;
    }
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len() / 4 * 3);
    for chunk in bytes.chunks(4) {
        let first_pad = chunk.iter().position(|&byte| byte == b'=');
        let padded = match first_pad {
            None => 0,
            Some(2) if chunk[3] == b'=' => 2,
            Some(3) => 1,
            _ => return None,
        };
        let mut values = [0u8; 4];
        for (index, &byte) in chunk.iter().enumerate().take(4 - padded) {
            values[index] = B64.iter().position(|&entry| entry == byte)? as u8;
        }
        let combined = ((values[0] as u32) << 18)
            | ((values[1] as u32) << 12)
            | ((values[2] as u32) << 6)
            | values[3] as u32;
        out.push((combined >> 16) as u8);
        if padded < 2 {
            out.push((combined >> 8) as u8);
        }
        if padded < 1 {
            out.push(combined as u8);
        }
    }
    Some(out)
}

fn sha1(data: &[u8]) -> [u8; 20] {
    let mut hash = [
        0x67452301u32,
        0xefcdab89,
        0x98badcfe,
        0x10325476,
        0xc3d2e1f0,
    ];
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut message = data.to_vec();
    message.push(0x80);
    while message.len() % 64 != 56 {
        message.push(0);
    }
    message.extend_from_slice(&bit_len.to_be_bytes());

    for block in message.chunks_exact(64) {
        let mut words = [0u32; 80];
        for (index, word) in words[..16].iter_mut().enumerate() {
            let offset = index * 4;
            *word = u32::from_be_bytes([
                block[offset],
                block[offset + 1],
                block[offset + 2],
                block[offset + 3],
            ]);
        }
        for index in 16..80 {
            words[index] = (words[index - 3]
                ^ words[index - 8]
                ^ words[index - 14]
                ^ words[index - 16])
                .rotate_left(1);
        }

        let (mut a, mut b, mut c, mut d, mut e) =
            (hash[0], hash[1], hash[2], hash[3], hash[4]);
        for (index, &word) in words.iter().enumerate() {
            let (function, constant) = match index {
                0..=19 => ((b & c) | ((!b) & d), 0x5a827999),
                20..=39 => (b ^ c ^ d, 0x6ed9eba1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8f1bbcdc),
                _ => (b ^ c ^ d, 0xca62c1d6),
            };
            let next = a
                .rotate_left(5)
                .wrapping_add(function)
                .wrapping_add(e)
                .wrapping_add(constant)
                .wrapping_add(word);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = next;
        }
        hash[0] = hash[0].wrapping_add(a);
        hash[1] = hash[1].wrapping_add(b);
        hash[2] = hash[2].wrapping_add(c);
        hash[3] = hash[3].wrapping_add(d);
        hash[4] = hash[4].wrapping_add(e);
    }

    let mut out = [0u8; 20];
    for (index, word) in hash.iter().enumerate() {
        out[index * 4..index * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha1_matches_known_vectors() {
        assert_eq!(
            base64_encode(&sha1(b"abc")),
            "qZk+NkcGgWq6PiVxeFDCbJzQ2J0="
        );
        assert_eq!(
            accept_token("dGhlIHNhbXBsZSBub25jZQ=="),
            "s3pPLMBiTxaQ9kYGzzhZRbK+xOo="
        );
    }

    #[test]
    fn base64_round_trips_and_rejects_bad_padding() {
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"f"), "Zg==");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert_eq!(base64_encode(b"foo"), "Zm9v");
        assert_eq!(base64_decode("Zg=="), Some(b"f".to_vec()));
        assert_eq!(base64_decode("Zm8="), Some(b"fo".to_vec()));
        assert_eq!(base64_decode("Zm9v"), Some(b"foo".to_vec()));
        assert_eq!(base64_decode("Zg="), None);
        assert_eq!(base64_decode("Zm8=="), None);
    }

    #[test]
    fn upgrade_request_and_response_parse() {
        let key = generate_key();
        let request = client_request("example.test:8080", &key).unwrap();
        assert_eq!(parse_client_request(request.as_bytes()).unwrap(), key);

        let response = server_response(&key);
        assert!(parse_server_response(response.as_bytes(), &key).is_ok());
        assert!(parse_server_response(response.as_bytes(), &generate_key()).is_err());
    }

    #[test]
    fn malformed_upgrades_are_rejected() {
        let key = generate_key();
        let missing_version = format!(
            "GET / HTTP/1.1\r\nHost: x\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {key}\r\n\r\n"
        );
        assert!(parse_client_request(missing_version.as_bytes()).is_err());

        let bad_host = client_request("bad\r\nHost: injected", &key);
        assert!(bad_host.is_err());
        assert!(parse_server_response(b"HTTP/1.1 400 Bad Request\r\n\r\n", &key).is_err());
    }
}

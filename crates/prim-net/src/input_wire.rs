//! Versioned wire format for timestamped input frames.
//!
//! This is the client-to-server half of the shared timeline: a platform
//! adapter produces `InputFrame`s locally, and this module turns them into
//! bytes that the boundary can envelope and fragment. It does not authenticate
//! a sender, accept a client position, or decide which tick is authoritative.
//!
//! Action names are open UTF-8 strings and are sent in full on every frame in
//! the order defined by `InputFrame`'s action map. Projects that need a tighter
//! packet can map their action paths to short names before producing a frame;
//! the wire format remains generic.
//!
//! Frame layout (version 1, little-endian, LEB128 integers):
//!
//! ```text
//! tick, sequence, action_count,
//! [name_len, name_utf8, kind:u8, value...]
//! ```
//!
//! Kinds: 0 digital (one byte), 1 scalar (f32), 2 vector2 (two f32),
//! 3 vector3 (three f32). A batch prefixes a stream ID and frame count and
//! then carries frame bodies without repeating the version byte.

use crate::{read_varint, write_varint};
use prim_core::Tick;
use prim_input::{ActionId, InputFrame, InputStreamId, InputValue};
use prim_math::{Vec2, Vec3};

const INPUT_VERSION: u8 = 1;

const DIGITAL: u8 = 0;
const SCALAR: u8 = 1;
const VECTOR2: u8 = 2;
const VECTOR3: u8 = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputWireError {
    UnsupportedVersion(u8),
    Truncated,
    InvalidVarint,
    InvalidLength,
    InvalidUtf8,
    InvalidAction,
    InvalidKind(u8),
    NonFinite,
    DuplicateAction,
    TrailingBytes,
}

impl std::fmt::Display for InputWireError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnsupportedVersion(version) => write!(f, "unsupported input version {version}"),
            Self::Truncated => write!(f, "input packet ended early"),
            Self::InvalidVarint => write!(f, "invalid varint in input packet"),
            Self::InvalidLength => write!(f, "length field exceeds remaining input bytes"),
            Self::InvalidUtf8 => write!(f, "action name is not UTF-8"),
            Self::InvalidAction => write!(f, "action name is empty"),
            Self::InvalidKind(kind) => write!(f, "unknown input value kind {kind}"),
            Self::NonFinite => write!(f, "input value is not finite"),
            Self::DuplicateAction => write!(f, "duplicate action name in input frame"),
            Self::TrailingBytes => write!(f, "unread bytes remain after input packet"),
        }
    }
}

impl std::error::Error for InputWireError {}

impl From<crate::DeltaError> for InputWireError {
    fn from(error: crate::DeltaError) -> Self {
        match error {
            crate::DeltaError::InvalidVarint => Self::InvalidVarint,
            crate::DeltaError::InvalidLength => Self::InvalidLength,
            _ => Self::Truncated,
        }
    }
}

pub fn encode_input_frame(frame: &InputFrame) -> Vec<u8> {
    let mut bytes = vec![INPUT_VERSION];
    encode_frame_body(frame, &mut bytes);
    bytes
}

pub fn decode_input_frame(bytes: &[u8]) -> Result<InputFrame, InputWireError> {
    let mut offset = 0;
    let version = *bytes.first().ok_or(InputWireError::Truncated)?;
    offset += 1;
    if version != INPUT_VERSION {
        return Err(InputWireError::UnsupportedVersion(version));
    }
    let frame = decode_frame_body(bytes, &mut offset)?;
    if offset != bytes.len() {
        return Err(InputWireError::TrailingBytes);
    }
    Ok(frame)
}

/// Encode several frames from one stream. Replays can send a burst after
/// packet loss without inventing a new frame format.
pub fn encode_input_batch(stream: InputStreamId, frames: &[InputFrame]) -> Vec<u8> {
    let mut bytes = vec![INPUT_VERSION];
    write_varint(&mut bytes, stream.0);
    write_varint(&mut bytes, frames.len() as u64);
    for frame in frames {
        encode_frame_body(frame, &mut bytes);
    }
    bytes
}

pub fn decode_input_batch(bytes: &[u8]) -> Result<(InputStreamId, Vec<InputFrame>), InputWireError> {
    let mut offset = 0;
    let version = *bytes.first().ok_or(InputWireError::Truncated)?;
    offset += 1;
    if version != INPUT_VERSION {
        return Err(InputWireError::UnsupportedVersion(version));
    }
    let stream = InputStreamId(read_varint(bytes, &mut offset)?);
    let count = read_count(bytes, &mut offset)?;
    let mut frames = Vec::with_capacity(count);
    for _ in 0..count {
        frames.push(decode_frame_body(bytes, &mut offset)?);
    }
    if offset != bytes.len() {
        return Err(InputWireError::TrailingBytes);
    }
    Ok((stream, frames))
}

fn encode_frame_body(frame: &InputFrame, bytes: &mut Vec<u8>) {
    write_varint(bytes, frame.tick.0);
    write_varint(bytes, frame.sequence);
    write_varint(bytes, frame.actions().count() as u64);
    for (action, value) in frame.actions() {
        write_blob(bytes, action.as_str().as_bytes());
        match value {
            InputValue::Digital(pressed) => {
                bytes.push(DIGITAL);
                bytes.push(u8::from(pressed));
            }
            InputValue::Scalar(scalar) => {
                bytes.push(SCALAR);
                bytes.extend_from_slice(&scalar.to_le_bytes());
            }
            InputValue::Vector2(vector) => {
                bytes.push(VECTOR2);
                bytes.extend_from_slice(&vector.x.to_le_bytes());
                bytes.extend_from_slice(&vector.y.to_le_bytes());
            }
            InputValue::Vector3(vector) => {
                bytes.push(VECTOR3);
                bytes.extend_from_slice(&vector.x.to_le_bytes());
                bytes.extend_from_slice(&vector.y.to_le_bytes());
                bytes.extend_from_slice(&vector.z.to_le_bytes());
            }
        }
    }
}

fn decode_frame_body(bytes: &[u8], offset: &mut usize) -> Result<InputFrame, InputWireError> {
    let tick = Tick(read_varint(bytes, offset)?);
    let sequence = read_varint(bytes, offset)?;
    let count = read_count(bytes, offset)?;
    let mut frame = InputFrame::new(tick, sequence);
    let mut seen = std::collections::BTreeSet::new();
    for _ in 0..count {
        let name = read_blob(bytes, offset)?;
        let name = std::str::from_utf8(name).map_err(|_| InputWireError::InvalidUtf8)?;
        let action = ActionId::new(name.to_owned()).map_err(|_| InputWireError::InvalidAction)?;
        if !seen.insert(action.clone()) {
            return Err(InputWireError::DuplicateAction);
        }
        let kind = *bytes.get(*offset).ok_or(InputWireError::Truncated)?;
        *offset += 1;
        let value = match kind {
            DIGITAL => match read_byte(bytes, offset)? {
                0 => InputValue::Digital(false),
                1 => InputValue::Digital(true),
                _ => return Err(InputWireError::InvalidKind(kind)),
            },
            SCALAR => InputValue::Scalar(read_f32(bytes, offset)?),
            VECTOR2 => InputValue::Vector2(Vec2::new(
                read_f32(bytes, offset)?,
                read_f32(bytes, offset)?,
            )),
            VECTOR3 => InputValue::Vector3(Vec3::new(
                read_f32(bytes, offset)?,
                read_f32(bytes, offset)?,
                read_f32(bytes, offset)?,
            )),
            _ => return Err(InputWireError::InvalidKind(kind)),
        };
        frame.set(action, value).map_err(|_| InputWireError::NonFinite)?;
    }
    Ok(frame)
}

fn read_count(bytes: &[u8], offset: &mut usize) -> Result<usize, InputWireError> {
    let count = read_varint(bytes, offset)?;
    // Each action or frame consumes at least one byte.
    if count > bytes.len() as u64 || count > usize::MAX as u64 {
        return Err(InputWireError::InvalidLength);
    }
    Ok(count as usize)
}

fn write_blob(bytes: &mut Vec<u8>, blob: &[u8]) {
    write_varint(bytes, blob.len() as u64);
    bytes.extend_from_slice(blob);
}

fn read_blob<'a>(bytes: &'a [u8], offset: &mut usize) -> Result<&'a [u8], InputWireError> {
    let length = read_varint(bytes, offset)?;
    if length > bytes.len() as u64 {
        return Err(InputWireError::InvalidLength);
    }
    let end = offset
        .checked_add(length as usize)
        .ok_or(InputWireError::InvalidLength)?;
    let blob = bytes.get(*offset..end).ok_or(InputWireError::Truncated)?;
    *offset = end;
    Ok(blob)
}

fn read_byte(bytes: &[u8], offset: &mut usize) -> Result<u8, InputWireError> {
    let byte = *bytes.get(*offset).ok_or(InputWireError::Truncated)?;
    *offset += 1;
    Ok(byte)
}

fn read_f32(bytes: &[u8], offset: &mut usize) -> Result<f32, InputWireError> {
    let end = offset.checked_add(4).ok_or(InputWireError::Truncated)?;
    let chunk = bytes.get(*offset..end).ok_or(InputWireError::Truncated)?;
    *offset = end;
    Ok(f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(tick: u64, sequence: u64) -> InputFrame {
        let mut frame = InputFrame::new(Tick(tick), sequence);
        frame
            .set(ActionId::new("move").unwrap(), InputValue::Vector2(Vec2::new(1.5, -2.25)))
            .unwrap();
        frame
            .set(ActionId::new("jump").unwrap(), InputValue::Digital(true))
            .unwrap();
        frame
            .set(ActionId::new("look").unwrap(), InputValue::Vector3(Vec3::new(0.0, 1.0, -3.5)))
            .unwrap();
        frame
            .set(ActionId::new("throttle").unwrap(), InputValue::Scalar(0.75))
            .unwrap();
        frame
    }

    #[test]
    fn frame_round_trips_all_value_kinds() {
        let original = frame(17, 9);
        let bytes = encode_input_frame(&original);
        assert_eq!(decode_input_frame(&bytes).unwrap(), original);
        assert_eq!(encode_input_frame(&original), encode_input_frame(&original));
    }

    #[test]
    fn empty_frame_round_trips() {
        let original = InputFrame::new(Tick(3), 1);
        assert_eq!(decode_input_frame(&encode_input_frame(&original)).unwrap(), original);
    }

    #[test]
    fn batch_round_trips_multiple_ticks() {
        let frames: Vec<_> = (0..4).map(|tick| frame(10 + tick, tick)).collect();
        let bytes = encode_input_batch(InputStreamId(8), &frames);
        let (stream, decoded) = decode_input_batch(&bytes).unwrap();
        assert_eq!(stream, InputStreamId(8));
        assert_eq!(decoded, frames);
    }

    #[test]
    fn frame_decode_rejects_corrupt_packets() {
        let bytes = encode_input_frame(&frame(1, 1));
        assert_eq!(decode_input_frame(&[]), Err(InputWireError::Truncated));
        assert_eq!(decode_input_frame(&[2]), Err(InputWireError::UnsupportedVersion(2)));
        assert_eq!(decode_input_frame(&bytes[..4]), Err(InputWireError::Truncated));

        let mut trailing = bytes.clone();
        trailing.push(0);
        assert_eq!(decode_input_frame(&trailing), Err(InputWireError::TrailingBytes));

        let mut bad_kind = bytes;
        // version(1), tick(1), sequence(1), action_count(1), name_len(1), "move"(4) -> kind
        bad_kind[9] = 99;
        assert_eq!(decode_input_frame(&bad_kind), Err(InputWireError::InvalidKind(99)));
    }

    #[test]
    fn batch_decode_rejects_non_finite_and_bad_names() {
        // InputFrame::set refuses NaN, so craft the packet directly to prove
        // the decoder does not trust bytes from the network.
        let mut non_finite = vec![INPUT_VERSION];
        write_varint(&mut non_finite, 1);
        write_varint(&mut non_finite, 1);
        write_varint(&mut non_finite, 1);
        write_varint(&mut non_finite, 1);
        write_varint(&mut non_finite, 1);
        write_blob(&mut non_finite, b"move");
        non_finite.push(SCALAR);
        non_finite.extend_from_slice(&f32::NAN.to_le_bytes());
        assert_eq!(decode_input_batch(&non_finite), Err(InputWireError::NonFinite));

        // A one-action frame with an empty name fails ActionId validation.
        let mut invalid = vec![INPUT_VERSION];
        write_varint(&mut invalid, 1);
        write_varint(&mut invalid, 1);
        write_varint(&mut invalid, 1);
        write_varint(&mut invalid, 1);
        write_varint(&mut invalid, 1);
        write_blob(&mut invalid, b"");
        invalid.push(DIGITAL);
        invalid.push(0);
        assert_eq!(decode_input_batch(&invalid), Err(InputWireError::InvalidAction));
    }

    #[test]
    fn duplicate_action_names_are_rejected() {
        let mut bytes = vec![INPUT_VERSION];
        write_varint(&mut bytes, 1);
        write_varint(&mut bytes, 1);
        write_varint(&mut bytes, 2);
        for _ in 0..2 {
            write_blob(&mut bytes, b"move");
            bytes.push(DIGITAL);
            bytes.push(1);
        }
        assert_eq!(decode_input_frame(&bytes), Err(InputWireError::DuplicateAction));
    }

    #[test]
    fn oversized_length_fields_are_rejected_before_allocation() {
        let mut bytes = vec![INPUT_VERSION];
        write_varint(&mut bytes, 1);
        write_varint(&mut bytes, 1);
        write_varint(&mut bytes, 1);
        write_varint(&mut bytes, u64::MAX);
        assert_eq!(decode_input_frame(&bytes), Err(InputWireError::InvalidLength));
    }
}

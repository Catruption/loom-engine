//! Versioned wire format for clock sync samples.
//!
//! Samples use the same LEB128 integer convention as input frames and deltas.
//! Decoding validates the timestamp tuple as well as the byte layout, so a
//! malformed sample never reaches a caller's clock policy. This module only
//! moves data; it does not authenticate a peer or adjust a clock.
//!
//! Layout (version 1):
//!
//! ```text
//! local_send, remote_receive, remote_send, local_receive
//! ```
//!
//! A batch prefixes a sample count and then carries sample bodies without
//! repeating the version byte.

use crate::{read_varint, write_varint, ClockError, ClockSample};
use prim_core::Tick;

const CLOCK_VERSION: u8 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClockWireError {
    UnsupportedVersion(u8),
    Truncated,
    InvalidVarint,
    InvalidLength,
    InvalidSample(ClockError),
    TrailingBytes,
}

impl std::fmt::Display for ClockWireError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnsupportedVersion(version) => write!(f, "unsupported clock version {version}"),
            Self::Truncated => write!(f, "clock packet ended early"),
            Self::InvalidVarint => write!(f, "invalid varint in clock packet"),
            Self::InvalidLength => write!(f, "sample count exceeds remaining clock bytes"),
            Self::InvalidSample(error) => write!(f, "invalid clock sample: {error}"),
            Self::TrailingBytes => write!(f, "unread bytes remain after clock packet"),
        }
    }
}

impl std::error::Error for ClockWireError {}

impl From<crate::DeltaError> for ClockWireError {
    fn from(error: crate::DeltaError) -> Self {
        match error {
            crate::DeltaError::InvalidVarint => Self::InvalidVarint,
            crate::DeltaError::InvalidLength => Self::InvalidLength,
            _ => Self::Truncated,
        }
    }
}

pub fn encode_clock_sample(sample: &ClockSample) -> Vec<u8> {
    let mut bytes = vec![CLOCK_VERSION];
    encode_sample_body(sample, &mut bytes);
    bytes
}

pub fn decode_clock_sample(bytes: &[u8]) -> Result<ClockSample, ClockWireError> {
    let mut offset = 0;
    check_version(bytes, &mut offset)?;
    let sample = decode_sample_body(bytes, &mut offset)?;
    if offset != bytes.len() {
        return Err(ClockWireError::TrailingBytes);
    }
    Ok(sample)
}

pub fn encode_clock_samples(samples: &[ClockSample]) -> Vec<u8> {
    let mut bytes = vec![CLOCK_VERSION];
    write_varint(&mut bytes, samples.len() as u64);
    for sample in samples {
        encode_sample_body(sample, &mut bytes);
    }
    bytes
}

pub fn decode_clock_samples(bytes: &[u8]) -> Result<Vec<ClockSample>, ClockWireError> {
    let mut offset = 0;
    check_version(bytes, &mut offset)?;
    let count = read_count(bytes, &mut offset)?;
    let mut samples = Vec::with_capacity(count);
    for _ in 0..count {
        samples.push(decode_sample_body(bytes, &mut offset)?);
    }
    if offset != bytes.len() {
        return Err(ClockWireError::TrailingBytes);
    }
    Ok(samples)
}

fn check_version(bytes: &[u8], offset: &mut usize) -> Result<(), ClockWireError> {
    let version = *bytes.first().ok_or(ClockWireError::Truncated)?;
    *offset += 1;
    if version != CLOCK_VERSION {
        return Err(ClockWireError::UnsupportedVersion(version));
    }
    Ok(())
}

fn encode_sample_body(sample: &ClockSample, bytes: &mut Vec<u8>) {
    write_varint(bytes, sample.local_send.0);
    write_varint(bytes, sample.remote_receive.0);
    write_varint(bytes, sample.remote_send.0);
    write_varint(bytes, sample.local_receive.0);
}

fn decode_sample_body(bytes: &[u8], offset: &mut usize) -> Result<ClockSample, ClockWireError> {
    let sample = ClockSample {
        local_send: Tick(read_varint(bytes, offset)?),
        remote_receive: Tick(read_varint(bytes, offset)?),
        remote_send: Tick(read_varint(bytes, offset)?),
        local_receive: Tick(read_varint(bytes, offset)?),
    };
    sample.validate().map_err(ClockWireError::InvalidSample)?;
    Ok(sample)
}

fn read_count(bytes: &[u8], offset: &mut usize) -> Result<usize, ClockWireError> {
    let count = read_varint(bytes, offset)?;
    // Each sample has four varints of at least one byte, so this rejects an
    // impossible count before reserving space for it.
    if count > (bytes.len() - *offset) as u64 / 4 || count > usize::MAX as u64 {
        return Err(ClockWireError::InvalidLength);
    }
    Ok(count as usize)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> ClockSample {
        ClockSample {
            local_send: Tick(100),
            remote_receive: Tick(110),
            remote_send: Tick(112),
            local_receive: Tick(118),
        }
    }

    #[test]
    fn single_sample_round_trips() {
        let bytes = encode_clock_sample(&sample());
        assert_eq!(decode_clock_sample(&bytes), Ok(sample()));
    }

    #[test]
    fn batch_round_trips_multiple_samples() {
        let mut second = sample();
        second.local_send = Tick(200);
        second.remote_receive = Tick(206);
        second.remote_send = Tick(210);
        second.local_receive = Tick(216);
        let samples = [sample(), second];
        let bytes = encode_clock_samples(&samples);
        assert_eq!(decode_clock_samples(&bytes), Ok(samples.to_vec()));
    }

    #[test]
    fn decode_rejects_corrupt_packets() {
        let mut bytes = encode_clock_sample(&sample());
        bytes[0] = 2;
        assert_eq!(
            decode_clock_sample(&bytes),
            Err(ClockWireError::UnsupportedVersion(2))
        );

        let empty: Vec<u8> = Vec::new();
        assert_eq!(decode_clock_sample(&empty), Err(ClockWireError::Truncated));

        let mut truncated = encode_clock_sample(&sample());
        truncated.truncate(3);
        assert_eq!(decode_clock_sample(&truncated), Err(ClockWireError::Truncated));

        let mut trailing = encode_clock_sample(&sample());
        trailing.push(0);
        assert_eq!(decode_clock_sample(&trailing), Err(ClockWireError::TrailingBytes));

        let mut invalid_sample = ClockSample {
            local_send: Tick(10),
            remote_receive: Tick(11),
            remote_send: Tick(12),
            local_receive: Tick(9),
        };
        let bytes = encode_clock_sample(&invalid_sample);
        assert_eq!(
            decode_clock_sample(&bytes),
            Err(ClockWireError::InvalidSample(ClockError::NonMonotonicLocal))
        );
        invalid_sample.local_receive = Tick(10);
        invalid_sample.remote_send = Tick(9);
        let bytes = encode_clock_sample(&invalid_sample);
        assert_eq!(
            decode_clock_sample(&bytes),
            Err(ClockWireError::InvalidSample(ClockError::NonMonotonicRemote))
        );
    }

    #[test]
    fn batch_decode_rejects_impossible_counts_and_trailing_bytes() {
        let mut bytes = vec![CLOCK_VERSION];
        write_varint(&mut bytes, u64::MAX);
        assert_eq!(decode_clock_samples(&bytes), Err(ClockWireError::InvalidLength));

        let mut bytes = encode_clock_samples(&[sample()]);
        bytes.push(0);
        assert_eq!(decode_clock_samples(&bytes), Err(ClockWireError::TrailingBytes));
    }
}

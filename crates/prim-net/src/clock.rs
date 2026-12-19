//! Data-only clock relationships derived from timestamp samples.
//!
//! A sample has four ticks: one local send/receive pair and one remote
//! receive/send pair. This module validates the tuple and computes an
//! offset/delay/jitter estimate. It never changes a clock, selects a trusted
//! peer, or accepts a peer beyond checking that the sample is coherent.

use prim_core::Tick;
use std::collections::VecDeque;
use std::fmt;

/// Four timestamps from one request/response exchange. `offset_ticks` is
/// positive when the remote clock reads ahead of the local clock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClockSample {
    pub local_send: Tick,
    pub remote_receive: Tick,
    pub remote_send: Tick,
    pub local_receive: Tick,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClockError {
    NonMonotonicLocal,
    NonMonotonicRemote,
    NegativeRoundTrip,
}

impl fmt::Display for ClockError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NonMonotonicLocal => write!(f, "local receive tick precedes local send tick"),
            Self::NonMonotonicRemote => write!(f, "remote send tick precedes remote receive tick"),
            Self::NegativeRoundTrip => write!(f, "sample implies a negative round trip"),
        }
    }
}

impl std::error::Error for ClockError {}

impl ClockSample {
    fn spans(&self) -> Result<(u128, u128), ClockError> {
        let local = self
            .local_receive
            .0
            .checked_sub(self.local_send.0)
            .ok_or(ClockError::NonMonotonicLocal)? as u128;
        let remote = self
            .remote_send
            .0
            .checked_sub(self.remote_receive.0)
            .ok_or(ClockError::NonMonotonicRemote)? as u128;
        Ok((local, remote))
    }

    pub fn validate(&self) -> Result<(), ClockError> {
        let (local, remote) = self.spans()?;
        if local < remote {
            return Err(ClockError::NegativeRoundTrip);
        }
        Ok(())
    }

    /// Remote-minus-local offset implied by this sample. This is arithmetic on
    /// the sample, not a decision to adjust any clock.
    pub fn offset_ticks(&self) -> i128 {
        let forward = i128::from(self.remote_receive.0) - i128::from(self.local_send.0);
        let backward = i128::from(self.remote_send.0) - i128::from(self.local_receive.0);
        (forward + backward).div_euclid(2)
    }

    /// Local elapsed time minus remote processing time, after validation.
    pub fn round_trip_ticks(&self) -> Result<u128, ClockError> {
        let (local, remote) = self.spans()?;
        local.checked_sub(remote).ok_or(ClockError::NegativeRoundTrip)
    }
}

/// Aggregate estimate from a bounded window of coherent samples.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClockEstimate {
    /// Median sample offset; positive means remote reads ahead of local.
    pub offset_ticks: i128,
    /// Smallest observed round trip, used as a lower-bound delay estimate.
    pub round_trip_ticks: u128,
    /// Largest absolute offset deviation from the median.
    pub jitter_ticks: u128,
    pub sample_count: usize,
}

impl ClockEstimate {
    /// Translate a remote tick into local ticks without changing any clock.
    /// Results saturate at the representable `Tick` range.
    pub fn to_local(&self, remote: Tick) -> Tick {
        shift_tick(remote, self.offset_ticks.saturating_neg())
    }

    /// Translate a local tick into remote ticks without changing any clock.
    pub fn to_remote(&self, local: Tick) -> Tick {
        shift_tick(local, self.offset_ticks)
    }
}

fn shift_tick(tick: Tick, delta: i128) -> Tick {
    let shifted = i128::from(tick.0).saturating_add(delta);
    Tick(shifted.clamp(0, u64::MAX as i128) as u64)
}

/// Bounded sample history. The caller chooses the window and decides whether
/// an estimate is good enough to use; this type only retains and aggregates.
#[derive(Clone, Debug)]
pub struct ClockWindow {
    capacity: usize,
    samples: VecDeque<ClockSample>,
}

impl ClockWindow {
    pub fn new(capacity: usize) -> Option<Self> {
        (capacity > 0).then(|| Self {
            capacity,
            samples: VecDeque::with_capacity(capacity),
        })
    }

    pub fn capacity(&self) -> usize {
        self.capacity
    }

    pub fn len(&self) -> usize {
        self.samples.len()
    }

    pub fn is_empty(&self) -> bool {
        self.samples.is_empty()
    }

    pub fn samples(&self) -> impl Iterator<Item = &ClockSample> {
        self.samples.iter()
    }

    pub fn push(&mut self, sample: ClockSample) -> Result<(), ClockError> {
        sample.validate()?;
        if self.samples.len() == self.capacity {
            self.samples.pop_front();
        }
        self.samples.push_back(sample);
        Ok(())
    }

    pub fn clear(&mut self) {
        self.samples.clear();
    }

    pub fn estimate(&self) -> Option<ClockEstimate> {
        if self.samples.is_empty() {
            return None;
        }
        let mut offsets: Vec<i128> = self.samples.iter().map(ClockSample::offset_ticks).collect();
        offsets.sort_unstable();
        let offset = median(&offsets);
        let jitter = offsets
            .iter()
            .map(|sample| sample.saturating_sub(offset).unsigned_abs())
            .max()
            .unwrap_or(0);
        let round_trip = self
            .samples
            .iter()
            .map(|sample| sample.round_trip_ticks().expect("stored samples are validated"))
            .min()
            .unwrap();
        Some(ClockEstimate {
            offset_ticks: offset,
            round_trip_ticks: round_trip,
            jitter_ticks: jitter,
            sample_count: self.samples.len(),
        })
    }
}

fn median(sorted: &[i128]) -> i128 {
    let middle = sorted.len() / 2;
    if sorted.len() % 2 == 1 {
        return sorted[middle];
    }
    let low = sorted[middle - 1];
    let high = sorted[middle];
    low.div_euclid(2)
        + high.div_euclid(2)
        + (low.rem_euclid(2) + high.rem_euclid(2)).div_euclid(2)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(offset: i128, round_trip: u64) -> ClockSample {
        assert_eq!(round_trip % 2, 0, "test helper uses even round trips");
        let base = 1_000i128;
        let half = round_trip as i128 / 2;
        let remote = base + offset + half;
        ClockSample {
            local_send: Tick(base as u64),
            remote_receive: Tick(remote as u64),
            remote_send: Tick(remote as u64),
            local_receive: Tick((base + round_trip as i128) as u64),
        }
    }

    #[test]
    fn sample_computes_offset_and_round_trip() {
        let sample = ClockSample {
            local_send: Tick(100),
            remote_receive: Tick(110),
            remote_send: Tick(112),
            local_receive: Tick(118),
        };
        assert_eq!(sample.validate(), Ok(()));
        assert_eq!(sample.offset_ticks(), 2);
        assert_eq!(sample.round_trip_ticks(), Ok(16));
    }

    #[test]
    fn samples_reject_impossible_timestamp_orders() {
        let local_order = ClockSample {
            local_send: Tick(10),
            remote_receive: Tick(11),
            remote_send: Tick(12),
            local_receive: Tick(9),
        };
        assert_eq!(local_order.validate(), Err(ClockError::NonMonotonicLocal));

        let remote_order = ClockSample {
            local_send: Tick(10),
            remote_receive: Tick(20),
            remote_send: Tick(19),
            local_receive: Tick(30),
        };
        assert_eq!(remote_order.validate(), Err(ClockError::NonMonotonicRemote));

        let negative_delay = ClockSample {
            local_send: Tick(100),
            remote_receive: Tick(100),
            remote_send: Tick(120),
            local_receive: Tick(110),
        };
        assert_eq!(negative_delay.validate(), Err(ClockError::NegativeRoundTrip));
        assert_eq!(
            negative_delay.round_trip_ticks(),
            Err(ClockError::NegativeRoundTrip)
        );
    }

    #[test]
    fn window_estimates_median_offset_minimum_delay_and_jitter() {
        let mut window = ClockWindow::new(4).unwrap();
        for sample in [sample(2, 10), sample(3, 12), sample(2, 8), sample(50, 20)] {
            window.push(sample).unwrap();
        }
        let estimate = window.estimate().unwrap();
        assert_eq!(estimate.offset_ticks, 2);
        assert_eq!(estimate.round_trip_ticks, 8);
        assert_eq!(estimate.jitter_ticks, 48);
        assert_eq!(estimate.sample_count, 4);
    }

    #[test]
    fn window_is_bounded_and_maps_ticks_both_directions() {
        assert!(ClockWindow::new(0).is_none());
        let mut window = ClockWindow::new(2).unwrap();
        assert_eq!(window.capacity(), 2);
        assert_eq!(window.estimate(), None);
        window.push(sample(-5, 10)).unwrap();
        window.push(sample(4, 14)).unwrap();
        window.push(sample(100, 20)).unwrap();
        assert_eq!(window.len(), 2);
        assert_eq!(window.samples().count(), 2);

        let estimate = window.estimate().unwrap();
        assert_eq!(estimate.offset_ticks, 52);
        assert_eq!(estimate.to_remote(Tick(10)), Tick(62));
        assert_eq!(estimate.to_local(Tick(62)), Tick(10));
        assert_eq!(estimate.to_local(Tick(0)), Tick(0));

        window.clear();
        assert!(window.is_empty());
        assert_eq!(window.estimate(), None);
    }
}

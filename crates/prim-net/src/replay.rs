//! Deterministic reconstruction of past state from recorded input.
//!
//! Verification replays the same tick-ordered inputs the simulation already
//! used, starting from the newest retained snapshot at or before the tick in
//! question. This module assembles that evidence; it never decides who is
//! authoritative, whether a hit is real, or what correction to apply. The
//! caller supplies the step rule and judges the result.

use crate::{InputTimeline, StateHistory};
use prim_core::{Entity, Tick};
use prim_input::{InputFrame, InputStreamId};
use std::collections::BTreeMap;
use std::fmt;

/// A caller-authored claim about an interaction at one simulation tick.
/// `evidence` is opaque subsystem data; the replay primitive does not read it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HitClaim {
    pub stream: InputStreamId,
    pub tick: Tick,
    pub source: Entity,
    pub target: Entity,
    pub evidence: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReplayError {
    MissingState,
    MissingInput { tick: Tick },
    WindowExceeded { ticks: u64, max: u64 },
}

impl fmt::Display for ReplayError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingState => write!(f, "no state snapshot at or before the claim tick"),
            Self::MissingInput { tick } => write!(f, "no recorded input at tick {}", tick.0),
            Self::WindowExceeded { ticks, max } => {
                write!(f, "replay needs {ticks} ticks but the caller allows {max}")
            }
        }
    }
}

impl std::error::Error for ReplayError {}

/// States produced by the replay, keyed by tick. `from` is the retained
/// snapshot's tick and is not repeated in `states`; `to` always is.
#[derive(Clone, Debug)]
pub struct Replay<S> {
    pub from: Tick,
    pub to: Tick,
    pub states: BTreeMap<Tick, S>,
    /// The input at `to` from the replayed stream, for the caller's rule.
    pub input: InputFrame,
}

impl<S> Replay<S> {
    pub fn state(&self) -> &S {
        self.states
            .get(&self.to)
            .expect("replay always includes the target tick")
    }

    pub fn len(&self) -> usize {
        self.states.len()
    }

    pub fn is_empty(&self) -> bool {
        self.states.is_empty()
    }
}

/// Step from the newest snapshot at or before `to` using that stream's
/// recorded input. Late or out-of-order arrival does not matter: the timeline
/// is indexed by tick. `max_ticks` bounds the work and is chosen by the caller.
pub fn replay_state<S, F>(
    states: &StateHistory<S>,
    inputs: &InputTimeline,
    stream: InputStreamId,
    to: Tick,
    max_ticks: u64,
    mut step: F,
) -> Result<Replay<S>, ReplayError>
where
    S: Clone,
    F: FnMut(&S, &InputFrame) -> S,
{
    let (from, base) = states.at_or_before(to).ok_or(ReplayError::MissingState)?;
    let ticks = to.0.saturating_sub(from.0);
    if ticks > max_ticks {
        return Err(ReplayError::WindowExceeded { ticks, max: max_ticks });
    }

    let mut rebuilt = BTreeMap::new();
    let mut state = base.clone();
    let mut final_input = None;
    if ticks == 0 {
        let frame = inputs
            .at(stream, to)
            .ok_or(ReplayError::MissingInput { tick: to })?;
        final_input = Some(frame.clone());
        rebuilt.insert(to, state);
    } else {
        for tick in (from.0 + 1)..=to.0 {
            let tick = Tick(tick);
            let frame = inputs
                .at(stream, tick)
                .ok_or(ReplayError::MissingInput { tick })?;
            state = step(&state, frame);
            final_input = Some(frame.clone());
            rebuilt.insert(tick, state.clone());
        }
    }
    Ok(Replay {
        from,
        to,
        states: rebuilt,
        input: final_input.expect("replay always resolves an input"),
    })
}

/// Evidence assembled for a claim at its own tick. The caller applies the
/// game's rule to `state()` and `input()`; no verdict is returned here.
#[derive(Clone, Debug)]
pub struct ClaimReview<S> {
    pub claim: HitClaim,
    pub replay: Replay<S>,
}

impl<S> ClaimReview<S> {
    pub fn state(&self) -> &S {
        self.replay.state()
    }

    pub fn input(&self) -> &InputFrame {
        &self.replay.input
    }
}

pub fn review_claim<S, F>(
    states: &StateHistory<S>,
    inputs: &InputTimeline,
    claim: &HitClaim,
    max_ticks: u64,
    step: F,
) -> Result<ClaimReview<S>, ReplayError>
where
    S: Clone,
    F: FnMut(&S, &InputFrame) -> S,
{
    let replay = replay_state(
        states,
        inputs,
        claim.stream,
        claim.tick,
        max_ticks,
        step,
    )?;
    Ok(ClaimReview {
        claim: claim.clone(),
        replay,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use prim_core::EntityAllocator;
    use prim_input::{ActionId, InputValue};

    fn move_action() -> ActionId {
        ActionId::new("move").unwrap()
    }

    fn frame(tick: u64, amount: u64) -> InputFrame {
        let mut frame = InputFrame::new(Tick(tick), tick);
        frame.set(move_action(), InputValue::Scalar(amount as f32)).unwrap();
        frame
    }

    fn accumulate(state: &u64, frame: &InputFrame) -> u64 {
        match frame.get(&move_action()) {
            Some(InputValue::Scalar(amount)) => state + amount as u64,
            _ => *state,
        }
    }

    #[test]
    fn replay_reconstructs_state_from_tick_ordered_inputs() {
        let stream = InputStreamId(4);
        let mut states = StateHistory::new();
        states.insert(Tick(10), 5u64);
        let mut inputs = InputTimeline::new();
        inputs.record(stream, frame(13, 4)).unwrap();
        inputs.record(stream, frame(11, 2)).unwrap();
        inputs.record(stream, frame(12, 3)).unwrap();

        let replay = replay_state(&states, &inputs, stream, Tick(13), 8, accumulate).unwrap();
        assert_eq!(replay.from, Tick(10));
        assert_eq!(replay.to, Tick(13));
        assert_eq!(replay.len(), 3);
        assert_eq!(*replay.state(), 14);
        assert_eq!(replay.input, frame(13, 4));
    }

    #[test]
    fn replay_reports_missing_and_stale_data() {
        let stream = InputStreamId(1);
        let inputs = InputTimeline::new();
        let replay = |states: &StateHistory<u64>, to, max| {
            replay_state(states, &inputs, stream, Tick(to), max, accumulate)
        };
        assert_eq!(
            replay(&StateHistory::new(), 5, 8).err(),
            Some(ReplayError::MissingState)
        );

        let mut states = StateHistory::new();
        states.insert(Tick(10), 1u64);
        assert_eq!(
            replay(&states, 13, 2).err(),
            Some(ReplayError::WindowExceeded { ticks: 3, max: 2 })
        );
        assert_eq!(
            replay(&states, 13, 8).err(),
            Some(ReplayError::MissingInput { tick: Tick(11) })
        );
    }

    #[test]
    fn replay_at_an_existing_snapshot_still_needs_the_tick_input() {
        let stream = InputStreamId(2);
        let mut states = StateHistory::new();
        states.insert(Tick(20), 100u64);
        let mut inputs = InputTimeline::new();
        inputs.record(stream, frame(20, 7)).unwrap();

        let replay = replay_state(&states, &inputs, stream, Tick(20), 0, accumulate).unwrap();
        assert_eq!(replay.from, Tick(20));
        assert_eq!(replay.len(), 1);
        assert_eq!(*replay.state(), 100);
        assert_eq!(replay.input, frame(20, 7));
    }

    #[test]
    fn claim_review_leaves_the_verdict_to_the_caller() {
        let mut allocator = EntityAllocator::new();
        let source = allocator.spawn();
        let target = allocator.spawn();
        let stream = InputStreamId(3);
        let claim = HitClaim {
            stream,
            tick: Tick(12),
            source,
            target,
            evidence: vec![1, 2, 3],
        };
        let mut states = StateHistory::new();
        states.insert(Tick(10), 1u64);
        let mut inputs = InputTimeline::new();
        inputs.record(stream, frame(11, 2)).unwrap();
        inputs.record(stream, frame(12, 3)).unwrap();

        let review = review_claim(&states, &inputs, &claim, 4, accumulate).unwrap();
        assert_eq!(review.claim, claim);
        assert_eq!(*review.state(), 6);
        assert_eq!(review.input(), &frame(12, 3));

        // A project rule can inspect the replayed state without the primitive
        // deciding authority or hit validity.
        let accepted = *review.state() >= 6 && review.input().get(&move_action()).is_some();
        assert!(accepted);
    }
}

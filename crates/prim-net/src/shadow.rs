//! Paired authoritative/predicted state lanes.
//!
//! The lane names are roles assigned by the caller, not a decision made here.
//! This module stores two tick-indexed histories, compares the same tick in
//! each, and can turn a pose difference into a `CorrectionPlan`. It never
//! mutates a lane, declares a winner, owns an entity, or accepts an input.

use crate::{plan_correction, CorrectionPlan, CorrectionPolicy, StateHistory};
use prim_core::Tick;
use prim_math::Pose;
use std::fmt;

/// Two roles for the same kind of state, stored on one simulation clock.
#[derive(Clone, Debug)]
pub struct ShadowPair<T> {
    pub authoritative: StateHistory<T>,
    pub predicted: StateHistory<T>,
}

impl<T> Default for ShadowPair<T> {
    fn default() -> Self {
        Self {
            authoritative: StateHistory::new(),
            predicted: StateHistory::new(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShadowError {
    NoAuthoritativeState,
    MissingAuthoritative { tick: Tick },
    MissingPredicted { tick: Tick },
}

impl fmt::Display for ShadowError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoAuthoritativeState => write!(f, "no authoritative state recorded"),
            Self::MissingAuthoritative { tick } => {
                write!(f, "no authoritative state at tick {}", tick.0)
            }
            Self::MissingPredicted { tick } => {
                write!(f, "no predicted state at tick {}", tick.0)
            }
        }
    }
}

impl std::error::Error for ShadowError {}

/// References to both roles at one tick. No comparison of values is implied;
/// callers decide what a difference means for their subsystem.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShadowDifference<'a, T> {
    pub tick: Tick,
    pub predicted: &'a T,
    pub authoritative: &'a T,
}

impl<T> ShadowPair<T> {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn record_authoritative(&mut self, tick: Tick, state: T) -> Option<T> {
        self.authoritative.insert(tick, state)
    }

    pub fn record_predicted(&mut self, tick: Tick, state: T) -> Option<T> {
        self.predicted.insert(tick, state)
    }

    pub fn record_pair(&mut self, tick: Tick, predicted: T, authoritative: T) {
        self.record_predicted(tick, predicted);
        self.record_authoritative(tick, authoritative);
    }

    pub fn authoritative_tick(&self) -> Option<Tick> {
        self.authoritative.last_tick()
    }

    pub fn at(&self, tick: Tick) -> Result<ShadowDifference<'_, T>, ShadowError> {
        let authoritative = self
            .authoritative
            .at(tick)
            .ok_or(ShadowError::MissingAuthoritative { tick })?;
        let predicted = self
            .predicted
            .at(tick)
            .ok_or(ShadowError::MissingPredicted { tick })?;
        Ok(ShadowDifference {
            tick,
            predicted,
            authoritative,
        })
    }

    /// Compare at the newest authoritative tick. Useful when prediction runs
    /// ahead and the caller wants the latest confirmed point of comparison.
    pub fn at_authoritative(&self) -> Result<ShadowDifference<'_, T>, ShadowError> {
        let tick = self
            .authoritative_tick()
            .ok_or(ShadowError::NoAuthoritativeState)?;
        self.at(tick)
    }

    /// Highest tick present in both lanes.
    pub fn latest_common_tick(&self) -> Option<Tick> {
        self.predicted
            .ticks()
            .filter(|tick| self.authoritative.at(*tick).is_some())
            .last()
    }

    pub fn discard_before(&mut self, tick: Tick) {
        self.authoritative.discard_before(tick);
        self.predicted.discard_before(tick);
    }
}

/// Plan evidence for a pose lane. The plan is a suggestion; neither state has
/// been replaced and the caller chooses when or whether to apply it.
#[derive(Clone, Debug, PartialEq)]
pub struct PoseShadowReconciliation<'a, T> {
    pub tick: Tick,
    pub predicted: &'a T,
    pub authoritative: &'a T,
    pub predicted_pose: Pose,
    pub authoritative_pose: Pose,
    pub plan: CorrectionPlan,
}

/// Project both lane states to poses and plan a correction at one tick.
/// `pose_of` keeps this useful for caller state types without making the
/// primitive own a pose component or a player.
pub fn reconcile_pose_at<T, F>(
    pair: &ShadowPair<T>,
    tick: Tick,
    policy: CorrectionPolicy,
    pose_of: F,
) -> Result<PoseShadowReconciliation<'_, T>, ShadowError>
where
    F: Fn(&T) -> Pose,
{
    let difference = pair.at(tick)?;
    let predicted_pose = pose_of(difference.predicted);
    let authoritative_pose = pose_of(difference.authoritative);
    let plan = plan_correction(policy, predicted_pose, authoritative_pose);
    Ok(PoseShadowReconciliation {
        tick: difference.tick,
        predicted: difference.predicted,
        authoritative: difference.authoritative,
        predicted_pose,
        authoritative_pose,
        plan,
    })
}

impl ShadowPair<Pose> {
    pub fn pose_plan_at(
        &self,
        tick: Tick,
        policy: CorrectionPolicy,
    ) -> Result<PoseShadowReconciliation<'_, Pose>, ShadowError> {
        reconcile_pose_at(self, tick, policy, |pose| *pose)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CorrectionKind;
    use prim_math::{Frame, Vec3};

    fn policy() -> CorrectionPolicy {
        CorrectionPolicy::new(0.25, 2.0, 0.5).unwrap()
    }

    fn pose_at(x: f32) -> Pose {
        Pose::new(Vec3::X * x, Frame::IDENTITY)
    }

    #[test]
    fn pair_records_both_roles_and_finds_a_common_tick() {
        let mut pair = ShadowPair::new();
        pair.record_authoritative(Tick(1), 1u8);
        pair.record_predicted(Tick(1), 10u8);
        pair.record_predicted(Tick(2), 20u8);
        pair.record_pair(Tick(3), 30u8, 3u8);

        assert_eq!(pair.latest_common_tick(), Some(Tick(3)));
        let difference = pair.at(Tick(3)).unwrap();
        assert_eq!(difference.tick, Tick(3));
        assert_eq!(*difference.predicted, 30);
        assert_eq!(*difference.authoritative, 3);
        assert_eq!(pair.at_authoritative().unwrap(), difference);

        pair.discard_before(Tick(3));
        assert_eq!(pair.latest_common_tick(), Some(Tick(3)));
        assert_eq!(pair.at(Tick(1)).err(), Some(ShadowError::MissingAuthoritative { tick: Tick(1) }));
    }

    #[test]
    fn comparison_reports_which_role_is_missing() {
        let mut pair = ShadowPair::<u8>::new();
        pair.record_authoritative(Tick(2), 2);
        assert_eq!(
            pair.at(Tick(2)).err(),
            Some(ShadowError::MissingPredicted { tick: Tick(2) })
        );
        assert_eq!(
            pair.at(Tick(3)).err(),
            Some(ShadowError::MissingAuthoritative { tick: Tick(3) })
        );
        let empty = ShadowPair::<u8>::new();
        assert_eq!(empty.at_authoritative().err(), Some(ShadowError::NoAuthoritativeState));
    }

    #[test]
    fn pose_plan_reconciles_without_mutating_either_lane() {
        let mut pair = ShadowPair::new();
        pair.record_pair(Tick(4), pose_at(0.5), pose_at(1.0));

        let reconciliation = pair.pose_plan_at(Tick(4), policy()).unwrap();
        assert_eq!(reconciliation.plan.kind, CorrectionKind::Smooth);
        assert!((reconciliation.plan.pose.position.x - 0.75).abs() < 1e-5);
        assert_eq!(reconciliation.predicted_pose, pose_at(0.5));
        assert_eq!(reconciliation.authoritative_pose, pose_at(1.0));
        assert_eq!(pair.predicted.at(Tick(4)), Some(&pose_at(0.5)));
        assert_eq!(pair.authoritative.at(Tick(4)), Some(&pose_at(1.0)));
    }

    #[test]
    fn caller_projection_plans_from_subsystem_state() {
        #[derive(Clone, Copy)]
        struct Sample {
            pose: Pose,
        }

        let mut pair = ShadowPair::new();
        pair.record_pair(
            Tick(5),
            Sample { pose: pose_at(1.0) },
            Sample { pose: pose_at(10.0) },
        );

        let reconciliation = reconcile_pose_at(&pair, Tick(5), policy(), |sample| sample.pose).unwrap();
        assert_eq!(reconciliation.plan.kind, CorrectionKind::Snap);
        assert_eq!(reconciliation.plan.pose, pose_at(10.0));
        assert_eq!(reconciliation.predicted.pose, pose_at(1.0));
    }
}

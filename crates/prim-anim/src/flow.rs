//! Opt-in pose-to-pose flow primitives.
//!
//! This is not a new engine kind and does not replace clips. It adds a
//! deterministic transition sampler: two sampled pose states plus authored
//! intent produce intermediate drive values. See `docs/POSE_TRANSITIONS.md`.

use crate::{
    AnimationClip, AnimationError, AnimTime, ChannelValue, TargetPath,
};
use prim_math::{Pose, Quat, Vec3};
use std::collections::BTreeMap;

/// A sampled, reusable pose state. Targets are open semantic paths; the flow
/// sampler never asks what a bone, character, or game kind is.
pub type PoseState = BTreeMap<TargetPath, ChannelValue>;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Ease {
    #[default]
    Linear,
    Smoothstep,
    EaseInOutCubic,
}

impl Ease {
    fn sample(self, alpha: f32) -> f32 {
        let t = alpha.clamp(0.0, 1.0);
        match self {
            Self::Linear => t,
            Self::Smoothstep => t * t * (3.0 - 2.0 * t),
            Self::EaseInOutCubic => {
                if t < 0.5 {
                    4.0 * t * t * t
                } else {
                    1.0 - (-2.0 * t + 2.0).powi(3) / 2.0
                }
            }
        }
    }
}

/// A quadratic-path control offset. The curve leaves and returns to the
/// straight chord; its midpoint is lifted by half this offset.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ArcHint {
    pub control_offset: Vec3,
}

/// An authored swing/twist bulge. The axis is normalized and the bulge is
/// zero at both ends of the transition.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TwistHint {
    pub axis: Vec3,
    pub angle: f32,
}

/// Retained velocity from the previous transition. `angular` is an
/// axis-angle delta in radians, not a quaternion component tuple.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PoseVelocity {
    pub linear: Vec3,
    pub angular: Vec3,
}

/// Deterministic intent for one pose-to-pose transition.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TransitionSpec {
    pub duration_ticks: u64,
    pub ease: Ease,
    pub arcs: BTreeMap<TargetPath, ArcHint>,
    pub twists: BTreeMap<TargetPath, TwistHint>,
    pub lead_lag: BTreeMap<TargetPath, i64>,
    pub velocity: BTreeMap<TargetPath, PoseVelocity>,
    pub momentum_weight: f32,
}

impl TransitionSpec {
    pub fn new(duration_ticks: u64) -> Result<Self, AnimationError> {
        if duration_ticks == 0 {
            return Err(AnimationError::InvalidFlowDuration);
        }
        Ok(Self {
            duration_ticks,
            ease: Ease::Linear,
            arcs: BTreeMap::new(),
            twists: BTreeMap::new(),
            lead_lag: BTreeMap::new(),
            velocity: BTreeMap::new(),
            momentum_weight: 0.0,
        })
    }

    pub fn validate(&self) -> Result<(), AnimationError> {
        if self.duration_ticks == 0 {
            return Err(AnimationError::InvalidFlowDuration);
        }
        if !self.momentum_weight.is_finite() || !(0.0..=1.0).contains(&self.momentum_weight) {
            return Err(AnimationError::InvalidFlowWeight);
        }
        for (target, arc) in &self.arcs {
            if !arc.control_offset.is_finite() {
                return Err(AnimationError::InvalidFlowArc(target.clone()));
            }
        }
        for (target, twist) in &self.twists {
            if !twist.axis.is_finite()
                || twist.axis.length_squared() <= 1e-12
                || !twist.angle.is_finite()
            {
                return Err(AnimationError::InvalidFlowTwist(target.clone()));
            }
        }
        for (target, velocity) in &self.velocity {
            if !velocity.linear.is_finite() || !velocity.angular.is_finite() {
                return Err(AnimationError::InvalidFlowMomentum(target.clone()));
            }
        }
        Ok(())
    }
}

/// Sample a clip into a reusable pose state. This is a convenience adapter;
/// callers can build the map themselves from any sampled values.
pub fn pose_state_from_clip(
    clip: &AnimationClip,
    time: AnimTime,
) -> Result<PoseState, AnimationError> {
    let mut state = PoseState::new();
    for (target, value) in clip.sample(time)? {
        state.insert(target.clone(), value);
    }
    Ok(state)
}

/// Sample one pose-to-pose transition at a simulation tick.
///
/// The result is a complete pose state. With no hints and zero momentum this
/// reduces to the existing eased interpolation, so clips and plain blends keep
/// their current behavior.
pub fn sample_pose_flow(
    from: &PoseState,
    to: &PoseState,
    spec: &TransitionSpec,
    tick: u64,
) -> Result<PoseState, AnimationError> {
    spec.validate()?;
    let duration = spec.duration_ticks as f32;
    let mut output = PoseState::new();

    for (target, start) in from {
        let end = to
            .get(target)
            .ok_or_else(|| AnimationError::FlowTargetMismatch(target.clone()))?;
        if !start.same_type(*end) {
            return Err(AnimationError::MismatchedValueTypes);
        }

        let lag = spec.lead_lag.get(target).copied().unwrap_or(0);
        let local_tick = (tick as i64)
            .saturating_add(lag)
            .clamp(0, spec.duration_ticks as i64) as u64;
        let alpha = spec.ease.sample(local_tick as f32 / duration);
        let mut value = (*start).interpolate(*end, alpha)?;

        // Zero at both ends, maximum at the midpoint.
        let arc_profile = 4.0 * alpha * (1.0 - alpha);
        if let Some(arc) = spec.arcs.get(target) {
            let offset = arc.control_offset * arc_profile;
            value = match value {
                ChannelValue::Vector3(position) => ChannelValue::Vector3(position + offset),
                ChannelValue::Pose(pose) => ChannelValue::Pose(Pose::from_quat(
                    pose.position + offset,
                    pose.frame.to_quat(),
                )),
                _ => return Err(AnimationError::InvalidFlowArc(target.clone())),
            };
        }

        if let Some(twist) = spec.twists.get(target) {
            let rotation = Quat::from_axis_angle(
                twist.axis.normalize(),
                twist.angle * (std::f32::consts::PI * alpha).sin(),
            );
            value = match value {
                ChannelValue::Rotation(current) => {
                    ChannelValue::Rotation((current * rotation).normalize())
                }
                ChannelValue::Pose(pose) => ChannelValue::Pose(Pose::from_quat(
                    pose.position,
                    (pose.frame.to_quat() * rotation).normalize(),
                )),
                _ => return Err(AnimationError::InvalidFlowTwist(target.clone())),
            };
        }

        // Momentum is strongest early, still zero at both ends, and never
        // changes the authored destination.
        if spec.momentum_weight > 0.0 {
            if let Some(velocity) = spec.velocity.get(target) {
                let momentum_profile = 4.0 * alpha * (1.0 - alpha) * (1.0 - alpha)
                    * spec.momentum_weight;
                let linear = velocity.linear * momentum_profile;
                let angular = velocity.angular * momentum_profile;
                let angular_rotation = if angular.length_squared() > 1e-12 {
                    Quat::from_axis_angle(angular.normalize(), angular.length())
                } else {
                    Quat::IDENTITY
                };
                value = match value {
                    ChannelValue::Vector3(position) => ChannelValue::Vector3(position + linear),
                    ChannelValue::Rotation(current) => {
                        ChannelValue::Rotation((current * angular_rotation).normalize())
                    }
                    ChannelValue::Pose(pose) => ChannelValue::Pose(Pose::from_quat(
                        pose.position + linear,
                        (pose.frame.to_quat() * angular_rotation).normalize(),
                    )),
                    // A scalar has no authored momentum axis in this prototype.
                    scalar => scalar,
                };
            }
        }

        output.insert(target.clone(), value.normalized());
    }

    for target in to.keys() {
        if !from.contains_key(target) {
            return Err(AnimationError::FlowTargetMismatch(target.clone()));
        }
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target() -> TargetPath {
        TargetPath::new("hand.right").unwrap()
    }

    fn vector_state(value: Vec3) -> PoseState {
        let mut state = PoseState::new();
        state.insert(target(), ChannelValue::Vector3(value));
        state
    }

    #[test]
    fn plain_transition_matches_eased_interpolation() {
        let from = vector_state(Vec3::ZERO);
        let to = vector_state(Vec3::new(2.0, 0.0, 0.0));
        let mut spec = TransitionSpec::new(10).unwrap();
        spec.ease = Ease::Linear;
        let sampled = sample_pose_flow(&from, &to, &spec, 5).unwrap();
        assert_eq!(
            sampled.get(&target()),
            Some(&ChannelValue::Vector3(Vec3::new(1.0, 0.0, 0.0)))
        );
    }

    #[test]
    fn arc_is_zero_at_ends_and_lifts_the_midpoint() {
        let from = vector_state(Vec3::ZERO);
        let to = vector_state(Vec3::new(2.0, 0.0, 0.0));
        let mut spec = TransitionSpec::new(10).unwrap();
        spec.arcs.insert(
            target(),
            ArcHint {
                control_offset: Vec3::Y,
            },
        );
        let start = sample_pose_flow(&from, &to, &spec, 0).unwrap();
        let middle = sample_pose_flow(&from, &to, &spec, 5).unwrap();
        let end = sample_pose_flow(&from, &to, &spec, 10).unwrap();
        assert_eq!(start.get(&target()), Some(&ChannelValue::Vector3(Vec3::ZERO)));
        assert_eq!(
            middle.get(&target()),
            Some(&ChannelValue::Vector3(Vec3::new(1.0, 1.0, 0.0)))
        );
        assert_eq!(
            end.get(&target()),
            Some(&ChannelValue::Vector3(Vec3::new(2.0, 0.0, 0.0)))
        );
    }

    #[test]
    fn twist_bulge_disappears_at_both_ends() {
        let mut from = PoseState::new();
        let mut to = PoseState::new();
        from.insert(target(), ChannelValue::Rotation(Quat::IDENTITY));
        to.insert(target(), ChannelValue::Rotation(Quat::IDENTITY));
        let mut spec = TransitionSpec::new(10).unwrap();
        spec.twists.insert(
            target(),
            TwistHint {
                axis: Vec3::Y,
                angle: 1.0,
            },
        );
        let start = sample_pose_flow(&from, &to, &spec, 0).unwrap();
        let middle = sample_pose_flow(&from, &to, &spec, 5).unwrap();
        let end = sample_pose_flow(&from, &to, &spec, 10).unwrap();
        assert_eq!(
            start.get(&target()),
            Some(&ChannelValue::Rotation(Quat::IDENTITY))
        );
        let Some(ChannelValue::Rotation(mid)) = middle.get(&target()) else {
            panic!("expected rotation");
        };
        assert!((mid.length() - 1.0).abs() < 1e-5);
        // A one-radian bulge has cos(0.5) in w; identity would be exactly 1.
        assert!(mid.w < 0.95);
        let Some(ChannelValue::Rotation(end_q)) = end.get(&target()) else {
            panic!("expected rotation");
        };
        assert!((end_q.w - 1.0).abs() < 1e-5 && end_q.y.abs() < 1e-5);
    }

    #[test]
    fn lead_lag_shifts_local_progress_without_changing_the_destination() {
        let mut from = PoseState::new();
        let mut to = PoseState::new();
        from.insert(target(), ChannelValue::Scalar(0.0));
        to.insert(target(), ChannelValue::Scalar(10.0));
        let mut spec = TransitionSpec::new(10).unwrap();
        spec.lead_lag.insert(target(), -5);
        let delayed = sample_pose_flow(&from, &to, &spec, 5).unwrap();
        // A -5 tick lag shifts the whole window, so the destination arrives
        // five ticks later than an unshifted transition.
        let arrived = sample_pose_flow(&from, &to, &spec, 15).unwrap();
        assert_eq!(
            delayed.get(&target()),
            Some(&ChannelValue::Scalar(0.0))
        );
        assert_eq!(
            arrived.get(&target()),
            Some(&ChannelValue::Scalar(10.0))
        );
    }

    #[test]
    fn momentum_biases_early_motion_and_settles_at_the_destination() {
        let from = vector_state(Vec3::ZERO);
        let to = vector_state(Vec3::new(2.0, 0.0, 0.0));
        let mut spec = TransitionSpec::new(10).unwrap();
        spec.momentum_weight = 1.0;
        spec.velocity.insert(
            target(),
            PoseVelocity {
                linear: Vec3::Y * 4.0,
                angular: Vec3::ZERO,
            },
        );
        let early = sample_pose_flow(&from, &to, &spec, 3).unwrap();
        let end = sample_pose_flow(&from, &to, &spec, 10).unwrap();
        let Some(ChannelValue::Vector3(position)) = early.get(&target()) else {
            panic!("expected vector");
        };
        assert!(position.y > 0.0);
        assert_eq!(
            end.get(&target()),
            Some(&ChannelValue::Vector3(Vec3::new(2.0, 0.0, 0.0)))
        );
    }

    #[test]
    fn zero_angular_momentum_keeps_rotations_finite() {
        let mut from = PoseState::new();
        let mut to = PoseState::new();
        from.insert(target(), ChannelValue::Rotation(Quat::IDENTITY));
        to.insert(
            target(),
            ChannelValue::Rotation(Quat::from_axis_angle(Vec3::Y, 1.0)),
        );
        let mut spec = TransitionSpec::new(10).unwrap();
        spec.momentum_weight = 1.0;
        spec.velocity.insert(
            target(),
            PoseVelocity {
                linear: Vec3::ZERO,
                angular: Vec3::ZERO,
            },
        );
        let sampled = sample_pose_flow(&from, &to, &spec, 3).unwrap();
        assert!(sampled.get(&target()).is_some_and(|value| value.is_finite()));
    }

    #[test]
    fn transition_validation_rejects_bad_authored_data() {
        assert_eq!(
            TransitionSpec::new(0).err(),
            Some(AnimationError::InvalidFlowDuration)
        );
        let mut bad_arc = TransitionSpec::new(4).unwrap();
        bad_arc.arcs.insert(
            target(),
            ArcHint {
                control_offset: Vec3::NAN,
            },
        );
        assert!(matches!(
            bad_arc.validate(),
            Err(AnimationError::InvalidFlowArc(_))
        ));
        let mut bad_twist = TransitionSpec::new(4).unwrap();
        bad_twist.twists.insert(
            target(),
            TwistHint {
                axis: Vec3::ZERO,
                angle: 1.0,
            },
        );
        assert!(matches!(
            bad_twist.validate(),
            Err(AnimationError::InvalidFlowTwist(_))
        ));
    }

    #[test]
    fn target_sets_must_match() {
        let from = vector_state(Vec3::ZERO);
        let to = PoseState::new();
        let spec = TransitionSpec::new(4).unwrap();
        assert!(matches!(
            sample_pose_flow(&from, &to, &spec, 0),
            Err(AnimationError::FlowTargetMismatch(_))
        ));
    }
}

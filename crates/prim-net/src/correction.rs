//! Data-only correction planning for predicted poses.
//!
//! A client may predict locally while an authoritative state arrives later.
//! This module turns a caller-owned tolerance into a repeatable plan: ignore
//! the difference, ease toward authority, or replace the pose. It never
//! applies the plan, owns a player, or decides which state is authoritative.

use prim_math::{Frame, Pose};

/// Caller-owned tuning for reconciling a predicted pose with a later one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CorrectionPolicy {
    /// Error at or below which no correction is planned.
    pub smooth_threshold: f32,
    /// Error at or above which the predicted pose is replaced outright.
    pub snap_threshold: f32,
    /// Fraction of the remaining error applied per smoothing step, `0..=1`.
    pub smooth_alpha: f32,
}

impl CorrectionPolicy {
    pub fn new(smooth_threshold: f32, snap_threshold: f32, smooth_alpha: f32) -> Option<Self> {
        let valid = smooth_threshold.is_finite()
            && smooth_threshold >= 0.0
            && snap_threshold.is_finite()
            && snap_threshold > 0.0
            && smooth_threshold <= snap_threshold
            && smooth_alpha.is_finite()
            && (0.0..=1.0).contains(&smooth_alpha);
        valid.then_some(Self {
            smooth_threshold,
            snap_threshold,
            smooth_alpha,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CorrectionKind {
    None,
    Smooth,
    Snap,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CorrectionPlan {
    pub kind: CorrectionKind,
    /// The error used to classify this plan.
    pub error: f32,
    /// Suggested pose. Applying it is the caller's decision.
    pub pose: Pose,
}

/// Position distance in world units plus rotation angle in radians. This is a
/// convenient single number for tolerance checks, not a universal metric;
/// callers with different needs can use `plan_correction_with_error`.
pub fn pose_error(predicted: Pose, authoritative: Pose) -> f32 {
    let position = predicted.position.distance(authoritative.position);
    let a = predicted.frame.to_quat().normalize();
    let b = authoritative.frame.to_quat().normalize();
    let dot = a.dot(b).abs().clamp(-1.0, 1.0);
    position + 2.0 * dot.acos()
}

/// Plan a correction using `pose_error` as the metric.
pub fn plan_correction(
    policy: CorrectionPolicy,
    predicted: Pose,
    authoritative: Pose,
) -> CorrectionPlan {
    let error = pose_error(predicted, authoritative);
    plan_correction_with_error(policy, predicted, authoritative, error)
}

/// Plan a correction using a caller-supplied error, for projects that weigh
/// position and rotation differently or include velocity in the decision.
pub fn plan_correction_with_error(
    policy: CorrectionPolicy,
    predicted: Pose,
    authoritative: Pose,
    error: f32,
) -> CorrectionPlan {
    if !error.is_finite() || error <= policy.smooth_threshold {
        return CorrectionPlan {
            kind: CorrectionKind::None,
            error,
            pose: predicted,
        };
    }
    if error >= policy.snap_threshold {
        return CorrectionPlan {
            kind: CorrectionKind::Snap,
            error,
            pose: authoritative,
        };
    }
    let alpha = policy.smooth_alpha;
    let position = predicted.position.lerp(authoritative.position, alpha);
    let rotation = predicted
        .frame
        .to_quat()
        .normalize()
        .slerp(authoritative.frame.to_quat().normalize(), alpha)
        .normalize();
    CorrectionPlan {
        kind: CorrectionKind::Smooth,
        error,
        pose: Pose::new(position, Frame::from_quat(rotation)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use prim_math::{Quat, Vec3};

    fn policy() -> CorrectionPolicy {
        CorrectionPolicy::new(0.25, 2.0, 0.5).unwrap()
    }

    #[test]
    fn policy_rejects_invalid_tuning() {
        assert!(CorrectionPolicy::new(-1.0, 2.0, 0.5).is_none());
        assert!(CorrectionPolicy::new(f32::NAN, 2.0, 0.5).is_none());
        assert!(CorrectionPolicy::new(3.0, 2.0, 0.5).is_none());
        assert!(CorrectionPolicy::new(0.0, 2.0, 1.5).is_none());
        assert!(CorrectionPolicy::new(0.0, f32::INFINITY, 0.5).is_none());
        assert!(CorrectionPolicy::new(0.5, 0.5, 0.0).is_some());
    }

    #[test]
    fn identical_poses_need_no_correction() {
        let pose = Pose::IDENTITY;
        let plan = plan_correction(policy(), pose, pose);
        assert_eq!(plan.kind, CorrectionKind::None);
        assert_eq!(plan.error, 0.0);
        assert_eq!(plan.pose, pose);
    }

    #[test]
    fn small_errors_smooth_partway_toward_authority() {
        let predicted = Pose::IDENTITY;
        let authoritative = Pose::new(Vec3::X, Frame::IDENTITY);
        let plan = plan_correction(policy(), predicted, authoritative);
        assert_eq!(plan.kind, CorrectionKind::Smooth);
        assert_eq!(plan.pose.position.x, 0.5);
        assert_eq!(plan.pose.position.y, 0.0);
        assert_eq!(plan.pose.frame, Frame::IDENTITY);
    }

    #[test]
    fn large_errors_snap_to_authority() {
        let predicted = Pose::IDENTITY;
        let authoritative = Pose::new(Vec3::X * 10.0, Frame::IDENTITY);
        let plan = plan_correction(policy(), predicted, authoritative);
        assert_eq!(plan.kind, CorrectionKind::Snap);
        assert_eq!(plan.pose, authoritative);
    }

    #[test]
    fn rotation_only_errors_are_measured_and_smoothed() {
        let predicted = Pose::IDENTITY;
        let authoritative = Pose::from_quat(
            Vec3::ZERO,
            Quat::from_axis_angle(Vec3::Y, std::f64::consts::FRAC_PI_2 as f32),
        );
        let error = pose_error(predicted, authoritative);
        assert!((error - std::f64::consts::FRAC_PI_2 as f32).abs() < 1e-5);
        let plan = plan_correction(policy(), predicted, authoritative);
        assert_eq!(plan.kind, CorrectionKind::Smooth);
        assert_ne!(plan.pose.frame, predicted.frame);
        assert_ne!(plan.pose.frame, authoritative.frame);
    }

    #[test]
    fn caller_supplied_error_can_force_a_classification() {
        let predicted = Pose::IDENTITY;
        let authoritative = Pose::new(Vec3::X * 100.0, Frame::IDENTITY);
        let snapped = plan_correction_with_error(policy(), predicted, authoritative, 9.0);
        assert_eq!(snapped.kind, CorrectionKind::Snap);
        let ignored = plan_correction_with_error(policy(), predicted, authoritative, 0.1);
        assert_eq!(ignored.kind, CorrectionKind::None);
        assert_eq!(ignored.pose, predicted);
    }
}

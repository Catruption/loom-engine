//! Public-API proof that two clips can feed the pose-flow sampler.

use prim_anim::{
    pose_state_from_clip, sample_pose_flow, AnimTime, AnimationClip, ArcHint, ChannelValue, Ease,
    Keyframe, PoseState, PoseVelocity, TargetPath, Track, TransitionSpec, TwistHint,
};
use prim_math::{Quat, Vec3};

fn clip_with(target: &TargetPath, value: Vec3) -> AnimationClip {
    AnimationClip::new(vec![
        Track::new(target.clone(), vec![Keyframe::new(AnimTime(0), ChannelValue::Vector3(value))])
            .unwrap(),
    ])
    .unwrap()
}

#[test]
fn clips_can_be_used_as_flow_endpoints() {
    let target = TargetPath::new("hand.right").unwrap();
    let from_clip = clip_with(&target, Vec3::ZERO);
    let to_clip = clip_with(&target, Vec3::new(2.0, 0.0, 0.0));

    let from = pose_state_from_clip(&from_clip, AnimTime(0)).unwrap();
    let to = pose_state_from_clip(&to_clip, AnimTime(0)).unwrap();

    let mut spec = TransitionSpec::new(10).unwrap();
    spec.ease = Ease::Linear;
    spec.arcs.insert(
        target.clone(),
        ArcHint {
            control_offset: Vec3::Y,
        },
    );

    let start = sample_pose_flow(&from, &to, &spec, 0).unwrap();
    let middle = sample_pose_flow(&from, &to, &spec, 5).unwrap();
    let end = sample_pose_flow(&from, &to, &spec, 10).unwrap();

    assert_eq!(start.get(&target), Some(&ChannelValue::Vector3(Vec3::ZERO)));
    assert_eq!(
        middle.get(&target),
        Some(&ChannelValue::Vector3(Vec3::new(1.0, 1.0, 0.0)))
    );
    assert_eq!(
        end.get(&target),
        Some(&ChannelValue::Vector3(Vec3::new(2.0, 0.0, 0.0)))
    );
}

fn naive_nlerp(from: Quat, to: Quat, alpha: f32) -> Quat {
    let t = alpha.clamp(0.0, 1.0);
    let mut end = to;
    if from.dot(end) < 0.0 {
        end = Quat::from_xyzw(-end.x, -end.y, -end.z, -end.w);
    }
    let q = Quat::from_xyzw(
        from.x + (end.x - from.x) * t,
        from.y + (end.y - from.y) * t,
        from.z + (end.z - from.z) * t,
        from.w + (end.w - from.w) * t,
    );
    q.normalize()
}

fn quat_angle(q: Quat) -> f32 {
    Quat::IDENTITY.angle_between(q).abs()
}

/// Deterministic value proof for the "two poses, but give it weight" idea.
///
/// Lane 1: naive component-normalized lerp (robotic baseline).
/// Lane 2: current prim-anim behavior (slerp for rotations / linear for vectors).
/// Lane 3: pose-flow (arc + elbow lead + palm twist lag + carried momentum).
#[test]
fn arm_pose_flow_has_weight_without_intelligence() {
    let elbow = TargetPath::new("arm.elbow.rotation").unwrap();
    let hand = TargetPath::new("arm.hand.rotation").unwrap();
    let hand_pos = TargetPath::new("arm.hand.position").unwrap();

    // Two authored poses: palm up / elbow lowered, then palm down / other way.
    let elbow_from = Quat::from_rotation_z(0.35);
    let elbow_to = Quat::from_rotation_z(-0.55);
    let hand_from = Quat::from_rotation_x(0.0);
    let hand_to = Quat::from_rotation_x(std::f32::consts::PI);

    let mut from = PoseState::new();
    from.insert(elbow.clone(), ChannelValue::Rotation(elbow_from));
    from.insert(hand.clone(), ChannelValue::Rotation(hand_from));
    from.insert(hand_pos.clone(), ChannelValue::Vector3(Vec3::new(0.0, 1.0, 0.0)));
    let mut to = PoseState::new();
    to.insert(elbow.clone(), ChannelValue::Rotation(elbow_to));
    to.insert(hand.clone(), ChannelValue::Rotation(hand_to));
    to.insert(hand_pos.clone(), ChannelValue::Vector3(Vec3::new(1.0, 1.0, 0.0)));

    let mid = 5u64;
    let alpha = 0.5f32;

    // Lane 1: naive nlerp baseline.
    let lane1_elbow = naive_nlerp(elbow_from, elbow_to, alpha);
    let lane1_hand = naive_nlerp(hand_from, hand_to, alpha);

    // Lane 2: current prim-anim interpolation.
    let lane2_elbow = elbow_from.slerp(elbow_to, alpha).normalize();
    let lane2_hand = hand_from.slerp(hand_to, alpha).normalize();
    let lane2_pos = Vec3::new(0.0, 1.0, 0.0).lerp(Vec3::new(1.0, 1.0, 0.0), alpha);

    // Lane 3: flow with intent.
    let mut spec = TransitionSpec::new(10).unwrap();
    spec.ease = Ease::Smoothstep;
    // Elbow leads, hand lags.
    spec.lead_lag.insert(elbow.clone(), 2);
    spec.lead_lag.insert(hand.clone(), -2);
    spec.lead_lag.insert(hand_pos.clone(), -1);
    // Hand travels in an upward arc instead of a straight line.
    spec.arcs.insert(
        hand_pos.clone(),
        ArcHint {
            control_offset: Vec3::new(0.0, 0.8, 0.0),
        },
    );
    // Palm roll carries a small twist bulge (directional intent).
    spec.twists.insert(
        hand.clone(),
        TwistHint {
            axis: Vec3::Y,
            angle: 0.35,
        },
    );
    // Previous motion gives a small upward carry that settles by the end.
    spec.momentum_weight = 0.6;
    spec.velocity.insert(
        hand_pos.clone(),
        PoseVelocity {
            linear: Vec3::new(-0.4, 0.6, 0.0),
            angular: Vec3::ZERO,
        },
    );

    let lane3 = sample_pose_flow(&from, &to, &spec, mid).unwrap();
    // hand_pos has a -1 tick lag, so its local window ends at tick 11.
    let lane3_end = sample_pose_flow(&from, &to, &spec, 11).unwrap();
    let Some(ChannelValue::Rotation(lane3_elbow)) = lane3.get(&elbow).copied() else {
        panic!("expected elbow rotation");
    };
    let Some(ChannelValue::Rotation(lane3_hand)) = lane3.get(&hand).copied() else {
        panic!("expected hand rotation");
    };
    let Some(ChannelValue::Vector3(lane3_pos)) = lane3.get(&hand_pos).copied() else {
        panic!("expected hand position");
    };
    let Some(ChannelValue::Vector3(lane3_end_pos)) = lane3_end.get(&hand_pos).copied() else {
        panic!("expected end hand position");
    };

    // Lane 2 is the current deterministic behavior: same progress for both.
    let lane2_elbow_t = quat_angle(elbow_from.inverse() * lane2_elbow) / quat_angle(elbow_from.inverse() * elbow_to);
    let lane2_hand_t = quat_angle(hand_from.inverse() * lane2_hand) / quat_angle(hand_from.inverse() * hand_to);
    assert!((lane2_elbow_t - 0.5).abs() < 0.02);
    assert!((lane2_hand_t - 0.5).abs() < 0.02);
    assert!((lane2_pos.y - 1.0).abs() < 1e-5, "linear path has no arc");

    // Lane 3 carries intent: elbow leads, hand lags.
    let lane3_elbow_t =
        quat_angle(elbow_from.inverse() * lane3_elbow) / quat_angle(elbow_from.inverse() * elbow_to);
    let lane3_hand_t =
        quat_angle(hand_from.inverse() * lane3_hand) / quat_angle(hand_from.inverse() * hand_to);
    assert!(lane3_elbow_t > lane3_hand_t + 0.15, "elbow should lead the hand");

    // Arc + momentum lift the hand path above the straight line mid-point.
    assert!(lane3_pos.y > lane2_pos.y + 0.2, "flow should create an upward arc");

    // Naive baseline is at least finite/normalized, but not the authored arc path.
    assert!((lane1_elbow.length() - 1.0).abs() < 1e-5);
    assert!((lane1_hand.length() - 1.0).abs() < 1e-5);

    // Momentum/arc settle: destination is authoritative.
    assert!((lane3_end_pos - Vec3::new(1.0, 1.0, 0.0)).length() < 1e-4);
}

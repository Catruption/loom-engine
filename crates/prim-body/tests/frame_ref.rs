//! Public-API proof for generic frame references.

use prim_body::{Anchor, AnchorSet, FrameBinding, FrameRef};
use prim_math::{Pose, Quat, Vec3};

fn approx_eq(a: f32, b: f32) {
    assert!((a - b).abs() < 1e-4, "{a} != {b}");
}

fn pose_approx_eq(actual: Pose, expected: Pose) {
    approx_eq(actual.position.x, expected.position.x);
    approx_eq(actual.position.y, expected.position.y);
    approx_eq(actual.position.z, expected.position.z);
    // Compare rotation effect via dot; sign is equivalent.
    let dot = actual.frame.to_quat().dot(expected.frame.to_quat()).abs();
    assert!(dot > 0.999, "rotation mismatch: dot={dot}");
}

#[test]
fn anchor_frame_ref_resolves_in_owner_space() {
    let mut anchors = AnchorSet::new();
    anchors.insert(Anchor::new(
        "grip.right",
        Pose::from_quat(Vec3::new(0.0, -1.0, 0.5), Quat::IDENTITY),
    ));

    let owner = Pose::from_quat(
        Vec3::new(10.0, 2.0, 0.0),
        Quat::from_rotation_y(std::f32::consts::FRAC_PI_2),
    );
    let resolved = FrameRef::anchor("grip.right")
        .resolve(owner, &anchors)
        .expect("anchor exists");

    let expected = owner.compose(Pose::from_quat(Vec3::new(0.0, -1.0, 0.5), Quat::IDENTITY));
    pose_approx_eq(resolved, expected);
}

#[test]
fn world_frame_ref_ignores_owner() {
    let anchors = AnchorSet::new();
    let world = Pose::from_quat(Vec3::new(1.0, 2.0, 3.0), Quat::from_rotation_z(0.2));
    let owner = Pose::from_quat(Vec3::new(99.0, 99.0, 99.0), Quat::from_rotation_x(1.0));

    let resolved = FrameRef::world(world).resolve(owner, &anchors).unwrap();
    pose_approx_eq(resolved, world);
}

#[test]
fn frame_binding_applies_local_offset_after_resolved_base() {
    let mut anchors = AnchorSet::new();
    anchors.insert(Anchor::new(
        "head.top",
        Pose::from_quat(Vec3::new(0.0, 2.0, 0.0), Quat::IDENTITY),
    ));

    let owner = Pose::from_quat(Vec3::new(5.0, 0.0, 0.0), Quat::IDENTITY);
    let offset = Pose::from_quat(
        Vec3::new(0.0, 0.25, 0.0),
        Quat::from_rotation_y(std::f32::consts::FRAC_PI_2),
    );
    let resolved = FrameBinding::anchor("head.top")
        .with_offset(offset)
        .resolve(owner, &anchors)
        .unwrap();

    // base is owner + anchor = (5,2,0), then offset applied in that base frame.
    let expected = owner
        .compose(Pose::from_quat(Vec3::new(0.0, 2.0, 0.0), Quat::IDENTITY))
        .compose(offset);
    pose_approx_eq(resolved, expected);
}

#[test]
fn missing_anchor_returns_none() {
    let anchors = AnchorSet::new();
    let owner = Pose::IDENTITY;
    assert!(FrameRef::anchor("missing").resolve(owner, &anchors).is_none());
    assert!(FrameBinding::anchor("missing").resolve(owner, &anchors).is_none());
}

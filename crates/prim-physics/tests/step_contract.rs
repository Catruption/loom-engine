use prim_body::{Body, CollisionSettings};
use prim_chunk::{BoxChunk, Chunk, SphereChunk};
use prim_math::{Pose, Quat, Vec3};
use prim_physics::{step_world, Constraint, ConstraintBinding};

fn box_body(center: Vec3, size: Vec3, mass: f32) -> Body {
    let mut body = Body::with_mass(Chunk::Box(BoxChunk::new(size)), mass).unwrap();
    body.motion.pose = Pose::from_quat(center, Quat::IDENTITY);
    body.collision = CollisionSettings {
        friction: 0.3,
        ..body.collision
    };
    body
}

fn sphere_body(center: Vec3, radius: f32, mass: f32) -> Body {
    let mut body = Body::with_mass(Chunk::Sphere(SphereChunk::new(radius, 16, 12)), mass).unwrap();
    body.motion.pose = Pose::from_quat(center, Quat::IDENTITY);
    body
}

fn assert_body_finite(body: &Body) {
    assert!(body.motion.pose.position.is_finite());
    assert!(body.motion.pose.frame.to_quat().is_finite());
    assert!(body.motion.linear_velocity.is_finite());
    assert!(body.motion.angular_velocity.is_finite());
    assert!(body.motion.force.is_finite());
    assert!(body.motion.torque.is_finite());
}

#[test]
fn step_world_is_deterministic_for_same_inputs() {
    let make = || {
        let mut a = box_body(Vec3::new(0.0, 3.0, 0.0), Vec3::splat(2.0), 1.0);
        a.motion.linear_velocity = Vec3::new(1.0, 0.0, 0.5);
        a.motion.angular_velocity = Vec3::new(0.0, 1.0, 0.0);
        let floor = Body::immovable(Chunk::Box(BoxChunk::new(Vec3::new(20.0, 2.0, 20.0)))).unwrap();
        vec![floor, a]
    };

    let mut world_a = make();
    let mut world_b = make();
    let mut contacts_a = Vec::new();
    let mut contacts_b = Vec::new();
    for _ in 0..120 {
        contacts_a = step_world(&mut world_a, &[], 1.0 / 60.0, Vec3::new(0.0, -196.2, 0.0), 8);
        contacts_b = step_world(&mut world_b, &[], 1.0 / 60.0, Vec3::new(0.0, -196.2, 0.0), 8);
    }

    assert_eq!(contacts_a.len(), contacts_b.len());
    for (ca, cb) in contacts_a.iter().zip(contacts_b.iter()) {
        assert_eq!(ca.body_a, cb.body_a);
        assert_eq!(ca.body_b, cb.body_b);
        assert_eq!(ca.point, cb.point);
        assert_eq!(ca.normal, cb.normal);
        assert_eq!(ca.penetration, cb.penetration);
    }
    for (a, b) in world_a.iter().zip(world_b.iter()) {
        assert_eq!(a.motion.pose.position, b.motion.pose.position);
        assert_eq!(a.motion.pose.frame.to_quat(), b.motion.pose.frame.to_quat());
        assert_eq!(a.motion.linear_velocity, b.motion.linear_velocity);
        assert_eq!(a.motion.angular_velocity, b.motion.angular_velocity);
    }
}

#[test]
fn step_world_keeps_motion_finite_under_contact() {
    let mut bodies = vec![
        Body::immovable(Chunk::Box(BoxChunk::new(Vec3::new(50.0, 2.0, 50.0)))).unwrap(),
        box_body(Vec3::new(0.0, 2.0, 0.0), Vec3::splat(2.0), 1.0),
        box_body(Vec3::new(0.5, 4.5, 0.0), Vec3::splat(2.0), 1.0),
        sphere_body(Vec3::new(-0.5, 7.0, 0.2), 1.0, 1.0),
    ];
    bodies[1].motion.linear_velocity = Vec3::new(3.0, -20.0, 0.0);
    bodies[2].motion.angular_velocity = Vec3::new(1.0, 2.0, 0.5);

    for _ in 0..240 {
        let contacts = step_world(&mut bodies, &[], 1.0 / 60.0, Vec3::new(0.0, -196.2, 0.0), 8);
        for contact in &contacts {
            assert!(contact.point.is_finite());
            assert!(contact.normal.is_finite());
            assert!(contact.penetration.is_finite());
            assert!(contact.normal_impulse.is_finite());
            // Contract: normal points from body A toward body B.
            assert!(contact.normal.length() > 0.9, "normal {:?}", contact.normal);
        }
        for body in &bodies {
            assert_body_finite(body);
        }
    }
}

#[test]
fn contact_normal_points_from_a_to_b() {
    // Build explicitly: A below, B above overlapping.
    let mut a = box_body(Vec3::new(0.0, 0.0, 0.0), Vec3::splat(2.0), 1.0);
    let mut b = box_body(Vec3::new(0.0, 1.0, 0.0), Vec3::splat(2.0), 1.0);
    a.collision = CollisionSettings { solve_contacts: false, report_overlaps: true, ..a.collision };
    b.collision = CollisionSettings { solve_contacts: false, report_overlaps: true, ..b.collision };
    let mut bodies = vec![a, b];

    let contacts = step_world(&mut bodies, &[], 1.0 / 60.0, Vec3::ZERO, 1);
    let contact = contacts.iter().find(|c| (c.body_a == 0 && c.body_b == 1) || (c.body_a == 1 && c.body_b == 0)).expect("overlap contact");
    let dir = bodies[contact.body_b].motion.pose.position - bodies[contact.body_a].motion.pose.position;
    assert!(contact.normal.dot(dir) > 0.0, "normal {:?} should point A->B for dir {:?}", contact.normal, dir);
}

#[test]
fn zero_dt_step_does_not_move_bodies_or_return_contacts() {
    let mut bodies = vec![
        box_body(Vec3::new(0.0, 0.0, 0.0), Vec3::splat(2.0), 1.0),
        box_body(Vec3::new(0.0, 1.0, 0.0), Vec3::splat(2.0), 1.0),
    ];
    bodies[0].motion.linear_velocity = Vec3::new(0.0, -10.0, 0.0);
    let before: Vec<_> = bodies.iter().map(|b| (b.motion.pose.position, b.motion.linear_velocity)).collect();

    let contacts = step_world(&mut bodies, &[], 0.0, Vec3::new(0.0, -9.8, 0.0), 4);
    assert!(contacts.is_empty());
    for (body, (pos, vel)) in bodies.iter().zip(before) {
        assert_eq!(body.motion.pose.position, pos);
        assert_eq!(body.motion.linear_velocity, vel);
    }
}

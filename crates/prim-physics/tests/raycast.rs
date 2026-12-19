use prim_body::{Body, CollisionSettings};
use prim_chunk::{BoxChunk, Chunk, SphereChunk};
use prim_math::{Pose, Quat, Vec3};
use prim_physics::{raycast_bodies, raycast_bodies_filtered, Ray};

fn box_body(center: Vec3, size: Vec3) -> Body {
    let mut body = Body::with_mass(Chunk::Box(BoxChunk::new(size)), 1.0).unwrap();
    body.motion.pose = Pose::from_quat(center, Quat::IDENTITY);
    body
}

fn sphere_body(center: Vec3, radius: f32) -> Body {
    let mut body = Body::with_mass(Chunk::Sphere(SphereChunk::new(radius, 16, 12)), 1.0).unwrap();
    body.motion.pose = Pose::from_quat(center, Quat::IDENTITY);
    body
}

#[test]
fn raycast_returns_nearest_hit_with_surface_point_and_normal() {
    let bodies = vec![
        box_body(Vec3::new(0.0, 0.0, -10.0), Vec3::splat(2.0)),
        box_body(Vec3::new(0.0, 0.0, -5.0), Vec3::splat(2.0)),
    ];
    let ray = Ray::new(Vec3::new(0.0, 0.0, 0.0), Vec3::new(0.0, 0.0, -1.0)).unwrap();

    let hit = raycast_bodies(&bodies, ray, 100.0).expect("hit");

    assert_eq!(hit.body_index, 1);
    assert!((hit.distance - 4.0).abs() < 1e-4, "distance {}", hit.distance);
    assert!((hit.position.z - (-4.0)).abs() < 1e-4, "position {:?}", hit.position);
    assert!(hit.normal.distance(Vec3::Z) < 1e-4, "normal {:?}", hit.normal);
}

#[test]
fn raycast_respects_max_distance() {
    let bodies = vec![box_body(Vec3::new(0.0, 0.0, -10.0), Vec3::splat(2.0))];
    let ray = Ray::new(Vec3::ZERO, Vec3::new(0.0, 0.0, -1.0)).unwrap();

    assert!(raycast_bodies(&bodies, ray, 8.0).is_none());
    assert!(raycast_bodies(&bodies, ray, 9.1).is_some());
}

#[test]
fn raycast_ignores_non_queryable_bodies() {
    let mut hidden = box_body(Vec3::new(0.0, 0.0, -5.0), Vec3::splat(2.0));
    hidden.collision = CollisionSettings {
        queryable: false,
        ..hidden.collision
    };
    let bodies = vec![hidden, box_body(Vec3::new(0.0, 0.0, -10.0), Vec3::splat(2.0))];
    let ray = Ray::new(Vec3::ZERO, Vec3::new(0.0, 0.0, -1.0)).unwrap();

    let hit = raycast_bodies(&bodies, ray, 100.0).expect("visible hit");
    assert_eq!(hit.body_index, 1);
}

#[test]
fn raycast_filter_can_ignore_self_or_selected_groups() {
    let bodies = vec![
        box_body(Vec3::new(0.0, 0.0, -5.0), Vec3::splat(2.0)),
        box_body(Vec3::new(0.0, 0.0, -10.0), Vec3::splat(2.0)),
    ];
    let ray = Ray::new(Vec3::ZERO, Vec3::new(0.0, 0.0, -1.0)).unwrap();

    let hit = raycast_bodies_filtered(&bodies, ray, 100.0, |index, _| index != 0).expect("hit");
    assert_eq!(hit.body_index, 1);
}

#[test]
fn raycast_hits_sphere_surface() {
    let bodies = vec![sphere_body(Vec3::new(5.0, 0.0, 0.0), 1.0)];
    let ray = Ray::new(Vec3::ZERO, Vec3::X).unwrap();

    let hit = raycast_bodies(&bodies, ray, 100.0).expect("hit");
    assert!((hit.distance - 4.0).abs() < 1e-4, "distance {}", hit.distance);
    assert!(hit.position.distance(Vec3::new(4.0, 0.0, 0.0)) < 1e-4);
    assert!(hit.normal.distance(Vec3::NEG_X) < 1e-4, "normal {:?}", hit.normal);
}

#[test]
fn raycast_misses_when_aabb_is_not_crossed() {
    let bodies = vec![box_body(Vec3::new(10.0, 10.0, -5.0), Vec3::splat(2.0))];
    let ray = Ray::new(Vec3::ZERO, Vec3::new(0.0, 0.0, -1.0)).unwrap();
    assert!(raycast_bodies(&bodies, ray, 100.0).is_none());
}

#[test]
fn raycast_rejects_negative_max_distance() {
    let bodies = vec![box_body(Vec3::new(0.0, 0.0, -5.0), Vec3::splat(2.0))];
    let ray = Ray::new(Vec3::ZERO, Vec3::new(0.0, 0.0, -1.0)).unwrap();
    assert!(raycast_bodies(&bodies, ray, -1.0).is_none());
}

#[test]
fn ray_new_rejects_invalid_direction_or_non_finite_input() {
    assert!(Ray::new(Vec3::ZERO, Vec3::ZERO).is_none());
    assert!(Ray::new(Vec3::ZERO, Vec3::new(f32::NAN, 0.0, -1.0)).is_none());
    assert!(Ray::new(Vec3::new(f32::INFINITY, 0.0, 0.0), Vec3::NEG_Z).is_none());
}

#[test]
fn raycast_query_can_require_solid_bodies() {
    let mut trigger = box_body(Vec3::new(0.0, 0.0, -5.0), Vec3::splat(2.0));
    trigger.collision = CollisionSettings {
        solve_contacts: false,
        ..trigger.collision
    };
    let bodies = vec![trigger, box_body(Vec3::new(0.0, 0.0, -10.0), Vec3::splat(2.0))];
    let ray = Ray::new(Vec3::ZERO, Vec3::new(0.0, 0.0, -1.0)).unwrap();

    let hit = prim_physics::raycast_bodies_query(
        &bodies,
        prim_physics::RayQuery::new(ray, 100.0).require_solid(true),
        |_, _| true,
    )
    .expect("solid hit");
    assert_eq!(hit.body_index, 1);
}

#[test]
fn raycast_query_can_include_non_queryable_when_requested() {
    let mut hidden = box_body(Vec3::new(0.0, 0.0, -5.0), Vec3::splat(2.0));
    hidden.collision = CollisionSettings {
        queryable: false,
        ..hidden.collision
    };
    let bodies = vec![hidden];
    let ray = Ray::new(Vec3::ZERO, Vec3::new(0.0, 0.0, -1.0)).unwrap();

    let hit = prim_physics::raycast_bodies_query(
        &bodies,
        prim_physics::RayQuery::new(ray, 100.0).require_queryable(false),
        |_, _| true,
    )
    .expect("hit");
    assert_eq!(hit.body_index, 0);
}

fn cylinder_body(center: Vec3, radius: f32, height: f32) -> Body {
    let mut body = Body::with_mass(Chunk::Cylinder(prim_chunk::CylinderChunk::new(radius, height, 16)), 1.0).unwrap();
    body.motion.pose = Pose::from_quat(center, Quat::IDENTITY);
    body
}

#[test]
fn raycast_hits_cylinder_cap() {
    let bodies = vec![cylinder_body(Vec3::ZERO, 1.0, 2.0)];
    let ray = Ray::new(Vec3::new(0.0, 5.0, 0.0), Vec3::NEG_Y).unwrap();
    let hit = raycast_bodies(&bodies, ray, 100.0).expect("cap hit");
    assert!((hit.distance - 4.0).abs() < 1e-4, "distance {}", hit.distance);
    assert!(hit.position.distance(Vec3::new(0.0, 1.0, 0.0)) < 1e-4, "pos {:?}", hit.position);
    assert!(hit.normal.distance(Vec3::Y) < 1e-4, "normal {:?}", hit.normal);
}

#[test]
fn raycast_hits_cylinder_side() {
    let bodies = vec![cylinder_body(Vec3::ZERO, 1.0, 2.0)];
    let ray = Ray::new(Vec3::new(5.0, 0.0, 0.0), Vec3::NEG_X).unwrap();
    let hit = raycast_bodies(&bodies, ray, 100.0).expect("side hit");
    assert!((hit.distance - 4.0).abs() < 1e-4, "distance {}", hit.distance);
    assert!(hit.position.distance(Vec3::new(1.0, 0.0, 0.0)) < 1e-4, "pos {:?}", hit.position);
    assert!(hit.normal.distance(Vec3::X) < 1e-4, "normal {:?}", hit.normal);
}

#[test]
fn raycast_misses_cylinder_corner_outside_radius_but_inside_aabb() {
    let bodies = vec![cylinder_body(Vec3::ZERO, 1.0, 2.0)];
    // x/z = 0.9 is inside the box proxy but outside radius (0.9^2+0.9^2 > 1).
    let ray = Ray::new(Vec3::new(0.9, 5.0, 0.9), Vec3::NEG_Y).unwrap();
    assert!(raycast_bodies(&bodies, ray, 100.0).is_none());
}

#[test]
fn raycast_hits_rotated_cylinder() {
    let mut body = cylinder_body(Vec3::ZERO, 1.0, 2.0);
    // Rotate cylinder so its local Y axis lies along world X.
    body.motion.pose = Pose::from_quat(Vec3::ZERO, Quat::from_rotation_z(std::f32::consts::FRAC_PI_2));
    let bodies = vec![body];
    let ray = Ray::new(Vec3::new(5.0, 0.0, 0.0), Vec3::NEG_X).unwrap();
    let hit = raycast_bodies(&bodies, ray, 100.0).expect("hit rotated cylinder cap/side region");
    // After rotation, caps face +/-X at distance 1 from center and radius is along Y/Z.
    assert!((hit.distance - 4.0).abs() < 1e-3, "distance {}", hit.distance);
    assert!(hit.position.distance(Vec3::new(1.0, 0.0, 0.0)) < 1e-3, "pos {:?}", hit.position);
    assert!(hit.normal.distance(Vec3::X) < 1e-3, "normal {:?}", hit.normal);
}

#[test]
fn raycast_returns_exit_hit_when_origin_is_inside_sphere() {
    let bodies = vec![sphere_body(Vec3::ZERO, 2.0)];
    let ray = Ray::new(Vec3::new(0.5, 0.0, 0.0), Vec3::X).unwrap();
    let hit = raycast_bodies(&bodies, ray, 100.0).expect("exit hit");
    assert!((hit.distance - 1.5).abs() < 1e-4, "distance {}", hit.distance);
    assert!(hit.position.distance(Vec3::new(2.0, 0.0, 0.0)) < 1e-4, "pos {:?}", hit.position);
    assert!(hit.normal.distance(Vec3::X) < 1e-4, "normal {:?}", hit.normal);
}

#[test]
fn raycast_returns_exit_hit_when_origin_is_inside_box() {
    let bodies = vec![box_body(Vec3::ZERO, Vec3::splat(2.0))];
    let ray = Ray::new(Vec3::new(0.25, 0.0, 0.0), Vec3::X).unwrap();
    let hit = raycast_bodies(&bodies, ray, 100.0).expect("exit hit");
    assert!((hit.distance - 0.75).abs() < 1e-4, "distance {}", hit.distance);
    assert!(hit.position.distance(Vec3::new(1.0, 0.0, 0.0)) < 1e-4, "pos {:?}", hit.position);
    assert!(hit.normal.distance(Vec3::X) < 1e-4, "normal {:?}", hit.normal);
}

#[test]
fn raycast_hits_rotated_box_face() {
    let mut body = box_body(Vec3::ZERO, Vec3::new(2.0, 2.0, 2.0));
    body.motion.pose = Pose::from_quat(Vec3::ZERO, Quat::from_rotation_y(std::f32::consts::FRAC_PI_2));
    let bodies = vec![body];
    let ray = Ray::new(Vec3::new(5.0, 0.0, 0.0), Vec3::NEG_X).unwrap();
    let hit = raycast_bodies(&bodies, ray, 100.0).expect("hit");
    assert!((hit.distance - 4.0).abs() < 1e-4, "distance {}", hit.distance);
    assert!(hit.position.distance(Vec3::new(1.0, 0.0, 0.0)) < 1e-4, "pos {:?}", hit.position);
    assert!(hit.normal.distance(Vec3::X) < 1e-4, "normal {:?}", hit.normal);
}

#[test]
fn raycast_rejects_nan_max_distance() {
    let bodies = vec![box_body(Vec3::new(0.0, 0.0, -5.0), Vec3::splat(2.0))];
    let ray = Ray::new(Vec3::ZERO, Vec3::new(0.0, 0.0, -1.0)).unwrap();
    assert!(raycast_bodies(&bodies, ray, f32::NAN).is_none());
}

fn wedge_body(center: Vec3, size: Vec3) -> Body {
    let mut body = Body::with_mass(Chunk::Wedge(prim_chunk::WedgeChunk::new(size)), 1.0).unwrap();
    body.motion.pose = Pose::from_quat(center, Quat::IDENTITY);
    body
}

#[test]
fn raycast_hits_wedge_front_face() {
    let bodies = vec![wedge_body(Vec3::ZERO, Vec3::new(2.0, 2.0, 2.0))];
    let ray = Ray::new(Vec3::new(0.0, -0.5, 5.0), Vec3::NEG_Z).unwrap();
    let hit = raycast_bodies(&bodies, ray, 100.0).expect("hit");
    assert!((hit.distance - 4.0).abs() < 1e-4, "distance {}", hit.distance);
    assert!(hit.position.distance(Vec3::new(0.0, -0.5, 1.0)) < 1e-4, "pos {:?}", hit.position);
    assert!(hit.normal.distance(Vec3::Z) < 1e-4, "normal {:?}", hit.normal);
}

#[test]
fn raycast_misses_wedge_empty_corner_inside_bounding_box() {
    let bodies = vec![wedge_body(Vec3::ZERO, Vec3::new(2.0, 2.0, 2.0))];
    // This point is inside the wedge AABB but outside the actual wedge volume
    // (top-left corner at -x,+y side).
    let ray = Ray::new(Vec3::new(-0.8, 0.8, 5.0), Vec3::NEG_Z).unwrap();
    assert!(raycast_bodies(&bodies, ray, 100.0).is_none());
}

#[test]
fn raycast_hits_wedge_slope() {
    let bodies = vec![wedge_body(Vec3::ZERO, Vec3::new(2.0, 2.0, 2.0))];
    let ray = Ray::new(Vec3::new(-2.0, 0.0, 0.0), Vec3::X).unwrap();
    let hit = raycast_bodies(&bodies, ray, 100.0).expect("hit slope");
    // Slope is the plane x = y for this wedge orientation (normal points toward -x,-y).
    assert!(hit.position.x <= 0.0 + 1e-3);
    assert!((hit.position.x - hit.position.y).abs() < 1e-3, "pos {:?}", hit.position);
    assert!(hit.normal.x < 0.0 && hit.normal.y > 0.0, "normal {:?}", hit.normal);
}

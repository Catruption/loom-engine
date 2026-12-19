use prim_body::Body;
use prim_chunk::{BoxChunk, Chunk};
use prim_math::{Pose, Quat, Vec3};
use prim_physics::{
    raycast_bodies_query_with, step_world_scheduled_with, step_world_with, LoomBackend,
    PhysicsBackend, Ray, RayQuery, SleepTracker,
};

fn box_body(center: Vec3, size: Vec3) -> Body {
    let mut body = Body::with_mass(Chunk::Box(BoxChunk::new(size)), 1.0).unwrap();
    body.motion.pose = Pose::from_quat(center, Quat::IDENTITY);
    body
}

#[test]
fn loom_backend_raycast_matches_contract() {
    let bodies = vec![
        box_body(Vec3::new(0.0, 0.0, -10.0), Vec3::splat(2.0)),
        box_body(Vec3::new(0.0, 0.0, -5.0), Vec3::splat(2.0)),
    ];
    let ray = Ray::new(Vec3::ZERO, Vec3::new(0.0, 0.0, -1.0)).unwrap();
    let hit = LoomBackend
        .raycast(&bodies, RayQuery::new(ray, 100.0), &mut |_, _| true)
        .expect("hit");
    assert_eq!(hit.body_index, 1);
}

#[test]
fn explicit_backend_step_and_raycast_work() {
    let mut bodies = vec![
        box_body(Vec3::new(0.0, 2.0, 0.0), Vec3::splat(2.0)),
        {
            let mut b = Body::immovable(Chunk::Box(BoxChunk::new(Vec3::new(20.0, 2.0, 20.0)))).unwrap();
            b.motion.pose = Pose::from_quat(Vec3::new(0.0, -1.0, 0.0), Quat::IDENTITY);
            b
        },
    ];
    let mut backend = LoomBackend;
    let contacts = step_world_with(&mut backend, &mut bodies, &[], 1.0 / 60.0, Vec3::new(0.0, -196.2, 0.0), 8);
    assert!(contacts.len() <= 16);

    let ray = Ray::new(Vec3::new(0.0, 10.0, 0.0), Vec3::new(0.0, -1.0, 0.0)).unwrap();
    let hit = raycast_bodies_query_with(&backend, &bodies, RayQuery::new(ray, 100.0), &mut |_, _| true);
    assert!(hit.is_some());
}

#[test]
fn explicit_backend_scheduled_step_returns_report() {
    let mut bodies = vec![
        box_body(Vec3::new(0.0, 2.0, 0.0), Vec3::splat(2.0)),
        {
            let mut b = Body::immovable(Chunk::Box(BoxChunk::new(Vec3::new(20.0, 2.0, 20.0)))).unwrap();
            b.motion.pose = Pose::from_quat(Vec3::new(0.0, -1.0, 0.0), Quat::IDENTITY);
            b
        },
    ];
    let mut tracker = SleepTracker::new(bodies.len());
    let mut backend = LoomBackend;
    let (_contacts, report) = step_world_scheduled_with(
        &mut backend,
        &mut bodies,
        &[],
        1.0 / 60.0,
        Vec3::new(0.0, -196.2, 0.0),
        8,
        &mut tracker,
    );
    assert_eq!(report.bindings_total, 0);
}

struct NullBackend;
impl PhysicsBackend for NullBackend {
    fn step_world(&mut self, _bodies: &mut [Body], _constraints: &[prim_physics::ConstraintBinding], _dt: f32, _gravity: Vec3, _iters: u8) -> Vec<prim_physics::Contact> { Vec::new() }
    fn step_world_scheduled(&mut self, _bodies: &mut [Body], constraints: &[prim_physics::ConstraintBinding], _dt: f32, _gravity: Vec3, _iters: u8, _tracker: &mut SleepTracker) -> (Vec<prim_physics::Contact>, prim_physics::StepReport) {
        (Vec::new(), prim_physics::StepReport { bindings_total: constraints.len(), ..prim_physics::StepReport::default() })
    }
    fn raycast(&self, _bodies: &[Body], _query: RayQuery, _accept: &mut dyn FnMut(usize, &Body) -> bool) -> Option<prim_physics::RayHit> { None }
}

#[test]
fn custom_backend_is_swappable() {
    let mut bodies = vec![box_body(Vec3::ZERO, Vec3::splat(1.0))];
    let mut backend = NullBackend;
    let contacts = step_world_with(&mut backend, &mut bodies, &[], 1.0/60.0, Vec3::new(0.0,-9.8,0.0), 8);
    assert!(contacts.is_empty());
    let hit = raycast_bodies_query_with(&backend, &bodies, RayQuery::new(Ray::new(Vec3::new(0.0,5.0,0.0), Vec3::new(0.0,-1.0,0.0)).unwrap(), 10.0), &mut |_,_| true);
    assert!(hit.is_none());
}

#[test]
fn backend_is_object_safe() {
    let mut bodies = vec![box_body(Vec3::new(0.0, 2.0, 0.0), Vec3::splat(2.0))];
    let mut backend: Box<dyn PhysicsBackend> = Box::new(LoomBackend);
    let contacts = step_world_with(&mut *backend, &mut bodies, &[], 1.0 / 60.0, Vec3::new(0.0, -9.8, 0.0), 8);
    let _ = contacts;
    let ray = Ray::new(Vec3::new(0.0, 10.0, 0.0), Vec3::new(0.0, -1.0, 0.0)).unwrap();
    let _ = raycast_bodies_query_with(&*backend, &bodies, RayQuery::new(ray, 10.0), &mut |_, _| true);
}

#[test]
fn loom_backend_matches_free_functions() {
    let make = || {
        vec![
            box_body(Vec3::new(0.0, 2.0, 0.0), Vec3::splat(2.0)),
            {
                let mut b = Body::immovable(Chunk::Box(BoxChunk::new(Vec3::new(20.0, 2.0, 20.0)))).unwrap();
                b.motion.pose = Pose::from_quat(Vec3::new(0.0, -1.0, 0.0), Quat::IDENTITY);
                b
            },
        ]
    };
    let mut a = make();
    let mut b = make();
    let ca = prim_physics::step_world(&mut a, &[], 1.0 / 60.0, Vec3::new(0.0, -196.2, 0.0), 8);
    let mut backend = LoomBackend;
    let cb = step_world_with(&mut backend, &mut b, &[], 1.0 / 60.0, Vec3::new(0.0, -196.2, 0.0), 8);
    assert_eq!(ca.len(), cb.len());
    assert_eq!(a[0].motion.pose.position, b[0].motion.pose.position);
    assert_eq!(a[0].motion.linear_velocity, b[0].motion.linear_velocity);

    let ray = Ray::new(Vec3::new(0.0, 10.0, 0.0), Vec3::new(0.0, -1.0, 0.0)).unwrap();
    let ha = prim_physics::raycast_bodies_query(&a, RayQuery::new(ray, 100.0), &mut |_i: usize, _b: &Body| true).unwrap();
    let hb = raycast_bodies_query_with(&backend, &a, RayQuery::new(ray, 100.0), &mut |_i: usize, _b: &Body| true).unwrap();
    assert_eq!(ha.body_index, hb.body_index);
    assert_eq!(ha.distance, hb.distance);
}

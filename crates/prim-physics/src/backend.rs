use crate::{ConstraintBinding, RayHit, RayQuery, SleepTracker, StepReport};
use prim_body::Body;
use prim_math::Vec3;

/// Narrow physics backend contract.
///
/// Loom owns the data (`Body`, constraints, query types). A backend owns the
/// stepping/query algorithm. This keeps the solver swappable without leaking a
/// game-specific object model into shared engine code.
pub trait PhysicsBackend {
    /// Advance one fixed step. Returns generated contacts for this step.
    fn step_world(
        &mut self,
        bodies: &mut [Body],
        constraints: &[ConstraintBinding],
        dt: f32,
        gravity: Vec3,
        solver_iterations: u8,
    ) -> Vec<crate::Contact>;

    /// Advance one fixed step with caller-owned sleep state.
    fn step_world_scheduled(
        &mut self,
        bodies: &mut [Body],
        constraints: &[ConstraintBinding],
        dt: f32,
        gravity: Vec3,
        solver_iterations: u8,
        tracker: &mut SleepTracker,
    ) -> (Vec<crate::Contact>, StepReport);

    /// Cast a ray against body chunks. Stateless query.
    fn raycast(
        &self,
        bodies: &[Body],
        query: RayQuery,
        accept: &mut dyn FnMut(usize, &Body) -> bool,
    ) -> Option<RayHit>;
}

/// Default Loom backend: fixed-step, source-shaped legacy-friendly solver.
#[derive(Clone, Copy, Debug, Default)]
pub struct LoomBackend;

impl PhysicsBackend for LoomBackend {
    fn step_world(
        &mut self,
        bodies: &mut [Body],
        constraints: &[ConstraintBinding],
        dt: f32,
        gravity: Vec3,
        solver_iterations: u8,
    ) -> Vec<crate::Contact> {
        crate::constraints::step_world(bodies, constraints, dt, gravity, solver_iterations)
    }

    fn step_world_scheduled(
        &mut self,
        bodies: &mut [Body],
        constraints: &[ConstraintBinding],
        dt: f32,
        gravity: Vec3,
        solver_iterations: u8,
        tracker: &mut SleepTracker,
    ) -> (Vec<crate::Contact>, StepReport) {
        crate::constraints::step_world_scheduled(bodies, constraints, dt, gravity, solver_iterations, tracker)
    }

    fn raycast(
        &self,
        bodies: &[Body],
        query: RayQuery,
        accept: &mut dyn FnMut(usize, &Body) -> bool,
    ) -> Option<RayHit> {
        crate::contacts::raycast_bodies_query(bodies, query, accept)
    }
}

pub static LOOM_BACKEND: LoomBackend = LoomBackend;

impl<B: PhysicsBackend + ?Sized> PhysicsBackend for &mut B {
    fn step_world(
        &mut self,
        bodies: &mut [Body],
        constraints: &[ConstraintBinding],
        dt: f32,
        gravity: Vec3,
        solver_iterations: u8,
    ) -> Vec<crate::Contact> {
        (**self).step_world(bodies, constraints, dt, gravity, solver_iterations)
    }

    fn step_world_scheduled(
        &mut self,
        bodies: &mut [Body],
        constraints: &[ConstraintBinding],
        dt: f32,
        gravity: Vec3,
        solver_iterations: u8,
        tracker: &mut SleepTracker,
    ) -> (Vec<crate::Contact>, StepReport) {
        (**self).step_world_scheduled(bodies, constraints, dt, gravity, solver_iterations, tracker)
    }

    fn raycast(
        &self,
        bodies: &[Body],
        query: RayQuery,
        accept: &mut dyn FnMut(usize, &Body) -> bool,
    ) -> Option<RayHit> {
        (**self).raycast(bodies, query, accept)
    }
}

impl PhysicsBackend for Box<dyn PhysicsBackend> {
    fn step_world(
        &mut self,
        bodies: &mut [Body],
        constraints: &[ConstraintBinding],
        dt: f32,
        gravity: Vec3,
        solver_iterations: u8,
    ) -> Vec<crate::Contact> {
        (**self).step_world(bodies, constraints, dt, gravity, solver_iterations)
    }

    fn step_world_scheduled(
        &mut self,
        bodies: &mut [Body],
        constraints: &[ConstraintBinding],
        dt: f32,
        gravity: Vec3,
        solver_iterations: u8,
        tracker: &mut SleepTracker,
    ) -> (Vec<crate::Contact>, StepReport) {
        (**self).step_world_scheduled(bodies, constraints, dt, gravity, solver_iterations, tracker)
    }

    fn raycast(
        &self,
        bodies: &[Body],
        query: RayQuery,
        accept: &mut dyn FnMut(usize, &Body) -> bool,
    ) -> Option<RayHit> {
        (**self).raycast(bodies, query, accept)
    }
}

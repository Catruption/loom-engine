//! Headless end-to-end harness, both directions:
//! client input frames -> packet/fragment boundary -> input timeline ->
//! scheduled physics -> authoritative pose store -> per-client interest
//! management -> delta bytes -> packet/fragment boundary -> client snapshots.
//! No sockets: a seeded in-process link hands fragments back to the decoder,
//! with caller-owned retries, and acknowledgements are simulated one tick late.
//! Pass `lossy` as the fifth argument to inject drop, duplication, and
//! reordering on that link.
//!
//! Usage: cargo run -p scale-harness -- [bodies] [clients] [movers] [ticks] [clean|lossy]

use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;

use prim_body::Body;
use prim_boundary::{
    decode_fragment, decode_packet, encode_fragment, encode_packet, fragment, Assembler, Channel,
    ConnectionId, MessageId, Packet,
};
use prim_chunk::{BoxChunk, Chunk};
use prim_core::{ComponentStore, Entity, EntityAllocator, RelationId, Tick};
use prim_input::{ActionId, InputFrame, InputStreamId, InputValue};
use prim_math::{Frame, Pose, Vec3};
use prim_net::{
    decode_delta, decode_input_batch, encode_input_batch, encode_pose, CapabilityId, ClockError,
    ClockEstimate, ClockSample, ClockWindow, CorrectionKind, CorrectionPlan, CorrectionPolicy,
    DeltaEncoder, InputTimeline, RelevancyIndex, RelevancyView, ShadowPair, Snapshot, TimelineError,
};
use prim_physics::{
    step_world_scheduled, Constraint, ConstraintBinding, SleepTracker, StepReport,
};
use prim_transport_loopback::{LoopbackEndpoint, LoopbackLink, NetworkConditions};

const CELL_SIZE: f32 = 32.0;
const VIEW_RADIUS: f32 = 48.0;
const DT: f32 = 1.0 / 60.0;
const SOLVER_ITERATIONS: u8 = 4;
const POSE_CAPABILITY: CapabilityId = CapabilityId(1);
const HARNESS_MTU: usize = 96;

#[derive(Clone, Copy, Debug, Default)]
pub struct TickStats {
    pub physics: StepReport,
    pub memberships: usize,
    pub view_changes: usize,
    pub wire_bytes: usize,
    pub wire_packets: usize,
    pub wire_changes: usize,
    pub input_bytes: usize,
    pub applied_clients: usize,
}

/// Caller-side prediction/reconciliation recipe for one client.
///
/// This lives in the harness rather than `prim-net` because deciding when a
/// correction is applied is client policy. `ShadowPair` and `CorrectionPlan`
/// only supply evidence; this loop owns the local pose lane that evidence is
/// applied to. It never touches the authoritative store or a player.
#[derive(Clone, Debug)]
pub struct ClientCorrectionLoop {
    policy: CorrectionPolicy,
    local: BTreeMap<Entity, Pose>,
    shadows: BTreeMap<Entity, ShadowPair<Pose>>,
    applied: Vec<(Tick, Entity, CorrectionPlan)>,
}

impl ClientCorrectionLoop {
    pub fn new(policy: CorrectionPolicy) -> Self {
        Self {
            policy,
            local: BTreeMap::new(),
            shadows: BTreeMap::new(),
            applied: Vec::new(),
        }
    }

    /// Record a locally predicted pose at `tick`. Callers advance prediction
    /// from their own input and simulation rules; this only stores the result.
    pub fn predict(&mut self, tick: Tick, entity: Entity, pose: Pose) {
        self.local.insert(entity, pose);
        self.shadows
            .entry(entity)
            .or_default()
            .record_predicted(tick, pose);
    }

    /// Record an observed authoritative pose at `tick`. The role is supplied
    /// by the caller; nothing here verifies or grants authority.
    pub fn observe_authoritative(&mut self, tick: Tick, entity: Entity, pose: Pose) {
        self.shadows
            .entry(entity)
            .or_default()
            .record_authoritative(tick, pose);
    }

    pub fn local_pose(&self, entity: Entity) -> Option<Pose> {
        self.local.get(&entity).copied()
    }

    /// Apply passive correction plans at `tick` to this client's local poses
    /// and return the plans that were actually applied.
    pub fn reconcile(&mut self, tick: Tick) -> Vec<(Entity, CorrectionPlan)> {
        let Self {
            policy,
            local,
            shadows,
            applied,
        } = self;
        let mut plans = Vec::new();
        for (&entity, pair) in shadows.iter() {
            let Ok(reconciliation) = pair.pose_plan_at(tick, *policy) else {
                continue;
            };
            let plan = reconciliation.plan;
            if plan.kind == CorrectionKind::None {
                continue;
            }
            let Some(pose) = local.get_mut(&entity) else {
                continue;
            };
            *pose = plan.pose;
            plans.push((entity, plan));
        }
        applied.extend(plans.iter().map(|&(entity, plan)| (tick, entity, plan)));
        plans
    }

    pub fn applied(&self) -> &[(Tick, Entity, CorrectionPlan)] {
        &self.applied
    }
}

/// Caller-side clock acceptance recipe for one client.
///
/// `ClockWindow` only aggregates; deciding how many samples are enough and how
/// much jitter or delay to tolerate is local policy. This type holds the last
/// accepted estimate and translates ticks with it, but never changes a clock or
/// grants authority to a peer.
#[derive(Clone, Debug)]
pub struct ClientClockController {
    window: ClockWindow,
    max_jitter_ticks: u128,
    max_round_trip_ticks: u128,
    required_samples: usize,
    accepted: Option<ClockEstimate>,
}

impl ClientClockController {
    pub fn new(
        capacity: usize,
        max_jitter_ticks: u128,
        max_round_trip_ticks: u128,
        required_samples: usize,
    ) -> Option<Self> {
        let window = ClockWindow::new(capacity)?;
        let required_samples = required_samples.max(1).min(capacity);
        Some(Self {
            window,
            max_jitter_ticks,
            max_round_trip_ticks,
            required_samples,
            accepted: None,
        })
    }

    /// Add a coherent sample and return the estimate only when this caller's
    /// acceptance thresholds are met. Rejected samples stay in the bounded
    /// window so later estimates can recover as conditions improve.
    pub fn observe(&mut self, sample: ClockSample) -> Result<Option<ClockEstimate>, ClockError> {
        self.window.push(sample)?;
        let Some(estimate) = self.window.estimate() else {
            return Ok(None);
        };
        let accepted = estimate.sample_count >= self.required_samples
            && estimate.jitter_ticks <= self.max_jitter_ticks
            && estimate.round_trip_ticks <= self.max_round_trip_ticks;
        if accepted {
            self.accepted = Some(estimate);
        }
        Ok(accepted.then_some(estimate))
    }

    pub fn accepted(&self) -> Option<ClockEstimate> {
        self.accepted
    }

    pub fn to_local(&self, remote: Tick) -> Option<Tick> {
        self.accepted.map(|estimate| estimate.to_local(remote))
    }

    pub fn to_remote(&self, local: Tick) -> Option<Tick> {
        self.accepted.map(|estimate| estimate.to_remote(local))
    }
}

/// Caller-side fixed-step replay of the harness world from recorded inputs.
///
/// It owns a private copy of the authored world and applies tick-indexed frames
/// through the same mover rule and scheduled physics step as the live harness.
/// No network or authority decision is made here; the replay only reproduces
/// motion from data the caller recorded.
#[derive(Clone, Debug)]
pub struct WorldReplay {
    entities: Vec<Entity>,
    bodies: Vec<Body>,
    constraints: Vec<ConstraintBinding>,
    tracker: SleepTracker,
    timeline: InputTimeline,
    streams: Vec<InputStreamId>,
    turn: ActionId,
    movers: usize,
}

impl WorldReplay {
    pub fn new(body_count: usize, client_count: usize, movers: usize) -> Self {
        let (entities, bodies, constraints, _) = build_world(body_count);
        Self {
            entities,
            bodies,
            constraints,
            tracker: SleepTracker::new(body_count),
            timeline: InputTimeline::new(),
            streams: (0..client_count)
                .map(|index| InputStreamId(index as u64 + 1))
                .collect(),
            turn: ActionId::new("turn").expect("valid action name"),
            movers,
        }
    }

    pub fn record(&mut self, stream: InputStreamId, frame: InputFrame) -> Result<(), TimelineError> {
        self.timeline.record(stream, frame)
    }

    /// Run one deterministic step and return its scheduled physics report.
    pub fn step(&mut self, tick: Tick) -> StepReport {
        drive_movers(
            &mut self.bodies,
            self.movers,
            &self.streams,
            &self.timeline,
            &self.turn,
            tick,
        );
        let (_, report) = step_world_scheduled(
            &mut self.bodies,
            &self.constraints,
            DT,
            Vec3::ZERO,
            SOLVER_ITERATIONS,
            &mut self.tracker,
        );
        report
    }

    pub fn poses(&self) -> impl Iterator<Item = (Entity, Pose)> + '_ {
        self.entities
            .iter()
            .copied()
            .zip(self.bodies.iter().map(|body| body.motion.pose))
    }
}

/// Build the authored body/constraint world used by both the live harness and
/// its replay. Entity IDs start from the same allocator in both cases, so
/// recorded input can reproduce the run without network state.
fn build_world(body_count: usize) -> (Vec<Entity>, Vec<Body>, Vec<ConstraintBinding>, ComponentStore<Pose>) {
    let mut allocator = EntityAllocator::new();
    let mut entities = Vec::with_capacity(body_count);
    let mut bodies = Vec::with_capacity(body_count);
    let mut poses = ComponentStore::new();

    for index in 0..body_count {
        let position = Vec3::new(
            (index % 20) as f32 * 4.0,
            0.0,
            (index / 20) as f32 * 4.0,
        );
        let mut body = Body::with_mass(Chunk::Box(BoxChunk::new(Vec3::splat(2.0))), 1.0)
            .expect("box body is valid");
        body.motion.pose = Pose::new(position, Frame::IDENTITY);
        let entity = allocator.spawn();
        poses.insert(entity, body.motion.pose);
        entities.push(entity);
        bodies.push(body);
    }

    // Adjacent bodies in each row form a welded assembly. The target anchor
    // cancels their authored offset, so the rest pose already satisfies the
    // constraint and sleep can actually settle it.
    let mut constraints = Vec::new();
    for index in (0..body_count.saturating_sub(1)).step_by(2) {
        constraints.push(ConstraintBinding {
            body_a: index,
            body_b: index + 1,
            constraint: Constraint::fixed(
                Pose::IDENTITY,
                Pose::new(Vec3::new(-4.0, 0.0, 0.0), Frame::IDENTITY),
            ),
        });
    }

    (entities, bodies, constraints, poses)
}

/// Apply the recorded turn action to the leading bodies before a physics step.
fn drive_movers(
    bodies: &mut [Body],
    movers: usize,
    streams: &[InputStreamId],
    timeline: &InputTimeline,
    turn: &ActionId,
    tick: Tick,
) {
    for (index, body) in bodies.iter_mut().enumerate().take(movers) {
        let Some(&stream) = streams.get(index % streams.len().max(1)) else {
            continue;
        };
        let value = timeline
            .at(stream, tick)
            .and_then(|frame| frame.get(turn))
            .and_then(|value| match value {
                InputValue::Scalar(value) => Some(value),
                _ => None,
            })
            .unwrap_or(0.0);
        let phase = (index / 2) as f32 * 0.7 + value;
        body.motion.linear_velocity = Vec3::new(phase.cos() * 2.0, 0.0, phase.sin() * 2.0);
    }
}

pub struct Harness {
    entities: Vec<Entity>,
    bodies: Vec<Body>,
    constraints: Vec<ConstraintBinding>,
    relations: Vec<(RelationId, Entity, Entity)>,
    poses: ComponentStore<Pose>,
    index: RelevancyIndex,
    views: Vec<RelevancyView>,
    tracker: SleepTracker,
    encoder: DeltaEncoder,
    assembler: Assembler,
    /// Endpoint 0 is the client side, endpoint 1 the server side.
    link: (LoopbackEndpoint, LoopbackEndpoint),
    client_states: Vec<Snapshot>,
    timeline: InputTimeline,
    streams: Vec<InputStreamId>,
    forward: ActionId,
    turn: ActionId,
    message_id: u64,
    tick: u64,
    movers: usize,
}

impl Harness {
    /// Bodies are laid out on a loose grid with gaps, so contact generation
    /// stays idle and the numbers reflect solving and view work.
    pub fn new(body_count: usize, client_count: usize, movers: usize) -> Self {
        Self::new_with_conditions(body_count, client_count, movers, NetworkConditions::default())
    }

    pub fn new_with_conditions(
        body_count: usize,
        client_count: usize,
        movers: usize,
        conditions: NetworkConditions,
    ) -> Self {
        let (entities, bodies, constraints, poses) = build_world(body_count);

        // The same welded pairs are also generic relations. A client only
        // receives a relation when both endpoints are inside its view.
        let relations: Vec<_> = constraints
            .iter()
            .enumerate()
            .map(|(index, binding)| {
                (
                    RelationId::new(index as u64 + 1),
                    entities[binding.body_a],
                    entities[binding.body_b],
                )
            })
            .collect();

        let streams: Vec<_> = (0..client_count)
            .map(|index| InputStreamId(index as u64 + 1))
            .collect();

        Self {
            entities,
            bodies,
            constraints,
            relations,
            poses,
            index: RelevancyIndex::new(CELL_SIZE),
            views: (0..client_count).map(|_| RelevancyView::new(VIEW_RADIUS)).collect(),
            tracker: SleepTracker::new(body_count),
            encoder: DeltaEncoder::new(),
            assembler: Assembler::default(),
            link: LoopbackLink::pair(conditions),
            client_states: (0..client_count).map(|_| Snapshot::new(Tick(0))).collect(),
            timeline: InputTimeline::new(),
            streams,
            forward: ActionId::new("move_forward").expect("valid action name"),
            turn: ActionId::new("turn").expect("valid action name"),
            message_id: 0,
            tick: 0,
            movers,
        }
    }

    pub fn body_count(&self) -> usize {
        self.bodies.len()
    }

    pub fn client_count(&self) -> usize {
        self.views.len()
    }

    pub fn step(&mut self) -> TickStats {
        self.tick += 1;
        let tick = Tick(self.tick);
        let mut stats = TickStats::default();

        // Client -> server: each stream sends this tick's input through the
        // same envelope/fragment path; the server records it by tick.
        for (client, &stream) in self.streams.iter().enumerate() {
            let mut frame = InputFrame::new(tick, self.tick);
            frame
                .set(self.forward.clone(), InputValue::Digital(true))
                .expect("valid action");
            let turn = (client as f32 + self.tick as f32) * 0.05;
            frame
                .set(self.turn.clone(), InputValue::Scalar(turn))
                .expect("valid action");
            let bytes = encode_input_batch(stream, &[frame]);
            let payload = deliver_packet(
                ConnectionId(client as u64),
                self.tick,
                tick.0.checked_sub(1),
                Channel::Unreliable,
                bytes,
                &mut self.message_id,
                &mut self.assembler,
                &self.link.0,
                &self.link.1,
                &mut stats,
            );
            stats.input_bytes += payload.len();
            let (stream, frames) = decode_input_batch(&payload).expect("input batch decodes");
            for frame in frames {
                self.timeline.record(stream, frame).expect("input recorded once");
            }
        }

        // A few bodies are driven by the received input, so the timeline is
        // part of the simulation rather than a decorative record.
        drive_movers(
            &mut self.bodies,
            self.movers,
            &self.streams,
            &self.timeline,
            &self.turn,
            tick,
        );

        let (_, physics) = step_world_scheduled(
            &mut self.bodies,
            &self.constraints,
            DT,
            Vec3::ZERO,
            SOLVER_ITERATIONS,
            &mut self.tracker,
        );
        stats.physics = physics;

        // Publish the authoritative poses into the store the views narrowphase
        // against. The store stays the single source of truth.
        for (entity, body) in self.entities.iter().zip(self.bodies.iter()) {
            self.poses.insert(*entity, body.motion.pose);
        }
        self.index.rebuild(&self.poses);

        for (client, view) in self.views.iter_mut().enumerate() {
            let center = Vec3::new(client as f32 * 6.0, 0.0, 0.0);
            let delta = view.refresh(center, &self.index, &self.poses);
            stats.memberships += view.len();
            stats.view_changes += delta.entered.len() + delta.left.len();
        }

        // Build one snapshot per client from its relevancy view, run it through
        // the real wire format, and apply it to the client's own state.
        for (client, view) in self.views.iter().enumerate() {
            let mut authoritative = Snapshot::new(tick);
            let members: BTreeSet<Entity> = view.iter().collect();
            for &entity in &members {
                let pose = self.poses.get(entity).expect("view member has a pose");
                authoritative.set_capability(entity, POSE_CAPABILITY, encode_pose(*pose));
            }
            for &(id, source, target) in &self.relations {
                if members.contains(&source) && members.contains(&target) {
                    authoritative.set_relation(id, source, target, vec![0]);
                }
            }

            // The previous tick's ack arrives before this tick is encoded.
            // Until then the encoder keeps diffing against the older baseline.
            if tick.0 > 1 {
                self.encoder.ack(client as u64, Tick(tick.0 - 1));
            }

            let bytes = self.encoder.encode(client as u64, &authoritative);
            let payload = deliver_packet(
                ConnectionId(client as u64),
                tick.0,
                tick.0.checked_sub(1),
                Channel::Reliable,
                bytes,
                &mut self.message_id,
                &mut self.assembler,
                &self.link.1,
                &self.link.0,
                &mut stats,
            );
            let delta = decode_delta(&payload).expect("harness delta decodes");
            stats.wire_changes += delta.left.len()
                + delta.entered.len()
                + delta.capabilities.len()
                + delta.relations.len();

            let client_state = &mut self.client_states[client];
            *client_state = delta.apply(client_state).expect("client baseline matches");
            assert_eq!(
                *client_state, authoritative,
                "client snapshot must reconstruct the authoritative view"
            );
            stats.applied_clients += 1;
        }
        stats
    }
}

/// Send bytes through the envelope/fragment/reassembly path and return the
/// receiver's payload. Fragments are sent in reverse order on purpose, and
/// missing ones are retried by index. Retry timing is this harness's policy,
/// not the boundary's.
const MAX_DELIVERY_ATTEMPTS: usize = 64;

fn deliver_packet(
    connection: ConnectionId,
    sequence: u64,
    ack: Option<u64>,
    channel: Channel,
    payload: Vec<u8>,
    message_id: &mut u64,
    assembler: &mut Assembler,
    sender: &LoopbackEndpoint,
    receiver: &LoopbackEndpoint,
    stats: &mut TickStats,
) -> Vec<u8> {
    let packet = Packet {
        connection,
        sequence,
        ack,
        channel,
        payload,
    };
    *message_id += 1;
    let message = MessageId(*message_id);
    let mut parts = fragment(&encode_packet(&packet), HARNESS_MTU).expect("packet fragments");
    for part in &mut parts {
        part.message = message;
    }

    let mut delivered = BTreeSet::new();
    let mut assembled = None;
    for attempt in 0..MAX_DELIVERY_ATTEMPTS {
        for part in parts.iter().rev() {
            if delivered.contains(&part.index) {
                continue;
            }
            let bytes = encode_fragment(part);
            stats.wire_bytes += bytes.len();
            stats.wire_packets += 1;
            sender.send(&bytes).expect("fragment sent");
        }
        while let Ok((from, bytes)) = receiver.recv() {
            let fragment = decode_fragment(&bytes).expect("fragment decodes");
            delivered.insert(fragment.index);
            if let Some(payload) = assembler.push(from, fragment).expect("fragments assemble") {
                assembled = Some(payload);
            }
        }
        if delivered.len() == parts.len() {
            break;
        }
        assert!(
            attempt + 1 < MAX_DELIVERY_ATTEMPTS,
            "link never delivered all fragments"
        );
    }
    let packet = decode_packet(&assembled.expect("all fragments arrived")).expect("packet decodes");
    packet.payload
}

#[cfg(test)]
mod tests {
    use super::*;
    use prim_net::{
        decode_clock_sample, decode_pose, encode_clock_sample, plan_correction, replay_state,
        StateHistory,
    };

    fn clock_sample(local_send: u64, offset: i128, round_trip: u64) -> ClockSample {
        assert_eq!(round_trip % 2, 0, "test helper uses even round trips");
        let half = round_trip as i128 / 2;
        let remote = local_send as i128 + offset + half;
        ClockSample {
            local_send: Tick(local_send),
            remote_receive: Tick(remote as u64),
            remote_send: Tick(remote as u64),
            local_receive: Tick(local_send + round_trip),
        }
    }

    #[test]
    fn quiet_world_sleeps_and_quits_generating_view_deltas() {
        let mut harness = Harness::new(120, 8, 0);
        let mut last = TickStats::default();
        for _ in 0..80 {
            last = harness.step();
        }
        assert_eq!(last.physics.bodies_sleeping, harness.body_count());
        assert_eq!(last.physics.bindings_solved, 0);
        assert_eq!(last.view_changes, 0);
        assert_eq!(last.wire_changes, 0, "a settled world must stop sending state");
        assert_eq!(last.applied_clients, 8);
        assert!(last.physics.bodies_integrated == 0);
    }

    #[test]
    fn interest_management_bounds_membership() {
        let mut harness = Harness::new(200, 12, 2);
        let mut last = TickStats::default();
        for _ in 0..40 {
            last = harness.step();
        }
        let worst_case = harness.body_count() * harness.client_count();
        assert!(last.memberships > 0);
        assert!(last.memberships < worst_case, "AOI did nothing: {} of {}", last.memberships, worst_case);
        assert!(last.physics.bodies_sleeping < harness.body_count(), "movers must stay awake");
        assert_eq!(last.applied_clients, 12);
        assert!(last.wire_changes > 0, "moving bodies must produce wire deltas");
        assert!(last.input_bytes > 0, "clients must send input each tick");
        assert!(
            harness.timeline.at(harness.streams[0], Tick(40)).is_some(),
            "received input must be recorded at its simulation tick"
        );
        assert_eq!(harness.client_states.len(), harness.client_count());
        for state in &harness.client_states {
            assert!(state.entities().count() > 0);
        }
    }

    #[test]
    fn received_input_replays_to_a_claimed_tick() {
        let mut harness = Harness::new(8, 1, 1);
        for _ in 0..12 {
            harness.step();
        }
        let stream = harness.streams[0];
        let turn = harness.turn.clone();
        let mut states = StateHistory::new();
        states.insert(Tick(1), 0u64);

        let replay = replay_state(
            &states,
            &harness.timeline,
            stream,
            Tick(12),
            12,
            |state, frame| match frame.get(&turn) {
                Some(InputValue::Scalar(value)) => state + (value * 100.0) as u64,
                _ => *state,
            },
        )
        .unwrap();
        assert_eq!(replay.from, Tick(1));
        assert_eq!(replay.to, Tick(12));
        assert_eq!(replay.len(), 11);
        assert!(
            *replay.state() > 0,
            "recorded input must reconstruct a changed state"
        );
    }

    #[test]
    fn correction_plan_uses_authoritative_pose_from_the_loop() {
        let mut harness = Harness::new(20, 2, 1);
        for _ in 0..20 {
            harness.step();
        }
        let entity = harness.client_states[0].entities().next().unwrap();
        let authoritative = *harness.poses.get(entity).unwrap();
        let predicted = Pose::new(authoritative.position + Vec3::X * 0.5, authoritative.frame);

        let plan = plan_correction(CorrectionPolicy::new(0.25, 2.0, 0.5).unwrap(), predicted, authoritative);
        assert_eq!(plan.kind, CorrectionKind::Smooth);
        assert!(plan.pose.position.x < predicted.position.x);
        assert!(plan.pose.position.x > authoritative.position.x);
    }

    #[test]
    fn shadow_pair_plans_correction_for_a_real_authoritative_pose() {
        let mut harness = Harness::new(20, 2, 1);
        for _ in 0..20 {
            harness.step();
        }
        let entity = harness.client_states[0].entities().next().unwrap();
        let authoritative = *harness.poses.get(entity).unwrap();
        let predicted = Pose::new(authoritative.position + Vec3::X * 0.5, authoritative.frame);

        let mut shadows = ShadowPair::new();
        shadows.record_pair(Tick(20), predicted, authoritative);
        assert_eq!(shadows.latest_common_tick(), Some(Tick(20)));

        let plan = shadows
            .pose_plan_at(Tick(20), CorrectionPolicy::new(0.25, 2.0, 0.5).unwrap())
            .unwrap();
        assert_eq!(plan.plan.kind, CorrectionKind::Smooth);
        assert!(plan.plan.pose.position.x < predicted.position.x);
        assert!(plan.plan.pose.position.x > authoritative.position.x);
        assert_eq!(shadows.predicted.at(Tick(20)), Some(&predicted));
    }

    #[test]
    fn fixed_step_world_replay_reproduces_authoritative_poses() {
        let mut source = Harness::new(40, 2, 2);
        for _ in 0..20 {
            source.step();
        }

        let ticks: Vec<Tick> = (1..=20).map(Tick).collect();
        let mut replay = WorldReplay::new(40, 2, 2);
        for &stream in &source.streams {
            for &tick in &ticks {
                if let Some(frame) = source.timeline.at(stream, tick) {
                    replay.record(stream, frame.clone()).unwrap();
                }
            }
        }
        for tick in ticks {
            replay.step(tick);
        }

        let authored: Vec<(Entity, Pose)> = source
            .entities
            .iter()
            .copied()
            .zip(source.bodies.iter().map(|body| body.motion.pose))
            .collect();
        assert_eq!(authored, replay.poses().collect::<Vec<_>>());
        assert!(
            authored.iter().any(|(_, pose)| pose.position.x != 0.0),
            "the replayed world must contain real motion"
        );
    }

    #[test]
    fn client_correction_loop_applies_a_received_authoritative_pose() {
        let mut harness = Harness::new(20, 2, 1);
        for _ in 0..20 {
            harness.step();
        }
        let tick = Tick(20);
        let entity = harness.client_states[0].entities().next().unwrap();
        let bytes = harness.client_states[0]
            .capability(entity, POSE_CAPABILITY)
            .expect("client received a pose capability");
        let authoritative = decode_pose(bytes).expect("pose decodes from client state");
        let authority_before = *harness.poses.get(entity).expect("authority has a pose");
        let predicted = Pose::new(authoritative.position + Vec3::X * 0.5, authoritative.frame);

        let mut client = ClientCorrectionLoop::new(CorrectionPolicy::new(0.25, 2.0, 0.5).unwrap());
        client.predict(tick, entity, predicted);
        client.observe_authoritative(tick, entity, authoritative);

        let applied = client.reconcile(tick);
        assert_eq!(applied.len(), 1);
        let (applied_entity, plan) = applied[0];
        assert_eq!(applied_entity, entity);
        assert_eq!(plan.kind, CorrectionKind::Smooth);
        assert_eq!(client.local_pose(entity), Some(plan.pose));
        assert!(plan.pose.position.x < predicted.position.x);
        assert!(plan.pose.position.x > authoritative.position.x);
        assert_eq!(harness.poses.get(entity), Some(&authority_before));
        assert_eq!(client.applied().len(), 1);
    }

    #[test]
    fn repeated_client_reconciliation_converges_without_authority_mutation() {
        let entity = EntityAllocator::new().spawn();
        let authoritative = Pose::new(Vec3::X, Frame::IDENTITY);
        let mut client = ClientCorrectionLoop::new(CorrectionPolicy::new(0.25, 2.0, 0.5).unwrap());
        let mut initial = None;

        for step in 1..=3 {
            let tick = Tick(step);
            let local = client.local_pose(entity).unwrap_or(Pose::IDENTITY);
            if initial.is_none() {
                initial = Some(local);
            }
            client.predict(tick, entity, local);
            client.observe_authoritative(tick, entity, authoritative);
            let applied = client.reconcile(tick);
            if step < 3 {
                assert_eq!(applied.len(), 1, "steps {step} should still correct");
            } else {
                assert!(applied.is_empty(), "small error should fall under the threshold");
            }
        }

        let local = client.local_pose(entity).unwrap();
        assert!(local.position.x > initial.unwrap().position.x);
        assert!((local.position.x - 0.75).abs() < 1e-5);
        assert_eq!(client.applied().len(), 2);
        assert_eq!(authoritative, Pose::new(Vec3::X, Frame::IDENTITY));
    }

    #[test]
    fn clock_window_estimates_against_the_harness_clock() {
        let mut harness = Harness::new(6, 1, 0);
        for _ in 0..12 {
            harness.step();
        }
        let local_send = Tick(harness.tick);
        let remote_ahead = 5i128;
        let round_trip = 4i128;
        let remote_stamp = Tick((local_send.0 as i128 + remote_ahead + round_trip / 2) as u64);
        let sample = ClockSample {
            local_send,
            remote_receive: remote_stamp,
            remote_send: remote_stamp,
            local_receive: Tick((local_send.0 as i128 + round_trip) as u64),
        };

        let mut stats = TickStats::default();
        let payload = deliver_packet(
            ConnectionId(999),
            harness.tick,
            None,
            Channel::Unreliable,
            encode_clock_sample(&sample),
            &mut harness.message_id,
            &mut harness.assembler,
            &harness.link.0,
            &harness.link.1,
            &mut stats,
        );
        let decoded = decode_clock_sample(&payload).unwrap();

        let mut window = ClockWindow::new(4).unwrap();
        window.push(decoded).unwrap();
        let estimate = window.estimate().unwrap();
        assert_eq!(estimate.offset_ticks, remote_ahead);
        assert_eq!(estimate.round_trip_ticks, 4);
        assert_eq!(
            estimate.to_remote(local_send),
            Tick((local_send.0 as i128 + remote_ahead) as u64)
        );
        assert_eq!(
            estimate.to_local(estimate.to_remote(local_send)),
            local_send
        );
    }

    #[test]
    fn client_clock_controller_accepts_samples_from_the_link() {
        let mut harness = Harness::new(6, 1, 0);
        let mut controller = ClientClockController::new(4, 1, 8, 2).unwrap();
        let mut stats = TickStats::default();

        for (index, local_send) in [100, 120].into_iter().enumerate() {
            let sample = clock_sample(local_send, 5, 4);
            let payload = deliver_packet(
                ConnectionId(900 + index as u64),
                index as u64 + 1,
                None,
                Channel::Unreliable,
                encode_clock_sample(&sample),
                &mut harness.message_id,
                &mut harness.assembler,
                &harness.link.0,
                &harness.link.1,
                &mut stats,
            );
            let decoded = decode_clock_sample(&payload).unwrap();
            let estimate = controller.observe(decoded).unwrap();
            assert_eq!(estimate.is_some(), index == 1, "requires two samples");
        }

        let estimate = controller.accepted().unwrap();
        assert_eq!(estimate.offset_ticks, 5);
        assert_eq!(estimate.jitter_ticks, 0);
        let remote = controller.to_remote(Tick(130)).unwrap();
        assert_eq!(remote, Tick(135));
        assert_eq!(controller.to_local(remote), Some(Tick(130)));
    }

    #[test]
    fn client_clock_controller_rejects_unstable_samples() {
        let mut controller = ClientClockController::new(4, 1, 8, 2).unwrap();
        assert_eq!(controller.observe(clock_sample(100, 5, 4)), Ok(None));
        assert_eq!(controller.observe(clock_sample(120, 9, 4)), Ok(None));
        assert_eq!(controller.accepted(), None);
        assert_eq!(controller.to_local(Tick(135)), None);

        let mut slow_link = ClientClockController::new(4, 4, 8, 2).unwrap();
        assert_eq!(slow_link.observe(clock_sample(100, 5, 16)), Ok(None));
        assert_eq!(slow_link.observe(clock_sample(120, 5, 16)), Ok(None));
        assert_eq!(slow_link.accepted(), None);
    }

    #[test]
    fn lossy_link_still_reconstructs_every_client_view() {
        let conditions = NetworkConditions {
            drop: 0.2,
            duplicate: 0.1,
            reorder: 4,
            seed: 9,
        };
        let mut harness = Harness::new_with_conditions(40, 4, 1, conditions);
        let mut last = TickStats::default();
        for _ in 0..20 {
            last = harness.step();
        }
        assert_eq!(last.applied_clients, 4);
        assert!(harness.link.0.dropped_count() > 0, "loss must actually happen");
        assert!(harness.link.0.reorder_count() > 0, "reordering must happen");
        assert!(last.wire_packets > 0);
        assert!(harness.timeline.at(harness.streams[0], Tick(20)).is_some());
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let bodies = args.get(1).and_then(|value| value.parse().ok()).unwrap_or(200);
    let clients = args.get(2).and_then(|value| value.parse().ok()).unwrap_or(12);
    let movers = args.get(3).and_then(|value| value.parse().ok()).unwrap_or(2);
    let ticks = args.get(4).and_then(|value| value.parse().ok()).unwrap_or(240);
    let profile = args.get(5).map(String::as_str).unwrap_or("clean");
    let conditions = match profile {
        "lossy" => NetworkConditions {
            drop: 0.15,
            duplicate: 0.1,
            reorder: 4,
            seed: 7,
        },
        _ => NetworkConditions::default(),
    };

    println!("bodies={bodies} clients={clients} movers={movers} ticks={ticks} profile={profile}");
    let mut harness = Harness::new_with_conditions(bodies, clients, movers, conditions);
    let started = Instant::now();
    let mut last;
    for tick in 1..=ticks {
        last = harness.step();
        if tick % 60 == 0 || tick == ticks {
            println!(
                "tick {tick}: sleeping={}/{} integrated={} bindings_solved={} contacts={} memberships={} view_changes={} wire_changes={} wire_bytes={} packets={} input_bytes={} elapsed={:?}",
                last.physics.bodies_sleeping,
                harness.body_count(),
                last.physics.bodies_integrated,
                last.physics.bindings_solved,
                last.physics.contacts,
                last.memberships,
                last.view_changes,
                last.wire_changes,
                last.wire_bytes,
                last.wire_packets,
                last.input_bytes,
                started.elapsed(),
            );
        }
    }
}

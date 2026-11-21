//! Script host primitives. Language adapters read the same entity-facing API
//! and append generic world commands; the engine applies those commands at a
//! safe simulation boundary.

use prim_core::{Entity, Tick};
use prim_math::{Pose, Vec3};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, PartialEq)]
pub enum ScriptValue {
    Null,
    Bool(bool),
    Number(f64),
    Text(String),
    Vector3(Vec3),
    Pose(Pose),
    Entity(Entity),
}

#[derive(Clone, Debug, PartialEq)]
pub enum ScriptEventKind {
    Action { name: String, value: f32, pressed: bool },
    Contact { other: Entity, point: Vec3, normal: Vec3, impulse: f32 },
    Timer { name: String },
    Named { name: String, values: BTreeMap<String, ScriptValue> },
}

#[derive(Clone, Debug, PartialEq)]
pub struct ScriptEvent {
    pub tick: Tick,
    pub target: Entity,
    pub kind: ScriptEventKind,
}

impl ScriptEvent {
    pub fn route(&self) -> String {
        match &self.kind {
            ScriptEventKind::Action { name, .. } => format!("action:{name}"),
            ScriptEventKind::Contact { .. } => "contact".into(),
            ScriptEventKind::Timer { name } => format!("timer:{name}"),
            ScriptEventKind::Named { name, .. } => name.clone(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ScriptInstanceId(pub u64);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScriptInstance {
    pub id: ScriptInstanceId,
    pub owner: Entity,
    pub asset_id: String,
    pub language: String,
    pub source: String,
    pub routes: BTreeSet<String>,
    pub enabled: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SpawnToken(pub u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ScriptTarget {
    Entity(Entity),
    Spawn(SpawnToken),
}

#[derive(Clone, Debug, PartialEq)]
pub enum WorldCommand {
    Spawn { token: SpawnToken, recipe: String, parent: Option<Entity> },
    Despawn { entity: Entity },
    SetPose { target: ScriptTarget, pose: Pose },
    SetValue { target: ScriptTarget, path: String, value: ScriptValue },
    ApplyForce { target: ScriptTarget, force: Vec3 },
    ApplyImpulse { target: ScriptTarget, impulse: Vec3 },
    Relate {
        source: ScriptTarget,
        target: ScriptTarget,
        kind: String,
        source_anchor: Option<String>,
        target_anchor: Option<String>,
    },
    RemoveRelations { entity: Entity, kind: Option<String> },
    Emit { target: ScriptTarget, name: String, values: BTreeMap<String, ScriptValue> },
}

/// Read-only view implemented by the game host. A language binding can expose
/// stable paths while the host maps them to typed components.
pub trait ScriptWorldView {
    fn read(&self, entity: Entity, path: &str) -> Option<ScriptValue>;
    fn exists(&self, entity: Entity) -> bool;
    fn query(&self, required_capabilities: &[&str]) -> Vec<Entity>;
}

/// Implemented by a language adapter such as Lua or a future Luau runtime.
/// The adapter receives only a script instance, event, and queued-command API.
pub trait ScriptRuntime {
    fn invoke(
        &mut self,
        instance: &ScriptInstance,
        event: &ScriptEvent,
        api: &mut ScriptApi<'_>,
    ) -> Result<(), String>;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScriptFailure {
    pub instance: ScriptInstanceId,
    pub message: String,
}

/// Routes timestamped events to enabled instances that share both the target
/// entity and an explicitly subscribed route.
pub struct ScriptDispatcher<R> {
    runtime: R,
    instances: BTreeMap<ScriptInstanceId, ScriptInstance>,
}

impl<R: ScriptRuntime> ScriptDispatcher<R> {
    pub fn new(runtime: R) -> Self {
        Self { runtime, instances: BTreeMap::new() }
    }

    pub fn insert(&mut self, instance: ScriptInstance) -> Option<ScriptInstance> {
        self.instances.insert(instance.id, instance)
    }

    pub fn remove(&mut self, id: ScriptInstanceId) -> Option<ScriptInstance> {
        self.instances.remove(&id)
    }

    pub fn remove_for(&mut self, owner: Entity) -> Vec<ScriptInstance> {
        let ids: Vec<_> = self.instances.values()
            .filter(|instance| instance.owner == owner)
            .map(|instance| instance.id)
            .collect();
        ids.into_iter().filter_map(|id| self.instances.remove(&id)).collect()
    }

    pub fn dispatch(
        &mut self,
        event: &ScriptEvent,
        view: &dyn ScriptWorldView,
        commands: &mut CommandBuffer,
    ) -> Vec<ScriptFailure> {
        let route = event.route();
        let runtime = &mut self.runtime;
        let mut failures = Vec::new();
        for instance in self.instances.values().filter(|instance| {
            instance.enabled && instance.owner == event.target && instance.routes.contains(&route)
        }) {
            let mut api = ScriptApi::new(event, view, commands);
            if let Err(message) = runtime.invoke(instance, event, &mut api) {
                failures.push(ScriptFailure { instance: instance.id, message });
            }
        }
        failures
    }

    pub fn instances(&self) -> impl Iterator<Item = &ScriptInstance> {
        self.instances.values()
    }
}

/// Per-event script API. Reads are immediate; writes and structural changes
/// are queued so systems never see a half-applied script mutation mid-step.
pub struct ScriptApi<'a> {
    event: &'a ScriptEvent,
    view: &'a dyn ScriptWorldView,
    commands: &'a mut CommandBuffer,
}

impl<'a> ScriptApi<'a> {
    pub fn new(event: &'a ScriptEvent, view: &'a dyn ScriptWorldView, commands: &'a mut CommandBuffer) -> Self {
        Self { event, view, commands }
    }

    pub fn event(&self) -> &ScriptEvent { self.event }

    pub fn read(&self, entity: Entity, path: &str) -> Option<ScriptValue> {
        self.view.read(entity, path)
    }

    pub fn exists(&self, entity: Entity) -> bool {
        self.view.exists(entity)
    }

    pub fn query(&self, required_capabilities: &[&str]) -> Vec<Entity> {
        self.view.query(required_capabilities)
    }

    pub fn spawn(&mut self, recipe: impl Into<String>, parent: Option<Entity>) -> SpawnToken {
        let token = SpawnToken(self.commands.commands.len() as u32);
        self.commands.push(WorldCommand::Spawn { token, recipe: recipe.into(), parent });
        token
    }

    pub fn despawn(&mut self, entity: Entity) {
        self.commands.push(WorldCommand::Despawn { entity });
    }

    pub fn set_pose(&mut self, target: ScriptTarget, pose: Pose) {
        self.commands.push(WorldCommand::SetPose { target, pose });
    }

    pub fn set_value(&mut self, target: ScriptTarget, path: impl Into<String>, value: ScriptValue) {
        self.commands.push(WorldCommand::SetValue { target, path: path.into(), value });
    }

    pub fn apply_force(&mut self, target: ScriptTarget, force: Vec3) {
        self.commands.push(WorldCommand::ApplyForce { target, force });
    }

    pub fn apply_impulse(&mut self, target: ScriptTarget, impulse: Vec3) {
        self.commands.push(WorldCommand::ApplyImpulse { target, impulse });
    }

    pub fn relate(
        &mut self,
        source: ScriptTarget,
        target: ScriptTarget,
        kind: impl Into<String>,
        source_anchor: Option<String>,
        target_anchor: Option<String>,
    ) {
        self.commands.push(WorldCommand::Relate {
            source, target, kind: kind.into(), source_anchor, target_anchor,
        });
    }

    pub fn remove_relations(&mut self, entity: Entity, kind: Option<String>) {
        self.commands.push(WorldCommand::RemoveRelations { entity, kind });
    }

    pub fn emit(&mut self, target: ScriptTarget, name: impl Into<String>, values: BTreeMap<String, ScriptValue>) {
        self.commands.push(WorldCommand::Emit { target, name: name.into(), values });
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct CommandBuffer {
    commands: Vec<WorldCommand>,
}

impl CommandBuffer {
    pub fn new() -> Self { Self::default() }

    pub fn push(&mut self, command: WorldCommand) {
        self.commands.push(command);
    }

    pub fn drain(&mut self) -> impl Iterator<Item = WorldCommand> + '_ {
        self.commands.drain(..)
    }

    pub fn as_slice(&self) -> &[WorldCommand] { &self.commands }

    pub fn is_empty(&self) -> bool { self.commands.is_empty() }

    pub fn len(&self) -> usize { self.commands.len() }
}

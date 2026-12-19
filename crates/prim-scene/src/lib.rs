//! Load a portable scene document into live engine stores.
//!
//! This is the boundary between *source data* and *runtime capability*. It
//! knows nothing about Roblox: the document it reads carries generic part and
//! relation records, with the original class kept only as provenance. The
//! output is ordinary `EntityAllocator`, `RelationStore`, `Body`, and
//! `AnchorSet` data — no scene-specific engine classes are created.
//!
//! The source/view split is deliberate. `LoadedScene.relations` is the live
//! source of truth for attachment; `constraint_bindings()` derives the flat
//! solver input from it, exactly as `Chunk` derives `MeshData`.

use prim_body::{Anchor, AnchorSet, Body, CollisionSettings, MassProperties};
use prim_chunk::{BoxChunk, Chunk, CylinderChunk, SphereChunk, WedgeChunk};
use prim_core::{Entity, EntityAllocator, RelationStore};
use prim_math::{Pose, Quat, Vec3};
use prim_physics::{AxisConstraint, AxisDrive, Constraint, ConstraintAxis, ConstraintBinding, DriveReaction};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::fmt;

const DEFAULT_PART_MASS: f32 = 1.0;

/// A general attachment kind, independent of any legacy class names.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum JointKind {
    /// Rigid attachment: all six axes locked.
    Weld,
    /// Driven attachment: one angular axis is steered toward a setpoint.
    Motor,
    /// A pending attachment with no target yet. Retained as data, not solved.
    Snap,
    /// A runtime-configured attachment with no authored local frames.
    Constraint,
}

/// The payload on a live relation. Everything the physics view needs is here;
/// nothing here names a legacy class.
#[derive(Clone, Debug, PartialEq)]
pub struct JointRelation {
    pub path: Vec<String>,
    /// Source class, retained as provenance for debugging and re-import.
    pub source_class: String,
    pub kind: JointKind,
    /// The authored frames in each endpoint's local space.
    pub source_anchor: Pose,
    pub target_anchor: Pose,
    pub constraint: Constraint,
    pub enabled: bool,
}

/// One loaded part, with its entity, solver index, and named anchors.
#[derive(Clone, Debug)]
pub struct LoadedPart {
    pub entity: Entity,
    pub path: Vec<String>,
    pub referent: String,
    pub name: String,
    pub body_index: usize,
    /// Authored immobility from the source place. Rigid welded assemblies
    /// inherit this through `propagate_rigid_anchors`.
    pub anchored: bool,
    /// Whether the part belongs to the simulated world. Non-world authored
    /// assets (for example StarterPack tools) keep their entity and anchors but
    /// are inert until a mechanism explicitly places them in the world.
    pub simulated: bool,
    /// Authored legacy surface types, retained so renderers can derive face
    /// patterns without returning to the source place.
    pub surfaces: [u8; 6],
    pub anchors: AnchorSet,
}

/// Borrowed view that lets animation drive loaded joints through the same
/// capability used for bare physics relations. The joint keeps its source
/// provenance, anchors, and enabled flag; only the drive target inside its
/// constraint is overwritten.
pub struct AnimatedRelations<'a>(pub &'a mut RelationStore<JointRelation>);

impl prim_property::DriveStore for AnimatedRelations<'_> {
    fn axis_drive_slot(
        &mut self,
        relation: prim_core::RelationId,
        axis: prim_physics::ConstraintAxis,
    ) -> Option<&mut Option<prim_physics::AxisDrive>> {
        Some(&mut self.0.get_mut(relation)?.data.constraint.drives[axis as usize])
    }
}

/// A joint that could not become a live relation, and why.
#[derive(Clone, Debug, PartialEq)]
pub enum SkipReason {
    Disabled,
    MissingEndpoint { referent: String },
    NoTarget,
    InvalidEndpointRef,
    InvalidBody(prim_body::BodyConfigError),
}

#[derive(Clone, Debug, PartialEq)]
pub struct SkippedJoint {
    pub path: Vec<String>,
    pub source_class: String,
    pub reason: SkipReason,
}

/// A texture layer bound to one face of a loaded part. This is not a Roblox
/// `Decal` class; it is ordinary render data resolved against a parent part.
#[derive(Clone, Debug, PartialEq)]
pub struct LoadedSurfaceLayer {
    pub parent_index: usize,
    /// Roblox `NormalId` face: Right, Top, Back, Left, Bottom, Front. The
    /// harness maps this to the renderer's box-face order.
    pub face: u8,
    pub texture_uri: String,
    pub opacity: f32,
    pub tiled: bool,
    pub studs_per_tile_u: f32,
    pub studs_per_tile_v: f32,
    pub offset_studs_u: f32,
    pub offset_studs_v: f32,
    pub z_index: i32,
    pub source_class: String,
}

/// The loaded scene as ordinary stores and component arrays.
pub struct LoadedScene {
    pub entities: EntityAllocator,
    pub parts: Vec<LoadedPart>,
    pub bodies: Vec<Body>,
    pub relations: RelationStore<JointRelation>,
    pub skipped_joints: Vec<SkippedJoint>,
    pub surface_layers: Vec<LoadedSurfaceLayer>,
    pub skipped_surface_layers: usize,
    /// Number of generic grip anchors installed on handle parts.
    pub attachment_count: usize,
    by_path: BTreeMap<Vec<String>, usize>,
    by_referent: BTreeMap<String, usize>,
}

impl LoadedScene {
    /// Index of the part at an instance path, if it exists.
    pub fn part_index(&self, path: &[String]) -> Option<usize> {
        self.by_path.get(path).copied()
    }

    /// Index of the part with a legacy referent, if it exists.
    pub fn part_index_by_referent(&self, referent: &str) -> Option<usize> {
        self.by_referent.get(referent).copied()
    }

    /// Entity at an instance path.
    pub fn entity_at(&self, path: &[String]) -> Option<Entity> {
        self.part_index(path).map(|index| self.parts[index].entity)
    }

    /// Derive the flat solver input from the live relation store.
    ///
    /// Regenerate this whenever relations change; the store is the source,
    /// this vector is a disposable view. Disabled relations never reach the
    /// solver, but remain in the store so they can be re-enabled.
    pub fn constraint_bindings(&self) -> Vec<ConstraintBinding> {
        constraint_bindings_from(&self.parts, &self.relations)
    }

    pub fn enabled_joint_count(&self) -> usize {
        self.relations.iter().filter(|relation| relation.data.enabled).count()
    }

    /// Make every member of a rigidly welded assembly immovable when any member
    /// is anchored. Classic places rely on this: baseplate bricks are often
    /// unanchored but welded into an assembly whose root is anchored. Without
    /// propagation they are hundreds of loose bodies fighting their own welds.
    pub fn propagate_rigid_anchors(&mut self) {
        let mut parent: Vec<usize> = (0..self.parts.len()).collect();
        let by_entity: HashMap<Entity, usize> = self
            .parts
            .iter()
            .enumerate()
            .map(|(index, part)| (part.entity, index))
            .collect();

        for relation in self.relations.iter() {
            if !relation.data.enabled {
                continue;
            }
            let constraint = &relation.data.constraint;
            let rigid = constraint.linear.iter().all(|rule| matches!(rule, AxisConstraint::Locked))
                && constraint.angular.iter().all(|rule| matches!(rule, AxisConstraint::Locked))
                && constraint.drives.iter().all(Option::is_none);
            if !rigid {
                continue;
            }
            let (Some(&a), Some(&b)) = (
                by_entity.get(&relation.source),
                by_entity.get(&relation.target),
            ) else {
                continue;
            };
            union_root(&mut parent, a, b);
        }

        let mut anchored_root = vec![false; parent.len()];
        for (index, part) in self.parts.iter().enumerate() {
            if part.simulated && part.anchored {
                anchored_root[find_root(&mut parent, index)] = true;
            }
        }
        for index in 0..self.parts.len() {
            if self.parts[index].simulated && anchored_root[find_root(&mut parent, index)] {
                self.parts[index].anchored = true;
                let body = &mut self.bodies[index];
                body.mass = MassProperties::ZERO_INVERSE;
                body.motion.linear_velocity = Vec3::ZERO;
                body.motion.angular_velocity = Vec3::ZERO;
                body.motion.force = Vec3::ZERO;
                body.motion.torque = Vec3::ZERO;
            }
        }
    }
}

fn find_root(parent: &mut [usize], mut index: usize) -> usize {
    while parent[index] != index {
        let next = parent[index];
        parent[index] = parent[next];
        index = parent[index];
    }
    index
}

fn union_root(parent: &mut [usize], first: usize, second: usize) {
    let first = find_root(parent, first);
    let second = find_root(parent, second);
    if first != second {
        parent[second.max(first)] = second.min(first);
    }
}

/// Derive solver input from a part list and relation store. The scene is the
/// source; this vector is a disposable view that must be rebuilt whenever
/// relations change (for example after animation writes a drive target).
pub fn constraint_bindings_from(
    parts: &[LoadedPart],
    relations: &RelationStore<JointRelation>,
) -> Vec<ConstraintBinding> {
    let by_entity: HashMap<Entity, usize> = parts
        .iter()
        .enumerate()
        .map(|(index, part)| (part.entity, index))
        .collect();
    relations
        .iter()
        .filter(|relation| relation.data.enabled)
        .filter_map(|relation| {
            Some(ConstraintBinding {
                body_a: *by_entity.get(&relation.source)?,
                body_b: *by_entity.get(&relation.target)?,
                constraint: relation.data.constraint,
            })
        })
        .collect()
}

// ---- Document schema -------------------------------------------------------
// These mirror the importer's emit structs. They are intentionally private:
// the document format is an interchange detail, not a public engine type.

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SceneAsset {
    format_version: u32,
    parts: Vec<ScenePart>,
    #[serde(default)]
    joints: Vec<SceneJoint>,
    #[serde(default)]
    surface_layers: Vec<SceneSurfaceLayer>,
    #[serde(default)]
    attachments: Vec<SceneAttachment>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SceneSurfaceLayer {
    parent_path: Vec<String>,
    #[serde(default)]
    parent_referent: String,
    face: u8,
    texture_uri: String,
    opacity: f32,
    #[serde(default)]
    tiled: bool,
    #[serde(default = "default_tile")]
    studs_per_tile_u: f32,
    #[serde(default = "default_tile")]
    studs_per_tile_v: f32,
    #[serde(default)]
    offset_studs_u: f32,
    #[serde(default)]
    offset_studs_v: f32,
    #[serde(default = "default_z_index")]
    z_index: i32,
    #[serde(default)]
    source_class: String,
}

fn default_tile() -> f32 { 2.0 }
fn default_z_index() -> i32 { 1 }

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SceneAttachment {
    parent_path: Vec<String>,
    #[serde(default)]
    parent_referent: String,
    label: String,
    position: [f32; 3],
    rotation: [f32; 4],
    source_class: String,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
enum SceneShape {
    Box { size: [f32; 3] },
    Sphere { radius: f32 },
    Wedge { size: [f32; 3] },
    Cylinder { radius: f32, height: f32, segments: u32 },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ScenePart {
    name: String,
    path: Vec<String>,
    #[serde(default)]
    referent: String,
    shape: SceneShape,
    position: [f32; 3],
    rotation: [f32; 4],
    #[serde(default = "default_part_friction")]
    friction: f32,
    #[serde(default)]
    anchored: bool,
    #[serde(default = "default_true")]
    can_collide: bool,
    #[serde(default = "default_true")]
    simulated: bool,
    #[serde(default = "default_surfaces")]
    surfaces: [u8; 6],
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SceneJoint {
    #[serde(rename = "name")]
    _name: String,
    path: Vec<String>,
    #[serde(default)]
    class: String,
    kind: JointKind,
    part0: Option<Vec<String>>,
    part1: Option<Vec<String>>,
    #[serde(default)]
    part0_referent: String,
    #[serde(default)]
    part1_referent: String,
    c0_position: [f32; 3],
    c0_rotation: [f32; 4],
    c1_position: [f32; 3],
    c1_rotation: [f32; 4],
    #[serde(default = "default_true")]
    enabled: bool,
    desired_angle: Option<f32>,
    max_velocity: Option<f32>,
}

fn default_true() -> bool { true }
fn default_part_friction() -> f32 { 0.3 }
fn default_surfaces() -> [u8; 6] { [0; 6] }

// ---- Errors ----------------------------------------------------------------

#[derive(Debug)]
pub enum SceneLoadError {
    Json(serde_json::Error),
    UnsupportedVersion(u32),
    InvalidPose,
}

impl fmt::Display for SceneLoadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Json(error) => write!(f, "invalid scene JSON: {error}"),
            Self::UnsupportedVersion(version) => {
                write!(f, "unsupported scene format version {version} (expected 2)")
            }
            Self::InvalidPose => write!(f, "scene contains a non-finite pose"),
        }
    }
}

impl std::error::Error for SceneLoadError {}

impl From<serde_json::Error> for SceneLoadError {
    fn from(error: serde_json::Error) -> Self { Self::Json(error) }
}

// ---- Loader ----------------------------------------------------------------

/// Load scene JSON into live stores. Version 2 is the first version carrying
/// the `joints` array; earlier documents are rejected rather than guessed at.
/// Referents are authoritative because old places can repeat instance paths.
/// Paths remain a fallback for documents that omit referents.
fn resolve_part_index(
    by_path: &BTreeMap<Vec<String>, usize>,
    by_referent: &BTreeMap<String, usize>,
    path: &[String],
    referent: &str,
) -> Option<usize> {
    if !referent.is_empty() {
        if let Some(index) = by_referent.get(referent) {
            return Some(*index);
        }
    }
    by_path.get(path).copied()
}

pub fn load_scene_json(bytes: &[u8]) -> Result<LoadedScene, SceneLoadError> {
    let asset: SceneAsset = serde_json::from_slice(bytes)?;
    if asset.format_version != 2 {
        return Err(SceneLoadError::UnsupportedVersion(asset.format_version));
    }

    let mut entities = EntityAllocator::new();
    let mut bodies = Vec::with_capacity(asset.parts.len());
    let mut parts = Vec::with_capacity(asset.parts.len());
    let mut by_path = BTreeMap::new();
    let mut by_referent = BTreeMap::new();

    for part in &asset.parts {
        let shape = shape_from_document(&part.shape);
        let pose = pose_from_document(part.position, part.rotation)?;
        // A degenerate source part should not abort the whole place. Keep the
        // entity and its anchors, but give it an inert fallback body.
        let mut body = if part.anchored || !part.simulated {
            Body::immovable(shape)
        } else {
            Body::with_mass(shape, DEFAULT_PART_MASS)
        }
        .unwrap_or_else(|_| {
            Body::immovable(Chunk::Box(BoxChunk::cube(0.01))).expect("fallback body is valid")
        });
        body.motion.pose = pose;
        body.collision = CollisionSettings {
            solve_contacts: part.can_collide && part.simulated,
            queryable: part.simulated,
            report_overlaps: false,
            friction: part.friction,
            group: 0,
        };
        let entity = entities.spawn();
        let index = bodies.len();
        bodies.push(body);
        parts.push(LoadedPart {
            entity,
            path: part.path.clone(),
            referent: part.referent.clone(),
            name: part.name.clone(),
            body_index: index,
            anchored: part.anchored,
            simulated: part.simulated,
            surfaces: part.surfaces,
            anchors: AnchorSet::new(),
        });
        // Paths can repeat in a Roblox place (two children named "Part" under
        // one parent). Keep the first as a fallback hint; referents are the
        // authoritative endpoint identity.
        by_path.entry(part.path.clone()).or_insert(index);
        if !part.referent.is_empty() {
            by_referent.insert(part.referent.clone(), index);
        }
    }

    let mut relations = RelationStore::new();
    let mut skipped_joints = Vec::new();

    for joint in &asset.joints {
        if !joint.enabled {
            skipped_joints.push(SkippedJoint {
                path: joint.path.clone(),
                source_class: joint.class.clone(),
                reason: SkipReason::Disabled,
            });
            continue;
        }

        let endpoint = |path: &Option<Vec<String>>, referent: &str| -> Option<usize> {
            if !referent.is_empty() {
                if let Some(index) = by_referent.get(referent) {
                    return Some(*index);
                }
            }
            path.as_ref().and_then(|path| by_path.get(path).copied())
        };
        let (Some(a), Some(b)) = (
            endpoint(&joint.part0, &joint.part0_referent),
            endpoint(&joint.part1, &joint.part1_referent),
        ) else {
            let missing = if joint.part1.is_none() || (!joint.part1_referent.is_empty() && by_referent.get(&joint.part1_referent).is_none()) {
                joint.part1_referent_for_error()
            } else {
                joint.part0_referent_for_error()
            };
            skipped_joints.push(SkippedJoint {
                path: joint.path.clone(),
                source_class: joint.class.clone(),
                reason: SkipReason::MissingEndpoint { referent: missing },
            });
            continue;
        };

        // `WeldConstraint` has no authored C0/C1; its frames are implicit in
        // the parts' current poses. Derive them so loading preserves the place
        // instead of snapping both endpoints to the origin.
        let (source_anchor, target_anchor) = if joint.kind == JointKind::Constraint {
            (
                Pose::IDENTITY,
                bodies[b].motion.pose.inverse().compose(bodies[a].motion.pose),
            )
        } else {
            (
                pose_from_document(joint.c0_position, joint.c0_rotation)?,
                pose_from_document(joint.c1_position, joint.c1_rotation)?,
            )
        };
        let constraint = constraint_for(joint, source_anchor, target_anchor);

        // Register the authored frames as named anchors on both endpoints.
        // This is what lets gameplay reuse a joint frame as a grip or wear
        // point without inventing a new class.
        let source_anchor_id = anchor_id(joint, "c0");
        let target_anchor_id = anchor_id(joint, "c1");
        parts[a].anchors.insert(
            Anchor::new(source_anchor_id, source_anchor).with_label("joint"),
        );
        parts[b].anchors.insert(
            Anchor::new(target_anchor_id, target_anchor).with_label("joint"),
        );

        relations.insert(
            parts[a].entity,
            parts[b].entity,
            JointRelation {
                path: joint.path.clone(),
                source_class: joint.class.clone(),
                kind: joint.kind,
                source_anchor,
                target_anchor,
                constraint,
                enabled: joint.enabled,
            },
        );
    }

    // Tool grips are just named local frames on a part. Installing them as
    // anchors keeps attachment capability in the shared ontology instead of
    // creating a tool-only runtime type.
    let mut attachment_count = 0;
    for attachment in &asset.attachments {
        let Some(parent_index) = resolve_part_index(
            &by_path,
            &by_referent,
            &attachment.parent_path,
            &attachment.parent_referent,
        ) else {
            continue;
        };
        let pose = pose_from_document(attachment.position, attachment.rotation)?;
        let id = format!(
            "attachment:{}:{}:{}",
            attachment.source_class,
            attachment.parent_path.join("/"),
            attachment.label,
        );
        parts[parent_index].anchors.insert(
            Anchor::new(id, pose).with_label(attachment.label.clone()),
        );
        attachment_count += 1;
    }

    let mut surface_layers = Vec::new();
    let mut skipped_surface_layers = 0;
    for layer in &asset.surface_layers {
        if layer.texture_uri.trim().is_empty() {
            skipped_surface_layers += 1;
            continue;
        }
        let Some(parent_index) = resolve_part_index(
            &by_path,
            &by_referent,
            &layer.parent_path,
            &layer.parent_referent,
        ) else {
            skipped_surface_layers += 1;
            continue;
        };
        surface_layers.push(LoadedSurfaceLayer {
            parent_index,
            face: layer.face,
            texture_uri: layer.texture_uri.clone(),
            opacity: layer.opacity,
            tiled: layer.tiled,
            studs_per_tile_u: layer.studs_per_tile_u.abs().max(0.01),
            studs_per_tile_v: layer.studs_per_tile_v.abs().max(0.01),
            offset_studs_u: layer.offset_studs_u,
            offset_studs_v: layer.offset_studs_v,
            z_index: layer.z_index,
            source_class: layer.source_class.clone(),
        });
    }

    Ok(LoadedScene {
        entities,
        parts,
        bodies,
        relations,
        skipped_joints,
        surface_layers,
        skipped_surface_layers,
        attachment_count,
        by_path,
        by_referent,
    })
}

impl SceneJoint {
    fn part0_referent_for_error(&self) -> String {
        if !self.part0_referent.is_empty() {
            self.part0_referent.clone()
        } else {
            self.part0.as_ref().map(|path| path.join("/")).unwrap_or_default()
        }
    }

    fn part1_referent_for_error(&self) -> String {
        if !self.part1_referent.is_empty() {
            self.part1_referent.clone()
        } else {
            self.part1.as_ref().map(|path| path.join("/")).unwrap_or_default()
        }
    }
}

fn anchor_id(joint: &SceneJoint, suffix: &str) -> String {
    format!("joint:{}:{}", joint.path.join("/"), suffix)
}

fn shape_from_document(shape: &SceneShape) -> Chunk {
    match shape {
        SceneShape::Box { size } => Chunk::Box(BoxChunk::new(Vec3::from(*size))),
        SceneShape::Sphere { radius } => Chunk::Sphere(SphereChunk::new(*radius, 16, 12)),
        SceneShape::Wedge { size } => Chunk::Wedge(WedgeChunk::new(Vec3::from(*size))),
        SceneShape::Cylinder { radius, height, segments } => {
            Chunk::Cylinder(CylinderChunk::new(*radius, *height, *segments))
        }
    }
}

fn pose_from_document(position: [f32; 3], rotation: [f32; 4]) -> Result<Pose, SceneLoadError> {
    let position = Vec3::from(position);
    let rotation = Quat::from_array(rotation);
    if position.to_array().iter().any(|value| !value.is_finite())
        || rotation.to_array().iter().any(|value| !value.is_finite())
    {
        return Err(SceneLoadError::InvalidPose);
    }
    let rotation = if rotation.length_squared() > 0.0 {
        rotation.normalize()
    } else {
        Quat::IDENTITY
    };
    Ok(Pose::from_quat(position, rotation))
}

/// Map a general joint kind to a six-axis constraint.
///
/// Welds and snaps lock everything (the legacy `SnapJoint` derives from
/// `RigidJoint`). Motors lock everything except the local Z rotation, which is
/// driven toward `desiredAngle` — the axis the legacy source used for scripted
/// joint animation. `Constraint` records use anchors derived from current
/// poses and are also rigid.
fn constraint_for(joint: &SceneJoint, source: Pose, target: Pose) -> Constraint {
    let mut constraint = match joint.kind {
        JointKind::Weld | JointKind::Snap | JointKind::Constraint => Constraint::fixed(source, target),
        JointKind::Motor => Constraint::fixed(source, target)
            .with_axis(ConstraintAxis::AngularZ, AxisConstraint::Free),
    };
    if joint.kind == JointKind::Motor {
        if let Some(angle) = joint.desired_angle {
            let max_velocity = joint.max_velocity.unwrap_or(1.0).abs().max(0.01);
            let stiffness = 100.0_f32;
            // A source Motor6D sets the child's local frame; it does not apply a
            // counter-torque to the parent. Keeping the parent kinematic avoids
            // a walk cycle twisting its own torso while the child still solves
            // contacts like any other body.
            constraint = constraint.with_drive(
                ConstraintAxis::AngularZ,
                AxisDrive {
                    target: angle,
                    stiffness,
                    damping: stiffness / max_velocity,
                    max_force: f32::MAX,
                    max_speed: 20.0,
                    reaction: DriveReaction::SourceKinematic,
                },
            );
        }
    }
    constraint
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scene_json() -> Vec<u8> {
        br#"{
            "formatVersion": 2,
            "lighting": {
                "ambient": [0.5,0.5,0.5], "outdoorAmbient": [0.5,0.5,0.5],
                "sunColor": [0.6,0.5,0.4], "brightness": 1.0, "clockTime": 14.0,
                "fogColor": [0.7,0.7,0.7], "fogStart": 0.0, "fogEnd": 100000.0
            },
            "parts": [
                {"name":"Torso","path":["Rig","Torso"],"referent":"RBXTORSO",
                 "shape":{"kind":"box","size":[2,2,1]},"position":[0,2,0],
                 "rotation":[0,0,0,1],"colorRgb":[128,128,128],"transparency":0,
                 "anchored":true,"canCollide":true,"isSpawn":false},
                {"name":"Arm","path":["Rig","Arm"],"referent":"RBXARM",
                 "shape":{"kind":"box","size":[1,2,1]},"position":[1,2,0],
                 "rotation":[0,0,0,1],"colorRgb":[200,100,50],"transparency":0,
                 "anchored":false,"canCollide":true,"isSpawn":false},
                {"name":"Head","path":["Rig","Head"],"referent":"RBXHEAD",
                 "shape":{"kind":"sphere","radius":0.5},"position":[0,4,0],
                 "rotation":[0,0,0,1],"colorRgb":[255,200,150],"transparency":0,
                 "anchored":false,"canCollide":true,"isSpawn":false}
            ],
            "joints": [
                {"name":"TorsoArmWeld","path":["Rig","TorsoArmWeld"],"class":"Weld","kind":"weld",
                 "part0":["Rig","Torso"],"part1":["Rig","Arm"],
                 "c0Position":[0,1,0],"c0Rotation":[0,0,0,1],
                 "c1Position":[0,-1,0],"c1Rotation":[0,0,0,1],
                 "enabled":true,"desiredAngle":null,"maxVelocity":null},
                {"name":"NeckMotor","path":["Rig","NeckMotor"],"class":"Motor6D","kind":"motor",
                 "part0":["Rig","Torso"],"part1":["Rig","Head"],
                 "c0Position":[0,2,0],"c0Rotation":[0,0,0,1],
                 "c1Position":[0,-0.5,0],"c1Rotation":[0,0,0,1],
                 "enabled":true,"desiredAngle":0.25,"maxVelocity":2.0},
                {"name":"DeadWeld","path":["Rig","DeadWeld"],"class":"Weld","kind":"weld",
                 "part0":["Rig","Torso"],"part1":["Rig","Arm"],
                 "c0Position":[0,0,0],"c0Rotation":[0,0,0,1],
                 "c1Position":[0,0,0],"c1Rotation":[0,0,0,1],
                 "enabled":false,"desiredAngle":null,"maxVelocity":null},
                {"name":"LooseSnap","path":["Rig","LooseSnap"],"class":"Snap","kind":"snap",
                 "part0":["Rig","Torso"],"part1":null,
                 "c0Position":[0,0,0],"c0Rotation":[0,0,0,1],
                 "c1Position":[0,0,0],"c1Rotation":[0,0,0,1],
                 "enabled":true,"desiredAngle":null,"maxVelocity":null}
            ],
            "scripts":[],"tools":[],"decals":[],"meshes":[],"skies":[]
        }"#.to_vec()
    }

    #[test]
    fn loads_parts_relations_and_derived_bindings() {
        let scene = load_scene_json(&scene_json()).expect("scene should load");
        assert_eq!(scene.parts.len(), 3);
        assert_eq!(scene.bodies.len(), 3);
        assert_eq!(scene.relations.len(), 2);
        assert_eq!(scene.enabled_joint_count(), 2);
        assert_eq!(scene.skipped_joints.len(), 2); // disabled weld + snap with no target
        assert!(scene.skipped_joints.iter().any(|skip| skip.reason == SkipReason::Disabled));
        assert!(scene.skipped_joints.iter().any(|skip| matches!(skip.reason, SkipReason::MissingEndpoint { .. })));
        assert_eq!(scene.constraint_bindings().len(), 2);

        let torso = scene.part_index(&["Rig".into(), "Torso".into()]).unwrap();
        assert!(scene.bodies[torso].mass.inverse_mass == 0.0); // anchored
        let arm = scene.part_index(&["Rig".into(), "Arm".into()]).unwrap();
        assert!(scene.bodies[arm].mass.inverse_mass > 0.0);
        assert_eq!(scene.part_index_by_referent("RBXHEAD"), Some(2));
    }

    #[test]
    fn authored_friction_reaches_the_live_body() {
        let bytes = br#"{
            "formatVersion": 2,
            "parts": [
                {"name":"Ice","path":["Workspace","Ice"],"shape":{"kind":"box","size":[4,1,4]},
                 "position":[0,0,0],"rotation":[0,0,0,1],"friction":0.02},
                {"name":"Default","path":["Workspace","Default"],"shape":{"kind":"box","size":[1,1,1]},
                 "position":[2,0,0],"rotation":[0,0,0,1]}
            ]
        }"#;
        let scene = load_scene_json(bytes).expect("scene should load");
        assert!((scene.bodies[0].collision.friction - 0.02).abs() < 1.0e-6);
        assert!((scene.bodies[1].collision.friction - 0.3).abs() < 1.0e-6);
    }

    #[test]
    fn rigid_welded_parts_inherit_anchoring() {
        let mut scene = load_scene_json(&scene_json()).expect("scene should load");
        let arm = scene.part_index(&["Rig".into(), "Arm".into()]).unwrap();
        let head = scene.part_index(&["Rig".into(), "Head".into()]).unwrap();
        assert!(scene.bodies[arm].mass.inverse_mass > 0.0);
        assert!(scene.bodies[head].mass.inverse_mass > 0.0);

        scene.propagate_rigid_anchors();

        assert_eq!(scene.bodies[arm].mass.inverse_mass, 0.0);
        assert_eq!(scene.bodies[arm].mass.inverse_inertia, Vec3::ZERO);
        // A motor is not a rigid weld, so it must stay independently movable.
        assert!(scene.bodies[head].mass.inverse_mass > 0.0);
    }

    #[test]
    fn weld_locks_all_axes_and_motor_drives_local_z() {
        let scene = load_scene_json(&scene_json()).expect("scene should load");
        let weld = scene.relations.iter()
            .find(|relation| relation.data.path.last().map(String::as_str) == Some("TorsoArmWeld"))
            .unwrap();
        assert_eq!(weld.data.kind, JointKind::Weld);
        assert_eq!(weld.data.constraint.axis(ConstraintAxis::AngularZ), AxisConstraint::Locked);

        let motor = scene.relations.iter()
            .find(|relation| relation.data.path.last().map(String::as_str) == Some("NeckMotor"))
            .unwrap();
        assert_eq!(motor.data.kind, JointKind::Motor);
        assert_eq!(motor.data.constraint.axis(ConstraintAxis::AngularX), AxisConstraint::Locked);
        assert_eq!(motor.data.constraint.axis(ConstraintAxis::AngularZ), AxisConstraint::Free);
        let drive = motor.data.constraint.drives[ConstraintAxis::AngularZ as usize].unwrap();
        assert_eq!(drive.target, 0.25);
        assert!(drive.damping > 0.0);
    }

    #[test]
    fn joint_frames_become_named_anchors() {
        let scene = load_scene_json(&scene_json()).expect("scene should load");
        let arm = &scene.parts[scene.part_index(&["Rig".into(), "Arm".into()]).unwrap()];
        assert_eq!(arm.anchors.len(), 1);
        assert!(arm.anchors.iter().any(|anchor| anchor.has_label("joint")));
    }

    #[test]
    fn tool_grips_become_named_anchors_on_handle_parts() {
        let mut document: serde_json::Value =
            serde_json::from_slice(&scene_json()).expect("fixture should parse");
        document["attachments"] = serde_json::json!([
            {
                "parentPath": ["Rig", "Arm"],
                "parentReferent": "RBXARM",
                "label": "grip.hand",
                "position": [0.5, 0.0, 0.0],
                "rotation": [0.0, 0.0, 0.0, 1.0],
                "sourceClass": "Tool"
            }
        ]);
        let bytes = serde_json::to_vec(&document).unwrap();
        let scene = load_scene_json(&bytes).expect("scene should load");
        assert_eq!(scene.attachment_count, 1);
        let arm = &scene.parts[scene.part_index_by_referent("RBXARM").unwrap()];
        let grip = arm.anchors.iter().find(|anchor| anchor.has_label("grip.hand")).unwrap();
        assert!((grip.pose.position.x - 0.5).abs() < 1e-5);
    }

    #[test]
    fn snap_is_rigid_and_constraint_derives_anchors_from_poses() {
        let bytes = br#"{
            "formatVersion": 2,
            "lighting": {
                "ambient": [0.5,0.5,0.5], "outdoorAmbient": [0.5,0.5,0.5],
                "sunColor": [0.6,0.5,0.4], "brightness": 1.0, "clockTime": 14.0,
                "fogColor": [0.7,0.7,0.7], "fogStart": 0.0, "fogEnd": 100000.0
            },
            "parts": [
                {"name":"Torso","path":["Rig","Torso"],"referent":"RBXTORSO",
                 "shape":{"kind":"box","size":[2,2,1]},"position":[0,2,0],
                 "rotation":[0,0,0,1],"colorRgb":[128,128,128],"transparency":0,
                 "anchored":true,"canCollide":true,"isSpawn":false},
                {"name":"Arm","path":["Rig","Arm"],"referent":"RBXARM",
                 "shape":{"kind":"box","size":[1,2,1]},"position":[1,2,0],
                 "rotation":[0,0,0,1],"colorRgb":[200,100,50],"transparency":0,
                 "anchored":false,"canCollide":true,"isSpawn":false},
                {"name":"Head","path":["Rig","Head"],"referent":"RBXHEAD",
                 "shape":{"kind":"sphere","radius":0.5},"position":[0,4,0],
                 "rotation":[0,0,0,1],"colorRgb":[255,200,150],"transparency":0,
                 "anchored":false,"canCollide":true,"isSpawn":false}
            ],
            "joints": [
                {"name":"ArmSnap","path":["Rig","ArmSnap"],"class":"Snap","kind":"snap",
                 "part0":["Rig","Torso"],"part1":["Rig","Arm"],
                 "part0Referent":"RBXTORSO","part1Referent":"RBXARM",
                 "c0Position":[0,1,0],"c0Rotation":[0,0,0,1],
                 "c1Position":[0,-1,0],"c1Rotation":[0,0,0,1],
                 "enabled":true,"desiredAngle":null,"maxVelocity":null},
                {"name":"HatWeld","path":["Rig","HatWeld"],"class":"WeldConstraint","kind":"constraint",
                 "part0":["Rig","Torso"],"part1":["Rig","Head"],
                 "part0Referent":"RBXTORSO","part1Referent":"RBXHEAD",
                 "c0Position":[0,0,0],"c0Rotation":[0,0,0,1],
                 "c1Position":[0,0,0],"c1Rotation":[0,0,0,1],
                 "enabled":true,"desiredAngle":null,"maxVelocity":null}
            ],
            "scripts":[],"tools":[],"decals":[],"meshes":[],"skies":[]
        }"#;
        let scene = load_scene_json(bytes).expect("scene should load");

        let snap = scene.relations.iter()
            .find(|relation| relation.data.path.last().map(String::as_str) == Some("ArmSnap"))
            .unwrap();
        assert_eq!(snap.data.constraint.axis(ConstraintAxis::AngularX), AxisConstraint::Locked);

        let constraint = scene.relations.iter()
            .find(|relation| relation.data.path.last().map(String::as_str) == Some("HatWeld"))
            .unwrap();
        assert_eq!(constraint.data.constraint.axis(ConstraintAxis::LinearZ), AxisConstraint::Locked);
        // Torso is at (0,2,0), Head at (0,4,0). The derived target anchor must
        // be (0,-2,0) so both endpoint world frames coincide at the torso.
        assert!((constraint.data.target_anchor.position.y + 2.0).abs() < 1e-5,
            "unexpected derived anchor: {:?}", constraint.data.target_anchor.position);
    }

    #[test]
    fn unsupported_version_is_rejected() {
        let mut bytes = scene_json();
        let text = String::from_utf8(bytes.clone()).unwrap().replace("\"formatVersion\": 2", "\"formatVersion\": 1");
        bytes = text.into_bytes();
        assert!(matches!(load_scene_json(&bytes), Err(SceneLoadError::UnsupportedVersion(1))));
    }

    #[test]
    fn importer_output_round_trips_through_the_loader() {
        use prim_legacy_import::import_roblox_xml;
        const FIXTURE: &str = r#"
<roblox>
  <Item class="Model" referent="RBXMODEL">
    <Properties><string name="Name">Rig</string></Properties>
    <Item class="Weld" referent="RBXWELD">
      <Properties>
        <string name="Name">TorsoArmWeld</string>
        <CoordinateFrame name="C0"><X>0</X><Y>1</Y><Z>0</Z>
          <R00>1</R00><R01>0</R01><R02>0</R02><R10>0</R10><R11>1</R11><R12>0</R12><R20>0</R20><R21>0</R21><R22>1</R22></CoordinateFrame>
        <CoordinateFrame name="C1"><X>0</X><Y>-1</Y><Z>0</Z>
          <R00>1</R00><R01>0</R01><R02>0</R02><R10>0</R10><R11>1</R11><R12>0</R12><R20>0</R20><R21>0</R21><R22>1</R22></CoordinateFrame>
        <bool name="Enabled">true</bool>
        <Ref name="Part0">RBXTORSO</Ref><Ref name="Part1">RBXARM</Ref>
      </Properties>
    </Item>
    <Item class="Part" referent="RBXTORSO">
      <Properties><string name="Name">Torso</string><Vector3 name="size"><X>2</X><Y>2</Y><Z>1</Z></Vector3></Properties>
    </Item>
    <Item class="Part" referent="RBXARM">
      <Properties><string name="Name">Arm</string><Vector3 name="size"><X>1</X><Y>2</Y><Z>1</Z></Vector3></Properties>
    </Item>
  </Item>
</roblox>"#;
        let map = import_roblox_xml(FIXTURE).expect("fixture should import");
        let bytes = map.scene_json_bytes().expect("scene JSON should build");
        let scene = load_scene_json(&bytes).expect("scene should load");
        assert_eq!(scene.parts.len(), 2);
        assert_eq!(scene.relations.len(), 1);
        assert_eq!(scene.constraint_bindings().len(), 1);
    }

    #[test]
    fn animation_drives_a_loaded_motor_without_touching_its_source() {
        use prim_anim::{
            AnimationClip, AnimationLayer, AnimTime, BlendMode, ChannelValue, Track,
            TargetPath as AnimPath,
        };
        use prim_core::ComponentStore;
        use prim_property::{
            apply_animation, PropertyBindings, PropertySink, PropertySources, PropertyWorld,
        };
        use std::collections::{BTreeMap, HashMap};

        let mut scene = load_scene_json(&scene_json()).expect("scene should load");
        let motor = scene.relations.iter()
            .find(|relation| relation.data.path.last().map(String::as_str) == Some("NeckMotor"))
            .unwrap();
        let relation_id = motor.id;
        let owner = motor.source;
        let authored = motor.data.constraint.drives[ConstraintAxis::AngularZ as usize].unwrap();
        assert!((authored.target - 0.25).abs() < 1e-5);

        // Capture the authored drive, then bind a semantic clip channel to it.
        let mut sources = PropertySources::new();
        sources.set_axis(relation_id, ConstraintAxis::AngularZ, authored);
        let semantic = AnimPath::new("neck").unwrap();
        let mut bindings = PropertyBindings::new();
        bindings.bind(
            semantic.clone(),
            owner,
            PropertySink::axis_drive(relation_id, ConstraintAxis::AngularZ),
        );
        let clip = AnimationClip::new(vec![
            Track::hold(semantic, ChannelValue::Scalar(1.5)).unwrap(),
        ])
        .unwrap();
        let layer = AnimationLayer::new(clip, BlendMode::Override);
        let base = BTreeMap::new();
        let mut bodies = ComponentStore::new();
        let mut values = HashMap::new();

        let report = apply_animation(
            &base,
            &[layer],
            &bindings,
            &sources,
            &mut PropertyWorld {
                bodies: &mut bodies,
                constraints: &mut AnimatedRelations(&mut scene.relations),
                values: &mut values,
            },
            AnimTime::default(),
        )
        .unwrap();
        assert_eq!(report.driven, 1);

        let live = scene.relations.get(relation_id).unwrap()
            .data.constraint.drives[ConstraintAxis::AngularZ as usize].unwrap();
        assert!((live.target - 1.5).abs() < 1e-5, "joint drive should follow the clip");
        assert_eq!(live.stiffness, authored.stiffness);
        // The retained source and the importer's authored value are untouched.
        assert_eq!(sources.axis[&(relation_id, ConstraintAxis::AngularZ as u8)].target, 0.25);

        // With no active channel, the authored rest angle returns.
        apply_animation(
            &base,
            &[],
            &bindings,
            &sources,
            &mut PropertyWorld {
                bodies: &mut bodies,
                constraints: &mut AnimatedRelations(&mut scene.relations),
                values: &mut values,
            },
            AnimTime::default(),
        )
        .unwrap();
        let restored = scene.relations.get(relation_id).unwrap()
            .data.constraint.drives[ConstraintAxis::AngularZ as usize].unwrap();
        assert!((restored.target - 0.25).abs() < 1e-5);
    }
}

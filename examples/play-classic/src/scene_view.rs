//! Geometry/render/diagnostic helpers for the play-classic harness.
//!
//! These functions translate imported legacy scene data into render objects and
//! small debug strings. They are harness adapters, not engine policy.

use prim_anim::{
    AnimTime, AnimationClip, AnimationLayer, BlendMode, ChannelValue, Keyframe, TargetPath, Track,
};
use prim_body::Body;
use prim_chunk::{BoxChunk, Chunk, MeshData};
use prim_effect::{EffectChannel, EffectDefinition, RenderAspect};
use prim_legacy_humanoid::{LegacyHumanoid, LegacyPart};
use prim_legacy_import::{ImportedMap, ImportedPart};
use prim_math::{Mat4, Pose, Quat, Vec3};
use prim_physics::ConstraintAxis;
use prim_property::{PropertyBindings, PropertySink, PropertySources};
use prim_render::{mesh_from_chunk_lit, RenderObject, WorldLighting};
use prim_scene::{JointKind, LoadedScene};
use std::collections::BTreeMap;

/// A retained trace source: a thin sliver in the world's own seam vocabulary.
/// Fading opacity and growing scale are generic channels, so this one definition
/// could mark any contact, not just a landing. No fire, no magic referent.
pub(crate) fn seam_mark_definition() -> EffectDefinition {
    let fade = TargetPath::new("fade").unwrap();
    let grow = TargetPath::new("grow").unwrap();
    let clip = AnimationClip::new(vec![
        Track::new(
            fade.clone(),
            vec![
                Keyframe::new(AnimTime(0), ChannelValue::Scalar(0.9)),
                Keyframe::new(AnimTime(400_000), ChannelValue::Scalar(0.0)),
            ],
        )
        .unwrap(),
        Track::new(
            grow.clone(),
            vec![
                Keyframe::new(AnimTime(0), ChannelValue::Scalar(0.35)),
                Keyframe::new(AnimTime(400_000), ChannelValue::Scalar(1.6)),
            ],
        )
        .unwrap(),
    ])
    .unwrap();
    EffectDefinition {
        id: 1,
        name: "seam-mark".into(),
        shape: Chunk::Box(BoxChunk::new(Vec3::new(0.12, 0.6, 0.12))),
        base_color: [235, 190, 110],
        lifetime: AnimTime(400_000),
        channels: vec![
            EffectChannel {
                semantic: fade,
                property: TargetPath::new("opacity").unwrap(),
                fallback: ChannelValue::Scalar(0.9),
                aspect: RenderAspect::Opacity,
            },
            EffectChannel {
                semantic: grow,
                property: TargetPath::new("scale").unwrap(),
                fallback: ChannelValue::Scalar(1.0),
                aspect: RenderAspect::Scale,
            },
        ],
        clip,
    }
}

/// Build a procedural sweep over the first `limit` imported motor joints.
/// It uses the same semantic-channel path an authored clip would use; the
/// only difference is where the keyframes come from.
pub(crate) fn build_joint_demo(
    scene: &LoadedScene,
    limit: usize,
) -> (
    PropertySources,
    PropertyBindings,
    BTreeMap<TargetPath, ChannelValue>,
    Vec<AnimationLayer>,
) {
    let mut sources = PropertySources::new();
    let mut bindings = PropertyBindings::new();
    let mut base = BTreeMap::new();
    let mut tracks = Vec::new();

    for relation in scene.relations.iter() {
        if relation.data.kind != JointKind::Motor || tracks.len() >= limit {
            continue;
        }
        let axis = ConstraintAxis::AngularZ;
        let Some(drive) = relation.data.constraint.drives[axis as usize] else {
            continue;
        };
        sources.set_axis(relation.id, axis, drive);
        let semantic = TargetPath::new(format!("joint:{}", relation.id.value())).unwrap();
        base.insert(semantic.clone(), ChannelValue::Scalar(drive.target));
        bindings.bind(
            semantic.clone(),
            relation.source,
            PropertySink::axis_drive(relation.id, axis),
        );
        tracks.push(
            Track::new(
                semantic,
                vec![
                    Keyframe::new(AnimTime(0), ChannelValue::Scalar(drive.target)),
                    Keyframe::new(AnimTime(1_000_000), ChannelValue::Scalar(drive.target + 0.8)),
                    Keyframe::new(AnimTime(2_000_000), ChannelValue::Scalar(drive.target - 0.8)),
                    Keyframe::new(AnimTime(3_000_000), ChannelValue::Scalar(drive.target)),
                ],
            )
            .unwrap(),
        );
    }

    let layers = if tracks.is_empty() {
        Vec::new()
    } else {
        vec![AnimationLayer::new(
            AnimationClip::new(tracks).unwrap(),
            BlendMode::Override,
        )]
    };
    (sources, bindings, base, layers)
}

/// Roblox `NormalId` values (Right, Top, Back, Left, Bottom, Front) mapped to
/// the chunk face order (+Z, -Z, +X, -X, +Y, -Y).
pub(crate) fn roblox_face_to_chunk_face(face: u8) -> Option<usize> {
    match face {
        0 => Some(2), // Right -> +X
        1 => Some(4), // Top -> +Y
        2 => Some(0), // Back -> +Z
        3 => Some(3), // Left -> -X
        4 => Some(5), // Bottom -> -Y
        5 => Some(1), // Front -> -Z
        _ => None,
    }
}

/// Build a full-face decal quad from the parent's bounding-box face. Non-box
/// parents use the same proxy the collision solver already uses, which keeps
/// the translation conservative instead of inventing a curved decal system.
pub(crate) fn surface_face_quad(
    part: &ImportedPart,
    face: usize,
    tiled: bool,
    studs_per_tile_u: f32,
    studs_per_tile_v: f32,
    offset_studs_u: f32,
    offset_studs_v: f32,
    z_index: i32,
) -> Option<MeshData> {
    if face >= 6 {
        return None;
    }
    let size = bounds_for(part) * 2.0;
    let proxy = BoxChunk::new(size).to_mesh();
    let start = face * 4;
    let mut vertices = proxy.vertices.get(start..start + 4)?.to_vec();
    let depth = 0.01 + (z_index.max(0) as f32) * 0.001;
    for vertex in &mut vertices {
        vertex.position += vertex.normal * depth;
    }
    if tiled {
        let (span_u, span_v) = match face {
            0 | 1 => (size.x, size.y),
            2 | 3 => (size.z, size.y),
            4 | 5 => (size.x, size.z),
            _ => return None,
        };
        let tile_u = studs_per_tile_u.abs().max(0.01);
        let tile_v = studs_per_tile_v.abs().max(0.01);
        let repeat_u = span_u / tile_u;
        let repeat_v = span_v / tile_v;
        let offset_u = offset_studs_u / tile_u;
        let offset_v = offset_studs_v / tile_v;
        for vertex in &mut vertices {
            vertex.uv.x = vertex.uv.x * repeat_u + offset_u;
            vertex.uv.y = vertex.uv.y * repeat_v + offset_v;
        }
    }
    Some(MeshData {
        vertices,
        indices: vec![0, 1, 2, 0, 2, 3],
    })
}

fn chunk_half_y(shape: &Chunk) -> f32 {
    match shape {
        Chunk::Box(shape) => shape.size.y * 0.5,
        Chunk::Sphere(shape) => shape.radius,
        Chunk::Wedge(shape) => shape.size.y * 0.5,
        Chunk::Cylinder(shape) => shape.height * 0.5,
    }
}

fn part_extreme_y(part: &LegacyPart, bodies: &[Body], direction: f32) -> Option<f32> {
    let half = chunk_half_y(&part.shape);
    let pose = bodies[part.body_index].motion.pose;
    Some(
        pose.compose(Pose::from_quat(
            Vec3::new(0.0, direction * half, 0.0),
            Quat::IDENTITY,
        ))
        .position
        .y,
    )
}

pub(crate) fn legacy_ground_diagnostics(rig: &LegacyHumanoid, bodies: &[Body]) -> String {
    let root = &bodies[rig.root_body_index].motion;
    let linear_speed = Vec3::new(root.linear_velocity.x, 0.0, root.linear_velocity.z).length();
    let yaw_rate = root.angular_velocity.y;
    let motion = format!(
        "state {:?} anim {:?}",
        rig.motion_state(),
        rig.active_animation_asset_id()
    );
    let Some(hit) = rig.floor_ray(bodies) else {
        return format!(
            "ground: {motion}  no hit within {:.1}  lin {:.2} yaw {:.2}",
            rig.floor_ray_max_distance(),
            linear_speed,
            yaw_rate
        );
    };
    let root_y = root.pose.position.y;
    let target_y = hit.position.y + rig.desired_floor_altitude();
    let feet = rig
        .parts
        .iter()
        .filter(|part| part.name == "LeftLeg" || part.name == "RightLeg")
        .filter_map(|part| part_extreme_y(part, bodies, -1.0))
        .fold(f32::INFINITY, f32::min);
    format!(
        "ground: {motion}  hit {:.2}  root {:.2}/{:.2}  feet {:.2} ({:+.2})  lin {:.2} yaw {:.2}",
        hit.position.y,
        root_y,
        target_y,
        feet,
        feet - hit.position.y,
        linear_speed,
        yaw_rate
    )
}

pub(crate) fn legacy_seam_diagnostics(rig: &LegacyHumanoid, bodies: &[Body]) -> String {
    let torso_top = rig
        .parts
        .iter()
        .find(|part| part.name == "Torso")
        .and_then(|part| part_extreme_y(part, bodies, 1.0));
    let head_bottom = rig
        .parts
        .iter()
        .find(|part| part.name == "Head")
        .and_then(|part| part_extreme_y(part, bodies, -1.0));
    match (torso_top, head_bottom) {
        (Some(top), Some(bottom)) => format!("torso/head seam {:+.3}", bottom - top),
        _ => "torso/head seam unavailable".to_string(),
    }
}

/// Split authored map parts into static and dynamic render objects after
/// anchoring propagation. A welded baseplate is static even when its own
/// source flag is false, and non-world assets stay inert until equipped.
pub(crate) struct RenderPartSplit {
    pub(crate) static_objects: Vec<RenderObject>,
    pub(crate) dynamic_objects: Vec<RenderObject>,
    pub(crate) part_render_indices: Vec<Option<usize>>,
}

pub(crate) fn split_render_parts(
    map: &ImportedMap,
    scene: &LoadedScene,
    lighting: WorldLighting,
) -> RenderPartSplit {
    let mut static_objects = Vec::new();
    let mut dynamic_objects = Vec::new();
    let mut part_render_indices = vec![None; map.parts.len()];
    for (part_index, part) in map.parts.iter().enumerate() {
        let Some(loaded) = scene.parts.get(part_index) else { continue };
        // StarterPack handles and other non-world assets are authored data, not
        // visible map geometry. They keep their anchors but never enter the
        // rendered or simulated world until something explicitly equips them.
        if !loaded.simulated {
            continue;
        }
        let render_object = render_part(part, lighting);
        if loaded.anchored {
            static_objects.push(render_object);
        } else {
            part_render_indices[part_index] = Some(dynamic_objects.len());
            dynamic_objects.push(render_object);
        }
    }
    RenderPartSplit {
        static_objects,
        dynamic_objects,
        part_render_indices,
    }
}

pub(crate) fn render_part(part: &ImportedPart, lighting: WorldLighting) -> RenderObject {
    // The exact 2016 diffuse maps are recorded by asset ID but current asset
    // delivery requires authentication for them. Until they are available, the
    // source shader configurations still decide which authored color survives:
    // diffuse-const materials use BrickColor directly and every other material
    // retains BrickColor rather than a generic grey stand-in.
    let albedo = part.material.albedo_rgb(part.color_rgb, None);
    let mesh = mesh_from_chunk_lit(
        &part.shape.to_mesh(),
        albedo,
        part.pose.frame.to_quat(),
        lighting,
    );
    let alpha = ((1.0 - part.transparency.clamp(0.0, 1.0)) * 255.0).round() as u8;
    let mut mesh = mesh;
    for vertex in &mut mesh.vertices {
        vertex.color[3] = alpha;
    }
    RenderObject {
        mesh,
        position: part.pose.position,
        rotation: Mat4::from_quat(part.pose.frame.to_quat()),
        scale: Vec3::ONE,
        surface_overlay: false,
        hardware_repeat: false,
    }
}

pub(crate) fn spawn_position(parts: &[ImportedPart]) -> Vec3 {
    parts
        .iter()
        .find(|part| part.is_spawn)
        .map(|part| {
            let half_height = bounds_for(part).y;
            part.pose.position + Vec3::Y * (half_height + crate::PLAYER_SIZE.y * 0.5 + 0.2)
        })
        .unwrap_or(Vec3::new(0.0, 8.0, 0.0))
}

pub(crate) fn bounds_for(part: &ImportedPart) -> Vec3 {
    match part.shape {
        Chunk::Box(shape) => shape.size * 0.5,
        Chunk::Sphere(shape) => Vec3::splat(shape.radius),
        Chunk::Wedge(shape) => shape.size * 0.5,
        Chunk::Cylinder(shape) => Vec3::new(shape.radius, shape.height * 0.5, shape.radius),
    }
}

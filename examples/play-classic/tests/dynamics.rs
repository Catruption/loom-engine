#![allow(deprecated)]

use prim_body::{Body, CollisionSettings};
use prim_chunk::{BoxChunk, Chunk};
use prim_core::Tick;
use prim_legacy_humanoid::{LegacyAnimation, LegacyHumanoid};
use prim_legacy_import::import_roblox_xml;
use prim_math::{Frame, Pose, Quat, Vec3};
use prim_physics::{step_world, AxisConstraint, Constraint, ConstraintAxis, ConstraintBinding};
use prim_scene::{constraint_bindings_from, load_scene_json, AnimatedRelations, LoadedScene};
use std::collections::HashMap;
use std::path::PathBuf;

fn empty_scene() -> LoadedScene {
    let xml = r#"
<roblox>
  <Item class="Part" referent="RBXGROUND">
    <Properties>
      <string name="Name">Ground</string>
      <Vector3 name="size"><X>20</X><Y>1</Y><Z>20</Z></Vector3>
    </Properties>
  </Item>
</roblox>
"#;
    let map = import_roblox_xml(xml).unwrap();
    let bytes = map.scene_json_bytes().unwrap();
    load_scene_json(&bytes).unwrap()
}

fn upright(torso: usize, world: usize) -> ConstraintBinding {
    // Pitch/roll only: yaw is the autorotate servo's degree of freedom.
    let constraint = Constraint::free(Pose::IDENTITY, Pose::IDENTITY)
        .with_axis(ConstraintAxis::AngularX, AxisConstraint::Locked)
        .with_axis(ConstraintAxis::AngularZ, AxisConstraint::Locked);
    ConstraintBinding { body_a: torso, body_b: world, constraint }
}

#[test]
fn resting_box_does_not_spin_on_its_contact_edge() {
    let mut ground = Body::immovable(Chunk::Box(BoxChunk::new(Vec3::new(100.0, 1.0, 100.0)))).unwrap();
    ground.motion.pose.position = Vec3::ZERO;
    let mut block = Body::with_mass(Chunk::Box(BoxChunk::new(Vec3::new(2.0, 2.0, 2.0))), 1.0).unwrap();
    block.motion.pose.position = Vec3::new(0.0, 1.5, 0.0);
    let mut bodies = vec![ground, block];

    for _ in 0..120u64 {
        step_world(&mut bodies, &[], 1.0 / 60.0, Vec3::new(0.0, -196.2, 0.0), 8);
    }

    let block = &bodies[1];
    assert!((block.motion.pose.position.y - 1.5).abs() < 0.1, "block should rest on the floor");
    assert!(block.motion.linear_velocity.length() < 0.01, "resting block should not slide");
    assert!(block.motion.angular_velocity.length() < 0.01, "resting block should not spin");
}

#[test]
fn wall_press_does_not_spiral_from_contact_torque() {
    // Source `SimBody` bleeds contact-induced angular momentum every kernel
    // step. With no damping, a box pressed into a wall precesses instead of
    // settling; that is the spiral wobble seen on small parts and walls.
    let mut wall = Body::immovable(Chunk::Box(BoxChunk::new(Vec3::new(1.0, 20.0, 20.0)))).unwrap();
    wall.motion.pose.position = Vec3::new(2.0, 0.0, 0.0);
    wall.collision.friction = 0.3;
    let mut block = Body::with_mass(Chunk::Box(BoxChunk::cube(1.0)), 1.0).unwrap();
    block.motion.pose.position = Vec3::new(1.45, 0.0, 0.0);
    block.motion.angular_velocity = Vec3::new(0.0, 4.0, 0.0);
    let mut bodies = vec![wall, block];

    for _ in 0..120u64 {
        bodies[1].apply_force(Vec3::new(20.0, 0.0, 0.0));
        step_world(&mut bodies, &[], 1.0 / 60.0, Vec3::ZERO, 8);
    }

    let block = &bodies[1];
    assert!(block.motion.pose.position.x < 1.05, "block passed the wall: {:?}", block.motion.pose.position);
    assert!(
        block.motion.angular_velocity.x.abs() < 0.3 && block.motion.angular_velocity.z.abs() < 0.3,
        "wall contact induced pitch/roll spiral: {:?}",
        block.motion.angular_velocity
    );
    assert!(
        block.motion.angular_velocity.y.abs() < 1.2,
        "contact spin did not decay at the source rate: {:?}",
        block.motion.angular_velocity
    );
}

#[test]
fn legacy_rig_walk_drives_track_their_targets() {
    let mut scene = empty_scene();
    let rig = LegacyHumanoid::spawn(
        &mut scene,
        Pose { position: Vec3::new(0.0, 20.0, 0.0), frame: Frame::IDENTITY },
    );

    let joint_defs: Vec<_> = scene
        .relations
        .iter()
        .map(|relation| (relation.source, relation.target, relation.data.clone()))
        .collect();
    let entity_to_body: HashMap<_, _> = scene
        .parts
        .iter()
        .map(|part| (part.entity, part.body_index))
        .collect();

    let mut bodies = std::mem::take(&mut scene.bodies);
    let parts = std::mem::take(&mut scene.parts);
    let world = bodies.len();
    let mut world_body = Body::immovable(Chunk::Box(BoxChunk::cube(1.0))).unwrap();
    world_body.collision = CollisionSettings {
        solve_contacts: false,
        queryable: false,
        report_overlaps: false,
        friction: 0.0,
        group: 0,
    };
    bodies.push(world_body);

    let mut values = HashMap::new();
    for tick in 0..120u64 {
        let speed = if tick < 60 { 0.0 } else { 1.0 };
        rig.apply_walk(
            Tick(tick),
            60,
            speed,
            &mut prim_core::ComponentStore::new(),
            &mut AnimatedRelations(&mut scene.relations),
            &mut values,
        )
        .unwrap();
        let mut constraints = constraint_bindings_from(&parts, &scene.relations);
        constraints.push(upright(rig.root_body_index, world));
        step_world(&mut bodies, &constraints, 1.0 / 60.0, Vec3::new(0.0, -196.2, 0.0), 8);
        // Gameplay and the definition viewer both project the generic solve
        // back onto the source's welded frames after each step. Keep the test
        // on that same path instead of asserting against a raw intermediate.
        rig.stabilize_assembly(&mut bodies);

        if tick % 20 != 19 || speed == 0.0 {
            continue;
        }

        let mut worst_joint_gap = 0.0_f32;
        let mut worst_joint = String::new();
        for (source, target, data) in &joint_defs {
            let a = bodies[entity_to_body[source]].motion.pose.compose(data.source_anchor);
            let b = bodies[entity_to_body[target]].motion.pose.compose(data.target_anchor);
            let gap = (a.position - b.position).length();
            if gap > worst_joint_gap {
                worst_joint_gap = gap;
                worst_joint = format!("{:?} -> {:?}: a={:?} b={:?}", data.path.last(), target, a.position, b.position);
            }
        }
        assert!(
            worst_joint_gap < 0.2,
            "joints should stay attached at tick {tick}: {worst_joint} gap={worst_joint_gap}"
        );

        for relation in scene.relations.iter() {
            let Some(drive) = relation.data.constraint.drives[3] else { continue };
            let a = bodies[entity_to_body[&relation.source]]
                .motion
                .pose
                .compose(relation.data.source_anchor);
            let b = bodies[entity_to_body[&relation.target]]
                .motion
                .pose
                .compose(relation.data.target_anchor);
            let relative = a.frame.to_quat().conjugate() * b.frame.to_quat();
            let angle = if relative.is_finite() && relative.length_squared() > 1.0e-12 {
                let normalized = relative.normalize();
                let normalized = if normalized.w < 0.0 { -normalized } else { normalized };
                let (axis, angle) = normalized.to_axis_angle();
                axis.x * angle
            } else {
                0.0
            };
            assert!(
                (drive.target - angle).abs() < 0.12,
                "drive target {} but limb was at {angle:.3} at tick {tick}",
                drive.target
            );
        }
    }
}

#[test]
fn animation_drives_do_not_translate_the_assembly() {
    // Same viewer-shaped loop: a real floor, zero wish, and the source ground
    // servo. The only horizontal input is the exact clip's joint motors, so any
    // root travel is animation reaction leaking through the constraint solve.
    let xml = r#"
<roblox>
  <Item class="Workspace" referent="VIEWER_WORKSPACE">
    <Properties><string name="Name">Workspace</string></Properties>
    <Item class="Part" referent="VIEWER_GROUND">
      <Properties>
        <string name="Name">ViewerGround</string>
        <Vector3 name="size"><X>40</X><Y>1</Y><Z>40</Z></Vector3>
        <CFrame name="CFrame"><X>0</X><Y>-1</Y><Z>0</Z></CFrame>
        <bool name="Anchored">true</bool>
        <bool name="CanCollide">true</bool>
      </Properties>
    </Item>
  </Item>
</roblox>
"#;
    let map = import_roblox_xml(xml).unwrap();
    let bytes = map.scene_json_bytes().unwrap();
    let mut scene = load_scene_json(&bytes).unwrap();
    let mut rig = LegacyHumanoid::spawn(
        &mut scene,
        Pose { position: Vec3::new(0.0, 3.0, 0.0), frame: Frame::IDENTITY },
    );

    let parts = scene.parts.clone();
    let mut constraints = constraint_bindings_from(&parts, &scene.relations);
    let mount_index = scene.bodies.len();
    let mut mount = Body::immovable(Chunk::Box(BoxChunk::cube(1.0))).unwrap();
    mount.collision.solve_contacts = false;
    mount.collision.queryable = false;
    mount.collision.report_overlaps = false;
    scene.bodies.push(mount);
    constraints.push(upright(rig.root_body_index, mount_index));

    let mut bodies = scene.bodies;
    let mut values = HashMap::new();
    let duration = LegacyAnimation::Jump.duration_micros().max(1);
    for tick in 0..480u64 {
        rig.preview_animation(LegacyAnimation::Jump, (tick * 16_667) % duration);
        rig.apply_motion(
            Tick(tick),
            60,
            1.0,
            &mut prim_core::ComponentStore::new(),
            &mut AnimatedRelations(&mut scene.relations),
            &mut values,
        )
        .unwrap();
        let floor_hit = rig.floor_ray(&bodies).is_some();
        rig.service_motion(&mut bodies, Vec3::ZERO, floor_hit);
        step_world(
            &mut bodies,
            &constraints,
            1.0 / 60.0,
            Vec3::new(0.0, -196.2, 0.0),
            8,
        );
        rig.stabilize_assembly(&mut bodies);

        let root = &bodies[rig.root_body_index].motion;
        assert!(
            Vec3::new(root.linear_velocity.x, 0.0, root.linear_velocity.z).length() < 0.5,
            "animation motors translated the root to {:.3} at tick {tick}: {:?}",
            root.pose.position,
            root.linear_velocity
        );
        assert!(
            Vec3::new(root.pose.position.x, 0.0, root.pose.position.z).length() < 1.0,
            "animation motors walked the root to {:?} at tick {tick}",
            root.pose.position
        );
    }
}

#[test]
fn legacy_rig_holds_together_on_legacy_geometry() {
    let Some(path) = std::env::var_os("PRIM_CHAOS_CANYON") else { return };
    let xml = std::fs::read_to_string(PathBuf::from(path)).unwrap();
    let map = import_roblox_xml(&xml).unwrap();
    let spawn = map.parts.iter().find(|part| part.is_spawn);
    let half_height = spawn
        .map(|part| match part.shape {
            Chunk::Box(shape) => shape.size.y * 0.5,
            Chunk::Sphere(shape) => shape.radius,
            Chunk::Wedge(shape) => shape.size.y * 0.5,
            Chunk::Cylinder(shape) => shape.height * 0.5,
        })
        .unwrap_or(1.0);
    let start = spawn
        .map(|part| part.pose.position + Vec3::Y * (half_height + 1.5 + 0.2))
        .unwrap_or(Vec3::new(0.0, 8.0, 0.0));

    let bytes = map.scene_json_bytes().unwrap();
    let mut scene = load_scene_json(&bytes).unwrap();
    scene.propagate_rigid_anchors();
    let rig = LegacyHumanoid::spawn(
        &mut scene,
        Pose { position: start + Vec3::Y * 1.5, frame: Frame::IDENTITY },
    );
    let entity_to_body: HashMap<_, _> = scene
        .parts
        .iter()
        .map(|part| (part.entity, part.body_index))
        .collect();

    let mut bodies = std::mem::take(&mut scene.bodies);
    let parts = std::mem::take(&mut scene.parts);
    let world = bodies.len();
    let mut world_body = Body::immovable(Chunk::Box(BoxChunk::cube(1.0))).unwrap();
    world_body.collision = CollisionSettings { solve_contacts: false, queryable: false, report_overlaps: false, friction: 0.0, group: 0 };
    bodies.push(world_body);

    let mut values = HashMap::new();
    let mut worst_gap = 0.0_f32;
    let mut worst_tilt = 0.0_f32;
    let mut grounded_ticks = 0usize;
    for tick in 0..180u64 {
        rig.apply_walk(
            Tick(tick),
            60,
            1.0,
            &mut prim_core::ComponentStore::new(),
            &mut AnimatedRelations(&mut scene.relations),
            &mut values,
        )
        .unwrap();

        // The source Humanoid drives the hidden root from a floor ray rather
        // than resolving contacts against animated legs. Once the stronger,
        // source-rate servo carries it off the spawn ledge, the ray can miss;
        // that is valid freefall, not a broken rig.
        if rig.service_ground_motion(&mut bodies, Vec3::new(16.0, 0.0, 0.0)) {
            grounded_ticks += 1;
        }

        let mut constraints = constraint_bindings_from(&parts, &scene.relations);
        constraints.push(upright(rig.root_body_index, world));
        step_world(&mut bodies, &constraints, 1.0 / 60.0, Vec3::new(0.0, -196.2, 0.0), 8);
        if tick < 30 {
            // Let the authored spawn drop settle before measuring rig holding.
            continue;
        }

        let quat = bodies[rig.root_body_index].motion.pose.frame.to_quat();
        let relative = if quat.is_finite() && quat.length_squared() > 1.0e-12 {
            let normalized = quat.normalize();
            if normalized.w < 0.0 { -normalized } else { normalized }
        } else {
            Quat::IDENTITY
        };
        // Autorotate intentionally adds yaw while moving; "fell over" means
        // the root's up axis left world up, not that it turned to face motion.
        let up = relative.mul_vec3(Vec3::Y);
        worst_tilt = worst_tilt.max(up.angle_between(Vec3::Y));
        for joint in &rig.joints {
            let relation = scene.relations.get(joint.relation).unwrap();
            let data = &relation.data;
            let a = bodies[entity_to_body[&relation.source]].motion.pose.compose(data.source_anchor);
            let b = bodies[entity_to_body[&relation.target]].motion.pose.compose(data.target_anchor);
            worst_gap = worst_gap.max((a.position - b.position).length());
        }
    }

    assert!(grounded_ticks > 10, "source floor ray never found spawn geometry");
    let rig_bodies: std::collections::BTreeSet<_> = rig.body_indices().collect();
    for binding in constraint_bindings_from(&parts, &scene.relations) {
        if !rig_bodies.contains(&binding.body_a) || !rig_bodies.contains(&binding.body_b) {
            continue;
        }
        let a = bodies[binding.body_a].motion.pose.compose(binding.constraint.source_anchor);
        let b = bodies[binding.body_b].motion.pose.compose(binding.constraint.target_anchor);
        worst_gap = worst_gap.max((a.position - b.position).length());
    }
    assert!(worst_gap < 1.5, "legacy rig tore apart: {worst_gap:.3} studs");
    assert!(worst_tilt < 0.2, "legacy torso fell over: {worst_tilt:.3} rad");
}

#[test]
fn chaos_canyon_stays_static_after_surface_welding() {
    let Some(path) = std::env::var_os("PRIM_CHAOS_CANYON") else { return };
    let path = PathBuf::from(path);
    let xml = std::fs::read_to_string(path).unwrap();
    let map = import_roblox_xml(&xml).unwrap();
    let bytes = map.scene_json_bytes().unwrap();
    let mut scene = load_scene_json(&bytes).unwrap();
    scene.propagate_rigid_anchors();

    let initial: Vec<_> = scene.bodies.iter().map(|body| body.motion.pose.position).collect();
    let mut bodies = std::mem::take(&mut scene.bodies);
    let parts = std::mem::take(&mut scene.parts);
    let constraints = constraint_bindings_from(&parts, &scene.relations);

    for _ in 0..60u64 {
        step_world(&mut bodies, &constraints, 1.0 / 60.0, Vec3::new(0.0, -196.2, 0.0), 8);
    }

    let moved = bodies
        .iter()
        .zip(&initial)
        .filter(|(body, start)| (body.motion.pose.position - *start).length() > 10.0)
        .count();
    let spinning = bodies
        .iter()
        .filter(|body| body.motion.angular_velocity.length() > 1.0)
        .count();
    assert!(moved <= 30, "too many authored parts drifted: {moved}");
    assert!(spinning <= 30, "too many authored parts are spinning: {spinning}");
}

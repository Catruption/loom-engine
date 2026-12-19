use crate::integrate_body;
use prim_body::Body;
use prim_chunk::{BoxChunk, Chunk, CylinderChunk, SphereChunk};
use prim_math::{Pose, Vec3};

/// A generated contact shared by collision response, sound, particles, and
/// gameplay. The normal points from body A toward body B.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Contact {
    pub body_a: usize,
    pub body_b: usize,
    pub point: Vec3,
    pub normal: Vec3,
    pub penetration: f32,
    pub normal_impulse: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ray {
    pub origin: Vec3,
    /// Normalized direction.
    pub direction: Vec3,
}

impl Ray {
    pub fn new(origin: Vec3, direction: Vec3) -> Option<Self> {
        if !origin.is_finite() || !direction.is_finite() {
            return None;
        }
        let direction = direction.normalize_or_zero();
        (direction.length_squared() > 0.0).then_some(Self { origin, direction })
    }

    pub fn from_points(origin: Vec3, target: Vec3) -> Option<Self> {
        Self::new(origin, target - origin)
    }

    pub fn point_at(self, distance: f32) -> Vec3 {
        self.origin + self.direction * distance
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RayHit {
    pub body_index: usize,
    pub distance: f32,
    pub position: Vec3,
    pub normal: Vec3,
}

/// Generic ray query options.
///
/// This keeps call sites explicit about query policy without introducing a
/// game-specific object model. Callers own ignore/filter semantics.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RayQuery {
    pub ray: Ray,
    pub max_distance: f32,
    /// Require `Body.collision.queryable`. Defaults to true.
    pub require_queryable: bool,
    /// Require `Body.collision.solve_contacts`. Defaults to false.
    pub require_solid: bool,
}

impl RayQuery {
    pub fn new(ray: Ray, max_distance: f32) -> Self {
        Self {
            ray,
            max_distance,
            require_queryable: true,
            require_solid: false,
        }
    }

    pub fn require_queryable(mut self, require_queryable: bool) -> Self {
        self.require_queryable = require_queryable;
        self
    }

    pub fn require_solid(mut self, require_solid: bool) -> Self {
        self.require_solid = require_solid;
        self
    }
}

/// Return the nearest hit against queryable bodies using the same analytic
/// shapes consumed by contact generation.
pub fn raycast_bodies(bodies: &[Body], ray: Ray, max_distance: f32) -> Option<RayHit> {
    raycast_bodies_query(bodies, RayQuery::new(ray, max_distance), |_, _| true)
}

/// Query the nearest accepted body. The filter is generic interaction data:
/// floor probes can reject their own assembly, occlusion traces can reject the
/// subject, and picking can reject hidden or non-interactive bodies.
pub fn raycast_bodies_filtered<F>(
    bodies: &[Body],
    ray: Ray,
    max_distance: f32,
    accept: F,
) -> Option<RayHit>
where
    F: FnMut(usize, &Body) -> bool,
{
    raycast_bodies_query(bodies, RayQuery::new(ray, max_distance), accept)
}

/// Query the nearest accepted body using explicit options.
pub fn raycast_bodies_query<F>(bodies: &[Body], query: RayQuery, mut accept: F) -> Option<RayHit>
where
    F: FnMut(usize, &Body) -> bool,
{
    if !query.max_distance.is_finite() || query.max_distance < 0.0 {
        return None;
    }
    let mut nearest = None;
    for (body_index, body) in bodies.iter().enumerate() {
        if query.require_queryable && !body.collision.queryable {
            continue;
        }
        if query.require_solid && !body.collision.solve_contacts {
            continue;
        }
        if !accept(body_index, body) {
            continue;
        }
        let bounds = body_aabb(body);
        if ray_aabb(query.ray, bounds, query.max_distance).is_none() {
            continue;
        }
        let hit = match body.shape {
            Chunk::Sphere(sphere) => ray_sphere(query.ray, body.motion.pose.position, sphere.radius),
            Chunk::Box(shape) => ray_box(query.ray, body.motion.pose, shape.size * 0.5),
            Chunk::Wedge(shape) => ray_wedge(query.ray, body.motion.pose, shape.size * 0.5),
            Chunk::Cylinder(shape) => ray_cylinder(query.ray, body.motion.pose, shape.radius.abs(), shape.height.abs() * 0.5),
        };
        let Some(hit) = hit else { continue };
        if hit.0 <= query.max_distance
            && nearest.map_or(true, |current: RayHit| hit.0 < current.distance)
        {
            nearest = Some(RayHit {
                body_index,
                distance: hit.0,
                position: query.ray.origin + query.ray.direction * hit.0,
                normal: hit.1,
            });
        }
    }
    nearest
}

fn ray_aabb(ray: Ray, bounds: Aabb, max_distance: f32) -> Option<f32> {
    let mut near = 0.0_f32;
    let mut far = max_distance;
    for axis in 0..3 {
        let origin = ray.origin[axis];
        let direction = ray.direction[axis];
        if direction.abs() < 1.0e-8 {
            if origin < bounds.min[axis] || origin > bounds.max[axis] { return None; }
            continue;
        }
        let inv = 1.0 / direction;
        let mut first = (bounds.min[axis] - origin) * inv;
        let mut second = (bounds.max[axis] - origin) * inv;
        if first > second { std::mem::swap(&mut first, &mut second); }
        near = near.max(first);
        far = far.min(second);
        if near > far { return None; }
    }
    Some(near)
}

fn ray_sphere(ray: Ray, center: Vec3, radius: f32) -> Option<(f32, Vec3)> {
    let offset = ray.origin - center;
    let b = offset.dot(ray.direction);
    let c = offset.length_squared() - radius * radius;
    let discriminant = b * b - c;
    if discriminant < 0.0 { return None; }
    let root = discriminant.sqrt();
    let mut distance = -b - root;
    if distance < 0.0 { distance = -b + root; }
    if distance < 0.0 { return None; }
    let position = ray.origin + ray.direction * distance;
    Some((distance, (position - center).normalize_or_zero()))
}

fn ray_box(ray: Ray, pose: Pose, half: Vec3) -> Option<(f32, Vec3)> {
    let rotation = pose.frame.to_quat();
    let local_origin = rotation.conjugate() * (ray.origin - pose.position);
    let local_direction = rotation.conjugate() * ray.direction;
    let mut near = 0.0_f32;
    let mut far = f32::INFINITY;
    let mut near_normal = Vec3::ZERO;
    let mut far_normal = Vec3::ZERO;
    for axis in 0..3 {
        let origin = local_origin[axis];
        let direction = local_direction[axis];
        if direction.abs() < 1.0e-8 {
            if origin < -half[axis] || origin > half[axis] { return None; }
            continue;
        }
        let mut first = (-half[axis] - origin) / direction;
        let mut second = (half[axis] - origin) / direction;
        let mut first_normal = axis_vector(axis) * -1.0;
        let mut second_normal = axis_vector(axis);
        if first > second {
            std::mem::swap(&mut first, &mut second);
            std::mem::swap(&mut first_normal, &mut second_normal);
        }
        if first > near {
            near = first;
            near_normal = first_normal;
        }
        if second < far {
            far = second;
            far_normal = second_normal;
        }
        if near > far { return None; }
    }
    let (distance, normal) = if near > 1.0e-8 { (near, near_normal) } else { (far, far_normal) };
    if distance < 0.0 { return None; }
    Some((distance, rotation * normal))
}


fn ray_wedge(ray: Ray, pose: Pose, half: Vec3) -> Option<(f32, Vec3)> {
    let rotation = pose.frame.to_quat();
    let origin = rotation.conjugate() * (ray.origin - pose.position);
    let direction = rotation.conjugate() * ray.direction;

    // Wedge vertices in local space match prim_chunk::WedgeChunk:
    // (-x,-y,+z), (+x,-y,+z), (+x,+y,+z), (-x,-y,-z), (+x,-y,-z), (+x,+y,-z)
    let planes: [(Vec3, f32); 4] = [
        (Vec3::Z, half.z),      // front
        (Vec3::NEG_Z, half.z),  // back
        (Vec3::NEG_Y, half.y),  // bottom
        (Vec3::X, half.x),      // right
    ];
    // Slope face through (-x,-y,+z),(+x,+y,+z),(+x,+y,-z),(-x,-y,-z)
    let slope = if half.x.abs() + half.y.abs() > 1.0e-6 {
        Vec3::new(-half.y, half.x, 0.0).normalize()
    } else {
        Vec3::Y
    };
    let slope_d = slope.dot(Vec3::new(-half.x, -half.y, half.z));

    let mut near = 0.0_f32;
    let mut far = f32::INFINITY;
    let mut near_normal = Vec3::ZERO;
    let mut far_normal = Vec3::ZERO;

    let mut check = |normal: Vec3, d: f32| -> bool {
        let dist = normal.dot(origin) - d;
        let denom = normal.dot(direction);
        if denom.abs() < 1.0e-8 {
            return dist <= 1.0e-6;
        }
        let t = -dist / denom;
        if denom < 0.0 {
            if t > near { near = t; near_normal = normal; }
        } else {
            if t < far { far = t; far_normal = normal; }
        }
        near <= far + 1.0e-6
    };

    for (normal, d) in planes {
        if !check(normal, d) { return None; }
    }
    if !check(slope, slope_d) { return None; }

    let (distance, normal) = if near > 1.0e-8 { (near, near_normal) } else { (far, far_normal) };
    if distance < 0.0 || !distance.is_finite() { return None; }
    Some((distance, rotation * normal))
}
fn ray_cylinder(ray: Ray, pose: Pose, radius: f32, half_height: f32) -> Option<(f32, Vec3)> {
    if !radius.is_finite() || !half_height.is_finite() || radius <= 0.0 || half_height <= 0.0 {
        return None;
    }
    let rotation = pose.frame.to_quat();
    let origin = rotation.conjugate() * (ray.origin - pose.position);
    let direction = rotation.conjugate() * ray.direction;

    let mut best_t = f32::INFINITY;
    let mut best_normal = Vec3::ZERO;

    // Side surface: |(o + d*t).xz|^2 = r^2
    let a = direction.x * direction.x + direction.z * direction.z;
    let b = 2.0 * (origin.x * direction.x + origin.z * direction.z);
    let c = origin.x * origin.x + origin.z * origin.z - radius * radius;
    if a > 1.0e-8 {
        let discriminant = b * b - 4.0 * a * c;
        if discriminant >= 0.0 {
            let sqrt = discriminant.sqrt();
            let inv = 0.5 / a;
            for t in [(-b - sqrt) * inv, (-b + sqrt) * inv] {
                if t < 0.0 || t >= best_t {
                    continue;
                }
                let y = origin.y + direction.y * t;
                if y >= -half_height - 1.0e-6 && y <= half_height + 1.0e-6 {
                    let point = origin + direction * t;
                    let normal = Vec3::new(point.x, 0.0, point.z).normalize_or_zero();
                    if normal.length_squared() > 0.0 {
                        best_t = t;
                        best_normal = normal;
                    }
                }
            }
        }
    }

    // Caps: planes y=+h and y=-h, within disk radius.
    if direction.y.abs() > 1.0e-8 {
        for (cap_y, normal) in [(half_height, Vec3::Y), (-half_height, Vec3::NEG_Y)] {
            let t = (cap_y - origin.y) / direction.y;
            if t < 0.0 || t >= best_t {
                continue;
            }
            let point = origin + direction * t;
            if point.x * point.x + point.z * point.z <= radius * radius + 1.0e-6 {
                best_t = t;
                best_normal = normal;
            }
        }
    }

    if !best_t.is_finite() {
        // Inside-origin: return exit like box/sphere do.
        let inside = origin.y >= -half_height
            && origin.y <= half_height
            && origin.x * origin.x + origin.z * origin.z <= radius * radius;
        if !inside {
            return None;
        }
        let mut exit_t = f32::INFINITY;
        let mut exit_normal = Vec3::ZERO;
        if a > 1.0e-8 {
            let discriminant = b * b - 4.0 * a * c;
            if discriminant >= 0.0 {
                let sqrt = discriminant.sqrt();
                let inv = 0.5 / a;
                for t in [(-b - sqrt) * inv, (-b + sqrt) * inv] {
                    if t < 0.0 || t >= exit_t {
                        continue;
                    }
                    let y = origin.y + direction.y * t;
                    if y >= -half_height - 1.0e-6 && y <= half_height + 1.0e-6 {
                        let point = origin + direction * t;
                        let normal = Vec3::new(point.x, 0.0, point.z).normalize_or_zero();
                        if normal.length_squared() > 0.0 {
                            exit_t = t;
                            exit_normal = normal;
                        }
                    }
                }
            }
        }
        if direction.y.abs() > 1.0e-8 {
            for (cap_y, normal) in [(half_height, Vec3::Y), (-half_height, Vec3::NEG_Y)] {
                let t = (cap_y - origin.y) / direction.y;
                if t < 0.0 || t >= exit_t {
                    continue;
                }
                let point = origin + direction * t;
                if point.x * point.x + point.z * point.z <= radius * radius + 1.0e-6 {
                    exit_t = t;
                    exit_normal = normal;
                }
            }
        }
        if !exit_t.is_finite() {
            return None;
        }
        best_t = exit_t;
        best_normal = exit_normal;
    }

    Some((best_t, rotation * best_normal))
}

fn axis_vector(index: usize) -> Vec3 {
    match index { 0 => Vec3::X, 1 => Vec3::Y, _ => Vec3::Z }
}

/// Integrate and solve one small world slice. Contacts are returned even for
/// overlap-only bodies so callers can dispatch events without special shape
/// logic. A sweep-and-prune broadphase generates candidate pairs.
pub fn step_bodies(bodies: &mut [Body], dt: f32, gravity: Vec3, solver_iterations: u8) -> Vec<Contact> {
    crate::step_world(bodies, &[], dt, gravity, solver_iterations)
}

/// Integrate bodies, then generate contacts with a sweep-and-prune broadphase.
/// An awake mask can skip integration and sleeping-sleeping pairs; a body
/// outside the mask is treated as awake.
pub(crate) fn integrate_and_find_contacts(
    bodies: &mut [Body],
    dt: f32,
    gravity: Vec3,
    roots: &[usize],
    awake: Option<&[bool]>,
) -> Vec<Contact> {
    if !dt.is_finite() || dt <= 0.0 {
        return Vec::new();
    }
    let is_awake = |index: usize| {
        awake.map_or(true, |mask| mask.get(index).copied().unwrap_or(true))
    };
    for (index, body) in bodies.iter_mut().enumerate() {
        if is_awake(index) {
            integrate_body(body, dt, gravity);
        }
    }

    let mut proxies: Vec<_> = bodies
        .iter()
        .enumerate()
        .filter(|(_, body)| body.collision.solve_contacts || body.collision.report_overlaps)
        .map(|(index, body)| (index, body_aabb(body)))
        .collect();
    proxies.sort_by(|a, b| a.1.min.x.total_cmp(&b.1.min.x));

    let mut contacts = Vec::new();
    for i in 0..proxies.len() {
        let (a, bounds_a) = proxies[i];
        for &(b, bounds_b) in proxies.iter().skip(i + 1) {
            if bounds_b.min.x > bounds_a.max.x {
                break;
            }
            if !bounds_a.overlaps(bounds_b) || (a < roots.len() && b < roots.len() && roots[a] == roots[b]) {
                continue;
            }
            if !is_awake(a) && !is_awake(b) {
                continue;
            }
            let group_a = bodies[a].collision.group;
            if group_a != 0 && group_a == bodies[b].collision.group {
                continue;
            }
            if let Some(contact) = contact_pair(&bodies[a], &bodies[b], a, b) {
                if (bodies[a].collision.solve_contacts && bodies[b].collision.solve_contacts)
                    || bodies[a].collision.report_overlaps
                    || bodies[b].collision.report_overlaps
                {
                    contacts.push(contact);
                }
            }
        }
    }

    contacts
}

#[derive(Clone, Copy)]
struct Aabb {
    min: Vec3,
    max: Vec3,
}

impl Aabb {
    fn overlaps(self, other: Self) -> bool {
        self.min.x <= other.max.x && self.max.x >= other.min.x
            && self.min.y <= other.max.y && self.max.y >= other.min.y
            && self.min.z <= other.max.z && self.max.z >= other.min.z
    }
}

fn body_aabb(body: &Body) -> Aabb {
    let extents = match body.shape {
        Chunk::Sphere(sphere) => Vec3::splat(sphere.radius),
        Chunk::Box(shape) => {
            let half = shape.size * 0.5;
            let rotation = body.motion.pose.frame.to_quat();
            let axes = [rotation * Vec3::X, rotation * Vec3::Y, rotation * Vec3::Z];
            axes[0].abs() * half.x + axes[1].abs() * half.y + axes[2].abs() * half.z
        }
        Chunk::Wedge(shape) => {
            // Wedges collide through their bounding-box proxy.
            let half = shape.size * 0.5;
            let rotation = body.motion.pose.frame.to_quat();
            let axes = [rotation * Vec3::X, rotation * Vec3::Y, rotation * Vec3::Z];
            axes[0].abs() * half.x + axes[1].abs() * half.y + axes[2].abs() * half.z
        }
        Chunk::Cylinder(shape) => {
            let half = Vec3::new(shape.radius.abs(), shape.height.abs() * 0.5, shape.radius.abs());
            let rotation = body.motion.pose.frame.to_quat();
            let axes = [rotation * Vec3::X, rotation * Vec3::Y, rotation * Vec3::Z];
            axes[0].abs() * half.x + axes[1].abs() * half.y + axes[2].abs() * half.z
        }
    };
    Aabb { min: body.motion.pose.position - extents, max: body.motion.pose.position + extents }
}

/// Source `Contact::calculateFriction()` from `App/v8world/Contact.cpp`, used
/// when the legacy physical-properties flag is off (the 2016 default). The
/// map's authored `Friction` values flow through here unchanged.
pub(crate) fn source_friction(a: f32, b: f32) -> f32 {
    let a = a.clamp(0.0, 2.0);
    let b = b.clamp(0.0, 2.0);
    if (a <= 1.0 && b <= 1.0) || (a >= 1.0 && b >= 1.0) {
        a.min(b)
    } else {
        a + b - 1.0
    }
}

pub(crate) fn solve_contacts(bodies: &mut [Body], contacts: &mut [Contact]) {
    for contact in contacts {
        if bodies[contact.body_a].collision.solve_contacts && bodies[contact.body_b].collision.solve_contacts {
            let friction = source_friction(
                bodies[contact.body_a].collision.friction,
                bodies[contact.body_b].collision.friction,
            );
            resolve_velocity(bodies, contact, friction);
            crate::clamp_motion(&mut bodies[contact.body_a]);
            crate::clamp_motion(&mut bodies[contact.body_b]);
        }
    }
}

pub(crate) fn correct_contacts(bodies: &mut [Body], contacts: &[Contact]) {
    for contact in contacts {
        if bodies[contact.body_a].collision.solve_contacts && bodies[contact.body_b].collision.solve_contacts {
            correct_positions(bodies, contact);
        }
    }
}

fn cylinder_proxy(cylinder: &CylinderChunk) -> BoxChunk {
    // BoxChunk takes full size, not half-extents.
    BoxChunk::new(Vec3::new(
        cylinder.radius.abs() * 2.0,
        cylinder.height.abs(),
        cylinder.radius.abs() * 2.0,
    ))
}

/// Generate one contact between two supported convex shapes.
pub fn contact_pair(a: &Body, b: &Body, body_a: usize, body_b: usize) -> Option<Contact> {
    let (point, normal, penetration) = match (&a.shape, &b.shape) {
        (Chunk::Sphere(sa), Chunk::Sphere(sb)) => sphere_sphere(sa, a.motion.pose, sb, b.motion.pose)?,
        (Chunk::Sphere(sphere), Chunk::Box(box_shape)) => {
            let (point, box_to_sphere, depth) = sphere_box(sphere, a.motion.pose, box_shape, b.motion.pose)?;
            (point, -box_to_sphere, depth)
        }
        (Chunk::Box(box_shape), Chunk::Sphere(sphere)) => sphere_box(sphere, b.motion.pose, box_shape, a.motion.pose)?,
        (Chunk::Box(ba), Chunk::Box(bb)) => box_box(ba, a.motion.pose, bb, b.motion.pose)?,
        (Chunk::Wedge(w), Chunk::Sphere(sphere)) => {
            let proxy = BoxChunk::new(w.size);
            sphere_box(sphere, b.motion.pose, &proxy, a.motion.pose)?
        }
        (Chunk::Sphere(sphere), Chunk::Wedge(w)) => {
            let proxy = BoxChunk::new(w.size);
            let (point, box_to_sphere, depth) = sphere_box(sphere, a.motion.pose, &proxy, b.motion.pose)?;
            (point, -box_to_sphere, depth)
        }
        (Chunk::Wedge(w), Chunk::Box(box_shape)) => {
            let proxy = BoxChunk::new(w.size);
            box_box(&proxy, a.motion.pose, box_shape, b.motion.pose)?
        }
        (Chunk::Box(box_shape), Chunk::Wedge(w)) => {
            let proxy = BoxChunk::new(w.size);
            box_box(box_shape, a.motion.pose, &proxy, b.motion.pose)?
        }
        (Chunk::Wedge(wa), Chunk::Wedge(wb)) => {
            let proxy_a = BoxChunk::new(wa.size);
            let proxy_b = BoxChunk::new(wb.size);
            box_box(&proxy_a, a.motion.pose, &proxy_b, b.motion.pose)?
        }
        (Chunk::Cylinder(c), Chunk::Sphere(sphere)) => {
            let proxy = cylinder_proxy(c);
            sphere_box(sphere, b.motion.pose, &proxy, a.motion.pose)?
        }
        (Chunk::Sphere(sphere), Chunk::Cylinder(c)) => {
            let proxy = cylinder_proxy(c);
            let (point, box_to_sphere, depth) = sphere_box(sphere, a.motion.pose, &proxy, b.motion.pose)?;
            (point, -box_to_sphere, depth)
        }
        (Chunk::Cylinder(c), Chunk::Box(box_shape)) => {
            let proxy = cylinder_proxy(c);
            box_box(&proxy, a.motion.pose, box_shape, b.motion.pose)?
        }
        (Chunk::Box(box_shape), Chunk::Cylinder(c)) => {
            let proxy = cylinder_proxy(c);
            box_box(box_shape, a.motion.pose, &proxy, b.motion.pose)?
        }
        (Chunk::Cylinder(c), Chunk::Wedge(w)) => {
            let proxy_c = cylinder_proxy(c);
            let proxy_w = BoxChunk::new(w.size);
            box_box(&proxy_c, a.motion.pose, &proxy_w, b.motion.pose)?
        }
        (Chunk::Wedge(w), Chunk::Cylinder(c)) => {
            let proxy_w = BoxChunk::new(w.size);
            let proxy_c = cylinder_proxy(c);
            box_box(&proxy_w, a.motion.pose, &proxy_c, b.motion.pose)?
        }
        (Chunk::Cylinder(ca), Chunk::Cylinder(cb)) => {
            let proxy_a = cylinder_proxy(ca);
            let proxy_b = cylinder_proxy(cb);
            box_box(&proxy_a, a.motion.pose, &proxy_b, b.motion.pose)?
        }
    };
    Some(Contact { body_a, body_b, point, normal, penetration, normal_impulse: 0.0 })
}

fn sphere_sphere(a: &SphereChunk, pose_a: Pose, b: &SphereChunk, pose_b: Pose) -> Option<(Vec3, Vec3, f32)> {
    let delta = pose_b.position - pose_a.position;
    let distance_squared = delta.length_squared();
    let radii = a.radius + b.radius;
    if distance_squared >= radii * radii {
        return None;
    }
    let distance = distance_squared.sqrt();
    let normal = if distance > 1.0e-6 { delta / distance } else { Vec3::Y };
    let point_a = pose_a.position + normal * a.radius;
    let point_b = pose_b.position - normal * b.radius;
    Some(((point_a + point_b) * 0.5, normal, radii - distance))
}

/// Return contact normal from the box toward the sphere.
fn sphere_box(sphere: &SphereChunk, sphere_pose: Pose, shape: &BoxChunk, box_pose: Pose) -> Option<(Vec3, Vec3, f32)> {
    let rotation = box_pose.frame.to_quat();
    let local_center = rotation.conjugate() * (sphere_pose.position - box_pose.position);
    let half = shape.size * 0.5;
    let closest = local_center.clamp(-half, half);
    let delta = local_center - closest;
    let distance_squared = delta.length_squared();
    if distance_squared > sphere.radius * sphere.radius {
        return None;
    }

    let (local_normal, penetration, local_point) = if distance_squared > 1.0e-10 {
        let distance = distance_squared.sqrt();
        (delta / distance, sphere.radius - distance, closest)
    } else {
        let face_distance = half - local_center.abs();
        let axis = if face_distance.x <= face_distance.y && face_distance.x <= face_distance.z {
            0
        } else if face_distance.y <= face_distance.z {
            1
        } else {
            2
        };
        let mut normal = Vec3::ZERO;
        let mut point = local_center;
        let sign = if local_center[axis] >= 0.0 { 1.0 } else { -1.0 };
        normal[axis] = sign;
        point[axis] = half[axis] * sign;
        (normal, sphere.radius + face_distance[axis], point)
    };
    Some((box_pose.position + rotation * local_point, rotation * local_normal, penetration))
}

fn box_box(a: &BoxChunk, pose_a: Pose, b: &BoxChunk, pose_b: Pose) -> Option<(Vec3, Vec3, f32)> {
    let axes_a = box_axes(pose_a);
    let axes_b = box_axes(pose_b);
    let half_a = a.size * 0.5;
    let half_b = b.size * 0.5;
    let delta = pose_b.position - pose_a.position;
    let mut min_overlap = f32::INFINITY;
    let mut best_axis = Vec3::Y;

    for axis in axes_a.iter().chain(axes_b.iter()).copied().chain(
        axes_a.iter().flat_map(|axis_a| axes_b.iter().map(move |axis_b| axis_a.cross(*axis_b))),
    ) {
        let length_squared = axis.length_squared();
        if length_squared < 1.0e-8 {
            continue;
        }
        let axis = axis / length_squared.sqrt();
        let radius_a = projected_radius(half_a, &axes_a, axis);
        let radius_b = projected_radius(half_b, &axes_b, axis);
        let signed_distance = delta.dot(axis);
        let overlap = radius_a + radius_b - signed_distance.abs();
        if overlap <= 0.0 {
            return None;
        }
        if overlap < min_overlap {
            min_overlap = overlap;
            best_axis = if signed_distance >= 0.0 { axis } else { -axis };
        }
    }

    let support_a = box_support(pose_a.position, half_a, &axes_a, best_axis);
    let support_b = box_support(pose_b.position, half_b, &axes_b, -best_axis);
    let mut point = (support_a + support_b) * 0.5;

    // SAT support points can land on unrelated corners of a large box. Clamp
    // the tangent coordinates into the region both boxes actually overlap, so
    // a small part inside a wall gets a contact near the wall, not at some far
    // corner that invents an enormous lever arm.
    let tangent_primary = if best_axis.dot(Vec3::Y).abs() < 0.9 {
        best_axis.cross(Vec3::Y).normalize()
    } else {
        best_axis.cross(Vec3::X).normalize()
    };
    let tangent_secondary = best_axis.cross(tangent_primary).normalize();
    for tangent in [tangent_primary, tangent_secondary] {
        let center_a = pose_a.position.dot(tangent);
        let center_b = pose_b.position.dot(tangent);
        let radius_a = projected_radius(half_a, &axes_a, tangent);
        let radius_b = projected_radius(half_b, &axes_b, tangent);
        let lower = (center_a - radius_a).max(center_b - radius_b);
        let upper = (center_a + radius_a).min(center_b + radius_b);
        // Use the middle of the overlap, not the clamped SAT support point.
        // Clamping a support point that lies far outside the overlap lands on
        // its edge, so a resting box gets its normal impulse at a corner and
        // spins itself apart instead of settling.
        let coordinate = if lower <= upper {
            (lower + upper) * 0.5
        } else {
            (center_a + center_b) * 0.5
        };
        point += tangent * (coordinate - point.dot(tangent));
    }

    Some((point, best_axis, min_overlap))
}

fn box_axes(pose: Pose) -> [Vec3; 3] {
    let rotation = pose.frame.to_quat();
    [rotation * Vec3::X, rotation * Vec3::Y, rotation * Vec3::Z]
}

fn projected_radius(half: Vec3, axes: &[Vec3; 3], axis: Vec3) -> f32 {
    half.x * axis.dot(axes[0]).abs()
        + half.y * axis.dot(axes[1]).abs()
        + half.z * axis.dot(axes[2]).abs()
}

fn box_support(center: Vec3, half: Vec3, axes: &[Vec3; 3], direction: Vec3) -> Vec3 {
    center
        + axes[0] * (if direction.dot(axes[0]) >= 0.0 { half.x } else { -half.x })
        + axes[1] * (if direction.dot(axes[1]) >= 0.0 { half.y } else { -half.y })
        + axes[2] * (if direction.dot(axes[2]) >= 0.0 { half.z } else { -half.z })
}

fn resolve_velocity(bodies: &mut [Body], contact: &mut Contact, friction: f32) {
    let (a, b) = two_mut(bodies, contact.body_a, contact.body_b);
    let inv_mass_sum = a.mass.inverse_mass + b.mass.inverse_mass;
    if inv_mass_sum <= 0.0 {
        return;
    }
    let ra = contact.point - a.mass.world_center_of_mass(a.motion.pose);
    let rb = contact.point - b.mass.world_center_of_mass(b.motion.pose);
    let relative_velocity = b.velocity_at_point(contact.point) - a.velocity_at_point(contact.point);
    let normal_speed = relative_velocity.dot(contact.normal);
    if normal_speed >= 0.0 {
        return;
    }
    let angular_a = a.mass.inverse_inertia_world(a.motion.pose.frame, ra.cross(contact.normal)).cross(ra);
    let angular_b = b.mass.inverse_inertia_world(b.motion.pose.frame, rb.cross(contact.normal)).cross(rb);
    let denominator = inv_mass_sum + contact.normal.dot(angular_a + angular_b);
    if denominator <= 1.0e-8 {
        return;
    }
    let impulse_magnitude = -normal_speed / denominator;
    let impulse = contact.normal * impulse_magnitude;
    a.apply_impulse_at_point(-impulse, contact.point);
    b.apply_impulse_at_point(impulse, contact.point);
    contact.normal_impulse += impulse_magnitude;

    let relative_velocity = b.velocity_at_point(contact.point) - a.velocity_at_point(contact.point);
    let tangent_velocity = relative_velocity - contact.normal * relative_velocity.dot(contact.normal);
    let tangent_length = tangent_velocity.length();
    if tangent_length <= 1.0e-6 {
        return;
    }
    let tangent = tangent_velocity / tangent_length;
    let tangent_a = a.mass.inverse_inertia_world(a.motion.pose.frame, ra.cross(tangent)).cross(ra);
    let tangent_b = b.mass.inverse_inertia_world(b.motion.pose.frame, rb.cross(tangent)).cross(rb);
    let tangent_denominator = inv_mass_sum + tangent.dot(tangent_a + tangent_b);
    if tangent_denominator <= 1.0e-8 {
        return;
    }
    let friction_magnitude = (-relative_velocity.dot(tangent) / tangent_denominator)
        .clamp(-impulse_magnitude * friction, impulse_magnitude * friction);
    let friction_impulse = tangent * friction_magnitude;
    a.apply_impulse_at_point(-friction_impulse, contact.point);
    b.apply_impulse_at_point(friction_impulse, contact.point);
}

fn correct_positions(bodies: &mut [Body], contact: &Contact) {
    let (a, b) = two_mut(bodies, contact.body_a, contact.body_b);
    let inv_mass_sum = a.mass.inverse_mass + b.mass.inverse_mass;
    if inv_mass_sum <= 0.0 {
        return;
    }
    let correction = contact.normal * ((contact.penetration - 0.005).max(0.0) * 0.65 / inv_mass_sum);
    a.motion.pose.position -= correction * a.mass.inverse_mass;
    b.motion.pose.position += correction * b.mass.inverse_mass;
}

fn two_mut<T>(items: &mut [T], first: usize, second: usize) -> (&mut T, &mut T) {
    debug_assert_ne!(first, second);
    if first < second {
        let (left, right) = items.split_at_mut(second);
        (&mut left[first], &mut right[0])
    } else {
        let (left, right) = items.split_at_mut(first);
        (&mut right[0], &mut left[second])
    }
}

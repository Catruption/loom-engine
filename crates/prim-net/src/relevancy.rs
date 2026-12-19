//! Spatial interest management as data.
//!
//! `RelevancyIndex` is a uniform-grid broadphase over entity positions. It
//! stores cells, not transforms: narrowphase distance tests read the caller's
//! `ComponentStore<Pose>`, so there is no second copy of world state to keep
//! in sync. `RelevancyView` turns a per-tick query into enter/leave deltas for
//! one connection.
//!
//! This is simulation data, not transport. It does not pick an authority,
//! serialize a packet, or know what a player is.

use std::collections::{HashMap, HashSet};

use prim_core::{ComponentStore, Entity};
use prim_math::{Pose, Vec3};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Cell(i32, i32, i32);

fn entity_key(entity: Entity) -> (u32, u32) {
    (entity.index(), entity.generation())
}

/// Floor to a grid coordinate without panicking on infinities or huge values.
/// Non-finite inputs land in cell 0; the narrowphase still rejects them.
fn cell_coord(value: f64) -> i32 {
    if !value.is_finite() {
        return 0;
    }
    value.floor().clamp(i32::MIN as f64, i32::MAX as f64) as i32
}

fn empty_radius(radius: f32) -> bool {
    radius.is_nan() || radius < 0.0
}

fn axis_span(min: i32, max: i32) -> u64 {
    (i64::from(max) - i64::from(min) + 1) as u64
}

/// Uniform-grid broadphase keyed by generational entity handles.
///
/// Reusing an entity index with a new generation replaces the old handle, so
/// stale handles never see or remove the new entity's cell.
#[derive(Debug)]
pub struct RelevancyIndex {
    cell_size: f32,
    cells: HashMap<Cell, HashSet<Entity>>,
    located: HashMap<u32, (Entity, Cell)>,
}

impl RelevancyIndex {
    /// `cell_size` must be positive and finite. A good starting value is the
    /// typical view radius; cells much smaller than the query radius make
    /// queries walk many mostly-empty cells.
    pub fn new(cell_size: f32) -> Self {
        assert!(
            cell_size.is_finite() && cell_size > 0.0,
            "relevancy cell size must be positive and finite"
        );
        Self {
            cell_size,
            cells: HashMap::new(),
            located: HashMap::new(),
        }
    }

    pub fn cell_size(&self) -> f32 {
        self.cell_size
    }

    pub fn len(&self) -> usize {
        self.located.len()
    }

    pub fn is_empty(&self) -> bool {
        self.located.is_empty()
    }

    fn cell(&self, position: Vec3) -> Cell {
        let size = f64::from(self.cell_size);
        Cell(
            cell_coord(f64::from(position.x) / size),
            cell_coord(f64::from(position.y) / size),
            cell_coord(f64::from(position.z) / size),
        )
    }

    fn remove_from_cell(&mut self, cell: Cell, entity: Entity) {
        let mut now_empty = false;
        if let Some(entities) = self.cells.get_mut(&cell) {
            entities.remove(&entity);
            now_empty = entities.is_empty();
        }
        if now_empty {
            self.cells.remove(&cell);
        }
    }

    /// Insert or move an entity. Returns the previous handle at that entity
    /// index, which differs from `entity` when an index was recycled.
    pub fn insert(&mut self, entity: Entity, position: Vec3) -> Option<Entity> {
        let cell = self.cell(position);
        let previous = self.located.insert(entity.index(), (entity, cell));
        if let Some((old_entity, old_cell)) = previous {
            self.remove_from_cell(old_cell, old_entity);
        }
        self.cells.entry(cell).or_default().insert(entity);
        previous.map(|(old_entity, _)| old_entity)
    }

    /// Remove by exact generational handle. A stale handle fails without
    /// disturbing the live entity that reused its index.
    pub fn remove(&mut self, entity: Entity) -> bool {
        if !self.contains(entity) {
            return false;
        }
        let (_, cell) = self
            .located
            .remove(&entity.index())
            .expect("contains checked the handle");
        self.remove_from_cell(cell, entity);
        true
    }

    pub fn contains(&self, entity: Entity) -> bool {
        self.located.get(&entity.index()).map_or(false, |(e, _)| *e == entity)
    }

    /// Clear and rebuild from a pose store. The store stays the source of
    /// truth; the index only holds cell membership.
    pub fn rebuild(&mut self, poses: &ComponentStore<Pose>) {
        self.cells.clear();
        self.located.clear();
        for (entity, pose) in poses.iter() {
            self.insert(entity, pose.position);
        }
    }

    fn bounds(&self, center: Vec3, radius: f32) -> (Cell, Cell) {
        let size = f64::from(self.cell_size);
        let (x, y, z) = (
            f64::from(center.x),
            f64::from(center.y),
            f64::from(center.z),
        );
        let r = f64::from(radius);
        (
            Cell(
                cell_coord((x - r) / size),
                cell_coord((y - r) / size),
                cell_coord((z - r) / size),
            ),
            Cell(
                cell_coord((x + r) / size),
                cell_coord((y + r) / size),
                cell_coord((z + r) / size),
            ),
        )
    }

    /// Broadphase candidates whose *cells* overlap the query sphere. This
    /// deliberately includes false positives; use `query` for exact results.
    /// Replaces the contents of `out`.
    pub fn candidates(&self, center: Vec3, radius: f32, out: &mut Vec<Entity>) {
        out.clear();
        if empty_radius(radius) {
            return;
        }
        if radius.is_infinite() {
            out.extend(self.located.values().map(|(entity, _)| *entity));
            return;
        }

        let (min, max) = self.bounds(center, radius);
        let cells_in_range = u128::from(axis_span(min.0, max.0))
            * u128::from(axis_span(min.1, max.1))
            * u128::from(axis_span(min.2, max.2));
        if cells_in_range > self.located.len() as u128 {
            // Walking empty cells costs more than visiting every occupant.
            out.extend(self.located.values().map(|(entity, _)| *entity));
            return;
        }

        for x in min.0..=max.0 {
            for y in min.1..=max.1 {
                for z in min.2..=max.2 {
                    if let Some(entities) = self.cells.get(&Cell(x, y, z)) {
                        out.extend(entities.iter().copied());
                    }
                }
            }
        }
    }

    /// Exact query: broadphase by cell, narrowphase against `poses`, then a
    /// stable order by generational handle for deterministic replication.
    /// Entities indexed without a pose are skipped.
    pub fn query(
        &self,
        center: Vec3,
        radius: f32,
        poses: &ComponentStore<Pose>,
    ) -> Vec<Entity> {
        if empty_radius(radius) {
            return Vec::new();
        }
        let mut out = Vec::new();
        self.candidates(center, radius, &mut out);
        let radius_squared = if radius.is_infinite() {
            f32::INFINITY
        } else {
            radius * radius
        };
        out.retain(|entity| {
            poses
                .get(*entity)
                .map_or(false, |pose| (pose.position - center).length_squared() <= radius_squared)
        });
        out.sort_unstable_by_key(|&entity| entity_key(entity));
        out
    }
}

/// One connection's view of the world. `refresh` returns what entered and
/// left since the last refresh, which is the delete/create stream a server
/// needs before sending per-tick state updates.
#[derive(Debug)]
pub struct RelevancyView {
    radius: f32,
    visible: HashSet<Entity>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ViewDelta {
    pub entered: Vec<Entity>,
    pub left: Vec<Entity>,
}

impl RelevancyView {
    /// A negative or NaN radius means the view sees nothing (same as `query`).
    pub fn new(radius: f32) -> Self {
        Self {
            radius,
            visible: HashSet::new(),
        }
    }

    pub fn radius(&self) -> f32 {
        self.radius
    }

    pub fn set_radius(&mut self, radius: f32) {
        self.radius = radius;
    }

    pub fn len(&self) -> usize {
        self.visible.len()
    }

    pub fn is_empty(&self) -> bool {
        self.visible.is_empty()
    }

    pub fn contains(&self, entity: Entity) -> bool {
        self.visible.contains(&entity)
    }

    pub fn iter(&self) -> impl Iterator<Item = Entity> + '_ {
        self.visible.iter().copied()
    }

    pub fn clear(&mut self) {
        self.visible.clear();
    }

    /// Recompute membership at `center`. Both delta lists are sorted by
    /// generational handle. Entities removed from the index or missing a pose
    /// are reported in `left`.
    pub fn refresh(
        &mut self,
        center: Vec3,
        index: &RelevancyIndex,
        poses: &ComponentStore<Pose>,
    ) -> ViewDelta {
        let current = if empty_radius(self.radius) {
            Vec::new()
        } else {
            index.query(center, self.radius, poses)
        };
        let next: HashSet<Entity> = current.iter().copied().collect();
        let mut entered: Vec<Entity> = next
            .iter()
            .copied()
            .filter(|entity| !self.visible.contains(entity))
            .collect();
        let mut left: Vec<Entity> = self
            .visible
            .iter()
            .copied()
            .filter(|entity| !next.contains(entity))
            .collect();
        entered.sort_unstable_by_key(|&entity| entity_key(entity));
        left.sort_unstable_by_key(|&entity| entity_key(entity));
        self.visible = next;
        ViewDelta { entered, left }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use prim_core::EntityAllocator;
    use prim_math::Frame;

    fn pose(x: f32, y: f32, z: f32) -> Pose {
        Pose::new(Vec3::new(x, y, z), Frame::IDENTITY)
    }

    #[test]
    fn cell_size_must_be_positive() {
        assert!(std::panic::catch_unwind(|| RelevancyIndex::new(0.0)).is_err());
        let index = RelevancyIndex::new(16.0);
        assert_eq!(index.cell_size(), 16.0);
        assert!(index.is_empty());
    }

    #[test]
    fn cells_partition_space_including_negative_coordinates() {
        let mut allocator = EntityAllocator::new();
        let mut index = RelevancyIndex::new(16.0);
        let a = allocator.spawn();
        let b = allocator.spawn();
        let c = allocator.spawn();

        index.insert(a, Vec3::new(0.0, 0.0, 0.0));
        index.insert(b, Vec3::new(10.0, 0.0, 0.0));
        index.insert(c, Vec3::new(-1.0, 0.0, 0.0));

        assert_eq!(index.located[&a.index()].1, index.located[&b.index()].1);
        assert_ne!(index.located[&a.index()].1, index.located[&c.index()].1);
        assert_eq!(index.len(), 3);
    }

    #[test]
    fn insert_moves_between_cells_and_reports_recycled_handle() {
        let mut allocator = EntityAllocator::new();
        let mut index = RelevancyIndex::new(16.0);
        let entity = allocator.spawn();

        index.insert(entity, Vec3::ZERO);
        let start = index.located[&entity.index()].1;
        assert_eq!(index.insert(entity, Vec3::new(100.0, 0.0, 0.0)), Some(entity));
        assert_ne!(index.located[&entity.index()].1, start);

        assert!(index.remove(entity));
        assert!(!index.remove(entity));
        assert!(index.is_empty());

        let recycled = allocator.spawn();
        index.insert(recycled, Vec3::ZERO);
        assert!(allocator.despawn(recycled));
        let fresh = allocator.spawn();
        assert_ne!(fresh, recycled);
        index.insert(fresh, Vec3::ZERO);
        assert!(!index.remove(recycled));
        assert!(index.contains(fresh));
    }

    #[test]
    fn query_narrowphases_against_pose_store_and_sorts() {
        let mut allocator = EntityAllocator::new();
        let mut index = RelevancyIndex::new(16.0);
        let mut poses = ComponentStore::new();
        let near = allocator.spawn();
        let edge = allocator.spawn();
        let far = allocator.spawn();
        let unposed = allocator.spawn();

        poses.insert(near, pose(3.0, 0.0, 0.0));
        poses.insert(edge, pose(0.0, 0.0, 8.0));
        poses.insert(far, pose(0.0, 0.0, 20.0));
        index.rebuild(&poses);
        index.insert(unposed, Vec3::ZERO);

        let found = index.query(Vec3::ZERO, 8.0, &poses);
        assert_eq!(found, vec![near, edge]);
        assert!(!found.contains(&far));
        assert!(!found.contains(&unposed));
    }

    #[test]
    fn query_handles_zero_negative_and_infinite_radius() {
        let mut allocator = EntityAllocator::new();
        let mut index = RelevancyIndex::new(16.0);
        let mut poses = ComponentStore::new();
        let at_origin = allocator.spawn();
        let away = allocator.spawn();
        poses.insert(at_origin, pose(0.0, 0.0, 0.0));
        poses.insert(away, pose(4.0, 0.0, 0.0));
        index.rebuild(&poses);

        assert_eq!(index.query(Vec3::ZERO, -1.0, &poses), Vec::new());
        assert_eq!(index.query(Vec3::ZERO, 0.0, &poses), vec![at_origin]);
        assert_eq!(index.query(Vec3::ZERO, f32::INFINITY, &poses).len(), 2);
    }

    #[test]
    fn view_reports_enter_and_leave_on_movement() {
        let mut allocator = EntityAllocator::new();
        let mut index = RelevancyIndex::new(16.0);
        let mut poses = ComponentStore::new();
        let target = allocator.spawn();
        poses.insert(target, pose(20.0, 0.0, 0.0));
        index.rebuild(&poses);

        let mut view = RelevancyView::new(8.0);
        let first = view.refresh(Vec3::ZERO, &index, &poses);
        assert!(first.entered.is_empty());
        assert!(first.left.is_empty());

        let entered = view.refresh(Vec3::new(15.0, 0.0, 0.0), &index, &poses);
        assert_eq!(entered.entered, vec![target]);
        assert!(entered.left.is_empty());

        let stable = view.refresh(Vec3::new(15.0, 0.0, 0.0), &index, &poses);
        assert_eq!(stable, ViewDelta::default());
        assert!(view.contains(target));

        let left = view.refresh(Vec3::ZERO, &index, &poses);
        assert!(left.entered.is_empty());
        assert_eq!(left.left, vec![target]);
        assert!(!view.contains(target));
    }

    #[test]
    fn view_reports_leave_for_despawned_entities() {
        let mut allocator = EntityAllocator::new();
        let mut index = RelevancyIndex::new(16.0);
        let mut poses = ComponentStore::new();
        let target = allocator.spawn();
        poses.insert(target, pose(2.0, 0.0, 0.0));
        index.rebuild(&poses);

        let mut view = RelevancyView::new(8.0);
        assert_eq!(view.refresh(Vec3::ZERO, &index, &poses).entered, vec![target]);

        assert!(index.remove(target));
        poses.remove(target);
        let delta = view.refresh(Vec3::ZERO, &index, &poses);
        assert_eq!(delta.left, vec![target]);
        assert!(view.is_empty());
    }

    #[test]
    fn radius_change_drops_outside_entities() {
        let mut allocator = EntityAllocator::new();
        let mut index = RelevancyIndex::new(16.0);
        let mut poses = ComponentStore::new();
        let near = allocator.spawn();
        let mid = allocator.spawn();
        poses.insert(near, pose(2.0, 0.0, 0.0));
        poses.insert(mid, pose(9.0, 0.0, 0.0));
        index.rebuild(&poses);

        let mut view = RelevancyView::new(10.0);
        assert_eq!(view.refresh(Vec3::ZERO, &index, &poses).entered.len(), 2);
        view.set_radius(5.0);
        let delta = view.refresh(Vec3::ZERO, &index, &poses);
        assert_eq!(delta.left, vec![mid]);
        assert!(view.contains(near));
    }

    #[test]
    fn invalid_view_radius_sees_nothing() {
        let mut allocator = EntityAllocator::new();
        let mut index = RelevancyIndex::new(16.0);
        let mut poses = ComponentStore::new();
        let target = allocator.spawn();
        poses.insert(target, pose(2.0, 0.0, 0.0));
        index.rebuild(&poses);

        let mut view = RelevancyView::new(-1.0);
        let empty = view.refresh(Vec3::ZERO, &index, &poses);
        assert!(empty.entered.is_empty());
        assert!(view.is_empty());

        view.set_radius(8.0);
        assert_eq!(view.refresh(Vec3::ZERO, &index, &poses).entered, vec![target]);
        view.set_radius(f32::NAN);
        assert_eq!(view.refresh(Vec3::ZERO, &index, &poses).left, vec![target]);
        assert!(view.is_empty());
    }

    #[test]
    fn huge_radius_falls_back_to_all_occupants() {
        let mut allocator = EntityAllocator::new();
        let mut index = RelevancyIndex::new(1.0);
        let mut poses = ComponentStore::new();
        let a = allocator.spawn();
        let b = allocator.spawn();
        poses.insert(a, pose(0.0, 0.0, 0.0));
        poses.insert(b, pose(1000.0, 0.0, 0.0));
        index.rebuild(&poses);

        let mut candidates = Vec::new();
        index.candidates(Vec3::ZERO, f32::MAX, &mut candidates);
        assert_eq!(candidates.len(), 2);
        assert_eq!(index.query(Vec3::ZERO, f32::MAX, &poses).len(), 2);
    }
}

use crate::Entity;

/// Sparse-set storage for one component type.
///
/// O(1) insert/get/remove. Iteration is over a contiguous `Vec`,
/// which is the whole point: components of the same type live
/// next to each other in memory.
///
/// Stores are keyed by the complete generational entity handle. The owning
/// world should remove components when an entity despawns; if an index is
/// reused first, an old generation still cannot see or remove the new value.
pub struct ComponentStore<T> {
    /// entity index -> dense index
    sparse: Vec<Option<u32>>,
    /// packed components
    dense: Vec<T>,
    /// parallel to dense: which entity owns each component
    entities: Vec<Entity>,
}

impl<T> ComponentStore<T> {
    pub fn new() -> Self {
        Self { sparse: Vec::new(), dense: Vec::new(), entities: Vec::new() }
    }

    pub fn insert(&mut self, entity: Entity, value: T) -> Option<T> {
        let index = entity.index() as usize;
        if index >= self.sparse.len() {
            self.sparse.resize(index + 1, None);
        }
        if let Some(&dense_idx) = self.sparse[index].as_ref() {
            let dense_idx = dense_idx as usize;
            if self.entities[dense_idx] == entity {
                Some(std::mem::replace(&mut self.dense[dense_idx], value))
            } else {
                // The index was recycled with a new generation. Replace the
                // stale slot, but report no previous value for this entity.
                self.dense[dense_idx] = value;
                self.entities[dense_idx] = entity;
                None
            }
        } else {
            let dense_idx = self.dense.len() as u32;
            self.sparse[index] = Some(dense_idx);
            self.dense.push(value);
            self.entities.push(entity);
            None
        }
    }

    pub fn get(&self, entity: Entity) -> Option<&T> {
        let index = entity.index() as usize;
        let dense_idx = (*self.sparse.get(index)?)?;
        let dense_idx = dense_idx as usize;
        (self.entities.get(dense_idx) == Some(&entity)).then(|| &self.dense[dense_idx])
    }

    pub fn get_mut(&mut self, entity: Entity) -> Option<&mut T> {
        let index = entity.index() as usize;
        let dense_idx = (*self.sparse.get(index)?)?;
        let dense_idx = dense_idx as usize;
        if self.entities.get(dense_idx) != Some(&entity) {
            return None;
        }
        Some(&mut self.dense[dense_idx])
    }

    pub fn remove(&mut self, entity: Entity) -> Option<T> {
        let index = entity.index() as usize;
        let dense_idx = (*self.sparse.get(index)?)?;
        let di = dense_idx as usize;
        if self.entities.get(di) != Some(&entity) {
            return None;
        }
        self.sparse[index] = None;
        let value = self.dense.swap_remove(di);
        self.entities.swap_remove(di);
        // The swap_remove moved the last element into `di`. Fix its
        // sparse entry to point at its new dense index.
        if di < self.entities.len() {
            let moved = self.entities[di];
            self.sparse[moved.index() as usize] = Some(di as u32);
        }
        Some(value)
    }

    pub fn contains(&self, entity: Entity) -> bool {
        self.get(entity).is_some()
    }

    pub fn len(&self) -> usize { self.dense.len() }
    pub fn is_empty(&self) -> bool { self.dense.is_empty() }

    pub fn iter(&self) -> impl Iterator<Item = (Entity, &T)> {
        self.entities.iter().copied().zip(self.dense.iter())
    }

    pub fn iter_mut(&mut self) -> impl Iterator<Item = (Entity, &mut T)> {
        self.entities.iter().copied().zip(self.dense.iter_mut())
    }

    pub fn entities(&self) -> &[Entity] { &self.entities }
}

impl<T> Default for ComponentStore<T> {
    fn default() -> Self { Self::new() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::EntityAllocator;

    #[test]
    fn insert_get_remove_roundtrip() {
        let mut a = EntityAllocator::new();
        let mut s: ComponentStore<i32> = ComponentStore::new();
        let e = a.spawn();
        assert!(s.insert(e, 42).is_none());
        assert_eq!(s.get(e), Some(&42));
        assert_eq!(s.len(), 1);
        assert_eq!(s.remove(e), Some(42));
        assert_eq!(s.get(e), None);
        assert!(s.is_empty());
    }

    #[test]
    fn insert_overwrites_returns_old() {
        let mut a = EntityAllocator::new();
        let mut s: ComponentStore<i32> = ComponentStore::new();
        let e = a.spawn();
        s.insert(e, 1);
        assert_eq!(s.insert(e, 2), Some(1));
        assert_eq!(s.get(e), Some(&2));
        assert_eq!(s.len(), 1);
    }

    #[test]
    fn swap_remove_fixes_moved_entity() {
        let mut a = EntityAllocator::new();
        let mut s: ComponentStore<i32> = ComponentStore::new();
        let e1 = a.spawn();
        let e2 = a.spawn();
        let e3 = a.spawn();
        s.insert(e1, 10);
        s.insert(e2, 20);
        s.insert(e3, 30);
        // Remove the middle one. e3 should get moved into its slot.
        s.remove(e2);
        assert_eq!(s.get(e1), Some(&10));
        assert_eq!(s.get(e3), Some(&30));
        assert_eq!(s.get(e2), None);
        assert_eq!(s.len(), 2);
    }

    #[test]
    fn iteration_is_contiguous() {
        let mut a = EntityAllocator::new();
        let mut s: ComponentStore<i32> = ComponentStore::new();
        for i in 0..5 {
            s.insert(a.spawn(), i);
        }
        let collected: Vec<i32> = s.iter().map(|(_, v)| *v).collect();
        assert_eq!(collected, vec![0, 1, 2, 3, 4]);
    }
}

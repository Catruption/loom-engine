/// A generational handle. 8 bytes. Never dereference a stale entity:
/// `is_alive` on the allocator is the check.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Entity {
    pub(crate) index: u32,
    pub(crate) generation: u32,
}

impl Entity {
    pub fn index(self) -> u32 { self.index }
    pub fn generation(self) -> u32 { self.generation }

    /// Rebuild a handle from storage or a decoded packet. This does not prove
    /// the handle is live: check it with `EntityAllocator::is_alive` before
    /// using it in a world. Rejecting stale generations is the point of the
    /// generation field, not of this constructor.
    pub const fn from_parts(index: u32, generation: u32) -> Self {
        Self { index, generation }
    }
}

/// Spawns entities with unique (index, generation) pairs.
///
/// Freed indices are reused with a bumped generation, so a stale
/// `Entity` from before the despawn will fail `is_alive`.
pub struct EntityAllocator {
    generations: Vec<u32>,
    free: Vec<u32>,
    len: usize,
}

impl EntityAllocator {
    pub fn new() -> Self {
        Self { generations: Vec::new(), free: Vec::new(), len: 0 }
    }

    pub fn spawn(&mut self) -> Entity {
        if let Some(index) = self.free.pop() {
            self.len += 1;
            Entity {
                index,
                generation: self.generations[index as usize],
            }
        } else {
            let index = self.generations.len() as u32;
            self.generations.push(1);
            self.len += 1;
            Entity { index, generation: 1 }
        }
    }

    pub fn despawn(&mut self, entity: Entity) -> bool {
        if !self.is_alive(entity) {
            return false;
        }
        // Bump on despawn so the old handle is invalid *immediately*,
        // not just after the index is reused.
        self.generations[entity.index as usize] += 1;
        self.free.push(entity.index);
        self.len -= 1;
        true
    }

    pub fn is_alive(&self, entity: Entity) -> bool {
        self.generations.get(entity.index as usize) == Some(&entity.generation)
    }

    pub fn len(&self) -> usize { self.len }
    pub fn is_empty(&self) -> bool { self.len == 0 }
}

impl Default for EntityAllocator {
    fn default() -> Self { Self::new() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spawn_returns_unique_handles() {
        let mut a = EntityAllocator::new();
        let e1 = a.spawn();
        let e2 = a.spawn();
        let e3 = a.spawn();
        assert_ne!(e1, e2);
        assert_ne!(e2, e3);
        assert_eq!(a.len(), 3);
    }

    #[test]
    fn despawn_invalidates_handle() {
        let mut a = EntityAllocator::new();
        let e = a.spawn();
        assert!(a.is_alive(e));
        assert!(a.despawn(e));
        assert!(!a.is_alive(e));
    }

    #[test]
    fn reuse_bumps_generation() {
        let mut a = EntityAllocator::new();
        let e1 = a.spawn();
        let idx1 = e1.index();
        a.despawn(e1);
        let e2 = a.spawn();
        assert_eq!(e2.index(), idx1);
        assert_ne!(e2.generation(), e1.generation());
        assert!(!a.is_alive(e1));
        assert!(a.is_alive(e2));
    }
}

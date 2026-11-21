use std::collections::HashMap;

/// Opaque handle to an open lifecycle.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LifecycleId(pub(crate) u64);

struct Lifecycle {
    parent: Option<LifecycleId>,
    children: Vec<LifecycleId>,
    cleanups: Vec<Box<dyn FnOnce()>>,
    closed: bool,
}

/// The structural cleanup primitive.
///
/// A lifecycle owns cleanups. When it closes, its cleanups run and
/// its children close recursively. This is the "everything dies with
/// its owner" model that the whole engine uses — connections,
/// timers, animation tracks, cloned assets, everything.
///
/// This is what makes the "stuck in cutscene" bug impossible: the
/// cutscene opens a lifecycle, registers its cleanups, and when the
/// cutscene ends (or is cancelled, or errors), the lifecycle closes
/// and the cleanups run. No flag to forget to clear.
pub struct LifecycleStore {
    next: u64,
    lifecycles: HashMap<LifecycleId, Lifecycle>,
}

impl LifecycleStore {
    pub fn new() -> Self {
        Self { next: 1, lifecycles: HashMap::new() }
    }

    /// Open a new lifecycle. Optionally parent it to another.
    pub fn open(&mut self, parent: Option<LifecycleId>) -> LifecycleId {
        let id = LifecycleId(self.next);
        self.next += 1;
        self.lifecycles.insert(id, Lifecycle {
            parent,
            children: Vec::new(),
            cleanups: Vec::new(),
            closed: false,
        });
        if let Some(p) = parent {
            if let Some(p_lc) = self.lifecycles.get_mut(&p) {
                p_lc.children.push(id);
            }
        }
        id
    }

    /// Register a cleanup with a lifecycle.
    ///
    /// If the lifecycle is already closed (or doesn't exist), the
    /// cleanup runs immediately. This means you never leak a cleanup
    /// by registering too late.
    pub fn on_close(&mut self, id: LifecycleId, cleanup: Box<dyn FnOnce()>) {
        match self.lifecycles.get_mut(&id) {
            Some(lc) if !lc.closed => lc.cleanups.push(cleanup),
            _ => cleanup(),
        }
    }

    /// Close a lifecycle. Runs its cleanups in reverse insertion order,
    /// then closes its children recursively.
    pub fn close(&mut self, id: LifecycleId) {
        let children: Vec<LifecycleId> = match self.lifecycles.get(&id) {
            Some(lc) => lc.children.clone(),
            None => return,
        };
        for child in children {
            self.close(child);
        }
        if let Some(mut lc) = self.lifecycles.remove(&id) {
            lc.closed = true;
            for cleanup in lc.cleanups.drain(..).rev() {
                cleanup();
            }
            if let Some(p) = lc.parent {
                if let Some(p_lc) = self.lifecycles.get_mut(&p) {
                    p_lc.children.retain(|c| *c != id);
                }
            }
        }
    }

    pub fn is_open(&self, id: LifecycleId) -> bool {
        self.lifecycles.get(&id).map_or(false, |lc| !lc.closed)
    }
}

impl Default for LifecycleStore {
    fn default() -> Self { Self::new() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::rc::Rc;

    #[test]
    fn close_runs_cleanups() {
        let mut store = LifecycleStore::new();
        let id = store.open(None);
        let hit = Rc::new(Cell::new(false));
        let h = hit.clone();
        store.on_close(id, Box::new(move || h.set(true)));
        assert!(!hit.get());
        store.close(id);
        assert!(hit.get());
    }

    #[test]
    fn close_cascades_to_children() {
        let mut store = LifecycleStore::new();
        let parent = store.open(None);
        let child = store.open(Some(parent));
        let hit = Rc::new(Cell::new(false));
        let h = hit.clone();
        store.on_close(child, Box::new(move || h.set(true)));
        store.close(parent);
        assert!(hit.get());
        assert!(!store.is_open(parent));
        assert!(!store.is_open(child));
    }

    #[test]
    fn late_registration_runs_immediately() {
        let mut store = LifecycleStore::new();
        let id = store.open(None);
        store.close(id);
        let hit = Rc::new(Cell::new(false));
        let h = hit.clone();
        store.on_close(id, Box::new(move || h.set(true)));
        assert!(hit.get());
    }

    #[test]
    fn cleanups_run_in_reverse_order() {
        let mut store = LifecycleStore::new();
        let id = store.open(None);
        let order = Rc::new(std::cell::RefCell::new(Vec::new()));
        for n in 0..3 {
            let o = order.clone();
            store.on_close(id, Box::new(move || o.borrow_mut().push(n)));
        }
        store.close(id);
        assert_eq!(*order.borrow(), vec![2, 1, 0]);
    }
}
use crate::Entity;
use std::collections::{BTreeMap, HashMap};

/// Stable identity for one relationship between entities.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RelationId(u64);

impl RelationId {
    /// Rebuild an identity from storage or a decoded packet. Like
    /// `Entity::from_parts`, this does not prove the relation is live.
    pub const fn new(value: u64) -> Self {
        Self(value)
    }

    pub fn value(self) -> u64 {
        self.0
    }
}

/// A directed link with caller-defined data.
///
/// `source` and `target` describe endpoint roles; they do not imply a
/// particular transform, physics rule, ownership policy, or class. A payload
/// in another crate can represent a weld, grip, controller link, or any other
/// relationship without adding a special entity type here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Relation<T> {
    pub id: RelationId,
    pub source: Entity,
    pub target: Entity,
    pub data: T,
}

impl<T> Relation<T> {
    pub fn connects(&self, a: Entity, b: Entity) -> bool {
        (self.source == a && self.target == b) || (self.source == b && self.target == a)
    }

    pub fn other(&self, endpoint: Entity) -> Option<Entity> {
        if self.source == endpoint {
            Some(self.target)
        } else if self.target == endpoint {
            Some(self.source)
        } else {
            None
        }
    }
}

/// Stores relationships independently from the entities they connect.
///
/// Payload `T` is defined by the owning subsystem. This store only maintains
/// identity, direction, and endpoint lookup, so the core does not need separate
/// classes for welds, attachments, seats, or ownership links. Entity removal
/// code should call `remove_for` before releasing an entity handle.
pub struct RelationStore<T> {
    next_id: u64,
    relations: BTreeMap<RelationId, Relation<T>>,
    incident: HashMap<Entity, Vec<RelationId>>,
}

impl<T> RelationStore<T> {
    pub fn new() -> Self {
        Self {
            next_id: 1,
            relations: BTreeMap::new(),
            incident: HashMap::new(),
        }
    }

    pub fn insert(&mut self, source: Entity, target: Entity, data: T) -> RelationId {
        let id = RelationId(self.next_id);
        self.next_id = self
            .next_id
            .checked_add(1)
            .expect("relation ID space exhausted");

        self.relations.insert(
            id,
            Relation {
                id,
                source,
                target,
                data,
            },
        );
        self.incident.entry(source).or_default().push(id);
        if target != source {
            self.incident.entry(target).or_default().push(id);
        }
        id
    }

    pub fn get(&self, id: RelationId) -> Option<&Relation<T>> {
        self.relations.get(&id)
    }

    pub fn get_mut(&mut self, id: RelationId) -> Option<&mut Relation<T>> {
        self.relations.get_mut(&id)
    }

    pub fn remove(&mut self, id: RelationId) -> Option<Relation<T>> {
        let relation = self.relations.remove(&id)?;
        self.unlink(relation.source, id);
        if relation.target != relation.source {
            self.unlink(relation.target, id);
        }
        Some(relation)
    }

    /// Remove all links incident to an entity, returning their payloads.
    pub fn remove_for(&mut self, entity: Entity) -> Vec<Relation<T>> {
        let ids = self.incident.get(&entity).cloned().unwrap_or_default();
        ids.into_iter().filter_map(|id| self.remove(id)).collect()
    }

    pub fn for_entity(&self, entity: Entity) -> impl Iterator<Item = &Relation<T>> {
        self.incident
            .get(&entity)
            .into_iter()
            .flat_map(|ids| ids.iter())
            .filter_map(move |id| self.relations.get(id))
    }

    pub fn between(&self, a: Entity, b: Entity) -> impl Iterator<Item = &Relation<T>> {
        self.for_entity(a).filter(move |relation| relation.connects(a, b))
    }

    pub fn iter(&self) -> impl Iterator<Item = &Relation<T>> {
        // BTreeMap keeps traversal deterministic by insertion ID.
        self.relations.values()
    }

    pub fn len(&self) -> usize {
        self.relations.len()
    }

    pub fn is_empty(&self) -> bool {
        self.relations.is_empty()
    }

    fn unlink(&mut self, entity: Entity, id: RelationId) {
        let remove_endpoint = if let Some(ids) = self.incident.get_mut(&entity) {
            ids.retain(|candidate| *candidate != id);
            ids.is_empty()
        } else {
            false
        };
        if remove_endpoint {
            self.incident.remove(&entity);
        }
    }
}

impl<T> Default for RelationStore<T> {
    fn default() -> Self {
        Self::new()
    }
}

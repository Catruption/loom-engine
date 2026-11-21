//! The core primitives. Zero dependencies.
//!
//! - `Tick` / `TimeBase` — the fixed simulation rate
//! - `Entity` / `EntityAllocator` — identity
//! - `ComponentStore<T>` — typed storage
//! - `RelationStore<T>` — data attached to links between entities
//! - `Lifecycle` / `LifecycleStore` — structural cleanup
//!
//! Everything here is data. Everything here is a primitive. There is
//! no World, no System, no Schedule — those are compositions built
//! on top of these pieces, and they belong in the game, not the core.

mod entity;
mod lifecycle;
mod relation;
mod storage;
mod time;

pub use entity::{Entity, EntityAllocator};
pub use lifecycle::{LifecycleId, LifecycleStore};
pub use relation::{Relation, RelationId, RelationStore};
pub use storage::ComponentStore;
pub use time::{Tick, TimeBase};

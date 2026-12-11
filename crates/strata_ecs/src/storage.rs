use crate::entity::Entity;
use std::any::Any;

/// Sentinel stored in the sparse array for "no dense slot".
const EMPTY: u32 = u32::MAX;

/// Contiguous storage for one component type, indexed by entity (FR-3.2).
///
/// Values live in a dense `Vec<T>` (cache-friendly iteration); a sparse array maps an entity's
/// slot index to its dense position. Removal uses `swap_remove`, so iteration order is the
/// storage order: deterministic for a given sequence of inserts and removes, but not sorted.
#[derive(Debug, Clone)]
pub struct SparseSet<T> {
    sparse: Vec<u32>,
    entities: Vec<Entity>,
    values: Vec<T>,
}

impl<T> Default for SparseSet<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> SparseSet<T> {
    /// Creates an empty set.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            sparse: Vec::new(),
            entities: Vec::new(),
            values: Vec::new(),
        }
    }

    /// Number of stored values.
    #[must_use]
    pub fn len(&self) -> usize {
        self.values.len()
    }

    /// Whether the set is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    fn dense_index(&self, entity: Entity) -> Option<usize> {
        let dense = *self.sparse.get(entity.index() as usize)?;
        if dense == EMPTY {
            return None;
        }
        let dense = dense as usize;
        (self.entities[dense] == entity).then_some(dense)
    }

    /// Whether `entity` (this exact generation) has a value.
    #[must_use]
    pub fn contains(&self, entity: Entity) -> bool {
        self.dense_index(entity).is_some()
    }

    /// Returns the value for `entity`, if any.
    #[must_use]
    pub fn get(&self, entity: Entity) -> Option<&T> {
        self.dense_index(entity).map(|d| &self.values[d])
    }

    /// Returns the value for `entity` mutably, if any.
    pub fn get_mut(&mut self, entity: Entity) -> Option<&mut T> {
        self.dense_index(entity).map(|d| &mut self.values[d])
    }

    /// Inserts or replaces the value for `entity`, returning the previous value for that exact
    /// handle. A value left behind by a stale handle with the same slot index is overwritten.
    pub fn insert(&mut self, entity: Entity, value: T) -> Option<T> {
        let slot = entity.index() as usize;
        if slot >= self.sparse.len() {
            self.sparse.resize(slot + 1, EMPTY);
        }

        let dense = self.sparse[slot];
        if dense != EMPTY {
            let dense = dense as usize;
            let previous = std::mem::replace(&mut self.values[dense], value);
            if self.entities[dense] == entity {
                return Some(previous);
            }
            self.entities[dense] = entity;
            return None;
        }

        // The dense length is bounded by the number of entity slots, which fits in a `u32`.
        #[allow(clippy::cast_possible_truncation)]
        let dense = self.values.len() as u32;
        self.sparse[slot] = dense;
        self.entities.push(entity);
        self.values.push(value);
        None
    }

    /// Removes and returns the value for `entity`, if any. The last value moves into the hole.
    pub fn remove(&mut self, entity: Entity) -> Option<T> {
        let dense = self.dense_index(entity)?;
        self.sparse[entity.index() as usize] = EMPTY;
        self.entities.swap_remove(dense);
        let value = self.values.swap_remove(dense);
        if let Some(moved) = self.entities.get(dense) {
            // Bounded by the entity slot count, as in `insert`.
            #[allow(clippy::cast_possible_truncation)]
            {
                self.sparse[moved.index() as usize] = dense as u32;
            }
        }
        Some(value)
    }

    /// Entities with a value, in storage order.
    #[must_use]
    pub fn entities(&self) -> &[Entity] {
        &self.entities
    }

    /// Values in storage order (parallel to [`SparseSet::entities`]).
    #[must_use]
    pub fn values(&self) -> &[T] {
        &self.values
    }

    /// Mutable values in storage order (parallel to [`SparseSet::entities`]).
    pub fn values_mut(&mut self) -> &mut [T] {
        &mut self.values
    }

    /// Iterates `(entity, &value)` pairs in storage order.
    pub fn iter(&self) -> impl Iterator<Item = (Entity, &T)> {
        self.entities.iter().copied().zip(self.values.iter())
    }

    /// Iterates `(entity, &mut value)` pairs in storage order.
    pub fn iter_mut(&mut self) -> impl Iterator<Item = (Entity, &mut T)> {
        self.entities.iter().copied().zip(self.values.iter_mut())
    }
}

/// Type-erased view of a component column, so the world can hold columns of any type.
pub(crate) trait Column: Any {
    /// Removes `entity`'s value, if present. Returns whether one was removed.
    fn remove_entity(&mut self, entity: Entity) -> bool;
    fn as_any(&self) -> &dyn Any;
    fn as_any_mut(&mut self) -> &mut dyn Any;
}

impl<T: 'static> Column for SparseSet<T> {
    fn remove_entity(&mut self, entity: Entity) -> bool {
        self.remove(entity).is_some()
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(index: u32, generation: u32) -> Entity {
        Entity::new(index, generation)
    }

    #[test]
    fn insert_get_replace_remove() {
        let mut set = SparseSet::new();
        assert!(set.is_empty());
        assert_eq!(set.insert(e(3, 0), "a"), None);
        assert_eq!(set.insert(e(3, 0), "b"), Some("a"));
        assert_eq!(set.get(e(3, 0)), Some(&"b"));
        assert_eq!(set.len(), 1);

        *set.get_mut(e(3, 0)).unwrap() = "c";
        assert_eq!(set.remove(e(3, 0)), Some("c"));
        assert_eq!(set.remove(e(3, 0)), None);
        assert!(!set.contains(e(3, 0)));
    }

    #[test]
    fn stale_generation_is_not_visible() {
        let mut set = SparseSet::new();
        set.insert(e(0, 0), 1);
        assert!(set.get(e(0, 1)).is_none());
        assert!(set.remove(e(0, 1)).is_none());

        // Inserting through a newer handle overwrites the stale value instead of duplicating it.
        assert_eq!(set.insert(e(0, 1), 2), None);
        assert_eq!(set.len(), 1);
        assert_eq!(set.get(e(0, 1)), Some(&2));
        assert!(set.get(e(0, 0)).is_none());
    }

    #[test]
    fn swap_remove_keeps_sparse_indices_consistent() {
        let mut set = SparseSet::new();
        for i in 0..5 {
            set.insert(e(i, 0), i * 10);
        }
        set.remove(e(1, 0));
        // Entity 4 moved into dense slot 1.
        assert_eq!(set.entities(), &[e(0, 0), e(4, 0), e(2, 0), e(3, 0)]);
        assert_eq!(set.get(e(4, 0)), Some(&40));
        set.remove(e(3, 0)); // Removing the last element moves nothing.
        assert_eq!(set.values(), &[0, 40, 20]);

        for (_, v) in set.iter_mut() {
            *v += 1;
        }
        let pairs: Vec<_> = set.iter().map(|(ent, v)| (ent.index(), *v)).collect();
        assert_eq!(pairs, vec![(0, 1), (4, 41), (2, 21)]);
        set.values_mut()[0] = 7;
        assert_eq!(set.get(e(0, 0)), Some(&7));
    }

    #[test]
    fn type_erased_column_removal() {
        let mut set: SparseSet<u8> = SparseSet::default();
        set.insert(e(1, 0), 9);
        let column: &mut dyn Column = &mut set;
        assert!(column.remove_entity(e(1, 0)));
        assert!(!column.remove_entity(e(1, 0)));
        assert!(column.as_any().downcast_ref::<SparseSet<u8>>().is_some());
        assert!(
            column
                .as_any_mut()
                .downcast_mut::<SparseSet<u8>>()
                .is_some()
        );
    }
}

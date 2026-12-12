use std::fmt;

/// A generational handle to an entity in a [`World`](crate::World) (FR-3.1).
///
/// The handle packs a `u32` slot index and a `u32` generation into 64 bits. When an entity is
/// despawned its slot's generation is bumped, so stale handles that still point at the slot are
/// detected instead of silently aliasing whichever entity reuses it.
///
/// Ordering compares the index first, then the generation, which gives a stable total order
/// (used, for example, to sort collision pairs deterministically).
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Entity {
    index: u32,
    generation: u32,
}

impl Entity {
    pub(crate) const fn new(index: u32, generation: u32) -> Self {
        Self { index, generation }
    }

    /// The slot index. Unique among *live* entities; reused after despawn.
    #[must_use]
    pub const fn index(self) -> u32 {
        self.index
    }

    /// How many times this slot has been freed before this handle was issued.
    #[must_use]
    pub const fn generation(self) -> u32 {
        self.generation
    }

    /// Packs the handle into a `u64` (`generation << 32 | index`), e.g. for serialization.
    #[must_use]
    pub const fn to_bits(self) -> u64 {
        ((self.generation as u64) << 32) | self.index as u64
    }

    /// Unpacks a handle produced by [`Entity::to_bits`].
    #[must_use]
    #[allow(clippy::cast_possible_truncation)] // Intentional: splits the u64 into two u32 halves.
    pub const fn from_bits(bits: u64) -> Self {
        Self {
            index: bits as u32,
            generation: (bits >> 32) as u32,
        }
    }
}

impl Entity {
    /// A handle that never refers to a live entity. Used for dangling references, e.g. a
    /// saved component that pointed at an entity which no longer exists.
    pub const PLACEHOLDER: Self = Self {
        index: u32::MAX,
        generation: u32::MAX,
    };
}

impl fmt::Debug for Entity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Entity({}v{})", self.index, self.generation)
    }
}

impl fmt::Display for Entity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self, f)
    }
}

/// Allocates entity slots and tracks which handles are live.
///
/// Freed slots are reused in LIFO order, so allocation is fully deterministic.
#[derive(Debug, Default)]
pub(crate) struct Entities {
    generations: Vec<u32>,
    alive: Vec<bool>,
    free: Vec<u32>,
    live_count: usize,
}

impl Entities {
    /// Allocates a new live entity.
    ///
    /// # Panics
    /// Panics if more than `u32::MAX` entity slots would be needed.
    pub(crate) fn alloc(&mut self) -> Entity {
        self.live_count += 1;
        if let Some(index) = self.free.pop() {
            let slot = index as usize;
            self.alive[slot] = true;
            return Entity::new(index, self.generations[slot]);
        }
        let index =
            u32::try_from(self.generations.len()).expect("entity slot limit (u32::MAX) exceeded");
        self.generations.push(0);
        self.alive.push(true);
        Entity::new(index, 0)
    }

    /// Frees `entity`. Returns `false` (and does nothing) if the handle is not live.
    pub(crate) fn free(&mut self, entity: Entity) -> bool {
        if !self.is_alive(entity) {
            return false;
        }
        let slot = entity.index as usize;
        self.alive[slot] = false;
        self.generations[slot] = self.generations[slot].wrapping_add(1);
        self.free.push(entity.index);
        self.live_count -= 1;
        true
    }

    pub(crate) fn is_alive(&self, entity: Entity) -> bool {
        let slot = entity.index as usize;
        self.alive.get(slot).copied().unwrap_or(false)
            && self.generations[slot] == entity.generation
    }

    pub(crate) const fn len(&self) -> usize {
        self.live_count
    }

    /// Live entities in slot order.
    pub(crate) fn iter(&self) -> impl Iterator<Item = Entity> + '_ {
        self.alive
            .iter()
            .zip(&self.generations)
            .enumerate()
            .filter(|(_, (alive, _))| **alive)
            .map(|(index, (_, &generation))| {
                // Slots are created from a u32 index, so this always fits.
                Entity::new(u32::try_from(index).unwrap_or(u32::MAX), generation)
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bits_round_trip() {
        let e = Entity::new(7, 3);
        assert_eq!(Entity::from_bits(e.to_bits()), e);
        assert_eq!(e.to_bits(), (3u64 << 32) | 7);
        assert_eq!(format!("{e}"), "Entity(7v3)");
    }

    #[test]
    fn freed_slots_are_reused_with_a_new_generation() {
        let mut entities = Entities::default();
        let a = entities.alloc();
        let b = entities.alloc();
        assert_eq!((a.index(), b.index()), (0, 1));
        assert_eq!(entities.len(), 2);

        assert!(entities.free(a));
        assert!(!entities.is_alive(a));
        assert!(!entities.free(a), "double free is rejected");

        let c = entities.alloc();
        assert_eq!(c.index(), a.index());
        assert_eq!(c.generation(), a.generation() + 1);
        assert!(entities.is_alive(c));
        assert!(!entities.is_alive(a), "stale handle stays dead after reuse");
        assert_eq!(entities.len(), 2);
    }

    #[test]
    fn unknown_handles_are_not_alive() {
        let entities = Entities::default();
        assert!(!entities.is_alive(Entity::new(42, 0)));
    }

    #[test]
    fn ordering_is_index_then_generation() {
        let mut v = vec![Entity::new(2, 0), Entity::new(1, 5), Entity::new(1, 2)];
        v.sort();
        assert_eq!(
            v,
            vec![Entity::new(1, 2), Entity::new(1, 5), Entity::new(2, 0)]
        );
    }
}

//! Typed component queries (FR-3.3).
//!
//! A query such as `Query<(Entity, &Transform2D, &mut Velocity)>` borrows each requested
//! column for as long as the query lives (shared for `&T`, exclusive for `&mut T`). Iteration is
//! driven by the smallest requested column, in that column's storage order, and looks the other
//! components up per entity. Everything is safe Rust: each item is produced from a fresh borrow
//! of the fetch, so mutable references never outlive one call of the user's closure.

use crate::entity::Entity;
use crate::error::EcsError;
use crate::storage::SparseSet;
use crate::system::Access;
use crate::world::{Component, World};
use std::cell::{Ref, RefMut};

/// A type that can appear in a [`Query`]: `&T`, `&mut T`, [`Entity`], or a tuple of up to 8 of
/// these.
pub trait QueryData {
    /// Borrowed column state held by a live query.
    type Fetch<'w>: QueryFetch + for<'a> FetchItem<'a>;

    /// Records the components this query reads and writes.
    ///
    /// # Errors
    /// Returns [`EcsError::ConflictingAccess`] if the query aliases a component.
    fn add_access(access: &mut Access) -> Result<(), EcsError>;

    /// Borrows the needed columns. `Ok(None)` means a requested component has never been
    /// inserted, so the query matches nothing.
    ///
    /// # Errors
    /// Returns [`EcsError::AlreadyBorrowed`] if a column is borrowed incompatibly elsewhere.
    fn fetch(world: &World) -> Result<Option<Self::Fetch<'_>>, EcsError>;
}

/// Per-query borrowed state: which entities match.
pub trait QueryFetch {
    /// Length of the smallest driving column (`usize::MAX` if this term does not drive).
    fn driver_len(&self) -> usize;

    /// The `i`-th entity of the smallest driving column, or `None` if this term does not drive.
    fn entity_at(&self, i: usize) -> Option<Entity>;

    /// Whether `entity` matches every term.
    fn contains(&self, entity: Entity) -> bool;
}

/// Produces items from a fetch borrowed for `'a`.
///
/// The item lifetime is a trait parameter rather than a generic associated type so that
/// `for<'a> FnMut(Item<'a>)` closure bounds work without forcing `'static`.
pub trait FetchItem<'a> {
    /// The item yielded per matching entity, e.g. `(&'a T, &'a mut U)`.
    type Item;

    /// Returns the item for `entity`, if it matches every term.
    fn get(&'a mut self, entity: Entity) -> Option<Self::Item>;
}

/// Fetches whose items can be produced from a shared borrow (no `&mut T` terms).
pub trait ReadOnlyFetch<'a>: FetchItem<'a> {
    /// Returns the item for `entity` through a shared borrow.
    fn get_shared(&'a self, entity: Entity) -> Option<Self::Item>;
}

/// The item type a query `D` yields while its fetch borrows the world for `'w`.
pub type QueryItem<'a, 'w, D> = <<D as QueryData>::Fetch<'w> as FetchItem<'a>>::Item;

// --------------------------------------------------------------------------- &T

/// Fetch for `&T`.
pub struct ReadFetch<'w, T: 'static> {
    column: Ref<'w, SparseSet<T>>,
}

impl<T: Component> QueryData for &T {
    type Fetch<'w> = ReadFetch<'w, T>;

    fn add_access(access: &mut Access) -> Result<(), EcsError> {
        access.add_component_read::<T>()
    }

    fn fetch(world: &World) -> Result<Option<Self::Fetch<'_>>, EcsError> {
        Ok(world
            .borrow_column::<T>()?
            .map(|column| ReadFetch { column }))
    }
}

impl<T: 'static> QueryFetch for ReadFetch<'_, T> {
    fn driver_len(&self) -> usize {
        self.column.len()
    }

    fn entity_at(&self, i: usize) -> Option<Entity> {
        self.column.entities().get(i).copied()
    }

    fn contains(&self, entity: Entity) -> bool {
        self.column.contains(entity)
    }
}

impl<'a, T: 'static> FetchItem<'a> for ReadFetch<'_, T> {
    type Item = &'a T;

    fn get(&'a mut self, entity: Entity) -> Option<&'a T> {
        self.column.get(entity)
    }
}

impl<'a, T: 'static> ReadOnlyFetch<'a> for ReadFetch<'_, T> {
    fn get_shared(&'a self, entity: Entity) -> Option<&'a T> {
        self.column.get(entity)
    }
}

// ----------------------------------------------------------------------- &mut T

/// Fetch for `&mut T`.
pub struct WriteFetch<'w, T: 'static> {
    column: RefMut<'w, SparseSet<T>>,
}

impl<T: Component> QueryData for &mut T {
    type Fetch<'w> = WriteFetch<'w, T>;

    fn add_access(access: &mut Access) -> Result<(), EcsError> {
        access.add_component_write::<T>()
    }

    fn fetch(world: &World) -> Result<Option<Self::Fetch<'_>>, EcsError> {
        Ok(world
            .borrow_column_mut::<T>()?
            .map(|column| WriteFetch { column }))
    }
}

impl<T: 'static> QueryFetch for WriteFetch<'_, T> {
    fn driver_len(&self) -> usize {
        self.column.len()
    }

    fn entity_at(&self, i: usize) -> Option<Entity> {
        self.column.entities().get(i).copied()
    }

    fn contains(&self, entity: Entity) -> bool {
        self.column.contains(entity)
    }
}

impl<'a, T: 'static> FetchItem<'a> for WriteFetch<'_, T> {
    type Item = &'a mut T;

    fn get(&'a mut self, entity: Entity) -> Option<&'a mut T> {
        self.column.get_mut(entity)
    }
}

// ----------------------------------------------------------------------- Entity

/// Fetch for [`Entity`]: yields the matched entity's handle. It never drives iteration, so a
/// query must also request at least one component to match anything.
pub struct EntityFetch;

impl QueryData for Entity {
    type Fetch<'w> = EntityFetch;

    fn add_access(_access: &mut Access) -> Result<(), EcsError> {
        Ok(())
    }

    fn fetch(_world: &World) -> Result<Option<Self::Fetch<'_>>, EcsError> {
        Ok(Some(EntityFetch))
    }
}

impl QueryFetch for EntityFetch {
    fn driver_len(&self) -> usize {
        usize::MAX
    }

    fn entity_at(&self, _i: usize) -> Option<Entity> {
        None
    }

    fn contains(&self, _entity: Entity) -> bool {
        true
    }
}

impl FetchItem<'_> for EntityFetch {
    type Item = Entity;

    fn get(&mut self, entity: Entity) -> Option<Entity> {
        Some(entity)
    }
}

impl ReadOnlyFetch<'_> for EntityFetch {
    fn get_shared(&self, entity: Entity) -> Option<Entity> {
        Some(entity)
    }
}

// ----------------------------------------------------------------------- tuples

macro_rules! impl_query_tuple {
    ($($D:ident),+) => {
        #[allow(non_snake_case)]
        impl<$($D: QueryData),+> QueryData for ($($D,)+) {
            type Fetch<'w> = ($($D::Fetch<'w>,)+);

            fn add_access(access: &mut Access) -> Result<(), EcsError> {
                $( $D::add_access(access)?; )+
                Ok(())
            }

            fn fetch(world: &World) -> Result<Option<Self::Fetch<'_>>, EcsError> {
                // Fetch every term first so borrow errors surface even if a column is missing.
                let fetched = ($($D::fetch(world)?,)+);
                let ($($D,)+) = fetched;
                $( let Some($D) = $D else { return Ok(None) }; )+
                Ok(Some(($($D,)+)))
            }
        }

        #[allow(non_snake_case)]
        impl<$($D: QueryFetch),+> QueryFetch for ($($D,)+) {
            fn driver_len(&self) -> usize {
                let ($($D,)+) = self;
                let mut len = usize::MAX;
                $( len = len.min($D.driver_len()); )+
                len
            }

            fn entity_at(&self, i: usize) -> Option<Entity> {
                let len = self.driver_len();
                let ($($D,)+) = self;
                $( if $D.driver_len() == len { return $D.entity_at(i); } )+
                None
            }

            fn contains(&self, entity: Entity) -> bool {
                let ($($D,)+) = self;
                $( $D.contains(entity) )&&+
            }
        }

        #[allow(non_snake_case)]
        impl<'a, $($D: FetchItem<'a>),+> FetchItem<'a> for ($($D,)+) {
            type Item = ($($D::Item,)+);

            fn get(&'a mut self, entity: Entity) -> Option<Self::Item> {
                let ($($D,)+) = self;
                Some(($($D.get(entity)?,)+))
            }
        }

        #[allow(non_snake_case)]
        impl<'a, $($D: ReadOnlyFetch<'a>),+> ReadOnlyFetch<'a> for ($($D,)+) {
            fn get_shared(&'a self, entity: Entity) -> Option<Self::Item> {
                let ($($D,)+) = self;
                Some(($($D.get_shared(entity)?,)+))
            }
        }
    };
}

impl_query_tuple!(A);
impl_query_tuple!(A, B);
impl_query_tuple!(A, B, C);
impl_query_tuple!(A, B, C, D);
impl_query_tuple!(A, B, C, D, E);
impl_query_tuple!(A, B, C, D, E, F);
impl_query_tuple!(A, B, C, D, E, F, G);
impl_query_tuple!(A, B, C, D, E, F, G, H);

// ------------------------------------------------------------------------ Query

/// Borrowed access to every entity that has all the components in `D`.
///
/// Used as a system parameter (`fn system(mut q: Query<(&A, &mut B)>)`) or via
/// [`World::query`]. Iteration order is the storage order of the smallest requested column,
/// which is deterministic for a given history of spawns, inserts and removals.
pub struct Query<'w, D: QueryData> {
    fetch: Option<D::Fetch<'w>>,
}

impl<'w, D: QueryData> Query<'w, D> {
    pub(crate) fn fetch(world: &'w World) -> Result<Self, EcsError> {
        Ok(Self {
            fetch: D::fetch(world)?,
        })
    }

    fn driver_len(&self) -> usize {
        match &self.fetch {
            // `usize::MAX` means only non-driving terms (e.g. `Entity` alone): match nothing.
            Some(fetch) if fetch.driver_len() != usize::MAX => fetch.driver_len(),
            _ => 0,
        }
    }

    /// Calls `f` with every matching item, mutable components included.
    pub fn for_each<F>(&mut self, mut f: F)
    where
        F: FnMut(QueryItem<'_, 'w, D>),
    {
        let len = self.driver_len();
        let Some(fetch) = self.fetch.as_mut() else {
            return;
        };
        for i in 0..len {
            // The closure cannot change the world's structure, so indices stay valid.
            if let Some(entity) = fetch.entity_at(i) {
                if let Some(item) = fetch.get(entity) {
                    f(item);
                }
            }
        }
    }

    /// Returns the item for one entity, if it matches the query.
    pub fn get(&mut self, entity: Entity) -> Option<QueryItem<'_, 'w, D>> {
        self.fetch.as_mut()?.get(entity)
    }

    /// Whether `entity` matches the query.
    #[must_use]
    pub fn contains(&self, entity: Entity) -> bool {
        self.fetch.as_ref().is_some_and(|f| f.contains(entity))
    }

    /// Number of matching entities.
    #[must_use]
    pub fn count(&self) -> usize {
        let len = self.driver_len();
        let Some(fetch) = self.fetch.as_ref() else {
            return 0;
        };
        (0..len)
            .filter_map(|i| fetch.entity_at(i))
            .filter(|&e| fetch.contains(e))
            .count()
    }

    /// Whether no entity matches the query.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.count() == 0
    }
}

impl<'w, D: QueryData> Query<'w, D>
where
    D::Fetch<'w>: for<'a> ReadOnlyFetch<'a>,
{
    /// Iterates matching items. Only available for read-only queries (no `&mut T` terms);
    /// use [`Query::for_each`] when the query writes components.
    pub fn iter(&self) -> impl Iterator<Item = QueryItem<'_, 'w, D>> + '_ {
        let len = self.driver_len();
        let fetch = self.fetch.as_ref();
        (0..len).filter_map(move |i| {
            let fetch = fetch?;
            fetch.get_shared(fetch.entity_at(i)?)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, PartialEq, Clone, Copy)]
    struct Pos(i32);
    #[derive(Debug, PartialEq, Clone, Copy)]
    struct Vel(i32);
    struct Tag;

    fn world_with_three() -> (World, [Entity; 3]) {
        let mut world = World::new();
        let a = world.spawn((Pos(0), Vel(1)));
        let b = world.spawn((Pos(10),));
        let c = world.spawn((Pos(20), Vel(2), Tag));
        (world, [a, b, c])
    }

    #[test]
    fn mixed_read_write_query_updates_only_matches() {
        let (world, [a, b, c]) = world_with_three();
        {
            let mut q = world.query::<(&mut Pos, &Vel)>().unwrap();
            assert_eq!(q.count(), 2);
            q.for_each(|(pos, vel)| pos.0 += vel.0);
            assert!(q.contains(a));
            assert!(!q.contains(b));
            let (pos, _) = q.get(c).unwrap();
            pos.0 += 100;
        }
        assert_eq!(*world.get::<Pos>(a).unwrap(), Pos(1));
        assert_eq!(*world.get::<Pos>(b).unwrap(), Pos(10));
        assert_eq!(*world.get::<Pos>(c).unwrap(), Pos(122));
    }

    #[test]
    fn read_only_iter_and_entity_term() {
        let (world, [a, _, c]) = world_with_three();
        let q = world.query::<(Entity, &Vel)>().unwrap();
        let items: Vec<_> = q.iter().map(|(e, v)| (e, *v)).collect();
        assert_eq!(items, vec![(a, Vel(1)), (c, Vel(2))]);
        assert!(!q.is_empty());
    }

    #[test]
    fn smallest_column_drives_iteration() {
        let (world, [_, _, c]) = world_with_three();
        let q = world.query::<(Entity, &Pos, &Tag)>().unwrap();
        let entities: Vec<_> = q.iter().map(|(e, _, _)| e).collect();
        assert_eq!(entities, vec![c]);
    }

    #[test]
    fn missing_component_matches_nothing() {
        struct Never;
        let (world, _) = world_with_three();
        let mut q = world.query::<(&Pos, &mut Never)>().unwrap();
        assert_eq!(q.count(), 0);
        assert!(q.is_empty());
        let mut calls = 0;
        q.for_each(|_| calls += 1);
        assert_eq!(calls, 0);
        assert!(world.query::<&Never>().unwrap().iter().next().is_none());
    }

    #[test]
    fn entity_only_query_matches_nothing() {
        let (world, _) = world_with_three();
        assert_eq!(world.query::<Entity>().unwrap().count(), 0);
    }

    #[test]
    fn aliasing_queries_are_rejected() {
        let (world, _) = world_with_three();
        assert!(matches!(
            world.query::<(&mut Pos, &Pos)>(),
            Err(EcsError::ConflictingAccess { .. })
        ));
        assert!(matches!(
            world.query::<(&mut Pos, &mut Pos)>(),
            Err(EcsError::ConflictingAccess { .. })
        ));
        assert!(
            world.query::<(&Pos, &Pos)>().is_ok(),
            "two shared reads are fine"
        );

        let _writer = world.query::<&mut Pos>().unwrap();
        assert!(matches!(
            world.query::<&Pos>(),
            Err(EcsError::AlreadyBorrowed { .. })
        ));
    }

    #[test]
    fn larger_tuples_compile_and_iterate() {
        #[derive(Clone, Copy)]
        struct C3(u8);
        #[derive(Clone, Copy)]
        struct C4(u8);
        let mut world = World::new();
        world.spawn((Pos(1), Vel(2), C3(3), C4(4)));
        let q = world.query::<(Entity, &Pos, &Vel, &C3, &C4)>().unwrap();
        let sum: i32 = q
            .iter()
            .map(|(_, p, v, c, d)| p.0 + v.0 + i32::from(c.0) + i32::from(d.0))
            .sum();
        assert_eq!(sum, 10);
    }
}

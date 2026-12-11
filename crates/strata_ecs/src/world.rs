use crate::entity::{Entities, Entity};
use crate::error::EcsError;
use crate::events::{self, EventBoundary, Events};
use crate::query::{Query, QueryData};
use crate::storage::{Column, SparseSet};
use std::any::{Any, TypeId, type_name};
use std::cell::{Ref, RefCell};
use std::collections::HashMap;

/// Marker for types that can be stored as components. Implemented for every `'static` type.
pub trait Component: 'static {}
impl<T: 'static> Component for T {}

/// Marker for types that can be stored as resources. Implemented for every `'static` type.
pub trait Resource: 'static {}
impl<T: 'static> Resource for T {}

type CommandFn = Box<dyn FnOnce(&mut World)>;

/// Structural changes (spawn, despawn, insert, remove) deferred by systems through
/// [`Commands`](crate::Commands) and applied by the [`Schedule`](crate::Schedule) after each system.
#[derive(Default)]
pub struct CommandQueue {
    commands: Vec<CommandFn>,
}

impl CommandQueue {
    pub(crate) fn push(&mut self, command: CommandFn) {
        self.commands.push(command);
    }

    /// Number of queued commands.
    #[must_use]
    pub fn len(&self) -> usize {
        self.commands.len()
    }

    /// Whether no commands are queued.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.commands.is_empty()
    }
}

/// A set of components inserted together, e.g. by [`World::spawn`]. Implemented for `()` and
/// for tuples of up to 8 components.
pub trait Bundle: 'static {
    /// Inserts every component of the bundle into `entity`, which must be live.
    fn insert_into(self, world: &mut World, entity: Entity);
}

impl Bundle for () {
    fn insert_into(self, _world: &mut World, _entity: Entity) {}
}

macro_rules! impl_bundle {
    ($($T:ident),+) => {
        impl<$($T: Component),+> Bundle for ($($T,)+) {
            #[allow(non_snake_case)]
            fn insert_into(self, world: &mut World, entity: Entity) {
                let ($($T,)+) = self;
                $( world.column_mut_or_init::<$T>().insert(entity, $T); )+
            }
        }
    };
}

impl_bundle!(A);
impl_bundle!(A, B);
impl_bundle!(A, B, C);
impl_bundle!(A, B, C, D);
impl_bundle!(A, B, C, D, E);
impl_bundle!(A, B, C, D, E, F);
impl_bundle!(A, B, C, D, E, F, G);
impl_bundle!(A, B, C, D, E, F, G, H);

/// Owns all entities, their components (one [`SparseSet`] column per type) and resources.
///
/// Columns and resources each sit behind a `RefCell`, which lets systems borrow disjoint
/// columns at the same time from a shared `&World` without `unsafe`. Conflicting borrows inside
/// one system are rejected when the system is registered, so these runtime checks never fail
/// for registered systems. Type lookups use a `HashMap`, which is never iterated: iteration
/// always follows storage order (SRS §2.5).
pub struct World {
    entities: Entities,
    columns: Vec<RefCell<Box<dyn Column>>>,
    column_ids: HashMap<TypeId, usize>,
    resources: HashMap<TypeId, RefCell<Box<dyn Any>>>,
    commands: RefCell<CommandQueue>,
    event_types: Vec<(TypeId, EventAdvanceFn)>,
}

type EventAdvanceFn = fn(&mut World, EventBoundary);

impl Default for World {
    fn default() -> Self {
        Self::new()
    }
}

impl World {
    /// Creates an empty world.
    #[must_use]
    pub fn new() -> Self {
        Self {
            entities: Entities::default(),
            columns: Vec::new(),
            column_ids: HashMap::new(),
            resources: HashMap::new(),
            commands: RefCell::new(CommandQueue::default()),
            event_types: Vec::new(),
        }
    }

    // ---------------------------------------------------------------- entities

    /// Spawns an entity with the components in `bundle` (a tuple, or `()` for none).
    pub fn spawn<B: Bundle>(&mut self, bundle: B) -> Entity {
        let entity = self.entities.alloc();
        bundle.insert_into(self, entity);
        entity
    }

    /// Despawns `entity` and drops all its components. Returns `false` for stale handles.
    pub fn despawn(&mut self, entity: Entity) -> bool {
        if !self.entities.free(entity) {
            return false;
        }
        for column in &mut self.columns {
            column.get_mut().remove_entity(entity);
        }
        true
    }

    /// Whether `entity` is live.
    #[must_use]
    pub fn is_alive(&self, entity: Entity) -> bool {
        self.entities.is_alive(entity)
    }

    /// Every live entity, in slot (index) order, which is deterministic.
    pub fn iter_entities(&self) -> impl Iterator<Item = Entity> + '_ {
        self.entities.iter()
    }

    /// Number of live entities.
    #[must_use]
    pub const fn entity_count(&self) -> usize {
        self.entities.len()
    }

    // -------------------------------------------------------------- components

    /// Inserts (or replaces) a component on `entity`, returning the previous value.
    ///
    /// # Errors
    /// Returns [`EcsError::NoSuchEntity`] if `entity` is not live.
    pub fn insert<T: Component>(
        &mut self,
        entity: Entity,
        component: T,
    ) -> Result<Option<T>, EcsError> {
        if !self.entities.is_alive(entity) {
            return Err(EcsError::NoSuchEntity(entity));
        }
        Ok(self.column_mut_or_init::<T>().insert(entity, component))
    }

    /// Removes and returns `entity`'s `T` component, if it has one.
    pub fn remove<T: Component>(&mut self, entity: Entity) -> Option<T> {
        self.column_mut::<T>()?.remove(entity)
    }

    /// Borrows `entity`'s `T` component. Returns `None` if absent or currently borrowed mutably.
    #[must_use]
    pub fn get<T: Component>(&self, entity: Entity) -> Option<Ref<'_, T>> {
        let column = self.borrow_column::<T>().ok()??;
        Ref::filter_map(column, |set| set.get(entity)).ok()
    }

    /// Mutably borrows `entity`'s `T` component.
    pub fn get_mut<T: Component>(&mut self, entity: Entity) -> Option<&mut T> {
        self.column_mut::<T>()?.get_mut(entity)
    }

    /// Whether `entity` has a `T` component.
    #[must_use]
    pub fn has<T: Component>(&self, entity: Entity) -> bool {
        self.get::<T>(entity).is_some()
    }

    /// Runs a query directly on the world (outside a system), e.g. in tests or setup code.
    ///
    /// # Errors
    /// Returns [`EcsError::ConflictingAccess`] if `D` aliases a component (for example
    /// `(&mut A, &A)`), or [`EcsError::AlreadyBorrowed`] if another live query holds an
    /// incompatible borrow.
    pub fn query<D: QueryData>(&self) -> Result<Query<'_, D>, EcsError> {
        let mut access = crate::system::Access::default();
        D::add_access(&mut access)?;
        Query::fetch(self)
    }

    pub(crate) fn column_mut_or_init<T: Component>(&mut self) -> &mut SparseSet<T> {
        let index = *self.column_ids.entry(TypeId::of::<T>()).or_insert_with(|| {
            self.columns
                .push(RefCell::new(Box::new(SparseSet::<T>::new())));
            self.columns.len() - 1
        });
        self.columns[index]
            .get_mut()
            .as_any_mut()
            .downcast_mut::<SparseSet<T>>()
            .expect("column type matches its TypeId key")
    }

    fn column_mut<T: Component>(&mut self) -> Option<&mut SparseSet<T>> {
        let index = *self.column_ids.get(&TypeId::of::<T>())?;
        self.columns[index]
            .get_mut()
            .as_any_mut()
            .downcast_mut::<SparseSet<T>>()
    }

    fn column_cell<T: Component>(&self) -> Option<&RefCell<Box<dyn Column>>> {
        self.column_ids
            .get(&TypeId::of::<T>())
            .map(|&index| &self.columns[index])
    }

    /// Borrows the `T` column. `Ok(None)` means no entity has ever had a `T`.
    pub(crate) fn borrow_column<T: Component>(
        &self,
    ) -> Result<Option<Ref<'_, SparseSet<T>>>, EcsError> {
        let Some(cell) = self.column_cell::<T>() else {
            return Ok(None);
        };
        let column = cell.try_borrow().map_err(|_| EcsError::AlreadyBorrowed {
            type_name: type_name::<T>(),
        })?;
        Ok(Ref::filter_map(column, |c| c.as_any().downcast_ref::<SparseSet<T>>()).ok())
    }

    /// Mutably borrows the `T` column. `Ok(None)` means no entity has ever had a `T`.
    pub(crate) fn borrow_column_mut<T: Component>(
        &self,
    ) -> Result<Option<std::cell::RefMut<'_, SparseSet<T>>>, EcsError> {
        let Some(cell) = self.column_cell::<T>() else {
            return Ok(None);
        };
        let column = cell
            .try_borrow_mut()
            .map_err(|_| EcsError::AlreadyBorrowed {
                type_name: type_name::<T>(),
            })?;
        Ok(
            std::cell::RefMut::filter_map(column, |c| {
                c.as_any_mut().downcast_mut::<SparseSet<T>>()
            })
            .ok(),
        )
    }

    // --------------------------------------------------------------- resources

    /// Inserts a resource, returning the previous value of that type (replaced in place).
    pub fn insert_resource<R: Resource>(&mut self, resource: R) -> Option<R> {
        if let Some(existing) = self.resource_mut::<R>() {
            return Some(std::mem::replace(existing, resource));
        }
        self.resources
            .insert(TypeId::of::<R>(), RefCell::new(Box::new(resource)));
        None
    }

    /// Removes and returns a resource.
    pub fn remove_resource<R: Resource>(&mut self) -> Option<R> {
        let cell = self.resources.remove(&TypeId::of::<R>())?;
        cell.into_inner().downcast::<R>().ok().map(|boxed| *boxed)
    }

    /// Whether a resource of type `R` exists.
    #[must_use]
    pub fn contains_resource<R: Resource>(&self) -> bool {
        self.resources.contains_key(&TypeId::of::<R>())
    }

    /// Borrows a resource. Returns `None` if absent or currently borrowed mutably.
    #[must_use]
    pub fn resource<R: Resource>(&self) -> Option<Ref<'_, R>> {
        self.borrow_resource::<R>().ok()
    }

    /// Mutably borrows a resource.
    pub fn resource_mut<R: Resource>(&mut self) -> Option<&mut R> {
        self.resources
            .get_mut(&TypeId::of::<R>())?
            .get_mut()
            .downcast_mut::<R>()
    }

    pub(crate) fn borrow_resource<R: Resource>(&self) -> Result<Ref<'_, R>, EcsError> {
        let cell = self
            .resources
            .get(&TypeId::of::<R>())
            .ok_or(EcsError::MissingResource {
                type_name: type_name::<R>(),
            })?;
        let resource = cell.try_borrow().map_err(|_| EcsError::AlreadyBorrowed {
            type_name: type_name::<R>(),
        })?;
        Ref::filter_map(resource, |r| r.downcast_ref::<R>()).map_err(|_| {
            EcsError::MissingResource {
                type_name: type_name::<R>(),
            }
        })
    }

    pub(crate) fn borrow_resource_mut<R: Resource>(
        &self,
    ) -> Result<std::cell::RefMut<'_, R>, EcsError> {
        let cell = self
            .resources
            .get(&TypeId::of::<R>())
            .ok_or(EcsError::MissingResource {
                type_name: type_name::<R>(),
            })?;
        let resource = cell
            .try_borrow_mut()
            .map_err(|_| EcsError::AlreadyBorrowed {
                type_name: type_name::<R>(),
            })?;
        std::cell::RefMut::filter_map(resource, |r| r.downcast_mut::<R>()).map_err(|_| {
            EcsError::MissingResource {
                type_name: type_name::<R>(),
            }
        })
    }

    // ------------------------------------------------------------------ events

    /// Registers event type `T`: inserts an empty [`Events<T>`] resource (if absent) and lets
    /// [`World::begin_event_tick`] and [`World::end_event_frame`] maintain it.
    pub fn add_event<T: Resource>(&mut self) {
        let id = TypeId::of::<T>();
        if !self.event_types.iter().any(|(t, _)| *t == id) {
            self.event_types.push((id, events::advance::<T>));
        }
        if !self.contains_resource::<Events<T>>() {
            self.insert_resource(Events::<T>::new());
        }
    }

    /// Starts a fixed tick for every registered event type (see [`Events::this_tick`]).
    pub fn begin_event_tick(&mut self) {
        self.advance_events(EventBoundary::Tick);
    }

    /// Ends the frame for every registered event type, dropping their events.
    pub fn end_event_frame(&mut self) {
        self.advance_events(EventBoundary::Frame);
    }

    fn advance_events(&mut self, boundary: EventBoundary) {
        for i in 0..self.event_types.len() {
            let advance = self.event_types[i].1;
            advance(self, boundary);
        }
    }

    // ---------------------------------------------------------------- commands

    pub(crate) const fn command_queue(&self) -> &RefCell<CommandQueue> {
        &self.commands
    }

    /// Applies all deferred [`Commands`](crate::Commands) in the order they were queued.
    pub fn apply_commands(&mut self) {
        let mut queue = std::mem::take(&mut self.commands.get_mut().commands);
        for command in queue.drain(..) {
            command(self);
        }
        // Hand the (now empty) buffer back so its capacity is reused next frame.
        let pending = self.commands.get_mut();
        if pending.commands.is_empty() {
            pending.commands = queue;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, PartialEq)]
    struct Position(i32);
    #[derive(Debug, PartialEq)]
    struct Name(&'static str);

    #[test]
    fn spawn_insert_get_remove_despawn() {
        let mut world = World::new();
        let a = world.spawn((Position(1), Name("a")));
        let b = world.spawn(());
        assert_eq!(world.entity_count(), 2);
        assert!(world.has::<Position>(a));
        assert!(!world.has::<Position>(b));

        assert_eq!(world.insert(b, Position(2)), Ok(None));
        assert_eq!(world.insert(b, Position(3)), Ok(Some(Position(2))));
        world.get_mut::<Position>(b).unwrap().0 += 1;
        assert_eq!(*world.get::<Position>(b).unwrap(), Position(4));
        assert_eq!(world.remove::<Name>(a), Some(Name("a")));
        assert_eq!(world.remove::<Name>(a), None);

        assert!(world.despawn(a));
        assert!(!world.despawn(a));
        assert!(!world.is_alive(a));
        assert!(world.get::<Position>(a).is_none());
        assert_eq!(world.insert(a, Position(9)), Err(EcsError::NoSuchEntity(a)));
        assert_eq!(world.entity_count(), 1);
    }

    #[test]
    fn despawn_frees_components_before_slot_reuse() {
        let mut world = World::new();
        let a = world.spawn((Position(1),));
        world.despawn(a);
        let b = world.spawn(());
        assert_eq!(b.index(), a.index());
        assert!(
            !world.has::<Position>(b),
            "reused slot must not inherit components"
        );
    }

    #[test]
    fn resources() {
        let mut world = World::new();
        assert!(world.resource::<u32>().is_none());
        assert_eq!(world.insert_resource(5u32), None);
        assert_eq!(world.insert_resource(6u32), Some(5));
        assert!(world.contains_resource::<u32>());
        *world.resource_mut::<u32>().unwrap() += 1;
        assert_eq!(*world.resource::<u32>().unwrap(), 7);
        assert_eq!(world.remove_resource::<u32>(), Some(7));
        assert!(world.remove_resource::<u32>().is_none());
        assert_eq!(
            world.borrow_resource::<u32>().unwrap_err(),
            EcsError::MissingResource { type_name: "u32" }
        );
    }

    #[test]
    fn incompatible_runtime_borrows_are_errors_not_panics() {
        let mut world = World::new();
        world.spawn((Position(1),));
        world.insert_resource(1u8);

        let held = world.borrow_column_mut::<Position>().unwrap();
        assert!(matches!(
            world.borrow_column::<Position>(),
            Err(EcsError::AlreadyBorrowed { .. })
        ));
        drop(held);

        let held = world.borrow_resource_mut::<u8>().unwrap();
        assert!(world.resource::<u8>().is_none());
        assert!(matches!(
            world.borrow_resource_mut::<u8>(),
            Err(EcsError::AlreadyBorrowed { .. })
        ));
        drop(held);
        assert!(world.borrow_column::<Name>().unwrap().is_none());
        assert!(world.borrow_column_mut::<Name>().unwrap().is_none());
    }

    #[test]
    fn commands_apply_in_order() {
        let mut world = World::new();
        world.insert_resource(Vec::<i32>::new());
        {
            let mut queue = world.command_queue().borrow_mut();
            queue.push(Box::new(|w: &mut World| {
                w.resource_mut::<Vec<i32>>().unwrap().push(1);
            }));
            queue.push(Box::new(|w: &mut World| {
                w.resource_mut::<Vec<i32>>().unwrap().push(2);
            }));
            assert_eq!(queue.len(), 2);
        }
        world.apply_commands();
        assert!(world.command_queue().borrow().is_empty());
        assert_eq!(*world.resource::<Vec<i32>>().unwrap(), vec![1, 2]);
    }
}

//! Systems: plain Rust functions whose parameters ([`Query`], [`Res`], [`ResMut`],
//! [`Commands`]) declare what they access (FR-3.3).
//!
//! When a function is turned into a system, every parameter records its reads and writes in an
//! [`Access`]. Aliasing access (two `&mut T`, or `&T` with `&mut T`, of the same component or
//! resource) is rejected at that point, so it can never surface as a runtime borrow failure.

use crate::entity::Entity;
use crate::error::{EcsError, SystemError};
use crate::query::{Query, QueryData};
use crate::world::{Bundle, CommandQueue, Component, Resource, World};
use std::any::{TypeId, type_name};
use std::cell::{Ref, RefMut};
use std::marker::PhantomData;
use std::ops::{Deref, DerefMut};

// ------------------------------------------------------------------------ Access

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AccessTarget {
    Component(TypeId),
    Resource(TypeId),
    CommandQueue,
}

#[derive(Debug, Clone, Copy)]
struct AccessEntry {
    target: AccessTarget,
    write: bool,
    type_name: &'static str,
}

/// The set of components and resources a system or query reads and writes.
#[derive(Debug, Clone, Default)]
pub struct Access {
    entries: Vec<AccessEntry>,
}

impl Access {
    fn add(
        &mut self,
        target: AccessTarget,
        write: bool,
        type_name: &'static str,
    ) -> Result<(), EcsError> {
        if self
            .entries
            .iter()
            .any(|e| e.target == target && (e.write || write))
        {
            return Err(EcsError::ConflictingAccess { type_name });
        }
        self.entries.push(AccessEntry {
            target,
            write,
            type_name,
        });
        Ok(())
    }

    /// Records a shared read of component `T`.
    ///
    /// # Errors
    /// Returns [`EcsError::ConflictingAccess`] if `T` is already written.
    pub fn add_component_read<T: Component>(&mut self) -> Result<(), EcsError> {
        self.add(
            AccessTarget::Component(TypeId::of::<T>()),
            false,
            type_name::<T>(),
        )
    }

    /// Records an exclusive write of component `T`.
    ///
    /// # Errors
    /// Returns [`EcsError::ConflictingAccess`] if `T` is already read or written.
    pub fn add_component_write<T: Component>(&mut self) -> Result<(), EcsError> {
        self.add(
            AccessTarget::Component(TypeId::of::<T>()),
            true,
            type_name::<T>(),
        )
    }

    /// Records a shared read of resource `R`.
    ///
    /// # Errors
    /// Returns [`EcsError::ConflictingAccess`] if `R` is already written.
    pub fn add_resource_read<R: Resource>(&mut self) -> Result<(), EcsError> {
        self.add(
            AccessTarget::Resource(TypeId::of::<R>()),
            false,
            type_name::<R>(),
        )
    }

    /// Records an exclusive write of resource `R`.
    ///
    /// # Errors
    /// Returns [`EcsError::ConflictingAccess`] if `R` is already read or written.
    pub fn add_resource_write<R: Resource>(&mut self) -> Result<(), EcsError> {
        self.add(
            AccessTarget::Resource(TypeId::of::<R>()),
            true,
            type_name::<R>(),
        )
    }

    /// Records use of the deferred command queue (at most one [`Commands`] per system).
    ///
    /// # Errors
    /// Returns [`EcsError::ConflictingAccess`] if the queue is already used.
    pub fn add_commands(&mut self) -> Result<(), EcsError> {
        self.add(
            AccessTarget::CommandQueue,
            true,
            type_name::<Commands<'_>>(),
        )
    }

    /// Names of the types written, in declaration order.
    pub fn writes(&self) -> impl Iterator<Item = &'static str> + '_ {
        self.entries.iter().filter(|e| e.write).map(|e| e.type_name)
    }

    /// Names of the types read (not written), in declaration order.
    pub fn reads(&self) -> impl Iterator<Item = &'static str> + '_ {
        self.entries
            .iter()
            .filter(|e| !e.write)
            .map(|e| e.type_name)
    }
}

// ------------------------------------------------------------------- SystemParam

/// A value a system can take as a parameter, borrowed from the [`World`] for one run.
pub trait SystemParam {
    /// The parameter type with the world borrow's lifetime, e.g. `Res<'w, T>`.
    type Item<'w>;

    /// Records what this parameter accesses.
    ///
    /// # Errors
    /// Returns [`EcsError::ConflictingAccess`] if the access aliases an earlier parameter.
    fn add_access(access: &mut Access) -> Result<(), EcsError>;

    /// Borrows the parameter from the world.
    ///
    /// # Errors
    /// Returns [`EcsError::MissingResource`] for absent resources, or
    /// [`EcsError::AlreadyBorrowed`] if the world is borrowed incompatibly.
    fn fetch(world: &World) -> Result<Self::Item<'_>, EcsError>;
}

/// Shorthand for a parameter's item type at world lifetime `'w`.
pub type SystemParamItem<'w, P> = <P as SystemParam>::Item<'w>;

impl<D: QueryData> SystemParam for Query<'_, D> {
    type Item<'w> = Query<'w, D>;

    fn add_access(access: &mut Access) -> Result<(), EcsError> {
        D::add_access(access)
    }

    fn fetch(world: &World) -> Result<Self::Item<'_>, EcsError> {
        Query::fetch(world)
    }
}

/// Shared access to resource `T`.
pub struct Res<'w, T: Resource> {
    value: Ref<'w, T>,
}

impl<T: Resource> Deref for Res<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.value
    }
}

impl<T: Resource> SystemParam for Res<'_, T> {
    type Item<'w> = Res<'w, T>;

    fn add_access(access: &mut Access) -> Result<(), EcsError> {
        access.add_resource_read::<T>()
    }

    fn fetch(world: &World) -> Result<Self::Item<'_>, EcsError> {
        Ok(Res {
            value: world.borrow_resource::<T>()?,
        })
    }
}

/// Exclusive access to resource `T`.
pub struct ResMut<'w, T: Resource> {
    value: RefMut<'w, T>,
}

impl<T: Resource> Deref for ResMut<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.value
    }
}

impl<T: Resource> DerefMut for ResMut<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        &mut self.value
    }
}

impl<T: Resource> SystemParam for ResMut<'_, T> {
    type Item<'w> = ResMut<'w, T>;

    fn add_access(access: &mut Access) -> Result<(), EcsError> {
        access.add_resource_write::<T>()
    }

    fn fetch(world: &World) -> Result<Self::Item<'_>, EcsError> {
        Ok(ResMut {
            value: world.borrow_resource_mut::<T>()?,
        })
    }
}

/// Queues structural changes (spawn, despawn, insert, remove). They are applied, in order,
/// right after the system that queued them finishes.
pub struct Commands<'w> {
    queue: RefMut<'w, CommandQueue>,
}

impl Commands<'_> {
    /// Spawns an entity with `bundle`.
    pub fn spawn<B: Bundle>(&mut self, bundle: B) {
        self.queue.push(Box::new(move |world: &mut World| {
            world.spawn(bundle);
        }));
    }

    /// Despawns `entity` (no-op if it is already gone).
    pub fn despawn(&mut self, entity: Entity) {
        self.queue.push(Box::new(move |world: &mut World| {
            world.despawn(entity);
        }));
    }

    /// Inserts a component on `entity` (no-op if it is gone by then).
    pub fn insert<T: Component>(&mut self, entity: Entity, component: T) {
        self.queue.push(Box::new(move |world: &mut World| {
            // A despawned target is not an error for deferred commands.
            let _ = world.insert(entity, component);
        }));
    }

    /// Removes component `T` from `entity`.
    pub fn remove<T: Component>(&mut self, entity: Entity) {
        self.queue.push(Box::new(move |world: &mut World| {
            world.remove::<T>(entity);
        }));
    }

    /// Queues an arbitrary world mutation.
    pub fn add<F: FnOnce(&mut World) + 'static>(&mut self, command: F) {
        self.queue.push(Box::new(command));
    }
}

impl SystemParam for Commands<'_> {
    type Item<'w> = Commands<'w>;

    fn add_access(access: &mut Access) -> Result<(), EcsError> {
        access.add_commands()
    }

    fn fetch(world: &World) -> Result<Self::Item<'_>, EcsError> {
        let queue =
            world
                .command_queue()
                .try_borrow_mut()
                .map_err(|_| EcsError::AlreadyBorrowed {
                    type_name: type_name::<CommandQueue>(),
                })?;
        Ok(Commands { queue })
    }
}

macro_rules! impl_system_param_tuple {
    ($($P:ident),*) => {
        impl<$($P: SystemParam),*> SystemParam for ($($P,)*) {
            type Item<'w> = ($($P::Item<'w>,)*);

            #[allow(unused_variables)]
            fn add_access(access: &mut Access) -> Result<(), EcsError> {
                $( $P::add_access(access)?; )*
                Ok(())
            }

            #[allow(unused_variables, clippy::unused_unit)]
            fn fetch(world: &World) -> Result<Self::Item<'_>, EcsError> {
                Ok(($($P::fetch(world)?,)*))
            }
        }
    };
}

// ------------------------------------------------------------------------ System

/// A runnable unit of logic with a declared [`Access`].
pub trait System: 'static {
    /// Human-readable name (the function's type path).
    fn name(&self) -> &'static str;

    /// What the system reads and writes.
    fn access(&self) -> &Access;

    /// Runs the system once.
    ///
    /// # Errors
    /// Returns an [`EcsError`] if a parameter cannot be fetched (e.g. a missing resource).
    fn run(&mut self, world: &World) -> Result<(), EcsError>;
}

/// Functions usable as systems. `Marker` disambiguates the parameter list; it is inferred.
pub trait SystemParamFunction<Marker>: 'static {
    /// The parameters, as a tuple.
    type Param: SystemParam;

    /// Calls the function with fetched parameters.
    fn run(&mut self, params: SystemParamItem<'_, Self::Param>);
}

macro_rules! impl_system_function {
    ($($P:ident),*) => {
        impl_system_param_tuple!($($P),*);

        #[allow(non_snake_case)]
        impl<Func, $($P: SystemParam),*> SystemParamFunction<fn($($P,)*)> for Func
        where
            Func: 'static,
            for<'a> &'a mut Func: FnMut($($P),*) + FnMut($(SystemParamItem<'_, $P>),*),
        {
            type Param = ($($P,)*);

            #[allow(clippy::too_many_arguments, clippy::unused_unit)]
            fn run(&mut self, params: SystemParamItem<'_, ($($P,)*)>) {
                // Calling through a helper pins the argument types to the higher-ranked
                // `FnMut(SystemParamItem<..>)` bound rather than `FnMut(P..)`.
                fn call_inner<$($P),*>(mut f: impl FnMut($($P),*), $($P: $P),*) {
                    f($($P),*);
                }
                let ($($P,)*) = params;
                call_inner(self, $($P),*);
            }
        }
    };
}

impl_system_function!();
impl_system_function!(P0);
impl_system_function!(P0, P1);
impl_system_function!(P0, P1, P2);
impl_system_function!(P0, P1, P2, P3);
impl_system_function!(P0, P1, P2, P3, P4);
impl_system_function!(P0, P1, P2, P3, P4, P5);
impl_system_function!(P0, P1, P2, P3, P4, P5, P6);
impl_system_function!(P0, P1, P2, P3, P4, P5, P6, P7);

struct FunctionSystem<F, Marker> {
    func: F,
    access: Access,
    name: &'static str,
    _marker: PhantomData<fn() -> Marker>,
}

impl<F, Marker> System for FunctionSystem<F, Marker>
where
    F: SystemParamFunction<Marker>,
    Marker: 'static,
{
    fn name(&self) -> &'static str {
        self.name
    }

    fn access(&self) -> &Access {
        &self.access
    }

    fn run(&mut self, world: &World) -> Result<(), EcsError> {
        let params = <F::Param as SystemParam>::fetch(world)?;
        self.func.run(params);
        Ok(())
    }
}

/// Conversion into a boxed [`System`], validating its access (FR-3.3).
pub trait IntoSystem<Marker> {
    /// Builds the system.
    ///
    /// # Errors
    /// Returns a [`SystemError`] wrapping [`EcsError::ConflictingAccess`] if two parameters
    /// alias the same component or resource.
    fn into_system(self) -> Result<Box<dyn System>, SystemError>;
}

impl<F, Marker> IntoSystem<Marker> for F
where
    F: SystemParamFunction<Marker>,
    Marker: 'static,
{
    fn into_system(self) -> Result<Box<dyn System>, SystemError> {
        let name = type_name::<F>();
        let mut access = Access::default();
        <F::Param as SystemParam>::add_access(&mut access).map_err(|error| SystemError {
            system: name,
            error,
        })?;
        Ok(Box::new(FunctionSystem {
            func: self,
            access,
            name,
            _marker: PhantomData,
        }))
    }
}

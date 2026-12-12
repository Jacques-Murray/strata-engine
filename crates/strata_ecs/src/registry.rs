//! The type registry: reflected component types by stable name (FR-5.4).

use crate::entity::Entity;
use crate::reflect::{Reflect, ReflectError, Value};
use crate::world::World;
use std::any::TypeId;
use std::collections::HashMap;
use std::fmt;

/// One registered component type: its names and type-erased accessors.
#[derive(Clone)]
pub struct TypeRegistration {
    name: String,
    type_id: TypeId,
    type_name: &'static str,
    get: fn(&World, Entity) -> Option<Value>,
    insert: fn(&mut World, Entity, &Value) -> Result<(), ReflectError>,
    has: fn(&World, Entity) -> bool,
    remove: fn(&mut World, Entity) -> bool,
}

impl TypeRegistration {
    fn of<T: Reflect>(name: String) -> Self {
        Self {
            name,
            type_id: TypeId::of::<T>(),
            type_name: std::any::type_name::<T>(),
            get: |world, entity| world.get::<T>(entity).map(|c| c.to_value()),
            insert: |world, entity, value| {
                let component = T::from_value(value)?;
                world
                    .insert(entity, component)
                    .map(|_| ())
                    .map_err(|e| ReflectError::new(e.to_string()))
            },
            has: |world, entity| world.has::<T>(entity),
            remove: |world, entity| world.remove::<T>(entity).is_some(),
        }
    }

    /// The stable name the type was registered under (what scene files store).
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The Rust type's [`TypeId`].
    #[must_use]
    pub const fn type_id(&self) -> TypeId {
        self.type_id
    }

    /// The Rust type's full path, for diagnostics. Not stable across compiler versions.
    #[must_use]
    pub const fn type_name(&self) -> &'static str {
        self.type_name
    }

    /// `entity`'s component of this type as a value, if it has one.
    #[must_use]
    pub fn get(&self, world: &World, entity: Entity) -> Option<Value> {
        (self.get)(world, entity)
    }

    /// Builds the component from `value` and inserts (or replaces) it on `entity`.
    ///
    /// # Errors
    /// Returns an error if `value` does not fit the type or `entity` is not live.
    pub fn insert(
        &self,
        world: &mut World,
        entity: Entity,
        value: &Value,
    ) -> Result<(), ReflectError> {
        (self.insert)(world, entity, value).map_err(|e| e.in_field(self.name.clone()))
    }

    /// Whether `entity` has a component of this type.
    #[must_use]
    pub fn has(&self, world: &World, entity: Entity) -> bool {
        (self.has)(world, entity)
    }

    /// Removes the component from `entity`; returns whether there was one.
    pub fn remove(&self, world: &mut World, entity: Entity) -> bool {
        (self.remove)(world, entity)
    }
}

impl fmt::Debug for TypeRegistration {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TypeRegistration")
            .field("name", &self.name)
            .field("type_name", &self.type_name)
            .finish_non_exhaustive()
    }
}

/// A name or type was registered twice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegistrationError {
    /// The name that was being registered.
    pub name: String,
    /// The Rust type that was being registered.
    pub type_name: &'static str,
}

impl fmt::Display for RegistrationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "cannot register `{}` as `{}`: the name or the type is already registered",
            self.type_name, self.name
        )
    }
}

impl std::error::Error for RegistrationError {}

/// Component types known by stable name, so scenes can be saved and loaded and the editor can
/// inspect components it was not compiled against (FR-5.4).
///
/// Names are chosen by the registering code (for example `"Transform2D"`) and are what scene
/// files store, so renaming or moving a Rust type does not break saved scenes. Iteration
/// follows registration order, which keeps saved files and editor panels stable.
#[derive(Debug, Clone, Default)]
pub struct TypeRegistry {
    registrations: Vec<TypeRegistration>,
    by_name: HashMap<String, usize>,
    by_type: HashMap<TypeId, usize>,
}

impl TypeRegistry {
    /// An empty registry.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// A registry with the `strata_core` types this crate knows: `Transform2D` and
    /// `Transform3D`.
    #[must_use]
    pub fn with_core_types() -> Self {
        let mut registry = Self::new();
        registry
            .register::<strata_core::Transform2D>("Transform2D")
            .unwrap_or_else(|_| unreachable!("empty registry"))
            .register::<strata_core::Transform3D>("Transform3D")
            .unwrap_or_else(|_| unreachable!("empty registry"));
        registry
    }

    /// Registers `T` under `name`.
    ///
    /// # Errors
    /// Returns an error, and changes nothing, if `name` or `T` is already registered.
    pub fn register<T: Reflect>(
        &mut self,
        name: impl Into<String>,
    ) -> Result<&mut Self, RegistrationError> {
        let name = name.into();
        let type_id = TypeId::of::<T>();
        if self.by_name.contains_key(&name) || self.by_type.contains_key(&type_id) {
            return Err(RegistrationError {
                name,
                type_name: std::any::type_name::<T>(),
            });
        }
        let index = self.registrations.len();
        self.by_name.insert(name.clone(), index);
        self.by_type.insert(type_id, index);
        self.registrations.push(TypeRegistration::of::<T>(name));
        Ok(self)
    }

    /// The registration named `name`.
    #[must_use]
    pub fn get(&self, name: &str) -> Option<&TypeRegistration> {
        self.by_name.get(name).map(|&i| &self.registrations[i])
    }

    /// The registration for `T`.
    #[must_use]
    pub fn get_of<T: 'static>(&self) -> Option<&TypeRegistration> {
        self.get_by_type_id(TypeId::of::<T>())
    }

    /// The registration for a [`TypeId`].
    #[must_use]
    pub fn get_by_type_id(&self, type_id: TypeId) -> Option<&TypeRegistration> {
        self.by_type.get(&type_id).map(|&i| &self.registrations[i])
    }

    /// Every registration, in registration order.
    pub fn iter(&self) -> impl Iterator<Item = &TypeRegistration> {
        self.registrations.iter()
    }

    /// Number of registered types.
    #[must_use]
    pub fn len(&self) -> usize {
        self.registrations.len()
    }

    /// Whether nothing is registered.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.registrations.is_empty()
    }

    /// Every registered component on `entity`, as `(name, value)` in registration order.
    #[must_use]
    pub fn components_of(&self, world: &World, entity: Entity) -> Vec<(&str, Value)> {
        self.registrations
            .iter()
            .filter_map(|r| r.get(world, entity).map(|v| (r.name(), v)))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use strata_core::Transform2D;

    #[derive(Debug, PartialEq)]
    struct Health(u32);

    impl Reflect for Health {
        fn to_value(&self) -> Value {
            self.0.to_value()
        }

        fn from_value(value: &Value) -> Result<Self, ReflectError> {
            u32::from_value(value).map(Self)
        }
    }

    struct NotRegistered;

    #[test]
    fn register_and_access_by_name_and_type() {
        let mut registry = TypeRegistry::with_core_types();
        registry.register::<Health>("Health").unwrap();
        assert_eq!(registry.len(), 3);
        assert!(!registry.is_empty());
        let names: Vec<_> = registry.iter().map(TypeRegistration::name).collect();
        assert_eq!(names, ["Transform2D", "Transform3D", "Health"]);

        let mut world = World::new();
        let e = world.spawn((Health(7), Transform2D::from_xy(1.0, 2.0)));
        let health = registry.get("Health").unwrap();
        assert_eq!(health.type_id(), TypeId::of::<Health>());
        assert!(health.type_name().ends_with("Health"));
        assert!(health.has(&world, e));
        assert_eq!(health.get(&world, e), Some(Value::Int(7)));

        health.insert(&mut world, e, &Value::Int(9)).unwrap();
        assert_eq!(*world.get::<Health>(e).unwrap(), Health(9));

        let comps = registry.components_of(&world, e);
        assert_eq!(comps.len(), 2);
        assert_eq!(comps[0].0, "Transform2D");

        assert!(registry.get_of::<Health>().unwrap().remove(&mut world, e));
        assert!(!health.has(&world, e));
        assert!(!health.remove(&mut world, e));
        assert!(registry.get_of::<NotRegistered>().is_none());
        assert!(registry.get("Nope").is_none());
    }

    #[test]
    fn duplicates_are_rejected() {
        let mut registry = TypeRegistry::new();
        registry.register::<Health>("Health").unwrap();
        let err = registry.register::<Health>("Health2").unwrap_err();
        assert_eq!(err.name, "Health2");
        assert!(registry.register::<Transform2D>("Health").is_err());
        assert_eq!(registry.len(), 1);
        assert!(err.to_string().contains("already registered"));
    }

    #[test]
    fn insert_errors_name_the_component() {
        let registry = TypeRegistry::with_core_types();
        let mut world = World::new();
        let e = world.spawn(());
        let reg = registry.get("Transform2D").unwrap();
        let err = reg.insert(&mut world, e, &Value::Int(1)).unwrap_err();
        assert_eq!(err.to_string(), "Transform2D: expected map, found integer");

        world.despawn(e);
        let ok_value = Transform2D::IDENTITY.to_value();
        let err = reg.insert(&mut world, e, &ok_value).unwrap_err();
        assert!(err.message().contains("no such entity"));
    }
}

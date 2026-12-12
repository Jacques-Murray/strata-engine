//! Scenes: saving and loading entities and their components as `.ron` (FR-5.3).

use serde::de::{self, Deserializer, MapAccess, SeqAccess, Visitor};
use serde::ser::{SerializeMap, Serializer};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::fmt;
use strata_ecs::{Entity, ReflectError, TypeRegistry, Value, World};

/// The map key that marks an entity reference in a scene file: `{"$entity": 3}`.
const ENTITY_KEY: &str = "$entity";

/// A saved set of entities and their registered components (FR-5.3).
///
/// Entities are numbered `0..n` in the file. Component values that refer to entities hold
/// those numbers (as `Value::Entity` with index = scene id), so references survive a save
/// and load into a world where entities get different handles. A reference to an entity that
/// was not saved becomes [`Entity::PLACEHOLDER`].
///
/// The `.ron` form looks like:
///
/// ```ron
/// (
///     entities: [
///         (
///             id: 0,
///             components: {
///                 "Transform2D": {"position": [10.0, 20.0], "rotation": 0.0, "scale": [1.0, 1.0]},
///             },
///         ),
///     ],
/// )
/// ```
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Scene {
    /// The entities, in file order.
    pub entities: Vec<SceneEntity>,
}

/// One entity in a [`Scene`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SceneEntity {
    /// The entity's number within the scene.
    pub id: u32,
    /// Component values by registered name.
    pub components: BTreeMap<String, Value>,
}

/// Why a scene could not be read, written or spawned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SceneError {
    /// The text is not a valid scene file, or the scene could not be written as text.
    Format(String),
    /// Two entities share an id.
    DuplicateId(u32),
    /// A component name is not in the type registry.
    UnknownComponent {
        /// The entity's scene id.
        id: u32,
        /// The unregistered name.
        name: String,
    },
    /// A component value does not fit its type.
    Component {
        /// The entity's scene id.
        id: u32,
        /// What did not fit, starting with the component name.
        error: ReflectError,
    },
}

impl fmt::Display for SceneError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Format(message) => write!(f, "invalid scene: {message}"),
            Self::DuplicateId(id) => write!(f, "entity id {id} appears more than once"),
            Self::UnknownComponent { id, name } => {
                write!(f, "entity {id}: component `{name}` is not registered")
            }
            Self::Component { id, error } => write!(f, "entity {id}: {error}"),
        }
    }
}

impl std::error::Error for SceneError {}

/// Rewrites every entity reference inside `value` with `map`.
fn remap(value: &mut Value, map: &mut impl FnMut(Entity) -> Entity) {
    value.visit_mut(&mut |v| {
        if let Value::Entity(e) = v {
            *e = map(*e);
        }
    });
}

impl Scene {
    /// Captures every live entity that has at least one registered component, in entity
    /// index order. Unregistered components are not saved.
    #[must_use]
    pub fn from_world(world: &World, registry: &TypeRegistry) -> Self {
        let saved: Vec<(Entity, Vec<(&str, Value)>)> = world
            .iter_entities()
            .map(|e| (e, registry.components_of(world, e)))
            .filter(|(_, components)| !components.is_empty())
            .collect();
        let ids: HashMap<Entity, u32> = saved
            .iter()
            .zip(0u32..)
            .map(|((e, _), id)| (*e, id))
            .collect();
        let entities = saved
            .into_iter()
            .zip(0u32..)
            .map(|((_, components), id)| SceneEntity {
                id,
                components: components
                    .into_iter()
                    .map(|(name, mut value)| {
                        remap(&mut value, &mut |e| {
                            ids.get(&e)
                                .map_or(Entity::PLACEHOLDER, |&id| scene_entity(id))
                        });
                        (name.to_owned(), value)
                    })
                    .collect(),
            })
            .collect();
        Self { entities }
    }

    /// Spawns the scene's entities into `world` and returns them in scene order. Entity
    /// references are pointed at the new entities.
    ///
    /// Either every entity is spawned or, on error, none is (any already spawned are
    /// despawned again).
    ///
    /// # Errors
    /// Returns an error for duplicate ids, unregistered component names, or values that do
    /// not fit their component type.
    pub fn spawn_into(
        &self,
        world: &mut World,
        registry: &TypeRegistry,
    ) -> Result<Vec<Entity>, SceneError> {
        let mut seen = std::collections::HashSet::new();
        for entity in &self.entities {
            if !seen.insert(entity.id) {
                return Err(SceneError::DuplicateId(entity.id));
            }
            if let Some(name) = entity
                .components
                .keys()
                .find(|name| registry.get(name).is_none())
            {
                return Err(SceneError::UnknownComponent {
                    id: entity.id,
                    name: name.clone(),
                });
            }
        }

        let spawned: Vec<Entity> = self.entities.iter().map(|_| world.spawn(())).collect();
        let by_id: HashMap<u32, Entity> = self
            .entities
            .iter()
            .zip(&spawned)
            .map(|(scene_entity, &e)| (scene_entity.id, e))
            .collect();
        let mut lookup = |e: Entity| {
            if e == Entity::PLACEHOLDER || e.generation() != 0 {
                return Entity::PLACEHOLDER;
            }
            by_id
                .get(&e.index())
                .copied()
                .unwrap_or(Entity::PLACEHOLDER)
        };

        for (scene_entity, &e) in self.entities.iter().zip(&spawned) {
            for (name, value) in &scene_entity.components {
                let mut value = value.clone();
                remap(&mut value, &mut lookup);
                let registration = registry
                    .get(name)
                    .unwrap_or_else(|| unreachable!("names were checked above"));
                if let Err(error) = registration.insert(world, e, &value) {
                    for &e in &spawned {
                        world.despawn(e);
                    }
                    return Err(SceneError::Component {
                        id: scene_entity.id,
                        error,
                    });
                }
            }
        }
        Ok(spawned)
    }

    /// Writes the scene as pretty-printed `.ron`.
    ///
    /// # Errors
    /// Returns [`SceneError::Format`] if a value cannot be written (for example a
    /// non-finite float, which `.ron` cannot read back).
    pub fn to_ron(&self) -> Result<String, SceneError> {
        let file = FileOut {
            entities: self
                .entities
                .iter()
                .map(|e| EntityOut {
                    id: e.id,
                    components: e
                        .components
                        .iter()
                        .map(|(k, v)| (k.as_str(), SerValue(v)))
                        .collect(),
                })
                .collect(),
        };
        // One line per component field; values nested deeper (vectors, enum payloads) stay
        // on that line. Line endings are `\n` on every platform (ron would use `\r\n` on
        // Windows), so a saved scene is the same file wherever it was written.
        let config = ron::ser::PrettyConfig::new()
            .new_line("\n".to_owned())
            .indentor("    ".to_owned())
            .depth_limit(5);
        ron::ser::to_string_pretty(&file, config).map_err(|e| SceneError::Format(e.to_string()))
    }

    /// Reads a scene from `.ron` text.
    ///
    /// # Errors
    /// Returns [`SceneError::Format`] if the text is not a valid scene file.
    pub fn from_ron(text: &str) -> Result<Self, SceneError> {
        let file: FileIn = ron::from_str(text).map_err(|e| SceneError::Format(e.to_string()))?;
        Ok(Self {
            entities: file
                .entities
                .into_iter()
                .map(|e| SceneEntity {
                    id: e.id,
                    components: e.components.into_iter().map(|(k, v)| (k, v.0)).collect(),
                })
                .collect(),
        })
    }
}

/// How an entity reference to scene entity `id` is held in memory.
#[allow(clippy::cast_lossless)] // `u64::from` is not const.
const fn scene_entity(id: u32) -> Entity {
    Entity::from_bits(id as u64)
}

// ------------------------------------------------------------------ file format

#[derive(Serialize)]
struct FileOut<'a> {
    entities: Vec<EntityOut<'a>>,
}

#[derive(Serialize)]
struct EntityOut<'a> {
    id: u32,
    components: BTreeMap<&'a str, SerValue<'a>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FileIn {
    entities: Vec<EntityIn>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EntityIn {
    id: u32,
    #[serde(default)]
    components: BTreeMap<String, DeValue>,
}

struct SerValue<'a>(&'a Value);

impl Serialize for SerValue<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self.0 {
            Value::Bool(b) => serializer.serialize_bool(*b),
            Value::Int(i) => serializer.serialize_i64(*i),
            Value::Float(f) => {
                if f.is_finite() {
                    serializer.serialize_f64(*f)
                } else {
                    Err(serde::ser::Error::custom(format!(
                        "cannot save the non-finite number {f}"
                    )))
                }
            }
            Value::Str(s) => serializer.serialize_str(s),
            Value::Entity(e) => {
                let id = if *e == Entity::PLACEHOLDER {
                    -1
                } else {
                    i64::from(e.index())
                };
                let mut map = serializer.serialize_map(Some(1))?;
                map.serialize_entry(ENTITY_KEY, &id)?;
                map.end()
            }
            Value::Option(None) => serializer.serialize_none(),
            Value::Option(Some(inner)) => serializer.serialize_some(&SerValue(inner)),
            Value::Seq(items) => serializer.collect_seq(items.iter().map(SerValue)),
            Value::Map(fields) => {
                let mut map = serializer.serialize_map(Some(fields.len()))?;
                for (k, v) in fields {
                    map.serialize_entry(k, &SerValue(v))?;
                }
                map.end()
            }
        }
    }
}

struct DeValue(Value);

impl<'de> Deserialize<'de> for DeValue {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(ValueVisitor).map(DeValue)
    }
}

struct ValueVisitor;

impl<'de> Visitor<'de> for ValueVisitor {
    type Value = Value;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a component value")
    }

    fn visit_bool<E: de::Error>(self, v: bool) -> Result<Value, E> {
        Ok(Value::Bool(v))
    }

    fn visit_i64<E: de::Error>(self, v: i64) -> Result<Value, E> {
        Ok(Value::Int(v))
    }

    fn visit_u64<E: de::Error>(self, v: u64) -> Result<Value, E> {
        i64::try_from(v)
            .map(Value::Int)
            .map_err(|_| E::custom(format!("integer {v} is too large")))
    }

    fn visit_f64<E: de::Error>(self, v: f64) -> Result<Value, E> {
        Ok(Value::Float(v))
    }

    fn visit_str<E: de::Error>(self, v: &str) -> Result<Value, E> {
        Ok(Value::Str(v.to_owned()))
    }

    fn visit_string<E: de::Error>(self, v: String) -> Result<Value, E> {
        Ok(Value::Str(v))
    }

    fn visit_none<E: de::Error>(self) -> Result<Value, E> {
        Ok(Value::Option(None))
    }

    fn visit_some<D: Deserializer<'de>>(self, d: D) -> Result<Value, D::Error> {
        DeValue::deserialize(d).map(|v| Value::Option(Some(Box::new(v.0))))
    }

    fn visit_unit<E: de::Error>(self) -> Result<Value, E> {
        Ok(Value::Map(Vec::new()))
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Value, A::Error> {
        let mut items = Vec::with_capacity(seq.size_hint().unwrap_or(0));
        while let Some(DeValue(v)) = seq.next_element()? {
            items.push(v);
        }
        Ok(Value::Seq(items))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Value, A::Error> {
        let mut fields = Vec::with_capacity(map.size_hint().unwrap_or(0));
        while let Some((k, DeValue(v))) = map.next_entry::<String, DeValue>()? {
            fields.push((k, v));
        }
        if let [(key, value)] = fields.as_slice() {
            if key == ENTITY_KEY {
                return match value {
                    Value::Int(-1) => Ok(Value::Entity(Entity::PLACEHOLDER)),
                    Value::Int(i) => u32::try_from(*i)
                        .map(|id| Value::Entity(scene_entity(id)))
                        .map_err(|_| de::Error::custom(format!("invalid entity id {i}"))),
                    _ => Err(de::Error::custom("an entity reference needs an integer id")),
                };
            }
        }
        Ok(Value::Map(fields))
    }
}

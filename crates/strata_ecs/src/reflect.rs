//! Reflection: converting components to and from a dynamic [`Value`] tree (FR-5.4).
//!
//! A type that implements [`Reflect`] can describe itself as a [`Value`] and be rebuilt from
//! one. Scenes (FR-5.3) store those values as `.ron` text, and the editor (FR-5.5) edits them
//! field by field. Derive it with `#[derive(Reflect)]`, or implement it by hand for types with
//! invariants (private fields, derived state).

use crate::entity::Entity;
use std::fmt;
use strata_core::math::{Quat, Vec2, Vec3, Vec4};
use strata_core::{Transform2D, Transform3D};

/// A dynamically typed value: the common shape of every reflected component.
///
/// - Structs are [`Value::Map`]s with fields in declaration order.
/// - Tuple structs, vectors, arrays and `glam` vectors are [`Value::Seq`]s.
/// - Unit enum variants are [`Value::Str`]s; variants with data are one-entry maps from the
///   variant name to its fields.
/// - [`Value::Entity`] marks entity references, so scenes can remap them on load.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    /// A boolean.
    Bool(bool),
    /// An integer.
    Int(i64),
    /// A floating-point number.
    Float(f64),
    /// A string.
    Str(String),
    /// A reference to another entity.
    Entity(Entity),
    /// An optional value.
    Option(Option<Box<Value>>),
    /// An ordered list.
    Seq(Vec<Value>),
    /// Named fields, in order.
    Map(Vec<(String, Value)>),
}

impl Value {
    /// A short name for the kind of value, for error messages.
    #[must_use]
    pub const fn kind(&self) -> &'static str {
        match self {
            Self::Bool(_) => "bool",
            Self::Int(_) => "integer",
            Self::Float(_) => "float",
            Self::Str(_) => "string",
            Self::Entity(_) => "entity",
            Self::Option(_) => "option",
            Self::Seq(_) => "sequence",
            Self::Map(_) => "map",
        }
    }

    /// The fields of a [`Value::Map`].
    ///
    /// # Errors
    /// Returns an error if `self` is not a map.
    pub fn as_map(&self) -> Result<&[(String, Value)], ReflectError> {
        match self {
            Self::Map(fields) => Ok(fields),
            other => Err(ReflectError::expected("map", other)),
        }
    }

    /// The items of a [`Value::Seq`].
    ///
    /// # Errors
    /// Returns an error if `self` is not a sequence.
    pub fn as_seq(&self) -> Result<&[Value], ReflectError> {
        match self {
            Self::Seq(items) => Ok(items),
            other => Err(ReflectError::expected("sequence", other)),
        }
    }

    /// Looks up `name` in a [`Value::Map`].
    #[must_use]
    pub fn get(&self, name: &str) -> Option<&Value> {
        match self {
            Self::Map(fields) => fields.iter().find(|(k, _)| k == name).map(|(_, v)| v),
            _ => None,
        }
    }

    /// Looks up `name` in a [`Value::Map`], mutably.
    pub fn get_mut(&mut self, name: &str) -> Option<&mut Value> {
        match self {
            Self::Map(fields) => fields.iter_mut().find(|(k, _)| k == name).map(|(_, v)| v),
            _ => None,
        }
    }

    /// Calls `f` on this value and every value nested in it, depth first. Used to remap
    /// entity references.
    pub fn visit_mut(&mut self, f: &mut impl FnMut(&mut Value)) {
        f(self);
        match self {
            Self::Option(Some(inner)) => inner.visit_mut(f),
            Self::Seq(items) => items.iter_mut().for_each(|v| v.visit_mut(f)),
            Self::Map(fields) => fields.iter_mut().for_each(|(_, v)| v.visit_mut(f)),
            _ => {}
        }
    }
}

/// Why a [`Value`] could not be turned back into a type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReflectError {
    path: Vec<String>,
    message: String,
}

impl ReflectError {
    /// An error with a free-form message.
    #[must_use]
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            path: Vec::new(),
            message: message.into(),
        }
    }

    /// "expected X, found Y".
    #[must_use]
    pub fn expected(expected: &str, found: &Value) -> Self {
        Self::new(format!("expected {expected}, found {}", found.kind()))
    }

    /// A required field is absent.
    #[must_use]
    pub fn missing_field(name: &str) -> Self {
        Self::new(format!("missing field `{name}`"))
    }

    /// An enum variant name is not known.
    #[must_use]
    pub fn unknown_variant(name: &str) -> Self {
        Self::new(format!("unknown variant `{name}`"))
    }

    /// Prefixes the error's location with a field or index name.
    #[must_use]
    pub fn in_field(mut self, name: impl Into<String>) -> Self {
        self.path.insert(0, name.into());
        self
    }

    /// The message, without the location.
    #[must_use]
    pub fn message(&self) -> &str {
        &self.message
    }
}

impl fmt::Display for ReflectError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.path.is_empty() {
            f.write_str(&self.message)
        } else {
            write!(f, "{}: {}", self.path.join("."), self.message)
        }
    }
}

impl std::error::Error for ReflectError {}

/// A type that can be converted to and from a [`Value`] (FR-5.4).
///
/// `from_value(&x.to_value())` must rebuild an equal `x`. Derive it with
/// `#[derive(Reflect)]`; `#[reflect(skip)]` on a field leaves it out and fills it with
/// `Default::default()` when rebuilding.
pub trait Reflect: Sized + 'static {
    /// Describes `self` as a value.
    fn to_value(&self) -> Value;

    /// Rebuilds a value of this type.
    ///
    /// # Errors
    /// Returns a [`ReflectError`] if `value` does not have the expected shape.
    fn from_value(value: &Value) -> Result<Self, ReflectError>;
}

/// Reads a required field of a struct map. Used by `#[derive(Reflect)]`.
///
/// # Errors
/// Returns an error if `value` is not a map, the field is missing, or the field's value does
/// not fit `T`; the error names the field.
pub fn field<T: Reflect>(value: &Value, name: &str) -> Result<T, ReflectError> {
    let fields = value.as_map()?;
    let item = fields
        .iter()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v)
        .ok_or_else(|| ReflectError::missing_field(name))?;
    T::from_value(item).map_err(|e| e.in_field(name))
}

/// Reads item `index` of a sequence. Used by `#[derive(Reflect)]`.
///
/// # Errors
/// Returns an error if `value` is not a long enough sequence or the item does not fit `T`.
pub fn element<T: Reflect>(value: &Value, index: usize) -> Result<T, ReflectError> {
    let items = value.as_seq()?;
    let item = items
        .get(index)
        .ok_or_else(|| ReflectError::new(format!("missing element {index}")))?;
    T::from_value(item).map_err(|e| e.in_field(index.to_string()))
}

// ------------------------------------------------------------------ primitives

impl Reflect for bool {
    fn to_value(&self) -> Value {
        Value::Bool(*self)
    }

    fn from_value(value: &Value) -> Result<Self, ReflectError> {
        match value {
            Value::Bool(b) => Ok(*b),
            other => Err(ReflectError::expected("bool", other)),
        }
    }
}

macro_rules! reflect_int {
    ($($t:ty),+) => {$(
        impl Reflect for $t {
            fn to_value(&self) -> Value {
                // Values above i64::MAX (only possible for u64/usize) are clamped; the
                // round trip of such values is not supported.
                Value::Int(i64::try_from(*self).unwrap_or(i64::MAX))
            }

            fn from_value(value: &Value) -> Result<Self, ReflectError> {
                match value {
                    Value::Int(i) => <$t>::try_from(*i).map_err(|_| {
                        ReflectError::new(format!(
                            "{i} is out of range for {}",
                            stringify!($t)
                        ))
                    }),
                    other => Err(ReflectError::expected("integer", other)),
                }
            }
        }
    )+};
}

reflect_int!(i8, i16, i32, i64, isize, u8, u16, u32, u64, usize);

impl Reflect for f64 {
    fn to_value(&self) -> Value {
        Value::Float(*self)
    }

    fn from_value(value: &Value) -> Result<Self, ReflectError> {
        match value {
            Value::Float(f) => Ok(*f),
            // Text formats may write whole numbers without a decimal point.
            #[allow(clippy::cast_precision_loss)]
            Value::Int(i) => Ok(*i as f64),
            other => Err(ReflectError::expected("float", other)),
        }
    }
}

impl Reflect for f32 {
    fn to_value(&self) -> Value {
        // The f64 with the same shortest decimal form, so `0.6_f32` is stored as `0.6` rather
        // than `0.6000000238418579`. Converting back to f32 gives the original bits.
        Value::Float(
            self.to_string()
                .parse()
                .unwrap_or_else(|_| f64::from(*self)),
        )
    }

    fn from_value(value: &Value) -> Result<Self, ReflectError> {
        // An f32 widened to f64 and back is exact; other f64 values round to nearest.
        #[allow(clippy::cast_possible_truncation)]
        f64::from_value(value).map(|f| f as f32)
    }
}

impl Reflect for String {
    fn to_value(&self) -> Value {
        Value::Str(self.clone())
    }

    fn from_value(value: &Value) -> Result<Self, ReflectError> {
        match value {
            Value::Str(s) => Ok(s.clone()),
            other => Err(ReflectError::expected("string", other)),
        }
    }
}

impl Reflect for Entity {
    fn to_value(&self) -> Value {
        Value::Entity(*self)
    }

    fn from_value(value: &Value) -> Result<Self, ReflectError> {
        match value {
            Value::Entity(e) => Ok(*e),
            other => Err(ReflectError::expected("entity", other)),
        }
    }
}

impl<T: Reflect> Reflect for Option<T> {
    fn to_value(&self) -> Value {
        Value::Option(self.as_ref().map(|v| Box::new(v.to_value())))
    }

    fn from_value(value: &Value) -> Result<Self, ReflectError> {
        match value {
            Value::Option(None) => Ok(None),
            Value::Option(Some(inner)) => T::from_value(inner).map(Some),
            other => Err(ReflectError::expected("option", other)),
        }
    }
}

impl<T: Reflect> Reflect for Vec<T> {
    fn to_value(&self) -> Value {
        Value::Seq(self.iter().map(Reflect::to_value).collect())
    }

    fn from_value(value: &Value) -> Result<Self, ReflectError> {
        value
            .as_seq()?
            .iter()
            .enumerate()
            .map(|(i, v)| T::from_value(v).map_err(|e| e.in_field(i.to_string())))
            .collect()
    }
}

impl<T: Reflect, const N: usize> Reflect for [T; N] {
    fn to_value(&self) -> Value {
        Value::Seq(self.iter().map(Reflect::to_value).collect())
    }

    fn from_value(value: &Value) -> Result<Self, ReflectError> {
        let items: Vec<T> = Vec::from_value(value)?;
        let len = items.len();
        items
            .try_into()
            .map_err(|_| ReflectError::new(format!("expected {N} elements, found {len}")))
    }
}

macro_rules! reflect_vector {
    ($t:ty, $n:literal, $from:path, $to:ident) => {
        impl Reflect for $t {
            fn to_value(&self) -> Value {
                self.$to().to_value()
            }

            fn from_value(value: &Value) -> Result<Self, ReflectError> {
                <[f32; $n]>::from_value(value).map($from)
            }
        }
    };
}

reflect_vector!(Vec2, 2, Vec2::from_array, to_array);
reflect_vector!(Vec3, 3, Vec3::from_array, to_array);
reflect_vector!(Vec4, 4, Vec4::from_array, to_array);
// `[x, y, z, w]`, exactly as stored; not normalised, so values round-trip.
reflect_vector!(Quat, 4, Quat::from_array, to_array);

impl Reflect for Transform2D {
    fn to_value(&self) -> Value {
        Value::Map(vec![
            ("position".into(), self.position.to_value()),
            ("rotation".into(), self.rotation.to_value()),
            ("scale".into(), self.scale.to_value()),
        ])
    }

    fn from_value(value: &Value) -> Result<Self, ReflectError> {
        Ok(Self {
            position: field(value, "position")?,
            rotation: field(value, "rotation")?,
            scale: field(value, "scale")?,
        })
    }
}

impl Reflect for Transform3D {
    fn to_value(&self) -> Value {
        Value::Map(vec![
            ("translation".into(), self.translation.to_value()),
            ("rotation".into(), self.rotation.to_value()),
            ("scale".into(), self.scale.to_value()),
        ])
    }

    fn from_value(value: &Value) -> Result<Self, ReflectError> {
        Ok(Self {
            translation: field(value, "translation")?,
            rotation: field(value, "rotation")?,
            scale: field(value, "scale")?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[allow(clippy::needless_pass_by_value)]
    fn round_trip<T: Reflect + PartialEq + fmt::Debug>(v: T) {
        assert_eq!(T::from_value(&v.to_value()).unwrap(), v);
    }

    #[test]
    fn primitives_round_trip() {
        round_trip(true);
        round_trip(-5i8);
        round_trip(u32::MAX);
        round_trip(i64::MIN);
        round_trip(1.5f32);
        round_trip(0.1f32);
        round_trip(f64::MAX);
        round_trip(String::from("hi"));
        round_trip(Entity::from_bits(42));
        round_trip(Some(3u8));
        round_trip(None::<u8>);
        round_trip(vec![1u16, 2, 3]);
        round_trip([0.5f32; 4]);
        round_trip(Vec2::new(1.0, -2.0));
        round_trip(Vec3::new(1.0, 2.0, 3.0));
        round_trip(Quat::from_xyzw(0.0, 0.6, 0.0, 0.8));
        round_trip(
            Transform3D::from_xyz(1.0, -2.0, 3.5)
                .with_rotation(Quat::from_rotation_y(0.5))
                .with_scale(Vec3::new(1.0, 2.0, 0.5)),
        );
        round_trip(Vec4::ONE);
        round_trip(
            Transform2D::from_xy(3.0, 4.0)
                .with_rotation(0.25)
                .with_scale(Vec2::splat(2.0)),
        );
    }

    #[test]
    fn f32_values_keep_their_short_decimal_form() {
        assert_eq!(0.6_f32.to_value(), Value::Float(0.6));
        for x in [0.6_f32, 1.0e-7, f32::MAX, -3.25, 1.0 / 3.0] {
            assert_eq!(
                f32::from_value(&x.to_value()).unwrap().to_bits(),
                x.to_bits()
            );
        }
        assert!(f32::from_value(&f32::NAN.to_value()).unwrap().is_nan());
        assert_eq!(f32::INFINITY.to_value(), Value::Float(f64::INFINITY));
    }

    #[test]
    fn integers_coerce_to_floats_but_not_back() {
        assert!((f32::from_value(&Value::Int(3)).unwrap() - 3.0).abs() < f32::EPSILON);
        assert!(i32::from_value(&Value::Float(3.0)).is_err());
        assert!(u8::from_value(&Value::Int(300)).is_err());
        assert!(u8::from_value(&Value::Int(-1)).is_err());
    }

    #[test]
    fn errors_name_the_failing_field() {
        let bad = Value::Map(vec![
            ("position".into(), Value::Seq(vec![Value::Float(1.0)])),
            ("rotation".into(), Value::Float(0.0)),
            ("scale".into(), Value::Seq(vec![Value::Float(1.0); 2])),
        ]);
        let err = Transform2D::from_value(&bad).unwrap_err();
        assert_eq!(err.to_string(), "position: expected 2 elements, found 1");

        let bad_item = Value::Seq(vec![Value::Int(1), Value::Str("x".into())]);
        let err = Vec::<u8>::from_value(&bad_item).unwrap_err();
        assert_eq!(err.to_string(), "1: expected integer, found string");

        let missing = Value::Map(vec![]);
        let err = Transform2D::from_value(&missing).unwrap_err();
        assert_eq!(err.message(), "missing field `position`");
    }

    #[test]
    fn value_helpers() {
        let mut v = Transform2D::IDENTITY.to_value();
        assert_eq!(v.kind(), "map");
        assert!(v.get("rotation").is_some());
        assert!(v.get("nope").is_none());
        *v.get_mut("rotation").unwrap() = Value::Float(1.0);
        assert!((Transform2D::from_value(&v).unwrap().rotation - 1.0).abs() < f32::EPSILON);
        assert!(Value::Int(1).as_map().is_err());
        assert!(Value::Int(1).as_seq().is_err());

        let mut nested = Value::Seq(vec![
            Value::Entity(Entity::from_bits(1)),
            Value::Option(Some(Box::new(Value::Entity(Entity::from_bits(2))))),
        ]);
        let mut seen = 0;
        nested.visit_mut(&mut |v| {
            if let Value::Entity(e) = v {
                *e = Entity::PLACEHOLDER;
                seen += 1;
            }
        });
        assert_eq!(seen, 2);
        assert_eq!(
            nested.as_seq().unwrap()[0],
            Value::Entity(Entity::PLACEHOLDER)
        );
    }
}

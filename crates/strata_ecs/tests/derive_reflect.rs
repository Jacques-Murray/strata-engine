//! `#[derive(Reflect)]` on every supported shape.

use strata_ecs::{Entity, Reflect, ReflectError, Value};

#[derive(Debug, PartialEq, Reflect)]
struct Named {
    hp: u32,
    name: String,
    target: Option<Entity>,
    #[reflect(skip)]
    cache: Vec<u8>,
}

#[derive(Debug, PartialEq, Reflect)]
struct Pair(f32, #[reflect(skip)] u8, i16);

#[derive(Debug, PartialEq, Reflect)]
struct Marker;

#[derive(Debug, PartialEq, Reflect)]
struct Name(String, #[reflect(skip)] u8);

#[derive(Debug, PartialEq, Reflect)]
enum Mode {
    Idle,
    Walk { speed: f32 },
    Follow(Entity, #[reflect(skip)] u8, f32),
    Say(String),
}

#[derive(Debug, PartialEq, Reflect)]
struct Wrapper<T> {
    inner: T,
}

#[derive(Debug, PartialEq, Reflect)]
enum Never {}

fn round_trip<T: Reflect + PartialEq + std::fmt::Debug>(v: &T) -> Value {
    let value = v.to_value();
    assert_eq!(&T::from_value(&value).unwrap(), v);
    value
}

fn s(x: &str) -> String {
    x.to_owned()
}

#[test]
fn named_struct_is_a_map_in_declaration_order() {
    let v = Named {
        hp: 3,
        name: s("orc"),
        target: Some(Entity::from_bits(5)),
        cache: Vec::new(),
    };
    let value = round_trip(&v);
    assert_eq!(
        value,
        Value::Map(vec![
            (s("hp"), Value::Int(3)),
            (s("name"), Value::Str(s("orc"))),
            (
                s("target"),
                Value::Option(Some(Box::new(Value::Entity(Entity::from_bits(5)))))
            ),
        ])
    );
}

#[test]
fn skipped_fields_are_defaulted() {
    let v = Named {
        hp: 1,
        name: s(""),
        target: None,
        cache: vec![1, 2],
    };
    let back = Named::from_value(&v.to_value()).unwrap();
    assert_eq!(back.cache, Vec::<u8>::new());

    let pair = Pair(1.5, 9, -2);
    assert_eq!(
        pair.to_value(),
        Value::Seq(vec![Value::Float(1.5), Value::Int(-2)])
    );
    assert_eq!(
        Pair::from_value(&pair.to_value()).unwrap(),
        Pair(1.5, 0, -2)
    );
}

#[test]
fn newtypes_are_transparent() {
    assert_eq!(Name(s("a"), 3).to_value(), Value::Str(s("a")));
    assert_eq!(
        Name::from_value(&Value::Str(s("a"))).unwrap(),
        Name(s("a"), 0)
    );
    assert_eq!(
        round_trip(&Mode::Say(s("hi"))),
        Value::Map(vec![(s("Say"), Value::Str(s("hi")))])
    );
    assert_eq!(
        Name::from_value(&Value::Int(1)).unwrap_err().to_string(),
        "expected string, found integer"
    );
}

#[test]
fn unit_struct_and_generics() {
    assert_eq!(round_trip(&Marker), Value::Map(vec![]));
    assert!(Marker::from_value(&Value::Int(0)).is_err());
    round_trip(&Wrapper { inner: Mode::Idle });
    round_trip(&Wrapper { inner: [1u8, 2, 3] });
}

#[test]
fn enums_use_names() {
    assert_eq!(round_trip(&Mode::Idle), Value::Str(s("Idle")));
    assert_eq!(
        round_trip(&Mode::Walk { speed: 2.0 }),
        Value::Map(vec![(
            s("Walk"),
            Value::Map(vec![(s("speed"), Value::Float(2.0))])
        )])
    );
    let follow = Mode::Follow(Entity::from_bits(1), 7, 0.5);
    let back = Mode::from_value(&follow.to_value()).unwrap();
    assert_eq!(back, Mode::Follow(Entity::from_bits(1), 0, 0.5));
}

#[test]
fn errors_carry_paths() {
    let err = |v: Value| Mode::from_value(&v).unwrap_err().to_string();
    assert_eq!(err(Value::Str(s("Run"))), "unknown variant `Run`");
    assert_eq!(err(Value::Int(1)), "expected enum variant, found integer");
    assert_eq!(
        err(Value::Map(vec![(s("Walk"), Value::Map(vec![]))])),
        "Walk: missing field `speed`"
    );
    assert_eq!(
        err(Value::Map(vec![(s("Fly"), Value::Map(vec![]))])),
        "unknown variant `Fly`"
    );
    // A unit variant written as a map is not a data variant.
    assert_eq!(
        err(Value::Map(vec![(s("Idle"), Value::Map(vec![]))])),
        "unknown variant `Idle`"
    );

    let bad = Value::Map(vec![(
        s("inner"),
        Value::Map(vec![(
            s("Walk"),
            Value::Map(vec![(s("speed"), Value::Str(s("x")))]),
        )]),
    )]);
    let e: ReflectError = Wrapper::<Mode>::from_value(&bad).unwrap_err();
    assert_eq!(
        e.to_string(),
        "inner.Walk.speed: expected float, found string"
    );

    assert!(Never::from_value(&Value::Str(s("A"))).is_err());
}

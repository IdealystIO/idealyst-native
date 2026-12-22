//! Shapes of Rust types read from their serde `Deserialize` impls.
//!
//! A derived `Deserialize` tells its deserializer exactly what it expects:
//! `deserialize_struct(name, FIELDS, …)`, `deserialize_enum(name,
//! VARIANTS, …)`, `deserialize_option`, `deserialize_f32` and so on. The
//! [`Tracer`] is a deserializer that records each request as a [`Shape`]
//! and answers it with a sample value, so the type's own impl walks the
//! tracer through its whole structure.
//!
//! An enum picks one variant per visit, taking its variants in turn, so
//! the root type is traced again until every enum met has had every
//! variant visited (close to the method serde-reflection uses). A recursive enum (`TrackSize::Minmax` holds two
//! `TrackSize`s) takes variant 0 when it meets itself, which ends the
//! recursion as long as variant 0 doesn't recurse; [`MAX_DEPTH`] stops a
//! type where it does, as an error instead of a stack overflow.
//!
//! Two shapes are recognised by name, because their serde form isn't
//! their meaning:
//! - `Tokenized<T>` crosses as a private `Repr` enum with `Literal(T)` and
//!   `Token { name, fallback }`; it becomes [`Shape::Tokenized`], and the
//!   generic `Repr` never enters the type table (it would collide across
//!   its `T`s).
//! - `Color` is a newtype over its CSS string; it becomes [`Shape::Color`].
//!
//! A type whose impl calls `deserialize_any` (an untagged enum) can't be
//! traced and fails with an error naming it.

use std::collections::BTreeMap;
use std::fmt;

use serde::de::value::StrDeserializer;
use serde::de::{self, DeserializeOwned, DeserializeSeed, Deserializer, EnumAccess, MapAccess, SeqAccess, VariantAccess, Visitor};

use crate::{Field, Payload, Shape, TypeSchema, Variant};

/// Deepest nesting a trace follows before calling the type unbounded.
const MAX_DEPTH: usize = 64;
/// Most passes over one root before calling its enums untraceable.
const MAX_PASSES: usize = 512;

#[derive(Debug)]
pub struct TraceError(pub String);

impl fmt::Display for TraceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for TraceError {}

impl de::Error for TraceError {
    fn custom<T: fmt::Display>(msg: T) -> Self {
        TraceError(msg.to_string())
    }
}

type Result<T> = std::result::Result<T, TraceError>;

struct EnumProgress {
    variants: &'static [&'static str],
    payloads: Vec<Option<Payload>>,
    /// Visits so far: each visit takes the next variant in turn.
    visits: usize,
}

/// The types met so far, across every root traced into it.
#[derive(Default)]
pub struct Registry {
    structs: BTreeMap<String, TypeSchema>,
    enums: BTreeMap<String, EnumProgress>,
    stack: Vec<String>,
}

impl Registry {
    /// Trace `T`, returning its shape; the types it names land in the
    /// registry.
    pub fn trace<T: DeserializeOwned>(&mut self) -> Result<Shape> {
        for _ in 0..MAX_PASSES {
            let mut shape = Shape::Unit;
            T::deserialize(Tracer { reg: self, out: &mut shape })?;
            if self.enums.values().all(|e| e.payloads.iter().all(Option::is_some)) {
                return Ok(shape);
            }
        }
        let missing: Vec<String> = self
            .enums
            .iter()
            .flat_map(|(name, e)| {
                e.variants.iter().zip(&e.payloads).filter(|(_, p)| p.is_none()).map(move |(v, _)| format!("{name}::{v}"))
            })
            .collect();
        Err(TraceError(format!(
            "{}: these variants were never reached: {}",
            std::any::type_name::<T>(),
            missing.join(", ")
        )))
    }

    /// Every named type traced, by name.
    pub fn into_types(self) -> BTreeMap<String, TypeSchema> {
        let mut types = self.structs;
        for (name, e) in self.enums {
            let variants = e
                .variants
                .iter()
                .zip(e.payloads)
                .map(|(v, p)| Variant { name: (*v).to_string(), payload: p.unwrap_or(Payload::Unit) })
                .collect();
            types.insert(name, TypeSchema::Enum { variants });
        }
        types
    }

    fn put_struct(&mut self, name: &str, schema: TypeSchema) -> Result<()> {
        match self.structs.get(name) {
            Some(existing) if *existing != schema => {
                Err(TraceError(format!("two different types are both named `{name}`")))
            }
            _ => {
                self.structs.insert(name.to_string(), schema);
                Ok(())
            }
        }
    }

    fn enter(&mut self, name: &str) -> Result<()> {
        if self.stack.len() >= MAX_DEPTH {
            return Err(TraceError(format!("`{name}` nests deeper than {MAX_DEPTH}: {:?}", self.stack)));
        }
        self.stack.push(name.to_string());
        Ok(())
    }
}

struct Tracer<'a> {
    reg: &'a mut Registry,
    out: &'a mut Shape,
}

impl<'a> Tracer<'a> {
    fn sub<'b>(reg: &'b mut Registry, out: &'b mut Shape) -> Tracer<'b> {
        Tracer { reg, out }
    }
}

macro_rules! leaf {
    ($($method:ident => $shape:expr, $visit:ident($($sample:expr)?);)*) => {$(
        fn $method<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
            *self.out = $shape;
            visitor.$visit($($sample)?)
        }
    )*};
}

impl<'de, 'a> Deserializer<'de> for Tracer<'a> {
    type Error = TraceError;

    fn deserialize_any<V: Visitor<'de>>(self, _visitor: V) -> Result<V::Value> {
        Err(TraceError(format!(
            "a type under {:?} asks for any value (an untagged or self-describing form), which has no shape",
            self.reg.stack
        )))
    }

    leaf! {
        deserialize_bool => Shape::Bool, visit_bool(false);
        deserialize_i8 => Shape::Number { integer: true }, visit_i8(0);
        deserialize_i16 => Shape::Number { integer: true }, visit_i16(0);
        deserialize_i32 => Shape::Number { integer: true }, visit_i32(0);
        deserialize_i64 => Shape::Number { integer: true }, visit_i64(0);
        deserialize_u8 => Shape::Number { integer: true }, visit_u8(0);
        deserialize_u16 => Shape::Number { integer: true }, visit_u16(0);
        deserialize_u32 => Shape::Number { integer: true }, visit_u32(0);
        deserialize_u64 => Shape::Number { integer: true }, visit_u64(0);
        deserialize_f32 => Shape::Number { integer: false }, visit_f32(0.0);
        deserialize_f64 => Shape::Number { integer: false }, visit_f64(0.0);
        deserialize_char => Shape::Text, visit_char('a');
        deserialize_str => Shape::Text, visit_str("");
        deserialize_string => Shape::Text, visit_str("");
        deserialize_unit => Shape::Unit, visit_unit();
    }

    fn deserialize_bytes<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        *self.out = Shape::List { of: Box::new(Shape::Number { integer: true }) };
        visitor.visit_bytes(&[])
    }

    fn deserialize_byte_buf<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        self.deserialize_bytes(visitor)
    }

    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        let mut inner = Shape::Unit;
        let value = visitor.visit_some(Tracer::sub(self.reg, &mut inner))?;
        *self.out = Shape::Option { of: Box::new(inner) };
        Ok(value)
    }

    fn deserialize_unit_struct<V: Visitor<'de>>(self, name: &'static str, visitor: V) -> Result<V::Value> {
        self.reg.put_struct(name, TypeSchema::Struct { fields: Vec::new() })?;
        *self.out = Shape::Named { name: name.to_string() };
        visitor.visit_unit()
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(self, name: &'static str, visitor: V) -> Result<V::Value> {
        let mut inner = Shape::Unit;
        let value = visitor.visit_newtype_struct(Tracer::sub(self.reg, &mut inner))?;
        if name == "Color" && inner == Shape::Text {
            *self.out = Shape::Color;
        } else {
            self.reg.put_struct(name, TypeSchema::Newtype { of: inner })?;
            *self.out = Shape::Named { name: name.to_string() };
        }
        Ok(value)
    }

    fn deserialize_seq<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        let mut items = vec![Shape::Unit];
        let value = visitor.visit_seq(Seq { reg: self.reg, items: &mut items, next: 0 })?;
        let item = items.pop().unwrap_or(Shape::Unit);
        *self.out = Shape::List { of: Box::new(item) };
        Ok(value)
    }

    fn deserialize_tuple<V: Visitor<'de>>(self, len: usize, visitor: V) -> Result<V::Value> {
        let mut items = vec![Shape::Unit; len];
        let value = visitor.visit_seq(Seq { reg: self.reg, items: &mut items, next: 0 })?;
        *self.out = Shape::Tuple { items };
        Ok(value)
    }

    fn deserialize_tuple_struct<V: Visitor<'de>>(
        self,
        name: &'static str,
        len: usize,
        visitor: V,
    ) -> Result<V::Value> {
        let mut items = vec![Shape::Unit; len];
        let value = visitor.visit_seq(Seq { reg: self.reg, items: &mut items, next: 0 })?;
        self.reg.put_struct(name, TypeSchema::TupleStruct { items })?;
        *self.out = Shape::Named { name: name.to_string() };
        Ok(value)
    }

    fn deserialize_map<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        let (mut key, mut val) = (Shape::Unit, Shape::Unit);
        let value = visitor.visit_map(OneEntry { reg: self.reg, key: &mut key, value: &mut val, done: false })?;
        *self.out = Shape::Map { key: Box::new(key), value: Box::new(val) };
        Ok(value)
    }

    fn deserialize_struct<V: Visitor<'de>>(
        self,
        name: &'static str,
        fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value> {
        if self.reg.stack.iter().any(|s| s == name) {
            return Err(TraceError(format!("struct `{name}` contains itself with no enum to end it")));
        }
        self.reg.enter(name)?;
        let mut shapes = vec![Shape::Unit; fields.len()];
        let value = visitor.visit_map(StructMap { reg: self.reg, fields, shapes: &mut shapes, next: 0 })?;
        self.reg.stack.pop();
        let fields =
            fields.iter().zip(shapes).map(|(n, shape)| Field { name: (*n).to_string(), shape }).collect();
        self.reg.put_struct(name, TypeSchema::Struct { fields })?;
        *self.out = Shape::Named { name: name.to_string() };
        Ok(value)
    }

    fn deserialize_enum<V: Visitor<'de>>(
        self,
        name: &'static str,
        variants: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value> {
        // `Tokenized<T>`'s private serde form (see the module docs).
        if name == "Repr" && variants == ["Literal", "Token"] {
            let mut payload = None;
            let value = visitor.visit_enum(Enum { reg: self.reg, variant: "Literal", payload: &mut payload })?;
            let of = match payload {
                Some(Payload::Newtype { of }) => of,
                other => return Err(TraceError(format!("Tokenized's Literal carried {other:?}"))),
            };
            *self.out = Shape::Tokenized { of: Box::new(of) };
            return Ok(value);
        }
        if variants.is_empty() {
            return Err(TraceError(format!("enum `{name}` has no variants")));
        }
        let recursing = self.reg.stack.iter().any(|s| s == name);
        let progress = self.reg.enums.entry(name.to_string()).or_insert_with(|| EnumProgress {
            variants,
            payloads: vec![None; variants.len()],
            visits: 0,
        });
        if progress.variants != variants {
            return Err(TraceError(format!("two different enums are both named `{name}`")));
        }
        // Round robin, not "first untraced": an enum nested in one variant
        // of another (`RadialExtent` inside `GradientKind::Radial`) is only
        // visited on the passes that pick that variant, so every enum keeps
        // cycling until all of them are complete.
        let index = if recursing {
            0
        } else {
            progress.visits += 1;
            (progress.visits - 1) % variants.len()
        };
        self.reg.enter(name)?;
        let mut payload = None;
        let value = visitor.visit_enum(Enum { reg: self.reg, variant: variants[index], payload: &mut payload })?;
        self.reg.stack.pop();
        if let Some(e) = self.reg.enums.get_mut(name) {
            e.payloads[index] = payload;
        }
        *self.out = Shape::Named { name: name.to_string() };
        Ok(value)
    }

    fn deserialize_identifier<V: Visitor<'de>>(self, _visitor: V) -> Result<V::Value> {
        Err(TraceError("an identifier outside a struct or enum".into()))
    }

    fn deserialize_ignored_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        visitor.visit_unit()
    }
}

/// A sequence of exactly `items.len()` elements, each traced into its slot.
struct Seq<'a> {
    reg: &'a mut Registry,
    items: &'a mut Vec<Shape>,
    next: usize,
}

impl<'de, 'a> SeqAccess<'de> for Seq<'a> {
    type Error = TraceError;

    fn next_element_seed<T: DeserializeSeed<'de>>(&mut self, seed: T) -> Result<Option<T::Value>> {
        if self.next >= self.items.len() {
            return Ok(None);
        }
        let i = self.next;
        self.next += 1;
        seed.deserialize(Tracer::sub(self.reg, &mut self.items[i])).map(Some)
    }
}

/// A map of one entry.
struct OneEntry<'a> {
    reg: &'a mut Registry,
    key: &'a mut Shape,
    value: &'a mut Shape,
    done: bool,
}

impl<'de, 'a> MapAccess<'de> for OneEntry<'a> {
    type Error = TraceError;

    fn next_key_seed<K: DeserializeSeed<'de>>(&mut self, seed: K) -> Result<Option<K::Value>> {
        if self.done {
            return Ok(None);
        }
        self.done = true;
        seed.deserialize(Tracer::sub(self.reg, self.key)).map(Some)
    }

    fn next_value_seed<V: DeserializeSeed<'de>>(&mut self, seed: V) -> Result<V::Value> {
        seed.deserialize(Tracer::sub(self.reg, self.value))
    }
}

/// A struct's fields, in declaration order, each traced into its slot.
struct StructMap<'a> {
    reg: &'a mut Registry,
    fields: &'static [&'static str],
    shapes: &'a mut Vec<Shape>,
    next: usize,
}

impl<'de, 'a> MapAccess<'de> for StructMap<'a> {
    type Error = TraceError;

    fn next_key_seed<K: DeserializeSeed<'de>>(&mut self, seed: K) -> Result<Option<K::Value>> {
        let Some(field) = self.fields.get(self.next) else { return Ok(None) };
        seed.deserialize(StrDeserializer::<TraceError>::new(field)).map(Some)
    }

    fn next_value_seed<V: DeserializeSeed<'de>>(&mut self, seed: V) -> Result<V::Value> {
        let i = self.next;
        self.next += 1;
        seed.deserialize(Tracer::sub(self.reg, &mut self.shapes[i]))
    }
}

struct Enum<'a> {
    reg: &'a mut Registry,
    variant: &'static str,
    payload: &'a mut Option<Payload>,
}

impl<'de, 'a> EnumAccess<'de> for Enum<'a> {
    type Error = TraceError;
    type Variant = Self;

    fn variant_seed<V: DeserializeSeed<'de>>(self, seed: V) -> Result<(V::Value, Self)> {
        let value = seed.deserialize(StrDeserializer::<TraceError>::new(self.variant))?;
        Ok((value, self))
    }
}

impl<'de, 'a> VariantAccess<'de> for Enum<'a> {
    type Error = TraceError;

    fn unit_variant(self) -> Result<()> {
        *self.payload = Some(Payload::Unit);
        Ok(())
    }

    fn newtype_variant_seed<T: DeserializeSeed<'de>>(self, seed: T) -> Result<T::Value> {
        let mut of = Shape::Unit;
        let value = seed.deserialize(Tracer::sub(self.reg, &mut of))?;
        *self.payload = Some(Payload::Newtype { of });
        Ok(value)
    }

    fn tuple_variant<V: Visitor<'de>>(self, len: usize, visitor: V) -> Result<V::Value> {
        let mut items = vec![Shape::Unit; len];
        let value = visitor.visit_seq(Seq { reg: self.reg, items: &mut items, next: 0 })?;
        *self.payload = Some(Payload::Tuple { items });
        Ok(value)
    }

    fn struct_variant<V: Visitor<'de>>(self, fields: &'static [&'static str], visitor: V) -> Result<V::Value> {
        let mut shapes = vec![Shape::Unit; fields.len()];
        let value = visitor.visit_map(StructMap { reg: self.reg, fields, shapes: &mut shapes, next: 0 })?;
        let fields =
            fields.iter().zip(shapes).map(|(n, shape)| Field { name: (*n).to_string(), shape }).collect();
        *self.payload = Some(Payload::Struct { fields });
        Ok(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    #[allow(dead_code)]
    #[derive(Deserialize)]
    enum Tree {
        Leaf(f32),
        Pair(Box<Tree>, Box<Tree>),
        Named { label: String, weight: Option<u8> },
        Empty,
    }

    #[allow(dead_code)]
    #[derive(Deserialize)]
    struct Holder {
        trees: Vec<Tree>,
        pair: (u32, bool),
    }

    #[test]
    fn traces_every_variant_of_a_recursive_enum() {
        let mut reg = Registry::default();
        let shape = reg.trace::<Holder>().unwrap();
        assert_eq!(shape, Shape::Named { name: "Holder".into() });
        let types = reg.into_types();
        let TypeSchema::Enum { variants } = &types["Tree"] else { panic!("{:?}", types["Tree"]) };
        let names: Vec<&str> = variants.iter().map(|v| v.name.as_str()).collect();
        assert_eq!(names, ["Leaf", "Pair", "Named", "Empty"]);
        let tree = || Shape::Named { name: "Tree".into() };
        assert_eq!(variants[1].payload, Payload::Tuple { items: vec![tree(), tree()] });
        assert_eq!(
            variants[2].payload,
            Payload::Struct {
                fields: vec![
                    Field { name: "label".into(), shape: Shape::Text },
                    Field {
                        name: "weight".into(),
                        shape: Shape::Option { of: Box::new(Shape::Number { integer: true }) }
                    },
                ]
            }
        );
        let TypeSchema::Struct { fields } = &types["Holder"] else { panic!() };
        assert_eq!(fields[0].shape, Shape::List { of: Box::new(tree()) });
        assert_eq!(
            fields[1].shape,
            Shape::Tuple { items: vec![Shape::Number { integer: true }, Shape::Bool] }
        );
    }

    #[allow(dead_code)]
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Untagged {
        A(f32),
        B(String),
    }

    #[test]
    fn an_untagged_enum_is_an_error_not_a_guess() {
        let err = Registry::default().trace::<Untagged>().err().expect("untagged can't be traced");
        assert!(err.0.contains("any value"), "{err}");
    }
}

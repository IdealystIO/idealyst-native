//! The framework manifest: the design model's vocabulary, read from the
//! framework (docs/specs/3868-design-primitives.md §3.1).
//!
//! One [`Manifest`] lists
//! - every builtin primitive in the catalog's primitive table, whether it
//!   has a `ui!` tag, whether the model allows it, and each prop with its
//!   [`PropKind`] and a [`Data`] mark (in the model, generated, or not data
//!   with the reason);
//! - the props every primitive shares (accessibility, test id, handles);
//! - every `StyleRules` property with the [`Shape`] of its value, the
//!   style states and the breakpoints;
//! - every enum's variants and every struct's fields that those shapes
//!   name ([`TypeSchema`]);
//! - the token kinds core installs;
//! - [`Features`]: whether optional framework features exist yet (arm
//!   breakpoints, viewport units, `display: none`), so the model check can
//!   refuse a shape the framework can't draw.
//!
//! Nothing here is written by hand that the framework already knows.
//! [`generate()`] reads primitives and props from the catalog, tags from
//! `canonical_primitive`, and every enum variant and struct field by
//! tracing the style types' serde shape (the `remote-serde` derives), so a
//! variant the framework adds shows up, and a feature flag flips, without
//! an edit here. The hand-written part is the classification of each
//! catalog prop type into a [`PropKind`] (the catalog has only type
//! strings); a prop type nobody classified fails the crate's tests.
//!
//! The types are plain serde data. With `default-features = false` the
//! crate has no runtime dependency, which is how design-model takes a
//! manifest as data and still builds for wasm32.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

#[cfg(feature = "generate")]
mod classify;
#[cfg(feature = "generate")]
mod generate;
#[cfg(feature = "generate")]
mod reflect;

#[cfg(feature = "generate")]
pub use generate::generate;

/// The manifest's own format number, bumped when its shape changes.
pub const MANIFEST_FORMAT: u32 = 1;

/// The design model's vocabulary, as the framework defines it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Manifest {
    /// [`MANIFEST_FORMAT`].
    pub format: u32,
    /// Every primitive in the catalog's table, in catalog order.
    pub primitives: Vec<Primitive>,
    /// Props every glue-wrapped primitive takes besides its own (§3.3).
    pub common_props: Vec<Prop>,
    /// The style vocabulary.
    pub style: Style,
    /// Every named type a prop or style shape refers to, by name.
    pub types: BTreeMap<String, TypeSchema>,
    /// Token kinds core installs (`TokenValue`), as model names.
    pub token_kinds: Vec<String>,
    /// Optional framework features and whether they exist.
    pub features: Features,
    /// Catalog props whose Rust type the generator doesn't trace yet
    /// (`primitive.prop: why`). Each such prop is in the manifest as not
    /// data until its type is added to the generator's trace list.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub gaps: Vec<String>,
}

impl Manifest {
    /// The primitive named `name` (the catalog's snake_case key).
    pub fn primitive(&self, name: &str) -> Option<&Primitive> {
        self.primitives.iter().find(|p| p.name == name)
    }

    /// The style property named `name`.
    pub fn style_property(&self, name: &str) -> Option<&StyleProperty> {
        self.style.properties.iter().find(|p| p.name == name)
    }

    /// The variants of the enum named `name`, if it is one.
    pub fn variants(&self, name: &str) -> Option<Vec<&str>> {
        match self.types.get(name)? {
            TypeSchema::Enum { variants } => Some(variants.iter().map(|v| v.name.as_str()).collect()),
            _ => None,
        }
    }
}

/// One builtin primitive.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Primitive {
    /// The catalog key, which is also the `ui!` tag when there is one.
    pub name: String,
    /// Whether `ui!` has this tag (`canonical_primitive`).
    pub tag: bool,
    /// Whether a model may place it. `None` when allowed; otherwise why
    /// not. Pass 1 allows every tagged primitive except `graphics` and
    /// `when` (§3.2).
    pub refused: Option<String>,
    /// The catalog's category (`Structural`, `Input`, …).
    pub category: String,
    /// The catalog's doc text.
    pub doc: String,
    /// Its props, in catalog order.
    pub props: Vec<Prop>,
}

impl Primitive {
    /// Whether a model may place this primitive.
    pub fn allowed(&self) -> bool {
        self.refused.is_none()
    }

    /// The prop named `name`.
    pub fn prop(&self, name: &str) -> Option<&Prop> {
        self.props.iter().find(|p| p.name == name)
    }
}

/// One prop of a primitive, or a common prop.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Prop {
    pub name: String,
    /// The Rust type as the catalog spells it.
    pub rust_type: String,
    /// The kind of value the model gives it.
    pub kind: PropKind,
    /// Whether the model holds it.
    pub data: Data,
    /// The catalog's doc text.
    pub doc: String,
    /// Read once, at mount: a signal or prop handle passed to it would
    /// never update (the catalog's `SET_ONCE_PROPS`).
    #[serde(default)]
    pub set_once: bool,
}

/// The kind of value a prop takes in the model.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PropKind {
    Text,
    Bool,
    Number {
        integer: bool,
    },
    /// One variant of the enum named `of` (in [`Manifest::types`]).
    Choice {
        of: String,
    },
    /// A set of the flags named `of` (a [`TypeSchema::Flags`]).
    Flags {
        of: String,
    },
    /// A token or literal colour.
    Color,
    /// A token or literal length.
    Length,
    /// An icon by catalog name (`lucide::x`).
    Icon,
    /// An image by `/assets/<name>` path or URL.
    Image,
    /// An app route by id.
    Route,
    /// A node id in the same definition (an overlay's anchor).
    NodeRef,
    /// The child nodes.
    Children,
    /// A sheet with axis bindings.
    Style,
    /// The accessibility bag: the model spells it as the common props.
    Accessibility,
    /// A value of the struct named `of`.
    Struct {
        of: String,
    },
    /// A fixed tuple of values.
    Tuple {
        items: Vec<PropKind>,
    },
    /// A list prop the node repeats a row template over.
    List,
    /// An event: a named action in the model, called with these args.
    Event {
        args: Vec<PropKind>,
    },
    /// Named accessibility actions, each an action.
    NamedEvents,
    /// No model value (only on a prop that is [`Data::No`]).
    Opaque,
}

/// Whether the model holds a prop.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "data", rename_all = "snake_case")]
pub enum Data {
    /// In the model.
    Yes,
    /// Not authored: the tool derives it (a test id from the node id).
    Generated { message: String },
    /// Not data, with the reason (§3.6).
    No { reason: Reason, message: String },
}

impl Data {
    pub fn is_yes(&self) -> bool {
        matches!(self, Data::Yes)
    }
}

/// Why a prop can't be data. The names are the catalog verdict's reason
/// kinds (§7) that apply to a primitive's props.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    /// A live platform node or surface that exists only at run time.
    Handle,
    /// A closure that returns elements.
    ClosureChild,
    /// Arbitrary code (a closure computing a value, a static Rust item).
    CodeExpression,
    /// A handler whose return value answers the framework.
    EventReturnsValue,
    /// A handler taking a borrowed event payload.
    BorrowedEvent,
    /// A type-erased generic Rust value.
    GenericType,
}

/// The style vocabulary.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Style {
    /// Every `StyleRules` property, in declaration order.
    pub properties: Vec<StyleProperty>,
    /// The style states, lowest precedence first (`StateBits::PRECEDENCE`).
    pub states: Vec<String>,
    /// The breakpoints a sheet may name, mobile-first (`Xs` is the base,
    /// so it isn't one).
    pub breakpoints: Vec<String>,
}

/// One style property.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StyleProperty {
    pub name: String,
    /// The shape of its value (the field's type without its `Option`).
    pub value: Shape,
}

/// The shape of a value, traced from its serde form.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Shape {
    Unit,
    Bool,
    Number {
        integer: bool,
    },
    Text,
    /// A colour literal (`#RRGGBB`, `rgba(…)`, a name).
    Color,
    /// A token of `of`'s kind, or a literal `of`.
    Tokenized {
        of: Box<Shape>,
    },
    Option {
        of: Box<Shape>,
    },
    List {
        of: Box<Shape>,
    },
    Tuple {
        items: Vec<Shape>,
    },
    Map {
        key: Box<Shape>,
        value: Box<Shape>,
    },
    /// The type `name` in [`Manifest::types`].
    Named {
        name: String,
    },
}

/// A named type's schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TypeSchema {
    Enum { variants: Vec<Variant> },
    Struct { fields: Vec<Field> },
    /// A tuple struct of more than one field.
    TupleStruct { items: Vec<Shape> },
    /// A one-field tuple struct.
    Newtype { of: Shape },
    /// A set of named flags.
    Flags { flags: Vec<String> },
}

/// One enum variant.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Variant {
    pub name: String,
    pub payload: Payload,
}

/// What an enum variant carries.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Payload {
    Unit,
    Newtype { of: Shape },
    Tuple { items: Vec<Shape> },
    Struct { fields: Vec<Field> },
}

/// One struct field.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Field {
    pub name: String,
    pub shape: Shape,
}

/// Optional framework features, each read from the code that would carry
/// it, so each flips when the feature lands.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Features {
    /// Breakpoint blocks inside a variant arm (#3861): the remote sheet
    /// shape has `SheetPart::ArmBreakpoint`. The model check refuses an
    /// arm's `"breakpoints"` while this is false (§3.5).
    pub arm_breakpoints: bool,
    /// Viewport length units (#3866): the `Length` variants that are
    /// viewport-relative, as model keys (`vh`, `dvw`, …). Empty until they
    /// exist.
    pub viewport_units: Vec<String>,
    /// `display: none` (#3860): `DisplayKind` has a `None` variant.
    pub display_none: bool,
    /// `object_position` (website-builder WP-25): `StyleRules` has the
    /// field.
    pub object_position: bool,
}

/// `FitContent` → `fit_content`: the model key of a variant name (a
/// length is `{"fit_content": true}`, §3.5).
pub fn snake_case(name: &str) -> String {
    let mut out = String::with_capacity(name.len() + 4);
    for (i, c) in name.chars().enumerate() {
        if c.is_ascii_uppercase() {
            if i > 0 {
                out.push('_');
            }
            out.push(c.to_ascii_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

/// `text_right` → `TextRight`: the inverse of [`snake_case`], and the rule
/// `stylesheet!`/`component_styles!` name an arm's Rust value by
/// (`component_styles! { … variant side { text_right … } }` gives
/// `…Side::TextRight`).
pub fn pascal_case(key: &str) -> String {
    let mut out = String::with_capacity(key.len());
    let mut upper = true;
    for c in key.chars() {
        if c == '_' {
            upper = true;
        } else if upper {
            out.push(c.to_ascii_uppercase());
            upper = false;
        } else {
            out.push(c);
        }
    }
    out
}

/// The format-3 key of an enum variant used as a choice
/// (docs/specs/3868-design-primitives.md §5.2): `Md` → `md`,
/// `TextRight` → `text_right`. Choice keys are the keys a
/// `component_styles!` axis and the runtime's `define("…")` use, so a
/// Rust enum and a sheet axis name one value the same way.
///
/// Codegen writes a key back as `pascal_case(key)`, so a variant whose
/// name doesn't survive that trip (a leading lowercase letter or an
/// underscore) has no key, and the error says why.
/// The lowering (`runtime-macros-declarative`), the catalog's choice
/// types and codegen all go through this one function.
pub fn choice_key(variant: &str) -> Result<String, String> {
    let key = snake_case(variant);
    if pascal_case(&key) == variant {
        Ok(key)
    } else {
        Err(format!(
            "the variant `{variant}` has no choice key: its key `{key}` reads back as `{}`; \
             name it in plain PascalCase (`TextRight`, `Md`, `H2`)",
            pascal_case(&key)
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snake_case_of_variant_names() {
        assert_eq!(snake_case("FitContent"), "fit_content");
        assert_eq!(snake_case("Px"), "px");
        assert_eq!(snake_case("Dvh"), "dvh");
    }

    #[test]
    fn choice_keys_round_trip_through_pascal_case() {
        for (variant, key) in [("Md", "md"), ("TextRight", "text_right"), ("H2", "h2"), ("XMLHttp", "x_m_l_http"), ("V2A", "v2_a")] {
            assert_eq!(choice_key(variant).as_deref(), Ok(key));
            assert_eq!(pascal_case(key), variant);
        }
        assert_eq!(pascal_case("small_text"), "SmallText");
    }

    #[test]
    fn a_variant_that_does_not_round_trip_has_no_choice_key() {
        for variant in ["Foo_Bar", "lower", "Two__Words"] {
            let err = choice_key(variant).unwrap_err();
            assert!(err.contains(variant) && err.contains("PascalCase"), "{err}");
        }
    }
}

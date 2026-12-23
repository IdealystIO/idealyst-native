//! T-1 of docs/specs/3868-design-primitives.md: the manifest covers every
//! `ui!` tag and every `StyleRules` field, every primitive the model
//! allows has a tag, and every type a shape names is in the manifest.

use design_manifest::{generate, Data, Manifest, Payload, PropKind, Reason, Shape, TypeSchema};
use runtime_shared::style::{DisplayKind, Length, StyleRules};

/// The tag table: the arms of `canonical_primitive`, read from source as
/// the catalog's own tie test reads them, so a tag added there without a
/// catalog entry fails here too.
fn ui_tags() -> Vec<String> {
    let src = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../runtime/macros-parse/src/primitives.rs"
    ))
    .expect("read runtime-macros-parse/src/primitives.rs");
    let tags: Vec<String> = src
        .lines()
        .filter_map(|l| l.trim().strip_prefix('"'))
        .filter_map(|l| l.split_once("\" => Some(").map(|(n, _)| n.to_string()))
        .collect();
    assert!(tags.len() >= 15, "parser drifted from canonical_primitive: {tags:?}");
    tags
}

fn manifest() -> Manifest {
    generate()
}

#[test]
fn every_ui_tag_is_a_manifest_primitive_with_its_tag() {
    let m = manifest();
    for tag in ui_tags() {
        let p = m.primitive(&tag).unwrap_or_else(|| panic!("`ui!` tag `{tag}` is not in the manifest"));
        assert!(p.tag, "`{tag}` is a `ui!` tag but the manifest says it has none");
    }
}

#[test]
fn every_allowed_primitive_has_a_tag() {
    let m = manifest();
    for p in &m.primitives {
        if p.allowed() {
            assert!(p.tag, "`{}` is allowed in the model but has no `ui!` tag", p.name);
        }
    }
    // §3.2: pass 1 allows every tagged primitive except these two.
    for name in ["graphics", "when", "portal", "switch", "repeat"] {
        assert!(!m.primitive(name).unwrap().allowed(), "`{name}` must be refused");
    }
    for name in ["view", "text", "pressable", "text_area", "flat_list", "anchored_overlay", "presence"] {
        assert!(m.primitive(name).unwrap().allowed(), "`{name}` must be allowed");
    }
}

#[test]
fn every_style_rules_field_is_a_style_property() {
    // The field names from the derived `Debug`, which prints every field.
    let debug = format!("{:?}", StyleRules::default());
    let fields: Vec<&str> = debug
        .trim_start_matches("StyleRules {")
        .split(", ")
        .filter_map(|part| part.trim().split(':').next())
        .filter(|name| !name.is_empty() && name.chars().all(|c| c.is_ascii_lowercase() || c == '_'))
        .collect();
    let m = manifest();
    let listed: Vec<&str> = m.style.properties.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(listed, fields);
}

/// Every name a shape or prop refers to has a schema, so a consumer can
/// always look a choice's variants or a struct's fields up.
#[test]
fn every_named_type_resolves() {
    let m = manifest();
    fn walk(shape: &Shape, m: &Manifest, at: &str) {
        match shape {
            Shape::Named { name } => assert!(m.types.contains_key(name), "{at}: `{name}` has no schema"),
            Shape::Tokenized { of } | Shape::Option { of } | Shape::List { of } => walk(of, m, at),
            Shape::Tuple { items } => items.iter().for_each(|s| walk(s, m, at)),
            Shape::Map { key, value } => {
                walk(key, m, at);
                walk(value, m, at)
            }
            Shape::Unit | Shape::Bool | Shape::Number { .. } | Shape::Text | Shape::Color => {}
        }
    }
    fn kind(k: &PropKind, m: &Manifest, at: &str) {
        match k {
            PropKind::Choice { of } => assert!(matches!(m.types.get(of), Some(TypeSchema::Enum { .. })), "{at}: choice `{of}`"),
            PropKind::Struct { of } => assert!(matches!(m.types.get(of), Some(TypeSchema::Struct { .. })), "{at}: struct `{of}`"),
            PropKind::Flags { of } => assert!(matches!(m.types.get(of), Some(TypeSchema::Flags { .. })), "{at}: flags `{of}`"),
            PropKind::Tuple { items } | PropKind::Event { args: items } => items.iter().for_each(|i| kind(i, m, at)),
            _ => {}
        }
    }
    for p in &m.style.properties {
        walk(&p.value, &m, &p.name);
    }
    for (name, schema) in &m.types {
        match schema {
            TypeSchema::Enum { variants } => {
                for v in variants {
                    match &v.payload {
                        Payload::Unit => {}
                        Payload::Newtype { of } => walk(of, &m, name),
                        Payload::Tuple { items } => items.iter().for_each(|s| walk(s, &m, name)),
                        Payload::Struct { fields } => fields.iter().for_each(|f| walk(&f.shape, &m, name)),
                    }
                }
            }
            TypeSchema::Struct { fields } => fields.iter().for_each(|f| walk(&f.shape, &m, name)),
            TypeSchema::TupleStruct { items } => items.iter().for_each(|s| walk(s, &m, name)),
            TypeSchema::Newtype { of } => walk(of, &m, name),
            TypeSchema::Flags { flags } => assert!(!flags.is_empty(), "{name}: no flags"),
        }
    }
    for p in &m.primitives {
        for prop in &p.props {
            kind(&prop.kind, &m, &format!("{}.{}", p.name, prop.name));
            if prop.kind == PropKind::Opaque {
                assert!(matches!(prop.data, Data::No { .. }), "{}.{} is opaque but marked data", p.name, prop.name);
            }
        }
    }
    for prop in &m.common_props {
        kind(&prop.kind, &m, &prop.name);
    }
}

#[test]
fn style_values_have_the_framework_shapes() {
    let m = manifest();
    let value = |name: &str| m.style_property(name).unwrap().value.clone();
    let tokenized = |of: Shape| Shape::Tokenized { of: Box::new(of) };
    let named = |n: &str| Shape::Named { name: n.into() };
    assert_eq!(value("background"), tokenized(Shape::Color));
    assert_eq!(value("padding_top"), tokenized(named("Length")));
    assert_eq!(value("opacity"), tokenized(Shape::Number { integer: false }));
    assert_eq!(value("flex_direction"), named("FlexDirection"));
    assert_eq!(value("grid_template_columns"), Shape::List { of: Box::new(named("TrackSize")) });
    assert_eq!(value("underline"), Shape::Bool);
    let length = m.variants("Length").unwrap();
    for v in ["Px", "Percent", "Auto", "Full", "FitContent"] {
        assert!(length.contains(&v), "Length lacks {v}: {length:?}");
    }
    assert!(m.variants("TrackSize").unwrap().contains(&"Minmax"));
    assert!(m.variants("FontWeight").unwrap().contains(&"SemiBold"));
    assert!(matches!(m.types.get("Shadow"), Some(TypeSchema::Struct { .. })), "{:?}", m.types.get("Shadow"));
    assert_eq!(m.style.states, ["hovered", "focused", "pressed", "disabled"]);
    assert_eq!(m.style.breakpoints, ["sm", "md", "lg", "xl"]);
    assert_eq!(m.token_kinds, ["color", "length", "number"]);
}

/// Each flag is read from the code, so this checks it against the same
/// code through a different door (serde_json) instead of pinning today's
/// value: when batch C lands a variant, the flag and this test flip
/// together.
#[test]
fn feature_flags_follow_the_framework() {
    let f = manifest().features;
    assert_eq!(f.display_none, serde_json::from_str::<DisplayKind>("\"None\"").is_ok());
    for unit in &f.viewport_units {
        let variant: String = unit
            .split('_')
            .map(|w| w[..1].to_uppercase() + &w[1..])
            .collect();
        let json = format!("{{\"{variant}\": 100.0}}");
        assert!(serde_json::from_str::<Length>(&json).is_ok(), "`{unit}` isn't a Length variant ({json})");
    }
    if serde_json::from_str::<Length>("{\"Vh\": 100.0}").is_ok() {
        assert!(f.viewport_units.contains(&"vh".to_string()), "{:?}", f.viewport_units);
    } else {
        assert!(f.viewport_units.is_empty(), "{:?}", f.viewport_units);
    }
    // #3861 landed in d84a10caa (`SheetPart::ArmBreakpoint`).
    assert!(f.arm_breakpoints);
    assert!(f.object_position);
}

#[test]
fn props_get_the_kinds_section_3_2_gives_them() {
    let m = manifest();
    let prop = |p: &str, n: &str| m.primitive(p).unwrap().prop(n).unwrap_or_else(|| panic!("{p}.{n}")).clone();
    assert_eq!(prop("image", "src").kind, PropKind::Image);
    assert_eq!(prop("link", "route").kind, PropKind::Route);
    assert_eq!(prop("anchored_overlay", "target").kind, PropKind::NodeRef);
    assert_eq!(prop("view", "on_hover").kind, PropKind::Event { args: vec![PropKind::Bool] });
    assert_eq!(prop("text_area", "on_change").kind, PropKind::Event { args: vec![PropKind::Text] });
    assert_eq!(prop("scroll_view", "axis").kind, PropKind::Choice { of: "ScrollAxis".into() });
    assert_eq!(prop("presence", "enter").kind, PropKind::Struct { of: "PresenceAnim".into() });
    assert_eq!(prop("view", "safe_area").kind, PropKind::Flags { of: "SafeAreaSides".into() });
    assert!(matches!(prop("view", "on_touch").data, Data::No { reason: Reason::EventReturnsValue, .. }));
    assert!(matches!(prop("text_input", "on_paste").data, Data::No { reason: Reason::BorrowedEvent, .. }));
    assert!(matches!(prop("text_input", "ref").data, Data::No { reason: Reason::Handle, .. }));
    assert!(matches!(prop("flat_list", "render").data, Data::No { reason: Reason::ClosureChild, .. }));
    assert_eq!(m.variants("BackdropMode").unwrap(), ["Dismiss", "Opaque", "None"]);
    let Some(TypeSchema::Flags { flags }) = m.types.get("SafeAreaSides") else { panic!() };
    assert_eq!(flags, &["TOP", "RIGHT", "BOTTOM", "LEFT"]);
    let Some(TypeSchema::Flags { flags }) = m.types.get("AccessibilityTraits") else { panic!() };
    assert!(flags.iter().any(|f| f == "SELECTED"), "{flags:?}");
}

#[test]
fn safe_area_sides_listed_are_every_side() {
    use runtime_shared::safe_area::SafeAreaSides;
    let m = manifest();
    let Some(TypeSchema::Flags { flags }) = m.types.get("SafeAreaSides") else { panic!() };
    let sides = [SafeAreaSides::TOP, SafeAreaSides::RIGHT, SafeAreaSides::BOTTOM, SafeAreaSides::LEFT];
    let union = sides.iter().fold(SafeAreaSides::NONE, |a, b| a | *b);
    assert_eq!(union, SafeAreaSides::ALL);
    assert_eq!(flags.len(), sides.len());
}

#[test]
fn the_manifest_round_trips_as_json() {
    let m = manifest();
    let json = serde_json::to_string(&m).unwrap();
    let back: Manifest = serde_json::from_str(&json).unwrap();
    assert_eq!(back, m);
}

/// Every catalog prop's type is traced. A gap means the framework gained
/// a prop type (a new enum) that `generate()`'s trace list lacks: add a
/// `reg.trace::<NewType>()` line there.
#[test]
fn the_manifest_has_no_gaps() {
    assert_eq!(manifest().gaps, Vec::<String>::new());
}

/// Spec 3868 §9.5 (D-38): a live prop keeps the kind of the value it takes,
/// and the set-once ones are flagged.
#[test]
fn set_once_props_are_flagged_and_live_ones_keep_their_kind() {
    let m = manifest();
    let prop = |p: &str, n: &str| m.primitive(p).unwrap().prop(n).unwrap_or_else(|| panic!("{p}.{n}")).clone();
    for (p, n) in [("view", "anchor"), ("scroll_view", "axis"), ("flat_list", "anchor")] {
        assert!(prop(p, n).set_once, "{p}.{n}");
    }
    assert!(m.common_props.iter().any(|c| c.name == "test_id" && c.set_once));
    for (p, n) in [("view", "safe_area"), ("slider", "max"), ("overlay", "placement"), ("presence", "enter")] {
        assert!(!prop(p, n).set_once, "{p}.{n}");
    }
    assert_eq!(prop("overlay", "placement").kind, PropKind::Choice { of: "ViewportPlacement".into() });
}

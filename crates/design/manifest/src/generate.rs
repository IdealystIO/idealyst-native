//! Building the manifest from the framework (see the crate docs).

use std::collections::BTreeMap;

use runtime_shared::accessibility::{AccessibilityProps, AccessibilityTraits, LiveRegionPriority, Role};
use runtime_shared::breakpoint::Breakpoint;
use runtime_shared::handles::StateBits;
use runtime_shared::keyboard::KeyboardAvoidBehavior;
use runtime_shared::primitives::activity_indicator::ActivityIndicatorSize;
use runtime_shared::primitives::icon::StrokeAnimation;
use runtime_shared::primitives::overlay::BackdropMode;
use runtime_shared::primitives::portal::{ElementAlign, ElementSide, PortalLayer, ViewportPlacement};
use runtime_shared::primitives::presence::PresenceAnim;
use runtime_shared::primitives::pressable::PressActivation;
use runtime_shared::primitives::scroll_view::ScrollAxis;
use runtime_shared::primitives::text_input::{KeyboardKind, ReturnKey};
use runtime_shared::primitives::virtualizer::{Axis, Lanes};
use runtime_shared::primitives::virtualizer_anchor::ListAnchor;
use runtime_shared::safe_area::{EdgeInsets, SafeAreaSides};
use runtime_shared::style::{Easing, SheetPart, StyleRules, TokenValue};
use runtime_shared::style_properties::style_property_kinds;

use crate::classify::classify;
use crate::reflect::{Registry, TraceError};
use crate::{
    snake_case, Data, Features, Field, Manifest, Payload, Primitive, Prop, PropKind, Reason, Shape, Style, StyleProperty,
    TypeSchema, Variant, MANIFEST_FORMAT,
};

/// The manifest of the framework this crate was built against.
///
/// Panics if a framework type can't be traced (an untagged serde form
/// reaching `StyleRules`): that is a framework change the manifest has to
/// learn about, and the crate's tests catch it first.
pub fn generate() -> Manifest {
    try_generate().unwrap_or_else(|e| panic!("design-manifest: {e}"))
}

fn try_generate() -> Result<Manifest, TraceError> {
    let mut reg = Registry::default();

    let rules = reg.trace::<StyleRules>()?;
    // The prop value types the catalog names, traced from their serde form.
    reg.trace::<KeyboardAvoidBehavior>()?;
    reg.trace::<PressActivation>()?;
    reg.trace::<StrokeAnimation>()?;
    reg.trace::<KeyboardKind>()?;
    reg.trace::<ReturnKey>()?;
    reg.trace::<ScrollAxis>()?;
    reg.trace::<ActivityIndicatorSize>()?;
    reg.trace::<Axis>()?;
    reg.trace::<Lanes>()?;
    reg.trace::<ListAnchor>()?;
    reg.trace::<ViewportPlacement>()?;
    reg.trace::<ElementSide>()?;
    reg.trace::<ElementAlign>()?;
    reg.trace::<PresenceAnim>()?;
    reg.trace::<Role>()?;
    reg.trace::<LiveRegionPriority>()?;
    reg.trace::<Easing>()?;
    reg.trace::<runtime_shared::primitives::link::LinkTarget>()?;
    reg.trace::<runtime_shared::ImageLoading>()?;
    reg.trace::<runtime_shared::FetchPriority>()?;
    reg.trace::<runtime_shared::primitives::text_input::ContentSensitivity>()?;
    let mut types = reg.into_types();

    // The style properties: `StyleRules`' fields, without their `Option`.
    let Some(TypeSchema::Struct { fields }) = types.remove("StyleRules") else {
        return Err(TraceError(format!("StyleRules traced as {rules:?}, not a struct")));
    };
    let mut properties = Vec::new();
    for (name, _) in style_property_kinds() {
        let field = fields
            .iter()
            .find(|f| f.name == name)
            .ok_or_else(|| TraceError(format!("style property `{name}` has no serde field")))?;
        let value = match &field.shape {
            Shape::Option { of } => (**of).clone(),
            other => other.clone(),
        };
        properties.push(StyleProperty { name: name.to_string(), value });
    }

    // Types without a serde form, listed beside a match that stops
    // compiling when the type gains a variant.
    types.insert("BackdropMode".into(), enum_of(&backdrop_modes()));
    types.insert("PortalLayer".into(), enum_of(&portal_layers()));
    types.insert("EdgeInsets".into(), edge_insets());
    types.insert("SafeAreaSides".into(), TypeSchema::Flags { flags: safe_area_sides().iter().map(|(n, _)| n.to_string()).collect() });
    types.insert(
        "AccessibilityTraits".into(),
        TypeSchema::Flags { flags: AccessibilityTraits::all().iter_names().map(|(n, _)| n.to_string()).collect() },
    );

    let features = features(&types, &properties)?;
    let mut gaps = Vec::new();
    let primitives = primitives(&types, &mut gaps)?;

    Ok(Manifest {
        format: MANIFEST_FORMAT,
        primitives,
        common_props: common_props(),
        style: Style { properties, states: states(), breakpoints: breakpoints() },
        types,
        token_kinds: token_kinds(),
        features,
        gaps,
    })
}

fn primitives(types: &BTreeMap<String, TypeSchema>, gaps: &mut Vec<String>) -> Result<Vec<Primitive>, TraceError> {
    let mut out = Vec::new();
    for entry in mcp_catalog::primitives() {
        let tag = runtime_macros_parse::primitives::canonical_primitive(entry.name).is_some();
        let refused = match entry.name {
            _ if !tag => Some("has no `ui!` tag, so codegen couldn't write it back".to_string()),
            "graphics" => Some("hands out a native GPU surface, which is not data".to_string()),
            "when" => Some("the model's `if` node replaces `when`".to_string()),
            _ => None,
        };
        let mut props = Vec::new();
        for p in entry.props {
            let (kind, data) = classify(entry.name, p.name, p.type_str).ok_or_else(|| {
                TraceError(format!(
                    "`{}`'s prop `{}` has type `{}`, which design-manifest's classify doesn't know",
                    entry.name, p.name, p.type_str
                ))
            })?;
            // A prop type the trace list lacks (a framework type added
            // after this crate) becomes a recorded gap instead of a panic,
            // so the rest of the manifest stays usable;
            // `the_manifest_has_no_gaps` fails until it is traced.
            let (kind, data) = match resolve(kind, types) {
                Ok(kind) => (kind, data),
                Err(e) => {
                    gaps.push(format!("{}.{}: {}", entry.name, p.name, e.0));
                    let message = format!("design-manifest doesn't trace `{}` yet", p.type_str);
                    (PropKind::Opaque, Data::No { reason: Reason::CodeExpression, message })
                }
            };
            let set_once = mcp_catalog::is_set_once(entry.name, p.name);
            props.push(Prop { name: p.name.to_string(), rust_type: p.type_str.to_string(), kind, data, doc: p.doc.to_string(), set_once });
        }
        out.push(Primitive {
            name: entry.name.to_string(),
            tag,
            refused,
            category: format!("{:?}", entry.category),
            doc: entry.docs.to_string(),
            props,
        });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

/// A bare type name classifies as a choice; it is a struct prop when the
/// traced type is a struct, and an error when no type of that name was
/// traced (the generator's trace list is missing it).
fn resolve(kind: PropKind, types: &BTreeMap<String, TypeSchema>) -> Result<PropKind, TraceError> {
    Ok(match kind {
        PropKind::Choice { of } | PropKind::Struct { of } => match types.get(&of) {
            Some(TypeSchema::Enum { .. }) => PropKind::Choice { of },
            Some(TypeSchema::Struct { .. }) => PropKind::Struct { of },
            other => {
                return Err(TraceError(format!(
                    "prop type `{of}` is {other:?} in the traced types; add it to generate()'s trace list"
                )))
            }
        },
        PropKind::Tuple { items } => {
            PropKind::Tuple { items: items.into_iter().map(|k| resolve(k, types)).collect::<Result<_, _>>()? }
        }
        PropKind::Event { args } => {
            PropKind::Event { args: args.into_iter().map(|k| resolve(k, types)).collect::<Result<_, _>>()? }
        }
        other => other,
    })
}

fn features(types: &BTreeMap<String, TypeSchema>, properties: &[StyleProperty]) -> Result<Features, TraceError> {
    let variants = |name: &str| -> Vec<String> {
        match types.get(name) {
            Some(TypeSchema::Enum { variants }) => variants.iter().map(|v| v.name.clone()).collect(),
            _ => Vec::new(),
        }
    };
    // Arm breakpoints travel in the remote sheet shape as their own part.
    let mut sheet = Registry::default();
    sheet.trace::<SheetPart>()?;
    let sheet = sheet.into_types();
    let arm_breakpoints = match sheet.get("SheetPart") {
        Some(TypeSchema::Enum { variants }) => variants.iter().any(|v| v.name == "ArmBreakpoint"),
        _ => false,
    };
    Ok(Features {
        arm_breakpoints,
        viewport_units: variants("Length").iter().map(|v| snake_case(v)).filter(|v| is_viewport_unit(v)).collect(),
        display_none: variants("DisplayKind").iter().any(|v| v == "None"),
        object_position: properties.iter().any(|p| p.name == "object_position"),
    })
}

/// `vh`, `dvw`, `svmin`, `lvmax`, `vi`, `vb`: CSS's viewport-relative
/// units, by the suffix every one of them shares.
fn is_viewport_unit(key: &str) -> bool {
    ["vh", "vw", "vi", "vb", "vmin", "vmax"].iter().any(|s| key.ends_with(s))
}

/// §3.3: what every primitive's accessibility bag and handle become.
fn common_props() -> Vec<Prop> {
    // Every `AccessibilityProps` field, named here so a new field stops
    // this compiling until it has a model prop below.
    let AccessibilityProps { label: _, hint: _, role: _, traits: _, hidden: _, live_region: _, actions: _, identifier: _, heading_level: _ } =
        AccessibilityProps::default();
    let prop = |name: &str, rust_type: &str, kind: PropKind, data: Data, doc: &str| Prop {
        name: name.into(),
        rust_type: rust_type.into(),
        kind,
        data,
        doc: doc.into(),
        set_once: mcp_catalog::is_set_once("*", name),
    };
    vec![
        prop("a11y_label", "Option<String>", PropKind::Text, Data::Yes, "The accessible name (`AccessibilityProps::label`). A literal in a definition is a default the caller can override."),
        prop("a11y_hint", "Option<String>", PropKind::Text, Data::Yes, "A longer description (`AccessibilityProps::hint`)."),
        prop("a11y_role", "Option<Role>", PropKind::Choice { of: "Role".into() }, Data::Yes, "Overrides the primitive's inferred role."),
        prop("a11y_traits", "AccessibilityTraits", PropKind::Flags { of: "AccessibilityTraits".into() }, Data::Yes, "State flags (selected, expanded, …)."),
        prop("a11y_hidden", "bool", PropKind::Bool, Data::Yes, "Hides the node from the accessibility tree."),
        prop("live_region", "Option<LiveRegionPriority>", PropKind::Choice { of: "LiveRegionPriority".into() }, Data::Yes, "Announce changes politely or assertively."),
        prop("a11y_heading_level", "Option<u8>", PropKind::Number { integer: true }, Data::Yes, "The heading level (1–6) for a page outline."),
        prop("a11y_actions", "Vec<AccessibilityAction>", PropKind::NamedEvents, Data::Yes, "Named accessibility actions, each an action."),
        prop("test_id", "Option<String>", PropKind::Text, Data::Generated { message: "from the node id, as design-live tags each node".into() }, "The automation identifier (`AccessibilityProps::identifier`)."),
        prop("bind", "Ref<…Handle>", PropKind::Opaque, Data::No { reason: Reason::Handle, message: "`bind` hands out an element handle, which is not data".into() }, "The native handle slot."),
        prop("on_handle", "FnOnce(…Handle)", PropKind::Opaque, Data::No { reason: Reason::Handle, message: "hands out an element handle, which is not data".into() }, "The native handle callback."),
    ]
}

fn backdrop_modes() -> Vec<&'static str> {
    let name = |m: BackdropMode| match m {
        BackdropMode::Dismiss => "Dismiss",
        BackdropMode::Opaque => "Opaque",
        BackdropMode::None => "None",
    };
    [BackdropMode::Dismiss, BackdropMode::Opaque, BackdropMode::None].map(name).to_vec()
}

fn portal_layers() -> Vec<&'static str> {
    let name = |l: PortalLayer| match l {
        PortalLayer::Normal => "Normal",
        PortalLayer::Topmost => "Topmost",
    };
    [PortalLayer::Normal, PortalLayer::Topmost].map(name).to_vec()
}

/// `EdgeInsets`' fields, named in a pattern so a new field stops this
/// compiling until it is listed.
fn edge_insets() -> TypeSchema {
    let EdgeInsets { top: _, right: _, bottom: _, left: _ } = EdgeInsets::default();
    let number = |name: &str| Field { name: name.into(), shape: Shape::Number { integer: false } };
    TypeSchema::Struct { fields: ["top", "right", "bottom", "left"].map(number).to_vec() }
}

/// The single-side flags; the combinations (`ALL`, `VERTICAL`, …) are
/// unions of these.
pub(crate) fn safe_area_sides() -> [(&'static str, SafeAreaSides); 4] {
    [
        ("TOP", SafeAreaSides::TOP),
        ("RIGHT", SafeAreaSides::RIGHT),
        ("BOTTOM", SafeAreaSides::BOTTOM),
        ("LEFT", SafeAreaSides::LEFT),
    ]
}

fn enum_of(names: &[&str]) -> TypeSchema {
    TypeSchema::Enum { variants: names.iter().map(|n| Variant { name: n.to_string(), payload: Payload::Unit }).collect() }
}

/// `StateBits::PRECEDENCE`, lowest first, as model names.
fn states() -> Vec<String> {
    StateBits::PRECEDENCE
        .iter()
        .map(|s| {
            match *s {
                StateBits::HOVERED => "hovered",
                StateBits::FOCUSED => "focused",
                StateBits::PRESSED => "pressed",
                StateBits::DISABLED => "disabled",
                other => panic!("design-manifest: StateBits {other:?} in PRECEDENCE has no model name"),
            }
            .to_string()
        })
        .collect()
}

/// The breakpoints above the mobile-first base, smallest first.
fn breakpoints() -> Vec<String> {
    let name = |b: Breakpoint| match b {
        Breakpoint::Xs => None,
        Breakpoint::Sm => Some("sm"),
        Breakpoint::Md => Some("md"),
        Breakpoint::Lg => Some("lg"),
        Breakpoint::Xl => Some("xl"),
    };
    [Breakpoint::Xs, Breakpoint::Sm, Breakpoint::Md, Breakpoint::Lg, Breakpoint::Xl]
        .into_iter()
        .filter_map(name)
        .map(String::from)
        .collect()
}

fn token_kinds() -> Vec<String> {
    let name = |v: &TokenValue| match v {
        TokenValue::Color(_) => "color",
        TokenValue::Length(_) => "length",
        TokenValue::Number(_) => "number",
    };
    use runtime_shared::style::{Color, Length};
    [TokenValue::Color(Color(String::new())), TokenValue::Length(Length::Auto), TokenValue::Number(0.0)]
        .iter()
        .map(|v| name(v).to_string())
        .collect()
}

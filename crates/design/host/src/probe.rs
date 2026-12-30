//! The probe theme, and the comparison that makes "stays on the theme" a
//! mechanical check.
//!
//! The probe theme is the app's theme with every registered token moved:
//! each colour replaced by a distinct probe colour, each length and number
//! scaled. A node drawn from tokens looks different under it; a value
//! fixed in code looks the same. [`compare`] renders each node alone under
//! both themes and resolves every element's declarations against each
//! theme's `:root` variables (SSR writes a token as `var(--name)`), so a
//! colour or size that comes out identical is reported as fixed.

use std::collections::BTreeMap;

use design_model::vocab::normalize_type;
use design_model::{Model, NodeKind, Tier, Value, Vocabulary};
use runtime_shared::{Color, Length, TokenEntry, TokenValue};
use serde::{Deserialize, Serialize};

pub use crate::css::resolve;
use crate::render::{RenderRequest, ThemeChoice};

/// Replace every registered token with its probe value. Called after the
/// app's theme install, in the render's world.
pub fn install_probe_tokens() {
    let entries: Vec<TokenEntry> = runtime_core::token_names()
        .into_iter()
        .filter_map(|name| Some(TokenEntry { name, value: probe_value(name, runtime_core::token_value(name)?) }))
        .collect();
    runtime_core::update_tokens(&entries);
}

/// A token's probe value: never equal to `value`.
fn probe_value(name: &str, value: TokenValue) -> TokenValue {
    match value {
        TokenValue::Color(Color(original)) => {
            // A colour per token name, so two tokens that shared a value
            // in the app stay told apart.
            let h = name.bytes().fold(2166136261u32, |h, b| (h ^ b as u32).wrapping_mul(16777619));
            let mut probe = format!("rgb({}, {}, {})", 40 + h % 180, 40 + (h >> 8) % 180, 40 + (h >> 16) % 180);
            if probe == original {
                probe = "rgb(1, 2, 3)".to_string();
            }
            TokenValue::Color(Color(probe))
        }
        TokenValue::Length(Length::Px(px)) => TokenValue::Length(Length::Px(px * 1.5 + 3.0)),
        TokenValue::Length(Length::Percent(p)) => TokenValue::Length(Length::Percent((p + 7.0).min(100.0))),
        TokenValue::Length(other) => TokenValue::Length(other),
        TokenValue::Number(n) => TokenValue::Number(n * 1.25 + 0.1),
    }
}

/// What the probe comparison found for one model.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ProbeReport {
    /// Kit nodes whose look didn't change under the probe theme: a theme
    /// that doesn't reach them (should be empty).
    pub kit_unchanged: Vec<String>,
    /// Values that came out the same under both themes, in escape nodes.
    pub fixed: Vec<FixedValue>,
    /// Nodes compared.
    pub compared: usize,
}

/// A colour or size that doesn't follow the theme.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FixedValue {
    pub node: String,
    /// The element's tag and classes, in the node's own render.
    pub element: String,
    pub property: String,
    pub value: String,
}

/// Properties whose value a theme decides: colours and the sizes of the
/// spacing and type scales.
const COLOR_PROPERTIES: &[&str] = &[
    "color",
    "background",
    "background-color",
    "border-color",
    "border-top-color",
    "border-right-color",
    "border-bottom-color",
    "border-left-color",
    "outline-color",
    "fill",
    "stroke",
];
const SIZE_PROPERTIES: &[&str] = &[
    "padding",
    "padding-top",
    "padding-right",
    "padding-bottom",
    "padding-left",
    "margin",
    "margin-top",
    "margin-right",
    "margin-bottom",
    "margin-left",
    "gap",
    "row-gap",
    "column-gap",
    "font-size",
    "border-radius",
];

/// Render every component node of `model` alone under the app and the
/// probe theme at `width`, and compare.
pub fn compare(model: &Model, vocab: &Vocabulary, install_theme: fn(), width: f32) -> Result<ProbeReport, String> {
    let mut report = ProbeReport::default();
    // Each node renders alone, so its own `bool` state can all be on: an
    // overlay bound to one is held open, and draws something to compare.
    let state: BTreeMap<String, Value> = model
        .state
        .iter()
        .map(|s| (&s.id, &s.ty))
        .chain(model.derived.iter().map(|d| (&d.id, &d.ty)))
        .filter(|(_, ty)| normalize_type(ty) == "bool")
        .map(|(id, _)| (id.clone(), Value::Bool(true)))
        .collect();
    for node in model.tree.walk() {
        let kit = match node.kind() {
            Some(NodeKind::Primitive(_)) => false,
            Some(NodeKind::Component(path)) => vocab.component(path).is_some_and(|s| s.tier == Tier::Kit),
            _ => continue,
        };
        let render = |theme| {
            let request = RenderRequest {
                width,
                height: 900.0,
                theme,
                state: state.clone(),
            };
            crate::render::ssr(model, vocab, install_theme, &request, Some(node.id.clone()), None)
                .map(|(page, _)| resolve(&page.html, &page.head_css))
                .map_err(|e| format!("node `{}`: {e}", node.id))
        };
        let app = render(ThemeChoice::App)?;
        let probe = render(ThemeChoice::Probe)?;
        report.compared += 1;
        if kit {
            if app == probe {
                report.kit_unchanged.push(node.id.clone());
            }
            continue;
        }
        for ((element, a), (_, b)) in app.iter().zip(&probe) {
            for (property, value) in a {
                let themed = COLOR_PROPERTIES.contains(&property.as_str()) || SIZE_PROPERTIES.contains(&property.as_str());
                if themed && b.get(property) == Some(value) && !neutral(value) {
                    report.fixed.push(FixedValue {
                        node: node.id.clone(),
                        element: element.clone(),
                        property: property.clone(),
                        value: value.clone(),
                    });
                }
            }
        }
    }
    Ok(report)
}

/// A value no theme would set: nothing to compare.
fn neutral(value: &str) -> bool {
    let v = value.trim();
    matches!(v, "0" | "0px" | "auto" | "none" | "inherit" | "initial" | "unset" | "transparent" | "currentColor" | "currentcolor")
        || v.ends_with('%')
        || v.starts_with("rgba(0, 0, 0, 0)")
}

//! A definition's sheets as one `component_styles!` (§3.5, §5.4, §9.4
//! "Styles").
//!
//! ```text
//! component_styles! {
//!     pub Badge<AppTokens> {
//!         slot root {
//!             base(t) { gap: t.spacing.xs(), padding_left: 8.0 }
//!             breakpoint md(t) { … }
//!             container (min_width: 400px)(t) { … }
//!             variant tone {
//!                 #[default]
//!                 neutral(t) { background: t.color.surface(), breakpoint lg(_t) { … } }
//!                 danger(t) { … }
//!             }
//!             state hovered(_t) { opacity: 0.92 }
//!             compound (size: sm, tone: danger)(t) { … }
//!             transitions { background: 150ms EaseOut }
//!         }
//!     }
//! }
//! ```
//!
//! Each sheet is a slot of that name; each sheet axis is a slot `variant`
//! whose default arm carries `#[default]`. Every axis is also declared
//! once at the top (`axis tone { #[default] neutral, danger }`) with its
//! keys merged across sheets in first-seen order, which is the order its
//! axis type lists them in. `component_styles!` merges a
//! slot axis into one component axis, so two sheets with an axis of the
//! same name must agree on its default (the macro refuses otherwise, and
//! so does this). A block binds `t` when it reads a token, `_t` when it
//! doesn't. The model stores shorthands expanded, so every rule is one
//! `StyleRules` field.

use design_model::v3::{Definition, Rules, Sheet};
use serde_json::Value as Json;

use super::value::{spell, TokenNames, ValueCx};
use super::{names, Imports};

/// Slot names the macro generates methods for.
const RESERVED: &[&str] = &["restyle", "values", "set_default", "slot_names"];

/// The `component_styles!` for `def`, or `None` when it has no sheets.
pub(super) fn component_styles(
    def: &Definition,
    axes: &[(String, String, Vec<String>)],
    vocabulary: Option<&str>,
    tokens: &TokenNames,
    m: &design_manifest::Manifest,
    imports: &mut Imports,
    surface: &str,
) -> Result<Option<String>, String> {
    if def.sheets.is_empty() {
        return Ok(None);
    }
    imports.add(&format!("{surface}::component_styles"));
    // One default per axis across every sheet.
    let mut defaults: Vec<(String, String, String)> = Vec::new();
    for (sheet, s) in def.sheets.iter() {
        for (axis, a) in s.axes.iter() {
            if let Some((_, other_sheet, d)) = defaults.iter().find(|(x, _, _)| x == axis) {
                if *d != a.default {
                    return Err(format!(
                        "axis `{axis}` defaults to `{d}` in sheet `{other_sheet}` and to `{}` in sheet `{sheet}`; one axis has one default across a component's sheets",
                        a.default
                    ));
                }
            } else {
                defaults.push((axis.to_string(), sheet.to_string(), a.default.clone()));
            }
        }
    }
    let mut slots = Vec::new();
    for (name, sheet) in def.sheets.iter() {
        if !names::is_ident(name) || RESERVED.contains(&name) || name.chars().any(|c| c.is_ascii_uppercase()) {
            return Err(format!("the sheet name `{name}` must be a snake_case identifier other than {}", RESERVED.join(", ")));
        }
        let mut w = Writer { m, tokens, imports: &mut *imports, surface };
        slots.push(w.slot(name, sheet).map_err(|e| format!("sheet `{name}`: {e}"))?);
    }
    // Each axis declared once with its keys in order: the axis type's
    // values, and the keys a choice prop bound to it has.
    let mut decls = Vec::new();
    for (axis, default, keys) in axes {
        let mut values = Vec::new();
        for k in keys {
            names::variant_of(k).map_err(|e| format!("axis `{axis}`: {e}"))?;
            values.push(if k == default { format!("#[default] {k}") } else { k.clone() });
        }
        decls.push(format!("        axis {axis} {{ {} }}", values.join(", ")));
    }
    decls.extend(slots);
    let vocab = vocabulary.unwrap_or("()");
    Ok(Some(format!(
        "component_styles! {{\n    /// The sheets of [`{name}`].\n    pub {name}<{vocab}> {{\n{}\n    }}\n}}",
        decls.join("\n"),
        name = def.name
    )))
}

struct Writer<'a, 'b> {
    m: &'a design_manifest::Manifest,
    tokens: &'a TokenNames,
    imports: &'b mut Imports,
    surface: &'a str,
}

impl Writer<'_, '_> {
    /// `name(t) { … }` / `name(_t) { … }` at `indent`. `nested` holds
    /// lines (arm breakpoints) written after the rules.
    fn block(&mut self, head: &str, rules: &Rules, indent: usize, nested: Vec<String>) -> Result<String, String> {
        let (body, used_t) = self.rules(rules, indent + 1)?;
        let bind = if used_t { "t" } else { "_t" };
        let pad = "    ".repeat(indent);
        let mut lines = body;
        lines.extend(nested);
        if lines.is_empty() {
            return Ok(format!("{pad}{head}({bind}) {{}}"));
        }
        Ok(format!("{pad}{head}({bind}) {{\n{}\n{pad}}}", lines.join("\n")))
    }

    /// One line per property, and whether any read a token.
    fn rules(&mut self, rules: &Rules, indent: usize) -> Result<(Vec<String>, bool), String> {
        let pad = "    ".repeat(indent);
        let mut cx = ValueCx { m: self.m, tokens: self.tokens, imports: &mut *self.imports, surface: self.surface, used_t: false };
        let mut out = Vec::new();
        for (prop, v) in rules {
            let p = self.m.style_property(prop).ok_or_else(|| format!("`{prop}` is not a style property"))?;
            let shape = p.value.clone();
            let value = spell(v, &shape, &mut cx, true).map_err(|e| format!("{prop}: {e}"))?;
            out.push(format!("{pad}{prop}: {value},"));
        }
        Ok((out, cx.used_t))
    }

    fn slot(&mut self, name: &str, s: &Sheet) -> Result<String, String> {
        let mut lines = vec![self.block("base", &s.base, 3, Vec::new())?];
        for (bp, rules) in &s.breakpoints {
            lines.push(self.block(&format!("breakpoint {bp}"), rules, 3, Vec::new())?);
        }
        for (min, rules) in &s.containers {
            let px: u32 = min.parse().map_err(|_| format!("container `{min}` is not a whole px width"))?;
            lines.push(self.block(&format!("container (min_width: {px}px)"), rules, 3, Vec::new())?);
        }
        for (axis, a) in s.axes.iter() {
            if !names::is_ident(axis) {
                return Err(format!("the axis name `{axis}` is not an identifier"));
            }
            let mut arms = Vec::new();
            for (arm, rules) in a.arms.iter() {
                names::variant_of(arm)?;
                let mut nested = Vec::new();
                for (bp, bp_rules) in &rules.breakpoints {
                    nested.push(self.block(&format!("breakpoint {bp}"), bp_rules, 5, Vec::new())?);
                }
                let mark = if *arm == a.default { "                #[default]\n" } else { "" };
                arms.push(format!("{mark}{}", self.block(arm, &rules.rules, 4, nested)?));
            }
            lines.push(format!("            variant {axis} {{\n{}\n            }}", arms.join("\n")));
        }
        for (state, rules) in &s.states {
            lines.push(self.block(&format!("state {state}"), rules, 3, Vec::new())?);
        }
        for c in &s.compounds {
            if c.when.len() < 2 {
                return Err("a compound names two or more axes (one axis is that axis's arm)".into());
            }
            let when: Vec<String> = c.when.iter().map(|(a, v)| format!("{a}: {v}")).collect();
            lines.push(self.block(&format!("compound ({})", when.join(", ")), &c.rules, 3, Vec::new())?);
        }
        if !s.transitions.is_empty() {
            let mut t = Vec::new();
            for (prop, v) in &s.transitions {
                t.push(format!("                {prop}: {},", self.transition(v).map_err(|e| format!("transition `{prop}`: {e}"))?));
            }
            lines.push(format!("            transitions {{\n{}\n            }}", t.join("\n")));
        }
        Ok(format!("        slot {name} {{\n{}\n        }}", lines.join("\n")))
    }

    /// `150ms EaseOut` / `150ms cubic_bezier(0.2, 0.0, 0.0, 1.0)`.
    fn transition(&mut self, v: &Json) -> Result<String, String> {
        let obj = v.as_object().ok_or("a transition is {\"duration_ms\", \"easing\"}")?;
        if let Some(k) = obj.keys().find(|k| *k != "duration_ms" && *k != "easing") {
            return Err(format!("unexpected `{k}`"));
        }
        let ms = obj.get("duration_ms").and_then(Json::as_u64).ok_or("`duration_ms` takes a whole number")?;
        let easing = match obj.get("easing") {
            None => "Ease".to_string(),
            Some(e) => {
                let e = e.as_object().filter(|o| o.len() == 1).ok_or("`easing` is one variant")?;
                let (key, payload) = e.iter().next().expect("one entry");
                if key == "cubic_bezier" {
                    let pts = payload.as_array().filter(|a| a.len() == 4).ok_or("`cubic_bezier` takes four numbers")?;
                    let pts: Option<Vec<String>> = pts.iter().map(|p| p.as_f64().map(names::float)).collect();
                    format!("cubic_bezier({})", pts.ok_or("`cubic_bezier` takes four numbers")?.join(", "))
                } else {
                    let variants = self.m.variants("Easing").ok_or("the manifest has no Easing")?;
                    let variant = variants
                        .into_iter()
                        .find(|x| design_manifest::snake_case(x) == *key)
                        .ok_or_else(|| format!("`{key}` is not an easing"))?;
                    if payload != &Json::Bool(true) {
                        return Err(format!("`{key}` takes `true`"));
                    }
                    variant.to_string()
                }
            }
        };
        Ok(format!("{ms}ms {easing}"))
    }
}

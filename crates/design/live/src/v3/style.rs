//! A node's `style`: a sheet with its axes bound to expressions (§5.4).
//!
//! The sheet is WP-C's runtime `StyleSheet`, built once per definition
//! revision and per variant of it an instance needs: with the caller's
//! `restyle` layered on, or with a tone template's `{prop}` holes filled
//! (`intent-{tone}-solid-bg` → `intent-brand-solid-bg`, §4.3). A binding
//! whose axes and holes are all constant applies once, as a static sheet
//! application; otherwise the application is re-made inside the style
//! effect, so the node re-resolves only when an arm or a tone it reads
//! changes.

use std::rc::Rc;

use design_model::v3::{Expr, Sheet, StyleBinding};
use runtime_shared::{StyleApplication, StyleSheet};
use runtime_vocabulary::style_attach::{IntoStyleProp, StyleProp};
use serde_json::Value as Json;

use super::expr::{self, Ex};
use super::scope::Scope;
use super::Cx;

/// A sheet a binding names, as the definition's revision has it: the
/// sheet and the prop names its tone templates read.
pub(crate) struct Plan {
    sheet: Sheet,
    holes: Vec<String>,
    /// Whether it is the definition's own sheet (a caller may restyle it)
    /// or one another definition exports.
    local: bool,
}

fn plan(c: &super::Compiled, def: &super::Def, name: &str, at: &str) -> Rc<Plan> {
    if let Some(p) = def.plans.borrow().get(name) {
        return p.clone();
    }
    let (sheet, local) = match def.def.sheets.get(name) {
        Some(s) => (s.clone(), true),
        None => (super::exported_sheet(&c.rev, name).unwrap_or_else(|| panic!("node `{at}`: no sheet `{name}`")).clone(), false),
    };
    let p = Rc::new(Plan { holes: template_holes(&sheet), sheet, local });
    def.plans.borrow_mut().insert(name.to_string(), p.clone());
    p
}

pub(crate) fn style(cx: &Rc<Cx>, scope: &Scope, b: &StyleBinding, at: &str) -> StyleProp {
    let c = cx.compiled();
    let def = c.defs[&*scope.path].clone();
    let plan = plan(&c, &def, &b.sheet, at);
    // A caller restyles the placed component's own sheet slots.
    let restyle = if plan.local { scope.restyle.get(&b.sheet).cloned() } else { None };
    let holes: Vec<(String, Ex)> =
        plan.holes.iter().map(|p| (p.clone(), expr::compile(&Expr::Prop(p.clone()), scope))).collect();
    let axes: Vec<(&'static str, Ex)> = b.axes.iter().map(|(a, e)| (crate::intern(a), expr::compile(e, scope))).collect();
    let constant = holes.iter().all(|(_, e)| e.constant) && axes.iter().all(|(_, e)| e.constant);

    // The built sheet's cache key: the sheet, the restyle and the tone
    // fill. The first two are fixed for this node.
    let base = match &restyle {
        None => b.sheet.clone(),
        Some(r) => format!("{}|{}", b.sheet, serde_json::to_string(r).expect("a restyle serializes")),
    };
    let name = b.sheet.clone();
    let m = cx.m.clone();
    let at = at.to_string();
    let sheet_for = move |fill: &[(String, String)]| -> Rc<StyleSheet> {
        let key = if fill.is_empty() { None } else { Some(format!("{base}|{fill:?}")) };
        if let Some(s) = def.sheets.borrow().get(key.as_deref().unwrap_or(&base)) {
            return s.clone();
        }
        let filled = if fill.is_empty() { plan.sheet.clone() } else { fill_templates(&plan.sheet, fill) };
        let built = crate::sheet::build(&filled, restyle.as_ref(), &m, &c.fallbacks, &format!("sheets.{name}"))
            .unwrap_or_else(|e| panic!("node `{at}`: {e}"));
        def.sheets.borrow_mut().insert(key.unwrap_or_else(|| base.clone()), built.clone());
        built
    };
    let apply = move || {
        let fill: Vec<(String, String)> = holes.iter().map(|(p, e)| (p.clone(), e.get().text())).collect();
        let mut app = StyleApplication::new(sheet_for(&fill));
        for (axis, e) in &axes {
            if let Some(arm) = e.get().arm() {
                app = app.with(*axis, crate::intern(&arm));
            }
        }
        app
    };
    if constant {
        apply().into_style_prop()
    } else {
        StyleProp::SheetDynamic(Box::new(apply))
    }
}

/// The prop names the sheet's tone templates read (`{tone}`), sorted.
fn template_holes(sheet: &Sheet) -> Vec<String> {
    let mut out = Vec::new();
    walk_tokens(&mut serde_json::to_value(sheet).expect("a sheet serializes"), &mut |name| {
        if let (Some(open), Some(close)) = (name.find('{'), name.find('}')) {
            if open < close {
                let p = name[open + 1..close].to_string();
                if !out.contains(&p) {
                    out.push(p);
                }
            }
        }
    });
    out.sort();
    out
}

/// `sheet` with every `{prop}` hole in its token names filled.
fn fill_templates(sheet: &Sheet, fill: &[(String, String)]) -> Sheet {
    let mut json = serde_json::to_value(sheet).expect("a sheet serializes");
    walk_tokens(&mut json, &mut |name| {
        for (p, v) in fill {
            *name = name.replace(&format!("{{{p}}}"), v);
        }
    });
    serde_json::from_value(json).expect("a filled sheet is a sheet")
}

/// Every `{"token": name}` in `v`.
fn walk_tokens(v: &mut Json, f: &mut dyn FnMut(&mut String)) {
    match v {
        Json::Object(o) => {
            if o.len() == 1 {
                if let Some(Json::String(name)) = o.get_mut("token") {
                    return f(name);
                }
            }
            o.values_mut().for_each(|x| walk_tokens(x, f));
        }
        Json::Array(a) => a.iter_mut().for_each(|x| walk_tokens(x, f)),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tone_template_holes_are_found_and_filled() {
        let sheet: Sheet = serde_json::from_value(serde_json::json!({
            "base": { "background": {"token": "intent-{tone}-solid-bg"}, "color": {"token": "color-text"} },
            "states": { "hovered": { "background": {"token": "intent-{tone}-hover-bg"} } }
        }))
        .unwrap();
        assert_eq!(template_holes(&sheet), vec!["tone".to_string()]);
        let filled = fill_templates(&sheet, &[("tone".into(), "brand".into())]);
        assert_eq!(filled.base["background"], serde_json::json!({"token": "intent-brand-solid-bg"}));
        assert_eq!(filled.states["hovered"]["background"], serde_json::json!({"token": "intent-brand-hover-bg"}));
        assert_eq!(filled.base["color"], serde_json::json!({"token": "color-text"}));
    }
}

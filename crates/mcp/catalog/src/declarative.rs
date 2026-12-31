//! Declarative components in the catalog (docs/specs/3868-design-primitives.md
//! §7, §9.1).
//!
//! Six registrations, each its own entry type (the catalog's version
//! rule: new data is a new type, never a field on [`ComponentEntry`]):
//!
//! - [`DeclarativeVerdict`], for every `#[component]` in a catalog build:
//!   whether it lowers to a format-3 definition, and the reasons when it
//!   doesn't (`runtime-macros-declarative`'s closed reason kinds);
//! - [`DeclarativeEntry`], for a `#[component(declarative)]`: the lowered
//!   definition as JSON;
//! - [`ChoiceTypeEntry`], for a `#[derive(PropControl)]` enum: its keys,
//!   which is how a choice prop's keys are known (D-18);
//! - [`DeclarativeSheetEntry`], for a `component_styles!` or `stylesheet!`
//!   whose rules are all data: its sheets in the format's shape;
//! - [`DeclarativeFnEntry`], for a `#[declarative_fn]`: a function a
//!   definition's handler may call, with its argument types;
//! - [`DeclarativeCallsEntry`], for a component whose handlers call
//!   functions: what they call, which the verdict looks up.
//!
//! The macro sees type names only, so a verdict and a definition carry
//! placeholders that [`ResolvedCatalog::declarative_verdict`] and
//! [`ResolvedCatalog::declarative_definition`] resolve against the rest of
//! the catalog:
//!
//! - `{"choice_type": "Size"}` becomes `{"choice": [keys]}` from the
//!   type's [`ChoiceTypeEntry`] or its `component_styles!` axis; a type
//!   that is neither makes the verdict `choice_not_enumerable`. Keys are
//!   choice keys (`md`, `text_right`): an axis's arm names as written, an
//!   enum's variants through `design_manifest::choice_key`;
//! - `{"record_type": "TabItem"}` becomes `{"record": {field: type}}` from
//!   the struct's `#[derive(IdealystSchema)]` [`TypeEntry`] (or a choice,
//!   for a list of an enum); otherwise the verdict is `generic_type`;
//! - a handler's `{"call": "save"}` holds the path as the source spells
//!   it, and becomes the marked function's full path. A function or a
//!   registered action no [`DeclarativeFnEntry`] lists makes the verdict
//!   `function_not_declarative`, and a call whose spelling doesn't say
//!   which function it is (an import only the source scan can follow)
//!   makes it `function_unresolved`;
//! - a component node (`{"c": "Badge"}`) is resolved like a `composes`
//!   edge and named by its full path; one whose own verdict is no gets
//!   `"native": true`, a placement drawn through its compiled preview
//!   (D-16);
//! - the component's own sheets are attached ([`attach_sheets`]): its
//!   bindings move from `"BadgeStyles.root"` to `"root"` and the
//!   definition gains `"sheets"`, with every token named as the sheet's
//!   vocabulary installs it (a `#[tokens(prefix = "layout")]` theme's
//!   `space-md` is `layout-space-md`, read from the vocabulary's token
//!   rows).

use serde_json::{json, Map, Value};

use crate::resolve::{EdgeStatus, EntryRef, ResolvedCatalog};
use crate::slice::{CatalogSlice, LeakFromJson};
use crate::{ComponentEntry, TypeShape};

/// The lowered definition of a `#[component(declarative)]`.
#[derive(Debug)]
pub struct DeclarativeEntry {
    pub module_path: &'static str,
    pub name: &'static str,
    /// The format-3 definition as JSON text, with the placeholders the
    /// module docs list.
    pub json: &'static str,
}

/// Whether a component lowers to a definition, for every `#[component]`.
#[derive(Debug)]
pub struct DeclarativeVerdict {
    pub module_path: &'static str,
    pub name: &'static str,
    /// What the macro found. The catalog may still say no
    /// ([`ResolvedCatalog::declarative_verdict`]).
    pub declarative: bool,
    /// Empty when `declarative`.
    pub reasons: &'static [DeclarativeReason],
    /// Choice types the props name, to resolve.
    pub choice_types: &'static [&'static str],
    /// Record types list props name, to resolve.
    pub record_types: &'static [&'static str],
}

/// One reason a component isn't declarative.
#[derive(Debug)]
pub struct DeclarativeReason {
    /// A prop or `let` name, or `<tag>.<prop>` on a node.
    pub at: &'static str,
    /// One of §7's closed kinds (`needs_signals`, `handle`, …).
    pub kind: &'static str,
    pub message: &'static str,
}

/// A `#[derive(PropControl)]` enum: a choice type whose keys are known.
#[derive(Debug)]
pub struct ChoiceTypeEntry {
    pub module_path: &'static str,
    /// The enum's name (`Size`).
    pub name: &'static str,
    /// Its variants' choice keys (`Md` → `md`), in declaration order.
    pub keys: &'static [&'static str],
    /// The key of its `#[default]` variant; empty when it marks none.
    pub default: &'static str,
}

/// The framework's own unit-only enums a component prop may be typed with,
/// and their choice keys. An app's `#[derive(PropControl)]` enum or axis of
/// the same name wins. The compiler's half is
/// `runtime_vocabulary::declarative`'s list; `tests/framework_choices.rs`
/// holds the two equal.
pub const FRAMEWORK_CHOICES: &[(&str, &[&str])] = &[
    ("Breakpoint", &["xs", "sm", "md", "lg", "xl"]),
    ("ContentSensitivity", &["auto", "sensitive", "not_sensitive"]),
    ("ElementAlign", &["start", "center", "end"]),
    ("ElementSide", &["above", "below", "start", "end"]),
    ("FetchPriority", &["auto", "high", "low"]),
    (
        "FontWeight",
        &["thin", "extra_light", "light", "normal", "medium", "semi_bold", "bold", "extra_bold", "black"],
    ),
    ("ImageLoading", &["eager", "lazy"]),
    ("KeyboardKind", &["default", "email", "phone", "number", "decimal", "url", "signed_decimal"]),
    ("LinkTarget", &["auto", "same_window", "new_tab"]),
    ("PressActivation", &["release", "down"]),
    ("ReturnKey", &["default", "next", "go", "done", "send", "search"]),
    (
        "Role",
        &[
            "button", "link", "image", "text", "header", "list", "list_item", "group", "separator", "table", "row",
            "cell", "column_header", "text_field", "text_area", "switch", "slider", "checkbox", "radio_button",
            "radio_group", "combo_box", "search_field", "tab", "tab_list", "tab_panel", "navigation_link",
            "menu_item", "menu", "menu_bar", "toolbar", "navigation", "alert", "status", "progress_bar", "spinner",
            "dialog", "alert_dialog", "drawer", "popover", "tooltip", "region",
        ],
    ),
    ("TextAlign", &["left", "right", "center", "justify"]),
];

/// The key of each [`FRAMEWORK_CHOICES`] enum's `Default`, for those that
/// have one. `tests/framework_choices.rs` holds it to the types.
pub const FRAMEWORK_CHOICE_DEFAULTS: &[(&str, &str)] = &[
    ("ContentSensitivity", "auto"),
    ("ElementAlign", "start"),
    ("ElementSide", "below"),
    ("FetchPriority", "auto"),
    ("FontWeight", "normal"),
    ("ImageLoading", "eager"),
    ("KeyboardKind", "default"),
    ("LinkTarget", "auto"),
    ("PressActivation", "release"),
    ("ReturnKey", "default"),
    ("TextAlign", "left"),
];

/// A `component_styles!` or `stylesheet!` whose rules are all data
/// (docs/specs/3868-design-primitives.md §9.1).
#[derive(Debug)]
pub struct DeclarativeSheetEntry {
    pub module_path: &'static str,
    /// The declared name (`Badge`).
    pub name: &'static str,
    /// `{"name", "styles", "vocabulary", "sheets"}` as JSON text: the
    /// type a binding names (`BadgeStyles`), the token vocabulary's type
    /// name, and slot name → sheet in the format's shape, with token names
    /// as their accessor paths spell them (no theme prefix).
    pub json: &'static str,
}

/// A `#[declarative_fn]`: a function a definition's handler may call
/// (docs/specs/3868-design-primitives.md §8.6).
#[derive(Debug)]
pub struct DeclarativeFnEntry {
    pub module_path: &'static str,
    /// The function's name (`save_profile`).
    pub name: &'static str,
    /// The dotted name of a registered action (`toast.show`), or empty for
    /// a function called by its path.
    pub action: &'static str,
    pub doc: &'static str,
    pub args: &'static [DeclarativeFnArg],
}

/// One parameter of a [`DeclarativeFnEntry`].
#[derive(Debug)]
pub struct DeclarativeFnArg {
    pub name: &'static str,
    /// The format's type as JSON text (`"text"`, `{"list": "number"}`),
    /// with the placeholders the module docs list.
    pub ty: &'static str,
    /// The Rust type of a number, or of a list's numbers (`u32`), which
    /// `ty` doesn't say; empty for any other argument.
    pub number: &'static str,
}

/// What a component's handlers call. Registered only for a component that
/// lowers and calls something.
#[derive(Debug)]
pub struct DeclarativeCallsEntry {
    pub module_path: &'static str,
    /// The component's name.
    pub name: &'static str,
    /// A function's path as the source spells it (`save`,
    /// `crate::actions::save`), or a registered action's dotted name
    /// (`toast.show`).
    pub calls: &'static [&'static str],
}

/// A `#[theme]` fn: one mode of a theme, its value as data
/// (docs/specs/3868-design-primitives.md §9.7). A const, a base or a fn the
/// value names is resolved by a reader of the source.
#[derive(Debug)]
pub struct ThemeEntry {
    pub module_path: &'static str,
    /// The fn's name. An associated fn's has its type only when read from
    /// source (`LayoutTheme::standard`): no macro on it sees the `impl`.
    pub name: &'static str,
    pub file: &'static str,
    pub line: u32,
    /// `theme`, `mode`, `scheme`, `default_mode`, `returns` and the `value`,
    /// in the nodes `runtime_macros_declarative::theme` lists.
    pub json: &'static str,
}

inventory::collect!(ThemeEntry);
inventory::collect!(DeclarativeFnEntry);
inventory::collect!(DeclarativeCallsEntry);
inventory::collect!(DeclarativeEntry);
inventory::collect!(DeclarativeVerdict);
inventory::collect!(ChoiceTypeEntry);
inventory::collect!(DeclarativeSheetEntry);

/// Every registered [`DeclarativeSheetEntry`].
pub fn declarative_sheets() -> impl Iterator<Item = &'static DeclarativeSheetEntry> {
    inventory::iter::<DeclarativeSheetEntry>()
}

/// Join a definition and its component's own sheets: when `sheets` (a
/// [`DeclarativeSheetEntry`]'s JSON) is the `component_styles!` named like
/// the definition (`styles` is `<name>Styles`), every binding in the body
/// that names one of its slots (`"sheet": "BadgeStyles.root"`) is renamed
/// to the slot (`"root"`) and the definition gains `"sheets"`. Bindings to
/// other components' sheets keep their path. Returns whether it attached.
///
/// The lowering can't do this itself: a component and its
/// `component_styles!` are separate macro calls.
pub fn attach_sheets(def: &mut Value, sheets: &Value) -> bool {
    let (Some(name), Some(styles), Some(slots)) =
        (def.get("name").and_then(Value::as_str), sheets.get("styles").and_then(Value::as_str), sheets.get("sheets").and_then(Value::as_object))
    else {
        return false;
    };
    if styles != format!("{name}Styles") {
        return false;
    }
    let prefix = format!("{styles}.");
    fn rename(v: &mut Value, prefix: &str, slots: &Map<String, Value>) {
        match v {
            Value::Object(o) => {
                if let Some(Value::String(sheet)) = o.get_mut("sheet") {
                    if let Some(slot) = sheet.strip_prefix(prefix).filter(|s| slots.contains_key(*s)) {
                        *sheet = slot.to_string();
                    }
                }
                o.values_mut().for_each(|x| rename(x, prefix, slots));
            }
            Value::Array(a) => a.iter_mut().for_each(|x| rename(x, prefix, slots)),
            _ => {}
        }
    }
    let slots = slots.clone();
    if let Some(body) = def.get_mut("body") {
        rename(body, &prefix, &slots);
    }
    if let Some(o) = def.as_object_mut() {
        o.insert("sheets".into(), Value::Object(slots));
    }
    true
}

/// `{"token": name}` → `{"token": prefix + name}` everywhere in `v`.
fn prefix_tokens(v: &mut Value, prefix: &str) {
    match v {
        Value::Object(o) => {
            if o.len() == 1 {
                if let Some(Value::String(name)) = o.get_mut("token") {
                    name.insert_str(0, prefix);
                    return;
                }
            }
            o.values_mut().for_each(|x| prefix_tokens(x, prefix));
        }
        Value::Array(a) => a.iter_mut().for_each(|x| prefix_tokens(x, prefix)),
        _ => {}
    }
}

/// Every registered [`DeclarativeEntry`].
pub fn declarative_entries() -> impl Iterator<Item = &'static DeclarativeEntry> {
    inventory::iter::<DeclarativeEntry>()
}

/// Every registered [`DeclarativeVerdict`].
pub fn declarative_verdicts() -> impl Iterator<Item = &'static DeclarativeVerdict> {
    inventory::iter::<DeclarativeVerdict>()
}

/// Every registered [`ChoiceTypeEntry`].
pub fn choice_types() -> impl Iterator<Item = &'static ChoiceTypeEntry> {
    inventory::iter::<ChoiceTypeEntry>()
}

/// Marks a [`DeclarativeCallsEntry`] call the source scan resolved: the
/// rest is the full path of the function the source's imports name. No
/// handler can spell it.
pub const RESOLVED_CALL: char = '=';

/// The full paths a call spelled `call` in the module `near` can name with
/// no import: its own module's, or an absolute one (`crate::`, `self::`,
/// `super::`, or a crate's name).
pub fn call_paths(call: &str, near: &str) -> Vec<String> {
    let segments: Vec<&str> = call.split("::").collect();
    let module: Vec<&str> = near.split("::").collect();
    let join = |base: &[&str], rest: &[&str]| base.iter().chain(rest).copied().collect::<Vec<_>>().join("::");
    match segments.first().copied() {
        Some("crate") => vec![join(&module[..1], &segments[1..])],
        Some("self") => vec![join(&module, &segments[1..])],
        Some("super") => {
            let up = segments.iter().take_while(|s| **s == "super").count();
            module.len().checked_sub(up).filter(|n| *n > 0).map(|n| join(&module[..n], &segments[up..])).into_iter().collect()
        }
        _ if segments.len() == 1 => vec![join(&module, &segments)],
        _ => vec![join(&module, &segments), join(&[], &segments)],
    }
}

/// Every registered [`DeclarativeFnEntry`].
pub fn declarative_fns() -> impl Iterator<Item = &'static DeclarativeFnEntry> {
    inventory::iter::<DeclarativeFnEntry>()
}

/// Every registered [`ThemeEntry`].
pub fn themes() -> impl Iterator<Item = &'static ThemeEntry> {
    inventory::iter::<ThemeEntry>()
}

/// Every registered [`DeclarativeCallsEntry`].
pub fn declarative_calls() -> impl Iterator<Item = &'static DeclarativeCallsEntry> {
    inventory::iter::<DeclarativeCallsEntry>()
}

/// A verdict with the catalog's resolution applied.
#[derive(Clone, Debug, PartialEq)]
pub struct Verdict {
    pub declarative: bool,
    pub reasons: Vec<VerdictReason>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct VerdictReason {
    pub at: String,
    pub kind: String,
    pub message: String,
}

impl Verdict {
    /// How a design places the component: `declarative` (its definition is
    /// interpreted) or `native` (an opaque box drawn by its compiled
    /// preview, D-16).
    pub fn placement(&self) -> &'static str {
        if self.declarative {
            "declarative"
        } else {
            "native"
        }
    }

    /// The verdict as the catalog and MCP show it (§7).
    pub fn to_json(&self) -> Value {
        let mut o = Map::new();
        o.insert("declarative".into(), self.declarative.into());
        o.insert("placement".into(), self.placement().into());
        if !self.reasons.is_empty() {
            o.insert(
                "reasons".into(),
                self.reasons.iter().map(|r| json!({ "at": r.at, "kind": r.kind, "message": r.message })).collect(),
            );
        }
        Value::Object(o)
    }
}

/// How deep a record's fields may name other records.
const MAX_RECORD_DEPTH: usize = 8;

impl ResolvedCatalog {
    /// `entry`'s verdict with choice and record types resolved; `None`
    /// when the catalog has none for it (a build without the verdicts).
    pub fn declarative_verdict(&self, entry: &ComponentEntry) -> Option<Verdict> {
        let raw = self.declarative_verdicts().iter().find(|v| v.module_path == entry.module_path && v.name == entry.name)?;
        let mut reasons: Vec<VerdictReason> = raw
            .reasons
            .iter()
            .map(|r| VerdictReason { at: r.at.into(), kind: r.kind.into(), message: r.message.into() })
            .collect();
        if raw.declarative {
            for name in raw.choice_types {
                if self.choice_keys(name, entry.module_path).is_none() && self.record_fields(name, entry.module_path, 0).is_err() {
                    reasons.push(VerdictReason {
                        at: (*name).into(),
                        kind: "choice_not_enumerable".into(),
                        message: format!("choice type `{name}` not enumerable: derive PropControl"),
                    });
                }
            }
            for name in raw.record_types {
                if let Err(message) = self.list_item(name, entry.module_path, 0) {
                    reasons.push(VerdictReason { at: (*name).into(), kind: "generic_type".into(), message });
                }
            }
            let calls = self.declarative_calls().iter().find(|c| c.module_path == entry.module_path && c.name == entry.name);
            for call in calls.into_iter().flat_map(|c| c.calls) {
                // As written, without the scan's mark.
                let shown = call.strip_prefix(RESOLVED_CALL).unwrap_or(call);
                match self.declarative_fn_named(call, entry.module_path) {
                    // An action's name and a resolved path each say which
                    // function is meant; a spelled path may not.
                    None if call.starts_with(RESOLVED_CALL) || call.contains('.') => reasons.push(VerdictReason {
                        at: shown.into(),
                        kind: "function_not_declarative".into(),
                        message: format!("a handler calls `{shown}`, which no `#[declarative_fn]` marks"),
                    }),
                    None => reasons.push(VerdictReason {
                        at: shown.into(),
                        kind: "function_unresolved".into(),
                        message: format!(
                            "unknown: a handler calls `{shown}`, and no `#[declarative_fn]` is at that path. It may be an import or a \
                             re-export of one, which only the source scan follows"
                        ),
                    }),
                    Some(f) => {
                        if let Err(message) = self.declarative_fn_args(f) {
                            reasons.push(VerdictReason { at: shown.into(), kind: "generic_type".into(), message });
                        }
                    }
                }
            }
        }
        if raw.declarative {
            self.ambiguous_components(entry, &mut reasons);
        }
        Some(Verdict { declarative: reasons.is_empty(), reasons })
    }

    /// A reason per component tag in `entry`'s definition that could name
    /// more than one component.
    fn ambiguous_components(&self, entry: &ComponentEntry, reasons: &mut Vec<VerdictReason>) {
        fn tags<'a>(v: &'a Value, out: &mut Vec<&'a str>) {
            match v {
                Value::Array(a) => a.iter().for_each(|x| tags(x, out)),
                Value::Object(o) => {
                    out.extend(o.get("c").and_then(Value::as_str).filter(|c| is_component_tag(c)));
                    o.values().for_each(|x| tags(x, out));
                }
                _ => {}
            }
        }
        let Some(raw) = self.declarative_entries().iter().find(|d| d.module_path == entry.module_path && d.name == entry.name) else { return };
        let Ok(def) = serde_json::from_str::<Value>(raw.json) else { return };
        let mut found = Vec::new();
        tags(&def["body"], &mut found);
        found.sort_unstable();
        found.dedup();
        for tag in found {
            if let Err(could) = self.component_named(tag, entry) {
                let could = could.iter().map(|r| format!("`{}::{}`", r.module_path, r.name)).collect::<Vec<_>>().join(" or ");
                let shown = tag.strip_prefix(RESOLVED_CALL).unwrap_or(tag);
                reasons.push(VerdictReason {
                    at: shown.into(),
                    kind: "component_ambiguous".into(),
                    message: format!("`{shown}` could be {could}; `use` the one meant by its path"),
                });
            }
        }
    }

    /// The definition of a `#[component(declarative)]`, resolved; `None`
    /// for a component that didn't opt in, or whose resolved verdict is
    /// no.
    pub fn declarative_definition(&self, entry: &ComponentEntry) -> Option<Value> {
        if !self.declarative_verdict(entry)?.declarative {
            return None;
        }
        let raw = self.declarative_entries().iter().find(|d| d.module_path == entry.module_path && d.name == entry.name)?;
        let mut def: Value = serde_json::from_str(raw.json).ok()?;
        for prop in def.get_mut("props").and_then(Value::as_array_mut).into_iter().flatten().filter_map(Value::as_object_mut) {
            prop.remove("required");
        }
        self.resolve_types(&mut def, entry.module_path);
        if let Some(body) = def.get_mut("body") {
            self.resolve_nodes(body, entry);
            self.resolve_calls(body, entry.module_path);
        }
        let own = crate::nearest_by_module(
            self.declarative_sheets().iter().copied().filter(|s| {
                s.name == entry.name
                    && serde_json::from_str::<Value>(s.json).is_ok_and(|j| j["styles"] == format!("{}Styles", entry.name))
            }),
            |s| s.module_path,
            entry.module_path,
        );
        if let Some(sheets) = own.and_then(|s| self.declarative_sheet_json(s)) {
            attach_sheets(&mut def, &sheets);
        }
        Some(def)
    }

    /// [`Self::declarative_definition`] as a Rust caller meets it: a data
    /// prop with no default that isn't `#[prop(required)]` has its type's
    /// `Default` as one. A type whose default only code knows (a record, an
    /// enum with a hand-written `Default`) adds none.
    pub fn declarative_definition_with_defaults(&self, entry: &ComponentEntry) -> Option<Value> {
        let mut def = self.declarative_definition(entry)?;
        let raw = self.declarative_entries().iter().find(|d| d.module_path == entry.module_path && d.name == entry.name)?;
        let raw: Value = serde_json::from_str(raw.json).ok()?;
        for (prop, raw) in def.get_mut("props").and_then(Value::as_array_mut).into_iter().flatten().zip(raw["props"].as_array().into_iter().flatten()) {
            if raw["required"] == true || raw["optional"] == true || raw.get("default").is_some() {
                continue;
            }
            if let Some(default) = self.type_default(&raw["type"], entry.module_path) {
                prop["default"] = default;
            }
        }
        Some(def)
    }

    /// The `Default` of a prop type as the macros write it, as a literal.
    fn type_default(&self, ty: &Value, near: &str) -> Option<Value> {
        Some(match ty.as_str() {
            Some("text") => json!({ "text": "" }),
            Some("bool") => json!({ "bool": false }),
            Some("number") => json!({ "number": 0 }),
            Some(_) => return None,
            None if ty.get("list").is_some() => json!({ "list": [] }),
            // `ToneRef`'s.
            None if ty.get("tone").is_some() => json!({ "tone": "primary" }),
            None => json!({ "choice": self.choice_default(ty["choice_type"].as_str()?, near)? }),
        })
    }

    /// The key of the choice type `name`'s `Default`, for the type whose keys
    /// [`Self::choice_keys`] gives.
    fn choice_default(&self, name: &str, near: &str) -> Option<&'static str> {
        let own = crate::nearest_by_module(self.choice_types().iter().copied().filter(|c| c.name == name), |c| c.module_path, near);
        let axis = || {
            let styles = self.component_styles().iter().copied().filter(|s| s.axes.iter().any(|a| a.type_name == name));
            crate::nearest_by_module(styles, |s| s.module_path, near)?.axes.iter().find(|a| a.type_name == name).map(|a| a.default)
        };
        let framework = || FRAMEWORK_CHOICE_DEFAULTS.iter().find(|(n, _)| *n == name).map(|(_, key)| *key);
        own.map(|c| c.default).or_else(axis).or_else(framework).filter(|key| !key.is_empty())
    }

    /// A sheet entry's JSON with every token named as its vocabulary
    /// installs it: the theme's `#[tokens(prefix)]` (read from the
    /// vocabulary's token rows, `name` = prefix + the kebab accessor
    /// path) is put in front of each name. Unchanged when the catalog has
    /// no rows for the vocabulary.
    pub fn declarative_sheet_json(&self, entry: &DeclarativeSheetEntry) -> Option<Value> {
        let mut v: Value = serde_json::from_str(entry.json).ok()?;
        let vocabulary = v.get("vocabulary").and_then(Value::as_str).unwrap_or("").to_string();
        let prefix = self.style_tokens().iter().find(|t| t.vocabulary == vocabulary).and_then(|t| {
            let path = t.path.replace(['.', '_'], "-");
            t.name.strip_suffix(path.as_str()).map(str::to_string)
        });
        if let (Some(prefix), Some(sheets)) = (prefix.filter(|p| !p.is_empty()), v.get_mut("sheets")) {
            prefix_tokens(sheets, &prefix);
        }
        Some(v)
    }

    /// The Rust types of a declarative component's choice props, as `(prop,
    /// type name)`: what a definition's `{"choice": keys}` doesn't keep, and
    /// a caller writing Rust needs ([`Self::choice_path`]).
    pub fn declarative_choices(&self, entry: &ComponentEntry) -> Vec<(String, String)> {
        let raw = self.declarative_entries().iter().find(|d| d.module_path == entry.module_path && d.name == entry.name);
        let def: Value = raw.and_then(|r| serde_json::from_str(r.json).ok()).unwrap_or_default();
        def["props"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|p| Some((p["name"].as_str()?.to_string(), p["type"]["choice_type"].as_str()?.to_string())))
            .collect()
    }

    /// The path the choice type `name`, nearest `near`, is declared at: the
    /// type whose keys [`Self::choice_keys`] gives. A framework enum's is the
    /// author surface's (`runtime_core::TextAlign`).
    pub fn choice_path(&self, name: &str, near: &str) -> Option<String> {
        let own = crate::nearest_by_module(self.choice_types().iter().copied().filter(|c| c.name == name), |c| c.module_path, near);
        let axis = || {
            let styles = self.component_styles().iter().copied().filter(|s| s.axes.iter().any(|a| a.type_name == name));
            crate::nearest_by_module(styles, |s| s.module_path, near).map(|s| s.module_path)
        };
        let framework = || FRAMEWORK_CHOICES.iter().any(|(n, _)| *n == name).then_some("runtime_core");
        let module = own.map(|c| c.module_path).or_else(axis).or_else(framework)?;
        Some(format!("{module}::{name}"))
    }

    /// `ty`, a type of the format as the macros write it (the placeholders
    /// of the module docs), with choices and records filled in. `Err` names
    /// a type the catalog doesn't know.
    pub fn format_type(&self, mut ty: Value, near: &str) -> Result<Value, String> {
        fn placeholder(v: &Value) -> Option<&str> {
            match v {
                Value::Object(o) => ["choice_type", "record_type"]
                    .iter()
                    .find_map(|k| o.get(*k).and_then(Value::as_str))
                    .or_else(|| o.values().find_map(placeholder)),
                Value::Array(a) => a.iter().find_map(placeholder),
                _ => None,
            }
        }
        self.resolve_types(&mut ty, near);
        match placeholder(&ty) {
            Some(name) => Err(name.to_string()),
            None => Ok(ty),
        }
    }

    /// The keys of the choice type `name`, nearest `near`.
    pub fn choice_keys(&self, name: &str, near: &str) -> Option<Vec<String>> {
        if let Some(c) = crate::nearest_by_module(
            self.choice_types().iter().copied().filter(|c| c.name == name),
            |c| c.module_path,
            near,
        ) {
            return Some(c.keys.iter().map(|k| k.to_string()).collect());
        }
        let styles = self.component_styles().iter().copied().filter(|s| s.axes.iter().any(|a| a.type_name == name));
        if let Some(s) = crate::nearest_by_module(styles, |s| s.module_path, near) {
            let axis = s.axes.iter().find(|a| a.type_name == name)?;
            return Some(axis.values.iter().map(|v| v.to_string()).collect());
        }
        let (_, keys) = FRAMEWORK_CHOICES.iter().find(|(n, _)| *n == name)?;
        Some(keys.iter().map(|k| k.to_string()).collect())
    }

    /// A struct's fields as a record type, from its `IdealystSchema`.
    fn record_fields(&self, name: &str, near: &str, depth: usize) -> Result<Value, String> {
        let no_schema = || format!("record type `{name}` has no catalog schema: derive IdealystSchema on it");
        if depth > MAX_RECORD_DEPTH {
            return Err(format!("record type `{name}` nests too deep"));
        }
        let t = crate::nearest_by_module(self.types().iter().copied().filter(|t| t.short_name == name), |t| t.module_path, near)
            .ok_or_else(no_schema)?;
        let TypeShape::Struct { fields } = &t.shape else { return Err(no_schema()) };
        let mut out = Map::new();
        for f in fields.iter() {
            let ty = self
                .field_type(f.type_str, near, depth + 1)
                .map_err(|_| format!("record `{name}`'s field `{}: {}` has no model form", f.name, f.type_str))?;
            out.insert(f.name.to_string(), ty);
        }
        Ok(json!({ "record": out }))
    }

    /// A list's item type: a record, or a choice.
    fn list_item(&self, name: &str, near: &str, depth: usize) -> Result<Value, String> {
        match self.record_fields(name, near, depth) {
            Ok(r) => Ok(r),
            Err(e) => match self.choice_keys(name, near) {
                Some(keys) => Ok(json!({ "choice": keys })),
                None => Err(e),
            },
        }
    }

    /// A record field's type, from its Rust type string.
    fn field_type(&self, ty: &str, near: &str, depth: usize) -> Result<Value, ()> {
        let ty = ty.trim();
        if let Some(inner) = ty.strip_prefix("Option <").or_else(|| ty.strip_prefix("Option<")) {
            return self.field_type(inner.trim_end_matches('>').trim(), near, depth);
        }
        Ok(match ty {
            "String" | "& 'static str" | "&'static str" => json!("text"),
            "bool" => json!("bool"),
            "f32" | "f64" | "i8" | "i16" | "i32" | "i64" | "u8" | "u16" | "u32" | "u64" | "usize" | "isize" => json!("number"),
            "IconData" => json!("icon"),
            "ImageSource" => json!("image"),
            name if name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') => match self.choice_keys(name, near) {
                Some(keys) => json!({ "choice": keys }),
                None => self.record_fields(name, near, depth).map_err(|_| ())?,
            },
            _ => return Err(()),
        })
    }

    /// Replace every `choice_type` / `record_type` placeholder in `v`.
    fn resolve_types(&self, v: &mut Value, near: &str) {
        match v {
            Value::Object(o) => {
                if let Some(Value::String(name)) = o.get("choice_type").cloned() {
                    if o.len() == 1 {
                        *v = match self.choice_keys(&name, near) {
                            Some(keys) => json!({ "choice": keys }),
                            None => self.record_fields(&name, near, 0).unwrap_or_else(|_| json!({ "choice_type": name })),
                        };
                        return;
                    }
                }
                if let Some(Value::String(name)) = o.get("record_type").cloned() {
                    if o.len() == 1 {
                        *v = self.list_item(&name, near, 0).unwrap_or_else(|_| json!({ "record_type": name }));
                        return;
                    }
                }
                o.values_mut().for_each(|x| self.resolve_types(x, near));
            }
            Value::Array(a) => a.iter_mut().for_each(|x| self.resolve_types(x, near)),
            _ => {}
        }
    }

    /// Name every component node by its full path, and mark one that isn't
    /// declarative itself as a native placement.
    fn resolve_nodes(&self, v: &mut Value, host: &ComponentEntry) {
        match v {
            Value::Array(a) => a.iter_mut().for_each(|n| self.resolve_nodes(n, host)),
            Value::Object(o) => {
                if let Some(Value::String(c)) = o.get("c").cloned() {
                    if is_component_tag(&c) {
                        // A path the catalog holds no component for stays
                        // as written, without the scan's mark.
                        if let Some(path) = c.strip_prefix(RESOLVED_CALL) {
                            o.insert("c".into(), path.into());
                        }
                        if let Ok(Some(target)) = self.component_named(&c, host) {
                            o.insert("c".into(), format!("{}::{}", target.module_path, target.name).into());
                            let declarative = self
                                .entries()
                                .iter()
                                .find(|e| e.module_path == target.module_path && e.name == target.name)
                                .and_then(|e| self.declarative_verdict(e))
                                .is_some_and(|v| v.declarative);
                            if !declarative {
                                o.insert("native".into(), true.into());
                            }
                        }
                    }
                }
                for key in ["children", "then", "else", "body"] {
                    if let Some(x) = o.get_mut(key) {
                        self.resolve_nodes(x, host);
                    }
                }
                for key in ["slots", "arms"] {
                    if let Some(Value::Object(m)) = o.get_mut(key) {
                        m.values_mut().for_each(|x| self.resolve_nodes(x, host));
                    }
                }
            }
            _ => {}
        }
    }

    /// Name every called function by its full path.
    fn resolve_calls(&self, v: &mut Value, near: &str) {
        match v {
            Value::Array(a) => a.iter_mut().for_each(|x| self.resolve_calls(x, near)),
            Value::Object(o) => {
                if let Some(Value::String(path)) = o.get_mut("call") {
                    if let Some(f) = self.declarative_fn_named(path, near) {
                        *path = format!("{}::{}", f.module_path, f.name);
                    }
                }
                o.values_mut().for_each(|x| self.resolve_calls(x, near));
            }
            _ => {}
        }
    }

    /// The marked function a handler in the module `near` calls as `call`:
    /// a registered action's dotted name, a call the source scan resolved
    /// ([`RESOLVED_CALL`]), or a path as the source spells it, which names
    /// a function only when one is at exactly that path ([`call_paths`]).
    /// `None` for a resolved call means nothing marks that function; for a
    /// spelled one, that the spelling doesn't say which function it is.
    pub fn declarative_fn_named(&self, call: &str, near: &str) -> Option<&'static DeclarativeFnEntry> {
        let fns = self.declarative_fns().iter().copied();
        if call.contains('.') {
            return crate::nearest_by_module(fns.filter(|f| f.action == call), |f| f.module_path, near);
        }
        let at = |path: &str| fns.clone().find(|f| path.strip_prefix(f.module_path).and_then(|p| p.strip_prefix("::")) == Some(f.name));
        match call.strip_prefix(RESOLVED_CALL) {
            Some(full) => at(full),
            None => call_paths(call, near).iter().find_map(|p| at(p)),
        }
    }

    /// The argument types of `f` in the format, choices and records
    /// filled in; the message names one the catalog can't resolve.
    pub fn declarative_fn_args(&self, f: &DeclarativeFnEntry) -> Result<Vec<Value>, String> {
        f.args
            .iter()
            .map(|a| {
                let ty: Value = serde_json::from_str(a.ty).map_err(|e| format!("`{}`'s argument `{}`: {e}", f.name, a.name))?;
                self.format_type(ty, f.module_path).map_err(|name| {
                    format!(
                        "`{}`'s argument `{}: {name}` has no model form: derive PropControl on an enum, IdealystSchema on a record",
                        f.name, a.name
                    )
                })
            })
            .collect()
    }

    /// The component a node's `c` names, as written in `host`'s module: the
    /// full path the source scan resolved ([`RESOLVED_CALL`]), or else the
    /// host's `composes` edge of the bare tag. A path into a crate is its
    /// component of that name when exactly one is (a re-export:
    /// `idea_ui::Card`). `Err` names every component it could mean.
    fn component_named(&self, c: &str, host: &ComponentEntry) -> Result<Option<EntryRef>, Vec<EntryRef>> {
        let Some(path) = c.strip_prefix(RESOLVED_CALL) else {
            let edge = self.dependencies(&EntryRef::of(host)).iter().find(|e| e.raw_name == c);
            return match edge.map(|e| &e.status) {
                Some(EdgeStatus::Resolved { target }) => Ok(Some(*target)),
                Some(EdgeStatus::Ambiguous { candidates }) => Err(candidates.clone()),
                _ => Ok(None),
            };
        };
        let Some((module, name)) = path.rsplit_once("::") else { return Ok(None) };
        let named: Vec<&&ComponentEntry> = self.entries().iter().filter(|e| e.name == name).collect();
        if let Some(e) = named.iter().find(|e| e.module_path == module) {
            return Ok(Some(EntryRef::of(e)));
        }
        if module.contains("::") {
            return Ok(None);
        }
        let in_crate: Vec<EntryRef> =
            named.iter().filter(|e| crate::origin_crate(e.module_path) == module).map(|e| EntryRef::of(e)).collect();
        match in_crate[..] {
            [] => Ok(None),
            [one] => Ok(Some(one)),
            _ => Err(in_crate),
        }
    }
}

/// Whether a lowered node's `c` is a component rather than a primitive.
fn is_component_tag(c: &str) -> bool {
    c.starts_with(RESOLVED_CALL) || c.contains("::") || c.starts_with(|ch: char| ch.is_ascii_uppercase())
}

// ---------------------------------------------------------------------
// The document: one slice per type, written and read back here.
// ---------------------------------------------------------------------

fn leak(s: &str) -> &'static str {
    Box::leak(s.to_owned().into_boxed_str())
}

fn leak_strs(v: &Value) -> &'static [&'static str] {
    let out: Vec<&'static str> = v.as_array().into_iter().flatten().filter_map(Value::as_str).map(leak).collect();
    Box::leak(out.into_boxed_slice())
}

impl CatalogSlice for DeclarativeEntry {
    const KEY: &'static str = "declarative";

    fn registered() -> Vec<&'static Self> {
        declarative_entries().collect()
    }

    fn sort(v: &mut [&'static Self]) {
        v.sort_by_key(|e| (e.module_path, e.name));
    }

    /// The definition is written as JSON, not as a string of it.
    fn to_json(&self) -> Value {
        let definition: Value = serde_json::from_str(self.json).unwrap_or(Value::Null);
        json!({ "module_path": self.module_path, "name": self.name, "definition": definition })
    }
}

impl LeakFromJson for DeclarativeEntry {
    fn from_json(v: &Value) -> Option<&'static Self> {
        let definition = v.get("definition").filter(|d| d.is_object())?;
        Some(Box::leak(Box::new(DeclarativeEntry {
            module_path: leak(v["module_path"].as_str()?),
            name: leak(v["name"].as_str()?),
            json: leak(&definition.to_string()),
        })))
    }
}

impl CatalogSlice for DeclarativeVerdict {
    const KEY: &'static str = "declarative_verdicts";

    fn registered() -> Vec<&'static Self> {
        declarative_verdicts().collect()
    }

    fn sort(v: &mut [&'static Self]) {
        v.sort_by_key(|e| (e.module_path, e.name));
    }

    fn to_json(&self) -> Value {
        json!({
            "module_path": self.module_path,
            "name": self.name,
            "declarative": self.declarative,
            "reasons": self.reasons.iter().map(|r| json!({ "at": r.at, "kind": r.kind, "message": r.message })).collect::<Vec<_>>(),
            "choice_types": self.choice_types,
            "record_types": self.record_types,
        })
    }
}

impl LeakFromJson for DeclarativeVerdict {
    fn from_json(v: &Value) -> Option<&'static Self> {
        let reasons: Vec<DeclarativeReason> = v["reasons"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|r| {
                Some(DeclarativeReason {
                    at: leak(r["at"].as_str()?),
                    kind: leak(r["kind"].as_str()?),
                    message: leak(r["message"].as_str().unwrap_or("")),
                })
            })
            .collect();
        Some(Box::leak(Box::new(DeclarativeVerdict {
            module_path: leak(v["module_path"].as_str()?),
            name: leak(v["name"].as_str()?),
            declarative: v["declarative"].as_bool()?,
            reasons: Box::leak(reasons.into_boxed_slice()),
            choice_types: leak_strs(&v["choice_types"]),
            record_types: leak_strs(&v["record_types"]),
        })))
    }
}

impl CatalogSlice for ChoiceTypeEntry {
    const KEY: &'static str = "choice_types";

    fn registered() -> Vec<&'static Self> {
        choice_types().collect()
    }

    fn sort(v: &mut [&'static Self]) {
        v.sort_by_key(|e| (e.module_path, e.name));
    }

    fn to_json(&self) -> Value {
        json!({ "module_path": self.module_path, "name": self.name, "keys": self.keys, "default": self.default })
    }
}

impl CatalogSlice for DeclarativeSheetEntry {
    const KEY: &'static str = "declarative_sheets";

    fn registered() -> Vec<&'static Self> {
        declarative_sheets().collect()
    }

    fn sort(v: &mut [&'static Self]) {
        v.sort_by_key(|e| (e.module_path, e.name));
    }

    /// The sheets are written as JSON, not as a string of it.
    fn to_json(&self) -> Value {
        let sheets: Value = serde_json::from_str(self.json).unwrap_or(Value::Null);
        json!({ "module_path": self.module_path, "name": self.name, "sheets": sheets })
    }
}

impl LeakFromJson for DeclarativeSheetEntry {
    fn from_json(v: &Value) -> Option<&'static Self> {
        let sheets = v.get("sheets").filter(|d| d.is_object())?;
        Some(Box::leak(Box::new(DeclarativeSheetEntry {
            module_path: leak(v["module_path"].as_str()?),
            name: leak(v["name"].as_str()?),
            json: leak(&sheets.to_string()),
        })))
    }
}

impl CatalogSlice for ThemeEntry {
    const KEY: &'static str = "themes";

    fn registered() -> Vec<&'static Self> {
        themes().collect()
    }

    fn sort(v: &mut [&'static Self]) {
        v.sort_by_key(|e| (e.module_path, e.name));
    }

    /// The value is written as JSON, not as a string of it.
    fn to_json(&self) -> Value {
        let value = serde_json::from_str::<Value>(self.json).unwrap_or(Value::Null);
        json!({ "module_path": self.module_path, "name": self.name, "file": self.file, "line": self.line, "theme": value })
    }
}

impl LeakFromJson for ThemeEntry {
    fn from_json(v: &Value) -> Option<&'static Self> {
        Some(Box::leak(Box::new(ThemeEntry {
            module_path: leak(v["module_path"].as_str()?),
            name: leak(v["name"].as_str()?),
            file: leak(v["file"].as_str().unwrap_or("")),
            line: v["line"].as_u64().unwrap_or(0) as u32,
            json: leak(&v["theme"].to_string()),
        })))
    }
}

impl CatalogSlice for DeclarativeFnEntry {
    const KEY: &'static str = "declarative_fns";

    fn registered() -> Vec<&'static Self> {
        declarative_fns().collect()
    }

    fn sort(v: &mut [&'static Self]) {
        v.sort_by_key(|e| (e.module_path, e.name));
    }

    /// An argument's type is written as JSON, not as a string of it.
    fn to_json(&self) -> Value {
        let args: Vec<Value> = self
            .args
            .iter()
            .map(|a| {
                let ty = serde_json::from_str::<Value>(a.ty).unwrap_or(Value::Null);
                json!({ "name": a.name, "type": ty, "number": a.number })
            })
            .collect();
        json!({ "module_path": self.module_path, "name": self.name, "action": self.action, "doc": self.doc, "args": args })
    }
}

impl LeakFromJson for DeclarativeFnEntry {
    fn from_json(v: &Value) -> Option<&'static Self> {
        let args: Vec<DeclarativeFnArg> = v["args"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|a| {
                Some(DeclarativeFnArg {
                    name: leak(a["name"].as_str()?),
                    ty: leak(&a["type"].to_string()),
                    number: leak(a["number"].as_str().unwrap_or("")),
                })
            })
            .collect();
        Some(Box::leak(Box::new(DeclarativeFnEntry {
            module_path: leak(v["module_path"].as_str()?),
            name: leak(v["name"].as_str()?),
            action: leak(v["action"].as_str().unwrap_or("")),
            doc: leak(v["doc"].as_str().unwrap_or("")),
            args: Box::leak(args.into_boxed_slice()),
        })))
    }
}

impl CatalogSlice for DeclarativeCallsEntry {
    const KEY: &'static str = "declarative_calls";

    fn registered() -> Vec<&'static Self> {
        declarative_calls().collect()
    }

    fn sort(v: &mut [&'static Self]) {
        v.sort_by_key(|e| (e.module_path, e.name));
    }

    fn to_json(&self) -> Value {
        json!({ "module_path": self.module_path, "name": self.name, "calls": self.calls })
    }
}

impl LeakFromJson for DeclarativeCallsEntry {
    fn from_json(v: &Value) -> Option<&'static Self> {
        Some(Box::leak(Box::new(DeclarativeCallsEntry {
            module_path: leak(v["module_path"].as_str()?),
            name: leak(v["name"].as_str()?),
            calls: leak_strs(&v["calls"]),
        })))
    }
}

impl LeakFromJson for ChoiceTypeEntry {
    fn from_json(v: &Value) -> Option<&'static Self> {
        Some(Box::leak(Box::new(ChoiceTypeEntry {
            module_path: leak(v["module_path"].as_str()?),
            name: leak(v["name"].as_str()?),
            keys: leak_strs(&v["keys"]),
            default: leak(v["default"].as_str().unwrap_or_default()),
        })))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CatalogParts, EdgeRef, PropFieldSpec, StyleAxisSpec, TypeEntry};

    fn component(name: &'static str, composes: &'static [EdgeRef]) -> &'static ComponentEntry {
        Box::leak(Box::new(ComponentEntry {
            name,
            module_path: "decl::ui",
            file: "src/ui.rs",
            line: 1,
            docs: "",
            composes,
            params: &[],
        }))
    }

    fn verdict(name: &'static str, declarative: bool, choices: &'static [&'static str]) -> &'static DeclarativeVerdict {
        Box::leak(Box::new(DeclarativeVerdict {
            module_path: "decl::ui",
            name,
            declarative,
            reasons: if declarative {
                &[]
            } else {
                &[DeclarativeReason { at: "open", kind: "needs_signals", message: "local state" }]
            },
            choice_types: choices,
            record_types: if name == "Host" { &["TabItem"] } else { &[] },
        }))
    }

    /// The catalog a design reads (§7, §9.1): a host using a choice from a
    /// `component_styles!` axis, one from `derive(PropControl)`, a record
    /// list, a declarative child and a native one; and a component whose
    /// choice type the catalog can't enumerate.
    fn host_parts() -> CatalogParts {
        static AXES: [StyleAxisSpec; 1] =
            [StyleAxisSpec { name: "tone", type_name: "HostTone", values: &["neutral", "danger_zone"], default: "neutral" }];
        static STYLES: crate::ComponentStylesEntry = crate::ComponentStylesEntry {
            name: "Host",
            module_path: "decl::ui",
            file: "src/ui.rs",
            line: 1,
            docs: "",
            vocabulary: "()",
            styles: "HostStyles",
            slot_styles: "HostSlotStyles",
            axes: &AXES,
            slots: &[],
        };
        static FIELDS: [PropFieldSpec; 2] = [
            PropFieldSpec { name: "id", type_str: "String", doc: "", constraint: "" },
            PropFieldSpec { name: "count", type_str: "Option < u32 >", doc: "", constraint: "" },
        ];
        static TAB: TypeEntry =
            TypeEntry { short_name: "TabItem", module_path: "decl::ui", docs: "", shape: TypeShape::Struct { fields: &FIELDS } };
        static SIZE: ChoiceTypeEntry = ChoiceTypeEntry { module_path: "decl::ui", name: "Size", keys: &["small", "large"], default: "small" };
        static HOST_EDGES: [EdgeRef; 2] = [EdgeRef { name: "Pill", line: 3 }, EdgeRef { name: "Gauge", line: 4 }];
        let host_def = json!({
            "format": 3, "kind": "component", "name": "Host",
            "props": [
                { "name": "tone", "type": { "choice_type": "HostTone" } },
                { "name": "size", "type": { "choice_type": "Size" } },
                { "name": "tabs", "type": { "list": { "record_type": "TabItem" } } }
            ],
            "body": [ { "id": "n0", "c": "view", "children": [ { "id": "n1", "c": "Pill" }, { "id": "n2", "c": "Gauge" } ] } ]
        });
        let entry = |name: &'static str, def: Value| -> &'static DeclarativeEntry {
            Box::leak(Box::new(DeclarativeEntry { module_path: "decl::ui", name, json: leak(&def.to_string()) }))
        };
        CatalogParts {
            components: vec![component("Host", &HOST_EDGES), component("Pill", &[]), component("Gauge", &[]), component("Odd", &[])],
            types: vec![&TAB],
            component_styles: vec![&STYLES],
            choice_types: vec![&SIZE],
            declarative_verdicts: vec![
                verdict("Host", true, &["HostTone", "Size"]),
                verdict("Pill", true, &[]),
                verdict("Gauge", false, &[]),
                verdict("Odd", true, &["Mystery"]),
            ],
            declarative: vec![entry("Host", host_def), entry("Odd", json!({ "format": 3, "kind": "component", "name": "Odd", "body": [] }))],
            ..Default::default()
        }
    }

    fn catalog() -> ResolvedCatalog {
        let doc = host_parts().to_json();
        assert_eq!(CatalogParts::from_json(&doc).unwrap().to_json(), doc, "the slices round-trip");
        ResolvedCatalog::build_from_json(&doc.to_string()).unwrap()
    }

    #[test]
    fn a_definition_resolves_its_choices_records_and_native_children() {
        let cat = catalog();
        let host = *cat.entries().iter().find(|e| e.name == "Host").unwrap();
        let def = cat.declarative_definition(host).expect("Host is declarative");
        let ty = |name: &str| def["props"].as_array().unwrap().iter().find(|p| p["name"] == name).unwrap()["type"].clone();
        assert_eq!(ty("tone"), json!({ "choice": ["neutral", "danger_zone"] }), "a component_styles! axis, keys as its arms");
        assert_eq!(ty("size"), json!({ "choice": ["small", "large"] }), "a derive(PropControl) enum");
        assert_eq!(ty("tabs"), json!({ "list": { "record": { "id": "text", "count": "number" } } }));
        let kids = &def["body"][0]["children"];
        assert_eq!(kids[0], json!({ "id": "n1", "c": "decl::ui::Pill" }));
        assert_eq!(kids[1], json!({ "id": "n2", "c": "decl::ui::Gauge", "native": true }), "a native child is marked");
    }

    #[test]
    fn a_definition_with_defaults_fills_what_rust_lets_a_caller_leave_out() {
        let mut parts = host_parts();
        let def = json!({
            "format": 3, "kind": "component", "name": "Host", "body": [],
            "props": [
                { "name": "size", "type": { "choice_type": "Size" } },
                { "name": "side", "type": { "choice_type": "ElementSide" } },
                { "name": "title", "type": "text", "required": true },
                { "name": "note", "type": "text", "optional": true },
                { "name": "count", "type": "number", "default": { "number": 3 } },
                { "name": "tab", "type": { "choice_type": "TabItem" } },
                { "name": "lead", "type": "slot" }
            ]
        });
        parts.declarative = vec![Box::leak(Box::new(DeclarativeEntry { module_path: "decl::ui", name: "Host", json: leak(&def.to_string()) }))];
        let cat = ResolvedCatalog::build_from_json(&parts.to_json().to_string()).unwrap();
        let host = *cat.entries().iter().find(|e| e.name == "Host").unwrap();
        let read = cat.declarative_definition(host).unwrap();
        assert_eq!(read["props"][2], json!({ "name": "title", "type": "text" }), "the format has no `required`");
        assert_eq!(read["props"][0].get("default"), None);
        let bare = json!({ "format": 3, "kind": "component", "name": "Host", "body": [] });
        let mut none = host_parts();
        none.declarative = vec![Box::leak(Box::new(DeclarativeEntry { module_path: "decl::ui", name: "Host", json: leak(&bare.to_string()) }))];
        let none = ResolvedCatalog::build_from_json(&none.to_json().to_string()).unwrap();
        let bare_host = *none.entries().iter().find(|e| e.name == "Host").unwrap();
        assert_eq!(none.declarative_definition_with_defaults(bare_host), Some(bare), "no props, no key");

        let filled = cat.declarative_definition_with_defaults(host).unwrap();
        let defaults: Vec<Option<&Value>> = filled["props"].as_array().unwrap().iter().map(|p| p.get("default")).collect();
        let (small, below, three) = (json!({ "choice": "small" }), json!({ "choice": "below" }), json!({ "number": 3 }));
        assert_eq!(defaults, [Some(&small), Some(&below), None, None, Some(&three), None, None]);
    }

    #[test]
    fn verdicts_carry_reasons_and_an_unenumerable_choice_turns_one_native() {
        let cat = catalog();
        let find = |name: &str| *cat.entries().iter().find(|e| e.name == name).unwrap();

        let gauge = cat.declarative_verdict(find("Gauge")).unwrap();
        assert_eq!(gauge.placement(), "native");
        assert_eq!(gauge.to_json()["reasons"][0]["kind"], "needs_signals");
        assert!(cat.declarative_definition(find("Gauge")).is_none());

        let odd = cat.declarative_verdict(find("Odd")).unwrap();
        assert!(!odd.declarative);
        assert_eq!((odd.reasons[0].at.as_str(), odd.reasons[0].kind.as_str()), ("Mystery", "choice_not_enumerable"));
        assert!(cat.declarative_definition(find("Odd")).is_none(), "a definition the catalog can't resolve isn't served");

        let pill = cat.declarative_verdict(find("Pill")).unwrap();
        assert_eq!(pill.to_json(), json!({ "declarative": true, "placement": "declarative" }));
    }

    /// A definition is served with its own sheets attached (§9.1): its
    /// bindings to `PanelStyles` slots move to the slot names, a binding
    /// to another component's sheet keeps its path, and every token gets
    /// the vocabulary's `#[tokens(prefix)]`, read from its token rows. The
    /// sheet entry round-trips through the catalog document.
    #[test]
    fn a_definition_is_served_with_its_own_sheets_and_the_token_prefix() {
        static TOKEN: crate::StyleTokenEntry = crate::StyleTokenEntry {
            name: "layout-space-md",
            path: "space.md",
            namespace: "space",
            value_type: "Length",
            default_value: crate::TokenDefault::Value("12px"),
            vocabulary: "LayoutTheme",
        };
        let sheets = json!({
            "name": "Panel", "styles": "PanelStyles", "vocabulary": "LayoutTheme",
            "sheets": {
                "root": { "base": { "gap": {"token": "space-md"}, "opacity": {"number": 0.5} } },
                "title": { "base": { "color": {"color": "#000"} } }
            }
        });
        let def = json!({
            "format": 3, "kind": "component", "name": "Panel",
            "body": [ { "id": "n0", "c": "view", "props": { "style": {"sheet": "PanelStyles.root"} },
                        "children": [ { "id": "n1", "c": "text", "props": { "style": {"sheet": "ButtonStyles.label"} } } ] } ]
        });
        let parts = CatalogParts {
            components: vec![component("Panel", &[])],
            style_tokens: vec![&TOKEN],
            declarative_verdicts: vec![verdict("Panel", true, &[])],
            declarative: vec![Box::leak(Box::new(DeclarativeEntry { module_path: "decl::ui", name: "Panel", json: leak(&def.to_string()) }))],
            declarative_sheets: vec![Box::leak(Box::new(DeclarativeSheetEntry {
                module_path: "decl::ui",
                name: "Panel",
                json: leak(&sheets.to_string()),
            }))],
            ..Default::default()
        };
        let doc = parts.to_json();
        assert_eq!(CatalogParts::from_json(&doc).unwrap().to_json(), doc, "the slices round-trip");
        let cat = ResolvedCatalog::build_from_json(&doc.to_string()).unwrap();
        let panel = *cat.entries().iter().find(|e| e.name == "Panel").unwrap();
        let served = cat.declarative_definition(panel).expect("Panel is declarative");
        assert_eq!(served["body"][0]["props"]["style"], json!({"sheet": "root"}));
        assert_eq!(served["body"][0]["children"][0]["props"]["style"], json!({"sheet": "ButtonStyles.label"}), "not its own");
        assert_eq!(served["sheets"]["root"]["base"]["gap"], json!({"token": "layout-space-md"}));
        assert_eq!(served["sheets"]["title"], sheets["sheets"]["title"]);
    }

    /// A handler's calls are looked up in the marked functions: by the
    /// exact path a spelling or the scan names, and by an action's dotted
    /// name. A spelling that names none is unknown, not guessed. The
    /// definition gets the full path; a function nothing marks, and one
    /// whose argument has no model form, make the verdict no.
    #[test]
    fn a_called_function_resolves_to_its_marked_entry_or_refuses_the_component() {
        let entry = |module_path: &'static str, name: &'static str, action: &'static str, args: &'static [DeclarativeFnArg]| {
            &*Box::leak(Box::new(DeclarativeFnEntry { module_path, name, action, doc: "", args }))
        };
        static ID: [DeclarativeFnArg; 1] = [DeclarativeFnArg { name: "id", ty: "\"text\"", number: "" }];
        static FORM: [DeclarativeFnArg; 1] = [DeclarativeFnArg { name: "form", ty: "{\"record_type\":\"Missing\"}", number: "" }];
        let host = |name: &'static str, calls: &'static [&'static str], body: Value| {
            let def = json!({ "format": 3, "kind": "component", "name": name, "body": [{ "id": "n0", "c": "pressable", "props": { "on_click": body } }] });
            (
                component(name, &[]),
                verdict(name, true, &[]),
                &*Box::leak(Box::new(DeclarativeEntry { module_path: "decl::ui", name, json: leak(&def.to_string()) })),
                &*Box::leak(Box::new(DeclarativeCallsEntry { module_path: "decl::ui", name, calls })),
            )
        };
        let hosts = [
            host(
                "Saver",
                &["save", "crate::actions::save", "toast.show", "=kit::db::writes::save"],
                json!([
                    { "call": "save" },
                    { "call": "crate::actions::save", "args": [{ "text": "x" }] },
                    { "action": "toast.show" },
                    { "call": "=kit::db::writes::save" }
                ]),
            ),
            host("Unmarked", &["=decl::ui::close"], json!({ "call": "=decl::ui::close" })),
            host("Unknown", &["keep"], json!({ "call": "keep" })),
            host("Formless", &["submit"], json!({ "call": "submit" })),
        ];
        let parts = CatalogParts {
            components: hosts.iter().map(|h| h.0).collect(),
            declarative_verdicts: hosts.iter().map(|h| h.1).collect(),
            declarative: hosts.iter().map(|h| h.2).collect(),
            declarative_calls: hosts.iter().map(|h| h.3).collect(),
            declarative_fns: vec![
                entry("decl::ui", "save", "", &[]),
                entry("decl::actions", "save", "", &ID),
                // Re-exported elsewhere: the scan names where it is.
                entry("kit::db::writes", "save", "", &[]),
                entry("toaster", "show", "toast.show", &ID),
                entry("decl::ui", "submit", "", &FORM),
            ],
            ..Default::default()
        };
        let doc = parts.to_json();
        assert_eq!(CatalogParts::from_json(&doc).unwrap().to_json(), doc, "the slices round-trip");
        let cat = ResolvedCatalog::build_from_json(&doc.to_string()).unwrap();
        let find = |name: &str| *cat.entries().iter().find(|e| e.name == name).unwrap();

        let def = cat.declarative_definition(find("Saver")).expect("every call is marked");
        assert_eq!(
            def["body"][0]["props"]["on_click"],
            json!([
                { "call": "decl::ui::save" },
                { "call": "decl::actions::save", "args": [{ "text": "x" }] },
                { "action": "toast.show" },
                { "call": "kit::db::writes::save" }
            ])
        );
        let reason = |name: &str| {
            let v = cat.declarative_verdict(find(name)).unwrap();
            assert!(!v.declarative, "{name}");
            (v.reasons[0].at.clone(), v.reasons[0].kind.clone())
        };
        assert_eq!(reason("Unmarked"), ("decl::ui::close".into(), "function_not_declarative".into()));
        assert_eq!(reason("Unknown"), ("keep".into(), "function_unresolved".into()));
        assert_eq!(reason("Formless"), ("submit".into(), "generic_type".into()));
    }

    /// `attach_sheets` joins only the `component_styles!` named like the
    /// definition.
    #[test]
    fn attach_sheets_only_joins_the_components_own_styles() {
        let mut def = json!({ "name": "Panel", "body": [ { "props": { "style": {"sheet": "CardStyles.root"} } } ] });
        let other = json!({ "styles": "CardStyles", "sheets": { "root": {} } });
        assert!(!attach_sheets(&mut def, &other));
        assert!(def.get("sheets").is_none());
        let stylesheet = json!({ "styles": "Panel", "sheets": { "panel": {} } });
        assert!(!attach_sheets(&mut def, &stylesheet), "a stylesheet! of the same name isn't the component's styles");
    }

    /// Two crates each have a `Card`. The bare tag could mean either, so it
    /// is refused naming both; the path the scan resolved names one.
    #[test]
    fn component_named_picks_by_full_path_when_two_crates_have_the_name() {
        static EDGES: [EdgeRef; 1] = [EdgeRef { name: "Card", line: 1 }];
        let in_module = |module_path: &'static str| {
            let c: &'static ComponentEntry =
                Box::leak(Box::new(ComponentEntry { module_path, ..*component("Card", &[]) }));
            c
        };
        let host = component("Host", &EDGES);
        let cat = ResolvedCatalog::build_from(vec![host, in_module("one::ui::card"), in_module("two::card")]);
        let named = |c: &str| cat.component_named(c, host).map(|r| r.map(|r| r.module_path));
        assert_eq!(named("=two::card::Card"), Ok(Some("two::card")));
        assert_eq!(named("=one::Card"), Ok(Some("one::ui::card")), "a crate's public path");
        assert_eq!(named("=three::Card"), Ok(None));
        let could = named("Card").expect_err("a bare tag two crates answer to");
        let mut modules: Vec<&str> = could.iter().map(|r| r.module_path).collect();
        modules.sort_unstable();
        assert_eq!(modules, ["one::ui::card", "two::card"]);
    }

}

//! Format-3 sheets at run time (docs/specs/3868-design-primitives.md §5.4,
//! §8.2): a model [`Sheet`] becomes a runtime [`StyleSheet`], the same
//! object a `stylesheet!` or `component_styles!` slot builds.
//!
//! # Values
//!
//! A model value (`{"px": 12}`, `{"choice": "Row"}`, `{"token":
//! "color-surface"}`, §3.5) becomes the property's serde form
//! (`{"Px": 12.0}`, `"Row"`, `Tokenized::Token`), guided by the shape the
//! framework manifest traced for that property, and the block of rules is
//! deserialized as one [`StyleRules`] (runtime-shared's `remote-serde`
//! derives). The manifest's shapes and the serde form come from the same
//! derives, so every property, struct value and enum variant the
//! framework has converts with no table kept here; a variant the
//! framework adds (a viewport unit) converts the moment it exists.
//!
//! A token keeps its name, so web writes `var(--name, fallback)` and a
//! theme switch re-resolves it with no rebuild. Its fallback is the value
//! the caller's `fallbacks` give for that name (the starting mode's
//! resolved values, WP-D), else a zero of the token's kind (transparent,
//! `0px`, `0`).
//!
//! # Layers
//!
//! Each model layer goes through the builder `stylesheet!`'s expansion
//! uses, so the framework's own precedence holds (base < breakpoints <
//! containers < axes, each arm followed by its own breakpoints < states <
//! compounds; `StyleSheet`'s docs):
//!
//! | Model | `StyleSheet` |
//! |---|---|
//! | `base`, plus `transitions` as its `*_transition` fields | `StyleSheet::new` |
//! | `breakpoints.md` | `variant("__bp_md", "on", …)` |
//! | `containers."400"` | `variant(container_axis_name(400.0), "on", …)` |
//! | `axes.tone.arms.primary`, `default` | `variant("tone", "primary", …)`, `variant_default` |
//! | an arm's `breakpoints.lg` (#3861) | `variant_breakpoint(axis, arm, Lg, …)` |
//! | `states.hovered` | `variant("__state_hovered", "on", …)` |
//! | `compounds[i]` | `compound(when, …)` |
//! | a node's `restyle` (base and arms) | `layer_base`, `layer_variant` |
//!
//! Two axes that set the same property resolve as the framework resolves
//! them: the alphabetically later axis name wins (`StyleSheet`'s "Axes
//! merge in ALPHABETICAL axis-name order"), whatever order the model
//! declares them in. Generated Rust behaves the same, so the interpreter
//! and codegen agree.
//!
//! # Identity
//!
//! Every built sheet is finished with [`StyleSheet::premint_as`] over its
//! content: the sheet's JSON, the restyle's, and the fallback of every
//! token it names ([`premint_identity`]). Equal content gives one class
//! and any change gives another, the scheme `stylesheet!` uses with its
//! source text. A premint build's dump (which runs the app) registers the
//! sheet and emits its CSS; every other build resolves it through the
//! style engine, and SSR writes its rules, `@media` blocks included, into
//! the page head.

use std::collections::BTreeMap;
use std::rc::Rc;

use design_manifest::{snake_case, Manifest, Payload, Shape, TypeSchema};
use design_model::v3::{Definition, Restyle, Rules, Sheet};
use runtime_shared::{container_axis_name, Breakpoint, StyleRules, StyleSheet};
use serde_json::{json, Map, Value as Json};

/// Token name → value in the model's value forms: where a token's
/// fallback comes from (a resolved mode's values).
pub type Fallbacks = BTreeMap<String, Json>;

/// A sheet that can't be built, and where in it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SheetError {
    /// `sheets.root.axes.tone.primary.background`, as the check names places.
    pub at: String,
    pub message: String,
}

impl std::fmt::Display for SheetError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.at, self.message)
    }
}

/// Every sheet of `def`, by slot name, each finished with its premint
/// identity. A definition that passed the check builds; the first error
/// otherwise.
pub fn build_sheets(
    def: &Definition,
    m: &Manifest,
    fallbacks: &Fallbacks,
) -> Result<BTreeMap<String, Rc<StyleSheet>>, SheetError> {
    def.sheets
        .iter()
        .map(|(name, sheet)| Ok((name.to_string(), build(sheet, None, m, fallbacks, &format!("sheets.{name}"))?)))
        .collect()
}

/// One sheet as a runtime [`StyleSheet`], with a caller's `restyle`
/// layered over it when there is one. `at` prefixes error places.
pub fn build(
    sheet: &Sheet,
    restyle: Option<&Restyle>,
    m: &Manifest,
    fallbacks: &Fallbacks,
    at: &str,
) -> Result<Rc<StyleSheet>, SheetError> {
    let mut used = Fallbacks::new();
    let mut cx = Cx { m, fallbacks, used: &mut used };
    let here = |layer: &str| format!("{at}.{layer}");

    let mut base = sheet.base.clone();
    for (prop, value) in &sheet.transitions {
        base.insert(format!("{prop}_transition"), value.clone());
    }
    let base = cx.rules(&base, &here("base"))?;
    let mut out = StyleSheet::new(move |_| base.clone());

    for (bp, rules) in &sheet.breakpoints {
        let axis = breakpoint(bp, &here("breakpoints"))?.axis_name().expect("xs is never a model breakpoint");
        let rules = cx.rules(rules, &here(&format!("breakpoints.{bp}")))?;
        out = out.variant(axis, "on", move |_| rules.clone());
    }
    for (min, rules) in &sheet.containers {
        let px: u32 = min.parse().map_err(|_| err(&here("containers"), format!("`{min}` is not a min width in px")))?;
        let rules = cx.rules(rules, &here(&format!("containers.{min}")))?;
        out = out.variant(container_axis_name(px as f32), "on", move |_| rules.clone());
    }
    for (axis, def) in sheet.axes.iter() {
        for (arm, rules) in def.arms.iter() {
            let at = here(&format!("axes.{axis}.{arm}"));
            let arm_rules = cx.rules(&rules.rules, &at)?;
            out = out.variant(axis.to_string(), arm.to_string(), move |_| arm_rules.clone());
            if !rules.breakpoints.is_empty() && !m.features.arm_breakpoints {
                return Err(err(
                    &at,
                    "breakpoints inside a variant arm need the framework's arm breakpoints (#3861), which this framework lacks",
                ));
            }
            for (bp, inner) in &rules.breakpoints {
                let at = format!("{at}.breakpoints.{bp}");
                if inner.contains_key("breakpoints") {
                    return Err(err(&at, "an arm's breakpoint can't hold breakpoints of its own"));
                }
                let b = breakpoint(bp, &at)?;
                let inner = cx.rules(inner, &at)?;
                out = out.variant_breakpoint(axis.to_string(), arm.to_string(), b, move |_| inner.clone());
            }
        }
        out = out.variant_default(axis.to_string(), def.default.clone());
    }
    for (state, rules) in &sheet.states {
        if !m.style.states.contains(state) {
            return Err(err(&here("states"), format!("`{state}` is not a style state ({})", m.style.states.join(", "))));
        }
        let rules = cx.rules(rules, &here(&format!("states.{state}")))?;
        out = out.variant(format!("__state_{state}"), "on", move |_| rules.clone());
    }
    for (i, c) in sheet.compounds.iter().enumerate() {
        let rules = cx.rules(&c.rules, &here(&format!("compounds[{i}]")))?;
        let when: Vec<(String, String)> = c.when.iter().map(|(a, v)| (a.clone(), v.clone())).collect();
        out = out.compound(when, move |_| rules.clone());
    }
    if let Some(r) = restyle {
        out = out.layer_base(cx.rules(&r.base, &format!("{at}.restyle.base"))?);
        for (axis, arms) in &r.axes {
            for (arm, rules) in arms {
                out = out.layer_variant(axis.clone(), arm.clone(), cx.rules(rules, &format!("{at}.restyle.{axis}.{arm}"))?);
            }
        }
    }
    Ok(out.premint_as(&premint_identity(sheet, restyle, &used)))
}

/// The premint identity of a built sheet: its content, so equal sheets
/// share a class and any change mints another. Covers the sheet, the
/// restyle and the fallback of every token the rules name, since the
/// fallback is written into the CSS (`var(--name, fallback)`).
pub fn premint_identity(sheet: &Sheet, restyle: Option<&Restyle>, used: &Fallbacks) -> String {
    format!(
        "design-sheet|{}|{}|{}",
        serde_json::to_string(sheet).expect("a sheet serializes"),
        restyle.map(|r| serde_json::to_string(r).expect("a restyle serializes")).unwrap_or_default(),
        serde_json::to_string(used).expect("fallbacks serialize"),
    )
}

/// One block of model rules as [`StyleRules`]: what each sheet layer
/// holds. `at` prefixes error places.
pub fn rules(block: &Rules, m: &Manifest, fallbacks: &Fallbacks, at: &str) -> Result<StyleRules, SheetError> {
    let mut used = Fallbacks::new();
    Cx { m, fallbacks, used: &mut used }.rules(block, at)
}

/// One whole model value (`{"px": 4}`, `{"full": true}`) as the serde
/// form of `shape`: how [`crate::theme`] reads a token's value with the
/// same conversion the sheets use. A token reference is refused here
/// (a token's value is a literal).
pub(crate) fn literal(v: &Json, shape: &Shape, m: &Manifest) -> Result<Json, String> {
    if is_token(v) {
        return Err(format!("expected a literal, got the token reference `{v}`"));
    }
    let mut used = Fallbacks::new();
    Cx { m, fallbacks: &Fallbacks::new(), used: &mut used }.value(v, shape, true)
}

fn breakpoint(name: &str, at: &str) -> Result<Breakpoint, SheetError> {
    Breakpoint::from_axis_name(&format!("__bp_{name}"))
        .ok_or_else(|| err(at, format!("`{name}` is not a breakpoint (sm, md, lg, xl)")))
}

fn err(at: &str, message: impl Into<String>) -> SheetError {
    SheetError { at: at.to_string(), message: message.into() }
}

struct Cx<'a> {
    m: &'a Manifest,
    fallbacks: &'a Fallbacks,
    /// Every token met, with the fallback value (model form) it got.
    used: &'a mut Fallbacks,
}

impl Cx<'_> {
    fn rules(&mut self, block: &Rules, at: &str) -> Result<StyleRules, SheetError> {
        // Every field starts at its default (all `None`), so a block names
        // only the properties it sets and the rest stay unset, as in a
        // `stylesheet!` block.
        let mut obj = match serde_json::to_value(StyleRules::default()).expect("StyleRules serializes") {
            Json::Object(o) => o,
            _ => unreachable!("StyleRules serializes as a struct"),
        };
        let mut block = block.clone();
        design_model::v3::def::expand(&mut block);
        for (prop, value) in &block {
            let here = format!("{at}.{prop}");
            let p = self.m.style_property(prop).ok_or_else(|| err(&here, format!("`{prop}` is not a style property")))?;
            if !obj.contains_key(prop) {
                return Err(err(&here, format!("`{prop}` is in the manifest but not in this framework's StyleRules")));
            }
            let v = self.value(value, &p.value, true).map_err(|e| err(&here, e))?;
            obj.insert(prop.clone(), v);
        }
        serde_json::from_value(Json::Object(obj)).map_err(|e| err(at, format!("not a style block: {e}")))
    }

    /// `v` (model form) as the serde form of `shape`. `top` is true for a
    /// property's whole value, where scalars are wrapped (`{"number": 1}`).
    fn value(&mut self, v: &Json, shape: &Shape, top: bool) -> Result<Json, String> {
        match shape {
            Shape::Tokenized { of } => {
                if let Some(name) = single(v, "token") {
                    let name = name.as_str().ok_or("`token` takes a token name")?;
                    let fallback = self.fallback(name, of)?;
                    return Ok(json!({"Token": {"name": name, "fallback": fallback}}));
                }
                Ok(json!({"Literal": self.value(v, of, top)?}))
            }
            Shape::Color => single(v, "color")
                .filter(|c| c.is_string())
                .cloned()
                .ok_or_else(|| format!("expected {{\"color\": …}}, got `{v}`")),
            Shape::Number { integer } => {
                let n = scalar(v, "number", top).and_then(Json::as_f64).ok_or_else(|| format!("expected a number, got `{v}`"))?;
                if *integer {
                    if n.fract() != 0.0 {
                        return Err(format!("{n} is not a whole number"));
                    }
                    // An integer field won't deserialize from `2.0`.
                    return Ok(json!(n as i64));
                }
                Ok(json!(n))
            }
            Shape::Bool => scalar(v, "bool", top).filter(|b| b.is_boolean()).cloned().ok_or_else(|| format!("expected a bool, got `{v}`")),
            Shape::Text => scalar(v, "text", top).filter(|s| s.is_string()).cloned().ok_or_else(|| format!("expected text, got `{v}`")),
            Shape::Unit => match v {
                Json::Null | Json::Bool(true) => Ok(Json::Null),
                _ => Err(format!("expected `true`, got `{v}`")),
            },
            Shape::Option { of } => match v {
                Json::Null => Ok(Json::Null),
                v => self.value(v, of, top),
            },
            Shape::List { of } => {
                let items = v.as_array().ok_or_else(|| format!("expected a list, got `{v}`"))?;
                items
                    .iter()
                    .enumerate()
                    .map(|(i, item)| self.value(item, of, false).map_err(|e| format!("[{i}]: {e}")))
                    .collect::<Result<Vec<_>, _>>()
                    .map(Json::Array)
            }
            Shape::Tuple { items } => self.tuple(v, items),
            Shape::Map { value, .. } => {
                let obj = v.as_object().ok_or_else(|| format!("expected an object, got `{v}`"))?;
                let mut out = Map::new();
                for (k, item) in obj {
                    out.insert(k.clone(), self.value(item, value, false).map_err(|e| format!("{k}: {e}"))?);
                }
                Ok(Json::Object(out))
            }
            Shape::Named { name } => {
                let schema = self.m.types.get(name).ok_or_else(|| format!("the manifest has no type `{name}`"))?;
                self.named(v, name, schema)
            }
        }
    }

    fn named(&mut self, v: &Json, name: &str, schema: &TypeSchema) -> Result<Json, String> {
        match schema {
            TypeSchema::Enum { variants } if variants.iter().all(|x| x.payload == Payload::Unit) => {
                let key = single(v, "choice").and_then(Json::as_str).ok_or_else(|| format!("expected {{\"choice\": …}} of {name}, got `{v}`"))?;
                variants.iter().find(|x| x.name == key).map(|x| json!(x.name)).ok_or_else(|| format!("`{key}` is not a {name}"))
            }
            TypeSchema::Enum { variants } => {
                let obj = v.as_object().filter(|o| o.len() == 1).ok_or_else(|| format!("expected one {name} variant as {{\"<variant>\": …}}, got `{v}`"))?;
                let (key, payload) = obj.iter().next().expect("one entry");
                let variant = variants.iter().find(|x| snake_case(&x.name) == *key).ok_or_else(|| format!("`{key}` is not a {name}"))?;
                // Serde's externally tagged form: a unit variant is its
                // name, the rest `{"Name": payload}`.
                let payload = match &variant.payload {
                    Payload::Unit => return Ok(json!(variant.name)),
                    Payload::Newtype { of } => self.value(payload, of, false),
                    Payload::Tuple { items } => self.tuple(payload, items),
                    Payload::Struct { fields } => self.fields(payload, fields),
                }
                .map_err(|e| format!("{key}: {e}"))?;
                Ok(json!({ variant.name.clone(): payload }))
            }
            TypeSchema::Struct { fields } => self.fields(v, fields),
            TypeSchema::TupleStruct { items } => self.tuple(v, items),
            TypeSchema::Newtype { of } => self.value(v, of, false),
            TypeSchema::Flags { .. } => Err(format!("{name} is a set of flags, which no style property takes")),
        }
    }

    fn fields(&mut self, v: &Json, fields: &[design_manifest::Field]) -> Result<Json, String> {
        let obj = v.as_object().ok_or_else(|| format!("expected an object, got `{v}`"))?;
        if let Some(k) = obj.keys().find(|k| !fields.iter().any(|f| &f.name == *k)) {
            return Err(format!("unknown field `{k}`"));
        }
        let mut out = Map::new();
        for f in fields {
            match obj.get(&f.name) {
                Some(item) => {
                    out.insert(f.name.clone(), self.value(item, &f.shape, false).map_err(|e| format!("{}: {e}", f.name))?);
                }
                None if matches!(f.shape, Shape::Option { .. }) => {
                    out.insert(f.name.clone(), Json::Null);
                }
                None => return Err(format!("missing field `{}`", f.name)),
            }
        }
        Ok(Json::Object(out))
    }

    fn tuple(&mut self, v: &Json, items: &[Shape]) -> Result<Json, String> {
        let arr = v.as_array().filter(|a| a.len() == items.len()).ok_or_else(|| format!("expected a list of {}, got `{v}`", items.len()))?;
        arr.iter()
            .zip(items)
            .enumerate()
            .map(|(i, (item, shape))| self.value(item, shape, false).map_err(|e| format!("[{i}]: {e}")))
            .collect::<Result<Vec<_>, _>>()
            .map(Json::Array)
    }

    /// The fallback a token named `name` standing in for `of` carries, in
    /// serde form, recorded in `used` for the identity.
    fn fallback(&mut self, name: &str, of: &Shape) -> Result<Json, String> {
        let model = match self.fallbacks.get(name) {
            Some(v) if !is_token(v) => v.clone(),
            _ => zero(of),
        };
        let out = self.value(&model, of, true).map_err(|e| format!("the fallback for `{name}`: {e}"))?;
        self.used.insert(name.to_string(), model);
        Ok(out)
    }
}

/// A zero of the kind `of` stands for: what a token with no known value
/// draws as.
fn zero(of: &Shape) -> Json {
    match of {
        Shape::Color => json!({"color": "#00000000"}),
        Shape::Named { name } if name == "Length" => json!({"px": 0}),
        _ => json!({"number": 0}),
    }
}

fn is_token(v: &Json) -> bool {
    single(v, "token").is_some()
}

/// `{"key": x}` → `x`.
fn single<'a>(v: &'a Json, key: &str) -> Option<&'a Json> {
    v.as_object().filter(|o| o.len() == 1).and_then(|o| o.get(key))
}

/// A scalar: wrapped as a whole property value, plain (or wrapped) inside
/// a struct, list or tuple, as the model check reads it.
fn scalar<'a>(v: &'a Json, key: &str, top: bool) -> Option<&'a Json> {
    match single(v, key) {
        Some(x) => Some(x),
        None if !top && !v.is_object() => Some(v),
        None => None,
    }
}

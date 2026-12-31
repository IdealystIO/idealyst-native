//! [`CatalogParts`] — a catalog as plain lists of entries, from any
//! source, written out by the one serializer.
//!
//! The common case is this process's inventory, slice by slice. But the
//! CLI's catalog scanner assembles a catalog from TWO sources — a compiled dependency extractor (its JSON) and entries it
//! read from the workspace's source — and its output has to be
//! indistinguishable from what one compiled extractor linking everything
//! would have printed. Same slices, same order, same props-schema join.
//!
//! So the document is written from a `CatalogParts`, and
//! `catalog_json()` is just [`CatalogParts::registered`] written out.
//! Reading JSON back ([`CatalogParts::from_json`]) goes through the same
//! per-slice readers [`crate::ResolvedCatalog::build_from_json`] uses,
//! and [`CatalogParts::extend`] merges two sources before the write.

use serde_json::Value;

use crate::resolve::{leak_entry_from_json, previews_from_json, slice_vec as read, BuildFromJsonError};
use crate::slice::CatalogSlice;
use crate::{
    AnimationEntry, ComponentEntry, GuideEntry, IconSetEntry, MacroEntry, MethodEntry, PreviewEntry,
    PreviewKind, PrimitiveEntry, PropFieldSpec, PropsSchemaEntry, RecipeEntry, ScopeEntry, SdkEntry, StateEntry,
    StyleTokenEntry, StylesheetEntry, ToolEntry, TypeEntry, TypeShape, UtilityEntry, ValueEntry,
    ComponentStylesEntry, StylePropertyEntry,
};

/// Every catalog slice as a list of `&'static` entries. See the module
/// docs.
#[derive(Debug, Default, Clone)]
pub struct CatalogParts {
    pub components: Vec<&'static ComponentEntry>,
    /// The props schemas component params join against when written
    /// (each param whose type names one gets that schema's fields
    /// inlined). Not a slice of the document itself.
    pub props_schemas: Vec<&'static PropsSchemaEntry>,
    pub primitives: Vec<&'static PrimitiveEntry>,
    pub utilities: Vec<&'static UtilityEntry>,
    pub macros: Vec<&'static MacroEntry>,
    pub states: Vec<&'static StateEntry>,
    pub style_tokens: Vec<&'static StyleTokenEntry>,
    pub stylesheets: Vec<&'static StylesheetEntry>,
    pub component_styles: Vec<&'static ComponentStylesEntry>,
    pub style_properties: Vec<&'static StylePropertyEntry>,
    pub guides: Vec<&'static GuideEntry>,
    pub methods: Vec<&'static MethodEntry>,
    pub animations: Vec<&'static AnimationEntry>,
    pub types: Vec<&'static TypeEntry>,
    pub values: Vec<&'static ValueEntry>,
    pub tools: Vec<&'static ToolEntry>,
    pub recipes: Vec<&'static RecipeEntry>,
    pub scopes: Vec<&'static ScopeEntry>,
    pub sdks: Vec<&'static SdkEntry>,
    pub icon_sets: Vec<&'static IconSetEntry>,
    /// Docs-preview symbols (a `previews` build only). Not a slice of the
    /// document: each is written as its component's or recipe's
    /// `"preview"` key, and read back from there.
    pub previews: Vec<&'static PreviewEntry>,
    /// Components' preview controls (a `previews` build only), written as
    /// each component's `"controls"` key and read back from there.
    pub controls: Vec<ControlsDoc>,
    /// Lowered `#[component(declarative)]` definitions (see
    /// [`crate::declarative`]).
    pub declarative: Vec<&'static crate::DeclarativeEntry>,
    /// Every component's declarative verdict.
    pub declarative_verdicts: Vec<&'static crate::DeclarativeVerdict>,
    /// `#[derive(PropControl)]` enums' keys.
    pub choice_types: Vec<&'static crate::ChoiceTypeEntry>,
    /// Lowered `component_styles!`/`stylesheet!` sheets.
    pub declarative_sheets: Vec<&'static crate::DeclarativeSheetEntry>,
    /// Every `#[declarative_fn]`.
    pub declarative_fns: Vec<&'static crate::DeclarativeFnEntry>,
    /// What components' handlers call.
    pub declarative_calls: Vec<&'static crate::DeclarativeCallsEntry>,
    /// Every `#[theme]` fn.
    pub themes: Vec<&'static crate::ThemeEntry>,
}

/// One component's preview controls ([`crate::PreviewControlsEntry`]), as
/// the JSON array the document carries.
#[derive(Debug, Clone, PartialEq)]
pub struct ControlsDoc {
    pub module_path: String,
    pub name: String,
    pub fields: Value,
}

impl ControlsDoc {
    /// Every registered component's controls, each read off its props type.
    /// A registration whose text isn't JSON is left out.
    pub fn registered() -> Vec<ControlsDoc> {
        crate::preview_controls()
            .filter_map(|e| {
                let fields = serde_json::from_str((e.controls)().as_str()).ok()?;
                Some(ControlsDoc { module_path: e.module_path.to_string(), name: e.name.to_string(), fields })
            })
            .collect()
    }

    /// The controls carried by a catalog document's components.
    pub fn from_json(value: &Value) -> Vec<ControlsDoc> {
        value["components"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|c| {
                let fields = c.get("controls")?.clone();
                Some(ControlsDoc {
                    module_path: c["module_path"].as_str().unwrap_or("").to_string(),
                    name: c["name"].as_str()?.to_string(),
                    fields,
                })
            })
            .collect()
    }
}

impl CatalogParts {
    /// Everything registered in this process's inventory — the catalog a
    /// compiled extractor prints.
    pub fn registered() -> Self {
        Self {
            components: ComponentEntry::registered(),
            props_schemas: crate::schemas().collect(),
            primitives: PrimitiveEntry::registered(),
            utilities: UtilityEntry::registered(),
            macros: MacroEntry::registered(),
            states: StateEntry::registered(),
            style_tokens: StyleTokenEntry::registered(),
            stylesheets: StylesheetEntry::registered(),
            component_styles: ComponentStylesEntry::registered(),
            style_properties: StylePropertyEntry::registered(),
            guides: GuideEntry::registered(),
            methods: MethodEntry::registered(),
            animations: AnimationEntry::registered(),
            types: TypeEntry::registered(),
            values: ValueEntry::registered(),
            tools: ToolEntry::registered(),
            recipes: RecipeEntry::registered(),
            scopes: ScopeEntry::registered(),
            sdks: SdkEntry::registered(),
            icon_sets: IconSetEntry::registered(),
            previews: crate::previews().collect(),
            controls: ControlsDoc::registered(),
            declarative: crate::declarative_entries().collect(),
            declarative_verdicts: crate::declarative_verdicts().collect(),
            choice_types: crate::choice_types().collect(),
            declarative_sheets: crate::declarative_sheets().collect(),
            declarative_fns: crate::declarative_fns().collect(),
            declarative_calls: crate::declarative_calls().collect(),
            themes: crate::themes().collect(),
        }
    }

    /// Read a catalog document (the shape [`Self::to_json`] writes) back
    /// into entries, leaking its strings to `&'static` exactly as
    /// [`crate::ResolvedCatalog::build_from_json`] does. A malformed
    /// component fails the read; a malformed entry of any other slice is
    /// dropped (the same leniency that reader has).
    ///
    /// The document carries no props-schema slice — a schema only
    /// appears inlined into the component params that name it — so the
    /// schemas are rebuilt from two places:
    ///
    /// 1. the `types` slice: `#[derive(IdealystSchema)]` on a named struct
    ///    registers a `TypeEntry` with the very same field list beside its
    ///    `PropsSchemaEntry`, module path included — which the join
    ///    ([`crate::nearest_by_module`]) needs to tell same-named structs
    ///    apart. A struct type with NO fields is skipped, because a unit
    ///    or tuple struct registers that same shape without any schema;
    /// 2. for a name (1) does not have, a param's inlined `"schema"` —
    ///    which is how an empty named props struct (`struct Foo {}`,
    ///    joined as `"schema": []`) comes back.
    pub fn from_json(value: &Value) -> Result<Self, BuildFromJsonError> {
        let components = value["components"]
            .as_array()
            .ok_or(BuildFromJsonError::MissingComponents)?
            .iter()
            .map(leak_entry_from_json)
            .collect::<Result<Vec<_>, _>>()?;
        let types: Vec<&'static TypeEntry> = read::<TypeEntry>(value);
        let mut props_schemas: Vec<&'static PropsSchemaEntry> = Vec::new();
        for t in &types {
            if let TypeShape::Struct { fields } = &t.shape {
                if !fields.is_empty() {
                    props_schemas.push(Box::leak(Box::new(PropsSchemaEntry {
                        short_name: t.short_name,
                        module_path: t.module_path,
                        fields,
                    })));
                }
            }
        }
        for (entry, json) in components.iter().zip(value["components"].as_array().into_iter().flatten()) {
            for (param, param_json) in entry.params.iter().zip(json["params"].as_array().into_iter().flatten()) {
                let Some(fields) = param_json["schema"].as_array() else { continue };
                if props_schemas.iter().any(|s| s.short_name == param.type_short_name) {
                    continue;
                }
                // Only an empty named struct gets here; its module path is
                // not in the document, so it joins wherever its name is
                // the only one.
                props_schemas.push(Box::leak(Box::new(PropsSchemaEntry {
                    short_name: param.type_short_name,
                    module_path: "",
                    fields: leak_fields(fields),
                })));
            }
        }
        let previews = previews_from_json(value);
        Ok(Self {
            previews,
            controls: ControlsDoc::from_json(value),
            components,
            props_schemas,
            primitives: read(value),
            utilities: read(value),
            macros: read(value),
            states: read(value),
            style_tokens: read(value),
            stylesheets: read(value),
            component_styles: read(value),
            style_properties: read(value),
            guides: read(value),
            methods: read(value),
            animations: read(value),
            types,
            values: read(value),
            tools: read(value),
            recipes: read(value),
            scopes: read(value),
            sdks: read(value),
            icon_sets: read(value),
            declarative: read(value),
            declarative_verdicts: read(value),
            choice_types: read(value),
            declarative_sheets: read(value),
            declarative_fns: read(value),
            declarative_calls: read(value),
            themes: read(value),
        })
    }

    /// Append every entry of `other`. No de-duplication: the two sources
    /// are expected to be disjoint (the scanner's are — the dependency
    /// extractor links no workspace member, the scan reads only them).
    pub fn extend(&mut self, other: CatalogParts) {
        let CatalogParts {
            components,
            props_schemas,
            primitives,
            utilities,
            macros,
            states,
            style_tokens,
            stylesheets,
            component_styles,
            style_properties,
            guides,
            methods,
            animations,
            types,
            values,
            tools,
            recipes,
            scopes,
            sdks,
            icon_sets,
            previews,
            controls,
            declarative,
            declarative_verdicts,
            choice_types,
            declarative_sheets,
            declarative_fns,
            declarative_calls,
            themes,
        } = other;
        self.components.extend(components);
        self.props_schemas.extend(props_schemas);
        self.primitives.extend(primitives);
        self.utilities.extend(utilities);
        self.macros.extend(macros);
        self.states.extend(states);
        self.style_tokens.extend(style_tokens);
        self.stylesheets.extend(stylesheets);
        self.component_styles.extend(component_styles);
        self.style_properties.extend(style_properties);
        self.guides.extend(guides);
        self.methods.extend(methods);
        self.animations.extend(animations);
        self.types.extend(types);
        self.values.extend(values);
        self.tools.extend(tools);
        self.recipes.extend(recipes);
        self.scopes.extend(scopes);
        self.sdks.extend(sdks);
        self.icon_sets.extend(icon_sets);
        self.previews.extend(previews);
        self.controls.extend(controls);
        self.declarative.extend(declarative);
        self.declarative_verdicts.extend(declarative_verdicts);
        self.choice_types.extend(choice_types);
        self.declarative_sheets.extend(declarative_sheets);
        self.declarative_fns.extend(declarative_fns);
        self.declarative_calls.extend(declarative_calls);
        self.themes.extend(themes);
    }

    /// [`extend`](Self::extend), but `other` wins: an entry of `self`
    /// with the same identity as one of `other`'s — a component's
    /// `(module_path, name)`, a scope's slug, … — is dropped first.
    ///
    /// The scanner's merge: a member read from source can also be
    /// compiled into the dependency extractor (as a dependency of a member
    /// the scan had to refuse, which the extractor then links), and its
    /// registrations must not appear twice. Both copies come from the same
    /// source at the same moment, so either would do; the scan's is
    /// complete, where the linker may have dropped some of the compiled
    /// ones.
    pub fn extend_replacing(&mut self, other: CatalogParts) {
        fn drop_same<T: ?Sized, K: PartialEq>(mine: &mut Vec<&'static T>, theirs: &[&'static T], key: impl Fn(&T) -> K) {
            let keys: Vec<K> = theirs.iter().map(|e| key(e)).collect();
            mine.retain(|e| !keys.contains(&key(e)));
        }
        drop_same(&mut self.components, &other.components, |e| (e.module_path, e.name));
        drop_same(&mut self.props_schemas, &other.props_schemas, |e| (e.module_path, e.short_name));
        drop_same(&mut self.methods, &other.methods, |e| (e.parent_module_path, e.parent_name, e.name));
        drop_same(&mut self.animations, &other.animations, |e| (e.parent_module_path, e.parent_name, e.binding, e.line));
        drop_same(&mut self.types, &other.types, |e| (e.module_path, e.short_name));
        drop_same(&mut self.values, &other.values, |e| (e.module_path, e.short_name, e.value_of));
        drop_same(&mut self.tools, &other.tools, |e| (e.module_path, e.name));
        drop_same(&mut self.stylesheets, &other.stylesheets, |e| (e.module_path, e.name));
        drop_same(&mut self.component_styles, &other.component_styles, |e| (e.module_path, e.name));
        drop_same(&mut self.style_properties, &other.style_properties, |e| e.name);
        drop_same(&mut self.recipes, &other.recipes, |e| (e.module_path, e.name));
        drop_same(&mut self.scopes, &other.scopes, |e| e.slug);
        drop_same(&mut self.previews, &other.previews, |e| (e.kind, e.module_path, e.name));
        drop_same(&mut self.declarative, &other.declarative, |e| (e.module_path, e.name));
        drop_same(&mut self.declarative_verdicts, &other.declarative_verdicts, |e| (e.module_path, e.name));
        drop_same(&mut self.choice_types, &other.choice_types, |e| (e.module_path, e.name));
        drop_same(&mut self.declarative_sheets, &other.declarative_sheets, |e| (e.module_path, e.name));
        drop_same(&mut self.declarative_fns, &other.declarative_fns, |e| (e.module_path, e.name));
        drop_same(&mut self.declarative_calls, &other.declarative_calls, |e| (e.module_path, e.name));
        drop_same(&mut self.themes, &other.themes, |e| (e.module_path, e.name));
        self.controls.retain(|c| !other.controls.iter().any(|o| o.module_path == c.module_path && o.name == c.name));
        self.extend(other);
    }

    /// `entry`'s props, in declaration order: its props struct's fields (a
    /// written one, or the one `#[component]` makes of inline props, which
    /// keeps their docs), else its parameters.
    pub fn props_of(&self, entry: &ComponentEntry) -> Vec<PropFieldSpec> {
        let schema = |name: &str| {
            crate::nearest_by_module(self.props_schemas.iter().copied().filter(|s| s.short_name == name), |s| s.module_path, entry.module_path)
        };
        let written = match entry.params {
            [one] => schema(one.type_short_name),
            _ => None,
        };
        let own = || schema(&format!("{}Props", entry.name)).filter(|s| s.module_path == entry.module_path);
        match written.or_else(own) {
            Some(s) => s
                .fields
                .iter()
                .map(|f| PropFieldSpec { name: f.name, type_str: f.type_str, doc: f.doc, constraint: f.constraint })
                .collect(),
            None => entry
                .params
                .iter()
                .map(|p| PropFieldSpec { name: p.name, type_str: p.type_str, doc: "", constraint: "" })
                .collect(),
        }
    }

    /// The catalog document (schema version 2): every slice, each in its
    /// stable order, component params joined against
    /// [`props_schemas`](Self::props_schemas) — of the schemas with the
    /// param type's short name, the one nearest the component
    /// ([`crate::nearest_by_module`]), as `catalog_json()` picks.
    pub fn to_json(&self) -> Value {
        let mut components = self.components.clone();
        ComponentEntry::sort(&mut components);
        let components: Vec<Value> = components
            .iter()
            .map(|c| {
                let mut out = c.to_json_with(&|short_name| {
                    crate::nearest_by_module(
                        self.props_schemas.iter().copied().filter(|s| s.short_name == short_name),
                        |s| s.module_path,
                        c.module_path,
                    )
                });
                self.join_preview(&mut out, PreviewKind::Component, c.module_path, c.name);
                if let Some(controls) =
                    self.controls.iter().find(|d| d.module_path == c.module_path && d.name == c.name)
                {
                    out["controls"] = controls.fields.clone();
                }
                out
            })
            .collect();
        let mut recipes = write(&self.recipes);
        for (r, out) in sorted(&self.recipes).iter().zip(recipes.as_array_mut().into_iter().flatten()) {
            self.join_preview(out, PreviewKind::Recipe, r.module_path, r.name);
        }
        serde_json::json!({
            "catalog_version": 2,
            "components": components,
            "primitives": write(&self.primitives),
            "utilities": write(&self.utilities),
            "macros": write(&self.macros),
            "states": write(&self.states),
            "style_tokens": write(&self.style_tokens),
            "stylesheets": write(&self.stylesheets),
            "component_styles": write(&self.component_styles),
            "style_properties": write(&self.style_properties),
            "guides": write(&self.guides),
            "methods": write(&self.methods),
            "animations": write(&self.animations),
            "types": write(&self.types),
            "values": write(&self.values),
            "tools": write(&self.tools),
            "recipes": recipes,
            "scopes": write(&self.scopes),
            "sdks": write(&self.sdks),
            "icon_sets": write(&self.icon_sets),
            "declarative": write(&self.declarative),
            "declarative_verdicts": write(&self.declarative_verdicts),
            "choice_types": write(&self.choice_types),
            "declarative_sheets": write(&self.declarative_sheets),
            "declarative_fns": write(&self.declarative_fns),
            "declarative_calls": write(&self.declarative_calls),
            "themes": write(&self.themes),
        })
    }
}

/// A param's inlined `"schema"` array, leaked — the inverse of what
/// [`ComponentEntry::to_json_with`] writes for it.
fn leak_fields(fields: &[Value]) -> &'static [PropFieldSpec] {
    let leak = |v: &Value| -> &'static str { Box::leak(v.as_str().unwrap_or_default().to_owned().into_boxed_str()) };
    let fields: Vec<PropFieldSpec> = fields
        .iter()
        .map(|f| PropFieldSpec {
            name: leak(&f["name"]),
            type_str: leak(&f["type"]),
            doc: leak(&f["doc"]),
            constraint: leak(&f["constraint"]),
        })
        .collect();
    Box::leak(fields.into_boxed_slice())
}

/// One slice of the document, sorted and serialized.
fn write<S: CatalogSlice>(entries: &[&'static S]) -> Value {
    Value::Array(sorted(entries).iter().map(|e| e.to_json()).collect())
}

/// `entries` in the slice's document order.
fn sorted<S: CatalogSlice>(entries: &[&'static S]) -> Vec<&'static S> {
    let mut sorted = entries.to_vec();
    S::sort(&mut sorted);
    sorted
}

impl CatalogParts {
    /// Write the preview registered for `(kind, module_path, name)`, if
    /// any, as `out`'s `"preview"` key. Absent otherwise, so a catalog from
    /// a build without previews is unchanged.
    fn join_preview(&self, out: &mut Value, kind: PreviewKind, module_path: &str, name: &str) {
        if let Some(p) =
            self.previews.iter().find(|p| p.kind == kind && p.module_path == module_path && p.name == name)
        {
            out["preview"] = p.symbol.into();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{EdgeRef, ParamSpec};

    static FIELDS: [PropFieldSpec; 1] = [PropFieldSpec { name: "label", type_str: "String", doc: "The label.", constraint: "" }];

    static EMPTY_PARAMS: [ParamSpec; 1] = [ParamSpec { name: "_props", type_str: "SeparatorProps", type_short_name: "SeparatorProps" }];
    static SEPARATOR: ComponentEntry = ComponentEntry {
        name: "Separator",
        module_path: "lib::menu",
        file: "src/menu.rs",
        line: 3,
        docs: "A divider.",
        composes: &[],
        params: &EMPTY_PARAMS,
    };
    static EMPTY_SCHEMA: PropsSchemaEntry = PropsSchemaEntry { short_name: "SeparatorProps", module_path: "lib::menu", fields: &[] };

    static BADGE_PARAMS: [ParamSpec; 1] = [ParamSpec { name: "props", type_str: "& BadgeProps", type_short_name: "BadgeProps" }];
    static BADGE_EDGES: [EdgeRef; 1] = [EdgeRef { name: "text", line: 9 }];
    static BADGE: ComponentEntry = ComponentEntry {
        name: "Badge",
        module_path: "app::badge",
        file: "/w/app/src/badge.rs",
        line: 7,
        docs: "",
        composes: &BADGE_EDGES,
        params: &BADGE_PARAMS,
    };
    static BADGE_TYPE: TypeEntry = TypeEntry {
        short_name: "BadgeProps",
        module_path: "ui::badge",
        docs: "",
        shape: TypeShape::Struct { fields: &FIELDS },
    };

    static BADGE_RECIPE: RecipeEntry = RecipeEntry {
        name: "badge_basic",
        target: "Badge",
        module_path: "app::badge",
        file: "/w/app/src/badge.rs",
        line: 20,
        docs: "",
        source: "fn badge_basic() {}",
        uses: &["Badge"],
    };
    static BADGE_PREVIEW: PreviewEntry = PreviewEntry {
        kind: PreviewKind::Component,
        module_path: "app::badge",
        name: "Badge",
        symbol: "__idealyst_preview__app__Badge__7_8",
    };
    static RECIPE_PREVIEW: PreviewEntry = PreviewEntry {
        kind: PreviewKind::Recipe,
        module_path: "app::badge",
        name: "badge_basic",
        symbol: "__idealyst_recipe__app__badge_basic__20_4",
    };

    /// A preview is its own registration, written as its entry's
    /// `"preview"` key (the shape `idealyst docs`' codegen reads) and read
    /// back from there, by both `from_json` and `build_from_json`. The
    /// entry structs carry no preview field: macro output builds them by
    /// literal, so one there would tie every macro version to one catalog
    /// version.
    #[test]
    fn previews_join_their_entries_in_the_document_and_round_trip() {
        let parts = CatalogParts {
            components: vec![&BADGE, &SEPARATOR],
            recipes: vec![&BADGE_RECIPE],
            previews: vec![&BADGE_PREVIEW, &RECIPE_PREVIEW],
            ..Default::default()
        };
        let doc = parts.to_json();
        let component = |doc: &Value, name: &str| {
            doc["components"].as_array().unwrap().iter().find(|c| c["name"] == name).unwrap().clone()
        };
        assert_eq!(component(&doc, "Badge")["preview"], BADGE_PREVIEW.symbol);
        assert!(component(&doc, "Separator").get("preview").is_none(), "no preview, no key");
        assert_eq!(doc["recipes"][0]["preview"], RECIPE_PREVIEW.symbol);
        assert!(doc.get("previews").is_none(), "previews are not a slice of their own");

        assert_eq!(CatalogParts::from_json(&doc).unwrap().to_json(), doc);

        let cat = crate::ResolvedCatalog::build_from_json(&doc.to_string()).unwrap();
        let badge = cat.entries().iter().find(|e| e.name == "Badge").unwrap();
        assert_eq!(cat.component_preview(badge), Some(BADGE_PREVIEW.symbol));
        let separator = cat.entries().iter().find(|e| e.name == "Separator").unwrap();
        assert_eq!(cat.component_preview(separator), None);
        let recipe = cat.recipes_for("Badge")[0];
        assert_eq!(cat.recipe_preview(recipe), Some(RECIPE_PREVIEW.symbol));
    }

    /// A `stylesheet!` is listed under `"stylesheets"` with its vocabulary,
    /// axes, overrides, states and properties, reads back unchanged, and a
    /// second source's copy of the same sheet replaces the first.
    #[test]
    fn stylesheets_are_written_and_read_back() {
        use crate::{StyleAxisSpec, StyleOverrideSpec, StylesheetEntry};
        static AXES: [StyleAxisSpec; 1] =
            [StyleAxisSpec { name: "size", type_name: "CardSize", values: &["small", "large"], default: "small" }];
        static OVERRIDES: [StyleOverrideSpec; 1] = [StyleOverrideSpec { name: "padding", type_str: "f32" }];
        static CARD: StylesheetEntry = StylesheetEntry {
            name: "Card",
            module_path: "app::styles",
            file: "src/styles.rs",
            line: 4,
            docs: "A card.",
            vocabulary: "IdeaThemeRef",
            axes: &AXES,
            overrides: &OVERRIDES,
            states: &["hovered"],
            properties: &["background", "padding_top"],
        };
        let parts = CatalogParts { stylesheets: vec![&CARD], ..Default::default() };
        let doc = parts.to_json();
        assert_eq!(
            doc["stylesheets"],
            serde_json::json!([{
                "name": "Card", "module_path": "app::styles", "file": "src/styles.rs", "line": 4,
                "docs": "A card.", "vocabulary": "IdeaThemeRef",
                "axes": [{ "name": "size", "type": "CardSize", "values": ["small", "large"], "default": "small" }],
                "overrides": [{ "name": "padding", "type": "f32" }],
                "states": ["hovered"], "properties": ["background", "padding_top"],
            }])
        );
        assert_eq!(CatalogParts::from_json(&doc).unwrap().to_json(), doc);
        let cat = crate::ResolvedCatalog::build_from_json(&doc.to_string()).unwrap();
        assert_eq!(cat.stylesheets().len(), 1);
        assert_eq!(cat.stylesheets()[0].axes[0].values, ["small", "large"]);

        let mut older = CatalogParts { stylesheets: vec![&CARD], ..Default::default() };
        older.extend_replacing(CatalogParts { stylesheets: vec![&CARD], ..Default::default() });
        assert_eq!(older.stylesheets.len(), 1, "the same sheet from two sources is listed once");
    }

    /// A `component_styles!` is listed under `"component_styles"` and the
    /// property kinds under `"style_properties"`, both read back unchanged,
    /// and a component finds its slots through its props struct's `styles`
    /// field (or an inline `styles` param).
    #[test]
    fn component_styles_are_written_read_back_and_joined_to_their_component() {
        use crate::{ComponentStylesEntry, PropFieldSpec, StyleAxisSpec, StylePropertyEntry, StyleSlotSpec};
        static AXES: [StyleAxisSpec; 1] =
            [StyleAxisSpec { name: "size", type_name: "ChipSize", values: &["sm", "lg"], default: "sm" }];
        static SLOTS: [StyleSlotSpec; 1] = [StyleSlotSpec {
            name: "root",
            docs: "The pill.",
            axes: &["size"],
            states: &["pressed"],
            properties: &["background", "padding_top"],
        }];
        static CHIP_STYLES: ComponentStylesEntry = ComponentStylesEntry {
            name: "Chip",
            module_path: "app::chip",
            file: "src/chip.rs",
            line: 3,
            docs: "",
            vocabulary: "IdeaThemeRef",
            styles: "ChipStyles",
            slot_styles: "ChipSlotStyles",
            axes: &AXES,
            slots: &SLOTS,
        };
        static BACKGROUND: StylePropertyEntry = StylePropertyEntry { name: "background", value_type: "Color" };
        static CHIP_FIELDS: [PropFieldSpec; 1] =
            [PropFieldSpec { name: "styles", type_str: "crate :: chip :: ChipSlotStyles", doc: "", constraint: "" }];
        static CHIP_PROPS: TypeEntry = TypeEntry {
            short_name: "ChipProps",
            module_path: "app::chip",
            docs: "",
            shape: TypeShape::Struct { fields: &CHIP_FIELDS },
        };
        static CHIP_PARAMS: [ParamSpec; 1] = [ParamSpec { name: "props", type_str: "& ChipProps", type_short_name: "ChipProps" }];
        static CHIP_SCHEMA: PropsSchemaEntry = PropsSchemaEntry { short_name: "ChipProps", module_path: "app::chip", fields: &CHIP_FIELDS };
        static CHIP: ComponentEntry = ComponentEntry {
            name: "Chip",
            module_path: "app::chip",
            file: "src/chip.rs",
            line: 20,
            docs: "",
            composes: &[],
            params: &CHIP_PARAMS,
        };
        static INLINE_PARAMS: [ParamSpec; 1] =
            [ParamSpec { name: "styles", type_str: "ChipSlotStyles", type_short_name: "ChipSlotStyles" }];
        static INLINE: ComponentEntry = ComponentEntry {
            name: "MiniChip",
            module_path: "app::chip",
            file: "src/chip.rs",
            line: 40,
            docs: "",
            composes: &[],
            params: &INLINE_PARAMS,
        };
        let parts = CatalogParts {
            components: vec![&CHIP, &INLINE, &BADGE],
            types: vec![&CHIP_PROPS],
            props_schemas: vec![&CHIP_SCHEMA],
            component_styles: vec![&CHIP_STYLES],
            style_properties: vec![&BACKGROUND],
            ..Default::default()
        };
        let doc = parts.to_json();
        assert_eq!(doc["component_styles"][0]["slots"][0]["properties"], serde_json::json!(["background", "padding_top"]));
        assert_eq!(doc["style_properties"], serde_json::json!([{ "name": "background", "value_type": "Color" }]));
        assert_eq!(CatalogParts::from_json(&doc).unwrap().to_json(), doc);

        let cat = crate::ResolvedCatalog::build_from_json(&doc.to_string()).unwrap();
        let find = |name: &str| *cat.entries().iter().find(|e| e.name == name).unwrap();
        assert_eq!(cat.component_styles_of(find("Chip")).map(|s| s.styles), Some("ChipStyles"));
        assert_eq!(cat.component_styles_of(find("MiniChip")).map(|s| s.styles), Some("ChipStyles"));
        assert!(cat.component_styles_of(find("Badge")).is_none(), "no styles prop, no slots");
        assert_eq!(cat.style_properties()[0].value_type, "Color");
    }

    /// A `previews` build's controls ride on their component as
    /// `"controls"`, read back unchanged, resolved by component, and a
    /// second source's copy replaces the first.
    #[test]
    fn controls_are_written_on_their_component_and_read_back() {
        let fields = serde_json::json!([{
            "name": "label", "type": "Reactive<String>", "control": {"kind": "text"},
            "initial": {"kind": "text", "of": "New"}, "default": {"kind": "text", "of": ""}, "children": false
        }]);
        let doc_for = |fields: &Value| ControlsDoc { module_path: "app::badge".into(), name: "Badge".into(), fields: fields.clone() };
        let parts = CatalogParts {
            components: vec![&BADGE, &SEPARATOR],
            controls: vec![doc_for(&fields)],
            ..Default::default()
        };
        let doc = parts.to_json();
        let component = |name: &str| doc["components"].as_array().unwrap().iter().find(|c| c["name"] == name).unwrap().clone();
        assert_eq!(component("Badge")["controls"], fields);
        assert!(component("Separator").get("controls").is_none(), "no controls, no key");
        assert_eq!(CatalogParts::from_json(&doc).unwrap().to_json(), doc);

        let cat = crate::ResolvedCatalog::build_from_json(&doc.to_string()).unwrap();
        let badge = cat.entries().iter().find(|e| e.name == "Badge").unwrap();
        assert_eq!(cat.component_controls(badge), Some(&fields));
        let separator = cat.entries().iter().find(|e| e.name == "Separator").unwrap();
        assert_eq!(cat.component_controls(separator), None);

        let mut older = CatalogParts { controls: vec![doc_for(&serde_json::json!([]))], ..Default::default() };
        older.extend_replacing(CatalogParts { controls: vec![doc_for(&fields)], ..Default::default() });
        assert_eq!(older.controls, vec![doc_for(&fields)], "the newer source's controls, once");
    }

    /// A document from a build without previews is byte-for-byte what it
    /// was before previews existed: no `"preview"` key anywhere.
    #[test]
    fn a_catalog_without_previews_writes_no_preview_key() {
        let parts = CatalogParts { components: vec![&BADGE], recipes: vec![&BADGE_RECIPE], ..Default::default() };
        let doc = parts.to_json();
        assert!(doc["components"][0].get("preview").is_none());
        assert!(doc["recipes"][0].get("preview").is_none());
    }

    /// Regression: a named props struct with NO fields
    /// (`struct SeparatorProps {}`, idea-ui's `MenuSeparatorProps`) joins
    /// as `"schema": []`, but its `TypeEntry` is indistinguishable from a
    /// unit struct's, so rebuilding schemas from `types` alone dropped the
    /// `[]` and the re-written document differed from the original.
    #[test]
    fn regression_empty_named_props_schema_survives_a_json_round_trip() {
        let parts = CatalogParts { components: vec![&SEPARATOR], props_schemas: vec![&EMPTY_SCHEMA], ..Default::default() };
        let original = parts.to_json();
        assert_eq!(original["components"][0]["params"][0]["schema"], serde_json::json!([]));
        let back = CatalogParts::from_json(&original).unwrap().to_json();
        assert_eq!(back, original);
    }

    /// The scanner's merge: a component from one source naming a props
    /// struct whose schema only the OTHER source's document carries (as a
    /// `types` entry, since documents have no schema slice) still gets the
    /// fields inlined — the join a single compiled extractor would make.
    #[test]
    fn a_merged_component_joins_a_schema_from_the_other_source() {
        let deps = CatalogParts { types: vec![&BADGE_TYPE], ..Default::default() }.to_json();
        let mut merged = CatalogParts::from_json(&deps).unwrap();
        merged.extend(CatalogParts { components: vec![&BADGE], ..Default::default() });
        let doc = merged.to_json();
        assert_eq!(doc["components"][0]["params"][0]["schema"][0]["name"], "label");
        assert_eq!(doc["types"][0]["short_name"], "BadgeProps");
    }

    /// Entries from two sources come out in the document's stable order,
    /// not in source order.
    #[test]
    fn a_merge_writes_every_slice_in_its_stable_order() {
        let mut parts = CatalogParts { components: vec![&BADGE], ..Default::default() };
        parts.extend(CatalogParts { components: vec![&SEPARATOR], props_schemas: vec![&EMPTY_SCHEMA], ..Default::default() });
        let doc = parts.to_json();
        let names: Vec<&str> = doc["components"].as_array().unwrap().iter().map(|c| c["name"].as_str().unwrap()).collect();
        // (module_path, name): `app::badge` < `lib::menu`.
        assert_eq!(names, ["Badge", "Separator"]);
    }

    /// The scan's copy of an entry replaces the extractor's; everything
    /// else of both is kept — including an extractor entry whose
    /// `module_path` merely names a scanned crate (the framework's "Core"
    /// scope is registered by the catalog crate under `idealyst`).
    #[test]
    fn extend_replacing_drops_only_true_duplicates() {
        static CORE: ScopeEntry = ScopeEntry { slug: "core", title: "Core", docs: "", module_path: "app", order: 0 };
        static BADGE_AGAIN: ComponentEntry = ComponentEntry {
            name: "Badge",
            module_path: "app::badge",
            file: "/w/app/src/badge.rs",
            line: 8,
            docs: "fresh",
            composes: &[],
            params: &[],
        };
        let mut compiled = CatalogParts { components: vec![&BADGE, &SEPARATOR], scopes: vec![&CORE], ..Default::default() };
        compiled.extend_replacing(CatalogParts { components: vec![&BADGE_AGAIN], ..Default::default() });
        let docs: Vec<(&str, &str)> = compiled.components.iter().map(|c| (c.name, c.docs)).collect();
        assert_eq!(docs, [("Separator", "A divider."), ("Badge", "fresh")]);
        assert_eq!(compiled.scopes.len(), 1);
    }

    /// Regression: two props structs sharing a short name (CrewForge's
    /// `BlockerRowProps`, in `ui-shared` and in `screens-accounting`)
    /// joined each component to whichever registered first — link order —
    /// so one of them was documented with the other's fields. The join
    /// takes the one nearest the component, whatever the order.
    #[test]
    fn regression_a_param_joins_the_props_struct_nearest_its_component() {
        static SHARED_FIELDS: [PropFieldSpec; 1] = [PropFieldSpec { name: "blocker", type_str: "Blocker", doc: "", constraint: "" }];
        static LOCAL_FIELDS: [PropFieldSpec; 1] = [PropFieldSpec { name: "chip", type_str: "String", doc: "", constraint: "" }];
        static SHARED: PropsSchemaEntry = PropsSchemaEntry { short_name: "RowProps", module_path: "ui_shared::wizard", fields: &SHARED_FIELDS };
        static LOCAL: PropsSchemaEntry = PropsSchemaEntry { short_name: "RowProps", module_path: "accounting::lifecycle", fields: &LOCAL_FIELDS };
        static PARAMS: [crate::ParamSpec; 1] = [crate::ParamSpec { name: "props", type_str: "& RowProps", type_short_name: "RowProps" }];
        static ROW: ComponentEntry = ComponentEntry {
            name: "Row",
            module_path: "accounting::lifecycle",
            file: "",
            line: 1,
            docs: "",
            composes: &[],
            params: &PARAMS,
        };
        for schemas in [vec![&SHARED, &LOCAL], vec![&LOCAL, &SHARED]] {
            let doc = CatalogParts { components: vec![&ROW], props_schemas: schemas, ..Default::default() }.to_json();
            assert_eq!(doc["components"][0]["params"][0]["schema"][0]["name"], "chip");
        }
    }

    /// Nearest means most shared leading segments; a tie goes to the
    /// first path in order, so the pick never depends on link order.
    #[test]
    fn nearest_by_module_prefers_shared_segments_then_the_first_path() {
        let near = |cands: &[&'static str], at: &str| crate::nearest_by_module(cands.iter().copied(), |m| m, at);
        assert_eq!(near(&["a::x", "b::y", "a::y::z"], "a::y::k"), Some("a::y::z"));
        assert_eq!(near(&["c::q", "c::p"], "a::b"), Some("c::p"));
        assert_eq!(near(&["c::p", "c::q"], "a::b"), Some("c::p"));
        assert_eq!(near(&[], "a"), None);
    }
}

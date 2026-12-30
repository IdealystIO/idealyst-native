//! The sheet lowering (docs/specs/3868-design-primitives.md WP-J): T-3's
//! sheet refusals, T-14's and T-15's lowering halves, and the value forms.

use quote::quote;
use serde_json::{json, Value as Json};

use super::shapes::Shapes;
use super::{attach, check, lower_sheets, token_name, SheetLowering};
use crate::ReasonKind;

fn sheets(input: proc_macro2::TokenStream) -> Json {
    match lower_sheets(input.clone()) {
        SheetLowering::Sheets(l) => {
            assert!(check(input).is_ok(), "the cheap check agrees");
            l.to_json()
        }
        SheetLowering::Refused(r) => {
            panic!("expected the sheets to lower, got {:?}", r.iter().map(|r| (&r.at, &r.message)).collect::<Vec<_>>())
        }
    }
}

fn refused(input: proc_macro2::TokenStream) -> Vec<(String, String)> {
    let r = match lower_sheets(input.clone()) {
        SheetLowering::Sheets(l) => panic!("expected a refusal, got {}", l.to_json()),
        SheetLowering::Refused(r) => r,
    };
    assert!(r.iter().all(|r| r.kind == ReasonKind::SheetNotData), "every sheet refusal is sheet_not_data");
    let checked = check(input).expect_err("the cheap check refuses too");
    assert_eq!(checked.len(), r.len(), "the check finds the same reasons");
    r.into_iter().map(|r| (r.at, r.message)).collect()
}

/// `style_shapes.json` is the manifest's style section, exactly. Rerun
/// with `UPDATE_STYLE_SHAPES=1` to rewrite it after a framework change.
#[test]
fn style_shapes_match_the_manifest() {
    let want = Shapes::table_of(&design_manifest::generate());
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/src/sheet/style_shapes.json");
    if std::env::var_os("UPDATE_STYLE_SHAPES").is_some() {
        std::fs::write(path, serde_json::to_string_pretty(&want).unwrap() + "\n").unwrap();
        return;
    }
    let have: Json = serde_json::from_str(super::shapes::TABLE).unwrap();
    assert!(have == want, "style_shapes.json is stale: rerun this test with UPDATE_STYLE_SHAPES=1");
    Shapes::parse(super::shapes::TABLE).expect("the table reads back");
}

/// §5.10's Badge sheets, written as a `component_styles!`, lower to the
/// spec's sheets (shorthands expanded, axes with their default, a state).
#[test]
fn badge_sheets_lower_to_the_spec_shape() {
    let out = sheets(quote! {
        pub Badge<AppTokens> {
            slot root {
                base(t) {
                    flex_direction: FlexDirection::Row,
                    align_items: AlignItems::Center,
                    gap: t.spacing.xs(),
                    padding_horizontal: t.spacing.sm(),
                    border_radius: t.radius.pill(),
                }
                variant tone {
                    #[default]
                    neutral(t) { background: t.color.surface(), color: t.color.text() }
                    primary(t) { background: t.color.primary(), color: t.color.on_primary() }
                    danger(t) { background: t.color.danger(), color: t.color.on_primary() }
                }
            }
            slot label { base(t) { font_size: t.typography.body_size(), font_weight: FontWeight::SemiBold } }
            slot close {
                base(_t) { opacity: 0.65, cursor: Cursor::Pointer }
                state hovered(_t) { opacity: 1.0 }
            }
        }
    });
    assert_eq!(out["name"], "Badge");
    assert_eq!(out["styles"], "BadgeStyles");
    assert_eq!(out["vocabulary"], "AppTokens");
    let pill = json!({"token": "radius-pill"});
    assert_eq!(
        out["sheets"]["root"],
        json!({
            "base": {
                "flex_direction": {"choice": "Row"}, "align_items": {"choice": "Center"},
                "gap": {"token": "spacing-xs"},
                "padding_left": {"token": "spacing-sm"}, "padding_right": {"token": "spacing-sm"},
                "border_top_left_radius": pill, "border_top_right_radius": pill,
                "border_bottom_left_radius": pill, "border_bottom_right_radius": pill,
            },
            "axes": { "tone": { "default": "neutral", "arms": {
                "neutral": { "background": {"token": "color-surface"}, "color": {"token": "color-text"} },
                "primary": { "background": {"token": "color-primary"}, "color": {"token": "color-on-primary"} },
                "danger": { "background": {"token": "color-danger"}, "color": {"token": "color-on-primary"} } } } }
        })
    );
    assert_eq!(out["sheets"]["label"]["base"]["font_weight"], json!({"choice": "SemiBold"}));
    assert_eq!(out["sheets"]["label"]["base"]["font_size"], json!({"token": "typography-body-size"}));
    assert_eq!(
        out["sheets"]["close"],
        json!({ "base": { "opacity": {"number": 0.65}, "cursor": {"choice": "Pointer"} },
                "states": { "hovered": { "opacity": {"number": 1} } } })
    );
}

/// The lowered sheets, attached to the lowered Badge, pass design-model's
/// check against the real manifest: the format's own reader agrees.
#[test]
fn badge_sheets_attach_and_pass_the_model_check() {
    let lowered = crate::lower_component(
        &syn::parse2(quote! {
            pub fn Badge(#[prop(default = "")] label: String) -> Element {
                ui! { view(style = BadgeStyles::root().tone(BadgeTone::Danger)) { text(style = BadgeStyles::label()) { label } } }
            }
        })
        .unwrap(),
        &[],
    )
    .expect("lowers");
    let mut def = lowered.definition;
    assert_eq!(lowered.style_types.iter().map(crate::value::tokens).collect::<Vec<_>>(), ["BadgeStyles"]);
    let entry = sheets(quote! {
        pub Badge<AppTokens> {
            axis tone { #[default] neutral, danger }
            slot root {
                base(t) { padding: 4.0, background: t.color.surface() }
                variant tone { danger(t) { background: t.color.danger() } }
                transitions { background: 150ms EaseOut }
            }
            slot label { base(_t) { color: Color("#14161A".into()) } }
        }
    });
    assert!(attach(&mut def, &entry));
    assert_eq!(def["body"][0]["props"]["style"], json!({"sheet": "root", "axes": {"tone": {"choice": "danger"}}}));
    assert_eq!(def["body"][0]["children"][0]["props"]["style"], json!({"sheet": "label"}));
    // The component axis's default reaches the slot as an empty arm.
    assert_eq!(def["sheets"]["root"]["axes"]["tone"]["default"], "neutral");
    assert_eq!(def["sheets"]["root"]["axes"]["tone"]["arms"]["neutral"], json!({}));
    assert_eq!(
        def["sheets"]["root"]["transitions"]["background"],
        json!({"duration_ms": 150, "easing": {"ease_out": true}})
    );

    struct Tokens;
    impl design_model::v3::Scope for Tokens {
        fn token_kind(&self, name: &str) -> Option<String> {
            ["color-surface", "color-danger"].contains(&name).then(|| "color".to_string())
        }
        fn tone_group(&self, _: &str) -> Option<design_model::v3::ToneGroup> {
            None
        }
    }
    let manifest = design_manifest::generate();
    let loaded = design_model::v3::Definition::load(&def.to_string()).expect("loads");
    let errors: Vec<_> = design_model::v3::check(&loaded, &manifest, &Tokens)
        .into_iter()
        .filter(|d| d.severity == design_model::Severity::Error)
        .collect();
    assert!(errors.is_empty(), "{errors:#?}");
}

/// T-14 (lowering half): a variant arm's own `breakpoint` blocks lower into
/// the arm's `"breakpoints"`, with the arm's binding or one of their own.
#[test]
fn t14_arm_breakpoints_lower_into_the_arm() {
    assert!(Shapes::get().arm_breakpoints, "the framework has #3861");
    let out = sheets(quote! {
        pub Hero<AppTokens> {
            slot root {
                base(_t) { flex_direction: FlexDirection::Column }
                breakpoint md(_t) { gap: 24.0 }
                variant side {
                    #[default]
                    text_left(_t) {}
                    text_right(t) {
                        flex_direction: FlexDirection::RowReverse,
                        breakpoint lg { background: t.color.surface() }
                        breakpoint xl(u) { color: u.color.text() }
                    }
                }
            }
        }
    });
    let root = &out["sheets"]["root"];
    assert_eq!(root["breakpoints"], json!({"md": {"gap": {"px": 24}}}));
    assert_eq!(
        root["axes"]["side"]["arms"]["text_right"],
        json!({ "flex_direction": {"choice": "RowReverse"},
                "breakpoints": { "lg": {"background": {"token": "color-surface"}},
                                 "xl": {"color": {"token": "color-text"}} } })
    );
}

/// T-14: a `breakpoint` nested in an arm's breakpoint is refused (the
/// macro's grammar refuses it too, so this is the lowering's own guard).
#[test]
fn t14_nested_arm_breakpoints_are_refused() {
    let r = refused(quote! {
        pub Hero<AppTokens> {
            slot root {
                base(_t) {}
                variant side { #[default] a(_t) { breakpoint lg { breakpoint xl { gap: 1.0 } } } }
            }
        }
    });
    assert_eq!(r.len(), 1);
    assert!(r[0].1.contains("can't nest"), "{r:?}");
}

/// T-15 (lowering half): a tone group read with a literal key names
/// `<group>-<key>-<token>`; the template writer gives `{tone}` for a
/// template key. A tone that isn't a literal is refused (no sheet form
/// binds one yet).
#[test]
fn t15_tone_reads_lower_to_tone_tokens() {
    let out = sheets(quote! {
        pub Brand<ToneTheme> {
            slot root { base(t) { background: t.intent("brand").solid_bg(), color: t.color.intent("primary").solid_fg() } }
        }
    });
    assert_eq!(out["sheets"]["root"]["base"]["background"], json!({"token": "intent-brand-solid-bg"}));
    assert_eq!(out["sheets"]["root"]["base"]["color"], json!({"token": "color-intent-primary-solid-fg"}));
    assert_eq!(token_name(&["intent", "{tone}", "solid_bg"]), "intent-{tone}-solid-bg");

    let r = refused(quote! {
        pub Brand<ToneTheme> { slot root { base(t) { background: t.intent(TONE).solid_bg() } } }
    });
    assert!(r[0].1.contains("the tone `TONE` is not a literal key"), "{r:?}");
}

/// G-7: a token group named after a keyword is a raw field
/// (`pub r#type: …`); its reads lower to the derive's name, without `r#`,
/// never `r#type-…` or `type--…`.
#[test]
fn g7_a_raw_keyword_group_lowers_to_its_model_name() {
    let out = sheets(quote! {
        pub Label<AppTokens> {
            slot root { base(t) { font_size: t.r#type.body_size(), color: t.r#match("brand").solid_fg() } }
        }
    });
    assert_eq!(out["sheets"]["root"]["base"]["font_size"], json!({"token": "type-body-size"}));
    assert_eq!(out["sheets"]["root"]["base"]["color"], json!({"token": "match-brand-solid-fg"}));
    assert_eq!(token_name(&["r#type", "body_size"]), "type-body-size");
}

/// The value forms of §3.5: lengths, colours, numbers, struct values,
/// lists, `None` fields, a raw token, layers.
#[test]
fn value_forms() {
    let out = sheets(quote! {
        pub Card<()> {
            base(_t) {
                width: Length::pct(50.0),
                height: Length::Percent(25.0),
                min_height: Length::vh(100.0),
                max_width: Length::Auto,
                border_radius: Length::Full,
                margin_top: -4,
                background: "#fff".into(),
                color: Color::from("rgba(0,0,0,0.5)"),
                caret_color: Tokenized::token("color-accent", Color("#000".into())),
                z_index: 3,
                underline: true,
                shadow: runtime_core::Shadow { x: 0.0, y: 2.0, blur: 8.0, color: Color("#0003".into()) },
                transform: vec![Transform::TranslateY(Length::pct(-50.0))],
                display: DisplayKind::None,
            }
            container (min_width: 400px)(_t) { gap: 8 }
            variant size { #[default] sm(_t) {} lg(_t) { gap: 16 } }
            variant kind { #[default] plain(_t) {} loud(_t) {} }
            compound (size: lg, kind: loud)(_t) { opacity: 0.5 }
            transitions { padding_horizontal: 200ms cubic_bezier(0.2, 0.0, 0.0, 1.0) }
        }
    });
    assert_eq!(out["styles"], "Card");
    let s = &out["sheets"]["card"];
    let b = &s["base"];
    assert_eq!(b["width"], json!({"percent": 50}));
    assert_eq!(b["height"], json!({"percent": 25}));
    assert_eq!(b["min_height"], json!({"vh": 100}));
    assert_eq!(b["max_width"], json!({"auto": true}));
    assert_eq!(b["border_bottom_left_radius"], json!({"full": true}));
    assert_eq!(b["margin_top"], json!({"px": -4}));
    assert_eq!(b["background"], json!({"color": "#fff"}));
    assert_eq!(b["color"], json!({"color": "rgba(0,0,0,0.5)"}));
    assert_eq!(b["caret_color"], json!({"token": "color-accent"}));
    assert_eq!(b["z_index"], json!({"number": 3}));
    assert_eq!(b["underline"], json!({"bool": true}));
    assert_eq!(b["shadow"], json!({"x": 0, "y": 2, "blur": 8, "color": {"color": "#0003"}}));
    assert_eq!(b["transform"], json!([{"translate_y": {"percent": -50}}]));
    assert_eq!(b["display"], json!({"choice": "None"}));
    assert_eq!(s["containers"], json!({"400": {"gap": {"px": 8}}}));
    assert_eq!(s["compounds"], json!([{"when": {"size": "lg", "kind": "loud"}, "rules": {"opacity": {"number": 0.5}}}]));
    let bezier = json!({"duration_ms": 200, "easing": {"cubic_bezier": [0.2, 0, 0, 1]}});
    assert_eq!(s["transitions"], json!({"padding_left": bezier, "padding_right": bezier}));
}

/// T-3 (sheet refusals): every rule that isn't data is refused as
/// `sheet_not_data`, at its place, with what to do instead.
#[test]
fn t3_rules_that_are_code_are_refused() {
    let r = refused(quote! {
        pub Field<AppTokens> {
            slot input {
                extend(input_tone_arms)
                base(t) {
                    width: column_width(),
                    background: ACCENT,
                    padding: if wide { 8.0 } else { 4.0 },
                    shadow: popover_shadow(),
                }
                variant size { sm(_t) {} lg(_t) {} }
                container (min_width: 400.5px)(_t) {}
            }
        }
    });
    let at: Vec<&str> = r.iter().map(|(a, _)| a.as_str()).collect();
    assert_eq!(
        at,
        [
            "FieldStyles.input",
            "FieldStyles.input.base.width",
            "FieldStyles.input.base.background",
            "FieldStyles.input.base.padding",
            "FieldStyles.input.base.shadow",
            "FieldStyles.input.containers",
            "FieldStyles.input.axes.size",
        ],
        "{r:#?}"
    );
    assert!(r[0].1.contains("`extend(…)` hook"), "{}", r[0].1);
    assert!(r[1].1.contains("`column_width()` is code"), "{}", r[1].1);
    assert!(r[5].1.contains("not a whole number of px"), "{}", r[5].1);
    assert!(r[6].1.contains("has no default"), "{}", r[6].1);

    let r = refused(quote! { pub Card<()> { base(_t) {} override padding: f32 } });
    assert!(r[0].1.contains("`override padding`"), "{r:?}");

    let r = refused(quote! { not a sheet });
    assert!(r[0].1.starts_with("the sheet can't be read as data"), "{r:?}");
}

/// A token read with no call (`t.color.surface`, a namespace) and a
/// method on a value are code, not tokens.
#[test]
fn only_accessor_calls_are_tokens() {
    let r = refused(quote! {
        pub Card<AppTokens> { base(t) { background: t.color.surface, color: other.color.text() } }
    });
    assert_eq!(r.len(), 2, "{r:?}");
}

fn style_of(component: proc_macro2::TokenStream) -> Json {
    let lowered = crate::lower_component(&syn::parse2(component).unwrap(), &[]).expect("lowers");
    lowered.definition["body"][0]["props"]["style"].clone()
}

/// `SlotStyle::set(v)` takes its axis from `v`'s generated type
/// (`BadgeTone` → `tone`), and lowers to the same JSON as a per-axis
/// setter (`.tone(v)`) and `.raw("tone", …)`: a prop, a literal, a `let`
/// and a select all tell the type.
#[test]
fn set_and_per_axis_bindings_lower_to_the_same_json() {
    let prop = json!({"sheet": "BadgeStyles.root", "axes": {"tone": {"prop": "tone"}}});
    assert_eq!(style_of(quote! { fn Badge(tone: BadgeTone) -> Element { ui! { view(style = BadgeStyles::root().set(tone)) } } }), prop);
    assert_eq!(style_of(quote! { fn Badge(tone: BadgeTone) -> Element { ui! { view(style = BadgeStyles::root().tone(tone)) } } }), prop);

    let literal = json!({"sheet": "BadgeStyles.root", "axes": {"tone": {"choice": "danger"}}});
    assert_eq!(style_of(quote! { fn Badge() -> Element { ui! { view(style = BadgeStyles::root().set(BadgeTone::Danger)) } } }), literal);
    assert_eq!(style_of(quote! { fn Badge() -> Element { ui! { view(style = BadgeStyles::root().tone(BadgeTone::Danger)) } } }), literal);
    assert_eq!(style_of(quote! { fn Badge() -> Element { ui! { view(style = BadgeStyles::root().raw("tone", "danger")) } } }), literal);

    // Two axes, the axis named by the type's rest (`BadgeTextAlign` → `text_align`).
    assert_eq!(
        style_of(quote! { fn Badge(tone: BadgeTone) -> Element {
            ui! { view(style = BadgeStyles::root().set(tone).set(BadgeTextAlign::Left)) } } }),
        json!({"sheet": "BadgeStyles.root", "axes": {"tone": {"prop": "tone"}, "text_align": {"choice": "left"}}})
    );

    // A `let` of a select, and a `let` with its type written.
    let select = style_of(quote! { fn Badge(urgent: bool) -> Element {
        let tone = urgent.select(BadgeTone::Danger, BadgeTone::Neutral);
        ui! { view(style = BadgeStyles::root().set(tone)) } } });
    let per_axis = style_of(quote! { fn Badge(urgent: bool) -> Element {
        let tone = urgent.select(BadgeTone::Danger, BadgeTone::Neutral);
        ui! { view(style = BadgeStyles::root().tone(tone)) } } });
    assert_eq!(select, per_axis);
    assert_eq!(
        style_of(quote! { fn Badge(t: BadgeTone) -> Element {
            let tone: BadgeTone = t; ui! { view(style = BadgeStyles::root().set(tone)) } } }),
        prop_of("t")
    );
}

fn prop_of(name: &str) -> Json {
    json!({"sheet": "BadgeStyles.root", "axes": {"tone": {"prop": name}}})
}

/// A `.set` whose value's type the source doesn't say, a type that isn't
/// one of the styles' axes, and `.raw` with a computed key are refused.
#[test]
fn a_set_whose_axis_cant_be_told_is_refused() {
    let cases = [
        quote! { fn Badge(tone: String) -> Element { ui! { view(style = BadgeStyles::root().set(tone)) } } },
        quote! { fn Badge(urgent: bool) -> Element { ui! { view(style = BadgeStyles::root().set(if urgent { BadgeTone::Danger } else { OtherTone::Neutral })) } } },
        quote! { fn Badge() -> Element { ui! { view(style = BadgeStyles::root().set(ChipTone::Danger)) } } },
        quote! { fn Badge(key: String) -> Element { ui! { view(style = BadgeStyles::root().raw("tone", key)) } } },
    ];
    for c in cases {
        let r = crate::lower_component(&syn::parse2(c.clone()).unwrap(), &[]).expect_err("refused");
        assert!(
            r.iter().any(|r| r.kind == ReasonKind::SheetNotData && r.message.contains("can't tell which axis")),
            "`{c}`: {:?}",
            r.iter().map(|r| &r.message).collect::<Vec<_>>()
        );
    }
}

// ---- per-instance overrides (`styles`) ----------------------------------

fn component(tokens: proc_macro2::TokenStream) -> Result<Json, Vec<(String, ReasonKind, String)>> {
    let item: syn::ItemFn = syn::parse2(tokens).expect("a fn");
    match crate::lower_component(&item, &[]) {
        Ok(l) => Ok(l.definition),
        Err(r) => Err(r.into_iter().map(|r| (r.at, r.kind, r.message)).collect()),
    }
}

/// A `Pill` with the parameter `param` and the root style `root`.
fn pill(param: proc_macro2::TokenStream, root: proc_macro2::TokenStream) -> Result<Json, Vec<(String, ReasonKind, String)>> {
    component(quote! {
        pub fn Pill(tone: PillTone, #param) -> Element {
            ui! { view(style = #root) { text(style = OtherStyles::label()) { "x" } } }
        }
    })
}

/// #4238: `styles` and its `.overridden(…)` calls are accepted and add
/// nothing to the definition, which a caller may restyle either way.
#[test]
fn bug_4238_a_styles_prop_lowers_to_the_same_definition() {
    let with = pill(
        quote!(#[prop(static)] styles: PillSlotStyles),
        quote!(PillStyles::root().set(tone).overridden(styles.root.as_ref())),
    )
    .expect("lowers");
    let without = pill(quote!(), quote!(PillStyles::root().set(tone))).expect("lowers");
    assert_eq!(with, without);
    assert_eq!(with["props"].as_array().unwrap().len(), 1, "only `tone`: {with}");
}

/// A caller may restyle every own slot, so a component that takes `styles`
/// applies each slot's own override on each of its bindings.
#[test]
fn a_styles_prop_that_a_binding_drops_or_mixes_up_is_refused() {
    let styles = quote!(#[prop(static)] styles: PillSlotStyles);
    let cases = [
        (styles.clone(), quote!(PillStyles::root()), "add `.overridden(styles.root.as_ref())`"),
        (styles.clone(), quote!(PillStyles::root().overridden(styles.label.as_ref())), "applies the override of `label`"),
        (styles.clone(), quote!(PillStyles::root().overridden(None)), "`None` is not this slot's override"),
        (styles.clone(), quote!(OtherStyles::root().overridden(styles.root.as_ref())), "another component's sheet"),
        (quote!(), quote!(PillStyles::root().overridden(styles.root.as_ref())), "declare `#[prop(static)] styles: PillSlotStyles`"),
        (quote!(#[prop(static)] styles: OtherSlotStyles), quote!(PillStyles::root()), "overrides another component's slots"),
        (quote!(#[prop(static)] look: PillSlotStyles), quote!(PillStyles::root()), "are its `styles` prop"),
        // Without `static` the macro would wrap it in a `Reactive`.
        (quote!(styles: PillSlotStyles), quote!(PillStyles::root().overridden(styles.root.as_ref())), "`#[prop(static)] styles"),
        (quote!(#[prop(static, required)] styles: PillSlotStyles), quote!(PillStyles::root().overridden(styles.root.as_ref())), "nothing more"),
    ];
    for (param, root, why) in cases {
        let what = root.to_string();
        let reasons = pill(param, root).expect_err(&what);
        assert_eq!(reasons.len(), 1, "one reason for {what}: {reasons:?}");
        assert_eq!(reasons[0].1, ReasonKind::SheetNotData, "{reasons:?}");
        assert!(reasons[0].2.contains(why), "{what}: {reasons:?}");
    }
}

/// `styles` is nothing but its slots' overrides: not a value, not a
/// child's prop.
#[test]
fn styles_is_not_a_value() {
    let reasons = component(quote! {
        pub fn Pill(#[prop(static)] styles: PillSlotStyles) -> Element {
            ui! { Other(look = styles) text { styles.root } Tag(styles = TagSlotStyles::default()) }
        }
    })
    .expect_err("refused");
    let said = |at: &str, why: &str| reasons.iter().any(|(a, k, m)| a == at && *k == ReasonKind::SheetNotData && m.contains(why));
    assert_eq!(reasons.len(), 3, "{reasons:?}");
    assert!(said("Other.look", "`styles` is not a value"), "{reasons:?}");
    assert!(said("text", "`styles` is not a value"), "{reasons:?}");
    assert!(said("Tag.styles", "`\"restyle\"`") || said("Tag.styles", "\"restyle\""), "{reasons:?}");
}

fn shared(tokens: proc_macro2::TokenStream) -> String {
    let mut item: syn::ItemFn = syn::parse2(tokens).expect("a fn");
    super::share_styles(&mut item);
    crate::value::tokens(&item)
}

/// A body with a region keeps `styles` in the component's scope and reads
/// each slot from there; one without is left as written.
#[test]
fn styles_are_shared_only_where_closures_need_them() {
    let out = shared(quote! {
        fn Pill(on: bool, #[prop(static)] styles: PillSlotStyles) -> Element {
            ui! { if on { view(style = PillStyles::root().overridden(styles.root.as_ref()), data = row.styles.root.as_ref()) } }
        }
    });
    let flat: String = out.split_whitespace().collect();
    assert!(flat.contains("letstyles=::runtime_vocabulary::declarative::SharedStyles::new(styles);"), "{out}");
    assert!(flat.contains(".overridden(styles.slot(|s|s.root.clone()).as_ref())"), "{out}");
    assert!(flat.contains("data=row.styles.root.as_ref()"), "a field of that name is not the prop: {out}");

    let plain = quote! {
        fn Pill(#[prop(static)] styles: PillSlotStyles) -> Element {
            ui! { view(style = PillStyles::root().overridden(styles.root.as_ref())) }
        }
    };
    assert_eq!(shared(plain.clone()), crate::value::tokens(&syn::parse2::<syn::ItemFn>(plain).unwrap()));
}

/// The hit-slop shorthands lower to their sides, and the shorthand tables
/// of this crate and of the design model name the same fields (the macro's
/// own `expand_field` is pinned in `runtime-macros-expand`).
#[test]
fn hit_slop_shorthands_lower_to_their_sides() {
    let out = sheets(quote! {
        pub Chip<AppTokens> {
            slot root {
                base(t) {
                    hit_slop: 8.0,
                    hit_slop_horizontal: t.spacing.sm(),
                    hit_slop_top: 2.0,
                    min_hit_size: 44.0,
                }
            }
        }
    });
    // `hit_slop_horizontal` wins over `hit_slop` on its sides; a side set
    // alone wins over both.
    let base = &out["sheets"]["root"]["base"];
    assert_eq!(base["hit_slop_bottom"], json!({"px": 8}));
    assert_eq!(base["hit_slop_top"], json!({"px": 2}));
    assert_eq!(base["hit_slop_left"], json!({"token": "spacing-sm"}));
    assert_eq!(base["hit_slop_right"], json!({"token": "spacing-sm"}));
    assert_eq!(base["min_hit_size"], json!({"px": 44}));
    assert!(base.get("hit_slop").is_none() && base.get("hit_slop_horizontal").is_none());
}

#[test]
fn the_shorthand_tables_agree_on_every_shorthand() {
    use super::rules::SHORTHANDS as HERE;
    use design_model::v3::def::SHORTHANDS as MODEL;
    let sorted = |fields: &[&str]| {
        let mut f: Vec<String> = fields.iter().map(|s| s.to_string()).collect();
        f.sort();
        f
    };
    let names = |t: &[(&str, &[&str])]| {
        let mut n: Vec<String> = t.iter().map(|(s, _)| s.to_string()).collect();
        n.sort();
        n
    };
    assert_eq!(names(HERE), names(MODEL));
    for (short, fields) in HERE {
        let (_, model) = MODEL.iter().find(|(s, _)| s == short).expect("listed in both");
        assert_eq!(sorted(fields), sorted(model), "{short}");
    }
    let hit = |short: &str| sorted(HERE.iter().find(|(s, _)| *s == short).unwrap().1);
    assert_eq!(hit("hit_slop"), sorted(&["hit_slop_top", "hit_slop_right", "hit_slop_bottom", "hit_slop_left"]));
    assert_eq!(hit("hit_slop_horizontal"), sorted(&["hit_slop_left", "hit_slop_right"]));
    assert_eq!(hit("hit_slop_vertical"), sorted(&["hit_slop_top", "hit_slop_bottom"]));
}

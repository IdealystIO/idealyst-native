use quote::quote;
use serde_json::{json, Value as Json};

use crate::{lower_component, Lowered, Reason, ReasonKind};

fn lower(tokens: proc_macro2::TokenStream) -> Result<Lowered, Vec<Reason>> {
    let item: syn::ItemFn = syn::parse2(tokens).expect("a fn");
    lower_component(&item, &[])
}

fn ok(tokens: proc_macro2::TokenStream) -> Json {
    match lower(tokens) {
        Ok(l) => l.definition,
        Err(r) => panic!("expected the component to lower, got {:?}", r.iter().map(|r| (&r.at, r.kind, &r.message)).collect::<Vec<_>>()),
    }
}

fn refused(tokens: proc_macro2::TokenStream) -> Vec<(String, ReasonKind, String)> {
    match lower(tokens) {
        Ok(l) => panic!("expected a refusal, got {}", l.definition),
        Err(r) => r.into_iter().map(|r| (r.at, r.kind, r.message)).collect(),
    }
}

fn kinds(tokens: proc_macro2::TokenStream) -> Vec<ReasonKind> {
    refused(tokens).into_iter().map(|(_, k, _)| k).collect()
}

/// The props of a definition, by name.
fn prop<'a>(def: &'a Json, name: &str) -> &'a Json {
    def["props"].as_array().unwrap().iter().find(|p| p["name"] == name).unwrap_or_else(|| panic!("no prop {name}"))
}

/// Replace the catalog-time placeholders the way the resolver does for
/// these tests' types, so the result can be read by design-model.
fn resolve_placeholders(v: &mut Json) {
    match v {
        Json::Object(o) => {
            if let Some(Json::String(name)) = o.get("choice_type").cloned() {
                let keys = match name.as_str() {
                    "ChipSize" => json!(["sm", "md"]),
                    "BadgeTone" => json!(["neutral", "primary", "danger"]),
                    _ => json!([]),
                };
                o.clear();
                o.insert("choice".into(), keys);
                return;
            }
            o.values_mut().for_each(resolve_placeholders);
        }
        Json::Array(a) => a.iter_mut().for_each(resolve_placeholders),
        _ => {}
    }
}

/// §9.2's Badge lowers to §5.10's body and props (sheet names stay
/// `<Type>.<slot>` until `sheet::attach` joins the component's sheets).
#[test]
fn badge_lowers_to_the_spec_shape() {
    let def = ok(quote! {
        /// A small status or count pill.
        #[component(declarative)]
        pub fn Badge(
            #[prop(default = "")] #[prop(label)] label: String,
            #[prop(default = BadgeTone::Neutral)] tone: BadgeTone,
            icon: Option<IconData>,
            on_remove: Option<Rc<dyn Fn()>>,
            #[prop(default = "Remove", label)] remove_label: String,
        ) -> Element {
            ui! {
                view(style = BadgeStyles::root().tone(tone)) {
                    if icon.is_some() { icon(data = icon, size = 14.0) }
                    text(style = BadgeStyles::label()) { label }
                    if on_remove.is_some() {
                        pressable(on_click = on_remove, a11y_label = remove_label, style = BadgeStyles::close()) {
                            icon(data = icons_lucide::X, size = 12.0)
                        }
                    }
                }
            }
        }
    });
    assert_eq!(def["format"], 3);
    assert_eq!(def["kind"], "component");
    assert_eq!(def["name"], "Badge");
    assert_eq!(def["doc"], "A small status or count pill.");
    assert_eq!(prop(&def, "label"), &json!({"name": "label", "type": "text", "default": {"text": ""}, "label": true}));
    assert_eq!(prop(&def, "tone"), &json!({"name": "tone", "type": {"choice_type": "BadgeTone"}, "default": {"choice": "neutral"}}));
    assert_eq!(prop(&def, "icon"), &json!({"name": "icon", "type": "icon", "optional": true}));
    assert_eq!(prop(&def, "on_remove"), &json!({"name": "on_remove", "type": {"event": []}, "optional": true}));
    assert_eq!(prop(&def, "remove_label")["default"], json!({"text": "Remove"}));
    assert_eq!(
        def["body"],
        json!([{ "id": "n0", "c": "view",
            "props": { "style": {"sheet": "BadgeStyles.root", "axes": {"tone": {"prop": "tone"}}} },
            "children": [
                { "id": "n1", "if": {"is_set": {"prop": "icon"}}, "then": [
                    { "id": "n2", "c": "icon", "props": { "data": {"prop": "icon"}, "size": {"number": 14} } } ] },
                { "id": "n3", "c": "text", "props": { "style": {"sheet": "BadgeStyles.label"}, "content": {"prop": "label"} } },
                { "id": "n4", "if": {"is_set": {"prop": "on_remove"}}, "then": [
                    { "id": "n5", "c": "pressable",
                      "props": { "style": {"sheet": "BadgeStyles.close"}, "a11y_label": {"prop": "remove_label"},
                                 "on_click": {"emit": "on_remove"} },
                      "children": [ { "id": "n6", "c": "icon", "props": { "data": {"icon": "lucide::x"}, "size": {"number": 12} } } ] } ] }
            ] }])
    );
}

/// The lowered Badge, placeholders resolved, is a format-3 definition
/// design-model reads.
#[test]
fn a_lowered_definition_loads_as_format_3() {
    let mut def = ok(quote! {
        pub fn Badge(#[prop(default = BadgeTone::Neutral)] tone: BadgeTone, label: String,
                     on_change: Option<Rc<dyn Fn(bool)>>, #[prop(default = false)] checked: bool) -> Element {
            ui! {
                pressable(on_click = move || on_change(checked.not())) {
                    text { "{label}!" }
                    match tone { BadgeTone::Danger => { text { "!" } } _ => {} }
                }
            }
        }
    });
    resolve_placeholders(&mut def);
    let loaded = design_model::v3::Definition::load(&def.to_string()).expect("loads");
    assert_eq!(loaded.name, "Badge");
    assert_eq!(loaded.body.len(), 1);
}

/// T-9: a plain `let`, a `.select` and a `let` over another `let` lower by
/// substitution. On a static prop the `if` value is the `select`.
#[test]
fn t9_pure_lets_lower_by_substitution_and_select() {
    let def = ok(quote! {
        pub fn Chip(#[prop(default = false)] compact: bool, label: String) -> Element {
            let size = compact.select(ChipSize::Sm, ChipSize::Md);
            let shown = label;
            let again = shown;
            let pad = compact.select(8.0, 12.5);
            ui! { view(style = ChipStyles::root().size(size), gap = pad) { text { again } } }
        }
    });
    let select = json!({"select": [{"prop": "compact"}, {"choice": "sm"}, {"choice": "md"}]});
    assert_eq!(def["body"][0]["props"]["style"], json!({"sheet": "ChipStyles.root", "axes": {"size": select}}));
    assert_eq!(def["body"][0]["props"]["gap"], json!({"select": [{"prop": "compact"}, {"number": 8}, {"number": 12.5}]}));
    assert_eq!(def["body"][0]["children"][0]["props"]["content"], json!({"prop": "label"}));

    let fixed = ok(quote! {
        pub fn Chip(#[prop(static)] compact: bool) -> Element {
            let size = if compact { ChipSize::Sm } else { ChipSize::Md };
            ui! { view(style = ChipStyles::root().set(size)) }
        }
    });
    assert_eq!(fixed["body"][0]["props"]["style"]["axes"]["size"], select);
}

/// T-9: `x.to_string()`, `theme()` and `let mut` in a `let` are refused
/// with `impure_let`, each at the binding's name.
#[test]
fn t9_impure_lets_are_refused() {
    let r = refused(quote! {
        pub fn Chip(label: String) -> Element {
            let a = label.to_string();
            let b = theme();
            let mut c = 1;
            let d = 1 + 2;
            let (e, f) = (1, 2);
            ui! { text { label } }
        }
    });
    let at: Vec<(&str, ReasonKind)> = r.iter().map(|(a, k, _)| (a.as_str(), *k)).collect();
    assert_eq!(
        at,
        [
            ("a", ReasonKind::ImpureLet),
            ("b", ReasonKind::ImpureLet),
            ("c", ReasonKind::ImpureLet),
            ("d", ReasonKind::ImpureLet),
            ("(e, f)", ReasonKind::ImpureLet),
        ]
    );
    assert!(r[0].2.contains("`.to_string()`"), "{}", r[0].2);
    assert!(r[1].2.contains("`theme`"), "{}", r[1].2);
}

/// §6.2's Tooltip: local state is `needs_signals` at the binding.
#[test]
fn local_state_needs_signals() {
    let r = refused(quote! {
        pub fn Tooltip(label: String) -> Element {
            let open = signal(false);
            ui! { text { label } }
        }
    });
    assert_eq!(r, [("open".to_string(), ReasonKind::NeedsSignals, "local state: needs pass-2 declarative signals".to_string())]);
}

/// Every reason kind of §7 has a component that is refused with it (the
/// compile-fail half lives in `tests/compile_fail.rs`; the catalog's
/// verdict half in catalog-scan's tests).
#[test]
fn each_reason_kind_has_a_refusal() {
    use ReasonKind::*;
    let cases: Vec<(ReasonKind, proc_macro2::TokenStream)> = vec![
        (Shape, quote! { fn A() -> Element { make() } }),
        (Shape, quote! { fn A() -> Element { log(); ui! { view() } } }),
        (NeedsSignals, quote! { fn A(value: Signal<bool>) -> Element { ui! { view() } } }),
        (Handle, quote! { fn A(r: Ref<ViewHandle>) -> Element { ui! { view(bind = r) } } }),
        (ClosureChild, quote! { fn A() -> Element { ui! { view { move || ui! { view() } } } } }),
        (CodeExpression, quote! { fn A(#[prop(static)] n: f32) -> Element { ui! { view(gap = n * 2.0) } } }),
        (EventReturnsValue, quote! { fn A(on_key: Rc<dyn Fn(u32) -> bool>) -> Element { ui! { view() } } }),
        (BorrowedEvent, quote! { fn A(on_paste: Rc<dyn Fn()>) -> Element { ui! { text_input(on_paste = move |e: &PasteEvent| on_paste()) } } }),
        (GenericType, quote! { fn A<T: Clone>(x: T) -> Element { ui! { view() } } }),
        (BuilderPrimitive, quote! { fn A() -> Element { view().child(text("x")) } }),
        (SheetNotData, quote! { fn A(s: StyleSource) -> Element { ui! { view(style = s) } } }),
        (UnknownPrimitive, quote! { fn A() -> Element { ui! { view { portal(target) } } } }),
        (ImpureLet, quote! { fn A(x: String) -> Element { let y = x.len(); ui! { view() } } }),
        (ReactiveRead, quote! { fn A(n: f32) -> Element { ui! { view(gap = n * 2.0) } } }),
        (SetOnceReactive, quote! { fn A(on: bool) -> Element { ui! { text_input(autofocus = on) } } }),
        (Animation, quote! { fn A() -> Element { let a = animated!(0.0); ui! { view() } } }),
    ];
    for (want, tokens) in cases {
        let got = kinds(tokens.clone());
        assert!(got.contains(&want), "{want:?} expected for `{tokens}`, got {got:?}");
    }
    // `choice_not_enumerable` is decided where the type's keys are known:
    // a compile error from the bound the macro emits per choice prop, and
    // the catalog's resolver. Here the prop records its type for both.
    let l = lower(quote! { fn A(size: Size) -> Element { ui! { view() } } }).unwrap();
    assert_eq!(l.choice_types.iter().map(|c| (c.at.as_str(), c.name.as_str())).collect::<Vec<_>>(), [("size", "Size")]);
    // `function_not_declarative` is decided the same way: by the check the
    // macro emits per called function, and by the catalog's list of marked
    // ones. The lowering records what is called.
    let l = lower(quote! { fn A() -> Element { ui! { button(on_click = [actions::save(), action::toast::show("x"), actions::save()]) } } }).unwrap();
    assert_eq!(l.calls.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["actions::save", "toast.show"]);
    assert_eq!(ReasonKind::ALL.len(), 17);
    for k in ReasonKind::ALL {
        assert_eq!(ReasonKind::parse(k.as_str()), Some(k));
    }
}

/// §6.2: Field's `on_key_down` is a primitive prop that isn't data.
#[test]
fn a_not_data_primitive_prop_is_refused_by_the_table() {
    let r = refused(quote! {
        fn Field(on_key: Rc<dyn Fn()>) -> Element { ui! { text_input(on_key_down = move |_| on_key()) } }
    });
    assert_eq!(r[0].0, "text_input.on_key_down");
    assert_eq!(r[0].1, ReasonKind::EventReturnsValue);
}

/// #3920: `text(runs = …)` is a `ui!` prop now, so the walk meets it; the
/// model has no styled-runs form yet, so the table refuses it by name.
#[test]
fn text_runs_is_refused_until_the_model_has_a_runs_form() {
    let r = refused(quote! {
        fn A(runs: Vec<TextRun>) -> Element { ui! { text(runs = runs) } }
    });
    assert!(
        r.iter().any(|(at, kind, ..)| at == "text.runs" && *kind == ReasonKind::CodeExpression),
        "{r:?}"
    );
}

#[test]
fn graphics_and_when_are_refused_primitives() {
    assert_eq!(kinds(quote! { fn A() -> Element { ui! { graphics() } } }), [ReasonKind::Handle]);
}

/// The one-call closures of older components (§5.7): emit with a computed
/// argument, an event argument from a loop item, navigate, open_url, a
/// registered action (listed in `uses`) and a call; and a callback prop
/// passed on by name.
#[test]
fn closures_and_callback_props_lower_to_actions() {
    let def = ok(quote! {
        fn Tabs(tabs: Vec<TabItem>, active: String, on_change: Rc<dyn Fn(String)>, on_toggle: Rc<dyn Fn(bool)>,
                #[prop(default = false)] checked: bool, url: String) -> Element {
            ui! {
                view {
                    for tab in tabs, key = tab.id {
                        pressable(on_click = move || on_change(tab.id), a11y_role = Role::Tab,
                                  style = TabsStyles::tab().active(active.eq(tab.id))) {
                            text { "{tab}" }
                        }
                    }
                    toggle(value = checked, on_change = on_toggle)
                    button(label = "Go", on_click = move || navigate("settings"))
                    button(label = "Web", on_click = move || open_url(url))
                    button(label = "Toast", on_click = move || action::toast_show("saved"))
                    button(label = "Save", on_click = move || save_profile())
                    button(label = "Flip", on_click = move || on_toggle(checked.not()))
                }
            }
        }
    });
    let kids = &def["body"][0]["children"];
    let each = &kids[0];
    assert_eq!(each["for"], json!({"prop": "tabs"}));
    assert_eq!(each["as"], "tab");
    assert_eq!(each["key"], json!({"item": "tab", "field": "id"}));
    let press = &each["body"][0]["props"];
    assert_eq!(press["on_click"], json!({"emit": "on_change", "args": [{"item": "tab", "field": "id"}]}));
    assert_eq!(press["a11y_role"], json!({"choice": "Tab"}));
    assert_eq!(press["style"]["axes"]["active"], json!({"eq": [{"prop": "active"}, {"item": "tab", "field": "id"}]}));
    assert_eq!(kids[1]["props"]["on_change"], json!({"emit": "on_toggle"}));
    assert_eq!(kids[2]["props"]["on_click"], json!({"navigate": "settings"}));
    assert_eq!(kids[3]["props"]["on_click"], json!({"open_url": {"prop": "url"}}));
    assert_eq!(kids[4]["props"]["on_click"], json!({"action": "toast.show", "args": [{"text": "saved"}]}));
    assert_eq!(kids[5]["props"]["on_click"], json!({"call": "save_profile"}));
    assert_eq!(kids[6]["props"]["on_click"], json!({"emit": "on_toggle", "args": [{"not": {"prop": "checked"}}]}));
    assert_eq!(def["uses"], json!(["toast.show"]));
    assert_eq!(prop(&def, "tabs")["type"], json!({"list": {"record_type": "TabItem"}}));
    assert_eq!(prop(&def, "on_change")["type"], json!({"event": ["text"]}));
}

#[test]
fn a_handler_doing_two_things_is_refused() {
    let r = refused(quote! {
        fn A(on_a: Rc<dyn Fn()>) -> Element { ui! { button(on_click = move || { on_a(); on_a() }) } }
    });
    assert_eq!(r[0].1, ReasonKind::CodeExpression);
    assert!(r[0].2.contains("write the calls as a list"), "{}", r[0].2);
}

/// Each row of 5.13's handler table, on `Event` props (§9.4 "Events").
#[test]
fn a_handler_written_as_data_lowers_to_its_actions() {
    let def = ok(quote! {
        fn Row(
            #[prop(default = false)] checked: bool,
            id: String,
            url: String,
            #[prop(updates = checked)] change: Event<bool>,
            remove: Event<()>,
            #[prop(args(id, name))] rename: Event<(String, String)>,
            #[prop(args(x, y))] moved: Event<(f32, f32)>,
            #[prop(required)] picked: Event<String>,
            on_form: Event<SignupForm>,
        ) -> Element {
            ui! {
                view {
                    pressable(on_click = remove)
                    pressable(on_click = change(checked.not()))
                    toggle(value = checked, on_change = change)
                    toggle(value = checked, on_change = change(payload))
                    text_input(value = id, on_change = rename(id, payload))
                    Pad(on_dragged = moved(payload.1, payload.0))
                    Pad(on_dragged = moved(payload))
                    SignupBox(on_submit = picked(payload.id))
                    button(label = "Save", on_click = actions::save(id))
                    button(label = "Go", on_click = navigate("settings"))
                    button(label = "Web", on_click = open_url(url))
                    button(label = "Toast", on_click = action::toast::show("Saved"))
                    button(label = "Both", on_click = [actions::save(id), remove, change(true)])
                    SignupBox(on_submit = on_form)
                    pressable(on_click = [])
                }
            }
        }
    });
    let kids = def["body"][0]["children"].as_array().unwrap();
    let on = |i: usize, prop: &str| kids[i]["props"][prop].clone();
    assert_eq!(on(0, "on_click"), json!({"emit": "on_remove"}));
    assert_eq!(on(1, "on_click"), json!({"emit": "on_change", "args": [{"not": {"prop": "checked"}}]}));
    assert_eq!(on(2, "on_change"), json!({"emit": "on_change"}), "named alone, the payload is passed through");
    assert_eq!(on(3, "on_change"), json!({"emit": "on_change", "args": [{"arg": 0}]}));
    assert_eq!(on(4, "on_change"), json!({"emit": "on_rename", "args": [{"prop": "id"}, {"arg": 0}]}));
    assert_eq!(on(5, "on_dragged"), json!({"emit": "on_moved", "args": [{"arg": 1}, {"arg": 0}]}));
    assert_eq!(on(6, "on_dragged"), json!({"emit": "on_moved"}), "a tuple given whole");
    assert_eq!(on(7, "on_submit"), json!({"emit": "on_picked", "args": [{"arg": 0, "field": "id"}]}));
    assert_eq!(on(8, "on_click"), json!({"call": "actions::save", "args": [{"prop": "id"}]}));
    assert_eq!(on(9, "on_click"), json!({"navigate": "settings"}));
    assert_eq!(on(10, "on_click"), json!({"open_url": {"prop": "url"}}));
    assert_eq!(on(11, "on_click"), json!({"action": "toast.show", "args": [{"text": "Saved"}]}));
    assert_eq!(
        on(12, "on_click"),
        json!([
            {"call": "actions::save", "args": [{"prop": "id"}]},
            {"emit": "on_remove"},
            {"emit": "on_change", "args": [{"bool": true}]}
        ])
    );
    assert_eq!(on(13, "on_submit"), json!({"emit": "on_form"}));
    assert_eq!(on(14, "on_click"), json!([]));
    assert_eq!(def["uses"], json!(["toast.show"]));

    assert_eq!(
        prop(&def, "on_change"),
        &json!({"name": "on_change", "type": {"event": ["bool"]}, "optional": true, "updates": "checked"})
    );
    assert_eq!(prop(&def, "on_remove"), &json!({"name": "on_remove", "type": {"event": []}, "optional": true}));
    assert_eq!(
        prop(&def, "on_moved"),
        &json!({"name": "on_moved", "type": {"event": ["number", "number"]}, "optional": true, "args": ["x", "y"]})
    );
    assert_eq!(prop(&def, "on_picked"), &json!({"name": "on_picked", "type": {"event": ["text"]}}), "required");
    assert_eq!(prop(&def, "on_form")["type"], json!({"event": [{"record_type": "SignupForm"}]}));
}

/// The catalog can't see an attribute, and a data prop without it may be
/// left out.
#[test]
fn a_required_data_prop_says_so() {
    let def = ok(quote! {
        fn Tile(
            #[prop(required)] glyph: IconData,
            #[prop(required)] note: Option<String>,
            #[prop(required)] lead: Element,
            size: TileSize,
        ) -> Element {
            ui! { view { lead } }
        }
    });
    assert_eq!(prop(&def, "glyph"), &json!({"name": "glyph", "type": "icon", "required": true}));
    assert_eq!(prop(&def, "note"), &json!({"name": "note", "type": "text", "optional": true}));
    assert_eq!(prop(&def, "lead"), &json!({"name": "lead", "type": "slot"}));
    assert_eq!(prop(&def, "size"), &json!({"name": "size", "type": {"choice_type": "TileSize"}}));
}

/// The closure spelling of a call is the same data as the call.
#[test]
fn a_closure_lowers_to_what_its_call_does() {
    let body = |handler: proc_macro2::TokenStream| {
        ok(quote! {
            fn A(id: String, rename: Event<(String, String)>, picked: Event<String>, remove: Event<()>) -> Element {
                ui! { Field(on_change = #handler) }
            }
        })["body"][0]["props"]["on_change"]
            .clone()
    };
    for (closure, data) in [
        (quote!(move |v| rename(id, v)), quote!(rename(id, payload))),
        (quote!(move |a, b| rename(b, a)), quote!(rename(payload.1, payload.0))),
        (quote!(move |form| picked(form.id)), quote!(picked(payload.id))),
        (quote!(move |_| remove()), quote!(remove())),
        (quote!(move || save(id)), quote!(save(id))),
        (quote!(move |v| { app::save(v) }), quote!(app::save(payload))),
        (quote!(move || {}), quote!([])),
        (quote!(handler!(picked(payload))), quote!(picked(payload))),
    ] {
        assert_eq!(body(closure.clone()), body(data.clone()), "`{closure}` and `{data}`");
    }
}

/// An event's `is_set()` is a condition; a callback prop's is `if let`,
/// through whose name the event is still called.
#[test]
fn an_events_is_set_is_a_condition() {
    let def = ok(quote! {
        fn A(open: bool, remove: Event<()>, on_close: Option<Rc<dyn Fn()>>) -> Element {
            ui! {
                view {
                    if remove.is_set() { pressable(on_click = remove) }
                    if open.and(remove.is_set()) { pressable(on_click = remove()) }
                    if let Some(close) = on_close { pressable(on_click = close) }
                }
            }
        }
    });
    let kids = &def["body"][0]["children"];
    assert_eq!(kids[0]["if"], json!({"is_set": {"prop": "on_remove"}}));
    assert_eq!(kids[1]["if"], json!({"and": [{"prop": "open"}, {"is_set": {"prop": "on_remove"}}]}));
    assert_eq!(kids[2]["if"], json!({"is_set": {"prop": "on_close"}}));
    for i in 0..3 {
        let event = if i == 2 { "on_close" } else { "on_remove" };
        assert_eq!(kids[i]["then"][0]["props"]["on_click"], json!({"emit": event}));
    }
}

/// What a handler can't hold, and what it says instead. The state actions'
/// spellings are pass 2's, never a function's (D-56).
#[test]
fn handlers_that_are_not_data_are_refused() {
    let refusal = |handler: proc_macro2::TokenStream| {
        let r = refused(quote! {
            fn A(open: bool, tabs: Vec<Tab>, change: Event<bool>, moved: Event<(f32, f32)>, remove: Event<()>) -> Element {
                ui! { Field(on_change = #handler) }
            }
        });
        assert_eq!(r.len(), 1, "{handler}: {r:?}");
        (r[0].1, r[0].2.clone())
    };
    for (handler, kind, says) in [
        (quote!(open.toggle()), ReasonKind::NeedsSignals, "pass 2"),
        (quote!(query.set(payload)), ReasonKind::NeedsSignals, "pass 2"),
        (quote!([remove, open.toggle()]), ReasonKind::NeedsSignals, "pass 2"),
        (quote!(move |v| query.set(v)), ReasonKind::NeedsSignals, "pass 2"),
        (quote!(change.emit(true)), ReasonKind::CodeExpression, "call the event itself: `change(…)`"),
        (quote!(save), ReasonKind::CodeExpression, "write a function's call: `save()`"),
        (quote!(open), ReasonKind::CodeExpression, "a value, not a handler"),
        (quote!(payload), ReasonKind::CodeExpression, "what the event carries"),
        (quote!(change()), ReasonKind::CodeExpression, "carries one value"),
        (quote!(remove(true)), ReasonKind::CodeExpression, "carries nothing"),
        (quote!(moved(1.0)), ReasonKind::CodeExpression, "carries 2 values"),
        (quote!(change(payload.not())), ReasonKind::CodeExpression, "without it"),
        (quote!(change(payload.a.b)), ReasonKind::CodeExpression, "without it"),
        (quote!(change(open.get())), ReasonKind::ReactiveRead, "reads a reactive value once"),
        (quote!([remove, [remove]]), ReasonKind::CodeExpression, "no other list"),
        (quote!([move || remove()]), ReasonKind::CodeExpression, "a closure in a list"),
        (quote!(navigate(route)), ReasonKind::CodeExpression, "route id literal"),
        (quote!(save::<u8>()), ReasonKind::CodeExpression, "by its path"),
        (quote!(if open { remove } else { change }), ReasonKind::CodeExpression, "a handler is an event"),
    ] {
        let (got, message) = refusal(handler.clone());
        assert_eq!(got, kind, "{handler}: {message}");
        assert!(message.contains(says), "{handler}: {message}");
    }
}

/// `handler!` goes around each event value of the `ui!` body, in nodes at any
/// depth and in slots, and nothing else changes.
#[test]
fn the_macro_puts_handler_around_each_event_value() {
    let wrapped = |body: proc_macro2::TokenStream| {
        let mut block: syn::Block = syn::parse2(quote!({ #body })).unwrap();
        crate::action::wrap_handlers(&mut block);
        quote!(#block).to_string().replace(' ', "")
    };
    let out = wrapped(quote! {
        let on_x = a;
        ui! {
            view(gap = 4.0, on_layout = [save(id), close], style = S::root()) {
                if on_change == other { Row(on_change = change(checked.not()), header = ui! { pressable(on_click = remove) }) }
                toggle(on_change = move |v| change(v))
                toggle(on_change = handler!(change))
            }
        }
    });
    assert!(out.contains("leton_x=a;"), "{out}");
    assert!(out.contains("view(gap=4.0,on_layout=handler!([save(id),close]),style=S::root())"), "{out}");
    assert!(out.contains("ifon_change==other{Row(on_change=handler!(change(checked.not())),header=ui!{pressable(on_click=handler!(remove))})}"), "{out}");
    assert!(out.contains("toggle(on_change=move|v|change(v))toggle(on_change=handler!(change))"), "{out}");
}

/// §5.3: slots placed by name, `if let Some(x) = slot`, a component's
/// named slot filled with a `ui!` value, `match` arms by key.
#[test]
fn slots_matches_and_components() {
    let def = ok(quote! {
        fn Card(children: Vec<Element>, leading: Option<Element>, #[prop(default = Size::Md)] size: Size,
                #[prop(tone_group = "category", default = tone::Danger)] tone: ToneRef) -> Element {
            ui! {
                view {
                    if let Some(l) = leading { view { l } }
                    children
                    match size { Size::Sm => { text { "small" } } _ => {} }
                    Panel(header = ui! { text { "Head" } }, tone = tone) { Divider() }
                }
            }
        }
    });
    let kids = &def["body"][0]["children"];
    assert_eq!(kids[0]["if"], json!({"is_set": {"prop": "leading"}}));
    assert_eq!(kids[0]["then"][0]["children"][0]["slot"], "leading");
    assert_eq!(kids[1]["slot"], "children");
    assert_eq!(kids[2]["match"], json!({"prop": "size"}));
    assert_eq!(kids[2]["arms"]["sm"][0]["props"]["content"], json!({"text": "small"}));
    assert_eq!(kids[2]["arms"]["_"], json!([]));
    assert_eq!(kids[3]["c"], "Panel");
    assert_eq!(kids[3]["slots"]["header"][0]["props"]["content"], json!({"text": "Head"}));
    assert_eq!(kids[3]["props"]["tone"], json!({"prop": "tone"}));
    assert_eq!(kids[3]["children"][0]["c"], "Divider");
    assert_eq!(prop(&def, "children")["type"], "children");
    assert_eq!(prop(&def, "leading"), &json!({"name": "leading", "type": "slot", "optional": true}));
    assert_eq!(prop(&def, "tone"), &json!({"name": "tone", "type": {"tone": "category"}, "default": {"tone": "danger"}}));
}

/// A `slot name { … }` fill lowers to the component's `slots`, beside its
/// children; one binding the slot's data has no form in the format yet.
#[test]
fn a_slot_fill_lowers_to_the_components_slots() {
    let def = ok(quote! {
        fn Card() -> Element {
            ui! { Panel() { slot header { text { "Head" } } Divider() } }
        }
    });
    let panel = &def["body"][0];
    assert_eq!(panel["slots"]["header"][0]["props"]["content"], json!({"text": "Head"}));
    assert_eq!(panel["children"].as_array().map(Vec::len), Some(1));
    assert_eq!(panel["children"][0]["c"], "Divider");

    let refusals = refused(quote! {
        fn Card() -> Element {
            ui! { List() { slot row(item) { text { "r" } } } }
        }
    });
    assert_eq!(refusals[0].0, "List.row");
    assert_eq!(refusals[0].1, ReasonKind::Shape);
}

/// REGRESSION: `ui!` unescapes braces only in a literal that has a hole and
/// draws any other as written, but the lowering unescaped both, so the
/// compiled text and the lowered one differed.
#[test]
fn regression_a_literal_with_no_hole_lowers_as_it_is_written() {
    for s in ["No {{subtitle}}", "use { to open", "a { b } c", "{}", "50%"] {
        let l = ok(quote! { fn Hello() -> Element { ui! { text { #s } } } });
        assert_eq!(l["body"][0]["props"]["content"], json!({ "text": s }));
    }
    for s in ["{a}", "x {{ {a.b}", "{a.b.c}", "{f()}", "{v[0]}", "{n:>3}"] {
        assert!(!crate::body::is_verbatim(s), "{s}");
    }
}

/// An f-string becomes a template with `{{`/`}}` escapes kept as text.
#[test]
fn text_templates() {
    let def = ok(quote! {
        fn Hello(name: String) -> Element { ui! { text { "Hi {name}, {{x}}" } } }
    });
    assert_eq!(def["body"][0]["props"]["content"], json!({"template": ["Hi ", {"prop": "name"}, ", {x}"]}));
}

/// G-3: an f-string hole that reads a loop item's field lowers to
/// `{"item", "field"}`, as the field read outside a template does.
#[test]
fn g3_a_template_hole_reads_an_item_field() {
    let def = ok(quote! {
        fn Tabs(tabs: Vec<TabItem>) -> Element {
            ui! { view { for tab in tabs, key = tab.id { text { "Tab {tab.label} ({tab})" } } } }
        }
    });
    assert_eq!(
        def["body"][0]["children"][0]["body"][0]["props"]["content"],
        json!({"template": ["Tab ", {"item": "tab", "field": "label"}, " (", {"item": "tab"}, ")"]})
    );
}

/// G-3: a hole that is neither a name nor `item.field` is refused by
/// name. Before, the lowering built an `Ident` from the hole's text and
/// panicked inside the proc macro on anything that wasn't one.
#[test]
fn g3_a_template_hole_that_is_not_a_read_is_refused_not_a_panic() {
    for hole in ["{tab.label.x}", "{tab.label:>4}", "{f()}", "{type}", "{tab.0}"] {
        let text = format!("x {hole}");
        let r = refused(quote! {
            fn Tabs(tabs: Vec<TabItem>) -> Element {
                ui! { view { for tab in tabs, key = tab.id { text { #text } } } }
            }
        });
        assert!(
            r.iter().any(|(at, k, m)| at == "text" && *k == ReasonKind::CodeExpression && m.contains("the f-string hole")),
            "{hole}: {r:?}"
        );
    }
    // A field of something that isn't a loop item is the field read's own refusal.
    let r = refused(quote! { fn A(name: String) -> Element { ui! { text { "{name.len}" } } } });
    assert!(r[0].2.contains("only a loop item's field can be read"), "{r:?}");
}

/// `not_data::NOT_DATA` and the refused primitives are the manifest's
/// not-data props and refused primitives, exactly.
#[test]
fn not_data_table_matches_the_manifest() {
    use design_manifest::{Data, Reason as M};
    let manifest = design_manifest::generate();
    let kind = |r: M| match r {
        M::Handle => ReasonKind::Handle,
        M::ClosureChild => ReasonKind::ClosureChild,
        M::CodeExpression => ReasonKind::CodeExpression,
        M::EventReturnsValue => ReasonKind::EventReturnsValue,
        M::BorrowedEvent => ReasonKind::BorrowedEvent,
        M::GenericType => ReasonKind::GenericType,
    };
    let mut from_manifest = Vec::new();
    for p in manifest.primitives.iter().filter(|p| p.tag && p.allowed()) {
        for prop in &p.props {
            if let Data::No { reason, .. } = &prop.data {
                if prop.name != "ref" {
                    from_manifest.push((p.name.clone(), prop.name.clone(), kind(*reason)));
                }
            }
        }
    }
    let mut table: Vec<(String, String, ReasonKind)> =
        crate::not_data::NOT_DATA.iter().map(|(p, n, k, _)| (p.to_string(), n.to_string(), *k)).collect();
    from_manifest.sort_by(|a, b| (&a.0, &a.1).cmp(&(&b.0, &b.1)));
    table.sort_by(|a, b| (&a.0, &a.1).cmp(&(&b.0, &b.1)));
    assert_eq!(table, from_manifest, "update not_data::NOT_DATA from the manifest");

    let mut refused: Vec<&str> = manifest.primitives.iter().filter(|p| p.tag && !p.allowed()).map(|p| p.name.as_str()).collect();
    refused.sort();
    let mut ours: Vec<&str> = crate::not_data::REFUSED_PRIMITIVES.iter().map(|(p, ..)| *p).collect();
    ours.sort();
    assert_eq!(ours, refused);
    let mut untagged: Vec<&str> = manifest.primitives.iter().filter(|p| !p.tag).map(|p| p.name.as_str()).collect();
    untagged.retain(|p| !crate::not_data::UNTAGGED_PRIMITIVES.contains(p));
    assert!(untagged.is_empty(), "untagged primitives missing from UNTAGGED_PRIMITIVES: {untagged:?}");
}

/// Regression: reason messages quoted code with `TokenStream::to_string`,
/// which spaces differently under rustc (`stub_view()`) and under
/// proc_macro2's fallback (`stub_view ()`), so a scanned catalog never
/// matched the compiled one. The rendering is now one fixed spacing.
#[test]
fn regression_quoted_code_renders_the_same_under_both_token_streams() {
    let cases: &[(proc_macro2::TokenStream, &str)] = &[
        (quote! { stub_view() }, "stub_view()"),
        (quote! { String::new }, "String::new"),
        (quote! { n * 2.0 }, "n * 2.0"),
        (quote! { move || ui! { view() } }, "move || ui! { view() }"),
        (quote! { a == !b && xs[0].len() > -1 }, "a == !b && xs[0].len() > -1"),
        (quote! { (e, f) }, "(e, f)"),
        (quote! { |e: &PasteEvent| f(e) }, "| e: &PasteEvent | f(e)"),
        (quote! { vec![1, 2] }, "vec![1, 2]"),
    ];
    for (ts, want) in cases {
        assert_eq!(crate::value::tokens(ts), *want);
        // The same text, re-lexed by the fallback, renders the same.
        let relexed: proc_macro2::TokenStream = want.parse().unwrap();
        assert_eq!(crate::value::tokens(&relexed), *want);
    }
}

/// Choice keys are snake case wherever a choice is a prop or axis key (a
/// default, a component node's prop, an axis binding, a match arm, an
/// `eq` operand), and the variant name on a primitive's own enum prop,
/// also through a `select`'s branches.
#[test]
fn choice_keys_are_snake_except_on_a_primitive_enum_prop() {
    let def = ok(quote! {
        fn Tabs(#[prop(default = TabSize::TextRight)] size: TabSize, active: TabKey, compact: bool) -> Element {
            ui! {
                pressable(
                    a11y_role = Role::Tab,
                    a11y_hidden = active.eq(TabKey::Home),
                    live_region = compact.select(LiveRegion::Polite, LiveRegion::Assertive),
                    style = TabsStyles::tab().size(TabSize::Md),
                ) {
                    Badge(tone = BadgeTone::DangerZone)
                    match size { TabSize::TextRight => { text { "r" } } _ => {} }
                }
            }
        }
    });
    let root = &def["body"][0];
    assert_eq!(prop(&def, "size")["default"], json!({"choice": "text_right"}));
    assert_eq!(root["props"]["a11y_role"], json!({"choice": "Tab"}));
    assert_eq!(root["props"]["a11y_hidden"], json!({"eq": [{"prop": "active"}, {"choice": "home"}]}));
    assert_eq!(root["props"]["live_region"], json!({"select": [{"prop": "compact"}, {"choice": "Polite"}, {"choice": "Assertive"}]}));
    assert_eq!(root["props"]["style"]["axes"]["size"], json!({"choice": "md"}));
    assert_eq!(root["children"][0]["props"]["tone"], json!({"choice": "danger_zone"}));
    assert!(root["children"][1]["arms"].get("text_right").is_some(), "{}", root["children"][1]);
}

/// A variant whose key doesn't read back as the variant
/// (`pascal_case(snake_case(v)) != v`) has no choice key: a default, a
/// value and a match arm naming one are refused with the reason.
#[test]
fn a_variant_without_a_choice_key_is_refused() {
    let r = refused(quote! {
        fn Odd(#[prop(default = Mode::Two_Words)] mode: Mode) -> Element {
            ui! {
                view(style = OddStyles::root().mode(Mode::Three_Words)) {
                    match mode { Mode::Four_Words => { text { "4" } } _ => {} }
                }
            }
        }
    });
    let kinds: Vec<_> = r.iter().map(|(at, k, _)| (at.as_str(), *k)).collect();
    assert_eq!(
        kinds,
        [("mode", ReasonKind::ChoiceNotEnumerable), ("view.style", ReasonKind::ChoiceNotEnumerable), ("match", ReasonKind::ChoiceNotEnumerable)],
        "{r:?}"
    );
    assert!(r[0].2.contains("`Two_Words` has no choice key"), "{}", r[0].2);
}

/// The props and body of a component whose one node carries `value` as a
/// component prop, so any expression can be read back.
fn expr_of(value: proc_macro2::TokenStream) -> Result<Json, Vec<(ReasonKind, String)>> {
    let lowered = lower(quote! {
        fn A(checked: bool, compact: bool, mode: Mode, title: Option<String>, label: String, count: i32,
             names: Vec<String>, #[prop(reactive)] tags: Vec<String>, tabs: Vec<TabItem>,
             #[prop(static)] fixed: bool, #[prop(static)] kind: Mode, #[prop(required)] note: Option<String>,
             leading: Option<Element>) -> Element {
            ui! { view { for tab in tabs, key = tab.id { Probe(value = #value) } } }
        }
    });
    match lowered {
        Ok(l) => Ok(l.definition["body"][0]["children"][0]["body"][0]["props"]["value"].clone()),
        Err(r) => Err(r.into_iter().map(|r| (r.kind, r.message)).collect()),
    }
}

/// D-39's table: each combinator lowers to its 5.6 form, operands in
/// order, and a chain nests.
#[test]
fn t18_each_combinator_lowers_to_its_form() {
    let checked = json!({"prop": "checked"});
    for (rust, want) in [
        (quote! { checked.not() }, json!({"not": checked})),
        (quote! { checked.and(compact) }, json!({"and": [checked, {"prop": "compact"}]})),
        (quote! { checked.or(true) }, json!({"or": [checked, {"bool": true}]})),
        (quote! { mode.eq(Mode::Compact) }, json!({"eq": [{"prop": "mode"}, {"choice": "compact"}]})),
        (quote! { label.eq(tab.label) }, json!({"eq": [{"prop": "label"}, {"item": "tab", "field": "label"}]})),
        (quote! { count.ne(3) }, json!({"ne": [{"prop": "count"}, {"number": 3}]})),
        (quote! { title.is_some() }, json!({"is_set": {"prop": "title"}})),
        (quote! { title.is_some().not() }, json!({"not": {"is_set": {"prop": "title"}}})),
        (quote! { label.is_empty() }, json!({"is_empty": {"prop": "label"}})),
        (quote! { tags.is_empty() }, json!({"is_empty": {"prop": "tags"}})),
        (quote! { compact.select(8.0, 12.0) }, json!({"select": [{"prop": "compact"}, {"number": 8}, {"number": 12}]})),
        (
            quote! { compact.not().and(checked).and(count.eq(1)) },
            json!({"and": [{"and": [{"not": {"prop": "compact"}}, checked]}, {"eq": [{"prop": "count"}, {"number": 1}]}]}),
        ),
    ] {
        assert_eq!(expr_of(rust.clone()), Ok(want), "{rust}");
    }
}

/// On plain values (a static or required prop, a loop item, a list prop,
/// a slot) the spelling is plain Rust, and writes the same JSON.
#[test]
fn plain_values_take_the_plain_operators() {
    let fixed = json!({"prop": "fixed"});
    let id = json!({"item": "tab", "field": "id"});
    for (rust, want) in [
        (quote! { !fixed }, json!({"not": fixed})),
        (quote! { fixed && tab.on }, json!({"and": [fixed, {"item": "tab", "field": "on"}]})),
        (quote! { kind == Mode::Compact || fixed }, json!({"or": [{"eq": [{"prop": "kind"}, {"choice": "compact"}]}, fixed]})),
        (quote! { tab.id != tab.label }, json!({"ne": [id, {"item": "tab", "field": "label"}]})),
        (quote! { if fixed { 1 } else { 2 } }, json!({"select": [fixed, {"number": 1}, {"number": 2}]})),
        // Whichever side a plain condition picks may be a handle.
        (quote! { if fixed { label } else { label } }, json!({"select": [fixed, {"prop": "label"}, {"prop": "label"}]})),
        (quote! { note.is_some() }, json!({"is_set": {"prop": "note"}})),
        (quote! { !names.is_empty() }, json!({"not": {"is_empty": {"prop": "names"}}})),
        (quote! { leading.is_some() }, json!({"is_set": {"prop": "leading"}})),
        // A copy of an item is the item.
        (quote! { tab.id.clone() }, id.clone()),
        (quote! { tab.clone() }, json!({"item": "tab"})),
        (quote! { label.eq(tab.id.clone()) }, json!({"eq": [{"prop": "label"}, id]})),
    ] {
        assert_eq!(expr_of(rust.clone()), Ok(want), "{rust}");
    }
}

/// D-39: a read, an operator or another method on a handle is
/// `reactive_read`, once per expression, with the combinator written out.
#[test]
fn t18_a_read_or_operator_on_a_handle_is_refused_with_the_combinator() {
    for (rust, says) in [
        (quote! { checked.get() }, "pass `checked` itself"),
        (quote! { label.clone() }, "pass `label` itself"),
        (quote! { !checked }, "`checked.not()`"),
        (quote! { !compact && checked }, "`compact.not().and(checked)`"),
        (quote! { !(compact && checked) }, "`compact.and(checked).not()`"),
        (quote! { mode == Mode::Compact }, "`mode.eq(Mode::Compact)`"),
        // Only one side is a handle, so it is the receiver.
        (quote! { tab.id == label }, "`label.eq(tab.id)`"),
        (quote! { tab.id.eq(label) }, "`label.eq(tab.id)`"),
        (quote! { count.get() != 3 }, "`count.ne(3)`"),
        (quote! { title.is_none() }, "`title.is_some().not()`"),
        (quote! { title.get().is_none() }, "`title.is_some().not()`"),
        (quote! { if compact { 1 } else { 2 } }, "`compact.select(1, 2)`"),
        (quote! { if fixed && checked { 1 } else { 2 } }, "`checked.and(fixed).select(1, 2)`"),
        (quote! { label.len() }, "`.select(a, b)`"),
        (quote! { label.map(|l| l.len()) }, "the combinators"),
        (quote! { count > 3 }, "pass 2"),
    ] {
        let r = expr_of(rust.clone()).expect_err(&format!("{rust} is refused"));
        assert_eq!(r.len(), 1, "one refusal for {rust}: {r:?}");
        assert_eq!(r[0].0, ReasonKind::ReactiveRead, "{rust}: {r:?}");
        assert!(r[0].1.contains(says), "{rust}: {}", r[0].1);
    }
}

/// On plain values the refusal stays the ordinary one, and says the plain
/// spelling. `.is_none()` has no form of its own.
#[test]
fn a_combinator_or_is_none_on_a_plain_value_is_code() {
    for (rust, says) in [
        (quote! { fixed.not() }, "`!fixed`"),
        (quote! { tab.id.eq(tab.label) }, "`tab.id == tab.label`"),
        (quote! { fixed.select(1, 2) }, "`if fixed { 1 } else { 2 }`"),
        (quote! { note.is_none() }, "`!note.is_some()`"),
        (quote! { tab.id.len() }, "`.len()`"),
        // Only a loop item is copied by name.
        (quote! { note.clone() }, "`.clone()`"),
    ] {
        let r = expr_of(rust.clone()).expect_err(&format!("{rust} is refused"));
        assert_eq!(r.len(), 1, "one refusal for {rust}: {r:?}");
        assert_eq!(r[0].0, ReasonKind::CodeExpression, "{rust}: {r:?}");
        assert!(r[0].1.contains(says), "{rust}: {}", r[0].1);
    }
}

/// `x` of `if let Some(x) = handle` is a handle, and a `let` of one is one.
#[test]
fn a_binding_of_a_handle_is_a_handle() {
    let r = refused(quote! {
        fn A(title: Option<String>, checked: bool) -> Element {
            let off = checked.not();
            let on = !off;
            ui! { view { if let Some(x) = title { Probe(a = x == "y", b = x.eq("y")) } } }
        }
    });
    let got: Vec<(&str, ReasonKind)> = r.iter().map(|(a, k, _)| (a.as_str(), *k)).collect();
    assert_eq!(got, [("on", ReasonKind::ReactiveRead), ("Probe.a", ReasonKind::ReactiveRead)], "{r:?}");
    assert!(r[0].2.contains("`off.not()`"), "{}", r[0].2);
}

/// D-38: the primitive props a handle is refused on are the ones the
/// framework manifest flags `set_once`; every other takes one.
#[test]
fn t18_set_once_refusals_match_the_manifest() {
    let manifest = design_manifest::generate();
    let mut set_once = 0;
    for p in manifest.primitives.iter().filter(|p| p.tag && p.allowed()) {
        let tag = quote::format_ident!("{}", p.name);
        for prop in &p.props {
            let skip = matches!(prop.data, design_manifest::Data::No { .. })
                || prop.name.starts_with("on_")
                || matches!(prop.name.as_str(), "ref" | "children" | "style");
            if skip {
                continue;
            }
            let name: syn::Ident = syn::parse_str(&prop.name).unwrap_or_else(|_| quote::format_ident!("r#{}", prop.name));
            let kinds = |attr: proc_macro2::TokenStream| match lower(quote! {
                fn A(#attr x: Probe) -> Element { ui! { #tag(#name = x) } }
            }) {
                Ok(_) => vec![],
                Err(r) => r.into_iter().map(|r| (r.kind, r.message)).collect::<Vec<_>>(),
            };
            let got = kinds(quote! {});
            if prop.set_once {
                set_once += 1;
                assert!(
                    matches!(got.as_slice(), [(ReasonKind::SetOnceReactive, m)] if m.contains("#[prop(static)]")),
                    "{}.{}: {got:?}",
                    p.name,
                    prop.name
                );
            } else {
                assert!(got.is_empty(), "{}.{} takes a handle: {got:?}", p.name, prop.name);
            }
            // A static prop is a plain value, which every setter takes.
            assert!(kinds(quote! { #[prop(static)] }).is_empty(), "{}.{}", p.name, prop.name);
        }
    }
    assert!(set_once >= 10, "the manifest lists its set-once props: {set_once}");
}

/// A `.set` binding reads its axis from a `select`'s branches.
#[test]
fn a_set_binding_takes_a_select() {
    let def = ok(quote! {
        fn Chip(compact: bool) -> Element {
            ui! { view(style = ChipStyles::root().set(compact.select(ChipSize::Sm, ChipSize::Md)).selected(compact.not())) }
        }
    });
    assert_eq!(
        def["body"][0]["props"]["style"]["axes"],
        json!({"size": {"select": [{"prop": "compact"}, {"choice": "sm"}, {"choice": "md"}]}, "selected": {"not": {"prop": "compact"}}})
    );
    // An axis named like one of `SlotStyle`'s own methods has no setter.
    let r = refused(quote! { fn A(on: bool) -> Element { ui! { view(style = AStyles::root().sheet(on)) } } });
    assert_eq!(r[0].1, ReasonKind::SheetNotData);
}

/// #4239: an optional `test_id` prop on a primitive is the prop, unset by
/// default, in both spellings of the parameter.
#[test]
fn bug_4239_an_optional_test_id_prop_lowers() {
    for ty in [quote!(Option<&'static str>), quote!(Option<String>)] {
        let def = ok(quote! {
            pub fn Tile(#[prop(static)] test_id: #ty) -> Element {
                ui! { view(test_id = test_id) }
            }
        });
        assert_eq!(prop(&def, "test_id"), &json!({"name": "test_id", "type": "text", "optional": true}));
        assert_eq!(def["body"][0]["props"]["test_id"], json!({"prop": "test_id"}));
    }
    // A primitive reads its id once, so a handle on one is refused.
    let live = kinds(quote! {
        pub fn Tile(test_id: Option<String>) -> Element { ui! { view(test_id = test_id) } }
    });
    assert_eq!(live, [ReasonKind::SetOnceReactive]);
}

/// #4242: a flag constant is a value of the definition, the list of its
/// flags, and a `|` of constants is their union (codegen writes one that
/// way). It was refused as `code_expression`.
#[test]
fn regression_safe_area_constant_refused_as_code_expression() {
    let flags = |expr: proc_macro2::TokenStream| {
        let def = ok(quote! { fn A() -> Element { ui! { view(safe_area = #expr) } } });
        def["body"][0]["props"]["safe_area"].clone()
    };
    let list = |names: &[&str]| json!({ "list": names.iter().map(|n| json!({ "choice": n })).collect::<Vec<_>>() });
    assert_eq!(flags(quote!(SafeAreaSides::BOTTOM)), list(&["BOTTOM"]));
    assert_eq!(flags(quote!(runtime_core::SafeAreaSides::TOP | SafeAreaSides::BOTTOM)), list(&["TOP", "BOTTOM"]));
    assert_eq!(flags(quote!(SafeAreaSides::HORIZONTAL)), list(&["RIGHT", "LEFT"]));
    assert_eq!(flags(quote!(SafeAreaSides::VERTICAL | SafeAreaSides::TOP)), list(&["TOP", "BOTTOM"]));
    assert_eq!(flags(quote!(SafeAreaSides::ALL)), list(&["TOP", "RIGHT", "BOTTOM", "LEFT"]));
    let traits = ok(quote! { fn A() -> Element { ui! { view(a11y_traits = AccessibilityTraits::SELECTED) } } });
    assert_eq!(traits["body"][0]["props"]["a11y_traits"], list(&["SELECTED"]));
    // The empty set has no spelling codegen can write back, and a constant
    // of another type is still code.
    for expr in [quote!(SafeAreaSides::NONE), quote!(SafeAreaSides::BOTTOM | OTHER), quote!(Sides::BOTTOM)] {
        let r = kinds(quote! { fn A() -> Element { ui! { view(safe_area = #expr) } } });
        assert_eq!(r, [ReasonKind::CodeExpression], "{expr}");
    }
}

/// The flag table is the framework manifest's flags.
#[test]
fn flag_constants_match_the_manifest() {
    let manifest = design_manifest::generate();
    for (ty, flags) in crate::value::FLAG_TYPES {
        let Some(design_manifest::TypeSchema::Flags { flags: listed }) = manifest.types.get(*ty) else { panic!("{ty}") };
        assert_eq!(flags.to_vec(), listed.iter().map(String::as_str).collect::<Vec<_>>(), "{ty}");
    }
}

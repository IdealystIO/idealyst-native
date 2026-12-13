//! The layout kit's regions in previews: a `Slot` is a lazy region and an
//! `OptionalSlot` an optional one, and a region filled with content
//! (`Preview::render_filled`) is what the layout builds. Overlays (idea-ui's
//! and the kit's) preview closed or held open, with their content as
//! regions. A component's restyle slots are catalog data (a previews build
//! is a catalog build).
//!
//!   cargo test -p idea-ui-layout --features previews --test previews

#![cfg(feature = "previews")]

use std::cell::Cell;
use std::rc::Rc;

use idea_ui_layout::{OptionalSlot, Slot};
use runtime_core::previews::{Control, ControlValue, PropControl};
use runtime_core::{ui, Element};

#[test]
fn slots_are_regions_a_model_fills_with_its_content() {
    assert_eq!(Slot::control(), Control::Element { lazy: true });
    assert!(matches!(OptionalSlot::control(), Control::Optional { inner, .. } if *inner == Control::Element { lazy: true }));

    let built = Rc::new(Cell::new(0));
    let counter = built.clone();
    let build: Rc<dyn Fn() -> Element> = Rc::new(move || {
        counter.set(counter.get() + 1);
        ui! { text { "Body" } }
    });
    let slot = Slot::from_region(build.clone()).expect("a slot takes a region");
    slot.build();
    slot.build();
    assert_eq!(built.get(), 2, "a lazy region is the builder itself: built each time the layout mounts it");
    let optional = OptionalSlot::from_region(build).expect("so does an optional one");
    assert!(optional.is_set());

    assert_eq!(OptionalSlot::default().to_value(), ControlValue::Optional(None));
    let text = ControlValue::Text("Hi".into());
    assert_eq!(Slot::value_code(&text).as_deref(), Some("move || ui! { text { \"Hi\" } }"));
    assert!(OptionalSlot::from_value(&ControlValue::Optional(Some(Box::new(text)))).is_some_and(|s| s.is_set()));
}

/// A header's actions and a trail's crumbs are lists of records: each
/// entry edited part by part, read back the same, and written as the
/// builder chain an author would write.
#[test]
fn actions_and_crumbs_are_lists_of_records() {
    use idea_ui::Crumb;
    use idea_ui_layout::Action;

    assert!(matches!(Vec::<Action>::control(), Control::List { item } if matches!(*item, Control::Group(_))));
    let actions = vec![Action::new("Save", Rc::new(|| {})).primary(), Action::new("Share", Rc::new(|| {})).keep_on_phone()];
    let value = actions.to_value();
    let back = Vec::<Action>::from_value(&value).expect("the list reads back");
    assert_eq!(back.to_value(), value);
    assert_eq!(
        Vec::<Action>::value_code(&value).as_deref(),
        Some("vec![Action::new(\"Save\", Rc::new(|| {})).primary(), Action::new(\"Share\", Rc::new(|| {})).keep_on_phone()]")
    );
    assert!(Vec::<Action>::imports(&value).contains(&"idea_ui_layout::Action".to_string()));

    let crumbs = vec![Crumb::linked("Projects", Rc::new(|| {})), Crumb::new("North Ramp")];
    let value = crumbs.to_value();
    assert_eq!(Vec::<Crumb>::from_value(&value).map(|c| c.to_value()), Some(value.clone()));
    assert_eq!(
        Vec::<Crumb>::value_code(&value).as_deref(),
        Some("vec![Crumb::linked(\"Projects\", Rc::new(|| {})), Crumb::new(\"North Ramp\")]")
    );
}

/// A page's variant is a choice: a design model picks the content, table or
/// blank page as data. Without a control the field kept its default, so a
/// model could only ever build a `Content` page.
#[test]
fn regression_a_pages_variant_is_a_choice() {
    use idea_ui_layout::{PageProps, PageVariant};
    assert_eq!(PageVariant::control(), Control::Choice(vec!["Content".into(), "Table".into(), "Blank".into()]));
    let preview = Preview::of::<PageProps>();
    let variant = preview.fields.iter().find(|f| f.name == "variant").expect("Page's variant has a control");
    assert_eq!(variant.default, ControlValue::Choice("Content".into()));
}

// ---------------------------------------------------------------------------
// Overlays
// ---------------------------------------------------------------------------

use idea_ui::{install_idea_theme, light_theme, HoverCardContent, MenuProps, ModalContent, ModalProps, ModalSection};
use idea_ui_layout::DialogProps;
use runtime_core::previews::{Fill, Preview};
use runtime_core::{viewport_size, ViewportSize};

/// Every live root's tree, joined: an open overlay's portal is a root of
/// its own.
fn screen(h: &host_mock::Harness) -> String {
    h.live_roots().into_iter().map(|r| h.live_tree(r)).collect::<Vec<_>>().join("\n")
}

/// Mount what `render` builds from `P`'s preview at desktop width, as a
/// design model's preview host does, and return what the screen shows.
fn rendered<P: runtime_core::previews::PreviewProps>(render: impl FnOnce(&Preview) -> Element) -> String {
    host_mock::pump::install_scheduler();
    let h = host_mock::Harness::new();
    let tree = h.world.enter(|| {
        install_idea_theme(light_theme());
        viewport_size().set(ViewportSize::new(1024.0, 800.0));
        render(&Preview::of::<P>())
    });
    let _r = h.mount(tree);
    h.flush();
    for _ in 0..4 {
        host_mock::pump::pump_timers();
        h.flush();
    }
    screen(&h)
}

fn index(preview: &Preview, name: &str) -> usize {
    preview.fields.iter().position(|f| f.name == name).unwrap_or_else(|| panic!("no `{name}` control"))
}

fn region(label: &'static str) -> Fill {
    Fill::Region(Rc::new(move || ui! { text { label } }))
}

/// A modal previews closed, or held open by its `open` value, with its
/// body, header and footer filled as regions. Overlays used to have no
/// preview at all: their content builders had no control.
#[test]
fn a_modal_previews_closed_or_held_open_with_its_regions() {
    assert_eq!(ModalContent::control(), Control::Element { lazy: true });
    assert!(matches!(ModalSection::control(), Control::Optional { inner, .. } if *inner == Control::Element { lazy: true }));
    assert_eq!(HoverCardContent::control(), Control::Element { lazy: true });

    let fills = |p: &Preview| {
        vec![(index(p, "content"), region("BODY")), (index(p, "header"), region("HEAD")), (index(p, "footer"), region("FOOT"))]
    };
    let closed = rendered::<ModalProps>(|p| p.render_filled(&p.initial_values(), &fills(p)));
    assert!(!closed.contains("BODY"), "closed by default:\n{closed}");

    let open = rendered::<ModalProps>(|p| {
        let mut values = p.initial_values();
        values[index(p, "open")] = ControlValue::Bool(true);
        p.render_filled(&values, &fills(p))
    });
    for part in ["BODY", "HEAD", "FOOT"] {
        assert!(open.contains(part), "held open shows {part}:\n{open}");
    }

    // Held open by state a model owns: the `open` prop follows it.
    let by_state = rendered::<ModalProps>(|p| {
        // A reactive prop only follows state, so the model makes it.
        let open = runtime_core::previews::State::new(runtime_core::signal(true));
        let mut fills = fills(p);
        fills.push((index(p, "open"), Fill::Bound(open)));
        p.render_filled(&p.initial_values(), &fills)
    });
    assert!(by_state.contains("BODY"), "open while the bound state is true:\n{by_state}");

    // The docs page's text value builds the same body.
    let text = rendered::<ModalProps>(|p| {
        let mut values = p.initial_values();
        values[index(p, "open")] = ControlValue::Bool(true);
        values[index(p, "content")] = ControlValue::Text("TYPED".into());
        p.render(&values)
    });
    assert!(text.contains("TYPED"), "{text}");
}

/// A menu previews open: a closed menu is one its host doesn't mount, so
/// its preview starts against a stand-in anchor, with its rows as its
/// children region; a design model anchors it to its trigger instead. A
/// popover, which renders nothing without a target, previews closed or
/// held open.
#[test]
fn anchored_overlays_preview_held_open_by_their_anchor() {
    use idea_ui::PopoverProps;

    let open = rendered::<MenuProps>(|p| {
        assert_eq!(p.fields[index(p, "target")].initial, ControlValue::Optional(Some(Box::new(ControlValue::Anchor))));
        p.render_filled(&p.initial_values(), &[(index(p, "children"), region("ROW"))])
    });
    assert!(open.contains("ROW"), "a menu's preview is open:\n{open}");

    let anchored = rendered::<MenuProps>(|p| {
        let trigger = runtime_core::previews::preview_anchor();
        p.render_filled(&p.initial_values(), &[(index(p, "target"), Fill::Anchor(trigger)), (index(p, "children"), region("ROW"))])
    });
    assert!(anchored.contains("ROW"), "a model's trigger opens it:\n{anchored}");

    let closed = rendered::<PopoverProps>(|p| p.render_filled(&p.initial_values(), &[(index(p, "children"), region("BODY"))]));
    assert!(!closed.contains("BODY"), "a popover is closed by default:\n{closed}");
    let open = rendered::<PopoverProps>(|p| {
        let mut values = p.initial_values();
        values[index(p, "target")] = ControlValue::Optional(Some(Box::new(ControlValue::Anchor)));
        p.render_filled(&values, &[(index(p, "children"), region("BODY"))])
    });
    assert!(open.contains("BODY"), "held open against the stand-in:\n{open}");
}

/// The kit's `Dialog` is a modal underneath: held open, it shows its
/// title, body and footer.
#[test]
fn a_dialog_previews_held_open_with_its_body_and_footer() {
    let open = rendered::<DialogProps>(|p| {
        let mut values = p.initial_values();
        values[index(p, "open")] = ControlValue::Bool(true);
        values[index(p, "title")] = ControlValue::Text("TITLE".into());
        p.render_filled(&values, &[(index(p, "body"), region("BODY")), (index(p, "footer"), region("FOOT"))])
    });
    for part in ["TITLE", "BODY", "FOOT"] {
        assert!(open.contains(part), "held open shows {part}:\n{open}");
    }
}

// ---------------------------------------------------------------------------
// Restyle slots
// ---------------------------------------------------------------------------

/// A component's restyle slots are catalog data: idea-ui's `Button` is
/// found from its props to its `component_styles!`, whose slots list the
/// properties they draw, and every property says what kind of value a
/// token restyle must have.
#[test]
fn a_components_restyle_slots_are_found_from_its_props() {
    let cat = runtime_core::__mcp::ResolvedCatalog::build();
    let button = cat
        .entries()
        .iter()
        .find(|e| e.name == "Button" && e.module_path.starts_with("idea_ui::"))
        .expect("idea-ui's Button is in the catalog");
    let styles = cat.component_styles_of(button).expect("Button has restyle slots");
    assert_eq!((styles.name, styles.styles, styles.slot_styles), ("Button", "ButtonStyles", "ButtonSlotStyles"));
    assert_eq!(styles.vocabulary, "IdeaThemeRef");
    let slots: Vec<&str> = styles.slots.iter().map(|s| s.name).collect();
    assert_eq!(slots, ["root", "label", "icon"]);
    let root = &styles.slots[0];
    // Its colours come from an `extend` hook (per tone), so they are not
    // among the properties its sheet sets.
    assert!(root.properties.contains(&"padding_top"), "{:?}", root.properties);
    assert!(styles.axes.iter().any(|a| a.name == "variant" && a.type_name == "ButtonVariant"), "{:?}", styles.axes);

    let kind = |name: &str| cat.style_properties().iter().find(|p| p.name == name).map(|p| p.value_type);
    assert_eq!(kind("background"), Some("Color"));
    assert_eq!(kind("padding_top"), Some("Length"));
    // A token's `value_type` is what a restyle checks against a property's.
    let token = cat.style_tokens().iter().find(|t| t.vocabulary == "IdeaThemeRef" && t.value_type == "Color");
    assert_eq!(token.map(|t| t.value_type), kind("background"));
}

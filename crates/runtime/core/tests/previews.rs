//! Component previews (`previews` feature): the `PropControl` built-ins,
//! the per-field control dispatch the macros emit, `#[prop(example = …)]`,
//! `#[prop_control]` on an app type, the children placeholder, and the
//! preview symbol recorded in the catalog.
//!
//!   cargo test -p runtime-core --features previews --test previews
//!
//! Props are arena handles, so a test that builds a value or a preview runs
//! in `__with_fresh_world`, as the docs page does inside a component's build.
//!
//! The symbol itself is linked through an `extern "Rust"` block generated
//! from the catalog; that path is exercised by docs-app's tests, which
//! link idea-ui's components by their recorded symbols.

#![cfg(feature = "previews")]

use std::cell::RefCell;
use std::rc::Rc;

use runtime_core::previews::{Control, ControlValue, Fill, Preview, PropControl};
use runtime_core::{component, prop_control, props, ui, Element, Reactive, Signal, VariantEnum};

thread_local! {
    static SEEN: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

fn record(s: String) {
    SEEN.with(|v| v.borrow_mut().push(s));
}

fn take() -> Vec<String> {
    SEEN.with(|v| std::mem::take(&mut *v.borrow_mut()))
}

/// An axis-style enum with no `PropControl` of its own: previews fall back
/// to a choice over `all_variants`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Size {
    Sm,
    #[default]
    Md,
    Lg,
}

impl VariantEnum for Size {
    fn as_variant_str(self) -> &'static str {
        match self {
            Size::Sm => "sm",
            Size::Md => "md",
            Size::Lg => "lg",
        }
    }
    fn all_variants() -> &'static [Self] {
        &[Size::Sm, Size::Md, Size::Lg]
    }
}

/// An app type with its own control.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Rating(pub u8);

#[prop_control]
impl runtime_core::previews::PropControl for Rating {
    fn control() -> Control {
        Control::Number { min: Some(0.0), max: Some(5.0), step: 1.0, integer: true }
    }
    fn to_value(&self) -> ControlValue {
        ControlValue::Number(self.0 as f64)
    }
    fn from_value(value: &ControlValue) -> Option<Self> {
        match value {
            ControlValue::Number(n) => Some(Rating(*n as u8)),
            _ => None,
        }
    }
}

/// An axis enum that ALSO has its own control: the `PropControl` impl
/// must win over the `VariantEnum` fallback, bare or `Reactive`-wrapped.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Level(pub u8);

impl VariantEnum for Level {
    fn as_variant_str(self) -> &'static str {
        "level"
    }
    fn all_variants() -> &'static [Self] {
        &[Level(0)]
    }
}

#[prop_control]
impl runtime_core::previews::PropControl for Level {
    fn control() -> Control {
        Control::Number { min: Some(0.0), max: Some(9.0), step: 1.0, integer: true }
    }
    fn to_value(&self) -> ControlValue {
        ControlValue::Number(self.0 as f64)
    }
    fn from_value(value: &ControlValue) -> Option<Self> {
        match value {
            ControlValue::Number(n) => Some(Level(*n as u8)),
            _ => None,
        }
    }
}

/// Props written by hand — no `#[props]`, so no `PreviewProps`.
#[derive(Default)]
pub struct HandProps {
    pub note: String,
}

#[component]
fn Hand(props: HandProps) -> Element {
    record(format!("hand note={:?}", props.note));
    ui! { view() }
}

/// A type nothing knows how to edit.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Opaque(pub u32);

#[component]
fn Badge(
    #[prop(example = "New")] label: String,
    #[prop(default = 3)] count: i32,
    size: Size,
    rating: Rating,
    opaque: Opaque,
    #[prop(static)] on_press: Option<Rc<dyn Fn()>>,
) -> Element {
    let _ = (opaque, on_press);
    record(format!(
        "label={} count={} size={:?} rating={:?}",
        label.get(),
        count.get(),
        size.get(),
        rating.get()
    ));
    ui! { view() }
}

#[props]
#[derive(Default)]
pub struct PanelProps {
    #[prop(example = "Settings")]
    pub title: String,
    pub open: bool,
    pub children: Vec<Element>,
}

#[component]
fn Panel(props: PanelProps) -> Element {
    record(format!("title={} open={} children={}", props.title.get(), props.open.get(), props.children.len()));
    ui! { view() }
}

#[component]
fn Toggle(value: Signal<bool>) -> Element {
    record(format!("value={}", value.get()));
    ui! { view() }
}

/// What `#[component]`'s exported preview fn returns: the expression it
/// emits, with every probe trait in scope as it has them — so the
/// specialization order under test is the real one.
macro_rules! preview_of {
    ($tag:ty) => {{
        #[allow(unused_imports)]
        use runtime_core::previews::__probe::{ViaBuildElement as _, ViaPreviewProps as _};
        (&&runtime_core::previews::__probe::PropsProbe::<$tag>::new()).__preview()
    }};
}

/// The per-field dispatch `#[props]` emits, likewise verbatim.
macro_rules! adapter_of {
    ($ty:ty) => {{
        #[allow(unused_imports)]
        use runtime_core::previews::__probe::{
            ViaNone as _, ViaPropControl as _, ViaReactiveVariant as _, ViaVariant as _,
        };
        (&&&&runtime_core::previews::__probe::Probe::<$ty>::new()).__adapter()
    }};
}

fn field<'a>(preview: &'a Preview, name: &str) -> &'a runtime_core::previews::FieldSpec {
    preview.fields.iter().find(|f| f.name == name).unwrap_or_else(|| panic!("no `{name}` control"))
}

#[test]
fn builtin_controls_round_trip() {
    runtime_core::__with_fresh_world(|| {
        assert_eq!(String::control(), Control::Text);
        assert_eq!(String::from_value(&"hi".to_string().to_value()), Some("hi".to_string()));
        assert_eq!(bool::from_value(&true.to_value()), Some(true));
        assert_eq!(
            u8::control(),
            Control::Number { min: Some(0.0), max: Some(255.0), step: 1.0, integer: true }
        );
        assert_eq!(u8::from_value(&ControlValue::Number(300.0)), Some(255), "saturates");
        assert_eq!(i32::from_value(&ControlValue::Number(2.6)), Some(3), "rounds");
        assert_eq!(f32::from_value(&ControlValue::Number(0.5)), Some(0.5));
        assert_eq!(
            <Option<String>>::control(),
            Control::Optional { inner: Box::new(Control::Text), example: None },
            "String has no example, so switching an optional one on starts empty"
        );
        assert_eq!(<Option<String>>::from_value(&ControlValue::Optional(None)), Some(None));
        assert_eq!(
            <Option<i32>>::from_value(&ControlValue::Optional(Some(Box::new(ControlValue::Number(4.0))))),
            Some(Some(4))
        );
        let r = <Reactive<String>>::from_value(&ControlValue::Text("x".into())).unwrap();
        assert!(r.is_static());
        assert_eq!(r.get(), "x");
        assert_eq!(
            runtime_core::TextAlign::from_value(&runtime_core::TextAlign::Center.to_value()),
            Some(runtime_core::TextAlign::Center)
        );
        assert_eq!(String::from_value(&ControlValue::Bool(true)), None, "wrong variant is rejected");
    });
}

#[test]
fn inline_props_preview_picks_a_control_per_field_type() {
    runtime_core::__with_fresh_world(|| {
        let preview = preview_of!(Badge);
        let names: Vec<_> = preview.fields.iter().map(|f| f.name).collect();
        // `opaque` has no control and keeps its default; the optional
        // `on_press` callback gets an "attach a handler" control.
        assert_eq!(names, ["label", "count", "size", "rating", "on_press"]);
        assert_eq!(field(&preview, "label").control, Control::Text);
        assert_eq!(
            field(&preview, "size").control,
            Control::Choice(vec!["sm".into(), "md".into(), "lg".into()]),
            "a VariantEnum without PropControl becomes a choice over all_variants"
        );
        assert_eq!(
            field(&preview, "rating").control,
            Control::Number { min: Some(0.0), max: Some(5.0), step: 1.0, integer: true },
            "an app type's #[prop_control] impl is used"
        );
    });
}

#[test]
fn preview_starts_from_defaults_with_examples_applied() {
    runtime_core::__with_fresh_world(|| {
        let preview = preview_of!(Badge);
        assert_eq!(field(&preview, "label").initial, ControlValue::Text("New".into()), "example wins");
        assert_eq!(field(&preview, "count").initial, ControlValue::Number(3.0), "#[prop(default)] kept");
        assert_eq!(field(&preview, "size").initial, ControlValue::Choice("md".into()));
    });
}

#[test]
fn preview_renders_the_component_with_the_control_values() {
    runtime_core::__with_fresh_world(|| {
        let preview = preview_of!(Badge);
        take();
        let _ = preview.render(&preview.initial_values());
        assert_eq!(take(), ["label=New count=3 size=Md rating=Rating(0)"]);

        let edited = vec![
            ControlValue::Text("Sale".into()),
            ControlValue::Number(9.0),
            ControlValue::Choice("lg".into()),
            ControlValue::Number(4.0),
        ];
        let _ = preview.render(&edited);
        assert_eq!(take(), ["label=Sale count=9 size=Lg rating=Rating(4)"]);
    });
}

#[test]
fn explicit_props_struct_preview_and_children_placeholder() {
    runtime_core::__with_fresh_world(|| {
        let preview = preview_of!(Panel);
        let names: Vec<_> = preview.fields.iter().map(|f| f.name).collect();
        assert_eq!(names, ["title", "open", "children"]);
        assert_eq!(field(&preview, "title").initial, ControlValue::Text("Settings".into()));
        assert_eq!(field(&preview, "children").control, Control::Text);
        take();
        let _ = preview.render(&preview.initial_values());
        assert_eq!(take(), ["title=Settings open=false children=1"], "children get one text child");
    });
}

#[test]
fn signal_prop_gets_a_fresh_signal_holding_the_edited_value() {
    runtime_core::__with_fresh_world(|| {
        let preview = preview_of!(Toggle);
        assert_eq!(field(&preview, "value").control, Control::Bool);
        take();
        let _ = preview.render(&[ControlValue::Bool(true)]);
        assert_eq!(take(), ["value=true"]);
    });
}

/// Two nodes bound to one piece of state share it: the state is made from
/// the first bound field (`Preview::new_state`), a two-way prop gets its
/// signal (what the component writes, every other node reads), and a
/// reactive prop follows it. How a design model's `read` / `bind` props
/// render.
#[test]
fn a_bound_prop_shares_the_models_state() {
    runtime_core::__with_fresh_world(|| {
        let toggle = preview_of!(Toggle);
        let state = toggle.new_state(0, &ControlValue::Bool(false)).expect("a two-way prop makes state");
        let on = state.signal::<bool>().expect("a bool signal");
        take();
        let _ = toggle.render_filled(&toggle.initial_values(), &[(0, Fill::Bound(state.clone()))]);
        assert_eq!(take(), ["value=false"]);
        on.set(true);
        runtime_core::__flush_test_world();
        let _ = toggle.render_filled(&toggle.initial_values(), &[(0, Fill::Bound(state.clone()))]);
        assert_eq!(take(), ["value=true"], "the component reads the bound signal, not a fresh one");

        let adapter = adapter_of!(Reactive<String>).expect("a control");
        let text = runtime_core::previews::State::new(runtime_core::signal("a".to_string()));
        let followed = (adapter.from_bound)(&text).expect("a reactive prop binds");
        text.signal::<String>().unwrap().set("b".to_string());
        runtime_core::__flush_test_world();
        assert_eq!(followed.get_untracked(), "b", "a reactive prop follows the state");
        assert!((adapter.from_bound)(&state).is_none(), "state of another type does not bind");
    });
}

/// Which fields take a new value without a rebuild, and that the state each
/// makes is written from control values (a design model's bound prop).
#[test]
fn a_followed_field_is_written_through_its_state() {
    runtime_core::__with_fresh_world(|| {
        use runtime_core::previews::Follows;
        assert_eq!(<String>::follows(), Follows::Never);
        assert_eq!(<Option<String>>::follows(), Follows::Never);
        assert_eq!(<Reactive<String>>::follows(), Follows::Always);
        assert_eq!(<Reactive<Option<String>>>::follows(), Follows::Always);
        assert_eq!(<Option<Reactive<String>>>::follows(), Follows::WhileSet);
        assert_eq!(<Signal<bool>>::follows(), Follows::Always);
        assert_eq!((adapter_of!(Reactive<Size>).expect("a choice").follows)(), Follows::Always);

        let text = <Reactive<String>>::new_state(&ControlValue::Text("a".into())).expect("state");
        let followed = <Reactive<String>>::from_bound(&text).expect("binds");
        assert!(text.write_value(&ControlValue::Text("b".into())));
        assert!(!text.write_value(&ControlValue::Bool(true)), "another kind of value is refused");
        runtime_core::__flush_test_world();
        assert_eq!(followed.get_untracked(), "b");

        let set = ControlValue::Optional(Some(Box::new(ControlValue::Text("a".into()))));
        let optional = <Option<Reactive<String>>>::new_state(&set).expect("state while set");
        assert!(!optional.write_value(&ControlValue::Optional(None)), "unsetting it needs a build");
        assert!(<Option<Reactive<String>>>::new_state(&ControlValue::Optional(None)).is_none());
        assert!(<Option<String>>::new_state(&set).is_none(), "a static prop holds no state");

        let flag = <Signal<bool>>::new_state(&ControlValue::Bool(false)).expect("state");
        assert!(flag.write_value(&ControlValue::Bool(true)));
        runtime_core::__flush_test_world();
        assert!(flag.signal::<bool>().unwrap().with_untracked(|v| *v));
        assert!(!runtime_core::previews::State::new(runtime_core::signal(1)).write_value(&ControlValue::Number(2.0)));
    });
}

/// A list prop is a list control of its entries' control, edited and
/// spelled entry by entry; one entry that doesn't read back keeps the
/// list as it was.
#[test]
fn a_list_prop_is_a_list_of_its_entries() {
    let adapter = adapter_of!(Vec<String>).expect("a list has a control");
    assert_eq!((adapter.control)(), Control::List { item: Box::new(Control::Text) });
    let value = ControlValue::List(vec![ControlValue::Text("a".into()), ControlValue::Text("b".into())]);
    assert_eq!((adapter.from_value)(&value), Some(vec!["a".to_string(), "b".to_string()]));
    assert_eq!((adapter.code)(&value).as_deref(), Some(r#"vec!["a", "b"]"#));
    let broken = ControlValue::List(vec![ControlValue::Bool(true)]);
    assert_eq!((adapter.from_value)(&broken), None);
}

#[test]
fn catalog_registers_the_exported_preview_symbol() {
    use runtime_core::__mcp::PreviewKind;
    let symbol_of = |name: &str| {
        runtime_core::__mcp::previews()
            .find(|p| p.kind == PreviewKind::Component && p.name == name && p.module_path == module_path!())
            .map(|p| p.symbol)
    };
    assert!(
        runtime_core::__mcp::entries().any(|e| e.name == "Badge" && e.module_path == module_path!()),
        "Badge is in the catalog"
    );
    let badge = symbol_of("Badge").expect("Badge's preview is registered");
    assert!(
        badge.starts_with("__idealyst_preview__previews__Badge__"),
        "symbol names crate and component: {badge}"
    );
    assert_ne!(Some(badge), symbol_of("Panel"));
}

/// A native host finds every component's preview by its catalog key and
/// builds it from data, in the same build that records the catalog.
#[test]
fn a_components_preview_fn_is_found_by_its_catalog_key() {
    runtime_core::__with_fresh_world(|| {
        let badge = runtime_core::previews::preview_fn(module_path!(), "Badge").expect("Badge registers its preview fn");
        let names: Vec<_> = badge().fields.iter().map(|f| f.name).collect();
        assert_eq!(names, preview_of!(Badge).fields.iter().map(|f| f.name).collect::<Vec<_>>());
        assert!(names.contains(&"label"), "the registered fn is Badge's own preview: {names:?}");
        assert!(runtime_core::previews::preview_fn(module_path!(), "NoSuchComponent").is_none());
        let registered = runtime_core::previews::preview_fns().filter(|p| p.module_path == module_path!()).count();
        let components = runtime_core::__mcp::entries().filter(|e| e.module_path == module_path!()).count();
        assert_eq!(registered, components, "one preview fn per component in this module");
    });
}

/// A layout-style component: content comes in as regions.
#[component]
fn Framed(#[prop(required)] header: Element, footer: Option<Element>, children: Vec<Element>) -> Element {
    record(format!("footer={}", footer.is_some()));
    ui! {
        view {
            header
            if let Some(footer) = footer { footer }
            children
        }
    }
}

/// Region props are regions in the preview: an `Element` is
/// `Control::Element`, an optional one is that inside `Optional`, and
/// `render_filled` builds the component with content in them (the
/// children included), which is how a design model renders its subtrees.
#[test]
fn region_props_are_element_controls_and_take_content() {
    runtime_core::__with_fresh_world(|| {
        let preview = runtime_core::previews::Preview::of::<Framed>();
        // A required prop is held as an `Option` until set: still a region.
        assert!(matches!(
            &field(&preview, "header").control,
            Control::Element { lazy: false } | Control::Optional { .. }
        ));
        assert!(matches!(
            &field(&preview, "footer").control,
            Control::Optional { inner, .. } if **inner == Control::Element { lazy: false }
        ));
        let index = |name: &str| preview.fields.iter().position(|f| f.name == name).unwrap();
        let built = Rc::new(std::cell::Cell::new(0));
        let region = |label: &'static str| -> Fill {
            let built = built.clone();
            Fill::Region(Rc::new(move || {
                built.set(built.get() + 1);
                ui! { text { label } }
            }))
        };
        take();
        let _ = preview.render_filled(
            &preview.initial_values(),
            &[(index("header"), region("Title")), (index("footer"), region("Foot")), (index("children"), region("Body"))],
        );
        assert_eq!(built.get(), 3, "each region's content was built into the component");
        assert_eq!(take(), vec!["footer=true".to_string()], "the optional region is set");
        let _ = preview.render_filled(&preview.initial_values(), &[(index("header"), region("Title"))]);
        assert_eq!(take(), vec!["footer=false".to_string()], "a region left out keeps its value");
        let _ = preview.render_filled(&preview.initial_values(), &[(0, region("x")), (99, region("y"))]);
    });
}

/// A component's controls are in the catalog as data: one object per
/// controlled prop, its control, its starting value (the example applied)
/// and its default, in the preview layer's JSON shape, and they read back
/// as the same `Control` and `ControlValue`.
#[test]
fn catalog_records_each_components_controls_as_data() {
    let entry = runtime_core::__mcp::preview_controls()
        .find(|e| e.name == "Badge" && e.module_path == module_path!())
        .expect("Badge's controls are registered");
    let fields: serde_json::Value = serde_json::from_str(&(entry.controls)()).expect("JSON");
    let field = |name: &str| fields.as_array().unwrap().iter().find(|f| f["name"] == name).unwrap().clone();
    let label = field("label");
    assert_eq!(label["control"], serde_json::json!({"kind": "text"}));
    assert_eq!(label["initial"], serde_json::json!({"kind": "text", "of": "New"}), "the example applied");
    assert_eq!(label["default"], serde_json::json!({"kind": "text", "of": ""}));
    assert_eq!(label["children"], false);
    let count = field("count");
    assert_eq!(count["default"], serde_json::json!({"kind": "number", "of": 3.0}));
    let size = field("size");
    let control: Control = serde_json::from_value(size["control"].clone()).expect("a Control");
    assert_eq!(control, Control::Choice(vec!["sm".into(), "md".into(), "lg".into()]));
    let value: ControlValue = serde_json::from_value(size["default"].clone()).expect("a ControlValue");
    assert_eq!(value, ControlValue::Choice("md".into()));
}

/// Regression: the props probe's `BuildElement` fallback once sat at the
/// same autoderef step as the `PreviewProps` impl and won, so every
/// component — idea-ui's Button included — previewed with no controls.
#[test]
fn regression_preview_props_outranks_the_uncontrolled_fallback() {
    runtime_core::__with_fresh_world(|| {
        assert!(!preview_of!(Badge).fields.is_empty());
        assert!(!preview_of!(Panel).fields.is_empty());
    });
}

#[test]
fn hand_written_props_preview_uncontrolled_from_defaults() {
    let preview = preview_of!(Hand);
    assert!(preview.fields.is_empty());
    take();
    let _ = preview.render(&[]);
    assert_eq!(take(), ["hand note=\"\""]);
}

/// Regression: field dispatch had `Reactive<VariantEnum>` ahead of the
/// type's own `PropControl`, so an axis with a custom control got the
/// generic choice instead.
#[test]
fn regression_own_prop_control_outranks_the_variant_fallback() {
    let custom = Control::Number { min: Some(0.0), max: Some(9.0), step: 1.0, integer: true };
    assert_eq!(adapter_of!(Level).map(|a| (a.control)()), Some(custom.clone()));
    assert_eq!(adapter_of!(Reactive<Level>).map(|a| (a.control)()), Some(custom));
    assert_eq!(
        adapter_of!(Reactive<Size>).map(|a| (a.control)()),
        Some(Control::Choice(vec!["sm".into(), "md".into(), "lg".into()]))
    );
    assert_eq!(adapter_of!(Size).map(|a| (a.control)()), Some(Control::Choice(vec!["sm".into(), "md".into(), "lg".into()])));
    assert!(adapter_of!(Opaque).is_none());
}

/// An optional image switched on starts at the sample image, not an empty
/// URL — `PropControl::example` carried in the `Optional` control.
#[test]
fn optional_image_starts_from_the_sample_image() {
    use runtime_core::previews::SAMPLE_IMAGE_URL;
    assert_eq!(
        <Option<runtime_core::ImageSource>>::control(),
        Control::Optional {
            inner: Box::new(Control::Text),
            example: Some(Box::new(ControlValue::Text(SAMPLE_IMAGE_URL.into()))),
        }
    );
    let edited = runtime_core::ImageSource::from_value(&ControlValue::Text("https://x/y.png".into())).unwrap();
    assert_eq!(edited.to_value(), ControlValue::Text("https://x/y.png".into()));
}

/// Icons are a choice over what the renderer registered; the first one is
/// the type's example. Nothing registered: an empty picker, no example.
#[test]
fn icon_control_offers_the_registered_icons() {
    use runtime_core::previews::{set_icon_choices, IconChoice};
    use runtime_core::{FillRule, IconData};
    const A: IconData = IconData { view_box: (24, 24), paths: &["M0 0h1"], fill_rule: FillRule::NonZero, filled: false };
    const B: IconData = IconData { view_box: (24, 24), paths: &["M0 0h2"], fill_rule: FillRule::NonZero, filled: false };
    const OTHER: IconData = IconData { view_box: (24, 24), paths: &["M0 0h3"], fill_rule: FillRule::NonZero, filled: false };

    set_icon_choices(Vec::new());
    assert_eq!(IconData::control(), Control::Choice(Vec::new()));
    assert!(IconData::example().is_none());

    set_icon_choices(vec![
        IconChoice { name: "a", code: "pack::A", icon: A },
        IconChoice { name: "b", code: "pack::B", icon: B },
    ]);
    assert_eq!(IconData::control(), Control::Choice(vec!["a".into(), "b".into()]));
    assert_eq!(B.to_value(), ControlValue::Choice("b".into()));
    assert_eq!(IconData::from_value(&ControlValue::Choice("a".into())), Some(A));
    assert_eq!(OTHER.to_value(), ControlValue::Choice(String::new()), "an unregistered glyph has no key");
    assert_eq!(IconData::example(), Some(A));
    assert_eq!(B.code().as_deref(), Some("pack::B"), "an icon is written as the choice's code");
    assert_eq!(OTHER.code(), None);
    assert_eq!(
        <Option<IconData>>::control(),
        Control::Optional {
            inner: Box::new(Control::Choice(vec!["a".into(), "b".into()])),
            example: Some(Box::new(ControlValue::Choice("a".into()))),
        }
    );
    set_icon_choices(Vec::new());
}

/// How the Usage snippet writes each kind of value. A snippet is pasted
/// into `ui!`, so each spelling must be what a prop of that type takes.
#[test]
fn values_are_written_as_ui_prop_code() {
    runtime_core::__with_fresh_world(|| {
        use std::rc::Rc;
        assert_eq!("Save".to_string().code().as_deref(), Some("\"Save\""));
        assert_eq!(true.code().as_deref(), Some("true"));
        assert_eq!(3i32.code().as_deref(), Some("3"));
        assert_eq!(2.0f32.code().as_deref(), Some("2.0"), "a float keeps its decimal point");
        assert_eq!(
            Some("x".to_string()).code().as_deref(),
            Some("Some(String::from(\"x\"))"),
            "Some(\"x\") would be an Option<&str>"
        );
        assert_eq!(Some(4u8).code().as_deref(), Some("Some(4)"));
        assert_eq!(<Option<String>>::None.code().as_deref(), Some("None"));
        assert_eq!(Reactive::Static("x".to_string()).code().as_deref(), Some("\"x\""));
        assert_eq!(runtime_core::TextAlign::Center.code().as_deref(), Some("TextAlign::Center"));
        let handler: Rc<dyn Fn()> = Rc::new(|| {});
        assert_eq!(handler.code().as_deref(), Some("Rc::new(|| {})"));
        let one: Rc<dyn Fn(String)> = Rc::new(|_| {});
        assert_eq!(one.code().as_deref(), Some("Rc::new(|_| {})"));
    });
}

/// An axis value is written as its type's PascalCase const, through the
/// same dispatch the macros emit.
#[test]
fn an_axis_value_is_written_as_its_const() {
    let adapter = adapter_of!(Reactive<Size>).unwrap();
    assert_eq!((adapter.code)(&ControlValue::Choice("lg".into())).as_deref(), Some("Size::Lg"));
}

#[component]
fn Dismissable(#[prop(example = "Hi")] text: String, on_close: Option<std::rc::Rc<dyn Fn()>>) -> Element {
    record(format!("text={} closable={}", text.get(), on_close.is_some()));
    ui! { view() }
}

/// An optional callback is a "attach a handler" control: attaching passes
/// a no-op, so a component that renders differently with one (a close
/// button) shows it. Each field also carries its declared type and its
/// default (what a Usage snippet leaves out).
#[test]
fn optional_callback_can_be_attached_and_fields_carry_type_and_default() {
    runtime_core::__with_fresh_world(|| {
        let preview = preview_of!(Dismissable);
        let on_close = field(&preview, "on_close");
        assert_eq!(on_close.control, Control::Optional { inner: Box::new(Control::Handler), example: Some(Box::new(ControlValue::Handler)) });
        assert_eq!(on_close.initial, ControlValue::Optional(None));
        let text = field(&preview, "text");
        assert_eq!(text.default, ControlValue::Text(String::new()), "the default, not the example");
        assert_eq!(text.initial, ControlValue::Text("Hi".into()));
        assert!(text.type_name.contains("Reactive") && text.type_name.contains("String"), "{}", text.type_name);

        take();
        let _ = preview.render(&[ControlValue::Text("Hi".into()), ControlValue::Optional(Some(Box::new(ControlValue::Handler)))]);
        assert_eq!(take(), ["text=Hi closable=true"]);
        assert_eq!(preview.code(1, &ControlValue::Optional(Some(Box::new(ControlValue::Handler)))).as_deref(), Some("Some(Rc::new(|| {}))"));
    });
}

#[component]
fn Closable(close: runtime_core::Event<()>, change: runtime_core::Event<bool>) -> Element {
    record(format!("closable={} changes={}", close.is_set(), change.is_set()));
    ui! { view() }
}

/// An event is the "attach a handler" control under the name a caller
/// binds. Its code is a closure, and spelling it needs no world.
#[test]
fn an_event_is_attached_or_left_unset() {
    let preview = preview_of!(Closable);
    let on_close = field(&preview, "on_close");
    assert_eq!(on_close.control, Control::Optional { inner: Box::new(Control::Handler), example: Some(Box::new(ControlValue::Handler)) });
    assert_eq!(on_close.initial, ControlValue::Optional(None));

    let attached = ControlValue::Optional(Some(Box::new(ControlValue::Handler)));
    let unset = ControlValue::Optional(None);
    take();
    runtime_core::__with_fresh_world(|| {
        let _ = preview.render(&[attached.clone(), unset.clone()]);
    });
    assert_eq!(take(), ["closable=true changes=false"]);

    assert_eq!(preview.code(0, &attached).as_deref(), Some("|| {}"));
    assert_eq!(preview.code(0, &unset).as_deref(), Some("Event::default()"));
    assert!(<runtime_core::Event<()>>::imports(&attached).is_empty());
    assert_eq!(<runtime_core::Event<()>>::imports(&unset), ["runtime_core::Event"]);
}

/// What a spelled value needs in scope: the macros pass each field
/// type's `PropControl::imports` (or an axis type's own path) through the
/// same dispatch as its adapter.
#[test]
fn values_report_the_imports_their_code_needs() {
    runtime_core::__with_fresh_world(|| {
        use std::rc::Rc;
        let attached = ControlValue::Optional(Some(Box::new(ControlValue::Handler)));
        assert_eq!(<Option<Rc<dyn Fn()>>>::imports(&attached), ["std::rc::Rc"]);
        assert!(<Option<Rc<dyn Fn()>>>::imports(&ControlValue::Optional(None)).is_empty());
        assert_eq!(<Signal<bool>>::imports(&ControlValue::Bool(true)), ["runtime_core::signal"]);
        assert_eq!(runtime_core::TextAlign::imports(&ControlValue::Choice("Center".into())), ["runtime_core::TextAlign"]);
        assert!(String::imports(&ControlValue::Text("x".into())).is_empty());

        let preview = preview_of!(Badge);
        let size = preview.fields.iter().position(|f| f.name == "size").unwrap();
        assert_eq!(
            preview.imports(size, &ControlValue::Choice("lg".into())),
            [format!("{}::Size", module_path!())],
            "an axis enum without its own impl imports its type"
        );
        let on_press = preview.fields.iter().position(|f| f.name == "on_press").unwrap();
        assert_eq!(preview.imports(on_press, &attached), ["std::rc::Rc"]);
    });
}

/// A plain unit enum (no stylesheet axis): `#[derive(PropControl)]` gives
/// it a choice per variant, spelled and imported from its own module.
#[derive(Clone, Copy, Debug, Default, PartialEq, runtime_core::PropControl)]
pub enum Expand {
    #[default]
    Single,
    Multi,
}

#[component]
fn Folds(expand: Expand) -> Element {
    record(format!("expand={:?}", expand.get()));
    ui! { view() }
}

#[test]
fn derived_unit_enum_control_is_a_choice_of_its_variants() {
    runtime_core::__with_fresh_world(|| {
        assert_eq!(Expand::control(), Control::Choice(vec!["Single".into(), "Multi".into()]));
        assert_eq!(Expand::Multi.to_value(), ControlValue::Choice("Multi".into()));
        assert_eq!(Expand::from_value(&ControlValue::Choice("Multi".into())), Some(Expand::Multi));
        assert_eq!(Expand::from_value(&ControlValue::Choice("multi".into())), None);
        assert_eq!(Expand::Multi.code().as_deref(), Some("Expand::Multi"));
        assert_eq!(Expand::imports(&ControlValue::Choice("Multi".into())), [format!("{}::Expand", module_path!())]);

        // Reached through a `Reactive` prop by the same dispatch as any other.
        let preview = preview_of!(Folds);
        let expand = field(&preview, "expand");
        assert_eq!(expand.initial, ControlValue::Choice("Single".into()));
        take();
        let _ = preview.render(&[ControlValue::Choice("Multi".into())]);
        assert_eq!(take(), ["expand=Multi"]);
    });
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Crumb(pub String);

#[component]
fn Trail(
    #[prop(example = vec![Crumb("Home".into()), Crumb("Docs".into())])] items: Vec<Crumb>,
    #[prop(example = "Docs")] current: String,
    #[prop(example = ui! { text { "First" } text { "Second" } })] children: Vec<Element>,
) -> Element {
    record(format!("items={} current={} children={}", items.len(), current.get(), children.len()));
    ui! { view() }
}

/// An example on a field with no control (`items`) is applied and kept as
/// written, for the Usage snippet; one on a controlled field (`current`)
/// stays the control's starting value. A children example replaces the
/// editable children text with the elements it builds.
#[test]
fn examples_without_a_control_are_fixed_as_written() {
    runtime_core::__with_fresh_world(|| {
        let preview = preview_of!(Trail);
        let names: Vec<_> = preview.fields.iter().map(|f| f.name).collect();
        assert_eq!(names, ["current", "children"], "items has no control; the children example fixes the slot");
        assert!(preview.fields[1].fixed_children(), "a fill-only slot, not an editor");
        let fixed: Vec<_> = preview.fixed.iter().map(|e| (e.name, e.code, e.children)).collect();
        assert_eq!(
            fixed,
            [
                ("items", r#"vec![Crumb("Home".into()), Crumb("Docs".into())]"#, false),
                ("children", r#"ui! { text { "First" } text { "Second" } }"#, true),
            ]
        );
        take();
        let _ = preview.render(&preview.initial_values());
        assert_eq!(take(), ["items=2 current=Docs children=1"], "the ui! block is one (fragment) child");
    });
}

/// Regression: a children slot fixed by its example had no preview field,
/// so a design model couldn't put its own children in a container whose
/// docs show an example (idea-ui's `Stack`, `Card`). Setting a value keeps
/// the example; a region fills it.
#[test]
fn regression_a_children_example_still_takes_a_models_children() {
    runtime_core::__with_fresh_world(|| {
        let preview = preview_of!(Trail);
        let at = preview.fields.iter().position(|f| f.name == "children").expect("the slot is a field");
        let mut values = preview.initial_values();
        values[at] = ControlValue::Text("ignored".into());
        take();
        let _ = preview.render(&values);
        assert_eq!(take(), ["items=2 current=Docs children=1"], "a value leaves the example in place");
        let built = Rc::new(std::cell::Cell::new(false));
        let mark = built.clone();
        let fill = Fill::Region(Rc::new(move || {
            mark.set(true);
            ui! { text { "Model" } }
        }));
        let _ = preview.render_filled(&preview.initial_values(), &[(at, fill)]);
        assert!(built.get(), "the model's children are what the slot holds");
        take();
    });
}

/// Regression: an `f32` reached the number field widened to `f64`, so a
/// Progress `value` of `0.6` showed as `0.6000000238418579`.
#[test]
fn regression_f32_number_value_is_its_shortest_decimal() {
    assert_eq!(0.6f32.to_value(), ControlValue::Number(0.6));
    assert_eq!(f32::from_value(&0.6f32.to_value()), Some(0.6f32), "round-trips");
    assert_eq!(0.1f64.to_value(), ControlValue::Number(0.1));
}

/// An anchored overlay's placement enums get a choice per variant,
/// spelled and imported where an author names them.
#[test]
fn overlay_placement_enums_are_choices() {
    use runtime_core::primitives::portal::{ElementAlign, ElementSide};
    assert_eq!(ElementSide::control(), Control::Choice(vec!["Above".into(), "Below".into(), "Start".into(), "End".into()]));
    assert_eq!(ElementSide::from_value(&ControlValue::Choice("Below".into())), Some(ElementSide::Below));
    assert_eq!(ElementAlign::Center.code().as_deref(), Some("ElementAlign::Center"));
    assert_eq!(
        ElementAlign::imports(&ControlValue::Choice("Center".into())),
        ["runtime_core::primitives::portal::ElementAlign"]
    );
}

/// An anchored overlay: open while it has a target, like idea-ui's `Menu`.
#[component]
fn Pop(#[prop(static)] target: Option<runtime_core::primitives::portal::AnchorTarget>) -> Element {
    record(format!("open={}", target.is_some()));
    if let Some(rect) = target.and_then(|t| t.rect()) {
        record(format!("at={}", rect.x));
    }
    ui! { view() }
}

/// An anchored overlay previews closed or held open: its
/// `Option<AnchorTarget>` is an open switch (`Control::Anchor` inside
/// `Optional`) that opens it against a stand-in anchor, and a design model
/// opens it against its own trigger node (`Fill::Anchor`).
#[test]
fn an_anchored_overlay_is_held_open_by_its_anchor() {
    use runtime_core::primitives::portal::{AnchorTarget, ViewportRect};
    runtime_core::__with_fresh_world(|| {
        let preview = preview_of!(Pop);
        assert_eq!(
            field(&preview, "target").control,
            Control::Optional { inner: Box::new(Control::Anchor), example: Some(Box::new(ControlValue::Anchor)) }
        );
        assert_eq!(field(&preview, "target").initial, ControlValue::Optional(None), "closed until opened");
        take();
        let _ = preview.render(&preview.initial_values());
        assert_eq!(take(), ["open=false"]);
        let _ = preview.render(&[ControlValue::Optional(Some(Box::new(ControlValue::Anchor)))]);
        assert_eq!(take(), ["open=true", "at=0"], "held open against the stand-in anchor");

        let trigger = AnchorTarget::from_fn(|| Some(ViewportRect { x: 40.0, y: 8.0, width: 90.0, height: 32.0 }));
        let _ = preview.render_filled(&preview.initial_values(), &[(0, Fill::Anchor(trigger))]);
        assert_eq!(take(), ["open=true", "at=40"], "a model's trigger node is the anchor");
        assert_eq!(preview.code(0, &ControlValue::Optional(Some(Box::new(ControlValue::Anchor)))), None, "a ref can't be spelled");
    });
    let json = serde_json::to_string(&Control::Anchor).unwrap();
    assert_eq!(json, r#"{"kind":"anchor"}"#);
    assert_eq!(serde_json::from_str::<ControlValue>(r#"{"kind":"anchor"}"#).unwrap(), ControlValue::Anchor);
}

/// An overlay's content builder is a lazy region: what the docs page
/// edits as text, built anew each time it is called.
#[test]
fn region_helpers_build_text_content_and_spell_the_closure() {
    let text = ControlValue::Text("Body".into());
    let build = runtime_core::previews::region_from_value(&text).expect("text makes a region");
    runtime_core::__with_fresh_world(|| {
        let _ = build();
        let _ = build();
    });
    assert!(runtime_core::previews::region_from_value(&ControlValue::Bool(true)).is_none());
    assert_eq!(runtime_core::previews::region_value_code(&text).as_deref(), Some(r#"move || ui! { text { "Body" } }"#));
}

/// Context a component can't render without.
#[derive(Clone, Debug, PartialEq)]
pub struct Session(pub &'static str);

fn demo_session() {
    runtime_core::provide(Session("demo-user"));
}

#[component(preview_setup = demo_session)]
fn Greeting(#[prop(example = "Hello")] salutation: String) -> Element {
    let who = runtime_core::inject::<Session>().map_or("nobody", |s| s.0);
    record(format!("{} {who}", salutation.get()));
    ui! { view() }
}

/// `preview_setup` runs before each build of the previewed component, so a
/// component that injects context finds the stand-in the setup provided,
/// on the first render and on every re-render after a control changes.
///
/// The exported preview fn is `…__preview().with_setup(demo_session)`
/// (asserted on the tokens in `preview_emit`'s tests, and compiled here by
/// the attribute above); this spells the same expression, since the
/// export is reachable only by its position-derived symbol.
#[test]
fn preview_setup_provides_the_context_the_component_injects() {
    take();
    runtime_core::__with_fresh_world(|| {
        let bare = preview_of!(Greeting);
        let _ = bare.render(&bare.initial_values());
        assert_eq!(take(), ["Hello nobody"], "without the setup there is no session");
        let preview = preview_of!(Greeting).with_setup(demo_session);
        let _ = preview.render(&preview.initial_values());
        let _ = preview.render(&[ControlValue::Text("Hi".into())]);
    });
    assert_eq!(take(), ["Hello demo-user", "Hi demo-user"]);
}

/// A handler a design model names (`ControlValue::HandlerId`) is built as
/// the handler `with_handlers`' resolver returns for its id: inside an
/// `Option`, for a handler that takes arguments (which `PropControl` alone
/// has no control to give, so it drops them), and as a
/// no-op for an id the resolver doesn't know or outside any resolver. The
/// resolver installed before is back once the scope ends.
#[test]
fn a_named_handler_runs_what_the_resolver_returns_inside_its_scope() {
    use runtime_core::previews::{with_handlers, HandlerFn};
    let ran = Rc::new(RefCell::new(Vec::<String>::new()));
    let resolver = |tag: &'static str| -> runtime_core::previews::HandlerResolver {
        let ran = ran.clone();
        Rc::new(move |id: &str, _: Option<&[Control]>| {
            let ran = ran.clone();
            let line = format!("{tag}:{id}");
            (id != "unknown").then(|| Rc::new(move |_: &[ControlValue]| ran.borrow_mut().push(line.clone())) as HandlerFn)
        })
    };
    let named = |id: &str| ControlValue::HandlerId(id.to_string());

    let outside = <Rc<dyn Fn()> as PropControl>::from_value(&named("save")).expect("builds");
    outside();
    assert!(ran.borrow().is_empty(), "no resolver: a no-op");

    let (plain, with_arg, optional, unknown, inner) = with_handlers(resolver("outer"), || {
        let plain = <Rc<dyn Fn()> as PropControl>::from_value(&named("save")).unwrap();
        let with_arg = <Rc<dyn Fn(bool)> as PropControl>::from_value(&named("flip")).unwrap();
        let optional =
            <Option<Rc<dyn Fn()>> as PropControl>::from_value(&ControlValue::Optional(Some(Box::new(named("ask"))))).unwrap();
        let unknown = <Rc<dyn Fn()> as PropControl>::from_value(&named("unknown")).unwrap();
        let inner = with_handlers(resolver("inner"), || <Rc<dyn Fn()> as PropControl>::from_value(&named("deep")).unwrap());
        // Back to the outer resolver once the inner scope ends.
        let after = <Rc<dyn Fn()> as PropControl>::from_value(&named("after")).unwrap();
        after();
        (plain, with_arg, optional, unknown, inner)
    });
    plain();
    with_arg(true);
    optional.expect("an attached optional handler")();
    unknown();
    inner();
    assert_eq!(*ran.borrow(), ["outer:after", "outer:save", "outer:flip", "outer:ask", "inner:deep"]);

    let unnamed = <Rc<dyn Fn()> as PropControl>::from_value(&ControlValue::Handler).unwrap();
    unnamed();
    assert_eq!(ran.borrow().len(), 5, "a plain `Handler` stays a no-op");
    assert_eq!(
        serde_json::to_string(&named("save")).unwrap(),
        r#"{"kind":"handler_id","of":"save"}"#,
        "the design model's mirror reads the same shape"
    );
}

/// A callback field whose values have controls (`HandlerProp`, which the
/// macros probe for) tells the resolver what it carries and passes it; one
/// whose values have none says so and passes nothing.
#[test]
fn a_callback_field_gives_the_named_handler_its_values() {
    use runtime_core::previews::{with_handlers, HandlerFn, HandlerProp, VariantHandlerProp};
    type Told = Vec<(Option<Vec<Control>>, Vec<ControlValue>)>;
    let told: Rc<RefCell<Told>> = Rc::default();
    let t = told.clone();
    let resolver: runtime_core::previews::HandlerResolver = Rc::new(move |_: &str, payload: Option<&[Control]>| {
        let (t, payload) = (t.clone(), payload.map(<[Control]>::to_vec));
        Some(Rc::new(move |values: &[ControlValue]| t.borrow_mut().push((payload.clone(), values.to_vec()))) as HandlerFn)
    });
    let (two, choice, unknown) = with_handlers(resolver, || {
        (
            <Option<Rc<dyn Fn(String, bool)>> as HandlerProp>::from_handler_id("two").unwrap(),
            <Rc<dyn Fn(Size)> as VariantHandlerProp>::from_handler_id("size"),
            <Rc<dyn Fn(Opaque)> as PropControl>::from_value(&ControlValue::HandlerId("opaque".into())).unwrap(),
        )
    });
    two("a".to_string(), true);
    choice(Size::Lg);
    unknown(Opaque(0));
    let told = told.borrow();
    assert_eq!(told[0], (Some(vec![Control::Text, Control::Bool]), vec![ControlValue::Text("a".into()), ControlValue::Bool(true)]));
    assert_eq!(told[1].1, [ControlValue::Choice("lg".into())]);
    assert_eq!(told[2], (None, Vec::new()));
}

/// A one-argument callback bound to state of its argument's type writes
/// each value into it: how a design model's `bind` on a controlled
/// component reaches the state through the component's `on_change`.
#[test]
fn a_bound_callback_writes_its_state() {
    runtime_core::__with_fresh_world(|| {
        let flag = runtime_core::signal(false);
        let state = runtime_core::previews::State::new(flag);
        let on_change = <Rc<dyn Fn(bool)> as PropControl>::from_bound(&state).expect("a bool writer");
        on_change(true);
        runtime_core::__flush_test_world();
        assert!(flag.with_untracked(|v| *v));
        assert!(<Rc<dyn Fn(String)> as PropControl>::from_bound(&state).is_none(), "another type writes nothing");
        assert!(<Rc<dyn Fn()> as PropControl>::from_bound(&state).is_none(), "no argument, nothing to write");
        assert!(<Option<Rc<dyn Fn(bool)>> as PropControl>::from_bound(&state).is_some());

        let change = <runtime_core::Event<bool> as PropControl>::from_bound(&state).expect("an event writes too");
        change.emit(false);
        runtime_core::__flush_test_world();
        assert!(!flag.with_untracked(|v| *v));
        assert!(<runtime_core::Event<String> as PropControl>::from_bound(&state).is_none());
    });
}

/// Regression (#4113): the docs page's Copy button spells the Usage snippet
/// in a press handler, where no world is entered. Spelling a changed signal
/// or image prop built the value first (a signal, a `Reactive` URL) and
/// panicked with `created-outside-build`.
#[test]
fn regression_4113_spelling_a_value_needs_no_world() {
    let toggle = runtime_core::__with_fresh_world(|| preview_of!(Toggle));
    assert_eq!(toggle.code(0, &ControlValue::Bool(true)).as_deref(), Some("signal(true)"));
    assert_eq!(
        <runtime_core::ReadSignal<bool>>::value_code(&ControlValue::Bool(true)).as_deref(),
        Some("signal(true).read_only()")
    );
    let url = ControlValue::Optional(Some(Box::new(ControlValue::Text("https://x/y.png".into()))));
    assert_eq!(
        <Option<runtime_core::ImageSource>>::value_code(&url).as_deref(),
        Some(r#"Some(String::from("https://x/y.png"))"#)
    );
}

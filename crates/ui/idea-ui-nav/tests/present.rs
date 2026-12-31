//! The ready-made presenters (`idea_ui_nav::present`) mounted on a real
//! stack over the recording host.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;

use host_mock::{pump, Harness, Node};
use idea_theme::theme::{install_idea_theme, light_theme};
use idea_ui::{install_ui_labels, UiLabels};
use idea_ui_nav::present::{self, DrawerOptions, Edge, InlineOptions, ModalOptions, SheetOptions};
use runtime_core::ui;
use runtime_scene::{realize, Element, Realized};
use runtime_shared::accessibility::Role;
use runtime_shared::primitives::navigator::{Route, RouteParams, StackHeaderState};
use runtime_shared::{StyleRules, ViewportSize};
use runtime_vocabulary::builders::{navigator_outlet, stack_navigator};
use runtime_vocabulary::glue::{inject, viewport_size, FlexDirection, Length, Tokenized};
use runtime_vocabulary::prims::{
    DefaultDetail, NavHandle, Presentation, Presenter, Screen, ScreenBehavior, StackNav,
};

const LIST: Route<()> = Route::new("list", "/");
const ITEM: Route<Id> = Route::new("item", "/items/:id");

#[derive(Clone, PartialEq, Debug)]
struct Id(u32);

impl RouteParams for Id {
    fn to_path(&self, pattern: &str) -> String {
        pattern.replace(":id", &self.0.to_string())
    }
    fn from_segments(segs: &HashMap<String, String>) -> Option<Self> {
        segs.get("id").and_then(|s| s.parse().ok()).map(Id)
    }
}

#[derive(Clone, Default)]
struct Opts {
    title: String,
    locked: bool,
}

const WIDE: f32 = 1200.0;

struct Fx {
    h: Harness,
    realized: Realized<Node>,
    nav: NavHandle,
    stack: Rc<RefCell<Option<StackNav>>>,
    styles: Rc<RefCell<BTreeMap<Node, StyleRules>>>,
}

/// A list and a detail that `presenter` draws over it on a wide window.
/// `locked` makes the detail lock Back; `direction` is the layout's.
fn mount_with(
    presenter: Presenter,
    locked: bool,
    direction: FlexDirection,
    slot_first: bool,
) -> Fx {
    mount_stack(presenter, locked, direction, slot_first, false)
}

/// [`mount_with`]; with `with_default`, item 1 is the default detail.
fn mount_stack(
    presenter: Presenter,
    locked: bool,
    direction: FlexDirection,
    slot_first: bool,
    with_default: bool,
) -> Fx {
    pump::install_scheduler();
    runtime_shared::key_input::reset_for_tests();
    let h = Harness::new();
    h.shared.splice.set(true);
    let styles: Rc<RefCell<BTreeMap<Node, StyleRules>>> = Rc::default();
    let sink = styles.clone();
    h.set_style_line(move |node, rules| {
        sink.borrow_mut().insert(node, rules.clone());
        format!("apply_style n{node}")
    });
    let stack: Rc<RefCell<Option<StackNav>>> = Rc::default();
    let kept = stack.clone();
    let handle: Rc<RefCell<Option<NavHandle>>> = Rc::default();
    let fill = handle.clone();
    let realized = h.world.enter(|| {
        install_idea_theme(light_theme());
        viewport_size().set(ViewportSize {
            width: WIDE,
            height: 800.0,
        });
        h.world.flush();
        let builder = stack_navigator(&LIST)
            .screen(LIST, |_| {
                Screen::new(ui! { view() { text { "list" } } }).with(Opts {
                    title: "List".into(),
                    locked: false,
                })
            })
            .screen(ITEM, move |Id(id)| {
                Screen::new(ui! { view() { text { format!("item {id}") } } }).with(Opts {
                    title: format!("Item {id}"),
                    locked,
                })
            })
            .screen_behavior(|o| {
                let locked = o.downcast_ref::<Opts>().is_some_and(|o| o.locked);
                ScreenBehavior {
                    back_enabled: !locked,
                    ..ScreenBehavior::default()
                }
            })
            .screen_header(|o| {
                let o = o.downcast_ref::<Opts>().cloned().unwrap_or_default();
                StackHeaderState {
                    title: o.title,
                    ..StackHeaderState::default()
                }
            })
            .present(ITEM, Presentation::over(presenter))
            .layout(move || {
                let nav = inject::<StackNav>().expect("provided around the layout");
                let slot = (nav.presented)();
                *kept.borrow_mut() = Some(nav);
                let outlet: Element = navigator_outlet().build();
                let (first, second) = if slot_first {
                    (slot, outlet)
                } else {
                    (outlet, slot)
                };
                let look = layout_style(direction);
                ui! {
                    view(style = look) {
                        { first }
                        { second }
                    }
                }
            });
        let builder = if with_default {
            builder.default_detail(DefaultDetail::new(ITEM, Id(1)))
        } else {
            builder
        };
        realize(
            &h.backend,
            &h.registry,
            builder
                .on_handle(move |n| *fill.borrow_mut() = Some(n))
                .build(),
        )
    });
    h.flush();
    let nav = handle.borrow_mut().take().expect("filled at mount");
    Fx {
        h,
        realized,
        nav,
        stack,
        styles,
    }
}

fn layout_style(direction: FlexDirection) -> runtime_shared::StyleApplication {
    let sheet = runtime_shared::StyleSheet::r#static(StyleRules {
        flex_direction: Some(direction),
        width: Some(Tokenized::Literal(Length::pct(100.0))),
        height: Some(Tokenized::Literal(Length::pct(100.0))),
        ..Default::default()
    });
    runtime_shared::StyleApplication::new(Rc::new(sheet))
}

fn mount(presenter: Presenter) -> Fx {
    mount_with(presenter, false, FlexDirection::Row, false)
}

impl Fx {
    fn settle(&self) {
        self.h.flush();
        pump::pump_frames();
        pump::pump_timers();
        self.h.flush();
    }

    fn open(&self, id: u32) {
        self.nav.push(&ITEM, Id(id));
        self.settle();
    }

    fn depth(&self) -> usize {
        self.stack.borrow().as_ref().unwrap().depth.peek()
    }

    /// Whether `node` still hangs under the mounted root or a portal of it.
    fn attached(&self, mut node: Node) -> bool {
        let roots = self.realized.collect_nodes();
        loop {
            if roots.contains(&node) || self.h.kind_of(node).is_some_and(|k| k == "portal") {
                return true;
            }
            match self.h.shared.parent.borrow().get(&node) {
                Some(parent) => node = *parent,
                None => return false,
            }
        }
    }

    /// The mounted nodes named `label`, with their role.
    fn named(&self, label: &str) -> Vec<(Node, Option<Role>)> {
        let found: Vec<(Node, Option<Role>)> = self
            .h
            .shared
            .a11y
            .borrow()
            .iter()
            .filter(|(_, (props, _))| props.label.as_deref() == Some(label))
            .map(|(node, (props, inferred))| (*node, props.role.or(*inferred)))
            .collect();
        found
            .into_iter()
            .filter(|(node, _)| self.attached(*node))
            .collect()
    }

    fn role_of(&self, label: &str) -> Option<Role> {
        let found = self.named(label);
        assert_eq!(found.len(), 1, "one node named {label:?}: {found:?}");
        found[0].1
    }

    fn press(&self, label: &str) {
        let found = self.named(label);
        assert_eq!(found.len(), 1, "one control named {label:?}: {found:?}");
        let press = self
            .h
            .shared
            .press_by_node
            .borrow()
            .get(&found[0].0)
            .cloned()
            .expect("pressable");
        press();
        self.settle();
    }
}

fn all_presenters() -> Vec<(&'static str, Presenter, Role)> {
    vec![
        (
            "modal",
            present::modal(ModalOptions::default()),
            Role::Dialog,
        ),
        ("sheet", present::sheet(), Role::Dialog),
        ("full_screen", present::full_screen(), Role::Dialog),
        (
            "drawer leading",
            present::drawer(Edge::Leading),
            Role::Dialog,
        ),
        (
            "drawer trailing",
            present::drawer(Edge::Trailing),
            Role::Dialog,
        ),
        ("drawer top", present::drawer(Edge::Top), Role::Dialog),
        ("drawer bottom", present::drawer(Edge::Bottom), Role::Dialog),
        ("inline", present::inline(Edge::Trailing), Role::Region),
    ]
}

/// T-17: each presenter mounts with its role and the screen's title as its
/// name, and its close button pops.
#[test]
fn every_presenter_carries_its_role_and_name_and_closes() {
    for (name, presenter, role) in all_presenters() {
        let fx = mount(presenter);
        fx.open(1);
        assert_eq!(fx.role_of("Item 1"), Some(role), "{name}");
        assert!(
            fx.named("Back").is_empty(),
            "{name}: one entry has no back arrow"
        );
        fx.press("Close");
        assert_eq!(fx.depth(), 1, "{name}: close pops");
    }
}

/// T-17: the back arrow appears above one entry, pops one, and the name
/// follows the entry on show (D-17).
#[test]
fn a_second_entry_gets_a_back_arrow_and_renames_the_surface() {
    for (name, presenter, role) in all_presenters() {
        let fx = mount(presenter);
        fx.open(1);
        fx.open(2);
        assert_eq!(fx.role_of("Item 2"), Some(role), "{name}: renamed");
        fx.press("Back");
        assert_eq!(fx.depth(), 2, "{name}: back pops one");
        assert_eq!(fx.role_of("Item 1"), Some(role), "{name}");
    }
}

/// While the front screen locks Back, the controls do nothing.
#[test]
fn a_locked_screen_keeps_the_surface_open() {
    for (name, presenter, _) in all_presenters() {
        let fx = mount_with(presenter, true, FlexDirection::Row, false);
        fx.open(1);
        fx.press("Close");
        assert_eq!(fx.depth(), 2, "{name}");
    }
}

/// Every label a presenter adds can be replaced, for one presenter or for
/// all (BR-21, D-15).
#[test]
fn labels_can_be_replaced() {
    let fx = mount(present::sheet_with(SheetOptions {
        close_label: Some("Fermer".into()),
        ..Default::default()
    }));
    fx.open(1);
    assert!(fx.named("Close").is_empty());
    fx.press("Fermer");
    assert_eq!(fx.depth(), 1);

    let mut labels = UiLabels::english();
    labels.close = "Schließen".into();
    labels.back = "Zurück".into();
    install_ui_labels(labels);
    let fx = mount(present::inline(Edge::Leading));
    fx.open(1);
    fx.open(2);
    fx.press("Zurück");
    fx.press("Schließen");
    assert_eq!(fx.depth(), 1);
    install_ui_labels(UiLabels::english());
}

/// With `header` off there is no row, so no controls of the presenter's.
#[test]
fn a_presenter_without_a_header_draws_no_controls() {
    let presenters = [
        present::modal(ModalOptions {
            header: false,
            ..Default::default()
        }),
        present::drawer_with(
            Edge::Trailing,
            DrawerOptions {
                header: false,
                ..Default::default()
            },
        ),
        present::inline_with(
            Edge::Trailing,
            InlineOptions {
                header: false,
                ..Default::default()
            },
        ),
    ];
    for presenter in presenters {
        let fx = mount(presenter);
        fx.open(1);
        assert!(fx.named("Close").is_empty());
        assert_eq!(fx.named("Item 1").len(), 1, "the surface is still named");
    }
}

/// T-18: an inline region takes its size from the list and gives it back,
/// without the list leaving its place.
#[test]
fn an_inline_region_narrows_the_list_and_gives_the_room_back() {
    use runtime_layout::{LayoutNode, LayoutTree};

    fn mirror(
        fx: &Fx,
        node: Node,
        layout: &mut LayoutTree,
        out: &mut HashMap<Node, LayoutNode>,
    ) -> LayoutNode {
        let laid = layout.new_node();
        if let Some(rules) = fx.styles.borrow().get(&node) {
            layout.set_style(laid, rules);
        }
        out.insert(node, laid);
        for child in fx.h.children_of(node) {
            let child = mirror(fx, child, layout, out);
            layout.add_child(laid, child);
        }
        laid
    }

    /// The list's outlet and its size in a `WIDTH` by `HEIGHT` window.
    fn list(fx: &Fx, width: f32, height: f32) -> (Node, f32, f32) {
        let root = fx.realized.collect_nodes()[0];
        // The navigator's root holds the layout; the layout holds the
        // outlet, which holds the list.
        let mut layout = LayoutTree::new();
        let mut nodes = HashMap::new();
        let top = mirror(fx, root, &mut layout, &mut nodes);
        layout.compute(top, width, height);
        let text =
            fx.h.shared
                .kinds
                .borrow()
                .iter()
                .filter(|(_, k)| k.as_str() == "text \"list\"")
                .map(|(n, _)| *n)
                .max()
                .expect("the list is built");
        let screen = fx.h.shared.parent.borrow()[&text];
        let outlet = fx.h.shared.parent.borrow()[&screen];
        let frame = layout.frame_of(nodes[&outlet]);
        (outlet, frame.width, frame.height)
    }

    let cases = [
        (Edge::Trailing, FlexDirection::Row, false, (400.0, 0.0)),
        (Edge::Leading, FlexDirection::Row, true, (400.0, 0.0)),
        (Edge::Bottom, FlexDirection::Column, false, (0.0, 320.0)),
        (Edge::Top, FlexDirection::Column, true, (0.0, 320.0)),
    ];
    for (edge, direction, slot_first, (took_w, took_h)) in cases {
        let fx = mount_with(present::inline(edge), false, direction, slot_first);
        let (outlet, w, h) = list(&fx, 1000.0, 800.0);
        assert_eq!(
            (w, h),
            (1000.0, 800.0),
            "{edge:?}: closed, the list has it all"
        );

        fx.open(1);
        let (same, w, h) = list(&fx, 1000.0, 800.0);
        assert_eq!(same, outlet);
        assert_eq!((w, h), (1000.0 - took_w, 800.0 - took_h), "{edge:?}");
        // Never more than half the container.
        let (_, w, h) = list(&fx, 600.0, 500.0);
        assert_eq!(
            (w, h),
            (600.0 - took_w.min(300.0), 500.0 - took_h.min(250.0)),
            "{edge:?}"
        );

        fx.h.take_log();
        fx.press("Close");
        let (same, w, h) = list(&fx, 1000.0, 800.0);
        assert_eq!(same, outlet);
        assert_eq!((w, h), (1000.0, 800.0), "{edge:?}: and grows back");
        let log = fx.h.take_log();
        assert!(
            !log.iter()
                .any(|l| l == &format!("clear_children n{outlet}")),
            "the list never left, so its scroll stays: {log:?}"
        );
    }
}

/// Android's Back goes one step through the surface's `on_back`, while
/// Escape (the portal's `on_dismiss`) closes all of it (D-14).
#[test]
fn system_back_pops_one_entry_and_escape_closes_the_surface() {
    for (name, presenter, role) in all_presenters() {
        if role == Role::Region {
            continue;
        }
        let fx = mount(presenter);
        fx.open(1);
        fx.open(2);
        let back =
            fx.h.shared
                .portal_backs
                .borrow()
                .iter()
                .last()
                .map(|(_, b)| b.clone());
        back.unwrap_or_else(|| panic!("{name}: the portal takes Back"))();
        fx.settle();
        assert_eq!(fx.depth(), 2, "{name}: Back pops one");

        fx.open(3);
        let dismiss =
            fx.h.shared
                .portal_dismissals
                .borrow()
                .iter()
                .flatten()
                .last()
                .cloned();
        dismiss.expect("the portal dismisses")();
        fx.settle();
        assert_eq!(fx.depth(), 1, "{name}: Escape closes all of it");
    }
}

/// T-29 (API-13): the inline region draws no close button while closing it
/// would only bring the default back.
#[test]
fn an_inline_region_with_a_default_draws_no_close_button() {
    let presenter = present::inline(Edge::Trailing);
    let fx = mount_stack(presenter, false, FlexDirection::Row, false, true);
    fx.settle();
    assert_eq!(fx.role_of("Item 1"), Some(Role::Region));
    assert!(fx.named("Close").is_empty(), "the default");
    fx.nav.show(&ITEM, Id(2));
    fx.settle();
    assert_eq!(fx.role_of("Item 2"), Some(Role::Region));
    assert!(fx.named("Close").is_empty(), "a detail over the default");
    assert!(fx.named("Back").is_empty());

    let fx = mount(present::inline(Edge::Trailing));
    fx.open(1);
    assert_eq!(fx.named("Close").len(), 1, "a stack with no default keeps it");
}

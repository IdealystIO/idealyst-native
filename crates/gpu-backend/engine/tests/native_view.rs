//! Native views over the GPU surface, end to end: a payload whose type
//! has a registered `render_api::native_view` factory, mounted while a
//! parent is set, becomes a platform view the renderer places after
//! each frame, is told what the backend painted over it (an overlay, a
//! later sibling), and releases when its node goes.
//!
//! The view here records what it is told instead of being a platform
//! view: the placement contract is the backend's, the platform half is
//! each SDK's.
//!
//! Run with: `cargo test -p render-wgpu --features headless --test native_view`

#![cfg(feature = "headless")]

use std::any::{Any, TypeId};
use std::cell::RefCell;
use std::ptr::NonNull;
use std::rc::Rc;

use render_api::native_view::{
    register_native_view, set_native_parent, NativeParent, NativePlacement, NativeRect, NativeView,
};
use render_wgpu::headless::Screenshotter;
use runtime_scene::{item, Element, MountCx};
use runtime_shared::{Color, Length, Position, StyleRules, Tokenized};
use runtime_vocabulary::caps::ExternalOps;
use runtime_vocabulary::glue::when;
use runtime_vocabulary::style_attach::{attach_style, on_teardown, IntoStyleProp, StyleServices};

/// What the platform view was told, in order.
#[derive(Default)]
struct Log {
    placed: Vec<Option<NativePlacement>>,
    covered: Vec<Vec<NativeRect>>,
    released: bool,
}

/// Takes the default `place_covered`: hides while anything covers it.
struct Recorder(Rc<RefCell<Log>>);

impl NativeView for Recorder {
    fn place(&self, at: Option<NativePlacement>) {
        self.0.borrow_mut().placed.push(at);
    }
    fn release(&self) {
        self.0.borrow_mut().released = true;
    }
}

/// Cuts what is painted over it out of itself, as the macOS web view does.
struct Cutter(Rc<RefCell<Log>>);

impl NativeView for Cutter {
    fn place(&self, at: Option<NativePlacement>) {
        self.place_covered(at, &[]);
    }
    fn place_covered(&self, at: Option<NativePlacement>, covered: &[NativeRect]) {
        let mut log = self.0.borrow_mut();
        log.placed.push(at);
        log.covered.push(covered.to_vec());
    }
    fn release(&self) {
        self.0.borrow_mut().released = true;
    }
}

/// The payload the fake SDK hands `create_external`.
struct MapProps;

/// The fake SDK's scene item.
struct MapPrim {
    style: RefCell<Option<StyleRules>>,
}

fn mount_map<H: ExternalOps + StyleServices>(cx: &mut MountCx<'_, H>, prim: &Rc<MapPrim>, _children: Vec<Element>) -> H::Node {
    let backend = cx.backend().clone();
    let payload: Rc<dyn Any> = Rc::new(MapProps);
    let node = backend.borrow_mut().create_external(
        TypeId::of::<MapProps>(),
        "MapProps",
        &payload,
        &runtime_shared::accessibility::AccessibilityProps::default(),
    );
    if let Some(style) = prim.style.borrow_mut().take() {
        attach_style(&backend, &node, style.into_style_prop());
    }
    let (b, n) = (backend.clone(), node.clone());
    on_teardown(move || b.borrow_mut().release_external(&n));
    node
}

fn map(style: StyleRules) -> Element {
    item(MapPrim { style: RefCell::new(Some(style)) }, Vec::new())
}

fn px(v: f32) -> Option<Tokenized<Length>> {
    Some(Tokenized::Literal(Length::Px(v)))
}

/// Register the recording factory and a parent. The pointer is never
/// read: the factory below ignores the parent.
fn install(log: &Rc<RefCell<Log>>) {
    let log = log.clone();
    register_native_view(TypeId::of::<MapProps>(), Rc::new(move |_payload, _cx| Rc::new(Recorder(log.clone()))));
    set_native_parent(Some(NativeParent::AppKit { ns_view: NonNull::dangling() }));
}

/// As [`install`], with a view that cuts itself.
fn install_cutter(log: &Rc<RefCell<Log>>) {
    let log = log.clone();
    register_native_view(TypeId::of::<MapProps>(), Rc::new(move |_payload, _cx| Rc::new(Cutter(log.clone()))));
    set_native_parent(Some(NativeParent::AppKit { ns_view: NonNull::dangling() }));
}

/// The repro of idealyst #3098: a relative box holding a native view
/// that fills it, and a later absolute sibling panel with a higher
/// `z_index`, inset from the top, right and bottom edges.
fn page_under_a_panel() -> Element {
    runtime_vocabulary::view()
        .style(StyleRules { position: Some(Position::Relative), width: px(400.0), height: px(300.0), ..Default::default() })
        .child(map(StyleRules { width: px(400.0), height: px(300.0), ..Default::default() }))
        .child(
            runtime_vocabulary::view()
                .style(StyleRules {
                    position: Some(Position::Absolute),
                    top: px(12.0),
                    right: px(12.0),
                    bottom: px(12.0),
                    width: px(340.0),
                    z_index: Some(10),
                    background: Some(Tokenized::Literal(Color("#ffffff".into()))),
                    ..Default::default()
                })
                .build(),
        )
        .build()
}

#[test]
fn regression_3098_a_higher_z_sibling_panel_covers_a_native_view() {
    let Some(mut shot) = try_screenshotter(400, 300) else { return };
    let log = Rc::new(RefCell::new(Log::default()));
    install_cutter(&log);
    let _app = render_wgpu::newcore::start(
        shot.backend(),
        |r| {
            r.register::<MapPrim, _>(mount_map);
        },
        page_under_a_panel,
    );
    shot.capture_rgba();
    let log = log.borrow();
    let at = log.placed.last().copied().flatten().expect("placed on screen");
    assert_eq!(at.visible, NativeRect::new(0.0, 0.0, 400.0, 300.0));
    assert_eq!(log.covered.last().cloned(), Some(vec![NativeRect::new(48.0, 12.0, 340.0, 276.0)]), "the panel is cut out of the view");
}

#[test]
fn regression_3098_a_view_that_cannot_cut_itself_hides_under_a_sibling_panel() {
    let Some(mut shot) = try_screenshotter(400, 300) else { return };
    let log = Rc::new(RefCell::new(Log::default()));
    install(&log);
    let _app = render_wgpu::newcore::start(
        shot.backend(),
        |r| {
            r.register::<MapPrim, _>(mount_map);
        },
        page_under_a_panel,
    );
    shot.capture_rgba();
    assert_eq!(log.borrow().placed.last().copied(), Some(None), "hidden rather than drawn over the panel");
}

/// The repro of idealyst #3521: a page-filling native view and a card
/// over it casting a soft drop shadow, as a popover does.
fn page_under_a_shadowed_card() -> Element {
    runtime_vocabulary::view()
        .style(StyleRules { position: Some(Position::Relative), width: px(400.0), height: px(300.0), ..Default::default() })
        .child(map(StyleRules { width: px(400.0), height: px(300.0), ..Default::default() }))
        .child(
            runtime_vocabulary::view()
                .style(StyleRules {
                    position: Some(Position::Absolute),
                    top: px(40.0),
                    left: px(100.0),
                    width: px(200.0),
                    height: px(150.0),
                    z_index: Some(10),
                    background: Some(Tokenized::Literal(Color("#ffffff".into()))),
                    shadow: Some(runtime_shared::Shadow {
                        x: 0.0,
                        y: 8.0,
                        blur: 24.0,
                        color: Tokenized::Literal(Color("rgba(0,0,0,0.3)".into())),
                    }),
                    ..Default::default()
                })
                .build(),
        )
        .build()
}

/// A soft shadow can't be blended over a platform view, and a cut-out
/// shows the GPU surface: cutting the shadow's bounds out of a web view
/// blanked the page around a popover (#3521). Only the card is cut out.
#[test]
fn regression_3521_a_shadowed_card_cuts_only_itself_out_of_a_native_view() {
    let Some(mut shot) = try_screenshotter(400, 300) else { return };
    let log = Rc::new(RefCell::new(Log::default()));
    install_cutter(&log);
    let _app = render_wgpu::newcore::start(
        shot.backend(),
        |r| {
            r.register::<MapPrim, _>(mount_map);
        },
        page_under_a_shadowed_card,
    );
    shot.capture_rgba();
    let log = log.borrow();
    assert_eq!(log.covered.last().cloned(), Some(vec![NativeRect::new(100.0, 40.0, 200.0, 150.0)]), "only the card is cut out");
}

fn try_screenshotter(w: u32, h: u32) -> Option<Screenshotter> {
    match Screenshotter::new(w, h) {
        Ok(s) => Some(s),
        Err(e) => {
            eprintln!("[native_view test] skipping — no usable wgpu adapter: {e}");
            None
        }
    }
}

#[test]
fn a_native_view_is_placed_at_its_frame_after_each_frame() {
    let Some(mut shot) = try_screenshotter(200, 200) else { return };
    let log = Rc::new(RefCell::new(Log::default()));
    install(&log);
    let _app = render_wgpu::newcore::start(
        shot.backend(),
        |r| {
            r.register::<MapPrim, _>(mount_map);
        },
        || {
            runtime_vocabulary::view()
                .style(StyleRules { padding_left: px(20.0), padding_top: px(30.0), ..Default::default() })
                .child(map(StyleRules { width: px(120.0), height: px(80.0), ..Default::default() }))
                .build()
        },
    );
    shot.capture_rgba();
    let at = log.borrow().placed.last().copied().flatten().expect("placed on screen");
    assert_eq!(at.frame, NativeRect::new(20.0, 30.0, 120.0, 80.0));
    assert_eq!(at.visible, at.frame, "nothing clips it");
}

#[test]
fn a_native_view_under_an_overlay_hides_and_releases_with_its_node() {
    let Some(mut shot) = try_screenshotter(200, 200) else { return };
    let log = Rc::new(RefCell::new(Log::default()));
    install(&log);
    type Flags = (runtime_world::Signal<bool>, runtime_world::Signal<bool>);
    let slot: Rc<std::cell::Cell<Option<Flags>>> = Rc::new(std::cell::Cell::new(None));
    let slot_in = slot.clone();
    let _app = render_wgpu::newcore::start(
        shot.backend(),
        |r| {
            r.register::<MapPrim, _>(mount_map);
        },
        move || {
            let (open, shown) = (runtime_world::signal(false), runtime_world::signal(true));
            slot_in.set(Some((open, shown)));
            runtime_vocabulary::view()
                .child(when(
                    move || shown.get(),
                    || map(StyleRules { width: px(120.0), height: px(80.0), ..Default::default() }),
                    || runtime_vocabulary::view().build(),
                ))
                .child(when(
                    move || open.get(),
                    || {
                        runtime_vocabulary::overlay()
                            .child(
                                runtime_vocabulary::view()
                            .style(StyleRules {
                                position: Some(Position::Absolute),
                                left: px(0.0),
                                top: px(0.0),
                                width: px(60.0),
                                height: px(60.0),
                                background: Some(Tokenized::Literal(Color("#ffffff".into()))),
                                ..Default::default()
                            })
                            .build(),
                            )
                            .build()
                    },
                    || runtime_vocabulary::view().build(),
                ))
                .build()
        },
    );
    let (open, shown) = slot.get().expect("the build ran");
    shot.capture_rgba();
    assert!(log.borrow().placed.last().copied().flatten().is_some(), "on screen before the menu opens");

    open.set(true);
    render_wgpu::newcore::flush_sync();
    shot.capture_rgba();
    assert_eq!(log.borrow().placed.last().copied(), Some(None), "a menu painted over it hides it");

    open.set(false);
    render_wgpu::newcore::flush_sync();
    shot.capture_rgba();
    assert!(log.borrow().placed.last().copied().flatten().is_some(), "back once the menu closes");

    shown.set(false);
    render_wgpu::newcore::flush_sync();
    shot.capture_rgba();
    assert!(log.borrow().released, "its node went, so the view is released");
}

/// Several hosts on one thread (embedded apps on a web page, one canvas
/// each): a backend's native views attach under the parent set when that
/// backend was made, not under whichever host set one last. A backend made
/// before any parent was set (a desktop host sets it once its window
/// exists) takes the one set since.
#[test]
fn regression_each_backend_keeps_the_parent_it_was_made_under() {
    let seen: Rc<RefCell<Vec<NativeParent>>> = Rc::default();
    let s = seen.clone();
    register_native_view(
        TypeId::of::<MapProps>(),
        Rc::new(move |_payload, cx| {
            s.borrow_mut().push(cx.parent);
            Rc::new(Recorder(Rc::default()))
        }),
    );
    let mount = |shot: &Screenshotter| {
        let payload: Rc<dyn Any> = Rc::new(MapProps);
        shot.backend().borrow_mut().create_external(
            TypeId::of::<MapProps>(),
            "MapProps",
            &payload,
            &runtime_shared::accessibility::AccessibilityProps::default(),
        );
    };
    set_native_parent(None);
    let Some(late) = try_screenshotter(50, 50) else { return };
    set_native_parent(Some(NativeParent::WebCanvas { id: 1, logical_size: (50, 50) }));
    let Some(first) = try_screenshotter(50, 50) else { return };
    set_native_parent(Some(NativeParent::WebCanvas { id: 2, logical_size: (50, 50) }));
    let Some(second) = try_screenshotter(50, 50) else { return };

    mount(&first);
    mount(&second);
    mount(&late);
    set_native_parent(None);
    assert_eq!(
        *seen.borrow(),
        vec![NativeParent::WebCanvas { id: 1, logical_size: (50, 50) }, NativeParent::WebCanvas { id: 2, logical_size: (50, 50) }, NativeParent::WebCanvas { id: 2, logical_size: (50, 50) }]
    );
}

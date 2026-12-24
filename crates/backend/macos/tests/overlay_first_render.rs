//! Portals that are already open in the first build, on real AppKit.
//!
//! A portal container mounts itself into the host content view while the
//! tree is being built; the app root joins the same view afterwards, in
//! `finish`. The root has to go in below the portals already there.
//!
//! `modal`, `sheet`, popovers and menus are `overlay` / `anchored_overlay`
//! compositions, and those are `portal`s, so the three primitives cover them.
//!
//! The window is never ordered front. `harness = false`: AppKit views and
//! windows are main-thread only, and libtest runs cases on worker threads.
//!
//! ```sh
//! cargo test -p backend-macos --test overlay_first_render
//! ```

#[cfg(not(target_os = "macos"))]
fn main() {}

#[cfg(target_os = "macos")]
fn main() {
    imp::run();
}

#[cfg(target_os = "macos")]
mod imp {
    use std::cell::RefCell;
    use std::rc::Rc;

    use backend_macos::{MacosBackend, MacosNode};
    use objc2::rc::Retained;
    use objc2::{msg_send, msg_send_id, ClassType};
    use objc2_app_kit::{NSBackingStoreType, NSView, NSWindow, NSWindowStyleMask};
    use objc2_foundation::{CGPoint, CGRect, CGSize, MainThreadMarker, NSArray, NSString};
    use runtime_scene::{Element, Host};
    use runtime_shared::accessibility::AccessibilityProps;
    use runtime_shared::primitives::portal::{PortalTarget, ViewportPlacement};
    use runtime_shared::{AnchorTarget, Length, PointerEvents, Ref, StyleRules, ViewHandle};
    use runtime_vocabulary::builders;
    use runtime_vocabulary::caps::{LifecycleOps, PortalOps, StyleOps, ViewOps};
    use runtime_vocabulary::glue::primitives::overlay::{anchored_overlay, overlay};
    use runtime_vocabulary::glue::{self, IntoElement};

    const WINDOW_W: f64 = 400.0;
    const WINDOW_H: f64 = 600.0;
    const CARD: f32 = 100.0;

    fn sized(w: f32, h: f32) -> Rc<StyleRules> {
        Rc::new(StyleRules {
            width: Some(Length::Px(w).into()),
            height: Some(Length::Px(h).into()),
            ..Default::default()
        })
    }

    fn window(mtm: MainThreadMarker) -> (Retained<NSWindow>, Retained<NSView>) {
        let r = CGRect {
            origin: CGPoint { x: 0.0, y: 0.0 },
            size: CGSize { width: WINDOW_W, height: WINDOW_H },
        };
        let window: Retained<NSWindow> = unsafe {
            NSWindow::initWithContentRect_styleMask_backing_defer(
                mtm.alloc::<NSWindow>(),
                r,
                NSWindowStyleMask::Titled,
                NSBackingStoreType::NSBackingStoreBuffered,
                false,
            )
        };
        unsafe { window.setReleasedWhenClosed(false) };
        let content: Retained<NSView> = unsafe { msg_send_id![mtm.alloc::<NSView>(), initWithFrame: r] };
        window.setContentView(Some(&content));
        (window, content)
    }

    /// The first view at or under `view` whose accessibility label is `label`.
    fn labelled(view: &NSView, label: &str) -> Option<Retained<NSView>> {
        let own: Option<Retained<NSString>> = unsafe { msg_send_id![view, accessibilityLabel] };
        if own.is_some_and(|s| s.to_string() == label) {
            return Some(view.retain());
        }
        let subviews: Retained<NSArray<NSView>> = unsafe { msg_send_id![view, subviews] };
        subviews.iter().find_map(|v| labelled(v, label))
    }

    fn is_within(view: &NSView, ancestor: &NSView) -> bool {
        unsafe { msg_send![view, isDescendantOf: ancestor] }
    }

    /// The view a click at `pt` (in `space`'s coordinates) lands on, asked
    /// the way AppKit does: from the window's content view.
    fn hit(content: &NSView, space: &NSView, pt: CGPoint) -> Option<Retained<NSView>> {
        let sup = unsafe { content.superview() }.expect("the content view is in a window");
        let in_super: CGPoint = unsafe { msg_send![&sup, convertPoint: pt, fromView: space] };
        unsafe { msg_send_id![content, hitTest: in_super] }
    }

    fn centre(view: &NSView) -> CGPoint {
        let b: CGRect = unsafe { msg_send![view, bounds] };
        CGPoint { x: b.origin.x + b.size.width / 2.0, y: b.origin.y + b.size.height / 2.0 }
    }

    /// The index of the host subview that holds `view`: AppKit draws and
    /// hit-tests the host's subviews in this order, the last one on top.
    fn host_index(content: &NSView, view: &NSView) -> usize {
        let subviews: Retained<NSArray<NSView>> = unsafe { msg_send_id![content, subviews] };
        subviews.iter().position(|v| is_within(view, v)).expect("under the content view")
    }

    /// Mount `[page, open(card)]` the way an app boots, with the portal in
    /// the first build, and say what is wrong with the result, if anything.
    /// The page covers the window; `open` gets a ref to it to anchor to.
    fn first_render_problem(
        mtm: MainThreadMarker,
        open: impl FnOnce(Element, Ref<ViewHandle>) -> Element,
    ) -> Option<String> {
        let (window, content) = window(mtm);
        let backend = Rc::new(RefCell::new(MacosBackend::new(mtm)));
        backend.borrow_mut().set_host_root(content.clone());
        backend_macos::install_global_self(Rc::downgrade(&backend));
        let full = sized(WINDOW_W as f32, WINDOW_H as f32);
        let app = backend_macos::newcore::start(backend.clone(), |_| {}, move || {
            let anchor: Ref<ViewHandle> = Ref::new();
            let page = glue::view(vec![])
                .with_style(full.clone())
                .a11y_label("page".to_string())
                .bind(anchor)
                .into_element();
            let card = glue::view(vec![])
                .with_style(sized(CARD, CARD))
                .a11y_label("card".to_string())
                .into_element();
            glue::view(vec![page, open(card, anchor)]).with_style(full).into_element()
        });
        backend.borrow_mut().run_layout_pass_now();

        let page = labelled(&content, "page").expect("page mounted");
        let card = labelled(&content, "card").expect("card mounted");
        // An anchored portal hides its content until its tracker's first
        // display frame has placed it. Where it sits is not in question here.
        let mut up = Some(card.clone());
        while let Some(v) = up.filter(|v| !std::ptr::eq(&**v, &*content)) {
            let _: () = unsafe { msg_send![&v, setHidden: false] };
            up = unsafe { v.superview() };
        }
        let (page_at, card_at) = (host_index(&content, &page), host_index(&content, &card));
        let got = hit(&content, &card, centre(&card));
        let problem = if card_at < page_at {
            Some(format!("drawn under the app: portal at index {card_at}, app root at {page_at}"))
        } else if !got.as_ref().is_some_and(|v| is_within(v, &card)) {
            Some(format!("a click on the card lands on {got:?}"))
        } else {
            None
        };
        app.stop();
        window.close();
        problem
    }

    /// REGRESSION (#4033): `finish` appended the app root to the host view
    /// after the portals built with it, so a portal open at first render was
    /// drawn under the app and every click on it went to the page.
    fn regression_overlay_open_at_first_render_on_top_4033(mtm: MainThreadMarker) {
        let viewport = || PortalTarget::Viewport(ViewportPlacement::Center);
        let problems: Vec<String> = [
            ("overlay", first_render_problem(mtm, |card, _| overlay(vec![card]).into_element())),
            (
                "anchored_overlay",
                first_render_problem(mtm, |card, page| {
                    anchored_overlay(AnchorTarget::from(page), vec![card]).into_element()
                }),
            ),
            ("portal", first_render_problem(mtm, |card, _| builders::portal(viewport()).children(vec![card]).build())),
        ]
        .into_iter()
        .filter_map(|(name, problem)| Some(format!("{name}: {}", problem?)))
        .collect();
        assert!(problems.is_empty(), "open at first render must be on top of the app:\n{}", problems.join("\n"));
        println!("test regression_overlay_open_at_first_render_on_top_4033 ... ok");
    }

    fn view_of(node: &MacosNode) -> Retained<NSView> {
        match node {
            MacosNode::View(v) => v.clone(),
            MacosNode::Label(l) => Retained::into_super(Retained::into_super(l.clone())),
        }
    }

    /// Going in below the first-build portals must not undo `z_index`: a
    /// raised root is painted above a plain portal, so it takes the click,
    /// while a portal raised further stays on top of both.
    fn first_render_root_keeps_its_z_index(mtm: MainThreadMarker) {
        let (window, content) = window(mtm);
        let mut backend = MacosBackend::new(mtm);
        backend.set_host_root(content.clone());
        let a11y = AccessibilityProps::default();
        let raised_to = |z: i32, rules: &StyleRules| Rc::new(StyleRules { z_index: Some(z), ..rules.clone() });
        let portal = |backend: &mut MacosBackend, w: f32, z: i32| {
            let target = PortalTarget::Viewport(ViewportPlacement::Center);
            let mut portal = backend.create_portal(target, None, false, &a11y);
            let card = backend.create_view(&a11y);
            let auto = StyleRules { pointer_events: Some(PointerEvents::Auto), ..(*sized(w, CARD)).clone() };
            backend.apply_style(&card, &Rc::new(auto));
            let view = view_of(&card);
            backend.insert(&mut portal, card);
            // Click-through, so only the card can take a click.
            let rules = StyleRules { pointer_events: Some(PointerEvents::None), ..Default::default() };
            backend.apply_style(&portal, &raised_to(z, &rules));
            view
        };
        // Same centre: the wider one's ends stick out of the narrower one.
        let raised = portal(&mut backend, CARD, 5);
        let plain = portal(&mut backend, CARD * 2.0, 0);
        let root = backend.create_view(&a11y);
        backend.apply_style(&root, &raised_to(1, &sized(WINDOW_W as f32, WINDOW_H as f32)));
        let root_v = view_of(&root);
        backend.finish(root);
        backend.run_layout_pass_now();

        let at = |view: &NSView, x: f64| hit(&content, view, CGPoint { x, y: CARD as f64 / 2.0 });
        let got = at(&plain, 10.0);
        assert!(got.as_ref().is_some_and(|v| is_within(v, &root_v)), "the raised root covers a plain portal; got {got:?}");
        let got = at(&raised, 50.0);
        assert!(got.as_ref().is_some_and(|v| is_within(v, &raised)), "the portal raised above it stays on top; got {got:?}");
        window.close();
        println!("test first_render_root_keeps_its_z_index ... ok");
    }

    pub fn run() {
        // SAFETY: `harness = false` — `main` IS the main thread.
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        regression_overlay_open_at_first_render_on_top_4033(mtm);
        first_render_root_keeps_its_z_index(mtm);
    }
}

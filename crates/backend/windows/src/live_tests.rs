//! Live setters (#3943): a prop that changes after mount is written into the
//! node's existing state or control. Before them these trait methods were
//! `unimplemented!()` here, so the first change panicked.
//!
//! Runs on Windows only, like the rest of this crate's control tests.

use std::cell::Cell;
use std::rc::Rc;

use runtime_shared::accessibility::AccessibilityProps;
use runtime_shared::primitives::portal::{PortalTarget, ViewportPlacement};
use runtime_shared::{Color, PressActivation, ScrollAxis};
use runtime_vocabulary::caps::{
    ActivityIndicatorOps, InputOps, PortalOps, PressableOps, ScrollOps, SliderOps, TextInputOps, ViewOps,
};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, SendMessageW, WINDOW_EX_STYLE, WS_POPUP,
};

use crate::{NodeKind, WindowsBackend, PBM_GETBARCOLOR, TBM_GETPOS};

fn host() -> HWND {
    unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            PCWSTR(windows::core::w!("STATIC").as_ptr()),
            PCWSTR::null(),
            WS_POPUP,
            0,
            0,
            400,
            300,
            None,
            None,
            None,
            None,
        )
    }
    .expect("host window")
}

#[test]
fn live_setters_write_into_the_existing_nodes() {
    let host = host();
    let mut b = WindowsBackend::new(host);
    let a11y = AccessibilityProps::default();

    let on_press: Rc<dyn Fn()> = Rc::new(|| {});
    let pressable = PressableOps::create_pressable(&mut b, on_press.clone(), &a11y);
    PressableOps::set_pressable_activation(&mut b, &pressable, on_press, PressActivation::Down);
    assert!(matches!(&b.nodes[&pressable.id].kind, NodeKind::View(v) if v.activation == PressActivation::Down));

    let region = ViewOps::create_view(&mut b, &a11y);
    InputOps::set_preserves_focus(&mut b, &region, true);
    assert!(b.focus_views.preserves(region.id));
    InputOps::set_preserves_focus(&mut b, &region, false);
    assert!(!b.focus_views.preserves(region.id));

    let scroller = ScrollOps::create_scroll_view(&mut b, ScrollAxis::Vertical, None, &a11y);
    ScrollOps::observe_scroll_end(&mut b, &scroller, false, 10.0, Rc::new(|| {}));
    ScrollOps::update_scroll_end_threshold(&mut b, &scroller, 80.0);
    assert!(matches!(
        &b.nodes[&scroller.id].kind,
        NodeKind::View(v) if v.scroll.as_ref().and_then(|s| s.end.as_ref()).is_some_and(|e| e.threshold == 80.0)
    ));

    // The slider reports nothing for writes from code; its thumb follows
    // the range it now has.
    let reported = Rc::new(Cell::new(0));
    let count = reported.clone();
    let slider = SliderOps::create_slider(
        &mut b,
        0.5,
        0.0,
        1.0,
        None,
        Rc::new(move |_| count.set(count.get() + 1)),
        &a11y,
    );
    let bar = b.nodes[&slider.id].hwnd().expect("a trackbar");
    let pos = || unsafe { SendMessageW(bar, TBM_GETPOS, Some(WPARAM(0)), Some(LPARAM(0))) }.0;
    SliderOps::update_slider_range(&mut b, &slider, 0.0, 10.0, None);
    SliderOps::update_slider_value(&mut b, &slider, 2.5);
    assert_eq!(pos(), 250);
    assert_eq!(reported.get(), 0);

    let spinner = ActivityIndicatorOps::create_activity_indicator(&mut b, Default::default(), None, &a11y);
    let progress = b.nodes[&spinner.id].hwnd().expect("a bar");
    let bar_color = || unsafe { SendMessageW(progress, PBM_GETBARCOLOR, None, None) }.0;
    let themed = bar_color();
    ActivityIndicatorOps::update_activity_indicator_color(&mut b, &spinner, Some(&Color("#ff0000".into())));
    assert_eq!(bar_color(), 0x0000ff, "a COLORREF is BGR");
    ActivityIndicatorOps::update_activity_indicator_color(&mut b, &spinner, None);
    assert_eq!(bar_color(), themed);

    let area = TextInputOps::create_text_area(&mut b, "", None, true, Some(1), None, Rc::new(|_| {}), None, &a11y);
    TextInputOps::update_text_area_layout(&mut b, &area, true, Some(5), None);
    assert_eq!(b.text_area_rows[&area.id], (Some(5), None));

    let portal = PortalOps::create_portal(
        &mut b,
        PortalTarget::Viewport(ViewportPlacement::Center),
        None,
        false,
        &a11y,
    );
    let before = b.portals.get(portal.id).expect("a portal").base.clone();
    PortalOps::update_portal_target(&mut b, &portal, PortalTarget::Viewport(ViewportPlacement::Top));
    assert_ne!(b.portals.get(portal.id).expect("a portal").base.justify_content, before.justify_content);

    drop(b);
    unsafe { DestroyWindow(host).unwrap() };
}

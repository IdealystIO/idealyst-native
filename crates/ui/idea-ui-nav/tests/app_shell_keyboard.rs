//! `AppShell` puts the soft keyboard away when its drawer opens (#4314).
//!
//! Mounted on the recording host with a real `text_input` in the page. The
//! host logs the field's `blur`, which is the call each backend answers by
//! taking focus and hiding the keyboard; a keyboard itself needs a device.

use host_mock::Harness;
use idea_theme::theme::{install_idea_theme, light_theme};
use idea_ui_nav::{AppShell, AppShellProps};
use runtime_core::{signal, ui, viewport_size, Element, Reactive, Signal, ViewportSize};

const PHONE: f32 = 390.0;
const DESKTOP: f32 = 1280.0;

struct Fx {
    h: Harness,
    is_open: Signal<bool>,
    width: Signal<ViewportSize>,
    /// Keeps the tree mounted.
    _realized: Box<dyn std::any::Any>,
}

/// A shell whose page has a focused field.
fn typing_in(width: f32, open: bool, props: impl FnOnce() -> AppShellProps) -> Fx {
    let h = Harness::new();
    let size = |width| ViewportSize { width, height: 844.0 };
    let (root, is_open, viewport) = h.world.enter(|| {
        install_idea_theme(light_theme());
        let viewport = viewport_size();
        viewport.set(size(width));
        let is_open = signal(open);
        let name = signal(String::new());
        let field = ui! { text_input(value = name, on_change = move |v: String| name.set(v)) };
        let root: Element = AppShell(AppShellProps { is_open, children: vec![field], ..props() });
        (root, is_open, viewport)
    });
    let realized = h.mount(root);
    h.flush();
    h.text_input_focus_handler(0)(true);
    host_mock::take_handle_log();
    Fx { h, is_open, width: viewport, _realized: Box::new(realized) }
}

impl Fx {
    /// How often the field was blurred while `f` and its flush ran.
    fn blurs(&self, f: impl FnOnce()) -> usize {
        self.h.world.enter(f);
        self.h.flush();
        host_mock::take_handle_log().iter().filter(|l| l.starts_with("blur ")).count()
    }
}

/// The bug: the drawer slid in with the keyboard still over it. It opened by
/// a write to `is_open`, the one route every opening goes through.
#[test]
fn regression_4314_opening_the_drawer_dismisses_the_keyboard() {
    let fx = typing_in(PHONE, false, AppShellProps::default);
    assert_eq!(fx.blurs(|| fx.is_open.set(true)), 1, "opening dismisses");
    assert_eq!(fx.blurs(|| fx.is_open.set(false)), 0, "closing doesn't");
    assert_eq!(fx.blurs(|| fx.is_open.set(true)), 1, "every opening does");
}

#[test]
fn dismiss_keyboard_off_leaves_the_field_focused() {
    let fx = typing_in(PHONE, false, || AppShellProps {
        dismiss_keyboard: Reactive::Static(false),
        ..Default::default()
    });
    assert_eq!(fx.blurs(|| fx.is_open.set(true)), 0);
}

/// Pinned, `is_open` shows nothing, so writing it isn't an opening. Nor is
/// the window narrowing onto a drawer already open, or mounting open.
#[test]
fn only_an_opening_drawer_dismisses() {
    let fx = typing_in(DESKTOP, false, AppShellProps::default);
    assert_eq!(fx.blurs(|| fx.is_open.set(true)), 0, "pinned");
    let narrow = || fx.width.set(ViewportSize { width: PHONE, height: 844.0 });
    assert_eq!(fx.blurs(narrow), 0, "narrowed past the pin");

    let fx = typing_in(PHONE, true, AppShellProps::default);
    assert_eq!(fx.blurs(|| ()), 0, "mounted open");
}

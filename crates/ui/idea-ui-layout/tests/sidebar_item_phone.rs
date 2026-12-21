//! LumiTask #3778: the arena's design-judgment calibration measured, in
//! headless Chromium at 390, a `SidebarItem` 34 tall (under the 44 phone
//! tap target) and the initial an item without an icon draws in the
//! glyph's seat at 4.36:1 on the active row's wash (under WCAG AA's
//! 4.5:1). Sizes are checked by real layout (`tests/common`: host-mock tree
//! mirrored into Taffy); the contrast from the stock themes' tokens.

mod common;

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use common::lay_out;
use idea_ui::touch::MIN_TOUCH_TARGET_PX;
use idea_ui::{dark_theme, install_idea_theme, light_theme, IdeaThemeDefaults};
use idea_ui_layout::{SidebarItem, SidebarState};
use runtime_core::{ui, viewport_size, Element, StyleRules, ViewportSize};
use runtime_shared::color::{parse, Rgba};

const PHONE: f32 = 390.0;
const DESKTOP: f32 = 1440.0;
const HEIGHT: f32 = 800.0;

/// WCAG AA for normal-size text.
const WCAG_AA_TEXT: f64 = 4.5;

const GLYPH: runtime_core::IconData = icons_lucide::PLUS;

fn item(icon: Option<runtime_core::IconData>) -> Element {
    let sidebar = SidebarState::default();
    let go: Rc<dyn Fn()> = Rc::new(|| {});
    // Wrapped: the item's root is a Tooltip's anchor, which takes no
    // layout of its own.
    ui! { view { SidebarItem(sidebar = sidebar, icon = icon, label = "Projects".to_string(), on_press = go) } }
}

/// The item's row (the pressable) is at least 44 tall on a phone, where
/// the sidebar is a drawer, and keeps its natural height on a desktop.
#[test]
fn regression_3778_sidebar_item_meets_the_phone_tap_target() {
    for icon in [Some(GLYPH), None] {
        let phone = lay_out(PHONE, HEIGHT, || item(icon));
        let row = phone.frame("pressable");
        assert!(row.height >= MIN_TOUCH_TARGET_PX, "row is {} tall at 390:\n{}", row.height, phone.h.tree(phone.root));
        let desktop = lay_out(DESKTOP, HEIGHT, || item(icon));
        assert!(desktop.frame("pressable").height < MIN_TOUCH_TARGET_PX, "the floor is released on a desktop");
    }
}

fn luminance(c: Rgba) -> f64 {
    let lin = |v: u8| {
        let s = f64::from(v) / 255.0;
        if s <= 0.04045 { s / 12.92 } else { ((s + 0.055) / 1.055).powf(2.4) }
    };
    0.2126 * lin(c.r) + 0.7152 * lin(c.g) + 0.0722 * lin(c.b)
}

fn contrast(a: Rgba, b: Rgba) -> f64 {
    let (la, lb) = (luminance(a), luminance(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

/// The ink the initial is drawn in, under `theme`: the color the host was
/// given for the `P` text in the glyph's seat.
fn initial_ink(theme: IdeaThemeDefaults) -> Rgba {
    let h = host_mock::Harness::new();
    let styles: Rc<RefCell<HashMap<u32, StyleRules>>> = Rc::default();
    {
        let styles = styles.clone();
        h.set_style_line(move |n, rules| {
            styles.borrow_mut().insert(n, rules.clone());
            format!("apply_style n{n}")
        });
    }
    let tree = h.world.enter(|| {
        install_idea_theme(theme);
        viewport_size().set(ViewportSize::new(PHONE, HEIGHT));
        item(None)
    });
    let _realized = h.mount(tree);
    h.flush();
    let root = h.live_roots()[0];
    let initial = common::find(&h, root, "text \"P\"").unwrap_or_else(|| panic!("no initial:\n{}", h.tree(root)));
    let color = styles.borrow()[&initial].color.clone().expect("the initial carries its own ink");
    let hex = h.world.enter(|| color.resolve().0);
    parse(&hex).expect("a parseable color")
}

/// The initial meets WCAG AA on every surface a sidebar row stands on, in
/// both stock themes: the sidebar's surface (`Flat`), the ground
/// (`Raised`) and the wash of the active, hovered or focused row.
#[test]
fn regression_3778_sidebar_initial_meets_wcag_aa_on_every_sidebar_surface() {
    for (name, theme) in [("light", light_theme()), ("dark", dark_theme())] {
        let c = &theme.colors;
        let grounds = [
            ("surface (Flat)", c.surface.value().0.clone()),
            ("background (Raised)", c.background.value().0.clone()),
            ("surface_alt (active row)", c.surface_alt.value().0.clone()),
        ];
        let ink = initial_ink(theme.clone());
        for (ground, hex) in grounds {
            let ratio = contrast(ink, parse(&hex).expect("a parseable surface"));
            assert!(ratio >= WCAG_AA_TEXT, "{name}: the initial is {ratio:.2}:1 on {ground}");
        }
    }
}

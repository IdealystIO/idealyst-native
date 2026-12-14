//! The keyboard in an open menu: ArrowDown and ArrowUp move a highlight
//! over its rows (wrapping), Home and End jump to the first and last, and
//! Enter or Space picks the highlighted row. `Menu`, its `SubMenu` flyouts
//! and `Select` share it.
//!
//! A `SubMenu`'s own row ([`key_submenu_row`]) is one of its menu's rows:
//! ArrowRight, Enter or Space opens its flyout, which lights its first row.
//! In a flyout ([`key_flyout_panel`]) ArrowLeft closes it, and the highlight
//! is back on the row that opened it. Escape does the same through the
//! flyout's `on_dismiss`, which every backend calls for the topmost overlay;
//! it is not handled here as well, since doing it twice would close the menu
//! under the flyout too wherever the backend flushes between the two.
//!
//! A menu row is not a focus stop and a menu panel takes no focus (it must
//! not blur a field it was opened from, such as a table cell's editor), so
//! the keys come through the app-level `on_key`, as the table's current cell
//! does. Every open panel listens while it lives, but only the TOPMOST one
//! (the last mounted: a flyout over its menu) acts on a key.
//!
//! Rows register themselves ([`key_row`]) and panels theirs
//! ([`key_panel`]). A row is built by the menu's caller, before the panel
//! it lands in, so it has no handle on its panel: which rows are a panel's
//! is geometric, as for press-drag-release (`press_drag`). A panel's rows
//! span its width, which another panel's rows, offset to the side, do not.
//! They are taken in on-screen order, top to bottom.
//!
//! The highlight is the row's `lit` signal, the one a dragged press lights,
//! so the row draws it with the same wash; a pointer moving over the rows
//! takes it over from there. A disabled row measures as `None` and is
//! passed over.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use runtime_core::{on_key, on_scope_drop, text_entry_focused, AppKeyEvent, KeyOutcome, Signal, ViewportRect};

type RectFn = Rc<dyn Fn() -> Option<ViewportRect>>;

struct KeyRow {
    rect: RectFn,
    lit: Signal<bool>,
    pick: Rc<dyn Fn()>,
    /// A `SubMenu`'s row: `pick` opens its flyout, ArrowRight does too, and
    /// the row keeps its highlight while the flyout is open.
    opens: bool,
}

struct KeyPanel {
    rect: RectFn,
    /// Scroll the panel so a row's rect is in view.
    reveal: Rc<dyn Fn(ViewportRect)>,
    /// A flyout's way back to its menu (ArrowLeft); `None` for a menu.
    back: Option<Rc<dyn Fn()>>,
}

runtime_tls::thread_local! {
    static ROWS: RefCell<Vec<(u64, Rc<KeyRow>)>> = const { RefCell::new(Vec::new()) };
    /// Open panels in mount order (bottom to top).
    static PANELS: RefCell<Vec<(u64, Rc<KeyPanel>)>> = const { RefCell::new(Vec::new()) };
    static NEXT: Cell<u64> = const { Cell::new(0) };
}

fn next_id() -> u64 {
    NEXT.with(|n| {
        n.set(n.get() + 1);
        n.get()
    })
}

/// Takes its row or panel off the lists when the scope that registered it
/// drops.
struct Entry {
    id: u64,
    panel: bool,
}

impl Drop for Entry {
    fn drop(&mut self) {
        let id = self.id;
        if self.panel {
            let _ = PANELS.try_with(|l| {
                if let Ok(mut l) = l.try_borrow_mut() {
                    l.retain(|(i, _)| *i != id);
                }
            });
        } else {
            let _ = ROWS.try_with(|l| {
                if let Ok(mut l) = l.try_borrow_mut() {
                    l.retain(|(i, _)| *i != id);
                }
            });
        }
    }
}

/// Make a menu row reachable from the keyboard for as long as the calling
/// scope lives: `lit` is its highlight, `pick` what Enter and Space do on
/// it, `rect` where it is (`None` while it can't be picked).
pub(crate) fn key_row(rect: impl Fn() -> Option<ViewportRect> + 'static, lit: Signal<bool>, pick: Rc<dyn Fn()>) {
    add_row(KeyRow { rect: Rc::new(rect), lit, pick, opens: false });
}

/// [`key_row`] for a `SubMenu`'s own row: `open` opens its flyout (on
/// ArrowRight, Enter or Space), and the row stays lit while it is open, so
/// closing the flyout puts the highlight back on it.
pub(crate) fn key_submenu_row(rect: impl Fn() -> Option<ViewportRect> + 'static, lit: Signal<bool>, open: Rc<dyn Fn()>) {
    add_row(KeyRow { rect: Rc::new(rect), lit, pick: open, opens: true });
}

fn add_row(row: KeyRow) {
    let id = next_id();
    ROWS.with(|r| r.borrow_mut().push((id, Rc::new(row))));
    let entry = Entry { id, panel: false };
    on_scope_drop(move || drop(entry));
}

/// Make a menu panel drive its rows from the keyboard for as long as the
/// calling scope lives. `reveal` scrolls the panel's rows so a row's rect is
/// in view.
pub(crate) fn key_panel(rect: impl Fn() -> Option<ViewportRect> + 'static, reveal: impl Fn(ViewportRect) + 'static) {
    add_panel(KeyPanel { rect: Rc::new(rect), reveal: Rc::new(reveal), back: None });
}

/// [`key_panel`] for a `SubMenu` flyout: ArrowLeft runs `back`, which closes
/// the flyout and lights the row that opened it.
pub(crate) fn key_flyout_panel(
    rect: impl Fn() -> Option<ViewportRect> + 'static,
    reveal: impl Fn(ViewportRect) + 'static,
    back: Rc<dyn Fn()>,
) {
    add_panel(KeyPanel { rect: Rc::new(rect), reveal: Rc::new(reveal), back: Some(back) });
}

fn add_panel(panel: KeyPanel) {
    let id = next_id();
    PANELS.with(|p| p.borrow_mut().push((id, Rc::new(panel))));
    let entry = Entry { id, panel: true };
    on_scope_drop(move || drop(entry));
    on_key(move |ev| panel_key(id, ev));
}

/// How far a row may poke past its panel's sides and still be that
/// panel's row (sub-pixel layout rounding).
const ROW_IN_PANEL_SLACK: f32 = 1.0;

/// What a key does to a menu's highlight.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum KeyStep {
    /// Highlight the row at this index.
    Move(usize),
    /// Pick the row at this index.
    Pick(usize),
    /// Open the row at this index, if it is a `SubMenu`'s (ArrowRight).
    Open(usize),
    /// Back out of a flyout to the menu it opened from (ArrowLeft).
    Back,
    /// Not a menu key here.
    None,
}

/// The highlight step for `key` over `count` rows, `current` lit. Pure.
/// `typing` is true while a text field holds the keyboard (a menu's search
/// header): Home, End, Space and the side arrows are the field's then.
pub(crate) fn key_step(key: &str, count: usize, current: Option<usize>, typing: bool) -> KeyStep {
    if count == 0 {
        return KeyStep::None;
    }
    let last = count - 1;
    match key {
        "ArrowDown" => KeyStep::Move(current.map_or(0, |i| if i >= last { 0 } else { i + 1 })),
        "ArrowUp" => KeyStep::Move(current.map_or(last, |i| if i == 0 { last } else { i - 1 })),
        "Home" if !typing => KeyStep::Move(0),
        "End" if !typing => KeyStep::Move(last),
        "Enter" => current.map_or(KeyStep::None, KeyStep::Pick),
        " " if !typing => current.map_or(KeyStep::None, KeyStep::Pick),
        "ArrowRight" if !typing => current.map_or(KeyStep::None, KeyStep::Open),
        "ArrowLeft" if !typing => KeyStep::Back,
        _ => KeyStep::None,
    }
}

fn panel_key(id: u64, ev: &AppKeyEvent) -> KeyOutcome {
    if !ev.is_press() || ev.alt || ev.ctrl || ev.meta {
        return KeyOutcome::Default;
    }
    // Snapshots: a rect read can run backend code, and a pick closes menus.
    let top = PANELS.with(|p| p.borrow().last().cloned());
    let Some((top_id, panel)) = top else { return KeyOutcome::Default };
    if top_id != id {
        return KeyOutcome::Default;
    }
    let Some(area) = (panel.rect)() else { return KeyOutcome::Default };
    let rows: Vec<Rc<KeyRow>> = ROWS.with(|r| r.borrow().iter().map(|(_, row)| row.clone()).collect());
    let mut rows: Vec<(ViewportRect, Rc<KeyRow>)> = rows
        .into_iter()
        .filter_map(|row| {
            let r = (row.rect)()?;
            let inside = r.width > 0.0
                && r.height > 0.0
                && r.x >= area.x - ROW_IN_PANEL_SLACK
                && r.x + r.width <= area.x + area.width + ROW_IN_PANEL_SLACK;
            inside.then_some((r, row))
        })
        .collect();
    rows.sort_by(|a, b| a.0.y.total_cmp(&b.0.y));
    let current = rows.iter().position(|(_, row)| row.lit.peek());
    match key_step(&ev.key, rows.len(), current, text_entry_focused()) {
        KeyStep::Move(i) => {
            for (k, (_, row)) in rows.iter().enumerate() {
                if row.lit.peek() != (k == i) {
                    row.lit.set(k == i);
                }
            }
            (panel.reveal)(rows[i].0);
            KeyOutcome::PreventDefault
        }
        KeyStep::Pick(i) => {
            let row = rows[i].1.clone();
            // A submenu row keeps its highlight: focus comes back to it when
            // its flyout closes.
            if !row.opens {
                row.lit.set(false);
            }
            (row.pick)();
            KeyOutcome::PreventDefault
        }
        KeyStep::Open(i) if rows[i].1.opens => {
            let open = rows[i].1.pick.clone();
            open();
            KeyOutcome::PreventDefault
        }
        KeyStep::Back => match &panel.back {
            Some(back) => {
                let back = back.clone();
                back();
                KeyOutcome::PreventDefault
            }
            None => KeyOutcome::Default,
        },
        KeyStep::Open(_) | KeyStep::None => KeyOutcome::Default,
    }
}

/// The scroll offset that brings `row` into a scroller whose content starts
/// at `content_top` (on screen, already scrolled by `offset`) and shows
/// `visible` px of it. `None` when the row is already in view. Pure.
pub(crate) fn reveal_offset(row: ViewportRect, content_top: f32, offset: f32, visible: f32) -> Option<f32> {
    let top = row.y - content_top;
    let bottom = top + row.height;
    if top < offset {
        Some(top.max(0.0))
    } else if bottom > offset + visible {
        Some(bottom - visible)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arrows_wrap_and_start_from_the_edge_nearest_the_key() {
        assert_eq!(key_step("ArrowDown", 3, None, false), KeyStep::Move(0));
        assert_eq!(key_step("ArrowUp", 3, None, false), KeyStep::Move(2));
        assert_eq!(key_step("ArrowDown", 3, Some(2), false), KeyStep::Move(0));
        assert_eq!(key_step("ArrowUp", 3, Some(0), false), KeyStep::Move(2));
        assert_eq!(key_step("ArrowDown", 3, Some(0), false), KeyStep::Move(1));
    }

    #[test]
    fn home_end_and_space_belong_to_a_focused_field() {
        assert_eq!(key_step("Home", 3, Some(1), false), KeyStep::Move(0));
        assert_eq!(key_step("End", 3, Some(1), false), KeyStep::Move(2));
        assert_eq!(key_step("Home", 3, Some(1), true), KeyStep::None);
        assert_eq!(key_step(" ", 3, Some(1), true), KeyStep::None);
        assert_eq!(key_step(" ", 3, Some(1), false), KeyStep::Pick(1));
        // The arrows and Enter still drive the rows from a search field.
        assert_eq!(key_step("ArrowDown", 3, Some(1), true), KeyStep::Move(2));
        assert_eq!(key_step("Enter", 3, Some(1), true), KeyStep::Pick(1));
    }

    #[test]
    fn the_side_arrows_open_and_back_out_unless_a_field_is_typing() {
        assert_eq!(key_step("ArrowRight", 3, Some(1), false), KeyStep::Open(1));
        assert_eq!(key_step("ArrowRight", 3, None, false), KeyStep::None);
        assert_eq!(key_step("ArrowLeft", 3, None, false), KeyStep::Back);
        assert_eq!(key_step("ArrowRight", 3, Some(1), true), KeyStep::None);
        assert_eq!(key_step("ArrowLeft", 3, Some(1), true), KeyStep::None);
    }

    #[test]
    fn enter_with_nothing_highlighted_is_not_the_menus() {
        assert_eq!(key_step("Enter", 3, None, false), KeyStep::None);
        assert_eq!(key_step("ArrowDown", 0, None, false), KeyStep::None);
    }

    #[test]
    fn reveal_scrolls_only_a_row_out_of_view() {
        let row = |y: f32| ViewportRect { x: 0.0, y, width: 100.0, height: 30.0 };
        // Content starts at 100 on screen; 90 px visible, scrolled by 0.
        assert_eq!(reveal_offset(row(100.0), 100.0, 0.0, 90.0), None);
        assert_eq!(reveal_offset(row(190.0), 100.0, 0.0, 90.0), Some(30.0), "below: its bottom to the bottom");
        assert_eq!(reveal_offset(row(130.0), 100.0, 60.0, 90.0), Some(30.0), "above: its top to the top");
    }
}

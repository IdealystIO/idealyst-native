//! On-device check of an end-anchored `flat_list` (`ListAnchor::End`) on
//! Android's `RecyclerView`; `run.sh` drives it.
//!
//! Rows have a known size (50dp unless grown) and show `row <key>` at their
//! top, so `run.sh` can tell from the screen where each row sits. Buttons
//! change the data or scroll through the list's `VirtualizerHandle`; "Read"
//! copies the handle's `scroll_offset` / `is_at_end` into the status line,
//! which also shows the `on_at_end` transitions (`T` / `F`) and the
//! `on_start_reached` count.
//!
//! Bug it guards: an end-anchored list that opens at index 0, loses its pin
//! when rows arrive or the last row grows, moves a scrolled-up reader when a
//! page is prepended, or leaves short content at the top.
//!
//! "Chat" adds a second end-anchored list whose rows are MEASURED (a label,
//! `chat <n>`, sized by its content), and "Jump" scrolls it to row 100 of 300 with
//! `scroll_to_index`. Guards #2930: such a row was measured by its label's
//! own height when bound and grown to its layout frame a pass later, and the
//! end anchor turned the growth of every row in view into a scroll, so the
//! jump landed rows away from row 30.

use std::cell::RefCell;
use std::rc::Rc;

use runtime_core::{
    flat_list, signal, stylesheet, ui, Element, FlatListItemSize, ListAnchor, VirtualizerHandle,
};

stylesheet! {
    pub Bar<()> {
        base(_t) {
            flex_direction: runtime_core::FlexDirection::Row,
        }
    }
}

stylesheet! {
    /// A list styled 400 tall is 400 tall, not the screen's leftover (#901).
    pub List<()> {
        base(_t) {
            height: 400.0,
        }
    }
}

stylesheet! {
    pub ChatList<()> {
        base(_t) {
            height: 250.0,
        }
    }
}

/// `(key, height)`.
type Item = (u64, f32);

fn rows(keys: std::ops::Range<u64>) -> Vec<Item> {
    keys.map(|k| (k, 50.0)).collect()
}

pub fn app() -> Element {
    let data = signal(rows(0..60));
    let offset = signal(-1.0f32);
    let at_end = signal(false);
    let events = signal(String::new());
    let starts = signal(0u32);
    let handle: Rc<RefCell<Option<VirtualizerHandle>>> = Rc::default();
    let h = handle.clone();
    let read = move || {
        if let Some(h) = h.borrow().as_ref() {
            offset.set(h.scroll_offset().1.round());
            at_end.set(h.is_at_end());
        }
    };
    let (h1, h2, h3) = (handle.clone(), handle.clone(), handle.clone());
    let keep = handle.clone();
    let chat = signal(false);
    let chat_rows = signal((0..300u64).collect::<Vec<u64>>());
    let chat_handle: Rc<RefCell<Option<VirtualizerHandle>>> = Rc::default();
    let (jump, chat_keep) = (chat_handle.clone(), chat_handle.clone());
    ui! {
        view {
            text { "offset: {offset}, at_end: {at_end}, events: {events}, starts: {starts}" }
            view(style = Bar()) {
                button(label = "Read".to_string(), on_click = read.clone())
                button(label = "Append".to_string(), on_click = move || data.update(|d| {
                    let mut d = d.clone();
                    let next = d.iter().map(|r| r.0).filter(|k| *k < 1000).max().map_or(0, |k| k + 1);
                    d.push((next, 50.0));
                    d
                }))
                button(label = "Prepend".to_string(), on_click = move || data.update(|d| {
                    let mut d = d.clone();
                    let first = d.iter().map(|r| r.0).filter(|k| *k >= 1000).min().unwrap_or(2000);
                    let page: Vec<Item> = (first - 10..first).map(|k| (k, 50.0)).collect();
                    d.splice(0..0, page);
                    d
                }))
                button(label = "Grow".to_string(), on_click = move || data.update(|d| {
                    let mut d = d.clone();
                    if let Some(last) = d.last_mut() {
                        last.1 = 120.0;
                    }
                    d
                }))
            }
            view(style = Bar()) {
                button(label = "Up".to_string(), on_click = move || {
                    if let Some(h) = h1.borrow().as_ref() { h.scroll_to(0.0, 1200.0) }
                })
                button(label = "Top".to_string(), on_click = move || {
                    if let Some(h) = h2.borrow().as_ref() { h.scroll_to(0.0, 0.0) }
                })
                button(label = "End".to_string(), on_click = move || {
                    if let Some(h) = h3.borrow().as_ref() { h.scroll_to_end() }
                })
                button(label = "Short".to_string(), on_click = move || data.set(rows(0..3)))
                button(label = "Mixed".to_string(), on_click = move || {
                    data.set((0..60).map(|k| (k, 30.0 + (k % 7) as f32 * 20.0)).collect())
                })
            }
            view(style = Bar()) {
                button(label = "Chat".to_string(), on_click = move || chat.set(true))
                button(label = "Jump".to_string(), on_click = move || {
                    if let Some(h) = jump.borrow().as_ref() { h.scroll_to_index(100) }
                })
            }
            flat_list(
                data = data,
                key = |_, r: &Item| r.0,
                size = FlatListItemSize::Known(Rc::new(|_, r: &Item| r.1)),
                render = |_, r: &Item| ui! { view { text { format!("row {}", r.0) } } },
                style = List(),
                anchor = ListAnchor::End,
                on_at_end = move |v: bool| events.update(|e| format!("{e}{}", if v { 'T' } else { 'F' })),
                on_start_reached = move || starts.set(starts.get() + 1),
                start_reached_threshold = 100.0,
            )
            .on_handle(move |h| *keep.borrow_mut() = Some(h))
            if chat.get() {
                flat_list(
                    data = chat_rows,
                    key = |_, k: &u64| *k,
                    size = FlatListItemSize::Measured(Rc::new(|_, _| 48.0)),
                    render = |_, k: &u64| ui! { view { text { format!("chat {k}") } } },
                    style = ChatList(),
                    anchor = ListAnchor::End,
                )
                .on_handle({
                    let chat_keep = chat_keep.clone();
                    move |h| *chat_keep.borrow_mut() = Some(h)
                })
            }
        }
    }
}

pub fn register_scene_extensions<H: runtime_scene::Host>(_registry: &mut runtime_scene::Registry<H>) {}

pub fn scene_app() -> Element {
    app()
}

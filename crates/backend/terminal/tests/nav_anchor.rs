//! In-page anchors on the terminal backend (#3925): `navigate("#team")`
//! scrolls the page so the `team` section sits under the scroller's
//! `scroll_padding_top` plus its own `scroll_margin_top`.
//!
//! Before, the terminal reported no window frames (`absolute_frame` was
//! the trait's `None`) and kept the trait's no-op scroll writes, so an
//! anchor set the URL and never scrolled. Mounted through
//! `newcore::start` with the real vocabulary: the reveal waits for the
//! host's next composed frame (`render_to_grid`), which hands it to the
//! next microtask.

// idealyst-lint-disable-file prefer-ui-macro -- backend tests build through the vocabulary builders; a backend crate doesn't depend on the author surface that provides `ui!`

use std::cell::RefCell;
use std::rc::Rc;

use backend_terminal::TerminalBackend;
use runtime_shared::primitives::scroll_view::ScrollViewHandle;
use runtime_shared::{Length, StyleRules, Tokenized};

mod test_scheduler {
    use runtime_shared::scheduling::{ScheduleHandle, Scheduler};
    use std::cell::RefCell;
    use std::collections::VecDeque;

    thread_local! {
        static QUEUE: RefCell<VecDeque<Box<dyn FnOnce() + 'static>>> = RefCell::new(VecDeque::new());
    }

    struct NoopHandle;
    impl ScheduleHandle for NoopHandle {
        fn cancel(&mut self) {}
    }

    struct QueueScheduler;
    impl Scheduler for QueueScheduler {
        fn schedule_microtask(&self, f: Box<dyn FnOnce() + 'static>) {
            QUEUE.with(|q| q.borrow_mut().push_back(f));
        }
        fn after_animation_frame(&self, _f: Box<dyn FnOnce() + 'static>) -> Box<dyn ScheduleHandle> {
            Box::new(NoopHandle)
        }
        fn after_ms(&self, _delay_ms: i32, _f: Box<dyn FnOnce() + 'static>) -> Box<dyn ScheduleHandle> {
            Box::new(NoopHandle)
        }
        fn raf_loop(&self, _f: Box<dyn FnMut() + 'static>) -> Box<dyn ScheduleHandle> {
            Box::new(NoopHandle)
        }
    }

    pub fn ensure_installed() {
        if !runtime_shared::scheduling::is_scheduler_installed() {
            runtime_shared::scheduling::install_scheduler(Box::new(QueueScheduler));
        }
    }

    /// Drain-until-empty, as host-terminal's tick does.
    pub fn drain() {
        while let Some(task) = QUEUE.with(|q| q.borrow_mut().pop_front()) {
            task();
        }
    }
}

use test_scheduler::drain;

/// The band a sticky header covers, and the section's own gap.
const PADDING: f32 = 2.0;
const MARGIN: f32 = 1.0;
/// Rows of filler above the section.
const ABOVE: f32 = 30.0;

fn rows(h: f32) -> StyleRules {
    StyleRules {
        height: Some(Tokenized::Literal(Length::Px(h))),
        // A declared height is not a floor in a column; keep it.
        flex_shrink: Some(Tokenized::Literal(0.0)),
        ..Default::default()
    }
}

struct Page {
    backend: Rc<RefCell<TerminalBackend>>,
    _app: backend_terminal::newcore::NewCoreApp,
    /// Every offset the author's `on_scroll` saw.
    scrolled: Rc<RefCell<Vec<(f32, f32)>>>,
    handle: Rc<RefCell<Option<ScrollViewHandle>>>,
}

impl Page {
    /// A 20×10 terminal filled by one page scroller holding `ABOVE` rows of filler,
    /// the 3-row `team` section and 20 more rows.
    fn mount() -> Page {
        test_scheduler::ensure_installed();
        let backend = Rc::new(RefCell::new(TerminalBackend::new()));
        backend_terminal::install_global_self(Rc::downgrade(&backend));
        backend.borrow_mut().set_viewport(20, 10);
        let scrolled: Rc<RefCell<Vec<(f32, f32)>>> = Rc::default();
        let handle: Rc<RefCell<Option<ScrollViewHandle>>> = Rc::default();
        let (log, fill) = (scrolled.clone(), handle.clone());
        let app = backend_terminal::newcore::start(backend.clone(), |_| {}, move || {
            use runtime_vocabulary::builders::{scroll_view, text, view};
            let screen = StyleRules {
                width: Some(Tokenized::Literal(Length::Px(20.0))),
                height: Some(Tokenized::Literal(Length::Px(10.0))),
                ..Default::default()
            };
            let page = scroll_view()
                .scroll_padding_top(PADDING)
                .on_scroll(move |x, y| log.borrow_mut().push((x, y)))
                .on_handle(move |h| *fill.borrow_mut() = Some(h))
                .child(view().style(rows(ABOVE)).child(text().content("intro").build()).build())
                .child(
                    view()
                        .anchor("team")
                        .scroll_margin_top(MARGIN)
                        .style(rows(3.0))
                        .child(text().content("team").build())
                        .build(),
                )
                .child(view().style(rows(20.0)).build())
                .build();
            view().style(screen).child(page).build()
        });
        drain();
        let page = Page { backend, _app: app, scrolled, handle };
        page.frame();
        page
    }

    /// One host frame: compose, then the scheduler tick that follows.
    fn frame(&self) -> Vec<String> {
        let grid = self.backend.borrow_mut().render_to_grid();
        drain();
        (0..grid.rows)
            .map(|r| (0..grid.cols).map(|c| grid.cell(c, r).map_or(' ', |cell| cell.glyph)).collect())
            .collect()
    }

    /// Where the page scroller is, as its `on_scroll` last reported it.
    fn offset(&self) -> (f32, f32) {
        self.scrolled.borrow().last().copied().unwrap_or((0.0, 0.0))
    }
}

#[test]
fn regression_anchor_scrolls_the_terminal_page() {
    let page = Page::mount();
    assert!(runtime_vocabulary::handlers::navigate("#team"));
    drain();
    assert_eq!(page.offset(), (0.0, 0.0), "waits for the next composed frame");
    page.frame();
    let target = ABOVE - PADDING - MARGIN;
    assert_eq!(page.offset(), (0.0, target), "the write reports through on_scroll");

    let shown = page.frame();
    let row = shown.iter().position(|r| r.contains("team")).expect("the section is on screen");
    assert_eq!(row as f32, PADDING + MARGIN, "the section sits under the band it keeps clear: {shown:#?}");
}

/// A write past the content lands at its end, as a DOM `scrollTop` does.
#[test]
fn set_node_scroll_clamps_to_the_content() {
    let page = Page::mount();
    page.handle.borrow().as_ref().expect("the scroller's handle").scroll_to(5.0, 1000.0);
    drain();
    // 53 rows of content in a 10-row scroller; a vertical one never
    // moves sideways.
    assert_eq!(page.offset(), (0.0, 43.0));
}

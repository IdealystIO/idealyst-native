//! In-page anchors on the CPU backend (#3925): `navigate("#team")`
//! scrolls the page so the `team` section sits under the scroller's
//! `scroll_padding_top` plus its own `scroll_margin_top`.
//!
//! Before, the CPU backend reported no window frames (`absolute_frame`
//! was the trait's `None`), kept the trait's no-op scroll writes, and laid
//! a scroll view out at its content's size, so there was nothing to
//! scroll and an anchor set the URL and never moved. Mounted through
//! `newcore::start` with the real vocabulary: the reveal waits for the
//! host's next `render`, which hands it to the next microtask.

// idealyst-lint-disable-file prefer-ui-macro -- backend tests build through the vocabulary builders; a backend crate doesn't depend on the author surface that provides `ui!`

use std::cell::RefCell;
use std::rc::Rc;

use backend_cpu::{CpuBackend, MemSurface};
use runtime_shared::primitives::scroll_view::ScrollViewHandle;
use runtime_shared::{Color, Length, StyleRules, Tokenized};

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

    /// Drain-until-empty, the posture of a host's per-frame loop.
    pub fn drain() {
        while let Some(task) = QUEUE.with(|q| q.borrow_mut().pop_front()) {
            task();
        }
    }
}

use test_scheduler::drain;

const W: u32 = 100;
const H: u32 = 60;
/// The band a sticky header covers, and the section's own gap.
const PADDING: f32 = 10.0;
const MARGIN: f32 = 5.0;
/// Px of filler above the section, and the section's height.
const ABOVE: f32 = 100.0;
const SECTION: f32 = 20.0;
const RED: [u8; 4] = [255, 0, 0, 255];

fn block(h: f32, background: Option<&str>) -> StyleRules {
    StyleRules {
        height: Some(Tokenized::Literal(Length::Px(h))),
        // A declared height is not a floor in a column; keep it.
        flex_shrink: Some(Tokenized::Literal(0.0)),
        background: background.map(|c| Tokenized::Literal(Color(c.into()))),
        ..Default::default()
    }
}

struct Page {
    backend: Rc<RefCell<CpuBackend>>,
    _app: backend_cpu::newcore::NewCoreApp,
    /// Every offset the author's `on_scroll` saw.
    scrolled: Rc<RefCell<Vec<(f32, f32)>>>,
    handle: Rc<RefCell<Option<ScrollViewHandle>>>,
}

impl Page {
    /// A 100×60 surface filled by one page scroller holding `ABOVE` px of
    /// filler, the red `team` section and 100 px more.
    fn mount() -> Page {
        test_scheduler::ensure_installed();
        let backend = Rc::new(RefCell::new(CpuBackend::new(W, H)));
        backend.borrow_mut().set_viewport(W, H);
        let scrolled: Rc<RefCell<Vec<(f32, f32)>>> = Rc::default();
        let handle: Rc<RefCell<Option<ScrollViewHandle>>> = Rc::default();
        let (log, fill) = (scrolled.clone(), handle.clone());
        let app = backend_cpu::newcore::start(backend.clone(), |_| {}, move || {
            use runtime_vocabulary::builders::{scroll_view, view};
            let screen = StyleRules {
                width: Some(Tokenized::Literal(Length::Px(W as f32))),
                height: Some(Tokenized::Literal(Length::Px(H as f32))),
                ..Default::default()
            };
            let page = scroll_view()
                .scroll_padding_top(PADDING)
                .on_scroll(move |x, y| log.borrow_mut().push((x, y)))
                .on_handle(move |h| *fill.borrow_mut() = Some(h))
                .child(view().style(block(ABOVE, None)).build())
                .child(view().anchor("team").scroll_margin_top(MARGIN).style(block(SECTION, Some("rgb(255, 0, 0)"))).build())
                .child(view().style(block(100.0, None)).build())
                .build();
            view().style(screen).child(page).build()
        });
        drain();
        let page = Page { backend, _app: app, scrolled, handle };
        page.frame();
        page
    }

    /// One host frame: render, then the scheduler tick that follows.
    fn frame(&self) -> MemSurface {
        let mut surface = MemSurface::new(W, H);
        self.backend.borrow_mut().render(&mut surface);
        drain();
        surface
    }

    /// Where the page scroller is, as its `on_scroll` last reported it.
    fn offset(&self) -> (f32, f32) {
        self.scrolled.borrow().last().copied().unwrap_or((0.0, 0.0))
    }
}

#[test]
fn regression_anchor_scrolls_the_cpu_page() {
    let page = Page::mount();
    assert!(runtime_vocabulary::handlers::navigate("#team"));
    drain();
    assert_eq!(page.offset(), (0.0, 0.0), "waits for the next render");
    page.frame();
    let target = ABOVE - PADDING - MARGIN;
    assert_eq!(page.offset(), (0.0, target), "the write reports through on_scroll");

    let shown = page.frame();
    let top = (PADDING + MARGIN) as u32;
    assert_eq!(shown.get_pixel(W / 2, top), RED, "the section's top sits under the band it keeps clear");
    assert_ne!(shown.get_pixel(W / 2, top - 1), RED);
}

/// A write past the content lands at its end, as a DOM `scrollTop` does.
#[test]
fn set_node_scroll_clamps_to_the_content() {
    let page = Page::mount();
    page.handle.borrow().as_ref().expect("the scroller's handle").scroll_to(5.0, 10_000.0);
    drain();
    // 220 px of content in a 60 px scroller; a vertical one never moves
    // sideways.
    assert_eq!(page.offset(), (0.0, ABOVE + SECTION + 100.0 - H as f32));
}

//! `flat_list` / `virtualizer` on the GPU engine: a scrolling, windowed
//! list with the handle, scroll and edge callbacks, and the reader's place
//! kept across geometry changes, as on the other backends.
//!
//! Each frame is run with `render_wgpu::lay_out`, the layout step the
//! renderer runs before it draws, so these need no GPU.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, VecDeque};
use std::rc::Rc;

use render_wgpu::newcore::{self, NewCoreApp};
use render_wgpu::{NativeSkin, NodeKind, WgpuBackend, WgpuNode};
use runtime_shared::primitives::virtualizer::{ItemSize, VirtualizerHandle};
use runtime_shared::primitives::virtualizer_anchor::ListAnchor;
use runtime_shared::scheduling::{install_scheduler, ScheduleHandle, Scheduler};
use runtime_shared::{ColorScheme, FlexDirection, LayoutSubscription, Length, Platform, StyleRules, Tokenized};
use runtime_shared::ViewHandle;
use runtime_vocabulary::{text, view};
use runtime_world::{signal, Signal};

// ---------------------------------------------------------------------------
// A manually pumped scheduler, as in `tests/newcore.rs`.
// ---------------------------------------------------------------------------

thread_local! {
    static MICROTASKS: RefCell<VecDeque<Box<dyn FnOnce() + 'static>>> =
        RefCell::new(VecDeque::new());
    static FRAME_CALLBACKS: RefCell<VecDeque<Box<dyn FnOnce() + 'static>>> =
        RefCell::new(VecDeque::new());
}

struct TestScheduler;
struct InertHandle;
impl ScheduleHandle for InertHandle {
    fn cancel(&mut self) {}
}
// SAFETY: zero-sized; all state is thread-local.
unsafe impl Send for TestScheduler {}
unsafe impl Sync for TestScheduler {}

impl Scheduler for TestScheduler {
    fn schedule_microtask(&self, f: Box<dyn FnOnce() + 'static>) {
        MICROTASKS.with(|q| q.borrow_mut().push_back(f));
    }
    fn after_animation_frame(&self, f: Box<dyn FnOnce() + 'static>) -> Box<dyn ScheduleHandle> {
        FRAME_CALLBACKS.with(|q| q.borrow_mut().push_back(f));
        Box::new(InertHandle)
    }
    fn after_ms(&self, _ms: i32, _f: Box<dyn FnOnce() + 'static>) -> Box<dyn ScheduleHandle> {
        Box::new(InertHandle)
    }
    fn raf_loop(&self, _f: Box<dyn FnMut() + 'static>) -> Box<dyn ScheduleHandle> {
        Box::new(InertHandle)
    }
    fn drain_buffered_microtasks(&self) {
        while let Some(f) = MICROTASKS.with(|q| q.borrow_mut().pop_front()) {
            f();
        }
    }
}

fn drain() {
    runtime_shared::scheduling::drain_buffered_microtasks();
}

// ---------------------------------------------------------------------------
// Fixture
// ---------------------------------------------------------------------------

const VIEWPORT: f32 = 200.0;
const ROW: f32 = 20.0;

fn px(v: f32) -> Option<Tokenized<Length>> {
    Some(Tokenized::Literal(Length::Px(v)))
}

fn fill() -> StyleRules {
    StyleRules {
        width: Some(Tokenized::Literal(Length::Percent(100.0))),
        height: Some(Tokenized::Literal(Length::Percent(100.0))),
        ..Default::default()
    }
}

/// What the author wired, as the list reports it back.
#[derive(Default)]
struct Seen {
    handle: RefCell<Option<VirtualizerHandle>>,
    scrolls: RefCell<Vec<(f32, f32)>>,
    end_reached: Cell<usize>,
    start_reached: Cell<usize>,
    at_end: RefCell<Vec<bool>>,
}

struct List {
    app: NewCoreApp,
    host: RefCell<render_wgpu::Host>,
    backend: Rc<RefCell<WgpuBackend>>,
    seen: Rc<Seen>,
    count: Signal<usize>,
    /// Per-index height of a `Measured` row's content.
    heights: Signal<Vec<f32>>,
    /// The list's end inset (`content_inset_end`), when the spec set one.
    end_inset: Option<Signal<f32>>,
}

/// How a test's list is built.
struct Spec {
    count: usize,
    measured: bool,
    anchor: ListAnchor,
    /// A fixed-height sibling below the list (a chat's reply box). With
    /// one, the list has no height of its own: it is `flex_grow: 1,
    /// min_height: 0` in a column, so only its flex parent bounds it.
    reply_box: Option<f32>,
    /// `content_inset_end`, reactive, starting at this.
    end_inset: Option<f32>,
    /// A `Measured` row's height comes from an image nested a few views
    /// down (ade's chat message with a picture) instead of the row's own
    /// style.
    nested_image: bool,
    /// With `nested_image`: the picture is a `data:` PNG and takes its
    /// full height (`ROW + 100`) only from its `on_load`, as ade sizes a
    /// pasted picture whose size it learns when it loads.
    grows_on_load: bool,
    /// With `nested_image`: the picture is as tall as half its column's
    /// width, which the column learns from its own `on_layout`, subscribed
    /// after the first frame — ade's chat pictures exactly.
    sized_by_on_layout: bool,
}

impl Default for Spec {
    fn default() -> Self {
        Spec {
            count: 100,
            measured: false,
            anchor: ListAnchor::Start,
            reply_box: None,
            end_inset: None,
            nested_image: false,
            grows_on_load: false,
            sized_by_on_layout: false,
        }
    }
}

fn list(spec: Spec) -> List {
    install_scheduler(Box::new(TestScheduler));
    let mut host =
        render_wgpu::Host::new(Rc::new(NativeSkin::new(Platform::MacOs)), ColorScheme::Light);
    host.set_viewport(VIEWPORT, VIEWPORT);
    let backend = host.backend().clone();
    let seen = Rc::new(Seen::default());
    let slot: Rc<Cell<Option<(Signal<usize>, Signal<Vec<f32>>, Option<Signal<f32>>)>>> = Rc::default();
    let app = {
        let seen = seen.clone();
        let slot = slot.clone();
        newcore::start(backend.clone(), |_| {}, move || {
            let count = signal(spec.count);
            let heights = signal(vec![ROW; 1000]);
            let end_inset = spec.end_inset.map(signal);
            slot.set(Some((count, heights, end_inset)));
            let size = if spec.measured {
                ItemSize::Measured(Rc::new(|_| ROW))
            } else {
                ItemSize::Known(Rc::new(|_| ROW))
            };
            let measured = spec.measured;
            let nested_image = spec.nested_image;
            let grows_on_load = spec.grows_on_load;
            let sized_by_on_layout = spec.sized_by_on_layout;
            let (s1, s2, s3, s4, s5) =
                (seen.clone(), seen.clone(), seen.clone(), seen.clone(), seen.clone());
            let list = runtime_vocabulary::builders::virtualizer(
                move || count.get(),
                |i| i as u64,
                size,
                move |i| {
                    if nested_image {
                        return nested_image_row(i, heights, grows_on_load, sized_by_on_layout);
                    }
                    // A row whose content is `heights[i]` tall when
                    // measured; a Known row fills its slot.
                    let style = move || {
                        Rc::new(StyleRules {
                            height: if measured { px(heights.get()[i]) } else { None },
                            ..Default::default()
                        })
                    };
                    view().style(style).child(text().content(format!("row-{i}")).build()).build()
                },
            )
            .anchor(spec.anchor)
            .on_handle(move |h| *s1.handle.borrow_mut() = Some(h))
            .on_scroll(move |x, y| s2.scrolls.borrow_mut().push((x, y)))
            .on_end_reached(move || s3.end_reached.set(s3.end_reached.get() + 1))
            .on_start_reached(move || s4.start_reached.set(s4.start_reached.get() + 1))
            .on_at_end(move |at| s5.at_end.borrow_mut().push(at));
            let list = match end_inset {
                Some(inset) => list.content_inset_end(inset),
                None => list,
            };
            match spec.reply_box {
                None => view().style(fill()).child(list.style(fill()).build()).build(),
                Some(h) => {
                    let grow = StyleRules {
                        flex_grow: Some(Tokenized::Literal(1.0)),
                        min_height: px(0.0),
                        ..Default::default()
                    };
                    let column = StyleRules {
                        flex_direction: Some(FlexDirection::Column),
                        ..fill()
                    };
                    let reply = StyleRules { height: px(h), ..Default::default() };
                    view()
                        .style(column)
                        .child(list.style(grow).build())
                        .child(view().style(reply).child(text().content("reply-box").build()).build())
                        .build()
                }
            }
        })
    };
    drain();
    let (count, heights, end_inset) = slot.get().expect("build ran");
    let l = List { app, host: RefCell::new(host), backend, seen, count, heights, end_inset };
    l.frame();
    l
}

/// Row `i` as ade draws a chat message with a picture: its label, then a
/// column holding a clipping (`overflow: hidden`) pressable holding an
/// `image` whose size is a reactive style (`heights[i]` tall) — the row's
/// own style sets no height.
fn nested_image_row(
    i: usize,
    heights: Signal<Vec<f32>>,
    grows_on_load: bool,
    sized_by_on_layout: bool,
) -> runtime_scene::Element {
    let loaded = signal(false);
    // The column's width as its `on_layout` reports it; 0 until then.
    let column_width = signal(0.0_f32);
    let column_handle: Rc<RefCell<Option<ViewHandle>>> = Rc::default();
    if sized_by_on_layout {
        let sub: Rc<RefCell<Option<LayoutSubscription>>> = Rc::default();
        let hold = sub.clone();
        let handle = column_handle.clone();
        let booked = runtime_shared::scheduling::after_animation_frame(move || {
            *hold.borrow_mut() = handle.borrow().as_ref().map(|h| {
                h.on_layout(move |w, _| {
                    if (column_width.peek() - w).abs() > 0.5 {
                        column_width.set(w);
                    }
                })
            });
        });
        runtime_world::on_scope_drop(move || {
            drop(booked);
            sub.borrow_mut().take();
        });
    }
    let column = StyleRules {
        flex_direction: Some(FlexDirection::Column),
        align_items: Some(runtime_shared::AlignItems::FlexEnd),
        min_width: px(0.0),
        ..Default::default()
    };
    let picture = move || {
        Rc::new(StyleRules {
            width: px(40.0),
            height: px(if sized_by_on_layout {
                ROW + column_width.get() / 2.0
            } else if loaded.get() {
                ROW + 100.0
            } else {
                heights.get()[i]
            }),
            object_fit: Some(runtime_shared::ObjectFit::Contain),
            ..Default::default()
        })
    };
    view()
        .child(text().content(format!("row-{i}")).build())
        .child(
            view()
                .style(column)
                .on_handle({
                    let handle = column_handle.clone();
                    move |h| *handle.borrow_mut() = Some(h)
                })
                .child(
                    runtime_vocabulary::pressable(|| {})
                        .style(StyleRules {
                            overflow: Some(runtime_shared::Overflow::Hidden),
                            ..Default::default()
                        })
                        .child(if grows_on_load {
                            runtime_vocabulary::image()
                                .src(runtime_shared::image_src::vectors::PNG_1X1_BASE64)
                                .on_load(Rc::new(move |_| loaded.set(true)))
                                .style(picture)
                                .build()
                        } else {
                            runtime_vocabulary::image().src("asset://missing").style(picture).build()
                        })
                        .build(),
                )
                .build(),
        )
        .build()
}

impl List {
    /// Commit pending writes, run one frame's layout, then the flushes it
    /// scheduled.
    fn frame(&self) {
        self.app.world().flush();
        drain();
        render_wgpu::lay_out(&self.backend, [VIEWPORT, VIEWPORT]);
        self.app.world().flush();
        drain();
        // `after_animation_frame` callbacks booked during the frame.
        let due: Vec<_> = FRAME_CALLBACKS.with(|q| q.borrow_mut().drain(..).collect());
        for f in due {
            f();
        }
        self.app.world().flush();
        drain();
    }

    fn handle(&self) -> VirtualizerHandle {
        self.seen.handle.borrow().clone().expect("on_handle ran")
    }

    fn offset(&self) -> f32 {
        self.handle().scroll_offset().1
    }

    /// The reader scrolls the list to `y` (as the host's wheel routing
    /// does: write the offset, tell `on_scroll`), then a frame runs.
    fn reader_scrolls_to(&self, y: f32) {
        let scroller = self.scroller();
        if let NodeKind::ScrollView { offset_y, .. } = &mut scroller.borrow_mut().kind {
            *offset_y = y;
        }
        self.frame();
    }

    fn scroller(&self) -> WgpuNode {
        fn find(n: &WgpuNode) -> Option<WgpuNode> {
            let is_list = matches!(n.borrow().kind, NodeKind::ScrollView { .. })
                && n.borrow()
                    .children
                    .first()
                    .is_some_and(|c| matches!(c.borrow().kind, NodeKind::Virtualizer { .. }));
            if is_list {
                return Some(n.clone());
            }
            let children = n.borrow().children.clone();
            children.iter().find_map(find)
        }
        let root = self.backend.borrow().root().expect("mounted");
        find(&root).expect("a list")
    }

    /// The indices of the mounted rows.
    fn mounted(&self) -> BTreeSet<usize> {
        fn texts(n: &WgpuNode, out: &mut BTreeSet<usize>) {
            if let NodeKind::Text { content } = &n.borrow().kind {
                if let Some(i) = content.strip_prefix("row-") {
                    out.insert(i.parse().expect("row index"));
                }
            }
            for c in n.borrow().children.clone() {
                texts(&c, out);
            }
        }
        let mut out = BTreeSet::new();
        texts(&self.scroller(), &mut out);
        out
    }
}

// ---------------------------------------------------------------------------
// Scrolling and windowing
// ---------------------------------------------------------------------------

/// A list mounts the rows near its viewport, not all of them, and a
/// scroll mounts the rows it reaches and releases the ones it leaves.
#[test]
fn regression_gpu_virtualizer_mounted_every_row_and_could_not_scroll() {
    let l = list(Spec::default());
    let mounted = l.mounted();
    assert!(mounted.contains(&0) && mounted.contains(&9), "the first screen: {mounted:?}");
    // One viewport of overscan below: 20 rows, give or take a line.
    assert!(mounted.len() <= 22, "only the window is mounted, got {} rows", mounted.len());
    assert!(!mounted.contains(&50));

    l.reader_scrolls_to(1000.0);
    let mounted = l.mounted();
    assert!(mounted.contains(&50) && mounted.contains(&59), "rows 50-59 are in view: {mounted:?}");
    assert!(!mounted.contains(&0), "row 0 left the window: {mounted:?}");
    assert_eq!(l.offset(), 1000.0);
}

/// #929: a list with no height of its own, grown into a column above a
/// fixed sibling, is bounded by that column: it stops at the sibling,
/// windows its rows, and an `End` list opens at its last row. It was laid
/// out at its whole content height, drawing over the sibling and never
/// scrolling.
#[test]
fn regression_gpu_flat_list_in_a_flex_column_took_its_content_height() {
    const REPLY: f32 = 50.0;
    let l = list(Spec {
        measured: true,
        anchor: ListAnchor::End,
        reply_box: Some(REPLY),
        ..Default::default()
    });
    let scroller = l.backend.borrow().layout_frame(&l.scroller());
    assert_eq!(scroller.height, VIEWPORT - REPLY, "the list stops at the reply box");

    // The root is the column: the list's scroller, then the reply box.
    let column = l.backend.borrow().root().expect("mounted");
    let reply = column.borrow().children[1].clone();
    let reply_frame = l.backend.borrow().layout_frame(&reply);
    assert_eq!((reply_frame.y, reply_frame.height), (VIEWPORT - REPLY, REPLY), "the reply box keeps its place");

    assert!(l.mounted().len() <= 22, "only the window is mounted, got {:?}", l.mounted());
    assert_eq!(l.offset(), 100.0 * ROW - (VIEWPORT - REPLY), "opens at its last row");
    assert!(l.mounted().contains(&99));
}

/// The content is as long as every row, so the list scrolls to its last
/// row and no further.
#[test]
fn virtualizer_scrolls_to_its_last_row_and_no_further() {
    let l = list(Spec::default());
    l.handle().scroll_to(0.0, 99_999.0);
    l.frame();
    assert_eq!(l.offset(), 100.0 * ROW - VIEWPORT, "clamped at the end");
    assert!(l.mounted().contains(&99));
    assert!(l.handle().is_at_end());
}

/// A wheel over the list scrolls it through the host's scroll routing,
/// and the next frame mounts the rows it reached.
#[test]
fn virtualizer_scrolls_under_the_wheel() {
    let l = list(Spec::default());
    l.host.borrow_mut().scroll(render_wgpu::api::ScrollEvent {
        position: (VIEWPORT / 2.0, VIEWPORT / 2.0),
        delta: (0.0, 500.0),
        phase: render_wgpu::api::ScrollPhase::Unknown,
    });
    l.frame();
    assert_eq!(l.offset(), 500.0);
    assert!(l.mounted().contains(&30), "row 30 is in view: {:?}", l.mounted());
    assert_eq!(l.seen.scrolls.borrow().last(), Some(&(0.0, 500.0)));
}

// ---------------------------------------------------------------------------
// The handle
// ---------------------------------------------------------------------------

#[test]
fn virtualizer_handle_scrolls_to_an_index_and_reports_its_offset() {
    let l = list(Spec::default());
    assert_eq!(l.handle().scroll_offset(), (0.0, 0.0));
    assert!(!l.handle().is_at_end());

    l.handle().scroll_to_index(40);
    l.frame();
    assert_eq!(l.offset(), 40.0 * ROW, "row 40 at the top");
    assert!(l.mounted().contains(&40));

    l.handle().scroll_to_end();
    l.frame();
    assert_eq!(l.offset(), 100.0 * ROW - VIEWPORT);
    assert!(l.handle().is_at_end());
}

/// `scroll_to_index` before the list has laid out lands once it has.
#[test]
fn virtualizer_handle_scroll_before_layout_lands_on_the_first_frame() {
    install_scheduler(Box::new(TestScheduler));
    let host = render_wgpu::Host::new(Rc::new(NativeSkin::new(Platform::MacOs)), ColorScheme::Light);
    let backend = host.backend().clone();
    let app = newcore::start(backend.clone(), |_| {}, || {
        let list = runtime_vocabulary::builders::virtualizer(
            || 100,
            |i| i as u64,
            ItemSize::Known(Rc::new(|_| ROW)),
            |i| text().content(format!("row-{i}")).build(),
        )
        .on_handle(|h| h.scroll_to_index(30))
        .style(fill())
        .build();
        view().style(fill()).child(list).build()
    });
    drain();
    render_wgpu::lay_out(&backend, [VIEWPORT, VIEWPORT]);
    let scroller = {
        let root = backend.borrow().root().expect("root");
        let list = root.borrow().children[0].clone();
        list
    };
    let offset_y = match &scroller.borrow().kind {
        NodeKind::ScrollView { offset_y, .. } => *offset_y,
        _ => panic!("the list is a scroll view"),
    };
    assert_eq!(offset_y, 30.0 * ROW);
    drop(app);
}

// ---------------------------------------------------------------------------
// Callbacks
// ---------------------------------------------------------------------------

#[test]
fn virtualizer_on_scroll_reports_the_offset() {
    let l = list(Spec::default());
    l.handle().scroll_to(0.0, 300.0);
    l.frame();
    assert_eq!(l.seen.scrolls.borrow().last(), Some(&(0.0, 300.0)));
}

/// `on_end_reached` fires once on arriving near the end, and again only
/// after the reader has left and come back.
#[test]
fn virtualizer_on_end_reached_fires_on_arrival() {
    let l = list(Spec::default());
    assert_eq!(l.seen.end_reached.get(), 0);
    l.reader_scrolls_to(500.0);
    assert_eq!(l.seen.end_reached.get(), 0, "far from the end");
    l.reader_scrolls_to(100.0 * ROW - VIEWPORT);
    assert_eq!(l.seen.end_reached.get(), 1, "arrived");
    l.reader_scrolls_to(100.0 * ROW - VIEWPORT - 1.0);
    assert_eq!(l.seen.end_reached.get(), 1, "no repeat while there");
    l.reader_scrolls_to(0.0);
    l.reader_scrolls_to(100.0 * ROW - VIEWPORT);
    assert_eq!(l.seen.end_reached.get(), 2, "re-armed after leaving");
}

// ---------------------------------------------------------------------------
// Measured rows and the reader's place
// ---------------------------------------------------------------------------

/// A `Measured` row is laid out at its content's size, and the list's
/// extent follows.
#[test]
fn virtualizer_measured_rows_take_their_content_size() {
    let l = list(Spec { count: 10, measured: true, ..Default::default() });
    l.heights.update(|h| {
        let mut h = h.clone();
        h[0] = 100.0;
        h
    });
    l.frame();
    l.handle().scroll_to_end();
    l.frame();
    // 9 rows of 20 and one of 100.
    assert_eq!(l.offset(), 9.0 * ROW + 100.0 - VIEWPORT);
}

/// A row above the reader growing does not move what the reader sees: the
/// offset moves with it (#842).
#[test]
fn virtualizer_keeps_the_first_visible_row_in_place_when_a_row_above_grows() {
    let l = list(Spec { measured: true, ..Default::default() });
    l.reader_scrolls_to(20.0 * ROW + 5.0);
    assert!(l.mounted().contains(&15), "row 15 is in the overscan");
    l.heights.update(|h| {
        let mut h = h.clone();
        h[15] = ROW + 40.0;
        h
    });
    l.frame();
    assert_eq!(l.offset(), 20.0 * ROW + 5.0 + 40.0, "row 20 stays 5px under the top");
}

/// #2895: a `Measured` row whose content grows after it was first laid out
/// (an image nested a few views down takes its size later, as ade's chat
/// pictures do) is measured again: the row grows, the rows below move
/// down instead of being drawn over, and a pinned `End` list stays at its
/// end.
#[test]
fn regression_gpu_measured_row_not_remeasured_when_nested_content_grows() {
    let l = list(Spec {
        count: 30,
        measured: true,
        anchor: ListAnchor::End,
        nested_image: true,
        ..Default::default()
    });
    l.frame();
    let content = l.scroller().borrow().children[0].clone();
    let before = row_frame(&l.backend, &content, 28);
    l.heights.update(|h| {
        let mut h = h.clone();
        h[28] = ROW + 100.0;
        h
    });
    l.frame();
    let grown = row_frame(&l.backend, &content, 28);
    let next = row_frame(&l.backend, &content, 29);
    assert_eq!(grown.height, before.height + 100.0, "row 28 takes its picture's new height");
    assert_eq!(next.y, grown.y + grown.height, "row 29 sits below row 28, not under its picture");
    let content_frame = l.backend.borrow().layout_frame(&content);
    assert_eq!(
        content_frame.y + next.y + next.height - l.offset(),
        VIEWPORT,
        "the pinned list still ends at its last row"
    );
}

/// #2895, the picture's own load: a row whose picture takes its height
/// from `on_load` (fired on a microtask after the row mounted inside the
/// frame's layout) is measured at that height once it loads.
#[test]
fn regression_gpu_measured_row_not_remeasured_when_its_picture_loads() {
    let l = list(Spec {
        count: 30,
        measured: true,
        anchor: ListAnchor::End,
        nested_image: true,
        grows_on_load: true,
        ..Default::default()
    });
    l.frame();
    l.frame();
    let content = l.scroller().borrow().children[0].clone();
    let row = row_frame(&l.backend, &content, 28);
    let next = row_frame(&l.backend, &content, 29);
    assert!(row.height >= ROW + 100.0, "row 28 takes its loaded picture's height: {row:?}");
    assert_eq!(next.y, row.y + row.height, "row 29 sits below row 28");
    let content_frame = l.backend.borrow().layout_frame(&content);
    assert_eq!(content_frame.y + next.y + next.height - l.offset(), VIEWPORT, "still pinned to the end");
}

/// #2895 as ade hits it: the picture's size comes from its column's
/// `on_layout`, subscribed a frame after the row mounts. The column learns
/// its width, the picture grows, and the row is measured again with the
/// rows below it moved down and the list still pinned to its end. Before
/// #2980 `on_layout` never fired on the GPU host and the picture kept its
/// first-frame size.
#[test]
fn regression_gpu_row_sized_by_on_layout_grows_and_is_remeasured() {
    let l = list(Spec {
        count: 30,
        measured: true,
        anchor: ListAnchor::End,
        nested_image: true,
        sized_by_on_layout: true,
        ..Default::default()
    });
    for _ in 0..3 {
        l.frame();
    }
    let content = l.scroller().borrow().children[0].clone();
    let row = row_frame(&l.backend, &content, 28);
    let next = row_frame(&l.backend, &content, 29);
    // The column spans the row, which spans the list: 200 wide, so the
    // picture is ROW + 100 tall, under the label.
    assert!(row.height >= ROW + VIEWPORT / 2.0, "row 28 takes its picture's measured height: {row:?}");
    assert_eq!(next.y, row.y + row.height, "row 29 sits below row 28");
    let content_frame = l.backend.borrow().layout_frame(&content);
    assert_eq!(content_frame.y + next.y + next.height - l.offset(), VIEWPORT, "still pinned to the end");
}

/// At the end of a `Start` list, content that grows keeps the reader at
/// the end.
#[test]
fn virtualizer_at_the_end_stays_at_the_end_when_rows_are_added() {
    let l = list(Spec::default());
    l.handle().scroll_to_end();
    l.frame();
    l.count.set(120);
    l.frame();
    assert_eq!(l.offset(), 120.0 * ROW - VIEWPORT);
}

// ---------------------------------------------------------------------------
// End mode (#866)
// ---------------------------------------------------------------------------

#[test]
fn virtualizer_end_mode_opens_at_the_end_and_stays_pinned() {
    let l = list(Spec { anchor: ListAnchor::End, ..Default::default() });
    assert_eq!(l.offset(), 100.0 * ROW - VIEWPORT, "opens at its last row");
    assert!(l.mounted().contains(&99));
    assert!(l.handle().is_at_end());

    l.count.set(105);
    l.frame();
    assert_eq!(l.offset(), 105.0 * ROW - VIEWPORT, "pinned: follows new rows");
}

/// REGRESSION (#2967): in a pinned `End` list, a row the reader expands
/// grew upward (the list kept its end still), moving the row away from the
/// pointer. `hold_leading` keeps its leading edge where it was: the rows
/// below move down. Collapsed again, the list is back at its end and
/// pinned: it follows a new row.
#[test]
fn regression_gpu_end_mode_row_held_in_place_grows_downward() {
    let l = list(Spec { count: 30, measured: true, anchor: ListAnchor::End, ..Default::default() });
    l.frame();
    let content = l.scroller().borrow().children[0].clone();
    let top = |i| {
        let base = l.backend.borrow().layout_frame(&content).y;
        base + row_frame(&l.backend, &content, i).y - l.offset()
    };
    assert!(l.handle().is_at_end());
    let (top27, top26) = (top(27), top(26));
    l.handle().hold_leading(27);
    l.heights.update(|h| {
        let mut h = h.clone();
        h[27] = ROW + 100.0;
        h
    });
    l.frame();
    assert_eq!(top(27), top27, "the expanded row stays under the pointer");
    assert_eq!(top(26), top26, "the row above it did not move");
    assert_eq!(top(28), top27 + ROW + 100.0, "the row below moved down");
    assert!(!l.handle().is_at_end());

    l.heights.update(|h| {
        let mut h = h.clone();
        h[27] = ROW;
        h
    });
    l.frame();
    assert!(l.handle().is_at_end(), "collapsed, back at the end");
    l.count.set(31);
    l.frame();
    assert_eq!(l.offset(), 31.0 * ROW - VIEWPORT, "pinned again: follows the new row");
}

/// Scrolled away from the end, new rows below do not move the reader.
#[test]
fn virtualizer_end_mode_unpinned_holds_the_reader() {
    let l = list(Spec { anchor: ListAnchor::End, ..Default::default() });
    l.reader_scrolls_to(400.0);
    l.count.set(105);
    l.frame();
    assert_eq!(l.offset(), 400.0, "rows added below the reader");
}

/// #2866: an end inset is scroll range after the last row (room for a
/// reply box floating over the list). The list opens with its last row
/// that far above the bottom and stays pinned while the inset grows.
#[test]
fn virtualizer_end_mode_rests_its_last_row_clear_of_the_end_inset() {
    let l = list(Spec { anchor: ListAnchor::End, end_inset: Some(60.0), ..Default::default() });
    l.frame();
    assert_eq!(l.offset(), 100.0 * ROW + 60.0 - VIEWPORT, "opens 60 past the last row");
    assert!(l.handle().is_at_end());
    l.end_inset.unwrap().set(120.0);
    l.frame();
    l.frame();
    assert_eq!(l.offset(), 100.0 * ROW + 120.0 - VIEWPORT, "pinned through the inset growing");
    assert!(l.handle().is_at_end());
}

/// A scrolled-up reader's rows stay put when the end inset changes.
#[test]
fn virtualizer_end_mode_unpinned_ignores_the_end_inset_changing() {
    let l = list(Spec { anchor: ListAnchor::End, end_inset: Some(60.0), ..Default::default() });
    l.frame();
    l.reader_scrolls_to(400.0);
    l.end_inset.unwrap().set(120.0);
    l.frame();
    l.frame();
    assert_eq!(l.offset(), 400.0);
}

/// Short content sits at the end of an `End` list's viewport.
#[test]
fn virtualizer_end_mode_short_content_sits_at_the_end() {
    let l = list(Spec { count: 3, anchor: ListAnchor::End, ..Default::default() });
    let rc = l.backend.clone();
    let content = l.scroller().borrow().children[0].clone();
    let rows: Vec<WgpuNode> = content.borrow().children.clone();
    let frame = rc.borrow().layout_frame(rows.last().expect("rows"));
    let content_frame = rc.borrow().layout_frame(&content);
    assert_eq!(content_frame.y + frame.y + frame.height, VIEWPORT, "the last row ends at the bottom");
}

/// `on_at_end` reports leaving and returning to the end;
/// `on_start_reached` reports arriving at the start.
#[test]
fn virtualizer_end_mode_reports_its_edges() {
    let l = list(Spec { anchor: ListAnchor::End, ..Default::default() });
    l.reader_scrolls_to(500.0);
    assert_eq!(l.seen.at_end.borrow().last(), Some(&false), "left the end");
    l.reader_scrolls_to(100.0 * ROW - VIEWPORT);
    assert_eq!(l.seen.at_end.borrow().last(), Some(&true), "back at the end");
    assert_eq!(l.seen.start_reached.get(), 0);
    l.reader_scrolls_to(0.0);
    assert_eq!(l.seen.start_reached.get(), 1, "reached the start");
}

// ---------------------------------------------------------------------------
// Axis and lanes
// ---------------------------------------------------------------------------

/// Builds a 100-item list of `ROW`-sized items with `configure`, lays it
/// out, and returns the backend and the list's content node.
fn shaped(
    configure: impl FnOnce(runtime_vocabulary::builders::VirtualizerBuilder) -> runtime_vocabulary::builders::VirtualizerBuilder
        + 'static,
) -> (NewCoreApp, Rc<RefCell<WgpuBackend>>, WgpuNode) {
    install_scheduler(Box::new(TestScheduler));
    let host = render_wgpu::Host::new(Rc::new(NativeSkin::new(Platform::MacOs)), ColorScheme::Light);
    let backend = host.backend().clone();
    let app = newcore::start(backend.clone(), |_| {}, move || {
        let list = runtime_vocabulary::builders::virtualizer(
            || 100,
            |i| i as u64,
            ItemSize::Known(Rc::new(|_| ROW)),
            |i| view().child(text().content(format!("row-{i}")).build()).build(),
        );
        let list = configure(list).style(fill()).build();
        view().style(fill()).child(list).build()
    });
    drain();
    render_wgpu::lay_out(&backend, [VIEWPORT, VIEWPORT]);
    let content = {
        let root = backend.borrow().root().expect("root");
        let scroller = root.borrow().children[0].clone();
        let content = scroller.borrow().children[0].clone();
        content
    };
    (app, backend, content)
}

/// Row `i`'s frame inside the content node.
fn row_frame(backend: &Rc<RefCell<WgpuBackend>>, content: &WgpuNode, i: usize) -> runtime_layout::Frame {
    let label = format!("row-{i}");
    let rows = content.borrow().children.clone();
    let row = rows
        .iter()
        .find(|r| {
            r.borrow().children.first().is_some_and(
                |t| matches!(&t.borrow().kind, NodeKind::Text { content } if *content == label),
            )
        })
        .unwrap_or_else(|| panic!("{label} is mounted"));
    backend.borrow().layout_frame(row)
}

#[test]
fn virtualizer_horizontal_lays_rows_left_to_right() {
    let (_app, b, content) =
        shaped(|l| l.axis(runtime_shared::primitives::virtualizer::Axis::Horizontal));
    let (r0, r3) = (row_frame(&b, &content, 0), row_frame(&b, &content, 3));
    assert_eq!((r0.x, r0.width), (0.0, ROW));
    assert_eq!((r3.x, r3.y), (3.0 * ROW, 0.0));
    assert_eq!(r3.height, VIEWPORT, "a row spans the cross axis");
}

#[test]
fn virtualizer_lanes_lay_rows_out_in_a_grid() {
    let (_app, b, content) = shaped(|l| {
        l.lanes(runtime_shared::primitives::virtualizer::Lanes::Fixed(2)).spacing(0.0, 0.0)
    });
    let (r0, r1, r2) =
        (row_frame(&b, &content, 0), row_frame(&b, &content, 1), row_frame(&b, &content, 2));
    assert_eq!((r0.x, r0.y, r0.width), (0.0, 0.0, VIEWPORT / 2.0));
    assert_eq!((r1.x, r1.y), (VIEWPORT / 2.0, 0.0), "lane two, same line");
    assert_eq!((r2.x, r2.y), (0.0, ROW), "next line");
}

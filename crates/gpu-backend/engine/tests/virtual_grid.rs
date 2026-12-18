//! `virtual_grid` on the GPU engine: a two-axis windowed grid with frozen
//! panes, cell reuse, the handle's scrolls and the scrollport, as on the
//! other backends.
//!
//! Each frame is run with `render_wgpu::lay_out`, the layout step the
//! renderer runs before it draws, so these need no GPU.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, VecDeque};
use std::rc::Rc;

use render_api::{PointerButton, PointerEvent, PointerId};
use render_wgpu::newcore::{self, NewCoreApp};
use render_wgpu::{NativeSkin, NodeKind, WgpuBackend, WgpuNode};
use runtime_shared::primitives::virtual_grid::{FrozenPanes, Scrollport, VirtualGridHandle};
use runtime_shared::scheduling::{install_scheduler, ScheduleHandle, Scheduler};
use runtime_shared::{ColorScheme, FlexDirection, LayoutSubscription, Length, Platform, StyleRules, Tokenized};
use runtime_vocabulary::caps::IntrospectionOps;
use runtime_vocabulary::{pressable, text, view};
use runtime_world::{signal, Signal};

// ---------------------------------------------------------------------------
// A manually pumped scheduler, as in `tests/virtualizer.rs`.
// ---------------------------------------------------------------------------

thread_local! {
    static MICROTASKS: RefCell<VecDeque<Box<dyn FnOnce() + 'static>>> =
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
    fn after_animation_frame(&self, _f: Box<dyn FnOnce() + 'static>) -> Box<dyn ScheduleHandle> {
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

const W: f32 = 400.0;
const H: f32 = 300.0;
const COL: f32 = 100.0;
const ROW: f32 = 20.0;
const COLS: usize = 50;
const ROWS: usize = 200;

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

struct Spec {
    frozen: FrozenPanes,
    overscan: f32,
    recycled: bool,
    /// The grid fits its rows (`flex_grow: 0` + `flex_basis: auto`) in a
    /// column instead of filling it.
    fit: bool,
    rows: usize,
}

impl Default for Spec {
    fn default() -> Self {
        Spec { frozen: FrozenPanes::NONE, overscan: 0.0, recycled: false, fit: false, rows: ROWS }
    }
}

#[derive(Default)]
struct Seen {
    handle: RefCell<Option<VirtualGridHandle>>,
    scrolls: RefCell<Vec<(f32, f32)>>,
    presses: RefCell<Vec<(usize, usize)>>,
    /// `render_cell` / the reusable renderer's builds.
    builds: Cell<usize>,
}

struct Grid {
    app: NewCoreApp,
    host: RefCell<render_wgpu::Host>,
    backend: Rc<RefCell<WgpuBackend>>,
    seen: Rc<Seen>,
    rows: Signal<usize>,
    /// Folded into every cell key and label: bumping it changes every
    /// cell's content.
    version: Signal<u64>,
}

fn grid(spec: Spec) -> Grid {
    install_scheduler(Box::new(TestScheduler));
    let mut host = render_wgpu::Host::new(Rc::new(NativeSkin::new(Platform::MacOs)), ColorScheme::Light);
    host.set_viewport(W, H);
    let backend = host.backend().clone();
    let seen = Rc::new(Seen::default());
    let slot: Rc<Cell<Option<(Signal<usize>, Signal<u64>)>>> = Rc::default();
    let app = {
        let seen = seen.clone();
        let slot = slot.clone();
        newcore::start(backend.clone(), |_| {}, move || {
            let rows = signal(spec.rows);
            let version = signal(0u64);
            slot.set(Some((rows, version)));
            let cell_style = StyleRules { flex_grow: Some(Tokenized::Literal(1.0)), ..Default::default() };
            let builder = if spec.recycled {
                let s = seen.clone();
                runtime_vocabulary::builders::virtual_grid_recycled(
                    || COLS,
                    move || rows.get(),
                    |_| COL,
                    |_| ROW,
                    move |c, r| (version.get() << 32) | ((c as u64) << 16) | r as u64,
                    |_, _| 0,
                    move |at| {
                        s.builds.set(s.builds.get() + 1);
                        let p = s.clone();
                        pressable(move || p.presses.borrow_mut().push(at.get()))
                            .style(cell_style.clone())
                            .child(
                                text()
                                    .content(move || {
                                        let (c, r) = at.get();
                                        format!("c{c}r{r}v{}", version.get())
                                    })
                                    .build(),
                            )
                            .build()
                    },
                )
            } else {
                let s = seen.clone();
                runtime_vocabulary::builders::virtual_grid(
                    || COLS,
                    move || rows.get(),
                    |_| COL,
                    |_| ROW,
                    move |c, r| (version.get() << 32) | ((c as u64) << 16) | r as u64,
                    move |c, r| {
                        s.builds.set(s.builds.get() + 1);
                        let p = s.clone();
                        let v = version.peek();
                        pressable(move || p.presses.borrow_mut().push((c, r)))
                            .style(cell_style.clone())
                            .child(text().content(format!("c{c}r{r}v{v}")).build())
                            .build()
                    },
                )
            };
            let (s1, s2) = (seen.clone(), seen.clone());
            let built = builder
                .overscan(spec.overscan)
                .frozen(spec.frozen)
                .on_handle(move |h| *s1.handle.borrow_mut() = Some(h))
                .on_scroll(move |x, y| s2.scrolls.borrow_mut().push((x, y)));
            if spec.fit {
                let column = StyleRules { flex_direction: Some(FlexDirection::Column), ..fill() };
                let fit = StyleRules {
                    flex_grow: Some(Tokenized::Literal(0.0)),
                    flex_basis: Some(Tokenized::Literal(Length::Auto)),
                    ..Default::default()
                };
                view().style(column).child(built.style(fit).build()).build()
            } else {
                view().style(fill()).child(built.style(fill()).build()).build()
            }
        })
    };
    drain();
    let (rows, version) = slot.get().expect("build ran");
    let g = Grid { app, host: RefCell::new(host), backend, seen, rows, version };
    g.frame();
    g
}

impl Grid {
    fn frame(&self) {
        self.app.world().flush();
        drain();
        render_wgpu::lay_out(&self.backend, [W, H]);
        self.app.world().flush();
        drain();
    }

    fn handle(&self) -> VirtualGridHandle {
        self.seen.handle.borrow().clone().expect("on_handle ran")
    }

    fn scroller(&self) -> WgpuNode {
        fn find(n: &WgpuNode) -> Option<WgpuNode> {
            let is_grid = matches!(n.borrow().kind, NodeKind::ScrollView { .. })
                && n.borrow()
                    .children
                    .first()
                    .is_some_and(|c| matches!(c.borrow().kind, NodeKind::VirtualGrid { .. }));
            if is_grid {
                return Some(n.clone());
            }
            let children = n.borrow().children.clone();
            children.iter().find_map(find)
        }
        let root = self.backend.borrow().root().expect("mounted");
        find(&root).expect("a grid")
    }

    /// The reader scrolls to `(x, y)` (as the host's wheel routing does:
    /// write the offset), then a frame runs.
    fn reader_scrolls_to(&self, x: f32, y: f32) {
        let scroller = self.scroller();
        if let NodeKind::ScrollView { offset_x, offset_y, .. } = &mut scroller.borrow_mut().kind {
            *offset_x = x;
            *offset_y = y;
        }
        self.frame();
    }

    /// Every mounted cell's label text node, by `(col, row)`.
    fn labels(&self) -> Vec<((usize, usize), String, WgpuNode)> {
        fn walk(n: &WgpuNode, out: &mut Vec<((usize, usize), String, WgpuNode)>) {
            if let NodeKind::Text { content } = &n.borrow().kind {
                if let Some(rest) = content.strip_prefix('c') {
                    let (c, rest) = rest.split_once('r').expect("cNrN");
                    let r = rest.split_once('v').map_or(rest, |(r, _)| r);
                    out.push(((c.parse().unwrap(), r.parse().unwrap()), content.clone(), n.clone()));
                }
            }
            for c in n.borrow().children.clone() {
                walk(&c, out);
            }
        }
        let mut out = Vec::new();
        walk(&self.scroller(), &mut out);
        out
    }

    fn mounted(&self) -> BTreeSet<(usize, usize)> {
        self.labels().into_iter().map(|(at, _, _)| at).collect()
    }

    fn label(&self, at: (usize, usize)) -> String {
        self.labels().into_iter().find(|(a, _, _)| *a == at).map(|(_, s, _)| s).expect("cell mounted")
    }

    /// Where cell `at`'s label is on screen.
    fn screen_origin(&self, at: (usize, usize)) -> (f32, f32) {
        let node = self.labels().into_iter().find(|(a, _, _)| *a == at).map(|(_, _, n)| n).expect("cell mounted");
        let f = self.backend.borrow().absolute_frame(&node).expect("laid out");
        (f.x, f.y)
    }

    fn click(&self, at: (f32, f32)) {
        let ev = PointerEvent { id: PointerId::MOUSE, button: PointerButton::Primary, position: at };
        self.host.borrow_mut().pointer_down(ev);
        self.host.borrow_mut().pointer_up(ev);
        self.frame();
    }

    fn placeholder_texts(&self) -> Vec<String> {
        fn walk(n: &WgpuNode, out: &mut Vec<String>) {
            if let NodeKind::Text { content } = &n.borrow().kind {
                if content.contains("not registered") || content.contains("not implemented") {
                    out.push(content.clone());
                }
            }
            for c in n.borrow().children.clone() {
                walk(&c, out);
            }
        }
        let mut out = Vec::new();
        walk(&self.backend.borrow().root().expect("mounted"), &mut out);
        out
    }
}

fn cells(cols: std::ops::RangeInclusive<usize>, rows: std::ops::RangeInclusive<usize>) -> BTreeSet<(usize, usize)> {
    rows.flat_map(|r| cols.clone().map(move |c| (c, r))).collect()
}

// ---------------------------------------------------------------------------
// Windowing
// ---------------------------------------------------------------------------

/// The GPU engine took every `GridOps` default, so `virtual_grid` (and the
/// virtualized idea-ui Table on it) rendered a red "External … not
/// registered" text instead of cells. It mounts the cells in view: a
/// 400×300 viewport over 100×20 cells shows columns 0–4 and rows 0–15
/// (the cells touching the far edges count, as `GridMetrics` windows).
#[test]
fn regression_gpu_virtual_grid_rendered_a_not_registered_placeholder() {
    let g = grid(Spec::default());
    assert!(g.placeholder_texts().is_empty(), "no placeholder: {:?}", g.placeholder_texts());
    assert_eq!(g.mounted(), cells(0..=4, 0..=15));
    assert_eq!(g.screen_origin((2, 3)), (2.0 * COL, 3.0 * ROW), "a cell sits at its column and row");
    let content = g.scroller().borrow().children[0].clone();
    let frame = g.backend.borrow().layout_frame(&content);
    assert_eq!((frame.width, frame.height), (COLS as f32 * COL, ROWS as f32 * ROW), "the scroll range is the grid");
}

/// Overscan mounts that many viewports past each edge, per axis.
#[test]
fn virtual_grid_overscan_widens_the_window_per_axis() {
    let g = grid(Spec { overscan: 1.0, ..Default::default() });
    // One viewport past the trailing edges: x to 800, y to 600.
    assert_eq!(g.mounted(), cells(0..=8, 0..=30));
}

/// A scroll mounts the cells it reaches and releases the ones it leaves,
/// on both axes, and the author's `on_scroll` hears the offset.
#[test]
fn virtual_grid_scroll_moves_the_window_on_both_axes() {
    let g = grid(Spec::default());
    g.reader_scrolls_to(1000.0, 2000.0);
    assert_eq!(g.mounted(), cells(10..=14, 100..=115));
    assert_eq!(g.screen_origin((10, 100)), (0.0, 0.0), "the first cell in view is at the corner");
    assert_eq!(g.handle().scroll_offset(), (1000.0, 2000.0));

    g.handle().scroll_to(50.0, 10.0);
    g.frame();
    assert_eq!(g.handle().scroll_offset(), (50.0, 10.0));
    assert_eq!(g.mounted(), cells(0..=4, 0..=15));
    assert_eq!(g.seen.scrolls.borrow().last(), Some(&(50.0, 10.0)));
}

/// The wheel scrolls the grid through the host's routing, both ways.
#[test]
fn virtual_grid_scrolls_under_the_wheel() {
    let g = grid(Spec::default());
    g.host.borrow_mut().scroll(render_wgpu::api::ScrollEvent {
        position: (W / 2.0, H / 2.0),
        delta: (300.0, 500.0),
        phase: render_wgpu::api::ScrollPhase::Unknown,
    });
    g.frame();
    assert_eq!(g.handle().scroll_offset(), (300.0, 500.0));
    assert!(g.mounted().contains(&(3, 25)) && !g.mounted().contains(&(0, 0)));
}

/// `scroll_to` clamps to the content, and `scroll_to_cell` brings a cell to
/// the leading corner.
#[test]
fn virtual_grid_handle_scrolls_clamp_to_the_content() {
    let g = grid(Spec::default());
    g.handle().scroll_to(99_999.0, 99_999.0);
    g.frame();
    let end = (COLS as f32 * COL - W, ROWS as f32 * ROW - H);
    assert_eq!(g.handle().scroll_offset(), end);
    assert!(g.mounted().contains(&(COLS - 1, ROWS - 1)));

    g.handle().scroll_to_cell(7, 40);
    g.frame();
    assert_eq!(g.handle().scroll_offset(), (7.0 * COL, 40.0 * ROW));
    assert_eq!(g.screen_origin((7, 40)), (0.0, 0.0));
}

// ---------------------------------------------------------------------------
// Frozen panes
// ---------------------------------------------------------------------------

fn frozen() -> FrozenPanes {
    FrozenPanes { top: 1, left: 1, bottom: 1, right: 0 }
}

/// A frozen header row, pinned column and footer row are mounted however
/// far the grid scrolls, and are held at the viewport's edges: the header
/// at the top (scrolling sideways with the columns), the pinned column at
/// the left (scrolling with the rows), the corner still, the footer at the
/// bottom.
#[test]
fn virtual_grid_frozen_panes_hold_at_the_edges() {
    let g = grid(Spec { frozen: frozen(), ..Default::default() });
    g.reader_scrolls_to(1000.0, 2000.0);
    let mounted = g.mounted();
    assert!(mounted.contains(&(0, 0)), "the corner");
    assert!(mounted.contains(&(12, 0)), "the header over the columns in view");
    assert!(mounted.contains(&(0, 105)), "the pinned column beside the rows in view");
    assert!(mounted.contains(&(12, ROWS - 1)), "the footer");
    assert!(!mounted.contains(&(5, 0)), "a header cell off screen stays unmounted");

    assert_eq!(g.screen_origin((0, 0)), (0.0, 0.0), "the corner holds still");
    assert_eq!(g.screen_origin((12, 0)), (2.0 * COL, 0.0), "the header scrolls sideways, held at the top");
    assert_eq!(g.screen_origin((0, 105)), (0.0, 5.0 * ROW), "the pinned column scrolls with the rows");
    assert_eq!(g.screen_origin((12, ROWS - 1)), (2.0 * COL, H - ROW), "the footer is held at the bottom");

    // Scroll on: the frozen cells follow in the next frame.
    g.reader_scrolls_to(1010.0, 2300.0);
    assert_eq!(g.screen_origin((12, 0)), (190.0, 0.0));
    assert_eq!(g.screen_origin((0, 120)), (0.0, 100.0));
}

/// A frozen header cell is clickable where it is drawn after the rows
/// scrolled under it, and it takes the click over the scrolling cell
/// beneath it (frozen cells are above scrolling ones).
#[test]
fn virtual_grid_frozen_header_takes_the_click_where_it_is_drawn() {
    let g = grid(Spec { frozen: frozen(), ..Default::default() });
    g.reader_scrolls_to(1000.0, 2000.0);
    // The header cell of column 11 is drawn at (100, 0); row 100's cell
    // scrolled beneath it.
    g.click((150.0, 10.0));
    assert_eq!(g.seen.presses.borrow().as_slice(), &[(11, 0)]);
    // A scrolling cell below the header.
    g.click((150.0, 50.0));
    assert_eq!(g.seen.presses.borrow().last(), Some(&(11, 102)));
}

/// `scroll_to_cell` lands a cell just past the frozen header and pinned
/// column, not under them.
#[test]
fn virtual_grid_scroll_to_cell_lands_past_the_frozen_panes() {
    let g = grid(Spec { frozen: frozen(), ..Default::default() });
    g.handle().scroll_to_cell(20, 50);
    g.frame();
    assert_eq!(g.handle().scroll_offset(), (19.0 * COL, 49.0 * ROW));
    assert_eq!(g.screen_origin((20, 50)), (COL, ROW));
}

// ---------------------------------------------------------------------------
// Data
// ---------------------------------------------------------------------------

/// A data change rebuilds the cells whose content key changed (and only
/// those, when the key is stable), and a shorter grid clamps the offset.
#[test]
fn virtual_grid_data_change_rebuilds_changed_cells_and_clamps() {
    let g = grid(Spec::default());
    let before = g.seen.builds.get();
    g.rows.set(ROWS + 10);
    g.frame();
    assert_eq!(g.seen.builds.get(), before, "a new row count with stable keys rebuilds nothing in view");

    // New data: every key changes. (The data effect re-diffs on counts and
    // sizes, which a real data change moves too.)
    g.version.set(1);
    g.rows.set(ROWS + 11);
    g.frame();
    assert_eq!(g.label((1, 1)), "c1r1v1", "a changed key rebuilds the cell");
    assert_eq!(g.mounted(), cells(0..=4, 0..=15));

    g.reader_scrolls_to(0.0, 3000.0);
    g.rows.set(30);
    g.frame();
    assert_eq!(g.handle().scroll_offset(), (0.0, 30.0 * ROW - H), "clamped into the shorter grid");
    assert!(g.mounted().contains(&(0, 29)));
    assert!(g.mounted().iter().all(|&(_, r)| r < 30), "no cell past the last row");
}

/// A scroll asked for before the grid had data or a viewport lands once it
/// has them.
#[test]
fn virtual_grid_scroll_requested_before_data_lands_later() {
    let g = grid(Spec { rows: 0, ..Default::default() });
    assert!(g.mounted().is_empty());
    // The data and the seek in one flush, as an app seeks to "today" in the
    // flush that loads its rows: the data effect runs first.
    g.rows.set(ROWS);
    g.app.world().flush();
    g.handle().scroll_to(0.0, 400.0);
    g.frame();
    assert_eq!(g.handle().scroll_offset(), (0.0, 400.0));
    assert!(g.mounted().contains(&(0, 20)));
}

/// `keep_row_mounted` / `keep_col_mounted` keep a row's and a column's
/// cells, same views, while the grid scrolls far from them.
#[test]
fn virtual_grid_kept_row_and_column_stay_mounted() {
    let g = grid(Spec::default());
    let original = g.labels().into_iter().find(|(a, _, _)| *a == (2, 3)).map(|(_, _, n)| n).expect("mounted");
    g.handle().keep_row_mounted(Some(3));
    g.handle().keep_col_mounted(Some(2));
    g.reader_scrolls_to(2000.0, 3000.0);
    let mounted = g.mounted();
    assert!(mounted.contains(&(2, 3)), "the kept cell");
    assert!(mounted.contains(&(21, 3)), "the kept row across the columns in view");
    assert!(mounted.contains(&(2, 155)), "the kept column across the rows in view");
    let now = g.labels().into_iter().find(|(a, _, _)| *a == (2, 3)).map(|(_, _, n)| n).expect("mounted");
    assert!(Rc::ptr_eq(&original, &now), "the same cell, not a rebuilt one");

    g.handle().keep_row_mounted(None);
    g.handle().keep_col_mounted(None);
    g.frame();
    assert!(!g.mounted().contains(&(2, 3)));
}

// ---------------------------------------------------------------------------
// Reuse, size, scrollport
// ---------------------------------------------------------------------------

/// A grid built with a reusable renderer rebinds the cells that scrolled
/// away to the positions that scrolled in, instead of building new ones,
/// and the rebound cells show their new position in the same frame.
#[test]
fn virtual_grid_recycled_cells_are_rebound_not_rebuilt() {
    let g = grid(Spec { recycled: true, ..Default::default() });
    let built = g.seen.builds.get();
    assert_eq!(built, 5 * 16);
    g.reader_scrolls_to(0.0, 1000.0);
    assert_eq!(g.seen.builds.get(), built, "every cell that entered took one that left");
    assert_eq!(g.mounted(), cells(0..=4, 50..=65));
    assert_eq!(g.label((3, 60)), "c3r60v0", "a rebound cell shows its new position");
    assert_eq!(g.screen_origin((3, 60)), (3.0 * COL, 10.0 * ROW));
}

/// A grid styled to fit its content (`flex_grow: 0` + `flex_basis: auto`)
/// is exactly as tall as its rows, and the scrollport reports the box the
/// cells show through.
#[test]
fn virtual_grid_fits_its_rows_and_reports_its_scrollport() {
    let g = grid(Spec { fit: true, rows: 5, ..Default::default() });
    let frame = g.backend.borrow().layout_frame(&g.scroller());
    assert_eq!((frame.width, frame.height), (W, 5.0 * ROW), "as tall as its rows, as wide as its column");
    assert_eq!(g.handle().scrollport(), Some(Scrollport::overlay(W, 5.0 * ROW)));

    let reports: Rc<RefCell<Vec<Scrollport>>> = Rc::default();
    let sink = reports.clone();
    let _sub: LayoutSubscription = g.handle().on_scrollport(move |s| sink.borrow_mut().push(s));
    g.rows.set(8);
    g.frame();
    assert_eq!(reports.borrow().last(), Some(&Scrollport::overlay(W, 8.0 * ROW)));
}

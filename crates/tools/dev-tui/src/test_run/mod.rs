//! The interactive panel for a test run: every test in every column as a box,
//! the workers, a failure's log, filters and reruns, live from the run's
//! [`dev_events::test_run`] events.
//!
//! The layers are the dev panel's:
//!
//! - [`model`]: a pure fold of the events;
//! - [`view`]: the model and the keys' choices laid out for a size and a time;
//! - [`panel`]: `#[component]`s drawing that with `ui!`;
//!
//! with [`Controller`] tying them to the live run. Every word and glyph drawn
//! comes from [`Labels`]; names and messages from the project are data.
//!
//! The panel only shows a run and asks for a rerun: it starts and stops
//! nothing. [`run`] returns when the user quits, and the caller tells a
//! finished run from a stopped one.

pub mod labels;
pub mod model;
pub mod panel;
pub mod view;

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use dev_events::Queue;
use host_terminal::{KeyCode, KeyEvent, KeyModifiers};
use runtime_core::{signal, ui, Element, Signal};

pub use labels::Labels;

use crate::lines::Line;
use model::{BoxState, Model};
use panel::TestPanel;
use view::{Frame, GridRow, LogPane, SuiteFilter, Ui};

/// How often the open log is read again.
const LOG_READ_MS: u64 = 500;

/// Options for [`run`].
#[derive(Clone)]
pub struct RunOptions {
    pub labels: Labels,
    /// `false` draws no colour and no fill (`NO_COLOR`).
    pub color: bool,
    /// `r`: the failed boxes to run again.
    pub on_rerun: Arc<dyn Fn(Vec<Pick>) + Send + Sync>,
    /// The end of a log file, or why it can't be read.
    pub read_log: Arc<dyn Fn(&str) -> Result<String, String> + Send + Sync>,
}

/// Tests to run in one column. No cases means all of them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pick {
    pub column: u32,
    pub cases: Vec<String>,
}

/// A key the panel acts on. Ctrl-C is the terminal host's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TestKey {
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    Enter,
    PageUp,
    PageDown,
    Escape,
    Char(char),
}

impl TestKey {
    /// The panel's meaning of a key press, if it has one.
    pub fn of(key: &KeyEvent) -> Option<TestKey> {
        if key.modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) {
            return None;
        }
        Some(match key.code {
            KeyCode::Up => TestKey::Up,
            KeyCode::Down => TestKey::Down,
            KeyCode::Left => TestKey::Left,
            KeyCode::Right => TestKey::Right,
            KeyCode::Home => TestKey::Home,
            KeyCode::End => TestKey::End,
            KeyCode::Enter => TestKey::Enter,
            KeyCode::PageUp => TestKey::PageUp,
            KeyCode::PageDown => TestKey::PageDown,
            KeyCode::Esc => TestKey::Escape,
            KeyCode::Char(c) if "nNsSpPtT0flrqy".contains(c) => TestKey::Char(c),
            _ => return None,
        })
    }
}

/// The panel's signals: one per block of the screen.
#[derive(Clone, Copy)]
struct Signals {
    header: Signal<Vec<Line>>,
    progress: Signal<Vec<Line>>,
    workers: Signal<Vec<Line>>,
    headings: Signal<Vec<Line>>,
    rows: Signal<Vec<GridRow>>,
    message: Signal<Vec<Line>>,
    position: Signal<Vec<Line>>,
    detail: Signal<Vec<Line>>,
    log: Signal<Vec<Line>>,
    footer: Signal<Vec<Line>>,
}

/// The open log as last read.
struct ReadLog {
    path: String,
    at_ms: u64,
    text: Result<String, String>,
}

/// Drives the panel from the run.
pub struct Controller {
    events: Queue,
    opts: RunOptions,
    model: RefCell<Model>,
    ui: RefCell<Ui>,
    keys: RefCell<VecDeque<TestKey>>,
    log: RefCell<Option<ReadLog>>,
    quit: Cell<bool>,
    /// The latest event's time, and when it was drained: the run's clock
    /// between events.
    clock: Cell<(u64, Instant)>,
    signals: Signals,
}

impl Controller {
    /// Must run inside the panel's world: it creates the signals.
    pub fn new(events: Queue, opts: RunOptions) -> Rc<Self> {
        Rc::new(Self {
            events,
            opts,
            model: RefCell::new(Model::default()),
            ui: RefCell::new(Ui::default()),
            keys: RefCell::new(VecDeque::new()),
            log: RefCell::new(None),
            quit: Cell::new(false),
            clock: Cell::new((0, Instant::now())),
            signals: Signals {
                header: signal(Vec::new()),
                progress: signal(Vec::new()),
                workers: signal(Vec::new()),
                headings: signal(Vec::new()),
                rows: signal(Vec::new()),
                message: signal(Vec::new()),
                position: signal(Vec::new()),
                detail: signal(Vec::new()),
                log: signal(Vec::new()),
                footer: signal(Vec::new()),
            },
        })
    }

    /// Queue a key for the next frame.
    pub fn key(&self, key: TestKey) {
        self.keys.borrow_mut().push_back(key);
    }

    /// The terminal host's key hook. The panel takes its keys, `q` and Esc
    /// among them, so only Ctrl-C quits without the panel's say.
    pub fn key_handler(self: &Rc<Self>) -> Rc<dyn Fn(&KeyEvent) -> bool> {
        let this = self.clone();
        Rc::new(move |key| match TestKey::of(key) {
            Some(k) => {
                this.key(k);
                true
            }
            None => false,
        })
    }

    /// Whether the panel has asked the host to quit.
    pub fn quit_requested(&self) -> bool {
        self.quit.get()
    }

    /// The screen's choices, as the keys left them.
    pub fn ui(&self) -> Ui {
        self.ui.borrow().clone()
    }

    /// The number of rows the screen holds.
    pub fn row_count(&self) -> usize {
        self.signals.rows.peek().len()
    }

    /// One live frame: the run's clock and the terminal's size.
    pub fn pump(&self) {
        let (at, drained) = self.clock.get();
        let now = at + drained.elapsed().as_millis() as u64;
        let size = runtime_core::viewport_size().peek();
        self.pump_at(now, size.width.max(1.0) as usize, size.height.max(1.0) as usize);
    }

    /// One frame at run time `now_ms` for a `width` x `height` terminal.
    pub fn pump_at(&self, now_ms: u64, width: usize, height: usize) {
        let events = self.events.drain();
        if let Some(last) = events.last() {
            self.clock.set((last.at_ms, Instant::now()));
        }
        {
            let mut model = self.model.borrow_mut();
            let mut ui = self.ui.borrow_mut();
            for event in &events {
                let was_running = model.running();
                model.apply(event, &self.opts.labels);
                if model.running() {
                    ui.sent = false;
                } else if was_running {
                    // A round that broke before its tests shows why.
                    let broke = model.finished.as_ref().is_some_and(|f| f.error.is_some());
                    if broke && model.tests.is_empty() && model.log_file.is_some() {
                        ui.log = LogPane::Run;
                        ui.back = 0;
                    }
                }
            }
        }
        let keys: Vec<TestKey> = self.keys.borrow_mut().drain(..).collect();
        for key in keys {
            self.apply_key(key);
        }
        let model = self.model.borrow();
        let now_ms = now_ms.max(model.now_ms);
        let mut ui = self.ui.borrow_mut();
        view::settle(&model, &mut ui);
        self.read_log(&model, &ui, now_ms);
        let log = self.log.borrow();
        let screen = view::screen(
            &model,
            &mut ui,
            &Frame {
                now_ms,
                width,
                height,
                log: log.as_ref().map(|l| &l.text),
                labels: &self.opts.labels,
                color: self.opts.color,
            },
        );
        // Equality-guarded: a frame that shows nothing new writes nothing.
        let s = &self.signals;
        s.header.set(screen.header);
        s.progress.set(screen.progress);
        s.workers.set(screen.workers);
        s.headings.set(screen.headings);
        s.rows.set(screen.rows);
        s.message.set(screen.message);
        s.position.set(screen.position);
        s.detail.set(screen.detail);
        s.log.set(screen.log);
        s.footer.set(screen.footer);
    }

    fn read_log(&self, model: &Model, ui: &Ui, now_ms: u64) {
        let Some(path) = view::log_path(model, ui) else {
            *self.log.borrow_mut() = None;
            return;
        };
        let fresh = self
            .log
            .borrow()
            .as_ref()
            .is_some_and(|l| l.path == path && now_ms.saturating_sub(l.at_ms) < LOG_READ_MS);
        if !fresh {
            let text = (self.opts.read_log)(&path);
            *self.log.borrow_mut() = Some(ReadLog { path, at_ms: now_ms, text });
        }
    }

    fn quit(&self) {
        self.quit.set(true);
        host_terminal::request_quit();
    }

    fn apply_key(&self, key: TestKey) {
        let model = self.model.borrow();
        let mut ui = self.ui.borrow_mut();
        if ui.asking {
            match key {
                TestKey::Char('y') => self.quit(),
                TestKey::Char('n') | TestKey::Escape => ui.asking = false,
                _ => {}
            }
            return;
        }
        let shown = view::visible(&model, &ui);
        let row = shown.tests.iter().position(|&t| t == ui.test).unwrap_or(0);
        let column = shown.columns.iter().position(|&c| c == ui.column).unwrap_or(0);
        let last_row = shown.tests.len().saturating_sub(1);
        let to_row = |ui: &mut Ui, i: usize| {
            if let Some(&test) = shown.tests.get(i.min(last_row)) {
                ui.test = test;
                ui.follow = false;
                ui.back = 0;
            }
        };
        let to_column = |ui: &mut Ui, i: usize| {
            if let Some(&column) = shown.columns.get(i.min(shown.columns.len().saturating_sub(1))) {
                ui.column = column;
                ui.follow = false;
                ui.back = 0;
            }
        };
        match key {
            TestKey::Up => to_row(&mut ui, row.saturating_sub(1)),
            TestKey::Down => to_row(&mut ui, row + 1),
            TestKey::Left => to_column(&mut ui, column.saturating_sub(1)),
            TestKey::Right => to_column(&mut ui, column + 1),
            TestKey::Home => to_row(&mut ui, 0),
            TestKey::End => to_row(&mut ui, last_row),
            TestKey::Enter => {
                ui.log = if ui.log == LogPane::Box { LogPane::Off } else { LogPane::Box };
                ui.back = 0;
            }
            TestKey::PageUp if ui.log != LogPane::Off => ui.back += ui.log_page.saturating_sub(1).max(1),
            TestKey::PageDown if ui.log != LogPane::Off => {
                ui.back = ui.back.saturating_sub(ui.log_page.saturating_sub(1).max(1));
            }
            TestKey::PageUp => {
                let page = ui.page;
                to_row(&mut ui, row.saturating_sub(page));
            }
            TestKey::PageDown => {
                let page = ui.page;
                to_row(&mut ui, row + page);
            }
            TestKey::Escape => ui.log = LogPane::Off,
            TestKey::Char(c @ ('n' | 'N')) => {
                let failures: Vec<(u32, usize)> = view::failures(&model, &shown).collect();
                // Boxes in the grid's order: by row, then by column.
                let place = |&(c, t): &(u32, usize)| (t, shown.columns.iter().position(|&x| x == c));
                let here = (ui.test, shown.columns.iter().position(|&x| x == ui.column));
                let next = if c == 'n' {
                    failures.iter().find(|&f| place(f) > here).or(failures.first())
                } else {
                    failures.iter().rev().find(|&f| place(f) < here).or(failures.last())
                };
                if let Some(&(column, test)) = next {
                    (ui.column, ui.test, ui.follow, ui.back) = (column, test, false, 0);
                }
            }
            TestKey::Char(c @ ('s' | 'S')) => {
                let mut suites = vec![SuiteFilter::All];
                for test in &model.tests {
                    for group in &test.groups {
                        let suite = SuiteFilter::Suite(group.clone());
                        if !suites.contains(&suite) {
                            suites.push(suite);
                        }
                    }
                }
                if suites.len() > 1 && model.tests.iter().any(|t| t.groups.is_empty()) {
                    suites.push(SuiteFilter::Loose);
                }
                ui.suite = step(&suites, &ui.suite, c == 's');
            }
            TestKey::Char(c @ ('p' | 'P')) => {
                let mut platforms: Vec<Option<String>> = vec![None];
                for column in &model.columns {
                    let platform = Some(column.info.platform.clone());
                    if !platforms.contains(&platform) {
                        platforms.push(platform);
                    }
                }
                ui.platform = step(&platforms, &ui.platform, c == 'p');
            }
            TestKey::Char(c @ ('t' | 'T')) => {
                let states = [
                    None,
                    Some(BoxState::Failed),
                    Some(BoxState::Running),
                    Some(BoxState::Waiting),
                    Some(BoxState::Passed),
                    Some(BoxState::Skipped),
                ];
                ui.state = step(&states, &ui.state, c == 't');
            }
            TestKey::Char('0') => {
                ui.suite = SuiteFilter::All;
                ui.platform = None;
                ui.state = None;
            }
            TestKey::Char('f') => ui.follow = true,
            TestKey::Char('l') => {
                ui.log = if ui.log == LogPane::Run { LogPane::Off } else { LogPane::Run };
                ui.back = 0;
            }
            TestKey::Char('r') => {
                let picks = view::picks(&model, &ui);
                if !ui.sent && !picks.is_empty() {
                    ui.sent = true;
                    (self.opts.on_rerun)(picks);
                }
            }
            TestKey::Char('q') => {
                if model.running() {
                    ui.asking = true;
                } else {
                    self.quit();
                }
            }
            TestKey::Char(_) => {}
        }
    }

    /// The panel element. `live` runs [`Self::pump`] every frame; without it
    /// the caller pumps (tests).
    pub fn element(self: &Rc<Self>, live: bool) -> Element {
        let s = self.signals;
        let on_frame: Option<Rc<dyn Fn()>> = live.then(|| {
            let this = self.clone();
            Rc::new(move || this.pump()) as Rc<dyn Fn()>
        });
        ui! {
            TestPanel(
                header = s.header.read_only(),
                progress = s.progress.read_only(),
                workers = s.workers.read_only(),
                headings = s.headings.read_only(),
                rows = s.rows.read_only(),
                message = s.message.read_only(),
                position = s.position.read_only(),
                detail = s.detail.read_only(),
                log = s.log.read_only(),
                footer = s.footer.read_only(),
                on_frame = on_frame,
            )
        }
    }
}

/// The value after `current` in `all`, or before it, wrapping. A value that
/// is no longer offered starts over.
fn step<T: Clone + PartialEq>(all: &[T], current: &T, forward: bool) -> T {
    let n = all.len();
    let i = all.iter().position(|v| v == current).unwrap_or(0);
    all[(i + if forward { 1 } else { n - 1 }) % n].clone()
}

/// Boot the panel on this terminal. Blocks until the user quits (`q`, or
/// Ctrl-C).
pub fn run(events: Queue, opts: RunOptions) -> Result<(), host_terminal::RunError> {
    // The host takes its key hook before it mounts, and the controller's
    // signals need the mounted world: the hook reaches it through this slot.
    let slot: Rc<RefCell<Option<Rc<Controller>>>> = Rc::new(RefCell::new(None));
    let for_keys = slot.clone();
    let on_key: Rc<dyn Fn(&KeyEvent) -> bool> = Rc::new(move |key| match for_keys.borrow().as_ref() {
        Some(c) => (c.key_handler())(key),
        None => false,
    });
    let host_opts = host_terminal::RunOptions {
        target_fps: 30,
        on_key: Some(on_key),
        // One layout pixel per cell: the panel is authored in cells.
        cell_size: None,
    };
    host_terminal::run(
        move || {
            crate::install_theme();
            let controller = Controller::new(events, opts);
            *slot.borrow_mut() = Some(controller.clone());
            controller.element(true)
        },
        host_opts,
        |_| {},
    )
}

//! The test panel as the terminal draws it: a scripted run rendered through
//! the framework's terminal backend, each state frozen as a golden grid, and
//! the panel's keys driven through the hook the terminal host calls.
//!
//! The events carry fixed run times and the panel is pumped with a fixed
//! clock, so every grid is deterministic. Goldens live in `tests/goldens/`;
//! re-baseline deliberately with
//! `IDEALYST_FREEZE_GOLDENS=1 cargo test -p dev-tui` and review the diff.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use backend_terminal::{Grid, TerminalBackend};
use dev_events::test_run::{
    CaseOutcome, CaseSkip, ColumnOutcome, PlannedCase, TestColumn, TestEvent, TestStage, WorkerState,
};
use dev_events::{DevEvent, Envelope, Queue, Sink, SCHEMA_VERSION};
use dev_tui::test_run::model::{BoxState, Model};
use dev_tui::test_run::{Controller, Labels, Pick, RunOptions};
use host_terminal::{KeyCode, KeyEvent, KeyModifiers};

mod test_scheduler {
    //! Queue-only scheduler: host-terminal's microtask semantics
    //! (drain-until-empty), no clock.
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
        fn after_ms(&self, _ms: i32, _f: Box<dyn FnOnce() + 'static>) -> Box<dyn ScheduleHandle> {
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

    pub fn drain() {
        while let Some(task) = QUEUE.with(|q| q.borrow_mut().pop_front()) {
            task();
        }
    }
}

const RUNNING: (u8, u8, u8) = (0xe5, 0xb4, 0x43);
const PASSED: (u8, u8, u8) = (0x5c, 0xbf, 0x7c);
const FAILED: (u8, u8, u8) = (0xe5, 0x67, 0x6b);

const TESTS: [&str; 16] = [
    "signs_in",
    "adds_an_item",
    "removes_an_item",
    "opens_the_menu_by_swipe",
    "pays_with_a_saved_card",
    "refunds_an_order",
    "shows_an_empty_basket",
    "keeps_the_basket_after_a_reload",
    "searches_by_name",
    "sorts_by_price",
    "changes_the_quantity",
    "applies_a_voucher",
    "rejects_an_expired_voucher",
    "prints_a_receipt",
    "signs_out",
    "remembers_the_theme",
];

const LOG: &str = "tap \"Add to basket\"\nwait for \"1 item\"\nthread 'main' panicked at tests/robot.rs:41:5:\nexpected 1 row in the basket, found 0\n";

/// A mounted panel and the run feeding it.
struct Harness {
    cols: u16,
    rows: u16,
    backend: Rc<RefCell<TerminalBackend>>,
    app: Option<backend_terminal::newcore::NewCoreApp>,
    controller: Rc<Controller>,
    events: Queue,
    reruns: Arc<Mutex<Vec<Vec<Pick>>>>,
    reads: Arc<Mutex<Vec<String>>>,
    seq: u64,
}

impl Harness {
    fn new(cols: u16, rows: u16) -> Self {
        Self::with(cols, rows, Labels::default, true)
    }

    fn with(cols: u16, rows: u16, labels: fn() -> Labels, color: bool) -> Self {
        test_scheduler::ensure_installed();
        let backend = Rc::new(RefCell::new(TerminalBackend::new()));
        backend_terminal::install_global_self(Rc::downgrade(&backend));
        backend.borrow_mut().set_viewport(cols, rows);
        let events = Queue::new();
        let reruns: Arc<Mutex<Vec<Vec<Pick>>>> = Arc::default();
        let reads: Arc<Mutex<Vec<String>>> = Arc::default();
        let slot: Rc<RefCell<Option<Rc<Controller>>>> = Rc::new(RefCell::new(None));
        let (for_build, queue) = (slot.clone(), events.clone());
        let (on_rerun, on_read) = (reruns.clone(), reads.clone());
        let app = backend_terminal::newcore::start(backend.clone(), |_| {}, move || {
            dev_tui::install_theme();
            let controller = Controller::new(
                queue,
                RunOptions {
                    labels: labels(),
                    color,
                    on_rerun: Arc::new(move |picks| on_rerun.lock().unwrap().push(picks)),
                    read_log: Arc::new(move |path| {
                        on_read.lock().unwrap().push(path.to_string());
                        match path {
                            "/logs/gone.log" => Err("No such file or directory".into()),
                            "/logs/run.log" => Ok("error[E0425]: cannot find value `basket`\n --> tests/robot.rs:12:5\n".into()),
                            _ => Ok(LOG.into()),
                        }
                    }),
                },
            );
            *for_build.borrow_mut() = Some(controller.clone());
            controller.element(false)
        });
        let controller = slot.borrow().clone().expect("mounted");
        Harness { cols, rows, backend, app: Some(app), controller, events, reruns, reads, seq: 0 }
    }

    fn at(&mut self, at_ms: u64, event: TestEvent) {
        self.seq += 1;
        self.events.emit(&Envelope { v: SCHEMA_VERSION, seq: self.seq, at_ms, event: DevEvent::Test { event } });
    }

    /// Press a key as the terminal host delivers it. Returns whether the
    /// panel took it.
    fn key(&self, code: KeyCode) -> bool {
        (self.controller.key_handler())(&KeyEvent::new(code, KeyModifiers::NONE))
    }

    fn press(&self, keys: &str) {
        for c in keys.chars() {
            assert!(self.key(KeyCode::Char(c)), "{c} is the panel's");
        }
    }

    fn grid(&self, now_ms: u64) -> Grid {
        let app = self.app.as_ref().unwrap();
        app.world().enter(|| self.controller.pump_at(now_ms, self.cols as usize, self.rows as usize));
        backend_terminal::newcore::flush_sync();
        test_scheduler::drain();
        self.backend.borrow_mut().render_to_grid()
    }

    fn frame(&self, now_ms: u64) -> Vec<String> {
        lines(&self.grid(now_ms))
    }

    fn text(&self, now_ms: u64) -> String {
        self.frame(now_ms).join("\n")
    }

    fn rows_shown(&self) -> usize {
        self.app.as_ref().unwrap().world().enter(|| self.controller.row_count())
    }
}

impl Drop for Harness {
    fn drop(&mut self) {
        if let Some(app) = self.app.take() {
            app.stop();
        }
    }
}

fn lines(grid: &Grid) -> Vec<String> {
    (0..grid.rows)
        .map(|r| {
            let line: String = (0..grid.cols)
                .map(|c| {
                    let g = grid.cell(c, r).map(|cell| cell.glyph).unwrap_or(' ');
                    if g.is_control() || g == '\0' { ' ' } else { g }
                })
                .collect();
            line.trim_end().to_string()
        })
        .collect()
}

fn golden(name: &str, grid: &[String]) {
    let text = grid.join("\n") + "\n";
    let goldens = parity_goldens::Goldens::new(env!("CARGO_MANIFEST_DIR"));
    goldens.freeze_text(name, &text);
    goldens.check_text(name, &text);
}

// ---------------------------------------------------------------- the script

fn column(id: u32, platform: &str, class: &str, size: Option<&str>, device: Option<&str>) -> TestColumn {
    TestColumn {
        id,
        label: format!("{class} {id}"),
        platform: platform.into(),
        class: Some(class.into()),
        size: size.map(str::to_string),
        device: device.map(str::to_string),
        engine: (platform == "web").then(|| "chromium".into()),
        skip: None,
    }
}

fn shop_columns() -> Vec<TestColumn> {
    let mut ios = column(3, "ios", "phone", None, Some("iPhone 17"));
    ios.skip = Some("iOS needs Xcode, which this machine doesn't have".into());
    vec![
        column(0, "web", "phone", Some("390×844"), None),
        column(1, "web", "tablet", Some("820×1180"), None),
        column(2, "web", "desktop", Some("1440×900"), None),
        ios,
    ]
}

fn case(name: &str) -> PlannedCase {
    PlannedCase { id: format!("{name}::idea_suites_smoke"), name: name.into(), groups: Vec::new(), skip: None }
}

fn id(name: &str) -> String {
    case(name).id
}

fn cases(column: u32) -> Vec<PlannedCase> {
    TESTS
        .iter()
        .enumerate()
        .map(|(i, name)| {
            let mut c = case(name);
            if i < 3 {
                c.groups = vec!["smoke".into()];
            }
            if column == 2 && *name == "opens_the_menu_by_swipe" {
                c.skip = Some(CaseSkip::NotApplicable { reason: "needs touch; this is a pointer".into() });
            }
            c
        })
        .collect()
}

fn run_started(round: u32, columns: Vec<TestColumn>) -> TestEvent {
    TestEvent::RunStarted {
        round,
        runner: "idealyst test".into(),
        title: "Shop".into(),
        workers: 4,
        columns,
        log_file: Some("/logs/run.log".into()),
    }
}

fn start(column: u32, name: &str, worker: &str) -> TestEvent {
    TestEvent::CaseStarted {
        column,
        case: id(name),
        worker: worker.into(),
        log: Some(format!("/logs/r1-c{column}/{name}.log")),
    }
}

fn end(column: u32, name: &str, worker: &str, outcome: CaseOutcome, ms: u64) -> TestEvent {
    TestEvent::CaseFinished { column, case: id(name), worker: worker.into(), outcome, ms }
}

fn failed(message: &str) -> CaseOutcome {
    CaseOutcome::Failed { message: Some(message.into()) }
}

const BASKET: &str = "expected 1 row in the basket, found 0 (tests/robot.rs:41)";

fn stage_started(stage: TestStage, on: Option<&str>) -> TestEvent {
    TestEvent::StageStarted { stage, on: on.map(str::to_string), log: on.map(|o| format!("/logs/{o}.log")) }
}

fn stage_finished(stage: TestStage, on: Option<&str>, ok: bool) -> TestEvent {
    TestEvent::StageFinished { stage, on: on.map(str::to_string), ok, ms: 10 }
}

fn building(h: &mut Harness, columns: Vec<TestColumn>) {
    h.at(0, run_started(1, columns));
    h.at(0, stage_started(TestStage::BuildTests, None));
    h.at(30_000, stage_finished(TestStage::BuildTests, None, true));
    h.at(30_000, stage_started(TestStage::BuildApp, Some("web")));
}

/// Four workers part way through the shop's run.
fn running(h: &mut Harness) {
    building(h, shop_columns());
    for c in 0..3 {
        h.at(30_000, TestEvent::ColumnPlanned { column: c, cases: cases(c) });
    }
    h.at(40_000, stage_finished(TestStage::BuildApp, Some("web"), true));
    for i in 0..4 {
        let state = WorkerState::Ready;
        h.at(40_000, TestEvent::WorkerChanged { worker: format!("web {i}"), state, column: Some(i % 3) });
    }
    let mut t = 41_000;
    let mut run = |h: &mut Harness, c: u32, name: &str, outcome: CaseOutcome| {
        let worker = format!("web {c}");
        h.at(t, start(c, name, &worker));
        t += 100;
        h.at(t, end(c, name, &worker, outcome, 100));
    };
    for name in &TESTS[..3] {
        for c in 0..3 {
            let outcome = if c == 1 && *name == "adds_an_item" { failed(BASKET) } else { CaseOutcome::Passed };
            run(h, c, name, outcome);
        }
    }
    run(h, 0, "opens_the_menu_by_swipe", failed("the menu did not open (tests/robot.rs:60)"));
    run(h, 1, "opens_the_menu_by_swipe", CaseOutcome::Passed);
    h.at(98_800, start(0, "pays_with_a_saved_card", "web 0"));
    h.at(99_100, start(1, "pays_with_a_saved_card", "web 1"));
    h.at(101_200, start(2, "refunds_an_order", "web 2"));
    h.at(101_600, start(0, "refunds_an_order", "web 3"));
}

const NOW: u64 = 102_000;

fn finish_all(h: &mut Harness) {
    running(h);
    let on = [(0, "pays_with_a_saved_card", "web 0"), (1, "pays_with_a_saved_card", "web 1"), (2, "refunds_an_order", "web 2"), (0, "refunds_an_order", "web 3")];
    for (c, name, worker) in on {
        h.at(103_000, end(c, name, worker, CaseOutcome::Passed, 3200));
    }
    for c in 0..3 {
        for name in &TESTS[4..] {
            let done = on.iter().any(|(oc, on, _)| *oc == c && on == name);
            if !done {
                h.at(104_000, start(c, name, "web 0"));
                h.at(104_100, end(c, name, "web 0", CaseOutcome::Passed, 100));
            }
        }
    }
    h.at(189_000, TestEvent::ColumnFinished { column: 0, outcome: ColumnOutcome::Failed });
    h.at(189_000, TestEvent::ColumnFinished { column: 1, outcome: ColumnOutcome::Failed });
    h.at(189_000, TestEvent::ColumnFinished { column: 2, outcome: ColumnOutcome::Passed });
    h.at(190_000, TestEvent::RunFinished { round: 1, code: 1, ms: 190_000, error: None });
}

fn build_failed(h: &mut Harness) {
    h.at(0, run_started(1, shop_columns()));
    h.at(0, stage_started(TestStage::BuildTests, None));
    h.at(5_000, stage_finished(TestStage::BuildTests, None, false));
    let error = Some("cargo test --no-run failed".to_string());
    h.at(5_000, TestEvent::RunFinished { round: 1, code: 1, ms: 5_000, error });
}

// --------------------------------------------------------------------- goldens

#[test]
fn the_panel_while_it_builds() {
    let mut h = Harness::new(100, 30);
    building(&mut h, shop_columns());
    let grid = h.frame(102_000);
    golden("test_building", &grid);
    let text = grid.join("\n");
    assert!(text.contains("building the app · web · 1m 12s"), "{text}");
    assert!(text.contains("waiting for the list of tests"), "{text}");
}

#[test]
fn the_panel_while_tests_run() {
    let mut h = Harness::new(100, 30);
    running(&mut h);
    golden("test_running", &h.frame(NOW));
}

#[test]
fn the_panel_on_a_narrow_terminal() {
    let mut h = Harness::new(60, 24);
    running(&mut h);
    golden("test_running_narrow", &h.frame(NOW));
}

#[test]
fn a_finished_run_rests_on_its_first_failure() {
    let mut h = Harness::new(100, 30);
    finish_all(&mut h);
    let grid = h.frame(200_000);
    golden("test_finished", &grid);
    let text = grid.join("\n");
    assert!(text.contains("finished in 03:10"), "{text}");
    assert!(text.contains("r rerun 2 failed"), "{text}");
    assert!(text.ends_with("q quit"), "the footer gives way without losing a key: {text}");
    assert!(text.contains(BASKET) || text.contains("the menu did not open"), "{text}");
    assert!(!text.contains("workers"), "{text}");
}

#[test]
fn enter_opens_the_box_log_and_esc_closes_it() {
    let mut h = Harness::new(100, 30);
    finish_all(&mut h);
    h.frame(200_000);
    h.press("n");
    let grid = h.frame(200_100);
    assert!(h.key(KeyCode::Enter));
    let open = h.frame(200_200);
    golden("test_log", &open);
    assert!(open.join("\n").contains("expected 1 row in the basket, found 0"), "{open:?}");
    assert!(h.key(KeyCode::Esc), "Esc never reaches the host");
    assert_eq!(h.frame(200_300), grid);
    assert!(h.key(KeyCode::Esc));
    assert!(!h.controller.quit_requested());
}

#[test]
fn the_log_is_read_at_most_twice_a_second_and_only_while_open() {
    let mut h = Harness::new(100, 30);
    finish_all(&mut h);
    h.frame(200_000);
    assert!(h.reads.lock().unwrap().is_empty());
    h.key(KeyCode::Enter);
    for t in 0..10 {
        h.frame(200_000 + t * 100);
    }
    assert_eq!(h.reads.lock().unwrap().len(), 2);
}

#[test]
fn l_opens_the_run_log() {
    let mut h = Harness::new(100, 30);
    running(&mut h);
    h.press("l");
    golden("test_run_log", &h.frame(NOW));
    assert_eq!(h.reads.lock().unwrap().as_slice(), ["/logs/run.log"]);
}

#[test]
fn the_filters_narrow_the_grid_and_are_named() {
    let mut h = Harness::new(100, 30);
    finish_all(&mut h);
    h.press("t");
    let grid = h.frame(200_000);
    golden("test_filtered", &grid);
    let text = grid.join("\n");
    assert!(text.contains("state: failed"), "{text}");
    assert_eq!(h.rows_shown(), 2);

    h.press("s");
    h.frame(200_100);
    assert_eq!(h.rows_shown(), 1, "the smoke suite has one of the failures");

    h.press("0p");
    let text = h.text(200_200);
    assert!(text.contains("platform: web"), "{text}");
    assert!(!text.contains("iPhone 17"), "{text}");
    h.press("P0");
    assert!(h.text(200_300).contains("iPhone 17"));
}

#[test]
fn filters_that_match_nothing_say_how_to_clear_them() {
    let mut h = Harness::new(100, 30);
    finish_all(&mut h);
    // failed, running: nothing is running in a finished run.
    h.press("tt");
    let grid = h.frame(200_000);
    golden("test_no_match", &grid);
    assert!(grid.join("\n").contains("no tests match · 0 clears the filters"));
    h.press("0");
    assert!(!h.text(200_100).contains("no tests match"));
}

#[test]
fn q_asks_while_tests_run() {
    let mut h = Harness::new(100, 30);
    running(&mut h);
    h.press("q");
    let grid = h.frame(NOW);
    golden("test_quit", &grid);
    assert!(grid.join("\n").contains("stop the run and quit? y / n"));
    h.press("n");
    assert!(!h.text(NOW).contains("stop the run"));
    h.press("q");
    assert!(h.key(KeyCode::Esc));
    assert!(!h.text(NOW).contains("stop the run"));
    assert!(!h.controller.quit_requested());
    h.press("qy");
    h.frame(NOW);
    assert!(h.controller.quit_requested());
}

#[test]
fn q_quits_a_finished_run_without_asking() {
    let mut h = Harness::new(100, 30);
    finish_all(&mut h);
    h.frame(200_000);
    h.press("q");
    h.frame(200_100);
    assert!(h.controller.quit_requested());
}

#[test]
fn ctrl_c_is_left_to_the_host() {
    let h = Harness::new(100, 30);
    let ctrl_c = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
    assert!(!(h.controller.key_handler())(&ctrl_c));
}

#[test]
fn r_reruns_the_failed_boxes_the_filters_show() {
    let mut h = Harness::new(100, 30);
    finish_all(&mut h);
    h.frame(200_000);
    h.press("rr");
    h.frame(200_100);
    let failures = vec![
        Pick { column: 0, cases: vec![id("opens_the_menu_by_swipe")] },
        Pick { column: 1, cases: vec![id("adds_an_item")] },
    ];
    assert_eq!(h.reruns.lock().unwrap().as_slice(), [failures], "once per round");

    // The second round runs the two again.
    h.at(200_000, run_started(2, shop_columns()[..2].to_vec()));
    h.at(200_000, TestEvent::ColumnPlanned { column: 0, cases: vec![case("opens_the_menu_by_swipe")] });
    h.at(200_000, TestEvent::ColumnPlanned { column: 1, cases: vec![case("adds_an_item")] });
    h.at(201_000, start(1, "adds_an_item", "web 0"));
    h.at(202_000, end(1, "adds_an_item", "web 0", CaseOutcome::Passed, 1000));
    let grid = h.frame(202_000);
    golden("test_rerun", &grid);
    let text = grid.join("\n");
    assert!(text.contains("rerun 1"), "{text}");
    assert!(text.contains("failed, then passed on rerun 1"), "{text}");
}

#[test]
fn r_under_a_filter_reruns_only_what_it_shows() {
    let mut h = Harness::new(100, 30);
    finish_all(&mut h);
    h.press("s");
    h.frame(200_000);
    h.press("r");
    h.frame(200_100);
    let expected = vec![Pick { column: 1, cases: vec![id("adds_an_item")] }];
    assert_eq!(h.reruns.lock().unwrap().as_slice(), [expected]);
}

#[test]
fn a_failed_build_shows_its_error_and_the_run_log() {
    let mut h = Harness::new(100, 30);
    build_failed(&mut h);
    let grid = h.frame(5_000);
    golden("test_build_failed", &grid);
    let text = grid.join("\n");
    assert!(text.contains("✗ building the tests failed: cargo test --no-run failed"), "{text}");
    assert!(text.contains("cannot find value `basket`"), "{text}");
    h.press("r");
    h.frame(5_100);
    let all: Vec<Pick> = (0..4).map(|column| Pick { column, cases: Vec::new() }).collect();
    assert_eq!(h.reruns.lock().unwrap().as_slice(), [all]);
}

#[test]
fn a_log_that_cannot_be_read_says_so_with_its_path() {
    let mut h = Harness::new(100, 30);
    running(&mut h);
    h.at(101_700, TestEvent::CaseStarted {
        column: 2,
        case: id("signs_out"),
        worker: "web 2".into(),
        log: Some("/logs/gone.log".into()),
    });
    h.frame(NOW);
    for code in [KeyCode::End, KeyCode::Up, KeyCode::Right, KeyCode::Right, KeyCode::Enter] {
        h.key(code);
    }
    let text = h.text(NOW);
    assert!(text.contains("/logs/gone.log") && text.contains("No such file or directory"), "{text}");
}

fn many_columns(n: u32) -> Vec<TestColumn> {
    (0..n).map(|i| column(i, "web", "phone", Some(&format!("{}×800", 300 + i)), None)).collect()
}

fn planned(h: &mut Harness, columns: u32, tests: usize) {
    building(h, many_columns(columns));
    for c in 0..columns {
        let cases = (0..tests).map(|t| case(&format!("test_number_{t:03}"))).collect();
        h.at(30_000, TestEvent::ColumnPlanned { column: c, cases });
    }
}

#[test]
fn six_columns_on_a_large_terminal() {
    let mut h = Harness::new(200, 50);
    planned(&mut h, 6, 20);
    golden("test_six_columns", &h.frame(102_000));
}

#[test]
fn twelve_columns_scroll_sideways() {
    let mut h = Harness::new(60, 24);
    planned(&mut h, 12, 8);
    h.frame(102_000);
    for _ in 0..9 {
        h.key(KeyCode::Right);
    }
    let grid = h.frame(102_000);
    golden("test_scrolled", &grid);
    let text = grid.join("\n");
    assert!(text.contains("‹ "), "{text}");
    assert!(text.contains(" ›"), "{text}");
}

#[test]
fn a_tiny_terminal_asks_for_room() {
    let mut h = Harness::new(36, 10);
    running(&mut h);
    let grid = h.frame(NOW);
    golden("test_too_small", &grid);
    assert!(grid.join(" ").contains("make the terminal bigger"), "{grid:?}");
}

// ---------------------------------------------------------- colour and labels

/// The background of the first box showing `glyph` below the headings.
fn fill_of(grid: &Grid, glyph: char) -> Option<(u8, u8, u8)> {
    for r in 0..grid.rows {
        let line = &lines(grid)[r as usize];
        if !line.starts_with("  ") || line.starts_with("  web ") || !TESTS.iter().any(|t| line.contains(t)) {
            continue;
        }
        for c in 0..grid.cols {
            let cell = grid.cell(c, r)?;
            if cell.glyph == glyph {
                return cell.bg.map(|c| (c.r, c.g, c.b));
            }
        }
    }
    panic!("no box shows {glyph}");
}

#[test]
fn every_state_reads_without_colour() {
    let labels = Labels::default();
    let mut glyphs: Vec<char> = BoxState::ALL.iter().map(|&s| (labels.glyph)(s)).collect();
    glyphs.extend(&labels.spinner);
    let n = glyphs.len() - 1;
    glyphs.sort_unstable();
    glyphs.dedup();
    assert!(glyphs.len() >= n, "the seven glyphs differ: {glyphs:?}");

    let mut with = Harness::new(100, 30);
    running(&mut with);
    let coloured = with.grid(NOW);
    assert_eq!(fill_of(&coloured, '✓'), Some(PASSED));
    assert_eq!(fill_of(&coloured, '✗'), Some(FAILED));
    assert_eq!(fill_of(&coloured, (labels.spinner)[(NOW / 100) as usize % labels.spinner.len()]), Some(RUNNING));
    assert_eq!(fill_of(&coloured, '·'), None);
    assert_eq!(fill_of(&coloured, '/'), None);
    assert_eq!(fill_of(&coloured, '–'), None);
    drop(with);

    let mut without = Harness::with(100, 30, Labels::default, false);
    running(&mut without);
    let plain = without.grid(NOW);
    for r in 0..plain.rows {
        for c in 0..plain.cols {
            let cell = plain.cell(c, r).unwrap();
            // Uncoloured text is painted in the backend's own default.
            let fg = cell.fg.map(|f| (f.r, f.g, f.b));
            assert!(matches!(fg, None | Some((220, 220, 220))), "colour at {c},{r}: {fg:?}");
            assert!(cell.bg.is_none(), "fill at {c},{r}");
        }
    }
    assert_eq!(lines(&plain), lines(&coloured));
}

/// Every label replaced by `#`, so whatever English is left on screen was
/// drawn without going through [`Labels`].
fn marked() -> Labels {
    fn f<A: 'static>() -> Rc<dyn Fn(A) -> String> {
        Rc::new(|_| "#".to_string())
    }
    fn s() -> String {
        "#".into()
    }
    Labels {
        title: s(),
        workers_busy: f(),
        rerun_round: f(),
        finished_in: f(),
        separator: s(),
        ellipsis: s(),
        clock: f(),
        duration: f(),
        progress: f(),
        state: f(),
        filter_state: f(),
        glyph: Rc::new(|_| '#'),
        spinner: vec!['#'],
        cursor_open: '#',
        cursor_close: '#',
        bar_full: '#',
        bar_empty: '#',
        workers_title: s(),
        starting: s(),
        changing_size: s(),
        idle: s(),
        more_workers: f(),
        stage: f(),
        stage_failed: f(),
        run_failed: f(),
        waiting_for_tests: s(),
        no_tests: s(),
        no_match: s(),
        too_small: s(),
        column_skipped: s(),
        column_failures: f(),
        hidden_left: f(),
        hidden_right: f(),
        rows: f(),
        suite_filter: f(),
        no_suite: s(),
        platform_filter: f(),
        state_filter: f(),
        then_on_rerun: f(),
        not_started: s(),
        no_log: s(),
        unreadable_log: f(),
        run_log: s(),
        log_position: f(),
        ended_before: s(),
        stopped: s(),
        see_log: f(),
        key_rerun: f(),
        key_rerun_all: s(),
        key_move: s(),
        key_move_short: s(),
        key_log: s(),
        key_close: s(),
        key_next: s(),
        key_next_short: s(),
        key_suite: s(),
        key_platform: s(),
        key_state: s(),
        key_filters_short: s(),
        key_run_log: s(),
        key_run_log_short: s(),
        key_clear: s(),
        key_follow: s(),
        key_quit: s(),
        confirm_quit: s(),
    }
}

/// The screen with the run's own data (names, messages, logs, sizes) cut out
/// holds no word.
fn assert_no_english(screen: &[String]) {
    let mut text = screen.join("\n");
    let data = [
        BASKET,
        "the menu did not open (tests/robot.rs:60)",
        "cargo test --no-run failed",
        "Shop",
        "web",
        "ios",
        "phone",
        "tablet",
        "desktop",
        "iPhone 17",
        "iOS needs Xcode, which this machine doesn't have",
    ];
    for piece in data.iter().copied().chain(TESTS).chain(LOG.lines()) {
        text = text.replace(piece, "");
    }
    text = text.replace("error[E0425]: cannot find value `basket`", "").replace("--> tests/robot.rs:12:5", "");
    let word = text.split(|c: char| !c.is_ascii_alphabetic()).find(|w| w.len() > 1);
    assert_eq!(word, None, "{}", screen.join("\n"));
}

#[test]
fn every_word_drawn_comes_from_the_labels() {
    let mut h = Harness::with(100, 30, marked, true);
    building(&mut h, shop_columns());
    assert_no_english(&h.frame(102_000));

    let mut h = Harness::with(100, 30, marked, true);
    running(&mut h);
    assert_no_english(&h.frame(NOW));
    h.press("q");
    assert_no_english(&h.frame(NOW));

    let mut h = Harness::with(100, 30, marked, true);
    finish_all(&mut h);
    h.press("n");
    h.key(KeyCode::Enter);
    assert_no_english(&h.frame(200_000));
    h.press("lt");
    assert_no_english(&h.frame(201_000));
    h.press("t");
    assert_no_english(&h.frame(202_000));

    let mut h = Harness::with(100, 30, marked, true);
    build_failed(&mut h);
    assert_no_english(&h.frame(5_000));

    let mut h = Harness::with(36, 10, marked, true);
    running(&mut h);
    assert_no_english(&h.frame(NOW));
}

// ------------------------------------------------------------------ large runs

#[test]
fn a_large_run_builds_only_the_rows_on_screen() {
    let mut h = Harness::new(100, 30);
    planned(&mut h, 6, 300);
    let first = h.frame(102_000);
    let shown = h.rows_shown();
    assert!(shown > 0 && shown < 30, "{shown}");
    assert_eq!(h.frame(102_000), first, "an idle frame changes nothing");
    for code in [KeyCode::End, KeyCode::PageUp, KeyCode::Up, KeyCode::PageDown, KeyCode::Home] {
        h.key(code);
        let text = h.text(102_000);
        let row = text.lines().find(|l| l.contains('[')).expect("the cursor is in view");
        assert!(row.contains("test_number_"), "{row}");
        assert_eq!(h.rows_shown(), shown);
    }
}

// -------------------------------------------------------------------- the model

fn apply(model: &mut Model, at_ms: u64, event: TestEvent) {
    let labels = Labels::default();
    model.apply(&Envelope { v: SCHEMA_VERSION, seq: 0, at_ms, event: DevEvent::Test { event } }, &labels);
}

#[test]
fn the_model_counts_a_run_after_each_event() {
    let mut columns = shop_columns();
    columns.truncate(2);
    columns.push(shop_columns().remove(3));
    let mut m = Model::default();
    apply(&mut m, 0, run_started(1, columns.clone()));
    assert_eq!(m.progress(), (0, 0));

    let two = vec![case("signs_in"), case("adds_an_item")];
    apply(&mut m, 1, TestEvent::ColumnPlanned { column: 0, cases: two.clone() });
    assert_eq!(m.progress(), (0, 2));
    apply(&mut m, 2, TestEvent::ColumnPlanned { column: 1, cases: two.clone() });
    assert_eq!(m.progress(), (0, 4));
    // The skipped column has a skipped box for every test, outside the total.
    assert_eq!(m.counts()[&BoxState::Skipped], 2);

    // Replanned: the app reported another platform.
    let mut replanned = two.clone();
    replanned[1].skip = Some(CaseSkip::NotApplicable { reason: "needs touch".into() });
    apply(&mut m, 3, TestEvent::ColumnPlanned { column: 0, cases: replanned });
    assert_eq!(m.progress(), (0, 3));
    assert_eq!(m.counts()[&BoxState::NotApplicable], 1);

    apply(&mut m, 4, start(0, "signs_in", "web 0"));
    assert_eq!(m.counts()[&BoxState::Running], 1);
    // Found not to apply once it ran: it stays in the total.
    let na = CaseOutcome::NotApplicable { reason: "needs a camera".into() };
    apply(&mut m, 5, end(0, "signs_in", "web 0", na, 10));
    assert_eq!(m.progress(), (1, 3));

    // Never planned.
    apply(&mut m, 6, start(1, "a_late_test", "web 1"));
    assert_eq!(m.progress(), (1, 4));
    apply(&mut m, 7, end(1, "a_late_test", "web 1", CaseOutcome::Passed, 1));
    assert_eq!(m.progress(), (2, 4));

    // The column errors with tests waiting.
    let outcome = ColumnOutcome::Error { message: "the app never came up".into() };
    apply(&mut m, 8, TestEvent::ColumnFinished { column: 1, outcome });
    assert_eq!(m.progress(), (4, 4));
    assert_eq!(m.counts()[&BoxState::Error], 2);
    assert_eq!(m.column_progress(1), (3, 3, 2));
    assert_eq!(m.cell(1, 0).unwrap().message.as_deref(), Some("the app never came up"));
    apply(&mut m, 9, TestEvent::RunFinished { round: 1, code: 1, ms: 9, error: None });
    assert!(!m.running());

    apply(&mut m, 10, run_started(2, columns[1..2].to_vec()));
    apply(&mut m, 11, TestEvent::ColumnPlanned { column: 1, cases: vec![case("signs_in")] });
    assert!(m.running());
    assert_eq!(m.state(1, 0), Some(BoxState::Waiting));
    assert_eq!(m.cell(1, 0).unwrap().before, Some(BoxState::Error));
    // The rest keep their results.
    assert_eq!(m.state(1, 1), Some(BoxState::Error));
    assert_eq!(m.progress(), (3, 4));
    apply(&mut m, 12, TestEvent::ColumnFinished { column: 1, outcome: ColumnOutcome::Stopped });
    assert_eq!(m.cell(1, 0).unwrap().message.as_deref(), Some("stopped before it finished"));
}

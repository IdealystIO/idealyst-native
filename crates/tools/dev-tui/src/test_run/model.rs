//! A test run folded from its events: the columns, each test's box in each,
//! the workers and the stages. Pure: no clock but the events' own.

use std::collections::{BTreeMap, HashMap};

use dev_events::test_run::{
    CaseOutcome, CaseSkip, ColumnOutcome, PlannedCase, TestColumn, TestEvent, TestStage, WorkerState,
};
use dev_events::{DevEvent, Envelope};

use super::labels::Labels;

/// The one state a box is in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BoxState {
    /// Planned, not started.
    Waiting,
    /// On a worker now.
    Running,
    Passed,
    /// The test ran and failed.
    Failed,
    /// The test never got a result.
    Error,
    /// It can't run here: the column's reason, or the author's.
    Skipped,
    /// It doesn't apply to this column.
    NotApplicable,
}

impl BoxState {
    pub const ALL: [BoxState; 7] = [
        BoxState::Waiting,
        BoxState::Running,
        BoxState::Passed,
        BoxState::Failed,
        BoxState::Error,
        BoxState::Skipped,
        BoxState::NotApplicable,
    ];

    pub fn is_failure(self) -> bool {
        matches!(self, BoxState::Failed | BoxState::Error)
    }

    pub fn is_done(self) -> bool {
        !matches!(self, BoxState::Waiting | BoxState::Running)
    }
}

/// A test: one row of the grid.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Test {
    pub id: String,
    pub name: String,
    pub groups: Vec<String>,
}

/// One test in one column.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cell {
    pub state: BoxState,
    /// The failure's message, or why it is skipped.
    pub message: Option<String>,
    pub worker: Option<String>,
    /// The file its output is written to.
    pub log: Option<String>,
    pub started_ms: u64,
    pub ms: Option<u64>,
    /// Whether it counts in the total: it was planned to run.
    pub counted: bool,
    /// The last state it had in an earlier round.
    pub before: Option<BoxState>,
    /// The round it last changed in.
    pub round: u32,
}

impl Cell {
    fn planned(skip: Option<&CaseSkip>, round: u32) -> Self {
        let (state, message) = match skip {
            None => (BoxState::Waiting, None),
            Some(CaseSkip::Ignored { reason }) => (BoxState::Skipped, Some(reason.clone())),
            Some(CaseSkip::NotApplicable { reason }) => (BoxState::NotApplicable, Some(reason.clone())),
            Some(_) => (BoxState::Skipped, None),
        };
        Self {
            state,
            message,
            worker: None,
            log: None,
            started_ms: 0,
            ms: None,
            counted: skip.is_none(),
            before: None,
            round,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Column {
    pub info: TestColumn,
    pub finished: Option<ColumnOutcome>,
}

impl Column {
    /// Why the whole column can't run, from the plan or its result.
    pub fn skip_reason(&self) -> Option<&str> {
        match (&self.info.skip, &self.finished) {
            (Some(why), _) => Some(why),
            (None, Some(ColumnOutcome::Skipped { reason })) => Some(reason),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Worker {
    pub state: WorkerState,
    pub column: Option<u32>,
    /// The test it is on, and when it started.
    pub test: Option<(usize, u64)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenStage {
    pub stage: TestStage,
    pub on: Option<String>,
    pub since_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finished {
    pub code: i32,
    pub ms: u64,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct Model {
    pub title: String,
    pub runner: String,
    pub round: u32,
    pub log_file: Option<String>,
    pub columns: Vec<Column>,
    pub tests: Vec<Test>,
    ids: HashMap<String, usize>,
    /// Keyed by `(column, test)`.
    cells: HashMap<(u32, usize), Cell>,
    /// By name, so their lines keep their order.
    pub workers: BTreeMap<String, Worker>,
    pub stages: Vec<OpenStage>,
    /// The last stage that failed.
    pub failed_stage: Option<TestStage>,
    /// Where each platform's stage output is.
    pub stage_logs: HashMap<String, String>,
    pub finished: Option<Finished>,
    pub started_ms: u64,
    /// The latest event's time.
    pub now_ms: u64,
}

impl Model {
    pub fn apply(&mut self, envelope: &Envelope, labels: &Labels) {
        self.now_ms = self.now_ms.max(envelope.at_ms);
        let DevEvent::Test { event } = &envelope.event else { return };
        let at = envelope.at_ms;
        match event {
            TestEvent::RunStarted { round, runner, title, columns, log_file, .. } => {
                if *round <= 1 {
                    *self = Model { now_ms: self.now_ms, ..Model::default() };
                    self.columns = columns.iter().map(|c| Column { info: c.clone(), finished: None }).collect();
                } else {
                    for info in columns {
                        if let Some(column) = self.column_mut(info.id) {
                            column.finished = None;
                        }
                    }
                }
                self.round = *round;
                self.runner = runner.clone();
                self.title = title.clone();
                self.log_file = log_file.clone();
                self.finished = None;
                self.failed_stage = None;
                self.stages.clear();
                self.workers.clear();
                self.started_ms = at;
            }
            TestEvent::StageStarted { stage, on, log } => {
                if let (Some(on), Some(log)) = (on, log) {
                    self.stage_logs.insert(on.clone(), log.clone());
                }
                self.stages.push(OpenStage { stage: *stage, on: on.clone(), since_ms: at });
            }
            TestEvent::StageFinished { stage, on, ok, .. } => {
                if let Some(i) = self.stages.iter().position(|s| s.stage == *stage && s.on == *on) {
                    self.stages.remove(i);
                }
                if !ok {
                    self.failed_stage = Some(*stage);
                }
            }
            TestEvent::ColumnPlanned { column, cases } => self.plan(*column, cases),
            TestEvent::WorkerChanged { worker, state, column } => {
                if *state == WorkerState::Stopped {
                    self.workers.remove(worker);
                } else {
                    let entry = self
                        .workers
                        .entry(worker.clone())
                        .or_insert(Worker { state: *state, column: *column, test: None });
                    entry.state = *state;
                    entry.column = column.or(entry.column);
                }
            }
            TestEvent::CaseStarted { column, case, worker, log } => {
                let test = self.test_of(case);
                let round = self.round;
                let cell = self.cell_mut(*column, test);
                cell.state = BoxState::Running;
                cell.message = None;
                cell.worker = Some(worker.clone());
                cell.log = log.clone();
                cell.started_ms = at;
                cell.ms = None;
                cell.counted = true;
                cell.round = round;
                let entry = self
                    .workers
                    .entry(worker.clone())
                    .or_insert(Worker { state: WorkerState::Ready, column: None, test: None });
                entry.column = Some(*column);
                entry.test = Some((test, at));
            }
            TestEvent::CaseFinished { column, case, worker, outcome, ms } => {
                let test = self.test_of(case);
                let round = self.round;
                let (state, message) = match outcome {
                    CaseOutcome::Passed => (BoxState::Passed, None),
                    CaseOutcome::Failed { message } => (BoxState::Failed, message.clone()),
                    CaseOutcome::Error { message } => (BoxState::Error, Some(message.clone())),
                    CaseOutcome::Ignored { reason } => (BoxState::Skipped, Some(reason.clone())),
                    CaseOutcome::NotApplicable { reason } => (BoxState::NotApplicable, Some(reason.clone())),
                    _ => (BoxState::Error, None),
                };
                let cell = self.cell_mut(*column, test);
                // A result nobody started (the app never came up).
                if cell.state == BoxState::Waiting {
                    cell.counted = true;
                }
                cell.state = state;
                cell.message = message;
                cell.worker = Some(worker.clone());
                cell.ms = Some(*ms);
                cell.round = round;
                if let Some(entry) = self.workers.get_mut(worker) {
                    entry.test = None;
                }
            }
            TestEvent::ColumnFinished { column, outcome } => {
                let (state, message) = match outcome {
                    ColumnOutcome::Skipped { reason } => (BoxState::Skipped, reason.clone()),
                    ColumnOutcome::Error { message } => (BoxState::Error, message.clone()),
                    ColumnOutcome::Stopped => (BoxState::Error, labels.stopped.clone()),
                    _ => (BoxState::Error, labels.ended_before.clone()),
                };
                let round = self.round;
                for ((c, _), cell) in &mut self.cells {
                    if c == column && !cell.state.is_done() {
                        cell.state = state;
                        cell.message = Some(message.clone());
                        cell.round = round;
                    }
                }
                if let Some(column) = self.column_mut(*column) {
                    column.finished = Some(outcome.clone());
                }
            }
            TestEvent::RunFinished { code, ms, error, .. } => {
                self.finished = Some(Finished { code: *code, ms: *ms, error: error.clone() });
                self.stages.clear();
                self.workers.clear();
            }
            _ => {}
        }
    }

    /// In the first round a column's plan is all of its boxes; later it
    /// resets only the ones it lists.
    fn plan(&mut self, column: u32, cases: &[PlannedCase]) {
        let round = self.round;
        if round <= 1 {
            self.cells.retain(|(c, _), _| *c != column);
        }
        for case in cases {
            let test = self.test_of(&case.id);
            let row = &mut self.tests[test];
            row.name = case.name.clone();
            row.groups = case.groups.clone();
            let mut cell = Cell::planned(case.skip.as_ref(), round);
            if let Some(old) = self.cells.get(&(column, test)) {
                cell.before = if old.round < round { Some(old.state) } else { old.before };
            }
            self.cells.insert((column, test), cell);
        }
    }

    /// The row of test `id`, added at the end if the run didn't plan it.
    fn test_of(&mut self, id: &str) -> usize {
        if let Some(i) = self.ids.get(id) {
            return *i;
        }
        let i = self.tests.len();
        self.tests.push(Test { id: id.to_string(), name: id.to_string(), groups: Vec::new() });
        self.ids.insert(id.to_string(), i);
        i
    }

    fn cell_mut(&mut self, column: u32, test: usize) -> &mut Cell {
        let round = self.round;
        self.cells.entry((column, test)).or_insert_with(|| Cell::planned(None, round))
    }

    fn column_mut(&mut self, id: u32) -> Option<&mut Column> {
        self.columns.iter_mut().find(|c| c.info.id == id)
    }

    pub fn column(&self, id: u32) -> Option<&Column> {
        self.columns.iter().find(|c| c.info.id == id)
    }

    pub fn cell(&self, column: u32, test: usize) -> Option<&Cell> {
        self.cells.get(&(column, test))
    }

    /// The box's state; `None` where the column has no box for the test. A
    /// column that can't run at all skips every test.
    pub fn state(&self, column: u32, test: usize) -> Option<BoxState> {
        match self.cells.get(&(column, test)) {
            Some(cell) => Some(cell.state),
            None => self.column(column)?.skip_reason().map(|_| BoxState::Skipped),
        }
    }

    /// How many boxes are in each state.
    pub fn counts(&self) -> HashMap<BoxState, usize> {
        let mut out = HashMap::new();
        for column in &self.columns {
            for test in 0..self.tests.len() {
                if let Some(state) = self.state(column.info.id, test) {
                    *out.entry(state).or_insert(0) += 1;
                }
            }
        }
        out
    }

    /// `(done, total)` of the boxes planned to run.
    pub fn progress(&self) -> (usize, usize) {
        let counted = self.cells.values().filter(|c| c.counted);
        counted.fold((0, 0), |(done, total), c| (done + usize::from(c.state.is_done()), total + 1))
    }

    /// `(done, total, failed)` of one column.
    pub fn column_progress(&self, column: u32) -> (usize, usize, usize) {
        self.cells
            .iter()
            .filter(|((c, _), cell)| *c == column && cell.counted)
            .fold((0, 0, 0), |(done, total, failed), (_, cell)| {
                (
                    done + usize::from(cell.state.is_done()),
                    total + 1,
                    failed + usize::from(cell.state.is_failure()),
                )
            })
    }

    /// Whether a round is in progress (building included).
    pub fn running(&self) -> bool {
        self.finished.is_none()
    }
}

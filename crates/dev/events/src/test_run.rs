//! What a test run reports: the vocabulary of [`crate::DevEvent::Test`].
//!
//! A run is a set of **columns** (one run of the suite: a platform, a class or
//! device, a size) and, in each, a set of **cases** (tests). A case is one box
//! in a status view. **Workers** are what run cases, one at a time.
//!
//! The vocabulary says nothing about how the tests are run, so any runner can
//! emit it.

use serde::{Deserialize, Serialize};

/// A step of a test run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "event", rename_all = "snake_case")]
#[non_exhaustive]
pub enum TestEvent {
    /// A round starts. `columns` are the ones it covers. The first round is
    /// the run; each rerun is another.
    RunStarted {
        round: u32,
        runner: String,
        title: String,
        workers: u32,
        columns: Vec<TestColumn>,
        /// The file every event and stray output line of the run goes to.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        log_file: Option<String>,
    },
    /// A step that isn't a test started (compiling, a hook, the app's build).
    StageStarted {
        stage: TestStage,
        /// The platform the stage is for, when it is for one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        on: Option<String>,
        /// The file the stage's output goes to, when it has one of its own.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        log: Option<String>,
    },
    StageFinished {
        stage: TestStage,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        on: Option<String>,
        ok: bool,
        ms: u64,
    },
    /// A column's tests. Sent again if the app reports another platform than
    /// the one the column was planned for.
    ColumnPlanned { column: u32, cases: Vec<PlannedCase> },
    /// A worker changed what it is doing.
    WorkerChanged {
        worker: String,
        state: WorkerState,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        column: Option<u32>,
    },
    CaseStarted {
        column: u32,
        /// The case's [`PlannedCase::id`].
        case: String,
        worker: String,
        /// The file the case's output is being written to.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        log: Option<String>,
    },
    CaseFinished {
        column: u32,
        case: String,
        worker: String,
        #[serde(flatten)]
        outcome: CaseOutcome,
        ms: u64,
    },
    /// A column has its result. Sent once per column and round.
    ColumnFinished {
        column: u32,
        #[serde(flatten)]
        outcome: ColumnOutcome,
    },
    /// A round is over, after its teardown.
    RunFinished {
        round: u32,
        /// The exit code these results give.
        code: i32,
        ms: u64,
        /// Why the round ended before any column ran.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
}

/// One run of the suite.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct TestColumn {
    /// Numbers the plan's columns from 0, the same in every round.
    pub id: u32,
    /// The name a summary gives the column.
    pub label: String,
    pub platform: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub class: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engine: Option<String>,
    /// Why the whole column can't run here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skip: Option<String>,
}

/// One test of a column, before it runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct PlannedCase {
    /// The test's full name. It never changes.
    pub id: String,
    /// What people read.
    pub name: String,
    /// The suites it is in.
    pub groups: Vec<String>,
    /// Why it won't run in this column.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skip: Option<CaseSkip>,
}

/// Why a planned test won't run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum CaseSkip {
    /// Its author ignores it.
    Ignored { reason: String },
    /// It doesn't apply to this column.
    NotApplicable { reason: String },
}

/// How a test ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "outcome", rename_all = "snake_case")]
#[non_exhaustive]
pub enum CaseOutcome {
    Passed,
    /// It ran and failed.
    Failed {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message: Option<String>,
    },
    /// It never got a result.
    Error { message: String },
    Ignored { reason: String },
    NotApplicable { reason: String },
}

/// How a column ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "outcome", rename_all = "snake_case")]
#[non_exhaustive]
pub enum ColumnOutcome {
    Passed,
    Failed,
    Error { message: String },
    Skipped { reason: String },
    /// The run was stopped before the column finished.
    Stopped,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum WorkerState {
    Starting,
    /// Getting ready for a column (another size, another engine).
    Preparing,
    Ready,
    Stopped,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum TestStage {
    BuildTests,
    Before,
    CreateDevice,
    BuildApp,
    StartWorkers,
    After,
}

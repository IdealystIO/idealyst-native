//! Shared test data.

use dev_events::test_run::{
    CaseOutcome, CaseSkip, ColumnOutcome, PlannedCase, TestColumn, TestEvent, TestStage, WorkerState,
};
use dev_events::{CheckReport, 
    BuildCause, BuildOutcome, CrateTiming, Decision, DevEvent, Diagnostic, DirtyReason, HotTier, Mode, PageAck,
    RelayState, RobotApp, ServerDown, ServerKind, SessionServer, SidecarUpdate, StreamRoute,
    SupersededWork, Timing, SERVER_TARGET,
};

/// One of every variant, so a variant added without serde support (or
/// with a tag that collides) fails here.
pub fn every_event() -> Vec<DevEvent> {
    let mut every = dev_events_of_a_session();
    every.extend(test_events().into_iter().map(|event| DevEvent::Test { event }));
    every
}

/// One of every [`TestEvent`], [`CaseOutcome`] and [`ColumnOutcome`], with
/// every optional field both set and left out somewhere.
pub fn test_events() -> Vec<TestEvent> {
    let column = |id: u32, skip: Option<&str>| TestColumn {
        id,
        label: "phone on web (390x844)".into(),
        platform: "web".into(),
        class: skip.is_none().then(|| "phone".into()),
        size: skip.is_none().then(|| "390x844".into()),
        device: None,
        engine: skip.is_none().then(|| "chromium".into()),
        skip: skip.map(Into::into),
    };
    let case = |skip: Option<CaseSkip>| PlannedCase {
        id: "pays::idea_suites_smoke".into(),
        name: "pays".into(),
        groups: vec!["smoke".into()],
        skip,
    };
    let finished = |outcome: CaseOutcome| TestEvent::CaseFinished {
        column: 0,
        case: "pays".into(),
        worker: "web 0".into(),
        outcome,
        ms: 41,
    };
    let column_finished = |outcome: ColumnOutcome| TestEvent::ColumnFinished { column: 0, outcome };
    let mut events = vec![
        TestEvent::RunStarted {
            round: 1,
            runner: "idealyst test".into(),
            title: "shop".into(),
            workers: 2,
            columns: vec![column(0, None), column(1, Some("not installed"))],
            log_file: Some("/t/run.log".into()),
        },
        TestEvent::ColumnPlanned {
            column: 0,
            cases: vec![
                case(None),
                case(Some(CaseSkip::Ignored { reason: "#[ignore]".into() })),
                case(Some(CaseSkip::NotApplicable { reason: "runs on ios".into() })),
            ],
        },
        TestEvent::CaseStarted { column: 0, case: "pays".into(), worker: "web 0".into(), log: Some("/t/p.log".into()) },
        TestEvent::CaseStarted { column: 0, case: "pays".into(), worker: "web 0".into(), log: None },
        finished(CaseOutcome::Passed),
        finished(CaseOutcome::Failed { message: Some("expected 1 row (tests/robot.rs:41)".into()) }),
        finished(CaseOutcome::Failed { message: None }),
        finished(CaseOutcome::Error { message: "the app never came up".into() }),
        finished(CaseOutcome::Ignored { reason: "ignored".into() }),
        finished(CaseOutcome::NotApplicable { reason: "needs touch".into() }),
        column_finished(ColumnOutcome::Passed),
        column_finished(ColumnOutcome::Failed),
        column_finished(ColumnOutcome::Error { message: "the app never came up".into() }),
        column_finished(ColumnOutcome::Skipped { reason: "needs a Mac".into() }),
        column_finished(ColumnOutcome::Stopped),
        TestEvent::RunFinished { round: 1, code: 0, ms: 900, error: None },
        TestEvent::RunFinished { round: 1, code: 1, ms: 9, error: Some("the suite didn't build".into()) },
    ];
    for state in [WorkerState::Starting, WorkerState::Preparing, WorkerState::Ready, WorkerState::Stopped] {
        events.push(TestEvent::WorkerChanged {
            worker: "web 0".into(),
            state,
            column: (state == WorkerState::Preparing).then_some(0),
        });
    }
    for stage in [
        TestStage::BuildTests,
        TestStage::Before,
        TestStage::CreateDevice,
        TestStage::BuildApp,
        TestStage::StartWorkers,
        TestStage::After,
    ] {
        events.push(TestEvent::StageStarted { stage, on: Some("ios".into()), log: Some("/t/dev.log".into()) });
        events.push(TestEvent::StageFinished { stage, on: None, ok: true, ms: 7 });
    }
    events
}

fn dev_events_of_a_session() -> Vec<DevEvent> {
    let web = || "web".to_string();
    vec![
        DevEvent::SessionStarted {
            app: "Lab".into(),
            targets: vec!["web".into(), "ios".into()],
            mode: Mode::RuntimeServer,
            hot_tier: HotTier::Off { reason: "runtime-server mode".into() },
            log_file: Some("/t/dev.log".into()),
            server: None,
        },
        // A full-stack session declares its server's row.
        DevEvent::SessionStarted {
            app: "CrewForge".into(),
            targets: vec!["web".into()],
            mode: Mode::Local,
            hot_tier: HotTier::Armed,
            log_file: None,
            server: Some(SessionServer::named("crewforge-server")),
        },
        DevEvent::ServerReady { target: web(), kind: ServerKind::FullStack, url: "http://127.0.0.1:3100".into() },
        DevEvent::BuildStarted { target: SERVER_TARGET.into(), cause: BuildCause::Initial },
        DevEvent::CargoProgress { target: SERVER_TARGET.into(), compiled: 3, total: Some(9), current: None },
        DevEvent::BuildFinished {
            target: SERVER_TARGET.into(),
            outcome: BuildOutcome::Ready { gen: 1 },
            ms: 41_000,
        },
        DevEvent::ServerReady { target: web(), kind: ServerKind::ReloadStream, url: "http://x".into() },
        DevEvent::StreamRoute {
            target: web(),
            route: StreamRoute::SameOrigin,
            url: "http://127.0.0.1:3100/__idealyst/reload".into(),
        },
        DevEvent::ServerReady { target: "session".into(), kind: ServerKind::Events, url: "http://127.0.0.1:1/__idealyst/events".into() },
        DevEvent::Watching { target: web(), roots: vec!["/a".into()], rewatch: true },
        DevEvent::WatcherReady { target: web() },
        DevEvent::RebuildRequested { request: 1, targets: vec![web()] },
        DevEvent::RebuildTaken { target: web(), request: 1 },
        DevEvent::ChangeDetected {
            target: web(),
            paths: vec!["/a/src/app.rs".into()],
            crates: vec!["a".into()],
            folded: 1,
        },
        DevEvent::Decided { target: web(), decision: Decision::Overlay { sites: 2 } },
        DevEvent::Decided {
            target: web(),
            decision: Decision::HotPatch { crates: vec!["a".into()], files: vec!["src/app.rs".into()] },
        },
        DevEvent::Decided { target: web(), decision: Decision::Rebuild { reason: None } },
        DevEvent::Decided { target: web(), decision: Decision::Unchanged },
        DevEvent::OverlayPushed { target: web(), sites: 2, ms: 3 },
        DevEvent::PatchBuilt {
            target: web(),
            files: vec!["src/app.rs".into()],
            crates: vec![CrateTiming { name: "a".into(), ms: None }],
            redirected: 4,
            steps: vec![Timing { name: "cargo".into(), ms: 300 }],
            skipped: vec![],
            bytes: 1024,
            ms: 310,
        },
        DevEvent::PatchFailed { target: web(), files: vec![], reason: "r".into() },
        DevEvent::PatchStep { target: web(), step: "cargo".into(), ms: 300 },
        DevEvent::Superseded { target: web(), work: SupersededWork::HotPatch, ms: 120 },
        DevEvent::BuildStarted { target: web(), cause: BuildCause::Forced },
        DevEvent::StageStarted { target: web(), stage: "cargo".into() },
        DevEvent::StageFinished { target: web(), stage: "cargo".into(), ms: 1 },
        DevEvent::CargoProgress { target: web(), compiled: 1, total: None, current: Some("a".into()) },
        DevEvent::CheckStarted { target: web(), request: 1, tests: Some("a".into()) },
        DevEvent::CheckFinished {
            target: web(),
            report: CheckReport {
                request: 1,
                ok: false,
                compiled: vec!["a (lib)".into()],
                errors: vec![],
                failure: Some("cargo could not run".into()),
                tests: Some("a".into()),
                ms: 12,
            },
        },
        DevEvent::UnitDirty {
            target: web(),
            package: "a".into(),
            version: "0.1.0".into(),
            unit: "a".into(),
            reason: DirtyReason { kind: "file_changed".into(), detail: "/a/src/app.rs".into() },
        },
        DevEvent::UnitBuilt {
            target: web(),
            package: "a".into(),
            version: "0.1.0".into(),
            kind: "lib".into(),
            ms: Some(812),
        },
        DevEvent::UnitBuilt {
            target: web(),
            package: "b".into(),
            version: "1.2.3".into(),
            kind: "custom-build".into(),
            ms: None,
        },
        DevEvent::Diagnostic {
            target: web(),
            diagnostic: Diagnostic {
                level: "warning".into(),
                message: "unused".into(),
                code: None,
                file: None,
                line: None,
                column: None,
                package: None,
                rendered: "warning: unused".into(),
                ansi: None,
            },
        },
        DevEvent::BuildTimed { target: web(), stages: vec![], total_ms: 0 },
        DevEvent::BuildFinished {
            target: web(),
            outcome: BuildOutcome::Failed { error: "e".into() },
            ms: 9,
        },
        DevEvent::PageAck { target: web(), ack: PageAck::Overlay { applied: None, refused: None } },
        DevEvent::PageAck {
            target: web(),
            ack: PageAck::Failed { what: "hot_patch".into(), error: "x".into() },
        },
        DevEvent::SidecarApplied {
            target: "runtime-server".into(),
            how: SidecarUpdate::Respawn,
            ms: 900,
            reason: Some("rebuild".into()),
        },
        DevEvent::RobotRelay {
            state: RelayState::Listening { ws_url: "ws://127.0.0.1:41233".into(), tcp_port: 41234, pinned: true },
        },
        DevEvent::RobotRelay { state: RelayState::Unavailable { error: "Address already in use".into() } },
        DevEvent::RobotApps {
            apps: vec![
                RobotApp { id: 1, platform: Some("web".into()), label: Some("Chrome 131".into()), active: false },
                RobotApp { id: 2, platform: None, label: None, active: true },
            ],
        },
        DevEvent::RobotApps { apps: vec![] },
        DevEvent::ServerDown {
            target: SERVER_TARGET.into(),
            down: ServerDown::PortInUse { port: 8080, holder: Some("pid 4821 (crewforge-server)".into()) },
            log_file: None,
        },
        DevEvent::ServerDown {
            target: SERVER_TARGET.into(),
            down: ServerDown::Exited {
                status: "exit status: 1".into(),
                cause: Some("Error: Address already in use (os error 48)".into()),
            },
            log_file: Some("/cf/server.log".into()),
        },
        DevEvent::ServerRecompiling { target: SERVER_TARGET.into(), cause: None },
        DevEvent::ServerRecompiling {
            target: SERVER_TARGET.into(),
            cause: Some("/cf/target/idealyst-dev-server is on a filesystem that drops …".into()),
        },
        DevEvent::Warning { source: "s".into(), message: "m".into() },
        DevEvent::Error { source: "s".into(), message: "m".into() },
        DevEvent::Log { source: "dev".into(), line: "l".into() },
        DevEvent::Output { source: "cargo".into(), line: "   Compiling a".into(), target: None },
        DevEvent::Output {
            source: dev_events::SERVER_OUTPUT_SOURCE.into(),
            line: "GET /api/health 200".into(),
            target: Some(SERVER_TARGET.into()),
        },
        DevEvent::SessionStarted {
            app: "CrewForge".into(),
            targets: vec!["web".into()],
            mode: Mode::Local,
            hot_tier: HotTier::Armed,
            log_file: None,
            server: Some(
                SessionServer::named("crewforge-server")
                    .with_log_file("/cf/target/idealyst/crewforge-main/server.log"),
            ),
        },
    ]
}


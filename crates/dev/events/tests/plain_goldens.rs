//! The plain sink's lines, frozen.
//!
//! Each event that replaced an `eprintln!` must render as exactly that
//! line — terminals, CI logs, the MCP dev-runner's log files and the
//! CLI's end-to-end tests read them. The expected strings below are the
//! format strings those `eprintln!`s used, filled in by hand; a change
//! here is a change every one of those consumers sees.

use std::sync::Arc;

use dev_events::{
    plain, BuildCause, BuildOutcome, CrateTiming, Decision, DevEvent, Diagnostic, HotTier, Mode,
    PageAck, PlainLines, Reporter, ServerKind, SupersededWork, Timing, Verbosity,
};

fn web() -> String {
    "web".to_string()
}

fn t(name: &str, ms: u64) -> Timing {
    Timing { name: name.into(), ms }
}

fn line(event: DevEvent) -> Option<String> {
    plain::render(&event)
}

#[test]
fn the_initial_build_lines() {
    assert_eq!(
        line(DevEvent::SessionStarted {
            app: "Hotreload Lab".into(),
            targets: vec!["web".into()],
            mode: Mode::Local,
            hot_tier: HotTier::Armed,
            log_file: None,
            server: None,
        })
        .as_deref(),
        Some("[dev] local mode, targets: web")
    );
    assert_eq!(
        line(DevEvent::BuildStarted { target: web(), cause: BuildCause::Initial }).as_deref(),
        Some("[dev-reload] initial build…")
    );
    assert_eq!(
        line(DevEvent::BuildTimed {
            target: web(),
            stages: vec![
                t("cargo", 41_230),
                t("hotpatch-base-prep", 2_010),
                t("wasm-bindgen", 5_500),
                t("stage+fingerprint", 40),
            ],
            total_ms: 48_780,
        })
        .as_deref(),
        Some(
            "[build-web] timing: total 48.78s — cargo 41.23s | wasm-bindgen 5.50s | \
             hotpatch-base-prep 2.01s | stage+fingerprint 0.04s"
        )
    );
    assert_eq!(
        line(DevEvent::Watching {
            target: web(),
            roots: vec!["/lab/src".into(), "/lab/Cargo.toml".into()],
            rewatch: false,
        })
        .as_deref(),
        Some("[dev-reload] watching /lab/src, /lab/Cargo.toml for changes")
    );
    assert_eq!(
        line(DevEvent::ServerReady {
            target: web(),
            kind: ServerKind::Livereload,
            url: "http://0.0.0.0:8082".into(),
        })
        .as_deref(),
        Some("[dev web] livereload HTTP at http://0.0.0.0:8082")
    );
    // The first build's success had no line of its own.
    assert_eq!(
        line(DevEvent::BuildFinished {
            target: web(),
            outcome: BuildOutcome::Ready { gen: 1 },
            ms: 48_900,
        }),
        None
    );
}

#[test]
fn the_overlay_patch_lines() {
    assert_eq!(
        line(DevEvent::ChangeDetected {
            target: web(),
            paths: vec!["/lab/src/app.rs".into()],
            crates: vec!["hotreload-lab".into()],
            folded: 0,
        }),
        None,
        "change detection had no line of its own"
    );
    assert_eq!(
        line(DevEvent::Decided { target: web(), decision: Decision::Overlay { sites: 1 } }),
        None
    );
    assert_eq!(
        line(DevEvent::OverlayPushed { target: web(), sites: 1, ms: 12 }).as_deref(),
        Some("[dev] patched 1 site(s) in 12 ms, no rebuild")
    );
    assert_eq!(
        line(DevEvent::PageAck {
            target: web(),
            ack: PageAck::Overlay { applied: Some(1), refused: Some(0) },
        }),
        None,
        "the page's ack is new, and must not add a line to a plain terminal"
    );
    // Regression (#564): a hot patch that threw on the page was reported
    // only in the session log, so the terminal showed a patch applied
    // over a blank page.
    assert_eq!(
        line(DevEvent::PageAck {
            target: web(),
            ack: PageAck::Failed { what: "hot_patch".into(), error: "called a trap".into() },
        })
        .as_deref(),
        Some("[web page] hot_patch failed: called a trap")
    );
    assert_eq!(
        line(DevEvent::Decided { target: web(), decision: Decision::Unchanged }).as_deref(),
        Some("[dev] no UI or code change in this save, no rebuild")
    );
}

#[test]
fn the_hot_patch_lines() {
    let steps = vec![t("cargo", 402), t("link", 31), t("table", 9), t("strip", 4)];
    // One crate: no per-crate list.
    assert_eq!(
        line(DevEvent::PatchBuilt {
            target: web(),
            files: vec!["src/app.rs".into()],
            crates: vec![CrateTiming { name: "hotreload_lab".into(), ms: Some(402) }],
            redirected: 3,
            steps: steps.clone(),
            skipped: vec![],
            bytes: 18_433,
            ms: 446,
        })
        .as_deref(),
        Some(
            "[hotpatch] src/app.rs · 3 function(s) redirected · \
             cargo 402ms · link 31ms · table 9ms · strip 4ms (total 446ms)"
        )
    );
    // Several crates replaying concurrently name the slowest, and
    // crates the base never compiled are listed.
    assert_eq!(
        line(DevEvent::PatchBuilt {
            target: web(),
            files: vec!["lab-shared/src/lib.rs".into(), "src/app.rs".into()],
            crates: vec![
                CrateTiming { name: "lab_shared".into(), ms: Some(380) },
                CrateTiming { name: "hotreload_lab".into(), ms: None },
            ],
            redirected: 5,
            steps,
            skipped: vec!["lab_server".into()],
            bytes: 30_000,
            ms: 446,
        })
        .as_deref(),
        Some(
            "[hotpatch] lab-shared/src/lib.rs, src/app.rs · 5 function(s) redirected · \
             cargo 402ms · link 31ms · table 9ms · strip 4ms (total 446ms) \
             (not in the wasm build: lab_server) [lab_shared 380ms, hotreload_lab reused]"
        )
    );
    assert_eq!(
        line(DevEvent::PatchFailed {
            target: web(),
            files: vec!["src/app.rs".into()],
            reason: "no capture".into(),
        })
        .as_deref(),
        Some("[hotpatch] src/app.rs changed inside function bodies, but no patch: no capture; rebuilding")
    );
}

/// New with supersession (no legacy `eprintln!` behind it): a save that
/// overtakes work in flight says so, so a terminal reading two
/// `change detected` lines in a row knows why the first never finished.
#[test]
fn the_superseded_lines() {
    assert_eq!(
        line(DevEvent::Superseded { target: web(), work: SupersededWork::HotPatch, ms: 180 }).as_deref(),
        Some("[dev-reload] hot patch superseded by a newer save after 180 ms, restarting")
    );
    assert_eq!(
        line(DevEvent::Superseded { target: web(), work: SupersededWork::Rebuild, ms: 4100 }).as_deref(),
        Some("[dev-reload] rebuild superseded by a newer save after 4100 ms, restarting")
    );
    assert_eq!(
        line(DevEvent::Superseded { target: "server".into(), work: SupersededWork::Rebuild, ms: 9 })
            .as_deref(),
        Some("[dev-reload server] rebuild superseded by a newer save after 9 ms, restarting")
    );
}

#[test]
fn the_rebuild_lines() {
    assert_eq!(
        line(DevEvent::Decided {
            target: web(),
            decision: Decision::Rebuild {
                reason: Some("src/app.rs changed outside its function bodies".into()),
            },
        })
        .as_deref(),
        Some("[dev] rebuilding: src/app.rs changed outside its function bodies")
    );
    assert_eq!(
        line(DevEvent::Decided { target: web(), decision: Decision::Rebuild { reason: None } }),
        None
    );
    assert_eq!(
        line(DevEvent::BuildStarted { target: web(), cause: BuildCause::Save { folded: 0 } })
            .as_deref(),
        Some("[dev-reload] change detected, rebuilding…")
    );
    assert_eq!(
        line(DevEvent::BuildStarted { target: web(), cause: BuildCause::Save { folded: 2 } })
            .as_deref(),
        Some("[dev-reload] change detected (+2 more), rebuilding…")
    );
    assert_eq!(
        line(DevEvent::BuildFinished {
            target: web(),
            outcome: BuildOutcome::Reloaded { gen: 4 },
            ms: 9_000,
        })
        .as_deref(),
        Some("[dev-reload] rebuilt — gen=4")
    );
    assert_eq!(
        line(DevEvent::BuildFinished { target: web(), outcome: BuildOutcome::Unchanged, ms: 300 })
            .as_deref(),
        Some("[dev-reload] wasm unchanged — packaging skipped, nothing to reload")
    );
    assert_eq!(
        line(DevEvent::BuildFinished {
            target: web(),
            outcome: BuildOutcome::PremintRefreshed { gen: 5 },
            ms: 300,
        })
        .as_deref(),
        Some("[dev-reload] wasm unchanged, premint refreshed — gen=5")
    );
    assert_eq!(
        line(DevEvent::Watching {
            target: web(),
            roots: vec!["/lab/src".into()],
            rewatch: true,
        })
        .as_deref(),
        Some("[dev-reload] dependencies changed — now watching /lab/src")
    );
    // A one-shot build (runtime-server mode's thin client) never had a
    // line; its caller announces it.
    assert_eq!(line(DevEvent::BuildStarted { target: web(), cause: BuildCause::OneShot }), None);
    // A labelled watcher (the full-stack server's) keeps its own lines.
    let server = "server".to_string();
    assert_eq!(
        line(DevEvent::BuildStarted { target: server.clone(), cause: BuildCause::Save { folded: 1 } })
            .as_deref(),
        Some("[dev-reload server] change detected (+1 more)")
    );
    assert_eq!(
        line(DevEvent::BuildFinished {
            target: server.clone(),
            outcome: BuildOutcome::Reloaded { gen: 2 },
            ms: 1,
        })
        .as_deref(),
        Some("[dev-reload server] regen complete — gen=2")
    );
    assert_eq!(
        line(DevEvent::BuildFinished { target: server.clone(), outcome: BuildOutcome::Unchanged, ms: 1 })
            .as_deref(),
        Some("[dev-reload server] rebuilt, artifact unchanged — nothing to do")
    );
    assert_eq!(
        line(DevEvent::Watching { target: server, roots: vec!["/s".into()], rewatch: false })
            .as_deref(),
        Some("[dev-reload server] watching /s")
    );
}

/// The full-stack server's build is typed now (`target: "server"`). Its
/// watcher's lines are the ones above, unchanged; these are the lines its
/// first build gained, and the session line is the same whether or not a
/// server is declared.
#[test]
fn the_full_stack_server_lines() {
    let server = || dev_events::SERVER_TARGET.to_string();
    assert_eq!(
        line(DevEvent::SessionStarted {
            app: "CrewForge".into(),
            targets: vec!["web".into()],
            mode: Mode::Local,
            hot_tier: HotTier::Armed,
            log_file: None,
            server: Some(dev_events::SessionServer::named("crewforge-server")),
        })
        .as_deref(),
        Some("[dev] local mode, targets: web")
    );
    assert_eq!(
        line(DevEvent::BuildStarted { target: server(), cause: BuildCause::Initial }).as_deref(),
        Some("[dev-reload server] initial build…")
    );
    assert_eq!(
        line(DevEvent::BuildFinished {
            target: server(),
            outcome: BuildOutcome::Ready { gen: 1 },
            ms: 41_230,
        })
        .as_deref(),
        Some("[dev-reload server] initial build done in 41.23s")
    );
    assert_eq!(
        line(DevEvent::BuildFinished {
            target: server(),
            outcome: BuildOutcome::Failed { error: "server build failed".into() },
            ms: 900,
        })
        .as_deref(),
        Some("[dev-reload server] regen failed: server build failed")
    );
    // Its progress, a save it saw and the address it serves on have no
    // line: cargo's own `Compiling` lines, the watcher's `change detected`
    // and the CLI's `server running (pid …)` line already say so.
    assert_eq!(
        line(DevEvent::CargoProgress { target: server(), compiled: 3, total: Some(9), current: None }),
        None
    );
    assert_eq!(
        line(DevEvent::ChangeDetected {
            target: server(),
            paths: vec!["/cf/crates/api-server/src/lib.rs".into()],
            crates: vec![],
            folded: 0,
        }),
        None
    );
    assert_eq!(
        line(DevEvent::ServerReady {
            target: web(),
            kind: ServerKind::FullStack,
            url: "http://127.0.0.1:3100".into(),
        }),
        None
    );
    // How the page reaches the dev stream.
    assert_eq!(
        line(DevEvent::StreamRoute {
            target: web(),
            route: dev_events::StreamRoute::SameOrigin,
            url: "http://127.0.0.1:3100/__idealyst/reload".into(),
        })
        .as_deref(),
        Some("[dev web] page dev stream: same-origin through the app server (http://127.0.0.1:3100/__idealyst/reload)")
    );
    assert_eq!(
        line(DevEvent::StreamRoute {
            target: web(),
            route: dev_events::StreamRoute::Port,
            url: "http://127.0.0.1:4777/__idealyst/reload".into(),
        })
        .as_deref(),
        Some("[dev web] page dev stream: http://127.0.0.1:4777/__idealyst/reload (the app server does not proxy /__idealyst/*)")
    );
    // Other targets' first builds keep having no line.
    assert_eq!(
        line(DevEvent::BuildFinished { target: web(), outcome: BuildOutcome::Ready { gen: 1 }, ms: 9 }),
        None
    );
    assert_eq!(
        line(DevEvent::BuildStarted { target: "runtime-server".into(), cause: BuildCause::Initial }),
        None
    );
}

#[test]
fn the_error_lines() {
    assert_eq!(
        line(DevEvent::BuildFinished {
            target: web(),
            outcome: BuildOutcome::Failed { error: "cargo exited with exit status: 101".into() },
            ms: 3_000,
        })
        .as_deref(),
        Some("[dev-reload] rebuild failed: cargo exited with exit status: 101")
    );
    let rendered = "error[E0308]: mismatched types\n --> src/app.rs:3:18\n";
    let diagnostic = Diagnostic {
        level: "error".into(),
        message: "mismatched types".into(),
        code: Some("E0308".into()),
        file: Some("src/app.rs".into()),
        line: Some(3),
        column: Some(18),
        package: None,
        rendered: rendered.into(),
        ansi: Some(format!("\x1b[1m\x1b[91m{rendered}\x1b[0m")),
    };
    // What cargo printed itself: the coloured rendering, when colour was on.
    assert_eq!(
        line(DevEvent::Diagnostic { target: web(), diagnostic: diagnostic.clone() }).as_deref(),
        Some("\x1b[1m\x1b[91merror[E0308]: mismatched types\n --> src/app.rs:3:18\n\x1b[0m")
    );
    assert_eq!(
        line(DevEvent::Diagnostic {
            target: web(),
            diagnostic: Diagnostic { ansi: None, ..diagnostic },
        })
        .as_deref(),
        Some("error[E0308]: mismatched types\n --> src/app.rs:3:18")
    );
    assert_eq!(
        line(DevEvent::Error {
            source: "dev-reload".into(),
            message: "could not start file watcher: too many open files".into(),
        })
        .as_deref(),
        Some("[dev-reload] could not start file watcher: too many open files")
    );
    assert_eq!(
        line(DevEvent::Output {
            source: "cargo".into(),
            line: "error: could not compile `app` due to 1 previous error".into(),
            target: Some("server".into()),
        })
        .as_deref(),
        Some("error: could not compile `app` due to 1 previous error"),
        "subprocess output is passed through verbatim"
    );
}

/// The relay's line was a `dlog!` before it was an event: same words, so
/// a script waiting for `robot relay ws://` still finds it. Who is
/// connected is new.
#[test]
fn the_robot_relay_lines() {
    use dev_events::{RelayState, RobotApp};
    assert_eq!(
        line(DevEvent::RobotRelay {
            state: RelayState::Listening { ws_url: "ws://127.0.0.1:5555".into(), tcp_port: 5556, pinned: false },
        })
        .as_deref(),
        Some("[dev] robot relay ws://127.0.0.1:5555 (tcp bridge :5556) — apps dial it; MCP discovers via ~/.idealyst/apps (--no-robot to disable)")
    );
    assert_eq!(
        line(DevEvent::RobotRelay { state: RelayState::Unavailable { error: "Address already in use (os error 48)".into() } })
            .as_deref(),
        Some("[dev] robot relay unavailable (Address already in use (os error 48)); native apps self-host instead")
    );
    let app = |id, platform: &str, label: Option<&str>, active| RobotApp {
        id,
        platform: Some(platform.into()),
        label: label.map(Into::into),
        active,
    };
    assert_eq!(
        line(DevEvent::RobotApps { apps: vec![app(1, "web", Some("Chrome 131"), true)] }).as_deref(),
        Some("[dev] robot apps: web · Chrome 131"),
        "one app is the active one; saying so is noise"
    );
    assert_eq!(
        line(DevEvent::RobotApps {
            apps: vec![app(1, "web", Some("Chrome 131"), false), app(2, "macos", None, true)],
        })
        .as_deref(),
        Some("[dev] robot apps: web · Chrome 131, macos (active)")
    );
    assert_eq!(
        line(DevEvent::RobotApps { apps: vec![] }).as_deref(),
        Some("[dev] robot apps: none connected")
    );
    assert_eq!(
        line(DevEvent::RobotApps {
            apps: vec![RobotApp { id: 3, platform: None, label: None, active: true }],
        })
        .as_deref(),
        Some("[dev] robot apps: connecting…"),
        "listed from its connect, before its hello"
    );
}

/// A server that stopped says why on its own line — the cause from its
/// output, not just where that output went.
#[test]
fn the_server_down_lines() {
    use dev_events::ServerDown;
    let down = |down, log_file: Option<&str>| DevEvent::ServerDown {
        target: dev_events::SERVER_TARGET.into(),
        down,
        log_file: log_file.map(Into::into),
    };
    assert_eq!(
        line(down(
            ServerDown::PortInUse { port: 8080, holder: Some("pid 4821 (crewforge-server)".into()) },
            Some("/cf/server.log"),
        ))
        .as_deref(),
        Some("[server] not started: port 8080 is already in use by pid 4821 (crewforge-server)")
    );
    assert_eq!(
        line(down(
            ServerDown::Exited {
                status: "exit status: 1".into(),
                cause: Some("Error: Address already in use (os error 48)".into()),
            },
            Some("/cf/server.log"),
        ))
        .as_deref(),
        Some("[server] exited with exit status: 1: Error: Address already in use (os error 48) (its output is in /cf/server.log)")
    );
    assert_eq!(
        line(down(ServerDown::Exited { status: "signal: 9".into(), cause: None }, None)).as_deref(),
        Some("[server] exited with signal: 9")
    );
}

/// `cargo run` compiling after the server's own build: the line says the
/// start waits on it, and why when the loop knows.
#[test]
fn the_server_recompiling_lines() {
    let recompiling = |cause: Option<&str>| DevEvent::ServerRecompiling {
        target: dev_events::SERVER_TARGET.into(),
        cause: cause.map(Into::into),
    };
    assert_eq!(
        line(recompiling(None)).as_deref(),
        Some("[server] `cargo run` is compiling the server its build just produced; it starts when that finishes")
    );
    assert_eq!(
        line(recompiling(Some("the target dir rounds file times"))).as_deref(),
        Some(
            "[server] `cargo run` is compiling the server its build just produced; it starts when \
             that finishes: the target dir rounds file times"
        )
    );
}

/// The full-stack server PROCESS's own output (request logs, tracing,
/// panics, `cargo run`'s lines) is captured, and a plain terminal still
/// sees every line — tagged, so a CI log or the MCP dev-runner can tell it
/// from the dev loop's.
#[test]
fn the_server_process_lines_are_tagged() {
    let out = |line: &str| DevEvent::Output {
        source: dev_events::SERVER_OUTPUT_SOURCE.into(),
        line: line.into(),
        target: Some(dev_events::SERVER_TARGET.into()),
    };
    assert_eq!(
        line(out("crewforge-server listening on http://127.0.0.1:3100")).as_deref(),
        Some("[server] crewforge-server listening on http://127.0.0.1:3100")
    );
    assert_eq!(
        line(out("thread 'tokio-runtime-worker' panicked at src/routes.rs:12:5:")).as_deref(),
        Some("[server] thread 'tokio-runtime-worker' panicked at src/routes.rs:12:5:")
    );
    // Already tagged: not twice.
    assert_eq!(line(out("[server] GET / 200")).as_deref(), Some("[server] GET / 200"));
    // An empty line stays a (tagged) line: a server's blank separators
    // are part of its output.
    assert_eq!(line(out("")).as_deref(), Some("[server] "));
}

#[test]
fn the_plain_sink_writes_exactly_the_legacy_lines_and_nothing_else() {
    let sink = Arc::new(PlainLines::new(Vec::<u8>::new(), Verbosity::Legacy));
    let r = Reporter::new();
    r.add_sink(sink.clone());
    r.emit(DevEvent::ChangeDetected {
        target: web(),
        paths: vec!["/lab/src/app.rs".into()],
        crates: vec![],
        folded: 0,
    });
    r.emit(DevEvent::StageStarted { target: web(), stage: "cargo".into() });
    r.emit(DevEvent::CargoProgress { target: web(), compiled: 3, total: Some(9), current: None });
    r.log("dev web", "robot relay URL injected (ws://127.0.0.1:5555)");
    r.emit(DevEvent::PageAck { target: web(), ack: PageAck::Connected { gen: 1 } });
    drop(r);
    let sink = Arc::try_unwrap(sink).ok().expect("the reporter was the only other holder");
    assert_eq!(
        String::from_utf8(sink.into_inner()).unwrap(),
        "[dev web] robot relay URL injected (ws://127.0.0.1:5555)\n"
    );
}

#[test]
fn the_session_log_keeps_the_facts_a_terminal_never_showed() {
    let sink = Arc::new(PlainLines::new(Vec::<u8>::new(), Verbosity::Verbose));
    let r = Reporter::new();
    r.add_sink(sink.clone());
    r.emit(DevEvent::PageAck {
        target: web(),
        ack: PageAck::HotPatch { redirected: Some(3), carried: Some(12) },
    });
    r.emit(DevEvent::StageFinished { target: web(), stage: "wasm-bindgen".into(), ms: 5_500 });
    drop(r);
    let sink = Arc::try_unwrap(sink).ok().unwrap();
    let text = String::from_utf8(sink.into_inner()).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 2, "{text}");
    assert!(
        lines[0].ends_with(
            "[web page] hot patch applied: 3 function(s) redirected, 12 signal value(s) carried"
        ),
        "{text}"
    );
    assert!(lines[1].ends_with("[web] wasm-bindgen 5500 ms"), "{text}");
    assert!(lines[0].trim_start().starts_with("0."), "a session-time prefix: {text}");
}

#[test]
fn the_runtime_server_host_lines() {
    use dev_events::SidecarUpdate;
    let rs = || "runtime-server".to_string();
    assert_eq!(
        line(DevEvent::SidecarApplied { target: rs(), how: SidecarUpdate::HotPatch, ms: 412, reason: None })
            .as_deref(),
        Some("[runtime-server-host] hot-patch applied in 412ms")
    );
    assert_eq!(
        line(DevEvent::SidecarApplied {
            target: rs(),
            how: SidecarUpdate::Respawn,
            ms: 5210,
            reason: Some("force_respawn".into()),
        })
        .as_deref(),
        Some("[runtime-server-host] respawn applied in 5210ms (force_respawn)")
    );
    // The sidecar applying an overlay patch keeps its own legacy line
    // (a `Log`); the typed ack beside it adds nothing to a terminal.
    assert_eq!(
        line(DevEvent::PageAck {
            target: rs(),
            ack: PageAck::Overlay { applied: Some(2), refused: Some(0) },
        }),
        None
    );
}

/// A check says it applies nothing, and a failed one shows the compiler's
/// error, with its location, where a person is reading.
#[test]
fn the_check_lines() {
    assert_eq!(
        line(DevEvent::CheckStarted { target: web(), request: 1, tests: None }).as_deref(),
        Some("[check web] building what is on disk; nothing is applied")
    );
    assert_eq!(
        line(DevEvent::CheckStarted { target: "server".into(), request: 1, tests: Some("shared".into()) }).as_deref(),
        Some("[check server] compiling the test harness of shared; nothing is applied")
    );
    let report = |ok, compiled: Vec<String>, errors| dev_events::CheckReport {
        request: 1,
        ok,
        compiled,
        errors,
        failure: None,
        tests: None,
        ms: 40,
    };
    assert_eq!(
        line(DevEvent::CheckFinished { target: web(), report: report(true, vec![], vec![]) }).as_deref(),
        Some("[check web] passed in 40 ms, 0 unit(s) compiled")
    );
    let error = Diagnostic {
        level: "error".into(),
        message: "mismatched types".into(),
        code: None,
        file: Some("src/lib.rs".into()),
        line: Some(3),
        column: Some(1),
        package: None,
        rendered: "error: mismatched types\n --> src/lib.rs:3:1\n".into(),
        ansi: None,
    };
    assert_eq!(
        line(DevEvent::CheckFinished {
            target: web(),
            report: report(false, vec!["shared (lib)".into()], vec![error]),
        })
        .as_deref(),
        Some("[check web] FAILED in 40 ms, 1 unit(s) compiled: shared (lib)\nerror: mismatched types\n --> src/lib.rs:3:1")
    );
}

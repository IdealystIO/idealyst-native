//! Events as the text lines `idealyst dev` printed before events existed.
//!
//! [`render`] is a compatibility contract, not a presentation choice:
//! scripts, CI logs, the MCP dev-runner's log files and the CLI's own
//! end-to-end tests match these lines, so an event that replaced an
//! `eprintln!` renders as exactly that `eprintln!`'s text. An event that
//! never had a line (a page ack, a stage boundary, cargo progress)
//! renders as nothing here, so a plain terminal session looks the same as
//! it did — those facts appear in [`render_verbose`] (the session log
//! file) and in the other sinks.
//!
//! The goldens in `tests/plain_goldens.rs` hold the lines to their old
//! text.

use crate::test_run::{CaseOutcome, ColumnOutcome, TestEvent, TestStage};
use crate::{
    BuildCause, BuildOutcome, CrateTiming, Decision, DevEvent, Envelope, PageAck, RelayState,
    RobotApp, ServerDown, ServerKind, SidecarUpdate, StreamRoute, Timing, SERVER_OUTPUT_SOURCE,
    SERVER_TARGET,
};

/// The target whose lines carry the watcher's bare `[dev-reload]` prefix.
/// Every other watcher labels itself (`[dev-reload server]`).
const WEB: &str = "web";

/// The legacy line for `event`, or `None` when it never had one.
pub fn render(event: &DevEvent) -> Option<String> {
    Some(match event {
        DevEvent::SessionStarted { targets, mode, .. } => {
            format!("[dev] {} mode, targets: {}", mode.as_str(), targets.join(", "))
        }
        DevEvent::ServerReady { target, kind, url } => match kind {
            ServerKind::Livereload => format!("[dev {target}] livereload HTTP at {url}"),
            ServerKind::RuntimeServerBridged => {
                format!("[dev {target}] runtime-server-bridged HTTP at {url}")
            }
            ServerKind::ReloadStream => format!("[dev-http] reload/overlay stream on {url}"),
            // Announced by its own line, which carries the pid.
            ServerKind::FullStack => return None,
            // New with the event stream: a plain terminal stays as it was.
            // The URL is in the session log and `.idealyst/events.url`.
            ServerKind::Events => return None,
        },
        // New: which way a full-stack page reaches the stream decides
        // whether it gets livereload at all in a container.
        DevEvent::StreamRoute { target, route, url } => match route {
            StreamRoute::SameOrigin => {
                format!("[dev {target}] page dev stream: same-origin through the app server ({url})")
            }
            StreamRoute::Port => format!(
                "[dev {target}] page dev stream: {url} (the app server does not proxy /__idealyst/*)"
            ),
        },
        DevEvent::Watching { target, roots, rewatch } => {
            let list = roots.join(", ");
            match (target.as_str(), rewatch) {
                (WEB, false) => format!("[dev-reload] watching {list} for changes"),
                (WEB, true) => format!("[dev-reload] dependencies changed — now watching {list}"),
                (label, _) => format!("[dev-reload {label}] watching {list}"),
            }
        }
        DevEvent::ChangeDetected { .. }
        | DevEvent::WatcherReady { .. }
        | DevEvent::RebuildRequested { .. }
        | DevEvent::RebuildTaken { .. } => return None,
        DevEvent::CheckStarted { target, tests, .. } => match tests {
            Some(krate) => format!("[check {target}] compiling the test harness of {krate}; nothing is applied"),
            None => format!("[check {target}] building what is on disk; nothing is applied"),
        },
        DevEvent::CheckFinished { target, report } => crate::check::summary(target, report),
        DevEvent::Decided { decision, .. } => match decision {
            Decision::Unchanged => "[dev] no UI or code change in this save, no rebuild".into(),
            Decision::Rebuild { reason: Some(why) } => format!("[dev] rebuilding: {why}"),
            Decision::Rebuild { reason: None }
            | Decision::Overlay { .. }
            | Decision::HotPatch { .. } => return None,
        },
        DevEvent::OverlayPushed { sites, ms, .. } => {
            format!("[dev] patched {sites} site(s) in {ms} ms, no rebuild")
        }
        DevEvent::PatchBuilt { files, redirected, steps, crates, skipped, .. } => format!(
            "[hotpatch] {} · {redirected} function(s) redirected · {}",
            files.join(", "),
            patch_timing_line(steps, crates, skipped),
        ),
        DevEvent::PatchFailed { files, reason, .. } => format!(
            "[hotpatch] {} changed inside function bodies, but no patch: {reason}; rebuilding",
            files.join(", "),
        ),
        // New with supersession; before it the save queued behind the work
        // in flight and both results were applied.
        DevEvent::Superseded { target, work, ms } => {
            let prefix = if target == WEB { "[dev-reload]".to_string() } else { format!("[dev-reload {target}]") };
            format!("{prefix} {} superseded by a newer save after {ms} ms, restarting", work.as_str())
        }
        DevEvent::BuildStarted { target, cause } => match (target.as_str(), cause) {
            (WEB, BuildCause::Initial) => "[dev-reload] initial build…".into(),
            (WEB, BuildCause::Save { folded: 0 }) => {
                "[dev-reload] change detected, rebuilding…".into()
            }
            (WEB, BuildCause::Save { folded }) => {
                format!("[dev-reload] change detected (+{folded} more), rebuilding…")
            }
            (WEB, BuildCause::Forced) => "[dev-reload] rebuild requested, rebuilding…".into(),
            (label, BuildCause::Save { folded: 0 }) => {
                format!("[dev-reload {label}] change detected")
            }
            (label, BuildCause::Save { folded }) => {
                format!("[dev-reload {label}] change detected (+{folded} more)")
            }
            (label, BuildCause::Forced) => format!("[dev-reload {label}] rebuild requested"),
            // Without this line the server's first build shows only
            // `cargo run`'s own output, and a plain terminal cannot tell
            // a server is being built at all.
            (SERVER_TARGET, BuildCause::Initial) => "[dev-reload server] initial build…".into(),
            // Never had a line: the caller announces what it builds.
            (_, BuildCause::Initial | BuildCause::OneShot) => return None,
        },
        DevEvent::StageStarted { .. }
        | DevEvent::StageFinished { .. }
        | DevEvent::PatchStep { .. }
        | DevEvent::CargoProgress { .. }
        | DevEvent::UnitBuilt { .. }
        | DevEvent::UnitDirty { .. } => return None,
        DevEvent::Diagnostic { diagnostic, .. } => diagnostic
            .ansi
            .as_deref()
            .unwrap_or(&diagnostic.rendered)
            .trim_end_matches('\n')
            .to_string(),
        DevEvent::BuildTimed { stages, total_ms, .. } => {
            if stages.is_empty() {
                return None;
            }
            format!("[build-web] timing: total {} — {}", secs(*total_ms), stage_list(stages))
        }
        DevEvent::BuildFinished { target, outcome, ms } => match (target.as_str(), outcome) {
            // The web bundle's has its `[build-web] timing` line; the
            // server's build has nothing else that says it finished.
            (SERVER_TARGET, BuildOutcome::Ready { .. }) => {
                format!("[dev-reload server] initial build done in {}", secs(*ms))
            }
            (_, BuildOutcome::Ready { .. }) => return None,
            (WEB, BuildOutcome::Reloaded { gen }) => format!("[dev-reload] rebuilt — gen={gen}"),
            (WEB, BuildOutcome::Unchanged) => {
                "[dev-reload] wasm unchanged — packaging skipped, nothing to reload".into()
            }
            (WEB, BuildOutcome::PremintRefreshed { gen }) => {
                format!("[dev-reload] wasm unchanged, premint refreshed — gen={gen}")
            }
            (WEB, BuildOutcome::Failed { error }) => format!("[dev-reload] rebuild failed: {error}"),
            (label, BuildOutcome::Reloaded { gen } | BuildOutcome::PremintRefreshed { gen }) => {
                format!("[dev-reload {label}] regen complete — gen={gen}")
            }
            (label, BuildOutcome::Unchanged) => {
                format!("[dev-reload {label}] rebuilt, artifact unchanged — nothing to do")
            }
            (label, BuildOutcome::Failed { error }) => {
                format!("[dev-reload {label}] regen failed: {error}")
            }
        },
        // A failure is the one ack a terminal must show: the page cannot
        // run what the session reported as applied (#564 — a hot patch
        // that threw left a blank page and no line saying why).
        DevEvent::PageAck { target, ack: ack @ PageAck::Failed { .. } } => {
            format!("[{target} page] {}", describe_ack(ack))
        }
        DevEvent::PageAck { .. } => return None,
        DevEvent::SidecarApplied { how, ms, reason, .. } => match how {
            SidecarUpdate::HotPatch => format!("[runtime-server-host] hot-patch applied in {ms}ms"),
            SidecarUpdate::Respawn => format!(
                "[runtime-server-host] respawn applied in {ms}ms ({})",
                reason.as_deref().unwrap_or("rebuild")
            ),
        },
        // Was a `dlog!` line; same words.
        DevEvent::RobotRelay { state } => match state {
            RelayState::Listening { ws_url, tcp_port, .. } => format!(
                "[dev] robot relay {ws_url} (tcp bridge :{tcp_port}) — apps dial it; MCP discovers via ~/.idealyst/apps (--no-robot to disable)"
            ),
            RelayState::Unavailable { error } => {
                format!("[dev] robot relay unavailable ({error}); native apps self-host instead")
            }
        },
        // New: who is connected was not printed before.
        DevEvent::RobotApps { apps } => format!("[dev] robot apps: {}", robot_app_list(apps)),
        DevEvent::ServerDown { target, down, log_file } => {
            let tail = match log_file {
                Some(log) => format!(" (its output is in {log})"),
                None => String::new(),
            };
            match down {
                ServerDown::PortInUse { port, holder } => {
                    let by = holder.as_deref().map(|h| format!(" by {h}")).unwrap_or_default();
                    format!("[{target}] not started: port {port} is already in use{by}")
                }
                ServerDown::Exited { status, cause: Some(cause) } => {
                    format!("[{target}] exited with {status}: {cause}{tail}")
                }
                ServerDown::Exited { status, cause: None } => {
                    format!("[{target}] exited with {status}{tail}")
                }
            }
        }
        DevEvent::ServerRecompiling { target, cause } => {
            let head = format!(
                "[{target}] `cargo run` is compiling the server its build just produced; \
                 it starts when that finishes"
            );
            match cause {
                Some(cause) => format!("{head}: {cause}"),
                None => head,
            }
        }
        DevEvent::Warning { source, message }
        | DevEvent::Error { source, message }
        | DevEvent::Log { source, line: message } => format!("[{source}] {message}"),
        // The full-stack server's own output is not the dev loop's: tagged,
        // so a log reader can tell a request line from a build line.
        DevEvent::Output { source, line, .. } if source == SERVER_OUTPUT_SOURCE => {
            if line.starts_with("[server]") {
                line.clone()
            } else {
                format!("[server] {line}")
            }
        }
        DevEvent::Output { line, .. } => line.clone(),
        // The runner prints its own lines; the event beside them says
        // nothing a plain terminal didn't have.
        DevEvent::Test { .. } => return None,
    })
}

/// Every event worth a line in the session log, each prefixed with its
/// session time: the legacy line where there is one, a description of
/// the fact otherwise. Cargo progress is left out — cargo's own
/// `Compiling …` lines, which arrive as [`DevEvent::Output`], already say
/// the same thing once per crate.
pub fn render_verbose(envelope: &Envelope) -> Option<String> {
    let body = match render(&envelope.event) {
        Some(line) => line,
        None => describe(&envelope.event)?,
    };
    Some(format!("{:>9.3}s {body}", envelope.at_ms as f64 / 1000.0))
}

/// The fact behind an event with no legacy line.
fn describe(event: &DevEvent) -> Option<String> {
    Some(match event {
        DevEvent::ServerReady { target, url, .. } => format!("[{target}] serving at {url}"),
        DevEvent::ChangeDetected { target, paths, folded, .. } => {
            let more = if *folded > 0 { format!(" (+{folded} more batches)") } else { String::new() };
            format!("[{target}] changed: {}{more}", paths.join(", "))
        }
        DevEvent::Decided { target, decision } => match decision {
            Decision::Overlay { sites } => format!("[{target}] decided: overlay ({sites} site(s))"),
            Decision::HotPatch { crates, .. } => {
                format!("[{target}] decided: hot patch ({})", crates.join(", "))
            }
            Decision::Rebuild { .. } => format!("[{target}] decided: rebuild"),
            Decision::Unchanged => return None,
        },
        DevEvent::WatcherReady { target } => format!("[{target}] watcher ready for saves"),
        DevEvent::RebuildRequested { request, targets } => {
            format!("[dev] rebuild request {request} sent to {}", targets.join(", "))
        }
        DevEvent::RebuildTaken { target, request } => format!("[{target}] applying rebuild request {request}"),
        DevEvent::StageStarted { .. } => return None,
        DevEvent::StageFinished { target, stage, ms } => format!("[{target}] {stage} {ms} ms"),
        DevEvent::PatchStep { target, step, ms } => format!("[{target}] hot patch {step} {ms} ms"),
        DevEvent::BuildStarted { target, cause: BuildCause::Initial | BuildCause::OneShot } => {
            format!("[{target}] build")
        }
        DevEvent::BuildFinished { target, outcome: BuildOutcome::Ready { gen }, ms } => {
            format!("[{target}] ready (gen {gen}) in {ms} ms")
        }
        DevEvent::PageAck { target, ack } => format!("[{target} page] {}", describe_ack(ack)),
        DevEvent::UnitBuilt { target, package, version, kind, ms } => match ms {
            Some(ms) => format!("[{target}] compiled {package} {version} ({kind}) in {ms} ms"),
            None => format!("[{target}] compiled {package} {version} ({kind})"),
        },
        DevEvent::UnitDirty { target, package, version, unit, reason } => {
            format!("[{target}] dirty {package} {version} ({unit}): {} {}", reason.kind, reason.detail)
        }
        DevEvent::Test { event } => describe_test(event),
        _ => return None,
    })
}

/// A test run's step in words, for the session log.
fn describe_test(event: &TestEvent) -> String {
    let on = |on: &Option<String>| on.as_deref().map(|p| format!(" ({p})")).unwrap_or_default();
    match event {
        TestEvent::RunStarted { round, title, columns, workers, .. } => format!(
            "[test] round {round} of {title}: {} column(s), {workers} worker(s)",
            columns.len()
        ),
        TestEvent::StageStarted { stage, on: p, .. } => format!("[test] {}{} started", stage_name(*stage), on(p)),
        TestEvent::StageFinished { stage, on: p, ok, ms } => format!(
            "[test] {}{} {} in {ms} ms",
            stage_name(*stage),
            on(p),
            if *ok { "done" } else { "failed" }
        ),
        TestEvent::ColumnPlanned { column, cases } => {
            format!("[test] column {column}: {} test(s) planned", cases.len())
        }
        TestEvent::WorkerChanged { worker, state, column } => {
            let column = column.map(|c| format!(" for column {c}")).unwrap_or_default();
            format!("[test] worker {worker} {state:?}{column}")
        }
        TestEvent::CaseStarted { column, case, worker, .. } => {
            format!("[test] column {column}: {case} started on {worker}")
        }
        TestEvent::CaseFinished { column, case, worker, outcome, ms } => {
            let outcome = match outcome {
                CaseOutcome::Passed => "passed".to_string(),
                CaseOutcome::Failed { message } => {
                    format!("failed{}", message.as_deref().map(|m| format!(": {m}")).unwrap_or_default())
                }
                CaseOutcome::Error { message } => format!("error: {message}"),
                CaseOutcome::Ignored { reason } => format!("ignored: {reason}"),
                CaseOutcome::NotApplicable { reason } => format!("not applicable: {reason}"),
            };
            format!("[test] column {column}: {case} on {worker} {outcome} ({ms} ms)")
        }
        TestEvent::ColumnFinished { column, outcome } => {
            let outcome = match outcome {
                ColumnOutcome::Passed => "passed".to_string(),
                ColumnOutcome::Failed => "failed".to_string(),
                ColumnOutcome::Error { message } => format!("error: {message}"),
                ColumnOutcome::Skipped { reason } => format!("skipped: {reason}"),
                ColumnOutcome::Stopped => "stopped".to_string(),
            };
            format!("[test] column {column} {outcome}")
        }
        TestEvent::RunFinished { round, code, ms, error } => {
            let error = error.as_deref().map(|e| format!(": {e}")).unwrap_or_default();
            format!("[test] round {round} finished with code {code} in {ms} ms{error}")
        }
    }
}

fn stage_name(stage: TestStage) -> &'static str {
    match stage {
        TestStage::BuildTests => "building the tests",
        TestStage::Before => "--before",
        TestStage::CreateDevice => "creating the device",
        TestStage::BuildApp => "building the app",
        TestStage::StartWorkers => "starting workers",
        TestStage::After => "--after",
    }
}

/// A page ack in words.
pub fn describe_ack(ack: &PageAck) -> String {
    match ack {
        PageAck::Connected { gen } => format!("connected (gen {gen})"),
        PageAck::Reloading { gen } => format!("reloading onto gen {gen}"),
        PageAck::Overlay { applied, refused } => match (applied, refused) {
            (Some(a), Some(r)) => format!("overlay applied: {a} updated, {r} waiting for a render"),
            _ => "overlay applied".into(),
        },
        PageAck::HotPatch { redirected, carried } => {
            let mut s = "hot patch applied".to_string();
            if let Some(n) = redirected {
                s.push_str(&format!(": {n} function(s) redirected"));
            }
            if let Some(n) = carried {
                s.push_str(&format!(", {n} signal value(s) carried"));
            }
            s
        }
        PageAck::Failed { what, error } => format!("{what} failed: {error}"),
    }
}

/// `web · Chrome 131 (active), macos`, or `none connected`. An app that
/// has not said `hello` yet is `connecting…`, as the panel says.
pub fn robot_app_list(apps: &[RobotApp]) -> String {
    if apps.is_empty() {
        return "none connected".into();
    }
    apps.iter()
        .map(|a| {
            // Listed from its connect, before its `hello` names it.
            let mut s = a.platform.clone().unwrap_or_else(|| "connecting…".into());
            if let Some(label) = &a.label {
                s.push_str(" · ");
                s.push_str(label);
            }
            if a.active && apps.len() > 1 {
                s.push_str(" (active)");
            }
            s
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// `1.23s` — two decimals, as the bundler always printed its timings.
fn secs(ms: u64) -> String {
    format!("{:.2}s", ms as f64 / 1000.0)
}

/// `cargo 12.30s | wasm-bindgen 1.10s`, longest first.
fn stage_list(stages: &[Timing]) -> String {
    let mut sorted: Vec<&Timing> = stages.iter().collect();
    // Stable, so equal durations keep the order they ran in.
    sorted.sort_by(|a, b| b.ms.cmp(&a.ms));
    sorted
        .iter()
        .map(|t| format!("{} {}", t.name, secs(t.ms)))
        .collect::<Vec<_>>()
        .join(" | ")
}

/// The hot patch's timing summary: each step in order, the total, any
/// crates the base never compiled, and — when several crates replayed
/// concurrently — which one was the slowest.
///
/// This is THE formatter: `build_web::hotpatch_build::BuiltPatch::
/// timing_line` delegates here, so the bundler's line and the event's
/// rendering cannot drift apart.
pub fn patch_timing_line(steps: &[Timing], crates: &[CrateTiming], skipped: &[String]) -> String {
    let parts: Vec<String> = steps.iter().map(|t| format!("{} {}ms", t.name, t.ms)).collect();
    let total: u64 = steps.iter().map(|t| t.ms).sum();
    let mut line = format!("{} (total {total}ms)", parts.join(" · "));
    if !skipped.is_empty() {
        line = format!("{line} (not in the wasm build: {})", skipped.join(", "));
    }
    if crates.len() < 2 {
        return line;
    }
    let per_crate: Vec<String> = crates
        .iter()
        .map(|c| match c.ms {
            Some(ms) => format!("{} {ms}ms", c.name),
            None => format!("{} reused", c.name),
        })
        .collect();
    format!("{line} [{}]", per_crate.join(", "))
}

/// Remove ANSI escape sequences (CSI `ESC [ … final` and OSC `ESC ] … BEL`).
pub fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\x1b' {
            out.push(c);
            continue;
        }
        match chars.peek() {
            Some('[') => {
                chars.next();
                // Parameter and intermediate bytes, then one final byte
                // in `@`..=`~`.
                for c in chars.by_ref() {
                    if ('@'..='~').contains(&c) {
                        break;
                    }
                }
            }
            Some(']') => {
                chars.next();
                while let Some(c) = chars.next() {
                    if c == '\x07' {
                        break;
                    }
                    if c == '\x1b' && chars.peek() == Some(&'\\') {
                        chars.next();
                        break;
                    }
                }
            }
            _ => {
                chars.next();
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_ansi_removes_colour_and_keeps_text() {
        let s = "\x1b[1m\x1b[91merror[E0308]\x1b[0m\x1b[1m: mismatched types\x1b[0m";
        assert_eq!(strip_ansi(s), "error[E0308]: mismatched types");
        assert_eq!(strip_ansi("plain"), "plain");
        assert_eq!(strip_ansi("\x1b]8;;http://x\x07link\x1b]8;;\x07"), "link");
    }
}

//! Headless web client for `idealyst dev`.
//!
//! A web app's Robot support is dial-out: the wasm bundle connects to the
//! dev session's `robot-relay` **when a browser loads the page**. In a
//! display-less environment (container, CI, SSH box) nothing ever loads it,
//! so the app never registers and robot introspection (MCP `wait_for_app`,
//! `find_element`, …) times out — the app is served but effectively invisible.
//! This module closes that gap: dev launches a headless Chromium-family
//! browser at the served URL, giving the robot loop a live client with no
//! display anywhere.
//!
//! Browser discovery mirrors the arena harness (`ARENA_CHROME` there):
//! `IDEALYST_BROWSER` env wins outright — and fails loudly when the path is
//! wrong rather than silently running a different browser — else fixed
//! install locations, else a Playwright-managed Chromium (under
//! `$PLAYWRIGHT_BROWSERS_PATH`, then `~/.cache/ms-playwright`; x86-64 and
//! arm64 layouts).
//!
//! The host-dependent launch arguments (Linux's `--no-sandbox` /
//! `--disable-dev-shm-usage`, the user's `IDEALYST_CHROME_ARGS`) live here
//! too, in [`browser_host_args`], which `idealyst test --web`'s launch
//! (`cmd::test::browser`) uses as well.

use std::path::Path;
use std::process::{Child, Command, Stdio};

use anyhow::{Context, Result};

/// Fixed install locations probed (in order) when `IDEALYST_BROWSER` is
/// unset. Any Chromium-family binary works — only `--headless=new` is needed.
const BROWSER_CANDIDATES: &[&str] = &[
    "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
    "/usr/bin/google-chrome-stable",
    "/usr/bin/google-chrome",
    "/usr/bin/chromium",
    "/usr/bin/chromium-browser",
    "/usr/bin/brave",
];

/// Decide whether dev should auto-launch the headless client.
///
/// Pure so the policy is unit-testable: an explicit flag always wins; the
/// auto case requires a robot relay to dial (otherwise the client would just
/// burn RAM) and no display to open a real browser on.
pub fn should_launch(force_on: bool, force_off: bool, relay_active: bool, has_display: bool) -> bool {
    if force_off {
        return false;
    }
    if force_on {
        return true;
    }
    relay_active && !has_display
}

/// Is a graphical display available? On macOS/Windows the answer is always
/// yes (a logged-in session has one); on unix it's the X11/Wayland env vars.
pub fn has_display() -> bool {
    if cfg!(target_os = "macos") || cfg!(windows) {
        return true;
    }
    std::env::var_os("DISPLAY").is_some() || std::env::var_os("WAYLAND_DISPLAY").is_some()
}

/// The HTTP cache size every Chromium the CLI launches gets, so a debug
/// web bundle's wasm stays cached between page loads.
///
/// Chromium sizes its disk cache from the free space on the profile's
/// volume and refuses to store a response that is too large a share of
/// it. A debug build's wasm is hundreds of MB (CrewForge's: 225 MB), so
/// on a nearly full disk every page load downloaded it and stream-compiled
/// it again before the app could mount — 4–18 s per load in a devcontainer,
/// and with it the robot relay join, which starts after the mount.
/// Measured: without the flag a 240 MB response is never reused; with it,
/// it is from the second load on. The value is the flag's maximum (a
/// 32-bit int) and a ceiling, not an allocation; the largest entry it
/// allows is about 256 MB in Chrome 158 (1/8 of it) and at least 300 MB
/// in Playwright's Chromium 1243/1247 — a bundle past that is fetched
/// every load again.
pub const DISK_CACHE_SIZE_ARG: &str = "--disk-cache-size=2147483647";

/// Extra arguments for every headless Chromium the CLI launches (`idealyst
/// dev`'s web client and `idealyst test --web`), appended after the CLI's
/// own flags. Split by [`split_browser_args`].
pub const CHROME_ARGS_ENV: &str = "IDEALYST_CHROME_ARGS";

/// The host-dependent arguments both headless Chromium launches add to their
/// own flags: [`host_browser_args`] for this host and the current
/// [`CHROME_ARGS_ENV`].
pub fn browser_host_args() -> Result<Vec<String>> {
    host_browser_args(cfg!(target_os = "linux"), std::env::var(CHROME_ARGS_ENV).ok().as_deref())
}

/// Pure core of [`browser_host_args`]: `linux` is whether the host is Linux,
/// `extra` the raw value of [`CHROME_ARGS_ENV`].
///
/// On Linux:
/// - `--no-sandbox`: Chromium's sandbox needs unprivileged user namespaces
///   (or a setuid helper), and a host that restricts them (Ubuntu 24.04's
///   `kernel.apparmor_restrict_unprivileged_userns = 1`, most containers)
///   makes it abort at startup with "No usable sandbox!" before DevTools
///   opens. The CLI only drives the developer's own app, so the sandbox
///   buys nothing here.
/// - `--disable-dev-shm-usage`: Docker's default `/dev/shm` is 64 MB, and
///   without this flag the renderer dies there silently (no console output,
///   empty DOM) the moment a multi-MB wasm app initializes. Routes shared
///   memory to `/tmp` instead.
///
/// macOS and Windows have neither problem, so they keep the sandbox.
/// `extra`'s arguments come last, so one can override a flag before it.
pub fn host_browser_args(linux: bool, extra: Option<&str>) -> Result<Vec<String>> {
    let mut args = Vec::new();
    if linux {
        args.push("--no-sandbox".to_string());
        args.push("--disable-dev-shm-usage".to_string());
    }
    if let Some(extra) = extra {
        args.extend(
            split_browser_args(extra)
                .with_context(|| format!("reading {CHROME_ARGS_ENV}={extra:?}"))?,
        );
    }
    Ok(args)
}

/// Split [`CHROME_ARGS_ENV`] into arguments. Whitespace separates them;
/// single or double quotes keep whitespace inside one and are removed
/// (`--user-agent="My Agent"` is one argument, `--user-agent=My Agent`).
/// No backslash escapes and no variable expansion: a quote character
/// inside the other kind of quotes is literal. An unclosed quote is an
/// error rather than a guess. Empty or all-whitespace input gives no
/// arguments.
pub fn split_browser_args(raw: &str) -> Result<Vec<String>> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut in_arg = false;
    let mut quote: Option<char> = None;
    for c in raw.chars() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => current.push(c),
            None if c == '\'' || c == '"' => {
                quote = Some(c);
                in_arg = true;
            }
            None if c.is_whitespace() => {
                if in_arg {
                    args.push(std::mem::take(&mut current));
                    in_arg = false;
                }
            }
            None => {
                current.push(c);
                in_arg = true;
            }
        }
    }
    if let Some(q) = quote {
        anyhow::bail!("unclosed {q} quote");
    }
    if in_arg {
        args.push(current);
    }
    Ok(args)
}

/// The files Chromium uses to claim a profile for one running instance.
/// `SingletonLock` is a symlink naming `<hostname>-<pid>`.
const SINGLETON_FILES: &[&str] = &["SingletonLock", "SingletonSocket", "SingletonCookie"];

/// How long after launch an exit counts as "the browser never started"
/// and is reported, rather than left to the log file.
const EARLY_EXIT: std::time::Duration = std::time::Duration::from_secs(30);

/// Remove the profile's singleton claim, returning the names removed.
///
/// The CLI owns this profile: it is per-port, and a second session on the
/// same port cannot bind it, so no live browser of ours can hold it while
/// we launch. A claim left behind names a browser that is gone — killed
/// with its session, or on another HOST: when a project volume moves to a
/// new machine (a reclaimed cloud box), the lock names the dead host and
/// Chromium refuses the profile and exits at once ("The profile appears
/// to be in use by another Chromium process … on another computer"), so
/// the page never loads and nothing connects.
pub fn clear_stale_singleton(profile_dir: &Path) -> Vec<&'static str> {
    SINGLETON_FILES
        .iter()
        .copied()
        // `symlink_metadata`: the lock is a symlink to a name that is not
        // a file, so `exists()` reports it missing.
        .filter(|name| {
            let path = profile_dir.join(name);
            path.symlink_metadata().is_ok() && std::fs::remove_file(&path).is_ok()
        })
        .collect()
}

/// Copy the browser's stderr into `log`, and when the browser exits
/// within [`EARLY_EXIT`] of `started`, return its last lines: a browser
/// that dies on launch says why only there.
fn watch_stderr(
    stderr: impl std::io::Read,
    log: &Path,
    started: std::time::Instant,
) -> Option<String> {
    use std::io::{BufRead as _, Write as _};
    let mut file = std::fs::File::create(log).ok();
    let mut tail: std::collections::VecDeque<String> = Default::default();
    for line in std::io::BufReader::new(stderr).lines().map_while(Result::ok) {
        if let Some(f) = file.as_mut() {
            let _ = writeln!(f, "{line}");
        }
        if tail.len() == 8 {
            tail.pop_front();
        }
        tail.push_back(line);
    }
    // EOF: the browser exited (or closed stderr, which it does not).
    (started.elapsed() < EARLY_EXIT).then(|| {
        let lines: Vec<String> = tail.into_iter().filter(|l| !l.trim().is_empty()).collect();
        if lines.is_empty() {
            "it printed nothing".to_string()
        } else {
            lines.join("\n")
        }
    })
}

/// Launch a headless browser at `url`, using `profile_dir` for the throwaway
/// user-data dir. The returned [`Child`] must be pushed into dev's `children`
/// list so Ctrl-C / session teardown kills it.
///
/// The browser's stderr goes to `<profile_dir>.log`; if it exits within
/// [`EARLY_EXIT`], its last lines are logged to the session as well.
pub fn launch(url: &str, profile_dir: &Path) -> Result<Child> {
    let browser = resolve_browser(std::env::var("IDEALYST_BROWSER").ok(), BROWSER_CANDIDATES)
        .context(
            "no headless browser found — install chromium (or google-chrome/brave), \
             or point IDEALYST_BROWSER at one",
        )?;
    let cleared = clear_stale_singleton(profile_dir);
    if !cleared.is_empty() {
        crate::dlog!("dev", "headless web client: cleared a stale profile lock ({})", cleared.join(", "));
    }
    let mut command = Command::new(&browser);
    // Chromium reserves huge virtual address regions (V8 pointer cage); under
    // the CLI's inherited RLIMIT_AS it dies instantly and silently. Lift the
    // soft cap for this child (hard limit permits it — see memory_limit).
    crate::memory_limit::unlimit_child(&mut command);
    let mut child = command
        .args([
            "--headless=new",
            "--disable-gpu",
            "--no-first-run",
            "--no-default-browser-check",
            "--remote-debugging-port=0",
            DISK_CACHE_SIZE_ARG,
        ])
        // Linux's --no-sandbox / --disable-dev-shm-usage and the user's
        // IDEALYST_CHROME_ARGS, shared with `idealyst test --web`.
        .args(browser_host_args()?)
        .arg(format!("--user-data-dir={}", profile_dir.display()))
        .arg(url)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("spawning headless browser {browser}"))?;
    println!("[dev] headless web client: {browser} → {url}");
    if let Some(stderr) = child.stderr.take() {
        let log = log_path(profile_dir);
        let started = std::time::Instant::now();
        std::thread::spawn(move || {
            if let Some(tail) = watch_stderr(stderr, &log, started) {
                crate::dlog!(
                    "dev",
                    "headless web client exited {} s after launch, so the page will not \
                     connect. Its last output ({}):\n{tail}",
                    started.elapsed().as_secs(),
                    log.display(),
                );
            }
        });
    }
    Ok(child)
}

/// Where the browser's stderr goes: beside its profile directory.
fn log_path(profile_dir: &Path) -> std::path::PathBuf {
    let mut name = profile_dir.file_name().unwrap_or_default().to_os_string();
    name.push(".log");
    profile_dir.with_file_name(name)
}

/// `env` (IDEALYST_BROWSER) wins outright — even if the path doesn't exist we
/// return None rather than silently falling back, so a typo'd override fails
/// loudly instead of running a different browser than the user asked for.
fn resolve_browser(env: Option<String>, candidates: &[&str]) -> Option<String> {
    if let Some(p) = env {
        return Path::new(&p).exists().then_some(p);
    }
    if let Some(found) = candidates.iter().find(|p| Path::new(p).exists()) {
        return Some(found.to_string());
    }
    playwright_chromium()
}

/// Last resort: a Playwright-managed Chromium. Playwright installs into
/// `$PLAYWRIGHT_BROWSERS_PATH` when it is set (`0` means "inside
/// node_modules", which we cannot find), else `~/.cache/ms-playwright`.
fn playwright_chromium() -> Option<String> {
    let mut roots = Vec::new();
    if let Ok(p) = std::env::var("PLAYWRIGHT_BROWSERS_PATH") {
        if !p.is_empty() && p != "0" {
            roots.push(std::path::PathBuf::from(p));
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        roots.push(Path::new(&home).join(".cache/ms-playwright"));
    }
    playwright_chromium_in(&roots)
}

/// The newest Playwright Chromium under the first of `roots` that has one.
/// Newest revision wins (numeric suffix, so lexicographic order matches
/// recency for same-width revisions), and the headless shell sorts first.
///
/// The platform directory inside a revision is named per architecture:
/// `chrome-linux` on x86-64, `chrome-linux-arm64` on arm64 (every
/// devcontainer on an Apple Silicon Mac), and the newer headless shell
/// ships as `chrome-headless-shell-linux64` / `-linux-arm64` with a
/// `chrome-headless-shell` binary. So the probe matches the prefix.
fn playwright_chromium_in(roots: &[std::path::PathBuf]) -> Option<String> {
    roots.iter().find_map(|root| {
        let mut hits: Vec<(String, std::path::PathBuf)> = Vec::new();
        for entry in std::fs::read_dir(root).ok()?.flatten() {
            let dir_name = entry.file_name().to_string_lossy().to_string();
            // (platform-directory prefix, binary) pairs to try in this revision.
            let layouts: &[(&str, &str)] = if dir_name.starts_with("chromium_headless_shell-") {
                &[("chrome-headless-shell-linux", "chrome-headless-shell"), ("chrome-linux", "headless_shell")]
            } else if dir_name.starts_with("chromium-") {
                &[("chrome-linux", "chrome")]
            } else {
                continue;
            };
            let Ok(platforms) = std::fs::read_dir(entry.path()) else { continue };
            let mut platforms: Vec<std::path::PathBuf> = platforms.flatten().map(|e| e.path()).collect();
            platforms.sort();
            let bin = layouts.iter().find_map(|(prefix, bin)| {
                platforms
                    .iter()
                    .filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with(prefix)))
                    .map(|p| p.join(bin))
                    .find(|b| b.is_file())
            });
            if let Some(bin) = bin {
                hits.push((dir_name, bin));
            }
        }
        hits.sort_by(|a, b| b.0.cmp(&a.0));
        hits.into_iter().next().map(|(_, p)| p.to_string_lossy().to_string())
    })
}

#[cfg(test)]
mod tests {
    fn touch(path: &std::path::Path) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, b"").unwrap();
    }

    /// Regression (#3150): on linux-arm64 Playwright installs
    /// `chrome-linux-arm64/chrome` and
    /// `chrome-headless-shell-linux-arm64/chrome-headless-shell`, and the probe
    /// knew only the x86-64 `chrome-linux/` layout, so `idealyst dev` found no
    /// browser in an arm64 devcontainer with Playwright's Chromium installed.
    #[test]
    fn regression_playwright_probe_finds_arm64_chromium() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().to_path_buf();
        let chrome = root.join("chromium-1200/chrome-linux-arm64/chrome");
        touch(&chrome);
        assert_eq!(playwright_chromium_in(&[root.clone()]).as_deref(), chrome.to_str());
        let shell = root.join("chromium_headless_shell-1200/chrome-headless-shell-linux-arm64/chrome-headless-shell");
        touch(&shell);
        assert_eq!(playwright_chromium_in(&[root]).as_deref(), shell.to_str(), "the headless shell sorts first");
    }

    #[test]
    fn playwright_probe_keeps_the_x86_64_layouts_and_takes_the_newest() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().to_path_buf();
        touch(&root.join("chromium-1100/chrome-linux/chrome"));
        let newer = root.join("chromium-1200/chrome-linux/chrome");
        touch(&newer);
        assert_eq!(playwright_chromium_in(&[root.clone()]).as_deref(), newer.to_str());
        let shell = root.join("chromium_headless_shell-1200/chrome-linux/headless_shell");
        touch(&shell);
        assert_eq!(playwright_chromium_in(&[root]).as_deref(), shell.to_str());
    }

    /// Regression (#3150): browsers installed under `PLAYWRIGHT_BROWSERS_PATH`
    /// (`/opt/ms-playwright` in many images) were never looked at. The first
    /// root with a Chromium wins, and an empty or missing root is passed over.
    #[test]
    fn regression_playwright_probe_searches_each_root_in_order() {
        let (a, b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let in_b = b.path().join("chromium-1200/chrome-linux/chrome");
        touch(&in_b);
        let missing = a.path().join("nope");
        let roots = [missing, a.path().to_path_buf(), b.path().to_path_buf()];
        assert_eq!(playwright_chromium_in(&roots).as_deref(), in_b.to_str());
    }

    #[test]
    fn regression_linux_launch_passes_no_sandbox() {
        // A Linux host that restricts unprivileged user namespaces aborts
        // Chromium's sandbox at startup ("No usable sandbox!"), so every
        // Linux launch must carry --no-sandbox (and --disable-dev-shm-usage).
        assert_eq!(
            host_browser_args(true, None).unwrap(),
            ["--no-sandbox", "--disable-dev-shm-usage"]
        );
        assert!(host_browser_args(false, None).unwrap().is_empty());
    }

    #[test]
    fn chrome_args_env_is_appended_after_host_flags() {
        assert_eq!(
            host_browser_args(true, Some("--lang=fr --proxy-server=http://p:8080")).unwrap(),
            ["--no-sandbox", "--disable-dev-shm-usage", "--lang=fr", "--proxy-server=http://p:8080"]
        );
        assert_eq!(host_browser_args(false, Some("--lang=fr")).unwrap(), ["--lang=fr"]);
    }

    #[test]
    fn empty_chrome_args_env_adds_nothing() {
        assert!(host_browser_args(false, Some("")).unwrap().is_empty());
        assert!(host_browser_args(false, Some("  \t \n")).unwrap().is_empty());
        assert_eq!(host_browser_args(true, Some(" ")).unwrap().len(), 2);
    }

    #[test]
    fn chrome_args_quotes_keep_spaces() {
        assert_eq!(
            split_browser_args(r#"--user-agent="My Agent 1.0" --a='b c'  --x"#).unwrap(),
            ["--user-agent=My Agent 1.0", "--a=b c", "--x"]
        );
        assert_eq!(split_browser_args(r#"'it"s'"#).unwrap(), [r#"it"s"#]);
        assert_eq!(split_browser_args(r#"--empty="""#).unwrap(), ["--empty="]);
        assert_eq!(split_browser_args(r#""""#).unwrap(), [""]);
        assert!(split_browser_args(r#"--user-agent="open"#).is_err());
    }

    use super::*;

    /// Regression (CrewForge): a project volume reattached to a new host
    /// kept the profile's `SingletonLock -> <dead host>-<pid>`, Chromium
    /// refused the profile and exited, and the session never said why.
    #[cfg(unix)]
    #[test]
    fn regression_a_lock_naming_another_host_is_cleared_before_launch() {
        let tmp = tempfile::tempdir().unwrap();
        let profile = tmp.path().join("headless-client-profile-3200");
        std::fs::create_dir_all(&profile).unwrap();
        std::os::unix::fs::symlink("ip-10-20-2-90-1729924", profile.join("SingletonLock")).unwrap();
        std::os::unix::fs::symlink("/tmp/gone/SingletonSocket", profile.join("SingletonSocket")).unwrap();
        std::fs::write(profile.join("Preferences"), "{}").unwrap();

        assert_eq!(clear_stale_singleton(&profile), vec!["SingletonLock", "SingletonSocket"]);
        assert!(profile.join("SingletonLock").symlink_metadata().is_err());
        assert!(profile.join("Preferences").is_file(), "the rest of the profile stays");
        assert!(clear_stale_singleton(&profile).is_empty());
    }

    /// A browser that dies on launch is reported with its own words, and
    /// everything it printed is kept in the log file.
    #[test]
    fn an_early_exit_reports_the_browsers_last_lines() {
        let tmp = tempfile::tempdir().unwrap();
        let log = tmp.path().join("client.log");
        let mut child = Command::new("sh")
            .args(["-c", "echo starting >&2; echo 'The profile appears to be in use' >&2; exit 21"])
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let report = watch_stderr(child.stderr.take().unwrap(), &log, std::time::Instant::now());
        let _ = child.wait();
        let report = report.expect("an exit right after launch is reported");
        assert!(report.contains("The profile appears to be in use"), "{report}");
        assert!(std::fs::read_to_string(&log).unwrap().contains("starting"));

        // Long after launch (a teardown, a later crash): the log file only.
        let mut child = Command::new("sh").args(["-c", "echo bye >&2"]).stderr(Stdio::piped()).spawn().unwrap();
        let old = std::time::Instant::now() - EARLY_EXIT - std::time::Duration::from_secs(1);
        assert!(watch_stderr(child.stderr.take().unwrap(), &log, old).is_none());
        let _ = child.wait();
    }

    #[test]
    fn the_log_sits_beside_the_profile() {
        assert_eq!(
            log_path(Path::new("/p/.idealyst/headless-client-profile-3200")),
            Path::new("/p/.idealyst/headless-client-profile-3200.log")
        );
    }

    fn tmp_file(name: &str) -> std::path::PathBuf {
        let p = std::env::temp_dir().join(format!("idealyst-hc-test-{name}-{}", std::process::id()));
        std::fs::write(&p, "").unwrap();
        p
    }

    #[test]
    fn regression_headless_auto_fires_only_with_relay_and_no_display() {
        // The bug this feature fixes: in a display-less container the web app
        // was served but never loaded, so the robot bridge never registered
        // and MCP wait_for_app timed out.
        assert!(should_launch(false, false, true, false), "container + relay → auto");
        assert!(!should_launch(false, false, true, true), "desktop with display → no auto");
        assert!(!should_launch(false, false, false, false), "no relay → nothing to dial, no auto");
        assert!(should_launch(true, false, false, true), "--headless-client forces");
        assert!(!should_launch(true, true, true, false), "--no-headless-client wins over force-on");
    }

    #[test]
    fn env_override_beats_candidates_and_bad_env_fails_loudly() {
        let envp = tmp_file("env");
        let cand = tmp_file("cand");
        let cand_s = cand.to_string_lossy().to_string();
        let got = resolve_browser(Some(envp.to_string_lossy().to_string()), &[cand_s.as_str()]);
        assert_eq!(got.as_deref(), Some(envp.to_string_lossy().as_ref()));
        assert_eq!(
            resolve_browser(Some("/nonexistent/browser".into()), &[cand_s.as_str()]),
            None,
            "typo'd IDEALYST_BROWSER must not silently fall back"
        );
        std::fs::remove_file(envp).ok();
        std::fs::remove_file(cand).ok();
    }

    #[test]
    fn first_existing_candidate_wins() {
        let cand = tmp_file("cand2");
        let cand_s = cand.to_string_lossy().to_string();
        let got = resolve_browser(None, &["/nonexistent/one", cand_s.as_str()]);
        assert_eq!(got, Some(cand_s.clone()));
        std::fs::remove_file(cand).ok();
    }
}

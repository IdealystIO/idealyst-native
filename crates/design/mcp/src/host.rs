//! The preview host process: generated under the project's target
//! directory, built with cargo, and spoken to over JSON lines.
//!
//! A host is built once and reused for every edit of what it draws from
//! data: design files, and the declarative components and themes in the
//! project's Rust. A request names the digest of the project's compiled text
//! (`design_source::Snapshot::compiled`); when it isn't the one the running
//! host was built from, the host is rebuilt first and the answer says so. A
//! preview never comes from a stale host silently. One host build runs at a time (the machine runs several
//! projects; see `~/Development/CLAUDE.md`).

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use anyhow::{bail, Context, Result};
use serde_json::Value as Json;

use crate::project::Project;

pub struct Host {
    project: Project,
    running: Option<Running>,
    /// The digest the running host was built from.
    built_from: String,
    build: Build,
    next_id: u64,
}

/// Builds a project's host: gives the command that starts it, and what to
/// say of the build.
pub type Build = Box<dyn Fn(&Project) -> Result<(Command, String)> + Send>;

struct Running {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Host {
    pub fn new(project: Project) -> Host {
        Host::built_by(project, Box::new(build))
    }

    /// A host that `build` builds, in place of cargo.
    pub fn built_by(project: Project, build: Build) -> Host {
        Host { project, running: None, built_from: String::new(), build, next_id: 1 }
    }

    pub fn project(&self) -> &Project {
        &self.project
    }

    /// Send one request to a host built from the source whose compiled text
    /// has this `digest`, building or rebuilding it first when needed. The
    /// note says when that happened.
    pub fn request(&mut self, mut request: Json, digest: &str) -> Result<(Json, Option<String>)> {
        let note = self.ensure(digest)?;
        let id = self.next_id;
        self.next_id += 1;
        request["id"] = Json::from(id);
        let running = self.running.as_mut().expect("ensured");
        writeln!(running.stdin, "{request}").context("write to the host")?;
        running.stdin.flush()?;
        let mut line = String::new();
        if running.stdout.read_line(&mut line)? == 0 {
            self.running = None;
            bail!("the preview host exited; its stderr is in the server's log");
        }
        let response: Json = serde_json::from_str(&line).context("the host answered with something other than JSON")?;
        if let Some(error) = response.get("error").and_then(Json::as_str) {
            bail!("{error}");
        }
        Ok((response["ok"].clone(), note))
    }

    fn ensure(&mut self, digest: &str) -> Result<Option<String>> {
        let stale = self.running.is_some() && self.built_from != digest;
        if self.running.is_some() && !stale {
            return Ok(None);
        }
        self.running = None;
        let (mut command, note) = (self.build)(&self.project)?;
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .with_context(|| format!("start {}", command.get_program().to_string_lossy()))?;
        let stdin = child.stdin.take().expect("piped");
        let stdout = BufReader::new(child.stdout.take().expect("piped"));
        self.running = Some(Running { child, stdin, stdout });
        // The digest the caller read before the build: an edit during it is
        // the next request's.
        self.built_from = digest.to_string();
        Ok(Some(if stale { format!("The project's Rust changed, so the preview host was rebuilt. {note}") } else { note }))
    }
}

/// Write the host crate and build it into the project's target dir.
fn build(project: &Project) -> Result<(Command, String)> {
    let dir = project.host_dir();
    write_host(project)?;
    let exe = project.target.join("debug").join(format!("{}-design-host", project.package));
    tracing::warn!(
        "building the preview host for `{}`{}",
        project.package,
        if exe.exists() { "" } else { " (first build: this compiles the framework with previews on and can take minutes)" }
    );
    let started = std::time::Instant::now();
    let out = crate::project::cargo_in(&project.dir)
        .arg("build")
        .arg("--manifest-path")
        .arg(dir.join("Cargo.toml"))
        .env("CARGO_TARGET_DIR", &project.target)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .context("run cargo build for the preview host")?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        bail!("the preview host didn't build (the project's Rust doesn't compile?):\n{}", build_errors(&stderr));
    }
    Ok((Command::new(exe), format!("Preview host built in {:.0}s.", started.elapsed().as_secs_f32())))
}

/// Write the host crate, with the project's lockfile.
pub fn write_host(project: &Project) -> Result<()> {
    let dir = project.host_dir();
    std::fs::create_dir_all(dir.join("src"))?;
    write_if_changed(&dir.join("Cargo.toml"), &project.host_manifest())?;
    write_if_changed(&dir.join("src/main.rs"), &project.host_main())?;
    copy_lock(project, &dir)
}

/// Give the crate generated at `dir` the project's lockfile, whenever the
/// project's is the newer: it then resolves the versions the project builds
/// with. Cargo adds the crate's own packages to the copy, so the two differ
/// between copies.
pub(crate) fn copy_lock(project: &Project, dir: &Path) -> Result<()> {
    let Some(lock) = &project.lock else { return Ok(()) };
    let own = dir.join("Cargo.lock");
    let written = |file: &Path| std::fs::metadata(file).and_then(|m| m.modified()).ok();
    if written(&own).is_none_or(|at| written(lock).is_some_and(|new| new > at)) {
        // Read and written, not `fs::copy`, which keeps the source's time on
        // some systems: the copy is as new as this.
        std::fs::write(&own, std::fs::read(lock)?)?;
    }
    Ok(())
}

pub(crate) fn write_if_changed(path: &Path, text: &str) -> Result<()> {
    if std::fs::read_to_string(path).ok().as_deref() != Some(text) {
        std::fs::write(path, text)?;
    }
    Ok(())
}

/// The errors of a failed cargo build, each with the location under it:
/// an `error` line and the `-->` lines that follow it, up to the next
/// diagnostic. A warning's `-->` stays out: the framework's own warnings
/// point into framework files, and quoting them sent an agent looking for
/// its mistake there. With no error line (the build was killed), the
/// stderr's tail.
pub(crate) fn build_errors(stderr: &str) -> String {
    let mut out: Vec<&str> = Vec::new();
    let mut in_error = false;
    for line in stderr.lines() {
        if line.starts_with("error") {
            in_error = true;
            out.push(line);
        } else if line.starts_with("warning") {
            in_error = false;
        } else if in_error && line.trim_start().starts_with("-->") {
            out.push(line);
        }
        if out.len() >= 30 {
            break;
        }
    }
    if out.is_empty() {
        let lines: Vec<&str> = stderr.lines().collect();
        return lines[lines.len().saturating_sub(10)..].join("\n");
    }
    out.join("\n")
}

#[cfg(test)]
mod tests {
    use super::{build_errors, copy_lock};

    /// The host kept the lockfile of its first build, so it drew with old
    /// versions after the project updated.
    #[test]
    fn regression_4364_a_newer_lockfile_is_copied() {
        let dir = tempfile::tempdir().unwrap();
        let lock = dir.path().join("Cargo.lock");
        let host = dir.path().join("host");
        std::fs::create_dir(&host).unwrap();
        let project = crate::project::Project {
            dir: dir.path().into(),
            package: "app".into(),
            lib: "app".into(),
            target: dir.path().join("target"),
            lock: Some(lock.clone()),
            framework: crate::project::Framework::Registry("1.0.0".into()),
            install_theme: String::new(),
            surface: "runtime_core".into(),
            renames: Default::default(),
        };
        let own = || std::fs::read_to_string(host.join("Cargo.lock")).unwrap();
        let wait = || std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(&lock, "one").unwrap();
        copy_lock(&project, &host).unwrap();
        assert_eq!(own(), "one");
        // Cargo adds the generated crate's own packages.
        wait();
        std::fs::write(host.join("Cargo.lock"), "one and the host").unwrap();
        copy_lock(&project, &host).unwrap();
        assert_eq!(own(), "one and the host", "the project's isn't newer");
        wait();
        std::fs::write(&lock, "two").unwrap();
        copy_lock(&project, &host).unwrap();
        assert_eq!(own(), "two");
    }

    /// In the #2785 challenge runs a failed preview build answered with the
    /// framework's warning locations (`runtime/world/src/native.rs:252`)
    /// and no error, so the agent looked in the framework for its mistake.
    #[test]
    fn regression_a_build_failure_quotes_errors_not_warnings() {
        let stderr = "\
warning: unused variable: `x`
   --> /fw/crates/runtime/world/src/native.rs:252:15
    |
error[E0425]: cannot find value `members` in this scope
  --> src/members.rs:40:9
   |
warning: unused import
   --> /fw/crates/css/src/lib.rs:1783:9
error: could not compile `app` (lib) due to 1 previous error
";
        let got = build_errors(stderr);
        assert!(got.contains("cannot find value `members`") && got.contains("src/members.rs:40:9"), "{got}");
        assert!(!got.contains("native.rs") && !got.contains("css/src"), "{got}");
    }

    #[test]
    fn a_build_killed_without_an_error_quotes_the_tail() {
        let got = build_errors("   Compiling app v0.1.0\nKilled: 9\n");
        assert!(got.contains("Killed: 9"), "{got}");
    }
}

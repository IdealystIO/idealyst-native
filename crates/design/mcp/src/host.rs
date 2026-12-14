//! The preview host process: generated under the project's target
//! directory, built with cargo, and spoken to over JSON lines.
//!
//! A host is built once and reused for every model edit. When the
//! project's Rust sources change after the build, the next request
//! rebuilds it first and says so: a preview never comes from a stale host
//! silently. One host build runs at a time (the machine runs several
//! projects; see `~/Development/CLAUDE.md`).

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::time::SystemTime;

use anyhow::{bail, Context, Result};
use serde_json::Value as Json;

use crate::project::Project;

pub struct Host {
    project: Project,
    running: Option<Running>,
    /// The newest project source when the running host was built.
    built_from: Option<SystemTime>,
    next_id: u64,
}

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
        Host { project, running: None, built_from: None, next_id: 1 }
    }

    pub fn project(&self) -> &Project {
        &self.project
    }

    /// Send one request; build or rebuild the host first when needed. The
    /// note says when that happened.
    pub fn request(&mut self, mut request: Json) -> Result<(Json, Option<String>)> {
        let note = self.ensure()?;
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

    fn ensure(&mut self) -> Result<Option<String>> {
        let newest = newest_source(&self.project.dir.join("src"));
        let stale = self.built_from.is_some_and(|b| newest.is_some_and(|n| n > b));
        if self.running.is_some() && !stale {
            return Ok(None);
        }
        self.running = None;
        let note = self.build()?;
        let exe = self.project.target.join("debug").join(format!("{}-design-host", self.project.package));
        let mut child = Command::new(&exe)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .with_context(|| format!("start {}", exe.display()))?;
        let stdin = child.stdin.take().expect("piped");
        let stdout = BufReader::new(child.stdout.take().expect("piped"));
        self.running = Some(Running { child, stdin, stdout });
        self.built_from = newest;
        Ok(Some(if stale { format!("The project's Rust changed, so the preview host was rebuilt. {note}") } else { note }))
    }

    /// Write the host crate and build it into the project's target dir.
    fn build(&self) -> Result<String> {
        let dir = self.project.host_dir();
        std::fs::create_dir_all(dir.join("src"))?;
        write_if_changed(&dir.join("Cargo.toml"), &self.project.host_manifest())?;
        write_if_changed(&dir.join("src/main.rs"), &self.project.host_main())?;
        // The project's lockfile, so the host resolves the versions the
        // project builds with and shares its compiled dependencies.
        if let Some(lock) = &self.project.lock {
            if !dir.join("Cargo.lock").exists() {
                std::fs::copy(lock, dir.join("Cargo.lock"))?;
            }
        }
        let cold = !self.project.target.join("debug").join(format!("{}-design-host", self.project.package)).exists();
        tracing::warn!(
            "building the preview host for `{}`{}",
            self.project.package,
            if cold { " (first build: this compiles the framework with previews on and can take minutes)" } else { "" }
        );
        let started = std::time::Instant::now();
        let out = crate::project::cargo_in(&self.project.dir)
            .arg("build")
            .arg("--manifest-path")
            .arg(dir.join("Cargo.toml"))
            .env("CARGO_TARGET_DIR", &self.project.target)
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .output()
            .context("run cargo build for the preview host")?;
        if !out.status.success() {
            let stderr = String::from_utf8_lossy(&out.stderr);
            bail!("the preview host didn't build (the project's Rust doesn't compile?):\n{}", build_errors(&stderr));
        }
        Ok(format!("Preview host built in {:.0}s.", started.elapsed().as_secs_f32()))
    }
}

fn write_if_changed(path: &Path, text: &str) -> Result<()> {
    if std::fs::read_to_string(path).ok().as_deref() != Some(text) {
        std::fs::write(path, text)?;
    }
    Ok(())
}

/// The newest modification time of a `.rs` file under `dir`.
fn newest_source(dir: &Path) -> Option<SystemTime> {
    let mut newest = None;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for entry in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|e| e == "rs") {
                let modified = entry.metadata().and_then(|m| m.modified()).ok();
                newest = newest.max(modified);
            }
        }
    }
    newest
}

/// The errors of a failed cargo build, each with the location under it:
/// an `error` line and the `-->` lines that follow it, up to the next
/// diagnostic. A warning's `-->` stays out: the framework's own warnings
/// point into framework files, and quoting them sent an agent looking for
/// its mistake there. With no error line (the build was killed), the
/// stderr's tail.
fn build_errors(stderr: &str) -> String {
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
    use super::build_errors;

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

//! Linux: `xdg-open`, the desktop's default handler for the URL (it asks
//! the running desktop, through the portal under Flatpak and Snap).
//!
//! `xdg-open` can block until the handler exits (a browser started fresh),
//! so it runs as a child process, and a thread waits on it so it is reaped
//! rather than left a zombie for the app's lifetime.

use std::process::{Command, Stdio};

pub(crate) const SUPPORTED: bool = true;

/// A URL without a scheme has no page to resolve against here, and would
/// reach the system as a file path ([`crate::open`]).
pub(crate) const RESOLVES_RELATIVE: bool = false;

pub(crate) fn open(url: &str) {
    let spawned = command(url).spawn();
    match spawned {
        Ok(mut child) => {
            let url = url.to_owned();
            let _ = std::thread::Builder::new().name("xdg-open".into()).spawn(move || {
                if let Ok(status) = child.wait() {
                    if !status.success() {
                        crate::warn(&format!("[url-opener] open: xdg-open {url} exited with {status}"));
                    }
                }
            });
        }
        Err(e) => crate::warn(&format!("[url-opener] open: could not run xdg-open: {e}")),
    }
}

/// The URL is one argument, never a shell string: a URL with `;` or
/// `$(…)` in it opens as that URL and runs nothing.
fn command(url: &str) -> Command {
    let mut cmd = Command::new("xdg-open");
    cmd.arg(url).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    cmd
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_url_is_one_argument() {
        let cmd = super::command("https://example.com/?q=a;b $(x)");
        assert_eq!(cmd.get_program(), "xdg-open");
        let args: Vec<_> = cmd.get_args().collect();
        assert_eq!(args, ["https://example.com/?q=a;b $(x)"]);
    }
}

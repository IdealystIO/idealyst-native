//! A check run: the app runs as usual, but out of the user's way, and
//! leaves a screenshot.
//!
//! `IDEALYST_SCREENSHOT=<path>` makes [`crate::run_with`] start one: an
//! agent or a script checking a GPU build gets the app's look as a PNG
//! without a window popping up over the user's work or taking their
//! keystrokes. The app runs exactly as it would (its timers, async work,
//! image loads and layout callbacks all go on), and after
//! `IDEALYST_SCREENSHOT_DELAY_MS` (default [`DEFAULT_DELAY`]) the host
//! draws the tree offscreen at the window's size, writes the PNG and
//! exits: status 0 when it was written, 1 when it could not be.
//!
//! How it keeps out of the way: on macOS the app never activates (no
//! Dock icon, no menu bar, focus stays where it is); everywhere the
//! window is created hidden and inactive. A hidden window gets no
//! redraws, so a check run lays the tree out on every frame request
//! itself instead of drawing to the window's surface.

use std::path::PathBuf;
use std::time::Duration;

/// How long a check run lets the app settle before its screenshot.
pub const DEFAULT_DELAY: Duration = Duration::from_millis(3000);

/// What a check run does: where its screenshot goes and when.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct CheckRun {
    pub(crate) path: PathBuf,
    pub(crate) delay: Duration,
}

impl CheckRun {
    /// The check run the environment asks for, if any. A delay that is not
    /// a whole number of milliseconds is refused loudly rather than
    /// guessed at.
    pub(crate) fn from_env() -> Option<CheckRun> {
        let path = std::env::var_os("IDEALYST_SCREENSHOT");
        let delay = std::env::var("IDEALYST_SCREENSHOT_DELAY_MS").ok();
        match Self::parse(path.map(PathBuf::from), delay.as_deref()) {
            Ok(run) => run,
            Err(e) => {
                eprintln!("[host-winit] {e}");
                std::process::exit(2);
            }
        }
    }

    /// [`Self::from_env`] on given values.
    pub(crate) fn parse(path: Option<PathBuf>, delay_ms: Option<&str>) -> Result<Option<CheckRun>, String> {
        let Some(path) = path.filter(|p| !p.as_os_str().is_empty()) else {
            return Ok(None);
        };
        let delay = match delay_ms.map(str::trim).filter(|d| !d.is_empty()) {
            None => DEFAULT_DELAY,
            Some(d) => Duration::from_millis(
                d.parse::<u64>()
                    .map_err(|_| format!("IDEALYST_SCREENSHOT_DELAY_MS must be whole milliseconds, got {d:?}"))?,
            ),
        };
        Ok(Some(CheckRun { path, delay }))
    }

    /// Write the screenshot `png` to the run's path, creating its folder.
    pub(crate) fn save(&self, png: &[u8]) -> Result<(), String> {
        if let Some(dir) = self.path.parent().filter(|d| !d.as_os_str().is_empty()) {
            std::fs::create_dir_all(dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
        }
        std::fs::write(&self.path, png).map_err(|e| format!("write {}: {e}", self.path.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_path_is_no_check_run() {
        assert_eq!(CheckRun::parse(None, Some("100")), Ok(None));
        assert_eq!(CheckRun::parse(Some(PathBuf::new()), None), Ok(None), "an empty path is unset");
    }

    #[test]
    fn a_path_starts_one_after_the_default_or_given_delay() {
        let run = CheckRun::parse(Some("shot.png".into()), None).unwrap().unwrap();
        assert_eq!(run, CheckRun { path: "shot.png".into(), delay: DEFAULT_DELAY });
        let run = CheckRun::parse(Some("shot.png".into()), Some(" 250 ")).unwrap().unwrap();
        assert_eq!(run.delay, Duration::from_millis(250));
    }

    #[test]
    fn a_malformed_delay_is_refused() {
        assert!(CheckRun::parse(Some("shot.png".into()), Some("2s")).is_err());
    }

    #[test]
    fn save_creates_the_folder() {
        let dir = std::env::temp_dir().join(format!("host-winit-check-{}", std::process::id()));
        let run = CheckRun { path: dir.join("nested/shot.png"), delay: DEFAULT_DELAY };
        run.save(b"png").expect("saved");
        assert_eq!(std::fs::read(&run.path).unwrap(), b"png");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

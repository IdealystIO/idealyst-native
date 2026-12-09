//! Which targets can draw with the framework's GPU renderer
//! (`render-wgpu`) instead of the platform's own widgets.
//!
//! `--gpu` is a modifier on a target, shared by `idealyst dev` and
//! `idealyst run`: `dev --macos --gpu`, `dev --ios --gpu`,
//! `run ios --gpu`. Bare `dev --gpu` means the desktop the CLI runs on.
//! A target the GPU renderer hasn't been verified on is refused with the
//! reason, never silently run natively.

use anyhow::{bail, Result};

/// A target as `--gpu` sees it. Kept separate from the dev and run
/// commands' own target enums so both ask the same question.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GpuTarget {
    /// The desktop the CLI runs on, through `host-winit`.
    Desktop,
    Ios,
    Android,
    /// Any target `--gpu` does not apply to (web, terminal, Roku, …),
    /// by its flag name.
    Other(&'static str),
}

/// Whether `target` can be built with the GPU renderer on this machine;
/// the error says why not.
pub fn check_gpu_target(target: GpuTarget) -> Result<()> {
    match target {
        GpuTarget::Desktop => {
            if cfg!(target_os = "macos") {
                Ok(())
            } else {
                bail!(
                    "`--gpu` on the desktop runs on macOS only for now: the GPU desktop host \
                     (host-winit) hasn't been verified on {}. Use the native target instead.",
                    std::env::consts::OS
                )
            }
        }
        // The phone shells (`host-ios-gpu`, `host-android-gpu`) build
        // for their device targets from any host the native target builds
        // from.
        GpuTarget::Ios | GpuTarget::Android => Ok(()),
        GpuTarget::Other(name) => bail!(
            "`--{name} --gpu` isn't a GPU target: `--gpu` runs on the desktop you're on \
             (`--macos` on a Mac), `--ios` and `--android`."
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The Mac desktop and the two phones take `--gpu`; every other
    /// target is refused with its reason rather than run natively.
    #[test]
    fn gpu_runs_on_the_mac_desktop_and_the_phones() {
        assert_eq!(check_gpu_target(GpuTarget::Desktop).is_ok(), cfg!(target_os = "macos"));
        assert!(check_gpu_target(GpuTarget::Ios).is_ok());
        assert!(check_gpu_target(GpuTarget::Android).is_ok());
        let web = check_gpu_target(GpuTarget::Other("web")).unwrap_err().to_string();
        assert!(web.contains("--web --gpu"), "{web}");
    }
}

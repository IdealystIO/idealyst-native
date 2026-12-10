//! The boot call a generated desktop or terminal wrapper makes.
//!
//! A wrapper boots the app through the same `idealyst::boot::<shell>::run`
//! an app's own `idealyst::entry!` reaches, so `cargo run` and
//! `idealyst dev` open the same window with the same settings. What stays
//! in the wrapper is dev-only: the catalog dump, the Robot bridge start,
//! the `dev` feature wiring.

use std::path::Path;

use crate::Target;

/// One of the `idealyst` facade's shells, by its feature and module name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shell {
    Terminal,
    Appkit,
    /// The `gpu` feature; its module is `boot::winit`.
    Gpu,
    Gtk,
    Win32,
}

impl Shell {
    /// The `idealyst` feature that selects this shell.
    pub fn feature(self) -> &'static str {
        match self {
            Shell::Terminal => "terminal",
            Shell::Appkit => "appkit",
            Shell::Gpu => "gpu",
            Shell::Gtk => "gtk",
            Shell::Win32 => "win32",
        }
    }

    /// The `idealyst::boot` module holding this shell's `run`.
    pub fn module(self) -> &'static str {
        match self {
            Shell::Gpu => "winit",
            other => other.feature(),
        }
    }
}

/// What the boot call is configured with: `idealyst::AppConfig`'s fields
/// a native shell reads.
#[derive(Clone, Debug, PartialEq)]
pub struct BootConfig<'a> {
    pub name: &'a str,
    pub bundle_id: &'a str,
    pub cell_size: Option<(f32, f32)>,
}

/// Rust source for the items a wrapper's `main.rs` needs to boot
/// `user_lib`'s app on `shell`: a `SceneExtensions` impl over the app's
/// `register_scene_extensions`, and `fn boot()`, which the wrapper's `main`
/// calls once its dev-only setup is done.
pub fn boot_items(user_lib: &str, shell: Shell, config: &BootConfig<'_>) -> String {
    let module = shell.module();
    let BootConfig { name, bundle_id, cell_size } = config;
    let cell_size = match cell_size {
        Some((w, h)) => format!("::std::option::Option::Some(({w:?}f32, {h:?}f32))"),
        None => "::std::option::Option::None".to_string(),
    };
    format!(
        r##"/// The app's scene-registry seam as a type, so `boot::run` can
/// monomorphize it against the shell's backend (what `entry!` generates).
struct AppExtensions;

impl ::idealyst::SceneExtensions for AppExtensions {{
    fn register<H>(registry: &mut ::idealyst::runtime_scene::Registry<H>)
    where
        H: ::idealyst::SceneHost,
    {{
        {user_lib}::register_scene_extensions(registry);
    }}
}}

/// Boot the app the way its own `idealyst::entry!` would.
fn boot() {{
    ::idealyst::boot::{module}::run::<AppExtensions, ::idealyst::runtime_vocabulary::AllBuiltins>(
        || {user_lib}::app(),
        ::idealyst::AppConfig {{
            name: {name:?},
            bundle_id: {bundle_id:?},
            mount_selector: "#app",
            cell_size: {cell_size},
        }},
    );
}}
"##,
    )
}

/// The terminal `cell_size` an app gets: the manifest's
/// `[package.metadata.idealyst.app] cell_size` when set, else `(8, 16)`
/// when `targets` names any platform besides `terminal` (the app is
/// authored in px), else `None` (1px = 1 cell).
///
/// The same rule `idealyst::entry!` applies, so an app lays out the same
/// whether the CLI or plain cargo built it. A project without a
/// `Cargo.toml` on disk (a synthetic manifest in a test) has no explicit
/// value.
pub fn default_cell_size(project_dir: &Path, targets: &[Target]) -> anyhow::Result<Option<(f32, f32)>> {
    let path = project_dir.join("Cargo.toml");
    let explicit = match std::fs::read_to_string(&path) {
        Ok(raw) => explicit_cell_size(&raw).map_err(|e| anyhow::anyhow!("{}: {e}", path.display()))?,
        Err(_) => None,
    };
    Ok(cell_size_rule(explicit, targets))
}

fn cell_size_rule(explicit: Option<(f32, f32)>, targets: &[Target]) -> Option<(f32, f32)> {
    explicit.or_else(|| targets.iter().any(|t| *t != Target::Terminal).then_some((8.0, 16.0)))
}

fn explicit_cell_size(raw: &str) -> Result<Option<(f32, f32)>, String> {
    let manifest: toml::Value = toml::from_str(raw).map_err(|e| e.to_string())?;
    let Some(value) = manifest
        .get("package")
        .and_then(|p| p.get("metadata"))
        .and_then(|m| m.get("idealyst"))
        .and_then(|i| i.get("app"))
        .and_then(|a| a.get("cell_size"))
    else {
        return Ok(None);
    };
    let number = |v: &toml::Value| v.as_float().map(|f| f as f32).or_else(|| v.as_integer().map(|i| i as f32));
    value
        .as_array()
        .filter(|a| a.len() == 2)
        .and_then(|a| Some((number(&a[0])?, number(&a[1])?)))
        .map(Some)
        .ok_or_else(|| {
            "package.metadata.idealyst.app.cell_size must be two numbers, e.g. cell_size = [8.0, 16.0]"
                .to_string()
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(body: &str) -> String {
        format!("[package]\nname = \"demo\"\n\n[package.metadata.idealyst.app]\n{body}\n")
    }

    /// Regression: the CLI's terminal wrapper ignored the manifest's
    /// `cell_size`, and `entry!` ignored `targets`; the same app laid out
    /// differently depending on which built it. Same cases as
    /// `idealyst-macros`' `regression_cell_size_default_follows_declared_targets`.
    #[test]
    fn regression_cell_size_follows_the_one_rule() {
        let tmp = tempfile::tempdir().unwrap();
        let get = |body: &str, targets: &[Target]| {
            std::fs::write(tmp.path().join("Cargo.toml"), manifest(body)).unwrap();
            default_cell_size(tmp.path(), targets).unwrap()
        };
        assert_eq!(get("", &[Target::Web, Target::Terminal]), Some((8.0, 16.0)));
        assert_eq!(get("", &[Target::Terminal]), None);
        assert_eq!(get("", &[]), None);
        assert_eq!(get("cell_size = [10, 20]", &[Target::Web]), Some((10.0, 20.0)));
        std::fs::write(tmp.path().join("Cargo.toml"), manifest("cell_size = [1]")).unwrap();
        assert!(default_cell_size(tmp.path(), &[]).is_err());
        // No manifest on disk: the targets decide.
        let empty = tempfile::tempdir().unwrap();
        assert_eq!(default_cell_size(empty.path(), &[Target::Ios]).unwrap(), Some((8.0, 16.0)));
    }

    #[test]
    fn boot_items_call_the_facade_shell_with_the_app_config() {
        let src = boot_items(
            "demo",
            Shell::Gpu,
            &BootConfig { name: "Demo \"App\"", bundle_id: "ai.example.demo", cell_size: Some((8.0, 16.0)) },
        );
        assert!(src.contains("::idealyst::boot::winit::run::<AppExtensions,"), "{src}");
        assert!(src.contains("demo::register_scene_extensions(registry)"), "{src}");
        assert!(src.contains("|| demo::app()"), "{src}");
        assert!(src.contains(r#"name: "Demo \"App\"","#), "names are escaped: {src}");
        assert!(src.contains("Some((8.0f32, 16.0f32))"), "{src}");
        if let Err(e) = syn::parse_str::<syn::File>(&src) {
            panic!("generated source must parse: {e}\n{src}");
        }
    }
}

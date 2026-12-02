//! Devcontainer configuration — the shared, non-interactive core.
//!
//! Both front-ends (the `idealyst configure devcontainer` CLI wizard and the
//! MCP `configure_project` tool, target `devcontainer`) build a [`ConfigureRequest`] and call
//! [`apply`]. [`read_state`] reports what's currently configured so a re-run
//! can preselect it.
//!
//! ## Ownership
//!
//! idealyst-managed sidecar services live *only* in
//! `.devcontainer/docker-compose.idealyst.yml` (owned by us, regenerated
//! wholesale). The user's `docker-compose.yml` is never parsed or rewritten.
//! `devcontainer.json` is touched at most once, to list the managed file in
//! its `dockerComposeFile` array. This is what guarantees we never disturb a
//! user's own `minio`/`database` service added under a different key — it
//! simply isn't in our file.

pub mod compose;
pub mod service;
pub mod services;
pub mod wiring;

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

pub use service::{registry, DevService, ServiceVariant};

/// One idealyst-managed service that is currently enabled.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EnabledService {
    /// Canonical service id (`"database"`, `"redis"`, `"minio"`).
    pub id: String,
    /// Chosen variant id, if the service has variants.
    pub variant: Option<String>,
}

/// What to do with a service in a [`ConfigureRequest`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// Turn the service on. If already configured, it's a safe no-op (the
    /// existing variant is kept) and a warning is reported.
    Enable,
    /// Reset the service to the given/default variant (a "blank" config),
    /// adding it if it wasn't present.
    Reconfigure,
    /// Remove the service.
    Remove,
}

/// A single service instruction.
#[derive(Clone, Debug)]
pub struct ServiceRequest {
    pub id: String,
    /// Variant to use for `Enable`/`Reconfigure`. `None` = the service's
    /// default variant.
    pub variant: Option<String>,
    pub action: Action,
}

/// A batch of service instructions to apply to a project's devcontainer.
#[derive(Clone, Debug, Default)]
pub struct ConfigureRequest {
    pub services: Vec<ServiceRequest>,
    /// Target a **named config** (`.devcontainer/<config>/devcontainer.json`,
    /// e.g. this repo's `arena`) instead of the default
    /// `.devcontainer/devcontainer.json`. The managed compose file is shared
    /// across configs (it stays at `.devcontainer/docker-compose.idealyst.yml`);
    /// only the `dockerComposeFile` reference is config-relative.
    pub config: Option<String>,
}

/// Snapshot of the current devcontainer configuration.
#[derive(Clone, Debug, Default)]
pub struct DevcontainerState {
    /// Whether the project has a `devcontainer.json` at all.
    pub exists: bool,
    /// Currently-enabled idealyst-managed services (for preselect).
    pub enabled: Vec<EnabledService>,
}

/// What `apply` changed — printed by the CLI, JSON-serialized by the MCP tool.
#[derive(Clone, Debug, Default)]
pub struct ConfigureReport {
    pub added: Vec<String>,
    pub removed: Vec<String>,
    pub reconfigured: Vec<String>,
    pub unchanged: Vec<String>,
    /// Non-fatal notices (e.g. "minio already configured — no-op").
    pub warnings: Vec<String>,
    /// Files created or modified.
    pub wrote: Vec<PathBuf>,
}

/// Read the current devcontainer configuration for the project at `dir`.
/// `config` targets a named config's `devcontainer.json` for the `exists`
/// check; the enabled-service set is shared across configs.
pub fn read_state(dir: &Path, config: Option<&str>) -> Result<DevcontainerState> {
    Ok(DevcontainerState {
        exists: wiring::exists(dir, config),
        enabled: compose::read_enabled(dir)?,
    })
}

/// Apply a batch of service instructions, (re)generating the managed compose
/// file and wiring the devcontainer. Always ensures a base devcontainer
/// exists (this is how a project gets "initialized").
pub fn apply(dir: &Path, req: &ConfigureRequest) -> Result<ConfigureReport> {
    let mut report = ConfigureReport::default();
    let config = req.config.as_deref();

    let before = compose::read_enabled(dir)?;
    // Read the idealyst-owned devcontainer.json keys BEFORE the managed file
    // is rewritten/deleted — it's where that record lives.
    let managed_wiring_before = compose::read_managed_wiring(dir)?;
    let (after, warnings) = resolve(&before, &req.services)?;
    report.warnings = warnings;
    diff(&before, &after, &mut report);

    let project_name = project_name(dir);

    // Always initialize a base devcontainer (no-op if one exists; errors on a
    // missing NAMED config — those are hand-authored, not scaffolded).
    report.wrote.extend(wiring::ensure_base(dir, config, &project_name)?);

    // The app service key must be read AFTER a potential scaffold (which
    // creates it as `dev`).
    let app_service = wiring::app_service(dir, config);

    // Validate compose-compatibility (and add the managed reference) before
    // touching features/lifecycle, so a non-compose devcontainer errors out
    // with nothing modified.
    if !after.is_empty() {
        report.wrote.extend(wiring::add_reference(dir, config)?);
    }

    // Sync devcontainer.json `features` + keyed `postCreateCommand` entries
    // contributed by the resulting set (registry order, like `render`).
    let ctx = service::Ctx { app_service: app_service.clone() };
    let mut desired_features = Vec::new();
    let mut desired_post_create = Vec::new();
    for svc in registry() {
        let Some(en) = after.iter().find(|e| e.id == svc.id()) else {
            continue;
        };
        let variant = en.variant.as_deref().or_else(|| svc.default_variant());
        let frag = svc.fragment(variant, &ctx);
        desired_features.extend(frag.features);
        desired_post_create.extend(frag.post_create);
    }
    let (wrote, managed_wiring) = wiring::sync_tooling(
        dir,
        config,
        &desired_features,
        &desired_post_create,
        &managed_wiring_before,
    )?;
    report.wrote.extend(wrote);

    // The dev session's page stream, when `dev.toml` pins its port: a
    // full-stack page whose server does not proxy the stream same-origin
    // reaches it on that port, which a container only exposes if it is
    // forwarded.
    report.wrote.extend(wiring::sync_stream_port(dir, config, read_stream_port(dir)?)?);
    // The Robot relay's bridge, when `dev.toml` pins it: an MCP server on
    // the host drives the app in the container through it.
    report.wrote.extend(wiring::sync_robot_port(dir, config, read_robot_port(dir)?)?);
    // The session's control endpoint and event stream, when `dev.toml` pins
    // them: an MCP server on the host finds the session through the
    // project's `.idealyst/dev-session.json` and drives it through these.
    report.wrote.extend(wiring::sync_session_ports(
        dir,
        config,
        read_dev_port(dir, "control_port")?,
        read_dev_port(dir, "events_port")?,
    )?);

    if after.is_empty() {
        // Tear down: drop the managed file + its reference, keep the base.
        let managed = compose::managed_path(dir);
        if managed.exists() {
            std::fs::remove_file(&managed)
                .with_context(|| format!("remove {}", managed.display()))?;
            report.wrote.push(managed);
        }
        report.wrote.extend(wiring::remove_reference(dir, config)?);
    } else {
        let text = compose::render(&after, &app_service, &managed_wiring);
        let managed = compose::managed_path(dir);
        std::fs::write(&managed, text)
            .with_context(|| format!("write {}", managed.display()))?;
        report.wrote.push(managed);
    }

    dedup(&mut report.wrote);
    Ok(report)
}

/// `stream_port` from the project's `dev.toml`, if it sets one.
///
/// The dev session binds its page stream there (see `idealyst dev
/// --stream-port`) instead of a random loopback port, so that a
/// devcontainer can forward it.
pub fn read_stream_port(dir: &Path) -> Result<Option<u16>> {
    read_dev_port(dir, "stream_port")
}

/// `robot_port` from the project's `dev.toml`, if it sets one: the dev
/// session's Robot relay bridge (see `idealyst dev --robot-port`).
pub fn read_robot_port(dir: &Path) -> Result<Option<u16>> {
    read_dev_port(dir, "robot_port")
}

/// A port number `key` in the project's `dev.toml`, if it sets one.
fn read_dev_port(dir: &Path, key: &str) -> Result<Option<u16>> {
    let path = dir.join("dev.toml");
    if !path.is_file() {
        return Ok(None);
    }
    let text = std::fs::read_to_string(&path).with_context(|| format!("read {}", path.display()))?;
    let value: toml::Value =
        toml::from_str(&text).with_context(|| format!("parse {}", path.display()))?;
    match value.get(key) {
        None => Ok(None),
        Some(toml::Value::Integer(n)) => u16::try_from(*n)
            .map(Some)
            .with_context(|| format!("{}: {key} {n} is not a port", path.display())),
        Some(other) => anyhow::bail!("{}: {key} must be a port number, not {other}", path.display()),
    }
}

/// Fold the requests onto the current set, producing the resulting enabled
/// set + any warnings. Errors on an unknown service id or invalid variant.
fn resolve(
    before: &[EnabledService],
    requests: &[ServiceRequest],
) -> Result<(Vec<EnabledService>, Vec<String>)> {
    let mut set = before.to_vec();
    let mut warnings = Vec::new();

    for r in requests {
        let svc = service::find(&r.id).with_context(|| {
            format!(
                "unknown service {:?}; known services: {}",
                r.id,
                registry()
                    .iter()
                    .map(|s| s.id())
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        })?;
        if !svc.accepts_variant(r.variant.as_deref()) {
            anyhow::bail!(
                "service {:?} has no variant {:?}; valid variants: {}",
                r.id,
                r.variant,
                svc.variants()
                    .iter()
                    .map(|v| v.id)
                    .collect::<Vec<_>>()
                    .join(", ")
            );
        }
        let pos = set.iter().position(|e| e.id == r.id);
        match r.action {
            Action::Enable => match pos {
                Some(_) => warnings.push(format!(
                    "{} already configured — no-op (use reconfigure to reset, remove to drop)",
                    r.id
                )),
                None => set.push(EnabledService {
                    id: r.id.clone(),
                    variant: normalize_variant(&*svc, r.variant.as_deref()),
                }),
            },
            Action::Reconfigure => {
                let variant = normalize_variant(&*svc, r.variant.as_deref());
                match pos {
                    Some(i) => set[i].variant = variant,
                    None => set.push(EnabledService { id: r.id.clone(), variant }),
                }
            }
            Action::Remove => match pos {
                Some(i) => {
                    set.remove(i);
                }
                None => warnings.push(format!("{} is not configured — nothing to remove", r.id)),
            },
        }
    }
    Ok((set, warnings))
}

/// Resolve a requested variant to a stored variant: an explicit choice is
/// kept; `None` stores the default explicitly for variant-bearing services
/// (so the file records what was chosen), or `None` for variantless ones.
fn normalize_variant(svc: &dyn DevService, requested: Option<&str>) -> Option<String> {
    match requested {
        Some(v) => Some(v.to_string()),
        None => svc.default_variant().map(String::from),
    }
}

/// Populate the report's diff buckets by comparing before/after sets.
fn diff(before: &[EnabledService], after: &[EnabledService], report: &mut ConfigureReport) {
    for a in after {
        match before.iter().find(|b| b.id == a.id) {
            None => report.added.push(a.id.clone()),
            Some(b) if b.variant != a.variant => report.reconfigured.push(a.id.clone()),
            Some(_) => report.unchanged.push(a.id.clone()),
        }
    }
    for b in before {
        if !after.iter().any(|a| a.id == b.id) {
            report.removed.push(b.id.clone());
        }
    }
}

/// Best-effort project name from the directory basename, for the scaffolded
/// devcontainer's `name` / workspace folder. Falls back to `"app"`.
fn project_name(dir: &Path) -> String {
    let canon = dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
    canon
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|s| !s.is_empty() && *s != "." && *s != "..")
        .unwrap_or("app")
        .to_string()
}

fn dedup(paths: &mut Vec<PathBuf>) {
    let mut seen = std::collections::HashSet::new();
    paths.retain(|p| seen.insert(p.clone()));
}

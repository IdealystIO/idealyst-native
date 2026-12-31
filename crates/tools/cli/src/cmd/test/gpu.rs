//! One native wrapper build, one direct Robot bridge per active worker.
use super::stop;
use super::rounds;
use super::*;
use build_ios::write_if_changed;
use dev_events::test_run::TestStage;
use std::fs;

pub(super) fn sizes(
    args: &Args,
    matrix: Option<&matrix::Matrix>,
    one_off: bool,
) -> Result<Vec<Size>> {
    anyhow::ensure!(
        cfg!(any(target_os = "linux", target_os = "macos")),
        "--gpu requires Linux or macOS"
    );
    let mut sizes = Vec::new();
    if let Some(matrix) = matrix.filter(|_| !one_off) {
        for name in &args.devices {
            anyhow::ensure!(
                matrix
                    .classes
                    .iter()
                    .any(|(c, s)| c == name && s.contains_key("web")),
                "--gpu needs a web size for class {name}"
            );
        }
        for (class, specs) in &matrix.classes {
            if !args.devices.is_empty() && !args.devices.contains(class) {
                continue;
            }
            let Some(spec) = specs.get("web") else {
                continue;
            };
            // Only geometry is shared with the web plan. Never probe an installed browser.
            let geometry = match spec.split_once(':') {
                Some((engine, rest)) => {
                    anyhow::ensure!(
                        engines::Engine::parse(engine.trim()).is_some(),
                        "unknown web engine {engine}"
                    );
                    rest.trim()
                }
                None => spec.trim(),
            };
            let mut one = args.clone();
            if let Ok((w, h)) = parse_viewport(geometry) {
                one.viewport = vec![format!("{w}x{h}")];
            } else {
                one.device = vec![geometry.to_owned()];
            }
            let mut size = plan_launches(&one, "web")?.remove(0).sizes.remove(0);
            size.class = Some(class.clone());
            sizes.push(size);
        }
    } else {
        anyhow::ensure!(
            args.devices.is_empty(),
            "--devices needs a matrix without one-off sizes"
        );
        sizes = plan_launches(args, "web")?.remove(0).sizes;
    }
    anyhow::ensure!(
        !sizes.is_empty(),
        "--gpu needs a web matrix size or --viewport WxH"
    );
    for size in &mut sizes {
        let (w, h) = size.viewport.unwrap();
        anyhow::ensure!(w > 0 && h > 0, "GPU dimensions must be positive");
        let name = size
            .class
            .as_deref()
            .or(size.device.as_deref())
            .unwrap_or("viewport");
        size.label = format!("{name} on gpu ({w}x{h}, {})", platform(size));
    }
    Ok(sizes)
}

/// The platform a size's GPU worker reports.
pub(super) fn platform(size: &Size) -> &'static str {
    if matches!(size.class.as_deref(), Some("phone" | "tablet"))
        || size.emulation.as_ref().is_some_and(|e| e.touch)
    {
        "android"
    } else {
        std::env::consts::OS
    }
}

fn build(report: &Report, dir: &Path) -> Result<PathBuf> {
    let app = build_ios::parse_manifest(dir)?;
    let source = crate::framework_source::resolve(dir)?;
    let root = crate::framework_source::cli_target_root(&source, dir, None);
    let wrapper = root.join("idealyst").join(&app.name).join("gpu-test");
    let target = root.join("idealyst-gpu-test");
    build_ios::retention::protect(&wrapper, true)?;
    build_ios::retention::protect(&target, true)?;
    fs::create_dir_all(wrapper.join("src"))?;
    fs::create_dir_all(wrapper.join(".cargo"))?;
    let host = source.dep("crates/gpu-backend/host/winit", &["headless-robot"]);
    let picker = source.dep("crates/sdk/client/file-picker", &["robot-controls"]);
    let name = &app.name;
    let bin = format!("{name}-gpu-test");
    write_if_changed(
        &wrapper.join("Cargo.toml"),
        &format!(
            r#"[workspace]
[package]
name = "{bin}"
edition = "2021"

[dependencies]
app = {{ package = "{name}", path = {dir:?} }}
host-winit = {host}
file-picker = {picker}
{patch}
"#,
            patch = source.patch_block()
        ),
    )?;
    write_if_changed(
        &wrapper.join(".cargo/config.toml"),
        &build_ios::registry_config_block(),
    )?;
    write_if_changed(
        &wrapper.join("src/main.rs"),
        r#"fn main() -> Result<(), String> {
    file_picker::register_robot_controls();
    host_winit::headless::run(app::register_scene_extensions, || app::app())
}
"#,
    )?;
    build_ios::seed_wrapper_lockfile(&wrapper, dir)?;
    note!("building {bin}…");
    let status = report.status_watched(
        Command::new("cargo").current_dir(&wrapper).args(["build", "--target-dir"]).arg(&target),
        "cargo",
        stop::global(),
    )?;
    anyhow::ensure!(status.success(), "building {bin} failed");
    build_ios::record_resolved_lock(&wrapper)?;
    Ok(target.join("debug").join(bin))
}

pub(super) fn run(cx: &JobCtx, sizes: &[Size], port: u16) -> Result<Vec<RunResult>> {
    let plans: Vec<_> = sizes
        .iter()
        .map(|s| {
            planned_tests(
                &rounds::narrowed(cx.tests, s.picked.as_deref()),
                platform(s),
                cx.args.filter.as_deref(),
                &cx.args.suites,
            )
            .0
        })
        .collect();
    let report = cx.report;
    let bin = {
        let stage = report.stage(TestStage::BuildApp, Some("gpu"), None);
        let bin = build(report, cx.dir)?;
        stage.done();
        bin
    };
    let mut pool: Vec<_> = (0..cx.args.workers)
        .map(|i| (i, Kill(Vec::new())))
        .collect();
    let workers_alive: Vec<_> =
        pool.iter().map(|(i, _)| report.worker_scope(workers::worker_name("gpu", *i))).collect();
    let mut results = workers::run_matrix(
        report,
        "gpu",
        &mut pool,
        sizes,
        &plans.iter().collect::<Vec<_>>(),
        cx.test_bin,
        &cx.suite.dir,
        "gpu",
        None,
        stop::global(),
        |(index, child), size| {
            let index = *index;
            let port = if index == 0 {
                port
            } else {
                cx.worker_ports[index - 1]
            };
            *child = Kill(Vec::new());
            let ready = bin.with_extension(format!("{}-{index}.ready", std::process::id()));
            if ready.exists() {
                fs::remove_file(&ready)?;
            }
            let env = workers::for_worker(cx.env_template, index);
            let runner = runner_env(None, false, size.engine, platform(size));
            let mut cmd = Command::new(&bin);
            cmd.current_dir(cx.dir)
                .envs(suite_env(size, port, &env))
                .envs(runner.iter().cloned())
                .env("IDEALYST_GPU_READY", &ready)
                .env("IDEALYST_TEST_DRIVER", "1");
            stop::global().isolate(&mut cmd);
            child.0.push(report.spawn(own_group(&mut cmd), "app")?);
            stop::global().hold(child.0[0].id());
            let started = Instant::now();
            let bridge = loop {
                stop::global().check()?;
                if let Some(status) = child.0[0].try_wait()? {
                    anyhow::bail!("GPU worker {index} exited during startup: {status}");
                }
                if let Ok(value) = fs::read_to_string(&ready) {
                    if let Ok(port) = value.parse::<u16>() {
                        fs::remove_file(&ready)?;
                        break SocketAddr::from(([127, 0, 0, 1], port));
                    }
                }
                anyhow::ensure!(
                    started.elapsed() < Duration::from_secs(60),
                    "GPU worker {index} did not start"
                );
                std::thread::sleep(Duration::from_millis(10));
            };
            wait_until_ready(bridge, Duration::from_secs(10), stop::global())?;
            Ok(workers::Endpoint {
                index,
                port,
                env,
                runner,
                bridge,
            })
        },
    );
    drop(pool);
    drop(workers_alive);
    for ((result, plan), size) in results.iter_mut().zip(plans).zip(sizes) {
        // A rerun whose tests left the suite has nothing to run either.
        if plan.is_empty() && size.picked.is_none() {
            result.outcome = Outcome::Skipped(format!("no matching tests for {}", platform(size)));
        }
        report.column_finished(result);
    }
    Ok(results)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gpu_matrix_uses_touch_for_plain_phone_and_tablet_sizes_without_browsers() {
        let args = Args::try_parse_from(["test", "--gpu", "--workers", "3"]).unwrap();
        let project = matrix::parse(
            r#"[package.metadata.idealyst.test.devices]
phone = { web = "390x844" }
tablet = { web = "webkit:820x1180" }
desktop = { web = "1440x900" }"#,
        )
        .unwrap();
        let rows = sizes(&args, project.matrix.as_ref(), false).unwrap();
        assert_eq!(
            rows.iter()
                .map(|s| s.viewport.unwrap().0)
                .collect::<Vec<_>>(),
            [390, 820, 1440]
        );
        assert_eq!(
            rows.iter().map(platform).collect::<Vec<_>>(),
            ["android", "android", std::env::consts::OS]
        );
        assert!(Args::try_parse_from(["test", "--gpu", "--attach"]).is_err());
    }
}

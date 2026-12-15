//! Exercise the CLI entry point independently of a globally installed server.
use std::process::Command;

#[test]
fn design_install_registers_the_direct_command() {
    let project = tempfile::tempdir().unwrap();
    let status = Command::new(env!("CARGO_BIN_EXE_idealyst"))
        .args(["mcp", "install", "--design"])
        .current_dir(project.path())
        .status()
        .unwrap();
    assert!(status.success());
    let config: serde_json::Value =
        serde_json::from_slice(&std::fs::read(project.path().join(".mcp.json")).unwrap()).unwrap();
    assert_eq!(
        config["mcpServers"]["idealyst-design"],
        serde_json::json!({"command":"design-mcp","args":[]})
    );
    assert_eq!(
        config["mcpServers"]["idealyst"]["args"],
        serde_json::json!(["mcp"])
    );
}

#[cfg(unix)]
#[test]
fn design_forwards_arguments_stdio_and_exit_status() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("design-mcp");
    std::fs::write(&bin, "#!/bin/sh\nprintf '%s\\n' \"$@\"\nexit 17\n").unwrap();
    std::fs::set_permissions(bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_idealyst"))
        .env("PATH", dir.path())
        .args(["mcp", "design", "--project", "team app", "--help"])
        .output()
        .unwrap();
    assert_eq!(
        output.status.code(),
        Some(17),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(output.stdout, b"--project\nteam app\n--help\n");
    assert!(String::from_utf8_lossy(&output.stderr).contains("moved to design-mcp"));
}

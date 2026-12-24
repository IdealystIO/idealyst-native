//! Through the harness itself: with only another project's app running, a
//! test fails saying which project it looked for, and never connects to that
//! app. A binary of its own: it sets `HOME` and the harness decides once per
//! process.

use std::io::ErrorKind;
use std::net::TcpListener;

#[test]
fn regression_bare_cargo_test_never_attaches_to_a_foreign_app() {
    let home = std::env::temp_dir().join(format!("robot-test-foreign-home-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    let apps = home.join(".idealyst").join("apps");
    std::fs::create_dir_all(&apps).unwrap();
    let foreign = TcpListener::bind("127.0.0.1:0").unwrap();
    foreign.set_nonblocking(true).unwrap();
    let reg = serde_json::json!({
        "port": foreign.local_addr().unwrap().port(),
        "project_root": home.join("foreign"),
    });
    std::fs::write(apps.join("foreign.json"), reg.to_string()).unwrap();
    std::env::set_var("HOME", &home);
    std::env::remove_var("IDEALYST_ROBOT_BRIDGE");

    let failure = std::panic::catch_unwind(|| {
        robot_test::__acquire("drives_the_app");
    })
    .expect_err("no app of this project is running");
    let why = failure.downcast_ref::<String>().expect("a message");
    assert!(why.contains(env!("CARGO_PKG_NAME")), "names the project looked for: {why}");
    assert!(why.contains("no running app"), "{why}");
    assert_eq!(foreign.accept().map(|_| ()).unwrap_err().kind(), ErrorKind::WouldBlock, "never connected to");
    let _ = std::fs::remove_dir_all(&home);
}

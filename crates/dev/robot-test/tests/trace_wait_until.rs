//! `App::wait_until` under `IDEALYST_ROBOT_TRACE`: a suite's own wait is
//! written like a locator's — its polls and the calls it makes carry its
//! description and attempt — so its time is not lost in `host_ms`. Its
//! own binary: the tracer and the harness's connection are decided once
//! per process, from the environment set below.

use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpListener};

/// A bridge that answers `ping` and nothing else.
fn spawn_mock() -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            std::thread::spawn(move || {
                let mut writer = stream.try_clone().unwrap();
                for line in BufReader::new(stream).lines() {
                    let Ok(line) = line else { break };
                    let req: Value = serde_json::from_str(&line).unwrap();
                    let id = req["id"].clone();
                    let reply = match req["cmd"].as_str().unwrap() {
                        "ping" => json!({ "id": id, "ok": "pong" }),
                        other => json!({ "id": id, "err": format!("unknown verb {other}") }),
                    };
                    let mut out = reply.to_string();
                    out.push('\n');
                    if writer.write_all(out.as_bytes()).is_err() {
                        break;
                    }
                }
            });
        }
    });
    addr
}

#[test]
fn regression_a_suites_own_wait_is_traced_under_its_description() {
    let dir = std::env::temp_dir().join(format!("robot-trace-wait-until-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::env::set_var("IDEALYST_ROBOT_BRIDGE", spawn_mock().to_string());
    std::env::set_var(robot_test::trace::TRACE_ENV, &dir);

    let robot_test::Acquire::Ready(mut app) = robot_test::__acquire("traced") else {
        panic!("the mock bridge was not reachable");
    };
    let mut looks = 0;
    app.wait_until("the stored rule", |app| {
        looks += 1;
        app.call("ping", json!({}));
        if looks < 3 { Err("not stored yet".into()) } else { Ok(()) }
    });
    drop(app);

    let file = dir.join(robot_test::trace::file_name("regression_a_suites_own_wait_is_traced_under_its_description"));
    let text = std::fs::read_to_string(&file).unwrap_or_else(|e| panic!("{}: {e}", file.display()));
    let lines: Vec<Value> = text.lines().map(|l| serde_json::from_str(l).unwrap()).collect();

    let pings: Vec<&Value> = lines.iter().filter(|l| l["call"] == "ping" && l.get("wait").is_some()).collect();
    assert_eq!(pings.len(), 3, "{text}");
    for (n, ping) in pings.iter().enumerate() {
        assert_eq!(ping["wait"], "the stored rule", "{text}");
        assert_eq!(ping["attempt"], n as u64 + 1, "{text}");
    }
    let polls: Vec<&Value> = lines.iter().filter(|l| l["sleep"] == "poll").collect();
    assert_eq!(polls.len(), 2, "{text}");
    assert!(polls.iter().all(|p| p["wait"] == "the stored rule" && p["after"] == "not_yet"), "{text}");

    let summary = &lines.last().unwrap()["summary"];
    assert_eq!(summary["retries"], 2, "{text}");
    assert!(summary["poll_ms"].as_f64().unwrap() >= 100.0, "the sleeps are polls, not host time: {text}");
    let _ = std::fs::remove_dir_all(&dir);
}

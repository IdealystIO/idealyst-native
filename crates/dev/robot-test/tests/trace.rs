//! `IDEALYST_ROBOT_TRACE`: a test run through the harness writes one line
//! per bridge call and per poll sleep to `<dir>/<test>.jsonl`, tags the
//! calls a waiting assertion retried, and ends the file with the test's
//! summary. Its own binary: the tracer and the harness's connection are
//! decided once per process, from the environment set below.

use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpListener};

/// A bridge whose `late` element answers busy, then missing, then found —
/// so `assert_visible` makes three looks with a poll after each miss.
fn spawn_mock() -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            std::thread::spawn(move || {
                let mut looks = 0;
                let mut writer = stream.try_clone().unwrap();
                for line in BufReader::new(stream).lines() {
                    let Ok(line) = line else { break };
                    let req: Value = serde_json::from_str(&line).unwrap();
                    let id = req["id"].clone();
                    let reply = match req["cmd"].as_str().unwrap() {
                        "ping" => json!({ "id": id, "ok": "pong" }),
                        "find_element" if req["args"]["test_id"] == "late" => {
                            looks += 1;
                            match looks {
                                1 => json!({ "id": id, "err": "app response timed out: the relay waited 1 ms" }),
                                2 => json!({ "id": id, "ok": null }),
                                _ => json!({ "id": id, "ok": { "id": 5, "visible": true } }),
                            }
                        }
                        "call_function" => json!({ "id": id, "err": "no function named that" }),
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
fn the_trace_records_each_call_its_retries_and_a_summary() {
    let dir = std::env::temp_dir().join(format!("robot-trace-it-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::env::set_var("IDEALYST_ROBOT_BRIDGE", spawn_mock().to_string());
    std::env::set_var(robot_test::trace::TRACE_ENV, &dir);

    let robot_test::Acquire::Ready(mut app) = robot_test::__acquire("traced") else {
        panic!("the mock bridge was not reachable");
    };
    app.test_id("late").assert_visible();
    app.call("ping", json!({}));
    drop(app);

    // libtest names the test's thread after it; that names the file.
    let file = dir.join(robot_test::trace::file_name("the_trace_records_each_call_its_retries_and_a_summary"));
    let text = std::fs::read_to_string(&file).unwrap_or_else(|e| panic!("{}: {e}", file.display()));
    let lines: Vec<Value> = text.lines().map(|l| serde_json::from_str(l).unwrap()).collect();

    let looks: Vec<&Value> = lines.iter().filter(|l| l["call"] == "find_element").collect();
    assert_eq!(looks.len(), 3, "{text}");
    for (n, look) in looks.iter().enumerate() {
        assert_eq!(look["wait"], "test_id(\"late\").assert_visible()", "{text}");
        assert_eq!(look["attempt"], n as u64 + 1, "{text}");
        assert!(look["rt_ms"].as_f64().is_some(), "{text}");
    }
    assert_eq!(looks[0]["outcome"], "busy", "{text}");
    assert_eq!(looks[2]["outcome"], "ok", "{text}");

    let polls: Vec<&Value> = lines.iter().filter(|l| l["sleep"] == "poll").collect();
    assert_eq!(polls.iter().map(|p| p["after"].as_str().unwrap()).collect::<Vec<_>>(), ["busy", "not_yet"], "{text}");
    assert!(polls.iter().all(|p| p["ms"].as_f64().unwrap() >= 50.0), "{text}");

    // A call outside any wait carries no wait.
    let ping = lines.iter().rfind(|l| l["call"] == "ping").expect("the ping is traced");
    assert!(ping.get("wait").is_none(), "{text}");

    let summary = &lines.last().unwrap()["summary"];
    assert_eq!(summary["test"], "the_trace_records_each_call_its_retries_and_a_summary", "{text}");
    assert_eq!(summary["outcome"], "passed", "{text}");
    assert_eq!(summary["retries"], 2, "{text}");
    assert!(summary["poll_ms"].as_f64().unwrap() >= 100.0, "{text}");
    let total = summary["total_ms"].as_f64().unwrap();
    let parts = ["round_trip_ms", "poll_ms", "hold_ms", "other_sleep_ms", "host_ms"]
        .iter()
        .map(|k| summary[k].as_f64().unwrap())
        .sum::<f64>();
    assert!((total - parts).abs() < 0.01, "the parts add up to the total: {text}");

    let read = robot_test::trace::read_summaries(&dir);
    assert_eq!(read.len(), 1);
    assert_eq!(read[0].calls, summary["calls"].as_u64().unwrap());
    let _ = std::fs::remove_dir_all(&dir);
}

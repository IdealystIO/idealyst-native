//! Exercise the TCP bridge used by MCP and robot-test against a mounted
//! GPU scene. Layout and pointer delivery run without a window or adapter.

#![cfg(feature = "robot")]

use std::cell::Cell;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpStream;
use std::rc::Rc;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use render_wgpu::{Host, NativeSkin};
use runtime_shared::robot::bridge::start_on_port;
use runtime_shared::{ColorScheme, Platform, ViewportSize};
use serde_json::{json, Value};

fn host() -> Host {
    host_mock::pump::install_scheduler();
    let mut host = Host::new(
        Rc::new(NativeSkin::new(Platform::MacOs)),
        ColorScheme::Light,
    );
    runtime_shared::set_viewport_size(ViewportSize::new(200.0, 120.0));
    host.set_viewport(200.0, 120.0);
    host
}

fn request(host: &mut Host, cmd: &str, args: Value) -> Value {
    request_with(host, cmd, args, true)
}

/// [`request`] with `frames: false`: the loop never lays out, as a window
/// the OS reports covered draws no frame.
fn request_with(host: &mut Host, cmd: &str, args: Value, frames: bool) -> Value {
    let (bridge, port) = start_on_port(0).expect("bind Robot bridge");
    let mut socket = TcpStream::connect(("127.0.0.1", port)).expect("connect waiting client");
    socket
        .set_read_timeout(Some(Duration::from_secs(6)))
        .unwrap();
    writeln!(socket, "{}", json!({"id": 1, "cmd": cmd, "args": args})).unwrap();

    let (reply_tx, reply_rx) = mpsc::channel();
    std::thread::scope(|scope| {
        scope.spawn(move || {
            let mut line = String::new();
            let result = BufReader::new(socket).read_line(&mut line).map(|_| line);
            let _ = reply_tx.send(result);
        });

        // Match the headless robot-test host's event loop: run timers, deliver
        // injected input, lay out, and dispatch pending bridge commands.
        let deadline = Instant::now() + Duration::from_secs(6);
        while Instant::now() < deadline {
            host_mock::pump::pump_timers();
            host.pump_injected_input();
            if frames {
                render_wgpu::lay_out(host.backend(), [200.0, 120.0]);
            }
            bridge.poll();
            match reply_rx.recv_timeout(Duration::from_millis(4)) {
                Ok(reply) => {
                    // A native tap queues input. The host delivers it on its
                    // next turn, even when it has no frame to draw.
                    host.pump_injected_input();
                    let reply: Value =
                        serde_json::from_str(&reply.expect("read Robot reply")).unwrap();
                    assert_eq!(reply["id"], 1, "{cmd}: {reply}");
                    assert!(reply.get("err").is_none(), "{cmd}: {reply}");
                    return reply.get("ok").expect("Robot success payload").clone();
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
        panic!("{cmd}: timed out waiting for Robot reply");
    })
}

fn find(host: &mut Host, test_id: &str) -> Value {
    request(host, "find_element", json!({"test_id": test_id}))
}

#[test]
fn regression_robot_drives_a_gpu_app_through_the_shared_bridge() {
    let mut host = host();
    let presses = Rc::new(Cell::new(0));
    let p = presses.clone();
    let _app = render_wgpu::newcore::start(
        host.backend().clone(),
        |_| {},
        move || {
            runtime_vocabulary::view()
                .child(
                    runtime_vocabulary::pressable(move || p.set(p.get() + 1))
                        .test_id("go")
                        .build(),
                )
                .build()
        },
    );

    let found = find(&mut host, "go");
    assert!(
        found["id"].is_number(),
        "the bridge sees the mounted pressable: {found}"
    );

    request(&mut host, "click", json!({"element_id": found["id"]}));
    assert_eq!(
        presses.get(),
        1,
        "a Robot click reaches the author's handler"
    );
}

/// REGRESSION #3510: on the macOS GPU host, an error panel's text set after
/// a failed load showed in `screenshot` but `get_snapshot` and
/// `find_element` gave it zero size. Robot geometry came from the last
/// layout, and the shell lays out only when it draws a frame, which a
/// covered window never does; the screenshot draws offscreen. The text
/// here appears after the last frame, and the Robot is asked with no frame
/// since: it must answer from the current tree.
#[test]
fn regression_3510_text_set_after_the_last_frame_has_its_laid_out_size() {
    let mut host = host();
    let slot = Rc::new(Cell::new(None));
    let set_slot = slot.clone();
    let _app = render_wgpu::newcore::start(
        host.backend().clone(),
        |_| {},
        move || {
            // Created in the app's world, where its writes are flushed.
            let message = runtime_world::signal(String::new());
            set_slot.set(Some(message));
            // A row: the text is as wide as what it says.
            runtime_vocabulary::view()
                .test_id("panel")
                .style(runtime_shared::StyleRules {
                    flex_direction: Some(runtime_shared::FlexDirection::Row),
                    ..Default::default()
                })
                .child(runtime_vocabulary::text().content(move || message.get()).test_id("error").build())
                .build()
        },
    );
    let message = slot.get().expect("the app ran");
    // Laid out by a frame while the text is empty.
    let error = find(&mut host, "error");
    let empty = request(&mut host, "get_frame", json!({"element_id": error["id"]}));
    assert_eq!(empty["width"].as_f64(), Some(0.0), "an empty text has no width: {empty}");

    // The load fails; the window draws no frame from here on.
    // As the load's continuation does: write, then flush into the scene.
    message.set("Could not open /missing/file.html".to_string());
    render_wgpu::newcore::schedule_flush();
    let frame = request_with(&mut host, "get_frame", json!({"element_id": error["id"]}), false);
    assert!(
        frame["width"].as_f64().unwrap() > 0.0 && frame["height"].as_f64().unwrap() > 0.0,
        "the text's real size without a frame: {frame}"
    );
    let snapshot = request_with(&mut host, "get_snapshot", json!({}), false);
    assert!(snapshot.to_string().contains("Could not open"), "{snapshot}");
}

/// #3509: the Robot could not resize a GPU app's window: the engine had no
/// `resize_window`, so `set_viewport` was unsupported on every GPU host.
/// It now runs the shell's window resize hook with the logical size, and
/// the hook's refusal is the verb's error; a shell with no hook (headless)
/// still answers unsupported.
#[test]
fn robot_set_viewport_resizes_through_the_shells_window_hook() {
    use runtime_vocabulary::robot::bridge::invoke_command;
    let host = host();
    let _app = render_wgpu::newcore::start(host.backend().clone(), |_| {}, || {
        runtime_vocabulary::view().test_id("root").build()
    });
    let size = |w: f64, h: f64| json!({"width": w, "height": h});
    let err = invoke_command("set_viewport", &size(300.0, 200.0)).unwrap_err();
    assert!(err.contains("unsupported"), "{err}");

    let asked = Rc::new(std::cell::RefCell::new(Vec::new()));
    let seen = asked.clone();
    host.set_window_resize_hook(move |w, h| {
        seen.borrow_mut().push((w, h));
        if w > 1000.0 {
            Err("the window is maximized".into())
        } else {
            Ok(())
        }
    });
    assert_eq!(invoke_command("set_viewport", &size(300.0, 200.0)).as_deref(), Ok("\"ok\""));
    assert_eq!(*asked.borrow(), [(300.0, 200.0)]);
    let err = invoke_command("set_viewport", &size(2000.0, 200.0)).unwrap_err();
    assert!(err.ends_with("the window is maximized"), "{err}");
}

/// Bug (#940): `find_element` reported `focused: false` for a GPU text
/// input, even right after the Robot's own `focus`. The backend had no
/// text-input handle (so `focus` did nothing) and no `is_focused` answer.
#[test]
fn regression_robot_focus_on_a_gpu_text_input_reads_back_focused() {
    let mut host = host();
    let _app = render_wgpu::newcore::start(
        host.backend().clone(),
        |_| {},
        || {
            runtime_vocabulary::view()
                .child(runtime_vocabulary::text_input().test_id("field").build())
                .build()
        },
    );
    let field = find(&mut host, "field");
    assert_eq!(
        field["state"]["focused"],
        json!(false),
        "not focused before: {field}"
    );
    request(&mut host, "focus", json!({"element_id": field["id"]}));
    let field = find(&mut host, "field");
    assert_eq!(
        field["state"]["focused"],
        json!(true),
        "the Robot's focus reads back: {field}"
    );
}

/// Bug (#940): `tap_native` on a GPU app answered "this backend has no
/// native input", so E2E could not touch a GPU app on the phone shells.
/// The backend now queues the Robot's pointer steps and the host replays
/// them through its own `pointer_*` entry points on the next frame.
#[test]
fn regression_robot_native_tap_reaches_a_gpu_pressable() {
    use runtime_shared::{Length, StyleRules, Tokenized};
    let mut host = host();
    let presses = Rc::new(Cell::new(0));
    let p = presses.clone();
    let _app = render_wgpu::newcore::start(
        host.backend().clone(),
        |_| {},
        move || {
            let px = |v| Some(Tokenized::Literal(Length::Px(v)));
            runtime_vocabulary::view()
                .child(
                    runtime_vocabulary::pressable(move || p.set(p.get() + 1))
                        .test_id("go")
                        .style(StyleRules {
                            width: px(80.0),
                            height: px(40.0),
                            ..Default::default()
                        })
                        .build(),
                )
                .build()
        },
    );
    let found = find(&mut host, "go");
    let how = request(&mut host, "tap_native", json!({"element_id": found["id"]}));
    assert_eq!(how["mechanism"], json!("native"), "{how}");
    assert_eq!(
        presses.get(),
        1,
        "the synthesized press and release reach the handler"
    );
}

/// A native tap on a text input focuses it, as a finger does.
#[test]
fn robot_native_tap_focuses_a_gpu_text_input() {
    use runtime_shared::{Length, StyleRules, Tokenized};
    let mut host = host();
    let _app = render_wgpu::newcore::start(
        host.backend().clone(),
        |_| {},
        || {
            let px = |v| Some(Tokenized::Literal(Length::Px(v)));
            runtime_vocabulary::view()
                .child(
                    runtime_vocabulary::text_input()
                        .test_id("field")
                        .style(StyleRules {
                            width: px(160.0),
                            height: px(30.0),
                            ..Default::default()
                        })
                        .build(),
                )
                .build()
        },
    );
    let field = find(&mut host, "field");
    request(&mut host, "tap_native", json!({"element_id": field["id"]}));
    let field = find(&mut host, "field");
    assert_eq!(field["state"]["focused"], json!(true), "{field}");
}

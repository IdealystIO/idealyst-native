//! The Robot's reads on the GPU engine: whether an element is shown, how
//! its ancestors clip it, whether a press at a point reaches it, a
//! scroller's offset and range, and the shell's screen turn. Each answers
//! from the walk the engine's own drawing and pointer dispatch use, as the
//! native backends answer from their toolkits.
//!
//! Driven through the TCP bridge MCP and robot-test use, with the frame
//! loop of `tests/robot.rs`: layout and pointer delivery need no window or
//! adapter.

#![cfg(feature = "robot")]

use std::cell::{Cell, RefCell};
use std::io::{BufRead, BufReader, Write};
use std::net::TcpStream;
use std::rc::Rc;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use render_wgpu::{Host, NativeSkin, WgpuNode};
use runtime_shared::robot::bridge::start_on_port;
use runtime_shared::{
    ColorScheme, FlexDirection, Length, Overflow, Platform, Position, ScrollAxis, StyleRules, Tokenized, ViewportSize,
};
use runtime_vocabulary::caps::{ContentClip, IntrospectionOps, ScreenOrientation, ScrollOps, ScrollTarget};
use runtime_vocabulary::{pressable, scroll_view, text, view};
use serde_json::{json, Value};

const W: f32 = 200.0;
const H: f32 = 120.0;

fn host() -> Host {
    host_mock::pump::install_scheduler();
    let mut host = Host::new(Rc::new(NativeSkin::new(Platform::MacOs)), ColorScheme::Light);
    runtime_shared::set_viewport_size(ViewportSize::new(W, H));
    host.set_viewport(W, H);
    host
}

fn px(v: f32) -> Option<Tokenized<Length>> {
    Some(Tokenized::Literal(Length::Px(v)))
}

fn sized(w: f32, h: f32) -> StyleRules {
    StyleRules { width: px(w), height: px(h), ..Default::default() }
}

/// One bridge request, pumped as the headless robot-test host pumps:
/// timers, injected input, a layout, the bridge. `Err` is the verb's error.
fn call(host: &mut Host, cmd: &str, args: Value) -> Result<Value, String> {
    let (bridge, port) = start_on_port(0).expect("bind Robot bridge");
    let mut socket = TcpStream::connect(("127.0.0.1", port)).expect("connect waiting client");
    socket.set_read_timeout(Some(Duration::from_secs(6))).unwrap();
    writeln!(socket, "{}", json!({"id": 1, "cmd": cmd, "args": args})).unwrap();
    let (reply_tx, reply_rx) = mpsc::channel();
    std::thread::scope(|scope| {
        scope.spawn(move || {
            let mut line = String::new();
            let result = BufReader::new(socket).read_line(&mut line).map(|_| line);
            let _ = reply_tx.send(result);
        });
        let deadline = Instant::now() + Duration::from_secs(6);
        while Instant::now() < deadline {
            host_mock::pump::pump_timers();
            host.pump_injected_input();
            render_wgpu::lay_out(host.backend(), [W, H]);
            bridge.poll();
            match reply_rx.recv_timeout(Duration::from_millis(4)) {
                Ok(reply) => {
                    host.pump_injected_input();
                    let reply: Value = serde_json::from_str(&reply.expect("read Robot reply")).unwrap();
                    return match reply.get("err") {
                        Some(e) => Err(e.as_str().map_or_else(|| e.to_string(), str::to_string)),
                        None => Ok(reply["ok"].clone()),
                    };
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
        panic!("{cmd}: timed out waiting for Robot reply");
    })
}

fn find(host: &mut Host, test_id: &str) -> Value {
    call(host, "find_element", json!({"test_id": test_id})).unwrap_or_else(|e| panic!("find {test_id}: {e}"))
}

/// The node at `path` (child indices) under the window's root.
fn node_at(host: &Host, path: &[usize]) -> WgpuNode {
    let mut node = host.backend().borrow().root().expect("mounted");
    for &i in path {
        let child = node.borrow().children[i].clone();
        node = child;
    }
    node
}

/// An element at opacity 0, or under an ancestor at opacity 0, is not
/// visible, as on macOS (`alphaValue`) and web (`checkVisibility`); the
/// engine draws it with the opacity its ancestors multiply to.
#[test]
fn robot_visible_follows_the_opacity_the_engine_paints_with() {
    let mut host = host();
    let _app = render_wgpu::newcore::start(host.backend().clone(), |_| {}, || {
        let faded = StyleRules { opacity: Some(Tokenized::Literal(0.0)), ..sized(50.0, 20.0) };
        view()
            .child(text().content("Shown").test_id("shown").build())
            .child(view().style(faded).child(text().content("Inside").test_id("inside").build()).build())
            .build()
    });
    assert_eq!(find(&mut host, "shown")["visible"], json!(true));
    let inside = find(&mut host, "inside");
    assert_eq!(inside["visible"], json!(false), "its ancestor is fully transparent: {inside}");

    let b = host.backend().borrow();
    assert_eq!(b.is_shown(&node_at(&host, &[0])), Some(true));
    assert_eq!(b.is_shown(&node_at(&host, &[1, 0])), Some(false));
}

/// A node that is not in the painted tree (created but never inserted, or
/// detached as a kept screen is) is not shown.
#[test]
fn robot_is_shown_is_false_for_a_detached_node() {
    let host = host();
    let _app = render_wgpu::newcore::start(host.backend().clone(), |_| {}, || {
        view().child(view().style(sized(20.0, 20.0)).build()).build()
    });
    render_wgpu::lay_out(host.backend(), [W, H]);
    let root = node_at(&host, &[]);
    let child = node_at(&host, &[0]);
    assert_eq!(host.backend().borrow().is_shown(&child), Some(true));
    runtime_scene::Host::remove_child(&mut *host.backend().borrow_mut(), &root, &child);
    assert_eq!(host.backend().borrow().is_shown(&child), Some(false), "detached");
}

/// `overflow: hidden` cuts and a scroll view scrolls, as the renderer clips
/// them; the Robot cuts `visible_frame` by them and calls an element cut
/// away entirely by an `overflow: hidden` ancestor not visible. Before the
/// engine answered `content_clip`, every GPU element counted as unclipped.
#[test]
fn robot_visible_frame_is_cut_by_the_engines_clips() {
    let mut host = host();
    let _app = render_wgpu::newcore::start(host.backend().clone(), |_| {}, || {
        let clipped = StyleRules { overflow: Some(Overflow::Hidden), flex_direction: Some(FlexDirection::Column), ..sized(100.0, 30.0) };
        view()
            .child(
                view()
                    .style(clipped)
                    .child(view().style(row()).test_id("first").build())
                    .child(view().style(row()).test_id("half").build())
                    .child(view().style(row()).test_id("gone").build())
                    .build(),
            )
            .child(scroll_view().style(sized(100.0, 40.0)).child(view().style(sized(100.0, 200.0)).build()).build())
            .build()
    });
    let half = find(&mut host, "half");
    assert_eq!(half["visible"], json!(true), "{half}");
    assert_eq!(half["visible_frame"]["height"].as_f64(), Some(10.0), "cut at the box's bottom: {half}");
    let gone = find(&mut host, "gone");
    assert_eq!(gone["visible"], json!(false), "cut away entirely: {gone}");

    let b = host.backend().borrow();
    assert_eq!(b.content_clip(&node_at(&host, &[0])), Some(ContentClip::Hidden));
    assert_eq!(b.content_clip(&node_at(&host, &[1])), Some(ContentClip::Scroll));
    assert_eq!(b.content_clip(&node_at(&host, &[0, 0])), Some(ContentClip::Visible));
}

/// A 100×20 child that keeps its height in a shorter column.
fn row() -> StyleRules {
    StyleRules { flex_shrink: Some(Tokenized::Literal(0.0)), ..sized(100.0, 20.0) }
}

/// Fixture for the hit tests: a pressable with a sibling drawn after it
/// over its top-left quarter (`pointer_events` as given).
fn covered_app(host: &Host, presses: Rc<Cell<u32>>, cover_events: runtime_shared::PointerEvents) -> render_wgpu::newcore::NewCoreApp {
    render_wgpu::newcore::start(host.backend().clone(), |_| {}, move || {
        let p = presses.clone();
        let cover = StyleRules {
            position: Some(Position::Absolute),
            left: px(0.0),
            top: px(0.0),
            pointer_events: Some(cover_events),
            ..sized(80.0, 40.0)
        };
        view()
            .child(pressable(move || p.set(p.get() + 1)).style(sized(80.0, 40.0)).test_id("go").build())
            .child(view().style(cover).test_id("cover").build())
            .build()
    })
}

/// REGRESSION: `tap_native` on a GPU element covered by a later sibling
/// sent the press anyway, since the engine had no `hit_contains`: the
/// cover took it and the test saw a tap that ran nothing. It now refuses
/// as a finger would fail, naming what is on top, as on macOS and web.
#[test]
fn regression_robot_native_tap_refuses_a_covered_gpu_element() {
    let mut host = host();
    let presses = Rc::new(Cell::new(0));
    let _app = covered_app(&host, presses.clone(), runtime_shared::PointerEvents::Auto);
    let go = find(&mut host, "go");
    let err = call(&mut host, "tap_native", json!({"element_id": go["id"]})).unwrap_err();
    assert!(err.contains("cover"), "names what is on top: {err}");
    assert_eq!(presses.get(), 0, "no press was sent");

    let b = host.backend().borrow();
    let (go, cover) = (node_at(&host, &[0]), node_at(&host, &[1]));
    assert_eq!(b.hit_contains(&go, 40.0, 20.0), Some(false), "the cover is on top");
    assert_eq!(b.hit_contains(&cover, 40.0, 20.0), Some(true));
    assert_eq!(b.hit_contains(&node_at(&host, &[]), 40.0, 20.0), Some(true), "a descendant takes it");
    assert_eq!(b.hit_contains(&go, 150.0, 100.0), Some(false), "outside it");
}

/// A cover with `pointer_events: none` passes the press to what is under
/// it, so the tap goes through.
#[test]
fn robot_native_tap_reaches_through_a_pointer_events_none_cover() {
    let mut host = host();
    let presses = Rc::new(Cell::new(0));
    let _app = covered_app(&host, presses.clone(), runtime_shared::PointerEvents::None);
    let go = find(&mut host, "go");
    call(&mut host, "tap_native", json!({"element_id": go["id"]})).expect("tap");
    assert_eq!(presses.get(), 1);
    assert_eq!(host.backend().borrow().hit_contains(&node_at(&host, &[0]), 40.0, 20.0), Some(true));
}

/// A scroll view reports its offset and range on the axes it scrolls
/// (`0` on the other, and no `Host` scroller: a window doesn't scroll),
/// and the Robot's `scroll_into_view` moves it within that range.
#[test]
fn robot_scroll_into_view_uses_the_gpu_scroll_port() {
    let mut host = host();
    let _app = render_wgpu::newcore::start(host.backend().clone(), |_| {}, || {
        let column = StyleRules { flex_direction: Some(FlexDirection::Column), ..Default::default() };
        view()
            .child(
                scroll_view()
                    .axis(ScrollAxis::Vertical)
                    .style(sized(100.0, 100.0))
                    .child(
                        view()
                            .style(column)
                            .child(view().style(sized(100.0, 300.0)).build())
                            .child(view().style(sized(100.0, 20.0)).test_id("end").build())
                            .build(),
                    )
                    .build(),
            )
            .build()
    });
    render_wgpu::lay_out(host.backend(), [W, H]);
    let sv = node_at(&host, &[0]);
    let port = host.backend().borrow().scroll_port(&sv, ScrollTarget::Node).expect("a scroll view");
    assert_eq!((port.x, port.y, port.max_x, port.max_y), (0.0, 0.0, 0.0, 220.0));
    assert!(host.backend().borrow().scroll_port(&sv, ScrollTarget::Host).is_none(), "a window doesn't scroll");
    assert!(host.backend().borrow().scroll_port(&node_at(&host, &[0, 0]), ScrollTarget::Node).is_none());

    let end = find(&mut host, "end");
    let moved = call(&mut host, "scroll_into_view", json!({"element_id": end["id"]})).expect("scroll");
    assert_eq!(moved["scrolled"][0]["y"].as_f64(), Some(220.0), "{moved}");
    assert_eq!(host.backend().borrow().node_scroll(&sv), (0.0, 220.0));
}

/// `set_scroll_offset` moves the scroller as its handle does: clamped to
/// the range, on the axes it scrolls, `on_scroll` told.
#[test]
fn robot_set_scroll_offset_moves_a_gpu_scroll_view() {
    let host = host();
    let heard = Rc::new(RefCell::new(Vec::new()));
    let h = heard.clone();
    let _app = render_wgpu::newcore::start(host.backend().clone(), |_| {}, move || {
        let h = h.clone();
        view()
            .child(
                scroll_view()
                    .axis(ScrollAxis::Vertical)
                    .on_scroll(move |x, y| h.borrow_mut().push((x, y)))
                    .style(sized(100.0, 100.0))
                    .child(view().style(sized(100.0, 300.0)).build())
                    .build(),
            )
            .build()
    });
    render_wgpu::lay_out(host.backend(), [W, H]);
    let sv = node_at(&host, &[0]);
    let inject = host.backend().borrow().set_scroll_offset(&sv, ScrollTarget::Node, 50.0, 500.0).expect("a scroller");
    inject().expect("moved");
    assert_eq!(host.backend().borrow().node_scroll(&sv), (0.0, 200.0), "clamped, vertical only");
    assert_eq!(heard.borrow().last(), Some(&(0.0, 200.0)));
    assert!(host.backend().borrow().set_scroll_offset(&node_at(&host, &[]), ScrollTarget::Node, 0.0, 10.0).is_none());
}

/// `set_orientation` runs the shell's screen turn
/// (`Host::set_orientation_hook`, the iOS shell's scene request). Without
/// one the verb is unsupported (desktop, browser, Android), as it is where
/// the shell says the app can't turn (a multitasking iPad app).
#[test]
fn robot_set_orientation_runs_the_shells_screen_turn() {
    let mut host = host();
    let _app = render_wgpu::newcore::start(host.backend().clone(), |_| {}, || view().test_id("root").build());
    let turn = |o: &str| json!({"orientation": o});
    let err = call(&mut host, "set_orientation", turn("landscape")).unwrap_err();
    assert!(err.contains("unsupported") || err.contains("can't"), "{err}");

    let asked = Rc::new(RefCell::new(Vec::new()));
    let turned = Rc::new(Cell::new(0));
    let (seen, done) = (asked.clone(), turned.clone());
    host.set_orientation_hook(move |orientation| {
        seen.borrow_mut().push(orientation);
        let done = done.clone();
        (orientation == ScreenOrientation::Landscape).then(|| -> runtime_vocabulary::caps::NativeInjection {
            Box::new(move || {
                done.set(done.get() + 1);
                Ok(())
            })
        })
    });
    call(&mut host, "set_orientation", turn("landscape")).expect("turned");
    assert_eq!(turned.get(), 1, "the shell's turn ran");
    let err = call(&mut host, "set_orientation", turn("portrait")).unwrap_err();
    assert!(!err.is_empty());
    assert_eq!(*asked.borrow(), [ScreenOrientation::Landscape, ScreenOrientation::Portrait]);
    assert_eq!(turned.get(), 1, "a refused turn runs nothing");
}

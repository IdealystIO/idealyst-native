//! One navigation moves every frame and the route picker (#4193): the
//! studio page beside two of the renderer's format-3 frames, each in its own
//! world as two iframes are. A frame's navigation reaches the page and the
//! page's `control` reaches the frames as they do in the browser: each in a
//! turn of its own.

use std::cell::RefCell;
use std::rc::Rc;

use design_preview::v3::{Frame, Request};
use idea_ui::{install_idea_theme, light_theme};
use runtime_core::{ui, viewport_size, ViewportSize};
use runtime_scene::Realized;
use runtime_vocabulary::robot::{Query, Robot};
use serde_json::{json, Value};

use super::{on_design, Studio, StudioPage};
use crate::bridge;

const APP: &str = "design/showcase.app.json";

fn fixture(name: &str) -> Value {
    let path = format!("{}/../live/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    serde_json::from_str(&std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"))).unwrap()
}

/// The Showcase app's upload, its About screen given a `back` button.
fn upload() -> String {
    let mut about = fixture("showcase/about.screen.json");
    about["body"][0]["children"].as_array_mut().unwrap().push(json!(
        {"id": "return", "c": "pressable", "props": {"on_click": {"navigate": "back"}}}
    ));
    json!({
        "format": 3, "path": APP, "kind": "app", "root": "design/home.screen.json",
        "definitions": {
            "app::Badge": fixture("badge.component.json"),
            "app::Card": fixture("showcase/card.component.json"),
            "app::Tabs": fixture("showcase/tabs.component.json"),
            "design/home.screen.json": fixture("showcase/home.screen.json"),
            "design/about.screen.json": about,
        },
        "app": fixture("showcase/showcase.app.json"), "tokens": fixture("tokens.json"),
        "themes": [fixture("brand.theme.json")], "offered": ["brand"], "theme": "brand",
        "manifest": design_manifest::generate(),
    })
    .to_string()
}

/// Every text the tree under `node` reads now; a live text's latest is in
/// host-mock's `live_text`.
fn texts(h: &host_mock::Harness, node: u32, out: &mut Vec<String>) {
    if let Some(created) = h.kind_of(node).as_deref().and_then(|k| k.strip_prefix("text ")) {
        let live = h.shared.live_text.borrow().get(&node).cloned();
        out.push(live.unwrap_or_else(|| created.trim_matches('"').to_string()));
    }
    for c in h.children_of(node) {
        texts(h, c, out);
    }
}

struct Drawn {
    h: Rc<host_mock::Harness>,
    frame: Rc<Frame>,
    _realized: Realized<host_mock::Node>,
}

/// Turns waiting to run: what crosses between the page and a frame.
type Queue = Rc<RefCell<Vec<Box<dyn FnOnce()>>>>;

struct Page {
    h: Rc<host_mock::Harness>,
    s: Studio,
    frames: Vec<Drawn>,
    queue: Queue,
    _mounted: Realized<u32>,
}

fn page() -> Page {
    bridge::fake::reset();
    Robot::new().reset();
    let source = upload();
    let queue: Queue = Rc::default();
    let h = Rc::new(host_mock::Harness::new());
    let (tree, s) = h.world.enter(|| {
        install_idea_theme(light_theme());
        viewport_size().set(ViewportSize::new(1440.0, 900.0));
        let s = Studio::new(APP.to_string());
        (ui! { StudioPage(s = s) }, s)
    });
    h.flush();
    let mounted = h.mount(tree);
    h.flush();
    h.world.enter(|| on_design(s, "revision", &json!({"revision": 1, "path": APP, "source": source}).to_string()));
    h.flush();

    // The Phone and Desktop frames load the page's request, then hand over
    // their `control`.
    let request: Request = serde_json::from_str(&bridge::request()).expect("the frames' request");
    let frames: Vec<Drawn> = (0..2)
        .map(|_| {
            let fh = Rc::new(host_mock::Harness::new());
            let ask = {
                let (queue, page) = (queue.clone(), h.clone());
                Rc::new(move |id: &str| {
                    let (page, data) = (page.clone(), json!({"navigate": id}).to_string());
                    queue.borrow_mut().push(Box::new(move || {
                        page.world.enter(|| s.on_frame_event(&data));
                        page.flush();
                    }));
                    true
                })
            };
            let (frame, element) = fh.world.enter(|| {
                let frame = Frame::new(&request, Rc::new(|_| {}), ask).unwrap_or_else(|e| panic!("{e}"));
                let element = frame.view(Rc::new(|_| {}));
                (frame, element)
            });
            let realized = fh.mount(element);
            fh.flush();
            let (queue, fh2, f2) = (queue.clone(), fh.clone(), frame.clone());
            bridge::fake::add_frame(move |message| {
                let (fh, frame, message) = (fh2.clone(), f2.clone(), message.to_string());
                queue.borrow_mut().push(Box::new(move || {
                    let answer = fh.world.enter(|| frame.control(&serde_json::from_str(&message).unwrap()));
                    assert_eq!(answer, json!({}), "{message}");
                    fh.flush();
                }));
                "{}".to_string()
            });
            Drawn { h: fh, frame, _realized: realized }
        })
        .collect();
    Page { h, s, frames, queue, _mounted: mounted }
}

impl Page {
    /// Run every turn the last action led to.
    fn settle(&self) {
        loop {
            let turns: Vec<_> = self.queue.borrow_mut().drain(..).collect();
            if turns.is_empty() {
                return;
            }
            turns.into_iter().for_each(|turn| turn());
        }
    }

    /// Press `test_id` in frame `at`, the first of the frames drawing it
    /// being frame 0.
    fn press(&self, at: usize, test_id: &str) {
        let found = Robot::new().find_all(Query::test_id(test_id));
        let element = found.get(at.min(found.len().saturating_sub(1))).unwrap_or_else(|| panic!("no {test_id}"));
        self.frames[at].h.world.enter(|| Robot::new().click(element)).unwrap();
        self.frames[at].h.flush();
        self.settle();
    }

    /// Every frame, the picker and the next fresh frame are on `id`.
    fn all_show(&self, id: &str, screen: &str, picked: &str) {
        for (at, frame) in self.frames.iter().enumerate() {
            assert_eq!(frame.h.world.enter(|| frame.frame.name()), screen, "frame {at}");
        }
        assert_eq!(self.h.world.enter(|| self.s.route.peek()), id);
        // The closed picker reads its chosen route and no other.
        let mut shown = Vec::new();
        for root in self.h.live_roots() {
            texts(&self.h, root, &mut shown);
        }
        let routes: Vec<&String> = shown.iter().filter(|t| t.contains(" \u{b7} /")).collect();
        assert_eq!(routes, [picked], "the picker, among {shown:?}");
        let request: Value = serde_json::from_str(&bridge::request()).unwrap();
        assert_eq!(request["route"], id, "a frame loaded now");
    }
}

#[test]
fn regression_4193_a_link_in_one_frame_moves_every_frame_and_the_picker() {
    let page = page();
    page.all_show("home", "Home", "Components · /");
    page.press(0, "about_link");
    page.all_show("about", "About", "About · /about");
    page.press(1, "return");
    page.all_show("home", "Home", "Components · /");
}

/// The route picker is the same navigation, and `back` in a frame returns
/// from it.
#[test]
fn regression_4193_back_returns_from_a_route_the_picker_chose() {
    let page = page();
    page.h.world.enter(|| page.s.show_route("about".into()));
    page.h.flush();
    page.settle();
    page.all_show("about", "About", "About · /about");
    page.press(1, "return");
    page.all_show("home", "Home", "Components · /");
    // Nothing further back: it stays.
    page.h.world.enter(|| page.s.show_route("back".into()));
    page.h.flush();
    page.settle();
    page.all_show("home", "Home", "Components · /");
}

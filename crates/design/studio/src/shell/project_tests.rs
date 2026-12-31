//! The project's own renderer in the page (spec 3868 §8.7): which renderer
//! the frames load, a component that stops them, and what the page says.
//! Handlers run as the bridge calls them: the handler, then a flush.

use serde_json::{json, Value};

use super::{connect, on_design, on_project, on_ready, watch_state, Studio};
use crate::bridge;
use crate::project_renderer::{Notice, Press};

const PATH: &str = "design/x.screen.json";
const PROTOCOL: u32 = design_model::stock::PROTOCOL;

struct Page {
    h: host_mock::Harness,
    s: Studio,
}

impl Page {
    fn new() -> Page {
        bridge::fake::reset();
        bridge::set_request(String::new());
        let h = host_mock::Harness::new();
        let s = h.world.enter(|| {
            let s = Studio::new(PATH.to_string());
            watch_state(s);
            s
        });
        h.flush();
        Page { h, s }
    }

    fn act(&self, f: impl FnOnce(Studio)) {
        self.h.world.enter(|| f(self.s));
        self.h.flush();
    }

    /// The server's `renderer` event, with `more` over an empty one.
    fn renderer(&self, state: &str, id: Option<&str>, more: Value) {
        let mut data = json!({"state": state, "id": id, "first": id.is_none(), "error": null, "problems": [], "old_inside": [],
            "natives": {"stock": [], "project": []}});
        data.as_object_mut().unwrap().extend(more.as_object().cloned().unwrap_or_default());
        self.act(|s| on_project(s, "renderer", &data.to_string()));
    }

    fn revision(&self, renderer: &str) {
        let data = json!({"revision": 1, "path": PATH, "renderer": renderer, "source": json!({"kind": "screen"}).to_string()});
        self.act(|s| on_design(s, "revision", &data.to_string()));
    }

    fn ready(&self, metadata: Value) {
        self.act(|s| on_ready(s, &metadata.to_string()));
    }

    /// The build the frames load, and how often they were mounted.
    fn frames(&self) -> (Option<String>, u64) {
        self.h.world.enter(|| {
            let key = runtime_core::untrack(|| self.s.stage_key());
            (key.3, key.1)
        })
    }

    fn notice(&self) -> Option<Notice> {
        self.h.world.enter(|| runtime_core::untrack(|| self.s.project.notice(&self.s.labels.peek())))
    }

    fn says(&self, line: &str, press: Option<Press>) {
        let notice = self.notice().unwrap_or_else(|| panic!("nothing is said, not {line:?}"));
        assert!(notice.lines.iter().any(|l| l.contains(line)), "{line:?} in {notice:?}");
        assert_eq!(notice.button.map(|(_, p)| p), press, "{line}");
    }

    /// What the request a frame reads has to box.
    fn boxed(&self) -> Value {
        serde_json::from_str::<Value>(&bridge::request()).expect("a request")["boxed"].clone()
    }
}

/// UC-1: a design that needs the project renderer draws with it as soon as
/// there is one, and with the stock one before and in between.
#[test]
fn the_frames_load_the_projects_renderer_only_for_a_design_that_needs_it() {
    let page = Page::new();
    page.renderer("none", None, json!({}));
    page.revision("stock");
    assert_eq!(page.frames().0, None);
    assert_eq!(page.notice(), None, "a design of the kit's alone has nothing to say");

    page.revision("project");
    assert_eq!(page.frames().0, None);
    page.says("until the project is built", Some(Press::Build));
    page.renderer("building", None, json!({}));
    page.says("the first time", None);
    page.renderer("ready", Some("a-1"), json!({}));
    assert_eq!(page.frames().0.as_deref(), Some("a-1"));
    assert_eq!(page.notice(), None);

    // UC-3 and UC-4: the old one draws until there is a new one.
    page.renderer("behind", Some("a-1"), json!({}));
    page.says("changed since", Some(Press::Build));
    let problem = json!({"severity": "error", "rule": "E0425", "file": "src/a.rs", "line": 3, "col": 9, "message": "no `x`"});
    page.renderer("failed", Some("a-1"), json!({"error": "It doesn't compile.", "problems": [problem]}));
    page.says("src/a.rs:3:9 no `x`", Some(Press::Build));
    assert_eq!(page.frames().0.as_deref(), Some("a-1"));
    page.renderer("ready", Some("b-2"), json!({}));
    assert_eq!(page.frames().0.as_deref(), Some("b-2"));

    page.revision("stock");
    assert_eq!(page.frames().0, None);
}

/// BR-12: a component that compiled in an older copy is named.
#[test]
fn an_older_copy_inside_a_component_is_said() {
    let page = Page::new();
    page.revision("project");
    page.renderer("ready", Some("a-1"), json!({"old_inside": [{"component": "SalesChart", "holds": "Badge"}]}));
    page.says("SalesChart still shows the old Badge", Some(Press::Build));
}

/// UC-8: the frame loads once more with the component boxed, however many
/// frames it stopped, and Try again or a new build takes it out.
#[test]
fn a_component_that_stops_a_frame_is_boxed_in_the_next() {
    let page = Page::new();
    page.revision("project");
    page.renderer("ready", Some("a-1"), json!({}));
    let mounted = page.frames().1;
    let stopped = || page.ready(json!({"error": "no session", "native": "app::Chart"}));
    stopped();
    assert_eq!(page.boxed(), json!({"app::Chart": "no session"}));
    assert_eq!(page.frames(), (Some("a-1".into()), mounted + 1));
    stopped();
    assert_eq!(page.frames().1, mounted + 1, "the other frames' reports load nothing again");
    page.says("app::Chart stopped with an error: no session", Some(Press::Unbox));
    page.ready(json!({"title": "X", "protocol": PROTOCOL}));

    // A second one, then Try again.
    page.ready(json!({"error": "bad index", "native": "app::Meter"}));
    assert_eq!(page.boxed(), json!({"app::Chart": "no session", "app::Meter": "bad index"}));
    page.act(|s| s.unbox());
    assert_eq!(page.boxed(), Value::Null);

    stopped();
    page.renderer("ready", Some("b-2"), json!({}));
    assert_eq!(page.boxed(), Value::Null, "the new build may have mended it");
    stopped();
    page.act(|s| connect(s, "design/y.screen.json".into()));
    assert_eq!(page.boxed(), Value::Null);
}

/// UC-8: a panic with no native node to box (a press handler's) left frames
/// that took every later save and drew none of them.
#[test]
fn regression_the_save_after_a_panic_loads_new_frames() {
    let page = Page::new();
    page.revision("project");
    page.renderer("ready", Some("a-1"), json!({}));
    page.ready(json!({"title": "X", "protocol": PROTOCOL}));
    bridge::fake::add_frame(|_| "{}".into());
    let mounted = page.frames().1;
    page.ready(json!({"error": "bad index"}));
    assert_eq!(page.h.world.enter(|| page.s.problem.peek().map(|b| b.error)).as_deref(), Some("bad index"));
    assert_eq!((page.frames().1, bridge::frame_count()), (mounted, 0), "the last good drawing stays up");
    page.revision("project");
    assert_eq!(page.frames().1, mounted + 1);
}

/// §8.7: a renderer of another protocol gives way to the stock one, and the
/// page says which side to update. So does one that can't start at all.
#[test]
fn a_renderer_that_cannot_draw_here_gives_way_to_the_stock_one() {
    for (metadata, says) in [
        (json!({"title": "X", "protocol": PROTOCOL + 1}), "Update design-mcp"),
        (json!({"title": "X"}), "Update idealyst in the project"),
        (json!({"error": "no theme"}), "no theme"),
    ] {
        let page = Page::new();
        page.revision("project");
        page.renderer("ready", Some("a-1"), json!({}));
        page.ready(metadata);
        assert_eq!(page.frames().0, None, "{says}");
        page.says(says, Some(Press::Build));
        // The stock frames that follow draw as ever.
        page.ready(json!({"title": "X", "protocol": PROTOCOL}));
        page.renderer("ready", Some("b-2"), json!({}));
        assert_eq!(page.frames().0.as_deref(), Some("b-2"), "another build gets its try");
        page.ready(json!({"title": "X", "protocol": PROTOCOL}));
        assert_eq!(page.frames().0.as_deref(), Some("b-2"));
        assert_eq!(page.notice(), None);
    }
}

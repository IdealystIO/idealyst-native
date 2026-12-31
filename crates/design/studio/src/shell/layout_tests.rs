//! The studio page's real layout: mounted on `host-mock`, every node's
//! applied style mirrored into `runtime_layout` (the Taffy wrapper the
//! native backends lay out with) and computed in a window-sized pane.
//! Text gets a fixed advance per character in place of a platform
//! measurer.
//!
//! It checks the frame's contract (spec 3868 5.15): the three panes at
//! desktop, tablet and phone widths with a way back to the files, a footer
//! that wraps without cutting anything off, what each stage state says, and
//! the file list, the format-3 pickers and the Images panel. The renders'
//! `<iframe>`s are the mock's stand-ins, with nothing in them.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use idea_ui::{install_idea_theme, light_theme};
use runtime_core::{ui, viewport_size, Length, Position, StyleRules, Tokenized, ViewportSize};
use runtime_layout::{AvailableSpace, Frame, LayoutNode, LayoutTree, Size};

use super::{on_project, watch_state, Studio, StudioPage};
use crate::bridge;
use crate::logic::{Design3, HarnessProp, LogLine, ThemeChoice, Ty};

const CHAR_ADVANCE: f32 = 8.0;
const LINE_HEIGHT: f32 = 20.0;

/// The studio's widths: a phone, a tablet and a desktop.
const PHONE: (f32, f32) = (390.0, 800.0);
const TABLET: (f32, f32) = (820.0, 900.0);
const DESKTOP: (f32, f32) = (1440.0, 900.0);

const FILE: &str = "design/hello.screen.json";

struct Laid {
    h: host_mock::Harness,
    root: u32,
    frames: HashMap<u32, Frame>,
    parent: HashMap<u32, u32>,
    styles: HashMap<u32, StyleRules>,
    s: Studio,
    /// The mounted tree: dropped, its effects stop and a later change to the
    /// studio draws nothing.
    _mounted: runtime_scene::Realized<u32>,
}

impl Laid {
    /// The frame of the first text node reading exactly `content`.
    fn text(&self, content: &str) -> Option<Frame> {
        find(&self.h, self.root, content).map(|n| self.frames[&n])
    }

    /// [`Laid::text`] when it is on screen: a hidden pane stays mounted at
    /// no size, clipping what it holds.
    fn shown(&self, content: &str) -> Option<Frame> {
        let node = find(&self.h, self.root, content)?;
        let mut at = Some(node);
        while let Some(n) = at {
            let f = self.frames[&n];
            if (f.width < 2.0 || f.height < 1.0) && self.h.kind_of(n).as_deref() != Some("anchor") {
                return None;
            }
            at = self.parent.get(&n).copied();
        }
        Some(self.frames[&node])
    }

    fn all(&self) -> Vec<String> {
        let mut all = Vec::new();
        texts(&self.h, self.root, &mut all);
        all
    }

    fn must_text(&self, content: &str) -> Frame {
        self.text(content).unwrap_or_else(|| {
            let mut all = Vec::new();
            texts(&self.h, self.root, &mut all);
            panic!("no text {content:?} among {all:?}")
        })
    }
}

/// What text node `node` reads now, or `None` for any other node. A live
/// text is created with its first content and updated in place, so its
/// kind keeps the first; the latest is in host-mock's `live_text`.
fn text_of(h: &host_mock::Harness, node: u32) -> Option<String> {
    let kind = h.kind_of(node)?;
    let created = kind.strip_prefix("text ")?;
    let live = h.shared.live_text.borrow().get(&node).cloned();
    Some(live.unwrap_or_else(|| created.trim_matches('"').to_string()))
}

/// The first text node (pre-order) reading exactly `content`.
fn find(h: &host_mock::Harness, node: u32, content: &str) -> Option<u32> {
    if text_of(h, node).as_deref() == Some(content) {
        return Some(node);
    }
    h.children_of(node).into_iter().find_map(|c| find(h, c, content))
}

/// Every text the tree reads now, for a failure message.
fn texts(h: &host_mock::Harness, node: u32, out: &mut Vec<String>) {
    out.extend(text_of(h, node));
    for c in h.children_of(node) {
        texts(h, c, out);
    }
}

fn text_measure(content: String) -> runtime_layout::MeasureFn {
    Rc::new(move |known: Size<Option<f32>>, avail: Size<AvailableSpace>| {
        let full = content.chars().count() as f32 * CHAR_ADVANCE;
        let width = match (known.width, avail.width) {
            (Some(w), _) => w,
            (None, AvailableSpace::Definite(w)) => full.min(w),
            (None, AvailableSpace::MinContent) => {
                content.split_whitespace().map(|w| w.chars().count()).max().unwrap_or(0) as f32 * CHAR_ADVANCE
            }
            (None, AvailableSpace::MaxContent) => full,
        };
        Size { width, height: known.height.unwrap_or(LINE_HEIGHT) }
    })
}

/// An event listing `models` and `themes`, with `written` just saved.
fn models(entries: &str, themes: &str, written: &str) -> String {
    format!(r#"{{"models":[{entries}],"themes":[{themes}],"written":[{written}]}}"#)
}

const HELLO: &str = r#"{"path":"design/hello.screen.json","kind":"screen","format":3,"revision":1}"#;

/// List `entries` to the studio, as the server's first event does.
fn list(s: Studio, entries: &str) {
    on_project(s, "models", &models(entries, "", ""));
}

/// Mount the page for `s` in a `width` × `height` window, apply `change`
/// to the live studio, and lay the result out.
fn lay_out(window: (f32, f32), change: impl FnOnce(Studio)) -> Laid {
    lay_out_open(window, FILE, |s| list(s, HELLO), change)
}

/// [`lay_out`] on the file `open`, listed by `listed`.
fn lay_out_open((width, height): (f32, f32), open: &str, listed: impl FnOnce(Studio), change: impl FnOnce(Studio)) -> Laid {
    bridge::fake::reset();
    let h = host_mock::Harness::with_registry(webview::register);
    let styles: Rc<RefCell<HashMap<u32, StyleRules>>> = Rc::default();
    {
        let styles = styles.clone();
        h.set_style_line(move |n, rules| {
            styles.borrow_mut().insert(n, rules.clone());
            format!("apply_style n{n}")
        });
    }
    let (tree, s) = h.world.enter(|| {
        install_idea_theme(light_theme());
        viewport_size().set(ViewportSize::new(width, height));
        let s = Studio::new(open.to_string());
        listed(s);
        watch_state(s);
        (ui! { StudioPage(s = s) }, s)
    });
    h.flush();
    let mounted = h.mount(tree);
    h.flush();
    h.world.enter(|| change(s));
    h.flush();
    let roots = h.live_roots();
    assert_eq!(roots.len(), 1, "one mounted root:\n{}", h.ops().join("\n"));
    let root = roots[0];

    let mut layout = LayoutTree::new();
    let mut ids: HashMap<u32, LayoutNode> = HashMap::new();
    let mut parent: HashMap<u32, u32> = HashMap::new();
    fn mirror(
        h: &host_mock::Harness,
        styles: &HashMap<u32, StyleRules>,
        layout: &mut LayoutTree,
        ids: &mut HashMap<u32, LayoutNode>,
        parent: &mut HashMap<u32, u32>,
        node: u32,
    ) -> LayoutNode {
        let kind = h.kind_of(node).unwrap_or_default();
        // A reactive hole's anchor is layout-transparent on every backend
        // (`display: contents` on web).
        let ln = if kind == "anchor" { layout.new_contents_node() } else { layout.new_node() };
        let mut rules = styles.get(&node).cloned().unwrap_or_default();
        // The browser's `min-width: auto`, which the studio runs under.
        if rules.min_width.is_none() {
            rules.min_width = Some(Tokenized::Literal(Length::Auto));
        }
        layout.set_style(ln, &rules);
        if let Some(axis) = h.shared.scroll_axes.borrow().get(&node) {
            layout.set_overflow_scroll_axis(ln, *axis);
        }
        if let Some(content) = text_of(h, node) {
            layout.set_measure_fn(ln, text_measure(content));
        }
        ids.insert(node, ln);
        for child in h.children_of(node) {
            parent.insert(child, node);
            let c = mirror(h, styles, layout, ids, parent, child);
            layout.add_child(ln, c);
        }
        ln
    }
    let root_ln = mirror(&h, &styles.borrow(), &mut layout, &mut ids, &mut parent, root);
    layout.compute(root_ln, width, height);

    let local: HashMap<u32, Frame> = ids.iter().map(|(n, ln)| (*n, layout.frame_of(*ln))).collect();
    let styles = styles.take();
    let frames = window_frames(root, &local, &parent, &styles);
    Laid { h, root, frames, parent, styles, s, _mounted: mounted }
}

/// Each node's frame in the window, placed as a browser places it. Taffy
/// puts an absolute node against its direct parent; CSS against the nearest
/// ancestor with a `position`, else the window, and the studio runs under
/// CSS. Without this a thumbnail drawn over the Files tab laid out inside
/// its row here (3868 review findings 2 and 3).
fn window_frames(
    root: u32,
    local: &HashMap<u32, Frame>,
    parent: &HashMap<u32, u32>,
    styles: &HashMap<u32, StyleRules>,
) -> HashMap<u32, Frame> {
    fn px(length: &Option<Tokenized<Length>>) -> Option<f32> {
        match length.as_ref()? {
            Tokenized::Literal(Length::Px(v)) => Some(*v),
            _ => None,
        }
    }
    let mut frames: HashMap<u32, Frame> = HashMap::new();
    let mut order = vec![root];
    let mut i = 0;
    while i < order.len() {
        let n = order[i];
        order.extend(local.keys().filter(|c| parent.get(c) == Some(&n)));
        i += 1;
    }
    let positioned = |n: u32| styles.get(&n).is_some_and(|r| r.position.is_some());
    for n in order {
        let mut frame = local[&n];
        if let Some(p) = parent.get(&n).copied() {
            let at = frames[&p];
            frame.x += at.x;
            frame.y += at.y;
            let rules = styles.get(&n);
            if rules.is_some_and(|r| r.position == Some(Position::Absolute)) && !positioned(p) {
                let mut block = Some(p);
                while block.is_some_and(|b| !positioned(b)) {
                    block = block.and_then(|b| parent.get(&b).copied());
                }
                let origin = block.map_or((0.0, 0.0), |b| (frames[&b].x, frames[&b].y));
                if let Some(left) = rules.and_then(|r| px(&r.left)) {
                    frame.x = origin.0 + left;
                }
                if let Some(top) = rules.and_then(|r| px(&r.top)) {
                    frame.y = origin.1 + top;
                }
            }
        }
        frames.insert(n, frame);
    }
    frames
}

/// The frames' nodes never mount; what the stage says while it waits.
fn opening(name: &str) -> String {
    format!("Opening {name}")
}

#[test]
fn three_panes_at_desktop_width_and_no_header() {
    let laid = lay_out(DESKTOP, |_| {});
    let files = laid.shown("Files").expect("the file side");
    let row = laid.shown("hello").expect("the file's row");
    let stage = laid.shown(&opening("hello")).expect("the stage");
    let head = laid.shown("Copy for your agent").expect("the settings pane");
    assert!(files.y < 60.0 && row.x < 240.0, "files first, at the top: {files:?} {row:?}");
    assert!(stage.x > 240.0 && stage.x + stage.width < DESKTOP.0 - 320.0, "the stage between: {stage:?}");
    assert!(head.x >= DESKTOP.0 - 320.0, "settings at the end: {head:?}");
    let all = laid.all();
    assert!(!all.iter().any(|t| t.contains("Design Studio") || t.contains("Revision")), "no header: {all:?}");
}

/// Under desktop width the settings are closed at first and lie over the
/// stage, which keeps its size.
#[test]
fn a_tablet_opens_settings_over_the_stage() {
    let closed = lay_out(TABLET, |_| {});
    assert!(closed.shown("Copy for your agent").is_none(), "closed at first");
    closed.shown("hello").expect("files beside the stage");
    let open = lay_out(TABLET, |s| s.toggle_settings());
    let head = open.shown("Copy for your agent").expect("the pane");
    assert!(head.x >= TABLET.0 - 320.0, "from the right: {head:?}");
    assert_eq!(closed.shown(&opening("hello")), open.shown(&opening("hello")), "the stage keeps its size");
}

/// `ui` (idea-ui renamed in `Cargo.toml`) with one component to open and one
/// that is Rust.
const CRATES: &str = r#"[{"name":"ui","package":"idea-ui","version":"3.1.0","components":[
    {"path":"ui::Button","name":"Button","declarative":false,"file":"/kit/button.rs","line":4,"errors":[]},
    {"path":"ui::Divider","name":"Divider","declarative":true,"file":"/kit/divider.rs","line":9,"errors":[]}]}]"#;

fn list_with_crates(s: Studio, entries: &str) {
    on_project(s, "models", &format!(r#"{{"models":[{entries}],"themes":[],"written":[],"crates":{CRATES}}}"#));
}

/// UI-2: a dependency crate's group starts closed, opens on its heading,
/// and its rows open and mark what is Rust.
#[test]
fn a_dependency_crate_opens_its_components() {
    let closed = lay_out_open(DESKTOP, FILE, |s| list_with_crates(s, HELLO), |_| {});
    let heading = closed.shown("ui · 2").expect("the crate's heading");
    assert!(heading.y > closed.must_text("hello").y);
    assert!(closed.text("Divider").is_none(), "closed at first");

    let open = lay_out_open(DESKTOP, FILE, |s| list_with_crates(s, HELLO), |s| s.toggle_crate("ui"));
    let divider = open.shown("Divider").expect("its rows");
    let button = open.shown("Button").expect("in name order");
    assert!(button.y < divider.y);
    assert!(open.all().iter().filter(|t| *t == "Rust").count() == 1, "only the Rust one is tagged: {:?}", open.all());

    // The arrows walk the open crate's rows too, and a match opens it.
    for _ in 0..2 {
        open.h.world.enter(|| open.s.file_key("ArrowDown"));
        open.h.flush();
    }
    open.h.world.enter(|| open.s.file_key("Enter"));
    open.h.flush();
    assert_eq!(open.h.world.enter(|| open.s.current.peek()), "ui::Divider");
    let found = lay_out_open(DESKTOP, FILE, |s| list_with_crates(s, HELLO), |s| s.filter.set("divid".into()));
    found.shown("Divider").expect("a match opens its crate");
    // The open design's name still heads the settings.
    assert!(found.all().iter().filter(|t| *t == "hello").count() == 1 && found.text("Button").is_none(), "{:?}", found.all());
}

/// A library's components aren't the project's designs: with none of those
/// the list still says so, over the crates.
#[test]
fn a_project_with_no_designs_says_so_over_its_crates() {
    let laid = lay_out_open(DESKTOP, "", |s| list_with_crates(s, ""), |s| s.toggle_crate("ui"));
    let blank = laid.shown("No designs yet").expect("the blank state");
    assert!(laid.shown("ui · 2").expect("the crates").y > blank.y);
    laid.shown("Divider").expect("which open");
    laid.shown("Nothing to draw yet").expect("the stage agrees");
    assert!(laid.text("Find a design").is_none());
}

/// One at a time on a phone: the files first when nothing is open, the
/// drawing once picked, settings over it.
#[test]
fn a_phone_shows_one_pane_at_a_time() {
    let listing = lay_out_open(PHONE, "", |s| list(s, HELLO), |_| {});
    listing.shown("hello").expect("the files first");
    assert!(listing.shown("Pick a design").is_none(), "and not the stage behind them");
    let drawing = lay_out(PHONE, |_| {});
    drawing.shown(&opening("hello")).expect("the drawing");
    assert!(drawing.shown("Follow edits").is_none(), "without the files");
    let settings = lay_out(PHONE, |s| s.toggle_settings());
    settings.shown("Copy for your agent").expect("the settings");
    assert!(settings.shown(&opening("hello")).is_none(), "full screen");
}

/// #4147 bug 2: on a phone there was no visible way from the drawing back to
/// the files.
#[test]
fn regression_4147_2_a_phone_goes_back_to_the_files() {
    let laid = lay_out(PHONE, |s| s.toggle_files());
    laid.shown("Follow edits").expect("the files again");
    assert!(laid.shown(&opening("hello")).is_none());
    assert_eq!(laid.h.world.enter(|| laid.s.current.peek()), FILE, "the file stays open");
}

/// Two themes, one with a dark mode, and an app's routes: the widest footer.
fn busy(s: Studio) {
    let prop = HarnessProp::new;
    let theme = |name: &str| ThemeChoice {
        name: name.into(),
        default_mode: "system".into(),
        modes: vec![("light".into(), Some("light".into())), ("dark".into(), Some("dark".into()))],
        ..ThemeChoice::default()
    };
    s.d3.design.set(Some(Design3 {
        kind: "component".into(),
        name: "Hello".into(),
        props: vec![prop("checked", Ty::Bool), prop("label", Ty::Text)],
        themes: vec![theme("brand"), theme("night_shift")],
        theme: Some("brand".into()),
        ..Design3::default()
    }));
    s.d3.events.set(vec![LogLine { n: 0, text: "on_change(true)".into(), updated: Some("checked".into()), not_run: false, count: 1 }]);
    s.mode.set("custom".into());
    s.lost.set(true);
}

/// #4147 bug 1: the footer cut off the theme picker at 820 and the mode
/// switch at 390. It wraps instead: every control is inside the window.
#[test]
fn regression_4147_1_the_footer_wraps_with_nothing_cut_off() {
    for window @ (width, height) in [TABLET, PHONE] {
        let laid = lay_out(window, busy);
        for name in ["Both", "Phone", "Desktop", "Fit", "Custom", "px", "Disconnected · retrying", "System", "brand"] {
            let f = laid.shown(name).unwrap_or_else(|| panic!("{name} at {window:?}: {:?}", laid.all()));
            assert!(f.x >= 0.0 && f.x + f.width <= width + 0.5, "{name} cut off at {window:?}: {f:?}");
            assert!(f.y + f.height <= height + 0.5, "{name} below the window at {window:?}: {f:?}");
        }
    }
}

#[test]
fn a_theme_or_token_file_has_no_widths_and_no_settings() {
    let theme = r#"{"path":"design/themes/brand.theme.json","kind":"theme","name":"brand"}"#;
    let laid = lay_out_open(DESKTOP, "design/themes/brand.theme.json", |s| on_project(s, "models", &models("", theme, "")), |_| {});
    laid.shown("A theme has no frames. Open a design to see it in use.").expect("the footer's line");
    assert!(laid.shown("Both").is_none());
    assert!(laid.shown("Props").is_none(), "no settings pane");
    laid.shown("Themes").expect("its group");
}

/// Each full-stage state says what it is.
#[test]
fn every_stage_state_says_what_it_is() {
    let at = |open: &str, entries: &str| lay_out_open(DESKTOP, open, |s| list(s, entries), |_| {});
    at("", HELLO).shown("Pick a design").expect("nothing open");
    at("", "").shown("Nothing to draw yet").expect("an empty project");
    let gone = at("design/gone.screen.json", HELLO);
    gone.shown("gone was deleted or moved").expect("removed");
    gone.shown("design/gone.screen.json is gone. Pick another design.").expect("and where");
    let failed = lay_out(DESKTOP, |s| s.renderer.set(Some("render.html is missing".into())));
    failed.shown("The preview can't start").expect("renderer");
    failed.shown("render.html is missing").expect("why");
    failed.shown("Try again").expect("its button");
}

/// UC-1 (spec 3868 §8.7): the stage's `if` on `matches!(…)` was read once,
/// before there was a design, so the offer to build was never on screen.
#[test]
fn regression_the_offer_to_build_shows_over_the_frames() {
    let laid = lay_out(DESKTOP, |s| {
        on_project(s, "renderer", r#"{"state":"none","id":null,"first":true}"#);
        let revision = serde_json::json!({"revision": 1, "path": FILE, "renderer": "project", "source": r#"{"kind":"screen"}"#});
        super::on_design(s, "revision", &revision.to_string());
        s.vocabulary_ready.set(true);
    });
    laid.shown("Build").expect("the button");
    assert!(laid.all().iter().any(|t| t.contains("until the project is built")), "{:?}", laid.all());
}

/// #4147 bug 9: a format 1 or 2 file showed advice meant for the MCP tool
/// and had no mark in the list.
#[test]
fn regression_4147_9_an_old_format_says_so_and_is_marked() {
    let old = r#"{"path":"design/old.screen.json","kind":"screen","format":2,"revision":1}"#;
    let laid = lay_out_open(DESKTOP, "design/old.screen.json", |s| list(s, old), |_| {});
    laid.shown("old is a format 2 design").expect("the state");
    laid.shown("The design tools read format 3 only. Ask your agent to make it again with design_new.").expect("the advice");
    laid.shown("Format 2").expect("the list's mark");
    assert!(!laid.all().iter().any(|t| t.contains("try_legacy") || t.contains("kit")), "{:?}", laid.all());
}

const BROKEN: &str = r#"{"revision":4,"error":"- warning [hard-coded-text]: w\n- error [unknown-token]: e","problems":[
    {"severity":"warning","rule":"hard-coded-text","file":"design/hello.screen.json","message":"the warning"},
    {"severity":"error","rule":"unknown-token","file":"design/hello.screen.json","node":"go","at":"on_click","message":"no such token"}]}"#;

/// #4147 bug 3: "Waiting for the design" showed behind the "Not drawn"
/// banner. A first load with errors is the alert alone.
#[test]
fn regression_4147_3_nothing_waits_behind_a_design_that_cant_be_drawn() {
    let laid = lay_out(DESKTOP, |s| super::on_design(s, "problem", BROKEN));
    laid.shown("hello can't be drawn yet").expect("the alert");
    let all = laid.all();
    assert!(!all.iter().any(|t| t.starts_with("Waiting") || t.starts_with("Opening")), "{all:?}");
}

/// #4147 bug 4: errors and warnings ran together in one banner. Errors are
/// listed with their place; warnings are a count.
#[test]
fn regression_4147_4_errors_are_listed_and_warnings_counted() {
    let laid = lay_out(DESKTOP, |s| super::on_design(s, "problem", BROKEN));
    laid.shown("hello › go.on_click").expect("the place");
    laid.shown("no such token").expect("the message");
    laid.shown("1 warning").expect("the count");
    assert!(laid.text("the warning").is_none(), "warnings aren't listed");
}

/// #4147 bug 7 (mode): the mode switch read the project's starting theme,
/// not the picked one.
#[test]
fn regression_4147_7_the_mode_picker_reads_the_picked_theme() {
    let laid = lay_out(DESKTOP, busy);
    laid.h.world.enter(|| {
        let mut d = laid.s.d3.design.peek().expect("a design");
        d.themes[1].modes = vec![("light".into(), Some("light".into())), ("high_contrast".into(), None)];
        laid.s.d3.design.set(Some(d));
    });
    laid.h.flush();
    laid.h.world.enter(|| assert_eq!(laid.s.mode_options(), ["system", "light", "dark", "both"]));
    laid.h.world.enter(|| laid.s.d3.pick_theme("night_shift".into()));
    laid.h.flush();
    laid.h.world.enter(|| {
        assert_eq!(laid.s.mode_options(), ["light", "mode:high_contrast"]);
        assert_eq!(laid.s.d3.mode_value.get(), "light");
        assert_eq!(laid.s.d3.theme_value.get(), "night_shift");
    });
}

/// #4147 bug 11: the open row's leading dot shifted its name, the props sat
/// under the whole file list, and the footer's rule started right of the
/// sidebar's.
#[test]
fn regression_4147_11_the_open_row_keeps_its_place_and_props_are_in_their_own_pane() {
    let two = format!(r#"{HELLO},{{"path":"design/other.screen.json","kind":"screen","format":3}}"#);
    let laid = lay_out_open(DESKTOP, FILE, |s| list(s, &two), busy);
    let (open, other) = (laid.must_text("hello"), laid.must_text("other"));
    assert_eq!(open.x, other.x, "the open row's name stays put");
    let props = laid.shown("checked").expect("the harness");
    assert!(props.x >= DESKTOP.0 - 320.0, "in the settings pane: {props:?}");
    let footer = laid.shown("Both").expect("the footer");
    // Past the files button and its gap, from the stage's edge at 240.
    assert!(footer.x < 240.0 + 80.0, "starting at the stage's edge: {footer:?}");
}

#[test]
fn a_screen_with_one_light_theme_shows_no_pickers() {
    let laid = lay_out(DESKTOP, |s| {
        s.d3.design.set(Some(Design3 {
            kind: "screen".into(),
            themes: vec![ThemeChoice { name: "brand".into(), default_mode: "light".into(), modes: vec![("light".into(), Some("light".into()))], ..ThemeChoice::default() }],
            theme: Some("brand".into()),
            ..Design3::default()
        }));
    });
    for name in ["Light", "System", "brand"] {
        assert!(laid.shown(name).is_none(), "no {name:?}: {:?}", laid.all());
    }
    // A screen keeps its event log, though it sends no events of its own.
    assert!(laid.shown("Events").is_some(), "the log: {:?}", laid.all());
}

mod frame;
mod props;
mod theme;

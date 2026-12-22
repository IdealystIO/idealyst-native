//! The studio page's real layout: mounted on `host-mock`, every node's
//! applied style mirrored into `runtime_layout` (the Taffy wrapper the
//! native backends lay out with) and computed in a window-sized pane.
//! Text gets a fixed advance per character in place of a platform
//! measurer.
//!
//! It checks the page's contract at a narrow (900), wide (1440) and short
//! (480 high) window: no header row, so the file list and the stage start
//! at the top; the footer at the window's foot with the view mode at its
//! start and **Follow edits** at its end; and a problem banner that lays
//! over the renders without moving them. The renders' `<iframe>`s never
//! mount here (the event streams are inert off wasm), so the stage holds
//! its "Waiting for the design" message, which takes the renders' seat.
//!
//! A format-3 design adds the mode switch and theme picker to the footer
//! and, for a component, the props harness and event log to the sidebar
//! above the Images panel (spec 3868 WP-F).
//!
//! The Images panel (website builder UI-4) sits in the sidebar under the
//! file list: its empty state, a listed image with its path, size and copy
//! controls, an upload in progress and a failed one.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use idea_ui::{install_idea_theme, light_theme};
use runtime_core::{ui, viewport_size, Length, StyleRules, Tokenized, ViewportSize};
use runtime_layout::{AvailableSpace, Frame, LayoutNode, LayoutTree, Size};

use super::{Studio, StudioPage};
use crate::assets::{Upload, Why};
use crate::logic::{Control, Design3, Entry, HarnessProp};

const CHAR_ADVANCE: f32 = 8.0;
const LINE_HEIGHT: f32 = 20.0;

/// The windows the layout must hold in: narrow, wide and short.
const NARROW: (f32, f32) = (900.0, 700.0);
const WIDE: (f32, f32) = (1440.0, 900.0);
const SHORT: (f32, f32) = (1280.0, 480.0);

/// The most the footer may take of the window's height: one compact row.
const FOOTER_MAX_HEIGHT: f32 = 56.0;
/// How near the window's top the file list's first row starts with no
/// header above it (the sidebar's own padding and the row's).
const TOP_SLACK: f32 = 40.0;

const FILE: &str = "design/hello.screen.json";

struct Laid {
    h: host_mock::Harness,
    root: u32,
    frames: HashMap<u32, Frame>,
}

impl Laid {
    /// The frame of the first text node reading exactly `content`.
    fn text(&self, content: &str) -> Option<Frame> {
        find(&self.h, self.root, content).map(|n| self.frames[&n])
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

/// A studio open on [`FILE`] with it listed, before its first revision.
fn studio() -> Studio {
    let s = Studio::new(FILE.to_string());
    s.models.set(vec![Entry { path: FILE.to_string(), kind: "screen".to_string() }]);
    s.listed.set(true);
    s
}

/// Mount the page for `s` in a `width` × `height` window, apply `change`
/// to the live studio, and lay the result out.
fn lay_out((width, height): (f32, f32), change: impl FnOnce(Studio)) -> Laid {
    let h = host_mock::Harness::new();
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
        let s = studio();
        (ui! { StudioPage(s = s) }, s)
    });
    h.flush();
    let _realized = h.mount(tree);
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
    let frames = local
        .iter()
        .map(|(n, f)| {
            let mut abs = *f;
            let mut cur = *n;
            while let Some(p) = parent.get(&cur) {
                abs.x += local[p].x;
                abs.y += local[p].y;
                cur = *p;
            }
            (*n, abs)
        })
        .collect();
    Laid { h, root, frames }
}

/// The page has no title and no revision line: the stage and the file
/// list start at the window's top.
#[test]
fn no_header_row_so_the_list_and_stage_start_at_the_top() {
    for window in [NARROW, WIDE, SHORT] {
        let laid = lay_out(window, |_| {});
        let mut all = Vec::new();
        texts(&laid.h, laid.root, &mut all);
        assert!(!all.iter().any(|t| t.contains("Design Studio")), "no title at {window:?}: {all:?}");
        assert!(!all.iter().any(|t| t.contains("Revision")), "no revision line at {window:?}: {all:?}");
        let row = laid.must_text("hello.screen.json");
        assert!(row.y < TOP_SLACK, "the file list starts at the top at {window:?}: {row:?}");
        let waiting = laid.must_text("Waiting for the design");
        let follow = laid.must_text("Follow edits");
        assert!(waiting.y < follow.y, "the stage sits above the footer at {window:?}");
    }
}

/// The view mode sits at the footer's start and **Follow edits** at its
/// end, in one compact band along the window's foot.
#[test]
fn footer_holds_the_view_mode_at_its_start_and_follow_edits_at_its_end() {
    for window @ (width, height) in [NARROW, WIDE, SHORT] {
        let laid = lay_out(window, |_| {});
        let both = laid.must_text("Both");
        let custom = laid.must_text("Custom");
        let follow = laid.must_text("Follow edits");
        for (name, f) in [("Both", both), ("Follow edits", follow)] {
            assert!(f.y + f.height <= height + 0.5, "{name} inside the window at {window:?}: {f:?}");
            assert!(f.y >= height - FOOTER_MAX_HEIGHT, "{name} in the footer band at {window:?}: {f:?}");
        }
        assert!(custom.x + custom.width < follow.x, "the mode control ends before Follow edits at {window:?}");
        assert!(follow.x > width / 2.0, "Follow edits at the far end at {window:?}: {follow:?}");
    }
}

/// A problem banner lays over the renders: the stage's content and the
/// footer keep their places when it comes.
#[test]
fn problem_banner_lays_over_the_renders_without_moving_them() {
    for window in [NARROW, WIDE, SHORT] {
        let calm = lay_out(window, |_| {});
        let broken = lay_out(window, |s| s.problem.set(Some("The model doesn't parse".to_string())));
        broken.must_text("The model doesn't parse");
        for name in ["Waiting for the design", "Both", "Follow edits"] {
            assert_eq!(calm.must_text(name), broken.must_text(name), "{name} moved under the banner at {window:?}");
        }
    }
}

/// An `assets` event listing `/assets/hero.jpg` (1600×900, 245 KB).
const ONE_IMAGE: &str = r#"{"assets":[{"path":"/assets/hero.jpg","width":1600,"height":900,"bytes":250880,"format":"jpg","references":[]}]}"#;

/// The Images panel follows the file list in the sidebar, beside the
/// stage, and says what to do while the project has no images.
#[test]
fn images_panel_sits_under_the_file_list_and_starts_empty() {
    for window in [NARROW, WIDE, SHORT] {
        let laid = lay_out(window, |s| s.images.on_event(r#"{"assets":[]}"#));
        let file = laid.must_text("hello.screen.json");
        let heading = laid.must_text("Images");
        let waiting = laid.must_text("Waiting for the design");
        assert!(heading.y > file.y, "the panel under the file list at {window:?}");
        assert!(heading.x + heading.width < waiting.x, "the panel in the sidebar, beside the stage, at {window:?}");
        laid.must_text("Add image");
        laid.must_text("Drop images here to add them to the project");
        laid.must_text("No images yet");
    }
}

/// Each listed image shows its path, its size and both copy controls,
/// and the stage and footer don't move for it.
#[test]
fn images_panel_lists_an_image_with_its_path_size_and_copy_controls() {
    for window in [NARROW, WIDE] {
        let empty = lay_out(window, |s| s.images.on_event(r#"{"assets":[]}"#));
        let laid = lay_out(window, |s| s.images.on_event(ONE_IMAGE));
        let path = laid.must_text("/assets/hero.jpg");
        let details = laid.must_text("1600×900 · 245 KB");
        assert!(details.y > path.y, "the size under the path at {window:?}");
        laid.must_text("Copy path");
        laid.must_text("Copy reference for your agent");
        assert!(laid.text("No images yet").is_none());
        for name in ["Waiting for the design", "Follow edits"] {
            assert_eq!(empty.must_text(name), laid.must_text(name), "{name} moved for the list at {window:?}");
        }
    }
}

/// An upload shows its file while it goes, and says why when it fails.
#[test]
fn images_panel_shows_an_upload_and_why_one_failed() {
    let sending = lay_out(WIDE, |s| s.images.upload.set(Upload::Sending { name: "hero.jpg".into(), share: 0.5 }));
    sending.must_text("Adding hero.jpg");
    let failed = lay_out(WIDE, |s| s.images.upload.set(Upload::Failed { name: "notes.txt".into(), why: Why::NotImage }));
    failed.must_text("notes.txt wasn't added");
    failed.must_text("It isn't an image: use png, jpg, webp, gif, svg, avif or ico.");
}

/// A format-3 component with a light and a dark mode, two themes, a bool
/// prop its `on_change` updates, a text prop, and one logged event.
fn format3(s: Studio) {
    let prop = |name: &str, control: Control, updates: Option<&str>| HarnessProp {
        name: name.into(),
        control,
        default: None,
        optional: false,
        updates: updates.map(str::to_owned),
        doc: String::new(),
    };
    s.d3.design.set(Some(Design3 {
        kind: "component".into(),
        props: vec![prop("checked", Control::Bool, None), prop("label", Control::Text, None), prop("on_change", Control::Event, Some("checked"))],
        themes: vec!["brand".into(), "night".into()],
        theme: Some("brand".into()),
        light_and_dark: true,
    }));
    s.d3.theme.set("brand".into());
    s.d3.events.set(vec![(0, "on_change(true) → checked".into())]);
}

/// The format-3 controls (spec 3868 WP-F): the mode switch and theme
/// picker join the footer's start, **Follow edits** stays at its end;
/// the props harness and the event log sit in the sidebar above the
/// Images panel; and the stage doesn't move for any of them.
#[test]
fn format3_controls_join_the_footer_and_the_sidebar() {
    for window @ (width, height) in [NARROW, WIDE] {
        let plain = lay_out(window, |_| {});
        let laid = lay_out(window, format3);
        for name in ["Light", "Dark", "System", "Theme: brand"] {
            let f = laid.must_text(name);
            assert!(f.y >= height - FOOTER_MAX_HEIGHT * 2.0 && f.y + f.height <= height + 0.5, "{name} in the footer at {window:?}: {f:?}");
        }
        let follow = laid.must_text("Follow edits");
        assert!(follow.x > width / 2.0, "Follow edits still at the far end at {window:?}: {follow:?}");
        let props = laid.must_text("Props");
        let checked = laid.must_text("checked");
        laid.must_text("label");
        let events = laid.must_text("Events");
        let line = laid.must_text("on_change(true) → checked");
        let images = laid.must_text("Images");
        assert!(props.y < checked.y && checked.y < events.y && events.y < line.y && line.y < images.y, "props, then events, then images at {window:?}");
        let waiting = laid.must_text("Waiting for the design");
        assert!(props.x + props.width < waiting.x, "the harness in the sidebar, beside the stage, at {window:?}");
        assert_eq!(plain.must_text("Waiting for the design").x, waiting.x, "the stage keeps its place at {window:?}");
    }
}

/// A screen has no props: no harness, no log; and a design with one theme
/// and no dark mode shows neither the mode switch nor the theme picker.
#[test]
fn a_screen_with_one_light_theme_shows_no_format3_controls() {
    let laid = lay_out(WIDE, |s| {
        s.d3.design.set(Some(Design3 { kind: "screen".into(), themes: vec!["brand".into()], theme: Some("brand".into()), ..Design3::default() }));
        s.d3.theme.set("brand".into());
    });
    for name in ["Props", "Events", "Dark", "System", "Theme: brand"] {
        assert!(laid.text(name).is_none(), "no {name:?} for a screen with one light theme");
    }
}

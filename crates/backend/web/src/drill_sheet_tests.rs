//! idea-ui-layout's `DrillSheet` in a real browser: the push plays as a
//! slide, back drifts the root in from where it was hidden, and the sheet's
//! edges hold still (LumiTask #4316). host-mock can only check the styles;
//! whether a browser transitions between them depends on what it has already
//! painted. Run as `tests.rs`'s module docs describe.

use std::cell::Cell;
use std::rc::Rc;

use idea_ui_layout::{DrillCx, DrillSheet, DrillSheetProps, OptionalSlot};
use runtime_scene::Element;
use runtime_shared::app_state::{set_overrides, Overrides};
use runtime_vocabulary::glue::{signal, Reactive, Signal};
use runtime_vocabulary::{text, view};
use wasm_bindgen_test::*;
use web_glue::dom::{DomRect, Element as DomElement};

use crate::newcore::{flush_sync, start_in, stop};

wasm_bindgen_test_configure!(run_in_browser);

/// The open sheet, in an app started the way a page starts one: its enter
/// and its slides need the clock, the scheduler and the flush after a timer.
struct Sheet {
    level: Signal<Option<usize>>,
    width: f64,
    height: f64,
}

impl Drop for Sheet {
    fn drop(&mut self) {
        stop();
        page_scrolls(true);
    }
}

/// The page is shared with the runner's log, whose long lines give it a
/// horizontal scrollbar. `inner_height` counts that bar and the sheet's
/// layout doesn't, so the page doesn't scroll while a sheet is measured.
fn page_scrolls(on: bool) {
    let root: web_glue::dom::HtmlElement = web_glue::JsCast::unchecked_into(document().document_element().unwrap());
    root.style().set_property("overflow", if on { "" } else { "hidden" }).unwrap();
}

fn document() -> web_glue::dom::Document {
    web_glue::dom::window().unwrap().document().unwrap()
}

async fn wait(ms: i32) {
    let promise = web_glue::js::Promise::new(&mut |resolve, _reject| {
        web_glue::dom::window().unwrap().set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, ms).unwrap();
    });
    let _ = web_glue::JsFuture::new(&promise).await;
}

fn rows(prefix: &'static str, count: usize) -> Element {
    let mut list = view();
    for n in 0..count {
        list = list.child(text().content(format!("{prefix} {n}")).build());
    }
    list.build()
}

/// The sheet open on its root, its enter over.
async fn open() -> Sheet {
    let sheet = opening();
    wait(500).await;
    sheet
}

/// The sheet the moment it is opened.
fn opening() -> Sheet {
    crate::tests::install_mount();
    page_scrolls(false);
    let made: Rc<Cell<Option<Signal<Option<usize>>>>> = Rc::default();
    let out = made.clone();
    start_in("#app", |_| {}, move || {
        idea_theme::theme::install_idea_theme(idea_theme::theme::light_theme());
        let level = signal(None);
        out.set(Some(level));
        let sheet = DrillSheet(&DrillSheetProps {
            open: Reactive::Static(true),
            level,
            title: Reactive::Static("Filters".to_string()),
            root: Rc::new(|_: DrillCx| rows("root row", 2)),
            pane_title: Rc::new(|_| "Client".to_string()),
            pane: Rc::new(|_, _| rows("pane row", 80)),
            footer: OptionalSlot(Some(Rc::new(|| text().content("Apply").build()))),
            ..Default::default()
        });
        view().child(sheet).build()
    });
    let window = web_glue::dom::window().unwrap();
    let size = |side: Result<web_glue::JsValue, web_glue::JsError>| side.unwrap().as_f64().unwrap();
    Sheet {
        level: made.get().expect("the app was built"),
        width: size(window.inner_width()),
        height: size(window.inner_height()),
    }
}

impl Sheet {
    fn go(&self, to: Option<usize>) {
        self.level.set(to);
        flush_sync();
    }

    /// Where the text `label` is drawn, `None` when it isn't in the page or
    /// is under a `display: none`.
    fn find(&self, label: &str) -> Option<DomRect> {
        let all = document().query_selector_all("body *").unwrap();
        (0..all.length())
            .filter_map(|i| all.item(i))
            .map(|n| web_glue::JsCast::unchecked_into::<DomElement>(n))
            .filter(|e| e.child_element_count() == 0 && e.text_content().as_deref() == Some(label))
            .map(|e| e.get_bounding_client_rect())
            .find(|r| r.width() > 0.0)
    }

    fn rect(&self, label: &str) -> DomRect {
        self.find(label).unwrap_or_else(|| panic!("{label:?} is not drawn"))
    }

    fn surface(&self) -> DomRect {
        document().query_selector("[role=\"dialog\"]").unwrap().expect("the dialog").get_bounding_client_rect()
    }
}

#[wasm_bindgen_test]
async fn regression_4316_a_push_slides_and_the_sheet_holds_its_height() {
    let s = open().await;
    let began = s.surface();
    assert!((began.height() - s.height * 0.74).abs() < 1.5, "{} of {}", began.height(), s.height);
    assert!((began.bottom() - s.height).abs() < 1.5, "the sheet meets the window's bottom edge: {} of {}", began.bottom(), s.height);

    let foot = s.rect("Apply").top();
    let still = |when: &str| {
        let now = s.surface();
        assert!((now.top() - began.top()).abs() < 0.5, "{when}: the top edge moved");
        assert!((now.height() - began.height()).abs() < 0.5, "{when}: the height changed");
        assert!((s.rect("Apply").top() - foot).abs() < 0.5, "{when}: the footer moved");
    };
    let root_x = s.rect("root row 0").left();

    s.go(Some(0));
    wait(90).await;
    let pane_x = s.rect("pane row 0").left();
    let drifting = s.rect("root row 0").left();
    assert!(pane_x > root_x + 1.0 && pane_x < root_x + s.width, "the pane is part way in: {pane_x}");
    assert!(drifting < root_x - 1.0 && drifting > root_x - 0.28 * s.width, "the root part way out: {drifting}");
    still("mid push");
    wait(500).await;
    assert!((s.rect("pane row 0").left() - root_x).abs() < 1.0, "the pane is in");
    assert!(s.find("root row 0").is_none(), "the covered root is not drawn, so Tab can't reach it");
    still("on the pane");

    s.go(None);
    wait(110).await;
    let returning = s.rect("root row 0").left();
    assert!(returning < root_x - 1.0, "the root slides back from its drift instead of jumping: {returning} vs {root_x}");
    let leaving = s.rect("pane row 0").left();
    assert!(leaving > root_x + 1.0, "the pane is on its way out: {leaving}");
    wait(500).await;
    assert!((s.rect("root row 0").left() - root_x).abs() < 1.0);
    assert!(s.find("pane row 0").is_none(), "the pane left the page");
    still("back on the root");
}

/// A long level scrolls in place, and the root's title stays centred beside
/// a back control.
#[wasm_bindgen_test]
async fn a_pane_scrolls_under_its_centred_title() {
    let s = open().await;
    s.go(Some(0));
    wait(500).await;
    let title = s.rect("Client");
    let across = s.surface().left() + s.surface().width() / 2.0;
    assert!((title.left() + title.width() / 2.0 - across).abs() < 1.5, "centred: {} in {across}", title.left());
    assert!(document().query_selector("[aria-label=\"Back to Filters\"]").unwrap().is_some());
    assert!(s.rect("pane row 79").top() > s.surface().bottom(), "taller than the sheet");
    assert!(s.surface().bottom() <= s.height + 1.0);
}

/// Regression (LumiTask #4365): the sheet faded in over a 32px rise. It
/// comes up from the window's bottom edge, opaque in every frame that shows
/// any of it.
#[wasm_bindgen_test]
async fn regression_4365_the_sheet_slides_up_opaque() {
    let s = opening();
    let mut tops = Vec::new();
    for _ in 0..60 {
        wait(8).await;
        let Some(dialog) = document().query_selector("[role=\"dialog\"]").unwrap() else { continue };
        let top = dialog.get_bounding_client_rect().top();
        let mut seen = 1.0_f64;
        let mut at = Some(dialog);
        while let Some(el) = at {
            let style = web_glue::dom::window().unwrap().get_computed_style(&el).unwrap().expect("a style");
            seen *= style.get_property_value("opacity").unwrap().parse::<f64>().unwrap();
            at = el.parent_element();
        }
        assert!(seen == 1.0 || top >= s.height - 1.0, "drawn at opacity {seen} with its top at {top}");
        tops.push(top);
    }
    assert!(tops[0] > s.height * 0.6, "it starts at the bottom edge: {tops:?}");
    assert!(tops.windows(2).all(|w| w[1] <= w[0] + 0.5), "it only ever comes up: {tops:?}");
    assert!((tops.last().unwrap() - s.height * 0.26).abs() < 1.5, "and lands: {tops:?}");
}

/// Read one task after each change: the backend writes a batch of class
/// changes in a microtask. That is far short of the slide's 350ms.
#[wasm_bindgen_test]
async fn reduce_motion_swaps_the_levels_at_once() {
    set_overrides(Overrides { reduce_motion: Some(true), ..Default::default() });
    let s = open().await;
    let root_x = s.rect("root row 0").left();
    s.go(Some(0));
    wait(0).await;
    let pane_x = s.rect("pane row 0").left();
    let covered = s.find("root row 0").is_none();
    s.go(None);
    wait(0).await;
    let back_x = s.rect("root row 0").left();
    let gone = s.find("pane row 0").is_none();
    set_overrides(Overrides::default());
    assert!((pane_x - root_x).abs() < 1.0 && covered, "the pane is in place: {pane_x} vs {root_x}, covered {covered}");
    assert!((back_x - root_x).abs() < 1.0 && gone, "and so is the root: {back_x} vs {root_x}, pane gone {gone}");
}

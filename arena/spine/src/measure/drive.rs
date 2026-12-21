//! The collector behind `arena measure`: drives each measure-tier item's
//! pages in headless Chromium and writes the raw [`Facts`] to
//! `<out>/<item_id>.json`. No verdicts here; [`super::evaluate`] judges.
//!
//! Every load is a fresh page in a fresh browser context, so the stand-in
//! API's in-memory state starts over (as in the Playwright tier). Items
//! that only look at a page (tap targets, contrast, overflow, primaries,
//! labels, layout shift) share one load per page and width.
//!
//! A page counts as settled once the app has been rendering for the run's
//! settle time ([`DEFAULT_SETTLE_MS`]: longer than the slowest stand-in
//! call, so the data has arrived), the DOM has then been still for
//! [`QUIET`], and no transition or finite animation is running (a colour
//! caught mid-fade reads as faint text). After a click the same holds
//! with [`QUIET_AFTER_ACTION`].
//! Counting from the first render, not from navigation, keeps a slow wasm
//! boot (the runner container) from being mistaken for loaded data.

use super::cdp::{Browser, Page};
use super::{Facts, Located, MeasureSpec, Snapshot, ValueSeen, View};
use serde_json::Value;
use std::collections::HashMap;
use std::path::Path;
use std::time::{Duration, Instant};

/// The slowest stand-in call (design-judgment's overview, 1500 ms) plus
/// margin for the app to render what it got.
pub const DEFAULT_SETTLE_MS: f64 = 2300.0;
const QUIET: f64 = 700.0;
const QUIET_AFTER_ACTION: f64 = 500.0;
const SETTLE_LIMIT: Duration = Duration::from_secs(15);
const ACTION_LIMIT: Duration = Duration::from_secs(8);
/// A page that never changes its DOM (a static fixture) is settled this
/// long after navigation.
const STATIC_PAGE_MS: f64 = 1500.0;
/// Most tabs and disclosures the grouping check opens on one page.
const MAX_REVEALERS: usize = 20;
/// A button that opens a list's search field: its accessible name starts
/// with one of these words ("Search", "Filter products").
const SEARCH_OPENER: &str = r"^\s*(search|find|filter)\b";

/// One measure-tier item to collect.
pub struct Item<'a> {
    pub id: &'a str,
    pub spec: &'a MeasureSpec,
}

/// Where `arena measure` photographs the screens pages.
pub struct Screens<'a> {
    pub dir: &'a Path,
    pub pages: &'a [String],
}

pub fn viewport_height(width: u32) -> u32 {
    if width < 600 {
        844
    } else {
        800
    }
}

/// `/` → `home`, `/products/new` → `products-new`.
pub fn page_slug(page: &str) -> String {
    let s: String = page
        .trim_matches('/')
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    if s.is_empty() {
        "home".into()
    } else {
        s
    }
}

struct Collector<'a> {
    browser: Browser,
    settle_ms: f64,
    base: String,
    views: HashMap<(String, u32), Snapshot>,
    screens: Option<&'a Screens<'a>>,
}

/// Collect every item into `out_dir`, then photograph any screens page the
/// items didn't load. An item whose collection fails gets a facts file
/// with `error` set, so it fails with that reason rather than vanishing.
/// `settle_ms`: how long after the app's first render its data is surely
/// in ([`DEFAULT_SETTLE_MS`] for the arena's stand-in APIs).
pub fn run(
    chrome: &str,
    base_url: &str,
    items: &[Item],
    out_dir: &Path,
    screens: Option<&Screens>,
    settle_ms: f64,
) -> anyhow::Result<()> {
    std::fs::create_dir_all(out_dir)?;
    if let Some(s) = screens {
        std::fs::create_dir_all(s.dir)?;
    }
    let mut c = Collector {
        browser: Browser::launch(chrome)?,
        settle_ms,
        base: base_url.trim_end_matches('/').to_string(),
        views: HashMap::new(),
        screens,
    };
    for item in items {
        let started = Instant::now();
        let facts = match c.collect(item.spec) {
            Ok(f) => f,
            Err(e) => Facts { error: Some(format!("{e:#}")), ..Default::default() },
        };
        std::fs::write(out_dir.join(format!("{}.json", item.id)), serde_json::to_string_pretty(&facts)?)?;
        eprintln!(
            "measured {} in {:.1}s{}",
            item.id,
            started.elapsed().as_secs_f64(),
            facts.error.as_deref().map(|e| format!(" (error: {e})")).unwrap_or_default()
        );
    }
    if let Some(s) = screens {
        for page in s.pages {
            for width in [super::PHONE_WIDTH, super::DESKTOP_WIDTH] {
                let shot = s.dir.join(format!("{}-{width}.png", page_slug(page)));
                if !shot.exists() {
                    if let Err(e) = c.view(page, width) {
                        eprintln!("screens: {page}@{width}: {e:#}");
                    }
                }
            }
        }
    }
    Ok(())
}

fn js(v: &impl serde::Serialize) -> String {
    serde_json::to_string(v).expect("serializable")
}

fn sleep_ms(ms: u64) {
    std::thread::sleep(Duration::from_millis(ms));
}

fn state(p: &mut Page) -> anyhow::Result<Value> {
    p.eval("window.__arena ? window.__arena.state() : null")
}

fn settle(p: &mut Page, settle_ms: f64) -> anyhow::Result<()> {
    let deadline = Instant::now() + SETTLE_LIMIT;
    loop {
        // Mid-navigation the old document's context is gone: not ready yet.
        let s = state(p).unwrap_or(Value::Null);
        if !s.is_null() && s["ready"].as_bool() == Some(true) {
            let first = s["since_first"].as_f64().unwrap_or(-1.0);
            let last = s["since_last"].as_f64().unwrap_or(0.0);
            let since_start = s["since_start"].as_f64().unwrap_or(0.0);
            let still = s["animating"].as_u64().unwrap_or(0) == 0;
            if still && ((first >= settle_ms && last >= QUIET) || (first < 0.0 && since_start >= STATIC_PAGE_MS)) {
                return Ok(());
            }
        }
        if Instant::now() >= deadline {
            return Ok(());
        }
        sleep_ms(100);
    }
}

/// After a click or typing: give the app time to react, then wait for
/// the DOM to go still.
fn settle_after(p: &mut Page, min_ms: u64) -> anyhow::Result<()> {
    sleep_ms(min_ms);
    let deadline = Instant::now() + ACTION_LIMIT;
    loop {
        let s = state(p).unwrap_or(Value::Null);
        let quiet = s["since_last"].as_f64().unwrap_or(QUIET_AFTER_ACTION) >= QUIET_AFTER_ACTION;
        let still = s["animating"].as_u64().unwrap_or(0) == 0;
        if (quiet && still) || Instant::now() >= deadline {
            return Ok(());
        }
        sleep_ms(100);
    }
}

fn click_ref(p: &mut Page, r: &Value) -> anyhow::Result<()> {
    let id = r["ref"].as_u64().ok_or_else(|| anyhow::anyhow!("no element ref in {r}"))?;
    let at = p.eval(&format!("__arena.center({id})"))?;
    let (x, y) = (at["x"].as_f64().unwrap_or(0.0), at["y"].as_f64().unwrap_or(0.0));
    anyhow::ensure!(at["w"].as_f64().unwrap_or(0.0) >= 1.0, "element {id} has no box to click");
    p.click(x, y)
}

fn snapshot(p: &mut Page, texts: bool) -> anyhow::Result<Snapshot> {
    let v = p.eval(&format!("__arena.snapshot({{texts: {texts}}})"))?;
    Ok(serde_json::from_value(v)?)
}

fn modal_count(p: &mut Page) -> anyhow::Result<u64> {
    Ok(p.eval("document.querySelectorAll('[role=dialog],[role=alertdialog],[role=listbox],[role=menu]').length")?
        .as_u64()
        .unwrap_or(0))
}

/// A control by name: on the page as loaded, else behind an overflow menu,
/// else behind a tab or a collapsed section.
fn find_anywhere(p: &mut Page, pattern: &str, avoid: Option<&str>) -> anyhow::Result<Value> {
    let find = |p: &mut Page| p.eval(&format!("__arena.findControl({}, {})", js(&pattern), js(&avoid)));
    let found = find(p)?;
    if !found.is_null() {
        return Ok(found);
    }
    for list in ["menus", "revealers"] {
        let openers = p.eval(&format!("__arena.{list}()"))?;
        for opener in openers.as_array().cloned().unwrap_or_default().iter().take(MAX_REVEALERS) {
            let before = modal_count(p)?;
            if click_ref(p, opener).is_err() {
                continue;
            }
            settle_after(p, 300)?;
            let found = find(p)?;
            if !found.is_null() {
                return Ok(found);
            }
            if modal_count(p)? > before {
                p.key("Escape")?;
                settle_after(p, 200)?;
            }
        }
    }
    Ok(Value::Null)
}

impl Collector<'_> {
    fn open(&mut self, page: &str, width: u32) -> anyhow::Result<Page<'_>> {
        let url = format!("{}{}", self.base, page);
        let mut p = self.browser.page(width, viewport_height(width), super::PROBE_JS)?;
        p.navigate(&url)?;
        settle(&mut p, self.settle_ms)?;
        Ok(p)
    }

    /// One look at `page` at `width`, shared by every item that only looks.
    fn view(&mut self, page: &str, width: u32) -> anyhow::Result<Snapshot> {
        let key = (page.to_string(), width);
        if let Some(s) = self.views.get(&key) {
            return Ok(s.clone());
        }
        let shot_path = self
            .screens
            .filter(|s| s.pages.iter().any(|p| p == page))
            .map(|s| s.dir.join(format!("{}-{width}.png", page_slug(page))));
        let mut p = self.open(page, width)?;
        let snap = snapshot(&mut p, true)?;
        if let Some(path) = shot_path {
            p.eval("window.scrollTo(0, 0)")?;
            std::fs::write(path, p.screenshot()?)?;
        }
        drop(p);
        self.views.insert(key, snap.clone());
        Ok(snap)
    }

    fn views(&mut self, pages: &[String], widths: &[u32]) -> anyhow::Result<Facts> {
        let mut views = Vec::new();
        for page in pages {
            for &width in widths {
                views.push(View { page: page.clone(), width, snapshot: self.view(page, width)? });
            }
        }
        Ok(Facts { views, ..Default::default() })
    }

    fn collect(&mut self, spec: &MeasureSpec) -> anyhow::Result<Facts> {
        use MeasureSpec::*;
        match spec {
            TapTargets { pages, width, .. } | NoOverflow { pages, width } => self.views(pages, &[*width]),
            Contrast { pages, widths, .. }
            | SinglePrimary { pages, widths, .. }
            | FieldsLabelled { pages, widths }
            | LayoutStable { pages, widths, .. } => self.views(pages, widths),
            FocusOrder { page, width, presses, .. } => {
                let mut p = self.open(page, *width)?;
                let mut focus = Vec::new();
                for _ in 0..*presses {
                    p.key("Tab")?;
                    sleep_ms(80);
                    let r = p.eval("__arena.focusRect()")?;
                    if !r.is_null() {
                        focus.push(serde_json::from_value(r)?);
                    }
                }
                Ok(Facts { focus, ..Default::default() })
            }
            Grouped { page, width, fields, .. } => self.grouped(page, *width, fields),
            KeyValuesVisible { page, width, anchor, values } => {
                let mut p = self.open(page, *width)?;
                let v = p.eval(&format!("__arena.valuesVisible({}, {})", js(anchor), js(values)))?;
                Ok(Facts { values: serde_json::from_value::<Vec<ValueSeen>>(v)?, ..Default::default() })
            }
            ListBounded { page, width, pattern, .. } => {
                let mut p = self.open(page, *width)?;
                let count = p.eval(&format!("__arena.countRendered({})", js(pattern)))?.as_u64().unwrap_or(0) as usize;
                Ok(Facts { count, ..Default::default() })
            }
            SearchNarrows { page, width, query, pattern, target, .. } => {
                let mut p = self.open(page, *width)?;
                let count_rows = |p: &mut Page, pat: &str| -> anyhow::Result<usize> {
                    Ok(p.eval(&format!("__arena.countRendered({})", js(&pat)))?.as_u64().unwrap_or(0) as usize)
                };
                let count = count_rows(&mut p, pattern)?;
                let mut field = p.eval("__arena.findSearch()")?;
                if field.is_null() {
                    // A search that is a glyph until pressed (the kit's
                    // ToolbarSearch when it isn't inline): open it.
                    let glyph = p.eval(&format!("__arena.findControl({}, null)", js(&SEARCH_OPENER)))?;
                    if !glyph.is_null() && click_ref(&mut p, &glyph).is_ok() {
                        settle_after(&mut p, 400)?;
                        field = p.eval("__arena.findSearch()")?;
                    }
                }
                if field.is_null() {
                    return Ok(Facts { count, ..Default::default() });
                }
                click_ref(&mut p, &field)?;
                p.eval(&format!("__arena.focus({})", field["ref"]))?;
                p.insert_text(query)?;
                settle_after(&mut p, 1200)?;
                let count_after = count_rows(&mut p, pattern)?;
                let target_found = count_rows(&mut p, &regex::escape(target))? > 0;
                Ok(Facts { count, count_after, target_found, control_found: true, ..Default::default() })
            }
            DestructiveGuarded { page, width, action, select, row_pattern } => {
                let mut p = self.open(page, *width)?;
                let mut selected = 0;
                if *select > 0 {
                    let pattern = row_pattern.as_deref().unwrap_or(".");
                    let boxes = p.eval(&format!("__arena.rowChecks({}, {select})", js(&pattern)))?;
                    for b in boxes.as_array().cloned().unwrap_or_default() {
                        click_ref(&mut p, &b)?;
                        settle_after(&mut p, 250)?;
                        selected += 1;
                    }
                }
                let before = snapshot(&mut p, false)?;
                let act = find_anywhere(&mut p, action, None)?;
                if act.is_null() {
                    return Ok(Facts { selected, before: Some(before), ..Default::default() });
                }
                click_ref(&mut p, &act)?;
                settle_after(&mut p, 600)?;
                let after = snapshot(&mut p, false)?;
                Ok(Facts { selected, control_found: true, before: Some(before), after: Some(after), ..Default::default() })
            }
            DestructiveDistinct { page, width, action, primary, .. } => {
                let mut p = self.open(page, *width)?;
                let act = find_anywhere(&mut p, action, None)?;
                let prim = p.eval(&format!("__arena.findControl({}, {})", js(primary), js(action)))?;
                let control = |v: &Value| v.get("control").cloned().map(serde_json::from_value).transpose();
                Ok(Facts { action: control(&act)?, primary: control(&prim)?, ..Default::default() })
            }
            ErrorsNearFields { page, width, submit, fields, .. } => {
                let mut p = self.open(page, *width)?;
                let before = snapshot(&mut p, true)?;
                let button = p.eval(&format!("__arena.findControl({}, {})", js(submit), js(&"cancel|back|discard|delete")))?;
                if button.is_null() {
                    return Ok(Facts { before: Some(before), ..Default::default() });
                }
                click_ref(&mut p, &button)?;
                settle_after(&mut p, 600)?;
                let after = snapshot(&mut p, true)?;
                let located = p.eval(&format!("__arena.locate({})", js(fields)))?;
                Ok(Facts {
                    control_found: true,
                    before: Some(before),
                    after: Some(after),
                    fields: serde_json::from_value::<Vec<Located>>(located)?,
                    ..Default::default()
                })
            }
            EmptyNextStep { page, width, .. } => self.views(std::slice::from_ref(page), &[*width]),
            TextFormat { page, width, .. } => {
                let mut p = self.open(page, *width)?;
                let text = p.eval("__arena.text()")?.as_str().unwrap_or_default().to_string();
                Ok(Facts { text, ..Default::default() })
            }
            RightAligned { page, width, values, .. } => {
                let mut p = self.open(page, *width)?;
                let v = p.eval(&format!("__arena.firstMatches({})", js(values)))?;
                Ok(Facts { values: serde_json::from_value::<Vec<ValueSeen>>(v)?, ..Default::default() })
            }
        }
    }

    /// Scan the page's fields into groups, then open each tab or collapsed
    /// section and give the fields it reveals that section's name. A
    /// "revealer" that navigates away (a nav tab) is skipped: the page is
    /// reloaded and the content revealers opened so far are replayed.
    fn grouped(&mut self, page: &str, width: u32, refs: &[super::FieldRef]) -> anyhow::Result<Facts> {
        let refs_js = js(&refs);
        let mut done: Vec<String> = Vec::new();
        let mut skipped: Vec<String> = Vec::new();
        let mut p = self.open(page, width)?;
        let scan = |p: &mut Page, by: Option<&str>| -> anyhow::Result<Vec<Located>> {
            Ok(serde_json::from_value(p.eval(&format!("__arena.groupScan({refs_js}, {})", js(&by)))?)?)
        };
        let mut located = scan(&mut p, None)?;
        let initial_fields = p.eval("__arena.fieldCount()")?.as_u64().unwrap_or(0) as usize;
        let has_next = p.eval("__arena.hasNext()")?.as_bool().unwrap_or(false);
        let all_found = |l: &[Located]| !refs.is_empty() && l.iter().all(|x| x.found);
        while !all_found(&located) && done.len() + skipped.len() < MAX_REVEALERS {
            let list = p.eval("__arena.revealers()")?;
            let Some(next) = list
                .as_array()
                .into_iter()
                .flatten()
                .find(|r| {
                    let n = r["name"].as_str().unwrap_or_default();
                    !done.iter().any(|d| d == n) && !skipped.iter().any(|s| s == n)
                })
                .cloned()
            else {
                break;
            };
            let name = next["name"].as_str().unwrap_or_default().to_string();
            let modals = modal_count(&mut p)?;
            if click_ref(&mut p, &next).is_err() {
                skipped.push(name);
                continue;
            }
            settle_after(&mut p, 400)?;
            let path = state(&mut p)?["path"].as_str().unwrap_or_default().to_string();
            if path != page {
                skipped.push(name);
                drop(p);
                p = self.open(page, width)?;
                located = scan(&mut p, None)?;
                for d in done.clone() {
                    let list = p.eval("__arena.revealers()")?;
                    if let Some(r) = list.as_array().into_iter().flatten().find(|r| r["name"] == d.as_str()).cloned() {
                        click_ref(&mut p, &r)?;
                        settle_after(&mut p, 400)?;
                        located = scan(&mut p, Some(&d))?;
                    }
                }
                continue;
            }
            located = scan(&mut p, Some(&name))?;
            if modal_count(&mut p)? > modals {
                p.key("Escape")?;
                settle_after(&mut p, 200)?;
            }
            done.push(name);
        }
        Ok(Facts { fields: located, initial_fields, has_next, ..Default::default() })
    }
}

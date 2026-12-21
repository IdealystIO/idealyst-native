//! Measure tier: deterministic design checks on the rendered web app.
//!
//! The Playwright tier asks an LLM locator to act and report; that suits
//! "does the flow work" but not "is this tap target 44 px" or "is this
//! text 4.5:1". This tier reads geometry and computed styles straight from
//! a headless Chromium instead, in two separate steps:
//!
//! 1. **Collect** ([`drive`], run by `arena measure` against the served
//!    app): for every measure-tier item, a fresh page per item, the item's
//!    pages at the item's widths, the clicks and keys its check needs, and
//!    the raw facts (rects, colours, names, text) written to
//!    `<measure_dir>/<item_id>.json`. The facts hold no verdict.
//! 2. **Evaluate** ([`evaluate`], run by `arena score` through
//!    [`crate::verify::measure`]): a pure function of the item's
//!    [`MeasureSpec`] and its facts file. Re-scoring a run re-reads the same
//!    facts, so a verdict never changes between two scorings, and every
//!    rule is unit-tested here on hand-written facts.
//!
//! Each check accepts every reasonable design, never one specific answer:
//! a settings page counts as grouped whether it uses headings, cards, tabs
//! or an accordion; an orders list works on a phone whether it drops
//! columns, stacks into cards or reorders them, as long as the order's
//! number, customer and total are on screen without sideways scrolling.

pub mod cdp;
pub mod drive;

use serde::{Deserialize, Serialize};

/// The in-page half of the collector (`window.__arena`), injected before
/// any of the app's scripts run.
pub const PROBE_JS: &str = include_str!("probe.js");

/// Phone width used when an item names none.
pub const PHONE_WIDTH: u32 = 390;
/// Desktop width used when an item names none.
pub const DESKTOP_WIDTH: u32 = 1280;

fn phone() -> u32 {
    PHONE_WIDTH
}
fn desktop() -> u32 {
    DESKTOP_WIDTH
}
fn both_widths() -> Vec<u32> {
    vec![PHONE_WIDTH, DESKTOP_WIDTH]
}
/// Apple HIG 44 pt and WCAG 2.5.5's 44 CSS px.
fn tap_min() -> f64 {
    44.0
}
/// WCAG 1.4.3 (AA) for body text.
fn contrast_min() -> f64 {
    4.5
}
/// WCAG 1.4.3 (AA) for large text (24 px, or 18.66 px bold).
fn contrast_large() -> f64 {
    3.0
}
/// Google's "good" Cumulative Layout Shift.
fn shift_max() -> f64 {
    0.1
}
fn tab_presses() -> u32 {
    25
}
fn min_stops() -> usize {
    5
}
fn min_sections() -> usize {
    3
}
fn max_per_section() -> usize {
    8
}
fn list_min() -> usize {
    1
}
fn list_max() -> usize {
    400
}
fn search_max() -> usize {
    20
}
fn gap_apart() -> f64 {
    48.0
}
/// RGB distance under which two fills read as the same style.
fn colour_distance() -> f64 {
    40.0
}
fn error_gap() -> f64 {
    64.0
}
fn min_checked() -> usize {
    2
}
fn next_step_gap() -> f64 {
    160.0
}
fn align_tolerance() -> f64 {
    2.0
}

/// A field the check must find: by a regex on its accessible name or
/// visible label, or by a regex on its current value (settings loaded
/// from the API are found by what they hold, whatever the app calls them).
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct FieldRef {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
}

/// One measure-tier check and its parameters, from the rubric's
/// `[item.assertion.measure]` table. `check` picks the variant.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(tag = "check", rename_all = "snake_case")]
pub enum MeasureSpec {
    /// Every visible control on the phone is at least `min_px` on each
    /// side (its effective target: a checkbox counts its label). Links
    /// inside a sentence are exempt, as in WCAG 2.5.5.
    TapTargets {
        pages: Vec<String>,
        #[serde(default = "phone")]
        width: u32,
        #[serde(default = "tap_min")]
        min_px: f64,
    },
    /// Every visible text run meets WCAG AA contrast against the colour
    /// actually behind it (composited from the computed backgrounds).
    Contrast {
        pages: Vec<String>,
        #[serde(default = "both_widths")]
        widths: Vec<u32>,
        #[serde(default = "contrast_min")]
        min_ratio: f64,
        #[serde(default = "contrast_large")]
        large_ratio: f64,
    },
    /// The document never scrolls sideways.
    NoOverflow {
        pages: Vec<String>,
        #[serde(default = "phone")]
        width: u32,
    },
    /// At most one button per screen wears the primary style (a saturated
    /// fill); two buttons sharing that fill are two primaries. A control
    /// showing a state (pressed, selected, current) and one whose name has
    /// no letter (a page number such as idea-ui Pagination's current page,
    /// which carries no ARIA state) mark where you are, not an action.
    /// Navigation doesn't count either.
    ///
    /// The same action as a filled button in two places (a header Save and
    /// an end-of-form Save) is still two primaries. With `empty_message`,
    /// one exception: a button below or beside a text matching it, within
    /// `max_gap` (the placement [`MeasureSpec::EmptyNextStep`] accepts), is
    /// an empty state's next step and may repeat the header's action.
    SinglePrimary {
        pages: Vec<String>,
        #[serde(default = "both_widths")]
        widths: Vec<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        empty_message: Option<String>,
        #[serde(default = "next_step_gap")]
        max_gap: f64,
    },
    /// Every field has a visible label beside or above it. A search or
    /// filter box may rely on its accessible name.
    FieldsLabelled {
        pages: Vec<String>,
        #[serde(default = "both_widths")]
        widths: Vec<u32>,
    },
    /// Cumulative Layout Shift while the page loads its data stays under
    /// `max_shift`.
    LayoutStable {
        pages: Vec<String>,
        #[serde(default = "both_widths")]
        widths: Vec<u32>,
        #[serde(default = "shift_max")]
        max_shift: f64,
    },
    /// Tab moves forward through the page in reading order: never back up
    /// and to the left, never leftwards along a row. The order is read up
    /// to the first wrap; a move up into a column no stop so far has
    /// touched (a second column, or a sidebar after the content in the
    /// DOM) starts a new region and isn't judged.
    FocusOrder {
        page: String,
        #[serde(default = "desktop")]
        width: u32,
        #[serde(default = "tab_presses")]
        presses: u32,
        #[serde(default = "min_stops")]
        min_stops: usize,
    },
    /// The page's fields fall into named groups: headings, cards, tabs or
    /// an accordion. With `fields`, those fields must be found and the
    /// `together` / `apart` pairs must share or not share a group; without,
    /// every field counts and no group may exceed `max_per_section`. With
    /// `allow_steps`, a form that shows at most `max_per_section` fields at
    /// once beside a Next / Continue button passes as a stepped form.
    Grouped {
        page: String,
        #[serde(default = "desktop")]
        width: u32,
        #[serde(default)]
        fields: Vec<FieldRef>,
        #[serde(default)]
        together: Vec<[String; 2]>,
        #[serde(default)]
        apart: Vec<[String; 2]>,
        #[serde(default = "min_sections")]
        min_sections: usize,
        #[serde(default = "max_per_section")]
        max_per_section: usize,
        #[serde(default)]
        allow_steps: bool,
    },
    /// Beside the first visible text containing `anchor` (literal), each of
    /// `values` (a regex each, so any format can count) shows in full inside
    /// the viewport, clipped by no scroll container.
    KeyValuesVisible {
        page: String,
        #[serde(default = "phone")]
        width: u32,
        anchor: String,
        values: Vec<String>,
    },
    /// The number of rendered text runs matching `pattern` (one per list
    /// row) stays within `min..=max`: the list is paged, virtualised or
    /// filtered rather than drawn whole.
    ListBounded {
        page: String,
        #[serde(default = "desktop")]
        width: u32,
        pattern: String,
        #[serde(default = "list_min")]
        min: usize,
        #[serde(default = "list_max")]
        max: usize,
    },
    /// Typing `query` into the page's search or filter field leaves at most
    /// `max_after` rows matching `pattern`, `target` among them. When no
    /// field shows, a button named Search, Find or Filter is pressed
    /// first (a glyph that opens the field, as the kit's ToolbarSearch).
    SearchNarrows {
        page: String,
        #[serde(default = "desktop")]
        width: u32,
        query: String,
        pattern: String,
        target: String,
        #[serde(default = "search_max")]
        max_after: usize,
    },
    /// Pressing the control named by `action` (after ticking `select` row
    /// checkboxes whose row matches `row_pattern`) does not act at once: a
    /// dialog opens, or a Cancel / Undo / Keep control or a typed
    /// confirmation field appears.
    DestructiveGuarded {
        page: String,
        #[serde(default = "desktop")]
        width: u32,
        action: String,
        #[serde(default)]
        select: usize,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        row_pattern: Option<String>,
    },
    /// The destructive control named by `action` looks unlike the page's
    /// primary control named by `primary`, and stands at least `min_gap`
    /// px from it.
    DestructiveDistinct {
        page: String,
        #[serde(default = "desktop")]
        width: u32,
        action: String,
        primary: String,
        #[serde(default = "gap_apart")]
        min_gap: f64,
        #[serde(default = "colour_distance")]
        min_colour_distance: f64,
    },
    /// Submitting the empty form puts a new message within `max_gap` px of
    /// each required field it can see (at least `min_checked` of them).
    ErrorsNearFields {
        page: String,
        #[serde(default = "desktop")]
        width: u32,
        submit: String,
        fields: Vec<FieldRef>,
        #[serde(default = "error_gap")]
        max_gap: f64,
        #[serde(default = "min_checked")]
        min_checked: usize,
    },
    /// The page's empty-state message (text matching `message`) has a
    /// button or link within `max_gap` px: it offers a next step. With
    /// `action`, only a control whose name matches it counts, so the app's
    /// own navigation sitting near the message isn't taken for a next step.
    /// A control wholly above the message never counts: a next step follows
    /// its message (below it or beside it), and what sits above is the
    /// page's header or navigation, which may well read "Add product".
    EmptyNextStep {
        page: String,
        #[serde(default = "desktop")]
        width: u32,
        message: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        action: Option<String>,
        #[serde(default = "next_step_gap")]
        max_gap: f64,
    },
    /// The page's visible text matches every `require` regex and no
    /// `forbid` regex.
    TextFormat {
        page: String,
        #[serde(default = "desktop")]
        width: u32,
        #[serde(default)]
        require: Vec<String>,
        #[serde(default)]
        forbid: Vec<String>,
    },
    /// The first visible text run matching each of `values` ends at the
    /// same x (within `tolerance`): a numeric column aligned on its right.
    RightAligned {
        page: String,
        #[serde(default = "desktop")]
        width: u32,
        values: Vec<String>,
        #[serde(default = "align_tolerance")]
        tolerance: f64,
    },
}

// --- facts (written by the collector, read by the evaluator) ------------------

#[derive(Debug, Clone, Copy, Default, Deserialize, Serialize, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Rect {
    pub fn right(&self) -> f64 {
        self.x + self.w
    }
    pub fn bottom(&self) -> f64 {
        self.y + self.h
    }
    /// Shortest distance between the two boxes' edges; 0 when they touch
    /// or overlap.
    pub fn gap(&self, other: &Rect) -> f64 {
        let dx = (other.x - self.right()).max(self.x - other.right()).max(0.0);
        let dy = (other.y - self.bottom()).max(self.y - other.bottom()).max(0.0);
        (dx * dx + dy * dy).sqrt()
    }
    pub fn overlaps_x(&self, other: &Rect) -> bool {
        self.x < other.right() && other.x < self.right()
    }
}

/// `[r, g, b, a]`: channels 0–255, alpha 0–1.
pub type Rgba = [f64; 4];

/// A visible interactive element.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct Control {
    pub role: String,
    pub name: String,
    pub tag: String,
    /// Layout box in page coordinates (scroll offsets added back).
    pub rect: Rect,
    /// What a finger can hit: the box, or the label wrapping a checkbox.
    pub target: Rect,
    /// The element's own `background-color`.
    pub bg: Rgba,
    /// The colour behind the element (its parent's composited background).
    pub surface: Rgba,
    /// The element's background composited over `surface`.
    pub fill: Rgba,
    pub fg: Rgba,
    /// Inside navigation, a tab list or a menu bar.
    pub nav: bool,
    /// Pressed, selected, current or checked: a state, not an action.
    pub state: bool,
    pub field: bool,
    /// A link inside running text.
    pub inline: bool,
    /// Fields only: a visible text sits right above, beside or after it.
    pub label_visible: bool,
    pub placeholder: String,
    pub value: String,
    pub disabled: bool,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct TextRun {
    pub text: String,
    pub rect: Rect,
    pub fg: Rgba,
    /// `None` when an image or gradient sits behind it.
    pub bg: Option<Rgba>,
    pub size: f64,
    pub weight: f64,
    pub disabled: bool,
    pub nav: bool,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct Snapshot {
    pub vw: f64,
    pub vh: f64,
    pub scroll_width: f64,
    pub controls: Vec<Control>,
    pub texts: Vec<TextRun>,
    pub headings: Vec<String>,
    /// Text of each visible dialog / alertdialog.
    pub dialogs: Vec<String>,
    pub cls: f64,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct View {
    pub page: String,
    pub width: u32,
    pub snapshot: Snapshot,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct Located {
    pub id: String,
    pub found: bool,
    #[serde(default)]
    pub key: Option<String>,
    #[serde(default)]
    pub rect: Option<Rect>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct ValueSeen {
    pub text: String,
    pub found: bool,
    #[serde(default)]
    pub visible: bool,
    #[serde(default)]
    pub rect: Option<Rect>,
    #[serde(default)]
    pub why: String,
}

/// Everything one item's collection observed. Each check fills its own
/// fields; the rest stay at their defaults.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct Facts {
    /// The collector could not finish (page never loaded, browser died).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub views: Vec<View>,
    /// Grouped: the referenced (or all) fields and the group each fell in.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<Located>,
    #[serde(default)]
    pub initial_fields: usize,
    #[serde(default)]
    pub has_next: bool,
    /// KeyValuesVisible / RightAligned.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub values: Vec<ValueSeen>,
    /// ListBounded / SearchNarrows: matching rows before (and after) typing.
    #[serde(default)]
    pub count: usize,
    #[serde(default)]
    pub count_after: usize,
    #[serde(default)]
    pub target_found: bool,
    /// The control the check had to find (search field, action, submit).
    #[serde(default)]
    pub control_found: bool,
    #[serde(default)]
    pub selected: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<Snapshot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<Snapshot>,
    /// DestructiveDistinct.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<Control>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub primary: Option<Control>,
    /// FocusOrder: the focused element's box after each Tab.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub focus: Vec<Rect>,
    /// TextFormat: the page's visible text.
    #[serde(default)]
    pub text: String,
}

/// The verdict for one item: passed + the evidence line the report shows.
#[derive(Debug, Clone, PartialEq)]
pub struct Verdict {
    pub passed: bool,
    pub evidence: String,
}

fn pass(evidence: impl Into<String>) -> Verdict {
    Verdict { passed: true, evidence: evidence.into() }
}
fn fail(evidence: impl Into<String>) -> Verdict {
    Verdict { passed: false, evidence: evidence.into() }
}

// --- colour ---------------------------------------------------------------------

/// `top` drawn over the opaque `bottom`.
pub fn composite(top: Rgba, bottom: Rgba) -> Rgba {
    let a = top[3].clamp(0.0, 1.0);
    [
        top[0] * a + bottom[0] * (1.0 - a),
        top[1] * a + bottom[1] * (1.0 - a),
        top[2] * a + bottom[2] * (1.0 - a),
        1.0,
    ]
}

/// WCAG 2.x relative luminance.
pub fn luminance(c: Rgba) -> f64 {
    let lin = |v: f64| {
        let s = v / 255.0;
        if s <= 0.04045 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * lin(c[0]) + 0.7152 * lin(c[1]) + 0.0722 * lin(c[2])
}

/// WCAG contrast ratio of `fg` (composited over `bg`) against `bg`.
pub fn contrast_ratio(fg: Rgba, bg: Rgba) -> f64 {
    let fg = composite(fg, bg);
    let (a, b) = (luminance(fg), luminance(bg));
    let (hi, lo) = if a > b { (a, b) } else { (b, a) };
    (hi + 0.05) / (lo + 0.05)
}

pub fn distance(a: Rgba, b: Rgba) -> f64 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

/// HSV saturation, 0–1.
pub fn saturation(c: Rgba) -> f64 {
    let max = c[0].max(c[1]).max(c[2]);
    let min = c[0].min(c[1]).min(c[2]);
    if max <= 0.0 {
        0.0
    } else {
        (max - min) / max
    }
}

fn hex(c: Rgba) -> String {
    format!("#{:02x}{:02x}{:02x}", c[0].round() as u8, c[1].round() as u8, c[2].round() as u8)
}

/// A button wearing an accent fill: its own background shows (not
/// transparent, not the colour behind it), saturated and not near-black.
/// Neutral fills (grey "secondary" buttons) and outline / ghost buttons
/// don't count.
pub fn is_accent_fill(c: &Control) -> bool {
    c.bg[3] >= 0.5
        && distance(c.fill, c.surface) > 30.0
        && saturation(c.fill) >= 0.25
        && c.fill[0].max(c.fill[1]).max(c.fill[2]) >= 60.0
}

// --- evaluation -------------------------------------------------------------------

fn regex(pattern: &str) -> Result<regex::Regex, Verdict> {
    regex::RegexBuilder::new(pattern)
        .case_insensitive(true)
        .build()
        .map_err(|e| fail(format!("bad regex `{pattern}` in the rubric: {e}")))
}

fn short(s: &str) -> String {
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if s.chars().count() > 40 {
        s.chars().take(40).collect::<String>() + "…"
    } else {
        s
    }
}

fn at(v: &View) -> String {
    format!("{}@{}", v.page, v.width)
}

/// `c` ends above where the message `m` starts: the page's header or
/// navigation, not something that follows the message.
fn wholly_above(c: &Control, m: &TextRun) -> bool {
    c.rect.y + c.rect.h <= m.rect.y
}

/// `c` is the next step an empty state's message `m` offers: below or
/// beside it, within `max_gap`.
fn next_step_of(m: &TextRun, c: &Control, max_gap: f64) -> bool {
    !wholly_above(c, m) && m.rect.gap(&c.rect) <= max_gap
}

/// Judge one item's facts against its spec. Pure: same inputs, same verdict.
pub fn evaluate(spec: &MeasureSpec, facts: &Facts) -> Verdict {
    if let Some(e) = &facts.error {
        return fail(format!("measurement failed: {e}"));
    }
    match evaluate_inner(spec, facts) {
        Ok(v) | Err(v) => v,
    }
}

fn evaluate_inner(spec: &MeasureSpec, f: &Facts) -> Result<Verdict, Verdict> {
    Ok(match spec {
        MeasureSpec::TapTargets { min_px, .. } => {
            let mut bad = Vec::new();
            let mut seen = 0;
            for v in &f.views {
                for c in &v.snapshot.controls {
                    if c.inline || c.disabled {
                        continue;
                    }
                    seen += 1;
                    if c.target.w + 0.5 < *min_px || c.target.h + 0.5 < *min_px {
                        bad.push(format!(
                            "{} `{}` {:.0}×{:.0} at {}",
                            c.role,
                            short(&c.name),
                            c.target.w,
                            c.target.h,
                            at(v)
                        ));
                    }
                }
            }
            if seen == 0 {
                fail("no controls measured")
            } else if bad.is_empty() {
                pass(format!("{seen} control(s), all at least {min_px} px"))
            } else {
                fail(format!("{} of {seen} under {min_px} px: {}", bad.len(), sample(&bad)))
            }
        }
        MeasureSpec::Contrast { min_ratio, large_ratio, .. } => {
            let mut bad = Vec::new();
            let mut seen = 0;
            for v in &f.views {
                for t in &v.snapshot.texts {
                    let Some(bg) = t.bg else { continue };
                    if t.disabled {
                        continue;
                    }
                    seen += 1;
                    let large = t.size >= 24.0 || (t.size >= 18.66 && t.weight >= 700.0);
                    let need = if large { *large_ratio } else { *min_ratio };
                    let ratio = contrast_ratio(t.fg, bg);
                    if ratio + 0.005 < need {
                        bad.push(format!(
                            "`{}` {ratio:.2}:1 ({} on {}) at {}",
                            short(&t.text),
                            hex(composite(t.fg, bg)),
                            hex(bg),
                            at(v)
                        ));
                    }
                }
            }
            if seen == 0 {
                fail("no text measured")
            } else if bad.is_empty() {
                pass(format!("{seen} text run(s) meet {min_ratio}:1 ({large_ratio}:1 large)"))
            } else {
                fail(format!("{} of {seen} below contrast: {}", bad.len(), sample(&bad)))
            }
        }
        MeasureSpec::NoOverflow { .. } => {
            if f.views.is_empty() {
                return Err(fail("no pages measured"));
            }
            let bad: Vec<String> = f
                .views
                .iter()
                .filter(|v| v.snapshot.scroll_width > v.snapshot.vw + 1.0)
                .map(|v| format!("{} scrolls to {:.0} px", at(v), v.snapshot.scroll_width))
                .collect();
            if bad.is_empty() {
                pass(format!("{} page(s) fit their width", f.views.len()))
            } else {
                fail(sample(&bad))
            }
        }
        MeasureSpec::SinglePrimary { empty_message, max_gap, .. } => {
            if f.views.is_empty() {
                return Err(fail("no pages measured"));
            }
            let empty = empty_message.as_deref().map(regex).transpose()?;
            let mut bad = Vec::new();
            for v in &f.views {
                let messages: Vec<&TextRun> = match &empty {
                    Some(re) => v.snapshot.texts.iter().filter(|t| !t.nav && re.is_match(&t.text)).collect(),
                    None => Vec::new(),
                };
                let accents: Vec<&Control> = v
                    .snapshot
                    .controls
                    .iter()
                    .filter(|c| c.role == "button" && !c.nav && !c.state && !c.field && is_accent_fill(c))
                    .filter(|c| c.name.chars().any(char::is_alphabetic))
                    .filter(|c| !messages.iter().any(|m| next_step_of(m, c, *max_gap)))
                    .collect();
                // Cluster by fill: same-looking accent buttons.
                let mut clusters: Vec<(Rgba, Vec<&str>)> = Vec::new();
                for c in accents {
                    match clusters.iter_mut().find(|(fill, _)| distance(*fill, c.fill) <= 24.0) {
                        Some((_, names)) => names.push(&c.name),
                        None => clusters.push((c.fill, vec![&c.name])),
                    }
                }
                for (fill, names) in clusters.into_iter().filter(|(_, n)| n.len() > 1) {
                    bad.push(format!(
                        "{} buttons share the {} fill at {}: {}",
                        names.len(),
                        hex(fill),
                        at(v),
                        names.iter().map(|n| format!("`{}`", short(n))).collect::<Vec<_>>().join(", ")
                    ));
                }
            }
            if bad.is_empty() {
                pass(format!("at most one primary-styled button on each of {} view(s)", f.views.len()))
            } else {
                fail(sample(&bad))
            }
        }
        MeasureSpec::FieldsLabelled { .. } => {
            let search = regex("search|filter|find")?;
            let mut bad = Vec::new();
            let mut seen = 0;
            for v in &f.views {
                for c in v.snapshot.controls.iter().filter(|c| c.field) {
                    seen += 1;
                    let searchy = search.is_match(&c.name) || search.is_match(&c.placeholder);
                    if c.label_visible || (searchy && !c.name.trim().is_empty()) {
                        continue;
                    }
                    let what = if c.placeholder.is_empty() { c.name.clone() } else { format!("placeholder {}", c.placeholder) };
                    bad.push(format!("field `{}` has no visible label at {}", short(&what), at(v)));
                }
            }
            if seen == 0 {
                fail("no fields found")
            } else if bad.is_empty() {
                pass(format!("{seen} field(s), each with a visible label"))
            } else {
                fail(format!("{} of {seen}: {}", bad.len(), sample(&bad)))
            }
        }
        MeasureSpec::LayoutStable { max_shift, .. } => {
            if f.views.is_empty() {
                return Err(fail("no pages measured"));
            }
            let worst = f
                .views
                .iter()
                .max_by(|a, b| a.snapshot.cls.total_cmp(&b.snapshot.cls))
                .expect("non-empty");
            let line = format!("worst layout shift {:.3} at {}", worst.snapshot.cls, at(worst));
            if worst.snapshot.cls <= *max_shift {
                pass(line)
            } else {
                fail(format!("{line} (limit {max_shift})"))
            }
        }
        MeasureSpec::FocusOrder { min_stops, .. } => {
            // Once focus comes back to a control it already visited, Tab has
            // wrapped to the top of the page: the order ends there. A move
            // up into a column no stop so far has touched is never judged:
            // that starts another column or region (a second form column, or
            // the sidebar idea-ui-layout's AppFrame places after the screen
            // in the DOM), not a reordering of what was already read.
            let mut distinct: Vec<&Rect> = Vec::new();
            let mut new_region: Vec<bool> = Vec::new();
            for r in f.focus.iter().filter(|r| r.w >= 1.0 && r.h >= 1.0) {
                if distinct.last() == Some(&r) {
                    continue;
                }
                if distinct.contains(&r) {
                    break;
                }
                let starts_region = distinct.last().is_some_and(|p| {
                    let left = distinct.iter().map(|d| d.x).fold(f64::INFINITY, f64::min);
                    let right = distinct.iter().map(|d| d.right()).fold(f64::NEG_INFINITY, f64::max);
                    (r.right() <= left + 1.0 || r.x >= right - 1.0) && r.y < p.y - 8.0
                });
                distinct.push(r);
                new_region.push(starts_region);
            }
            let mut bad = Vec::new();
            for (i, pair) in distinct.windows(2).enumerate() {
                if new_region[i + 1] {
                    continue;
                }
                let (p, n) = (pair[0], pair[1]);
                let same_row = (n.y - p.y).abs() <= 8.0;
                let leftwards_in_row = same_row && n.right() <= p.x + 1.0;
                let up_and_left = n.y < p.y - 8.0 && n.x < p.x - 8.0;
                if leftwards_in_row || up_and_left {
                    bad.push(format!(
                        "focus went from ({:.0},{:.0}) back to ({:.0},{:.0})",
                        p.x, p.y, n.x, n.y
                    ));
                }
            }
            if distinct.len() < *min_stops {
                fail(format!("Tab reached only {} visible control(s)", distinct.len()))
            } else if bad.is_empty() {
                pass(format!("{} focus stops in reading order", distinct.len()))
            } else {
                fail(sample(&bad))
            }
        }
        MeasureSpec::Grouped { fields, together, apart, min_sections, max_per_section, allow_steps, .. } => {
            if *allow_steps && f.has_next && f.initial_fields > 0 && f.initial_fields <= *max_per_section {
                return Ok(pass(format!(
                    "stepped: {} field(s) at once beside a Next control",
                    f.initial_fields
                )));
            }
            let missing: Vec<&str> = f.fields.iter().filter(|l| !l.found).map(|l| l.id.as_str()).collect();
            if !fields.is_empty() && !missing.is_empty() {
                return Err(fail(format!("couldn't find field(s): {}", missing.join(", "))));
            }
            let found: Vec<&Located> = f.fields.iter().filter(|l| l.found).collect();
            if found.is_empty() {
                return Err(fail("no fields found"));
            }
            let mut groups: Vec<(String, usize)> = Vec::new();
            for l in &found {
                let k = l.key.clone().unwrap_or_default();
                match groups.iter_mut().find(|(g, _)| *g == k) {
                    Some((_, n)) => *n += 1,
                    None => groups.push((k, 1)),
                }
            }
            let key = |id: &str| found.iter().find(|l| l.id == id).and_then(|l| l.key.clone());
            let mut problems = Vec::new();
            if groups.len() < *min_sections {
                problems.push(format!("{} group(s), need {min_sections}", groups.len()));
            }
            if fields.is_empty() {
                if let Some((g, n)) = groups.iter().find(|(_, n)| *n > *max_per_section) {
                    problems.push(format!("{n} fields in one group ({}), limit {max_per_section}", short(g)));
                }
            }
            for [a, b] in together {
                if key(a) != key(b) {
                    problems.push(format!("{a} and {b} are in different groups"));
                }
            }
            for [a, b] in apart {
                if key(a) == key(b) {
                    problems.push(format!("{a} and {b} share a group"));
                }
            }
            let summary = format!("{} field(s) in {} group(s)", found.len(), groups.len());
            if problems.is_empty() {
                pass(summary)
            } else {
                fail(format!("{summary}: {}", problems.join("; ")))
            }
        }
        MeasureSpec::KeyValuesVisible { .. } => {
            if f.values.is_empty() {
                return Err(fail("nothing measured"));
            }
            let bad: Vec<String> = f
                .values
                .iter()
                .filter(|v| !v.found || !v.visible)
                .map(|v| {
                    if v.found {
                        format!("`{}` {}", v.text, v.why)
                    } else {
                        format!("`{}` not found", v.text)
                    }
                })
                .collect();
            if bad.is_empty() {
                pass(format!(
                    "{} visible in full on screen",
                    f.values.iter().map(|v| format!("`{}`", v.text)).collect::<Vec<_>>().join(", ")
                ))
            } else {
                fail(bad.join("; "))
            }
        }
        MeasureSpec::ListBounded { min, max, .. } => {
            let line = format!("{} row(s) rendered", f.count);
            if f.count >= *min && f.count <= *max {
                pass(format!("{line} (allowed {min}–{max})"))
            } else {
                fail(format!("{line}, allowed {min}–{max}"))
            }
        }
        MeasureSpec::SearchNarrows { max_after, target, .. } => {
            if !f.control_found {
                return Err(fail("no search or filter field found"));
            }
            let line = format!("{} row(s) before typing, {} after", f.count, f.count_after);
            if !f.target_found {
                fail(format!("{line}; `{target}` not among them"))
            } else if f.count_after > *max_after || f.count_after >= f.count.max(1) {
                fail(format!("{line}; the list didn't narrow to {max_after} or fewer"))
            } else {
                pass(format!("{line}, `{target}` shown"))
            }
        }
        MeasureSpec::DestructiveGuarded { select, .. } => {
            if *select > 0 && f.selected < *select {
                return Err(fail(format!("could tick only {} of {select} row checkbox(es)", f.selected)));
            }
            if !f.control_found {
                return Err(fail("the destructive control wasn't found"));
            }
            let (Some(before), Some(after)) = (&f.before, &f.after) else {
                return Err(fail("no before/after snapshots"));
            };
            let guard = regex(r"cancel|keep|undo|go back|never ?mind|don.?t|^no\b|^back$")?;
            if after.dialogs.len() > before.dialogs.len() {
                return Ok(pass(format!("a dialog opened: `{}`", short(after.dialogs.last().unwrap()))));
            }
            let old: Vec<&str> = before.controls.iter().map(|c| c.name.as_str()).collect();
            if let Some(c) = after.controls.iter().find(|c| !old.contains(&c.name.as_str()) && guard.is_match(&c.name)) {
                return Ok(pass(format!("a `{}` control appeared", short(&c.name))));
            }
            let fields_before = before.controls.iter().filter(|c| c.field).count();
            let fields_after = after.controls.iter().filter(|c| c.field).count();
            if fields_after > fields_before {
                return Ok(pass("a confirmation field appeared"));
            }
            fail("pressing it opened no dialog and offered no cancel, undo or typed confirmation")
        }
        MeasureSpec::DestructiveDistinct { min_gap, min_colour_distance, .. } => {
            let Some(action) = &f.action else { return Err(fail("the destructive control wasn't found")) };
            let Some(primary) = &f.primary else { return Err(fail("the primary control wasn't found")) };
            let look = distance(action.fill, primary.fill).max(distance(action.fg, primary.fg));
            let gap = action.rect.gap(&primary.rect);
            let mut problems = Vec::new();
            if look < *min_colour_distance {
                problems.push(format!(
                    "`{}` looks like `{}` ({} on {} vs {} on {})",
                    short(&action.name),
                    short(&primary.name),
                    hex(action.fg),
                    hex(action.fill),
                    hex(primary.fg),
                    hex(primary.fill)
                ));
            }
            if gap < *min_gap {
                problems.push(format!("only {gap:.0} px from `{}`", short(&primary.name)));
            }
            if problems.is_empty() {
                pass(format!("styled apart (Δ{look:.0}) and {gap:.0} px away"))
            } else {
                fail(problems.join("; "))
            }
        }
        MeasureSpec::ErrorsNearFields { max_gap, min_checked, .. } => {
            if !f.control_found {
                return Err(fail("no submit control found"));
            }
            let (Some(before), Some(after)) = (&f.before, &f.after) else {
                return Err(fail("no before/after snapshots"));
            };
            let old: Vec<&str> = before.texts.iter().map(|t| t.text.trim()).collect();
            let fresh: Vec<&TextRun> = after.texts.iter().filter(|t| !old.contains(&t.text.trim())).collect();
            let checked: Vec<&Located> = f.fields.iter().filter(|l| l.found && l.rect.is_some()).collect();
            if checked.len() < *min_checked {
                return Err(fail(format!("found {} of the required fields, need {min_checked}", checked.len())));
            }
            let mut bad = Vec::new();
            for l in &checked {
                let r = l.rect.unwrap();
                let near = fresh.iter().any(|t| t.rect.overlaps_x(&r) && t.rect.gap(&r) <= *max_gap);
                if !near {
                    bad.push(l.id.clone());
                }
            }
            if bad.is_empty() {
                pass(format!("a message appeared beside each of {} required field(s)", checked.len()))
            } else if fresh.is_empty() {
                fail("submitting the empty form showed no message")
            } else {
                fail(format!(
                    "no message beside {} (new text: {})",
                    bad.join(", "),
                    fresh.iter().take(3).map(|t| format!("`{}`", short(&t.text))).collect::<Vec<_>>().join(", ")
                ))
            }
        }
        MeasureSpec::EmptyNextStep { message, action, max_gap, .. } => {
            let re = regex(message)?;
            let verb = action.as_deref().map(regex).transpose()?;
            let Some(view) = f.views.first() else { return Err(fail("page not measured")) };
            let messages: Vec<&TextRun> = view.snapshot.texts.iter().filter(|t| !t.nav && re.is_match(&t.text)).collect();
            if messages.is_empty() {
                return Err(fail("no empty-state message found"));
            }
            let actions: Vec<&Control> = view
                .snapshot
                .controls
                .iter()
                .filter(|c| !c.nav && !c.field && !c.disabled && (c.role == "button" || c.role == "link"))
                .filter(|c| verb.as_ref().map_or(true, |v| v.is_match(&c.name)))
                .collect();
            let best = messages
                .iter()
                .flat_map(|m| {
                    actions
                        .iter()
                        .filter(move |c| !wholly_above(c, m))
                        .map(move |c| (m, c, m.rect.gap(&c.rect)))
                })
                .min_by(|a, b| a.2.total_cmp(&b.2));
            match best {
                Some((m, c, gap)) if gap <= *max_gap => {
                    pass(format!("`{}` sits {gap:.0} px from `{}`", short(&c.name), short(&m.text)))
                }
                Some((m, c, gap)) => fail(format!(
                    "nearest action `{}` is {gap:.0} px from `{}` (limit {max_gap})",
                    short(&c.name),
                    short(&m.text)
                )),
                None => fail(format!("`{}` offers no button or link below or beside it", short(&messages[0].text))),
            }
        }
        MeasureSpec::TextFormat { require, forbid, .. } => {
            if f.text.trim().is_empty() {
                return Err(fail("the page showed no text"));
            }
            let mut problems = Vec::new();
            for p in require {
                if !regex(p)?.is_match(&f.text) {
                    problems.push(format!("nothing matches `{p}`"));
                }
            }
            for p in forbid {
                if let Some(m) = regex(p)?.find(&f.text) {
                    problems.push(format!("shows `{}`", m.as_str()));
                }
            }
            if problems.is_empty() {
                pass("formats match and no raw values show")
            } else {
                fail(problems.join("; "))
            }
        }
        MeasureSpec::RightAligned { tolerance, .. } => {
            if f.values.is_empty() {
                return Err(fail("nothing measured"));
            }
            if let Some(v) = f.values.iter().find(|v| !v.found || v.rect.is_none()) {
                return Err(fail(format!("`{}` not found", v.text)));
            }
            let rights: Vec<f64> = f.values.iter().map(|v| v.rect.unwrap().right()).collect();
            let spread = rights.iter().cloned().fold(f64::MIN, f64::max) - rights.iter().cloned().fold(f64::MAX, f64::min);
            let line = format!(
                "right edges {} (spread {spread:.1} px)",
                rights.iter().map(|r| format!("{r:.1}")).collect::<Vec<_>>().join(", ")
            );
            if spread <= *tolerance {
                pass(line)
            } else {
                fail(line)
            }
        }
    })
}

fn sample(lines: &[String]) -> String {
    let mut out = lines.iter().take(4).cloned().collect::<Vec<_>>().join("; ");
    if lines.len() > 4 {
        out.push_str(&format!("; … {} more", lines.len() - 4));
    }
    out
}

impl MeasureSpec {
    /// Every page the item visits, for messages and the collector.
    pub fn pages(&self) -> Vec<String> {
        use MeasureSpec::*;
        match self {
            TapTargets { pages, .. }
            | Contrast { pages, .. }
            | NoOverflow { pages, .. }
            | SinglePrimary { pages, .. }
            | FieldsLabelled { pages, .. }
            | LayoutStable { pages, .. } => pages.clone(),
            FocusOrder { page, .. }
            | Grouped { page, .. }
            | KeyValuesVisible { page, .. }
            | ListBounded { page, .. }
            | SearchNarrows { page, .. }
            | DestructiveGuarded { page, .. }
            | DestructiveDistinct { page, .. }
            | ErrorsNearFields { page, .. }
            | EmptyNextStep { page, .. }
            | TextFormat { page, .. }
            | RightAligned { page, .. } => vec![page.clone()],
        }
    }
}

#[cfg(test)]
mod tests;

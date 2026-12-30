//! The studio's theme surfaces (spec 3868 UI-10, UI-11): the settings
//! pane's **Theme** tab, and the page a token or theme file opens. Both draw
//! the values the server resolved ([`crate::theme_data`]); nothing is
//! derived here, and nothing can be edited: a value's press copies it for
//! the agent.
//!
//! Their words are [`ThemeLabels`].

use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use idea_ui::{
    tone, Button, ButtonSize, ButtonVariant, Field, FieldSize, Image, ListItem, ListItemSlotStyles, Stack, StackAlign,
    StackAxis, StackGap, StackJustify, StackPadding, Tag, Toast, Typography, TypographyKind, MONO_FONT_STACK,
};
use idea_ui_layout::StateMessage;
use runtime_core::{
    component, effect, memo, signal, stylesheet, ui, untrack, Color, Element, FlexDirection, FlexWrap, FontFamily, Length,
    Overflow, Position, Signal, StyleApplication, StyleRules, Tokenized,
};

use crate::copy::{copy_then, CopyForAgent};
use crate::logic::{self, Entry};
use crate::shell::{Form, Studio};
use crate::stage::ErrorAlert;
use crate::theme_data::{self as data, Build, Group, Resolved, Row, Sample, ThemeModel, Tone, ToneSection};

/// A word made from a name or a count.
type Text1 = Rc<dyn Fn(&str) -> String>;
type Count = Rc<dyn Fn(usize) -> String>;

/// The theme surfaces' words, English by default.
#[derive(Clone)]
pub struct ThemeLabels {
    /// "Extends {base}".
    pub extends: Text1,
    pub follows_system: String,
    pub light_only: String,
    pub dark_only: String,
    pub light_and_dark: String,
    /// Ends a colour group's heading when it shows two swatches.
    pub light_dark: String,
    /// The tab's copy button.
    pub copy: String,
    /// The toast after a value is copied, from the token's name.
    pub copied: Text1,
    pub no_theme_title: String,
    pub no_theme_body: String,
    pub find_token: String,
    /// What a value read before it changed.
    pub was: Text1,
    /// The changed dot, for assistive technology.
    pub changed: String,
    /// The type sample.
    pub type_sample: String,
    /// A fully round radius.
    pub full: String,
    /// A tone group's heading, from its name and how many tones it has.
    pub tone_heading: Rc<dyn Fn(&str, usize) -> String>,
    /// A tone's count of tokens.
    pub tone_tokens: Count,
    pub default_tag: String,
    /// A theme's page: how many tokens and tones it has.
    pub counts: Rc<dyn Fn(usize, usize) -> String>,
    /// The token set's page.
    pub set_names: String,
    /// A token a theme gives no value, from the theme's name.
    pub not_set: Text1,
    /// The alert's title over values that have errors in them and no
    /// earlier good save, from the file's name.
    pub has_errors: Text1,
}

impl ThemeLabels {
    /// The English words.
    pub fn english() -> Self {
        ThemeLabels {
            extends: Rc::new(|base| format!("Extends {base}")),
            follows_system: "follows the system".into(),
            light_only: "Light only".into(),
            dark_only: "Dark only".into(),
            light_and_dark: "Light and dark".into(),
            light_dark: "light · dark".into(),
            copy: "Copy".into(),
            copied: Rc::new(|token| format!("Copied {token}")),
            no_theme_title: "No theme yet".into(),
            no_theme_body: "Ask your agent to add tokens and a theme. Designs draw with the starter theme until then.".into(),
            find_token: "Find a token".into(),
            was: Rc::new(|old| format!("was {old}")),
            changed: "Changed while the page was open".into(),
            type_sample: "Aa".into(),
            full: "full".into(),
            tone_heading: Rc::new(|name, n| format!("{} · {n} {}", capitalized(name), if n == 1 { "tone" } else { "tones" })),
            tone_tokens: Rc::new(|n| format!("{n} {}", if n == 1 { "token" } else { "tokens" })),
            default_tag: "Default".into(),
            counts: Rc::new(|tokens, tones| {
                let s = |n: usize| if n == 1 { "" } else { "s" };
                format!("{tokens} token{}, {tones} tone{}", s(tokens), s(tones))
            }),
            set_names: "The names every theme gives a value to.".into(),
            not_set: Rc::new(|theme| format!("Not set in {theme}")),
            has_errors: Rc::new(|name| format!("{name} has errors")),
        }
    }
}

impl Default for ThemeLabels {
    fn default() -> Self {
        Self::english()
    }
}

impl PartialEq for ThemeLabels {
    /// Labels are set once for the page; nothing rebuilds for them.
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

fn capitalized(name: &str) -> String {
    let mut chars = name.chars();
    chars.next().map(|c| c.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

/// What the page keeps about the themes while it is open: each value as
/// first seen (a changed one says what it was), and each theme's last
/// values that checked clean.
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct Theming {
    pub(crate) baseline: Signal<data::Baseline>,
    pub(crate) good: Signal<BTreeMap<String, Resolved>>,
}

impl Theming {
    pub(crate) fn new() -> Self {
        Theming { baseline: signal(BTreeMap::new()), good: signal(BTreeMap::new()) }
    }

    /// Follow the themes list.
    pub(crate) fn watch(self, themes: Signal<Vec<Entry>>) {
        effect(move || {
            let entries = themes.get();
            untrack(|| {
                let mut good = self.good.peek();
                let mut baseline = self.baseline.peek();
                for entry in entries.iter().filter(|e| data::is_good(e)) {
                    if let (Some(name), Some(resolved)) = (&entry.name, Resolved::of(entry)) {
                        data::record(&mut baseline, name, &resolved);
                        good.insert(entry.path.clone(), resolved);
                    }
                }
                if good != self.good.peek() {
                    self.good.set(good);
                }
                if baseline != self.baseline.peek() {
                    self.baseline.set(baseline);
                }
            });
        });
    }
}

/// The footer's mode choice, and whether the machine is dark. TRACKED.
fn mode_drawn(s: Studio) -> (String, bool) {
    let choice = s.d3.mode_choice().unwrap_or_else(|| logic::SYSTEM.to_owned());
    (choice, runtime_core::system_color_scheme().get() == runtime_core::ColorScheme::Dark)
}

/// The model of `entry`'s values: the tab's and a theme page's.
fn model_of(s: Studio, entry: &Entry, shown: &data::Shown, labels: &ThemeLabels) -> ThemeModel {
    let themes = s.themes.get();
    let (Some(resolved), Some(name)) = (&shown.resolved, &entry.name) else { return ThemeModel::default() };
    let (choice, os_dark) = mode_drawn(s);
    let set = data::token_set(&themes).map(|e| e.groups.clone()).unwrap_or_default();
    let baseline = s.theming.baseline.get();
    Build { theme: name, resolved, set: &set, baseline: &baseline, choice: &choice, os_dark, full: &labels.full }.model()
}

/// "Extends base · follows the system", "Light only", …
fn summary(resolved: &Resolved, labels: &ThemeLabels, separator: &str) -> String {
    let schemes = resolved.schemes();
    let phrase = match (schemes.light, schemes.dark) {
        (true, true) => &labels.light_and_dark,
        (false, true) => &labels.dark_only,
        _ => &labels.light_only,
    };
    let mut parts = Vec::new();
    parts.extend(resolved.extends.as_deref().map(|base| (labels.extends)(base)));
    if resolved.follows_system() {
        parts.push(match separator {
            // The page names the schemes too.
            ", " => format!("{phrase}, {}", labels.follows_system),
            _ if parts.is_empty() => capitalized(&labels.follows_system),
            _ => labels.follows_system.clone(),
        });
    } else {
        parts.push(phrase.clone());
    }
    parts.join(" · ")
}

/// Copy a value's reference, and say which token.
fn copy_value(s: Studio, path: String, token: String, value: String, mode: String) {
    let labels = untrack(|| s.labels.get());
    let toast = (labels.theme_words.copied)(&token);
    let text = data::token_reference(&path, &token, &value, &mode);
    copy_then(text, labels.copy_failed.clone(), move || {
        Toast::new(toast).push();
    });
}

/// Why a theme shows old values (or none): UI-4's alert, with the errors.
#[component]
fn ThemeProblems(
    #[prop(required, static)] s: Studio,
    #[prop(required, static)] path: String,
    #[prop(required, static)] name: String,
    #[prop(required, static)] shown: data::Shown,
) -> Element {
    let labels = s.labels.get();
    let title = match (&shown.resolved, shown.last_good) {
        (None, _) => (labels.never_drawn_title)(&name),
        (Some(_), true) => labels.last_good_title.clone(),
        (Some(_), false) => (labels.theme_words.has_errors)(&name),
    };
    let reference = logic::error_reference(&path, &shown.problems);
    let reference: Rc<dyn Fn() -> String> = Rc::new(move || reference.clone());
    ui! { ErrorAlert(s = s, title = title, problems = shown.problems.clone(), reference = reference, test_id = "studio-theme-problems") }
}

/// The settings pane's Theme tab: the picked theme.
#[component]
pub(crate) fn ThemeTab(#[prop(required, static)] s: Studio) -> Element {
    let filter = signal(String::new());
    let open = signal(BTreeSet::<String>::new());
    // The picked theme's entry, what it shows, and its values.
    let picked = memo(move || {
        let themes = s.themes.get();
        data::token_set(&themes)?;
        let name = s.d3.drawn_theme()?;
        let entry = data::theme_named(&themes, &name)?.clone();
        let shown = data::shown(&entry, &s.theming.good.get());
        let labels = s.labels.get().theme_words;
        let model = model_of(s, &entry, &shown, &labels);
        Some((entry, shown, model))
    });
    let labels = s.labels.get();
    let words = labels.theme_words.clone();
    ui! {
        view(test_id = "studio-theme-tab") {
            match picked.get() {
                Some((entry, shown, model)) => {
                    Stack(gap = StackGap::Sm) {
                        TabHead(s = s, entry = entry.clone(), resolved = shown.resolved.clone())
                        if shown.stale {
                            ThemeProblems(s = s, path = entry.path.clone(), name = entry.name.clone().unwrap_or_default(), shown = shown.clone())
                        }
                        if model.tokens > MANY_TOKENS {
                            TokenFilter(s = s, filter = filter)
                        }
                        TabRows(s = s, path = entry.path.clone(), model = model.clone(), filter = filter, open = open)
                    }
                }
                None => {
                    // idealyst-lint-disable-next-line prefer-list-states -- the pane holds a theme, not a list's rows
                    StateMessage(title = words.no_theme_title.clone(), body = Some(words.no_theme_body.clone()), test_id = "studio-no-theme")
                }
            }
        }
    }
}

/// Over this many tokens, the tab offers a filter.
const MANY_TOKENS: usize = 60;

#[component]
fn TokenFilter(#[prop(required, static)] s: Studio, #[prop(required, static)] filter: Signal<String>) -> Element {
    let words = s.labels.get().theme_words;
    let change: Rc<dyn Fn(String)> = Rc::new(move |text: String| filter.set(text));
    ui! {
        Field(value = filter, on_change = change, placeholder = Some(words.find_token.clone()), accessibility_label = Some(words.find_token.clone()), size = FieldSize::Sm, test_id = Some("studio-find-token"))
    }
}

#[component]
fn TabHead(#[prop(required, static)] s: Studio, #[prop(required, static)] entry: Entry, #[prop(static)] resolved: Option<Resolved>) -> Element {
    let mut labels = s.labels.get();
    let words = labels.theme_words.clone();
    let name = entry.name.clone().unwrap_or_else(|| logic::stem(&entry.path));
    let line = resolved.map(|r| summary(&r, &words, " · "));
    let path = entry.path.clone();
    let copied: Rc<dyn Fn() -> String> = Rc::new(move || path.clone());
    labels.copy = words.copy.clone();
    ui! {
        Stack(gap = StackGap::Xs) {
            Stack(axis = StackAxis::Row, gap = StackGap::Sm, align = StackAlign::Center, justify = StackJustify::Between, wrap = true) {
                Typography(content = name, kind = TypographyKind::Body, weight = Some(runtime_core::FontWeight::SemiBold))
                CopyForAgent(text = copied, labels = labels.clone(), test_id = Some("studio-theme-copy"))
            }
            if let Some(line) = line.clone() {
                Typography(content = line, kind = TypographyKind::Caption, muted = true)
            }
        }
    }
}

/// The tab's groups and tones.
#[component]
fn TabRows(
    #[prop(required, static)] s: Studio,
    #[prop(required, static)] path: String,
    #[prop(required, static)] model: ThemeModel,
    #[prop(required, static)] filter: Signal<String>,
    #[prop(required, static)] open: Signal<BTreeSet<String>>,
) -> Element {
    let shown = memo(move || model.filtered(&filter.get()));
    ui! {
        match shown.get() {
            model => { TabBody(s = s, path = path.clone(), model = model.clone(), open = open) }
        }
    }
}

#[component]
fn TabBody(
    #[prop(required, static)] s: Studio,
    #[prop(required, static)] path: String,
    #[prop(required, static)] model: ThemeModel,
    #[prop(required, static)] open: Signal<BTreeSet<String>>,
) -> Element {
    let words = s.labels.get().theme_words;
    let tone_path = path.clone();
    ui! {
        Stack(gap = StackGap::Md) {
            for group in model.groups, key = group.name.clone() {
                TabGroup(s = s, path = path.clone(), group = group.clone(), heading = heading(&group, &words))
            }
            for section in model.tones, key = section.name.clone() {
                ToneTree(s = s, path = tone_path.clone(), section = section.clone(), open = open)
            }
        }
    }
}

/// A group's heading: its name, and "light · dark" over two swatches.
fn heading(group: &Group, words: &ThemeLabels) -> String {
    match group.light_dark {
        true => format!("{} · {}", group.name, words.light_dark),
        false => group.name.clone(),
    }
}

#[component]
fn TabGroup(
    #[prop(required, static)] s: Studio,
    #[prop(required, static)] path: String,
    #[prop(required, static)] group: Group,
    #[prop(required, static)] heading: String,
) -> Element {
    ui! {
        Stack(gap = StackGap::Xs) {
            Typography(content = heading, kind = TypographyKind::Overline, muted = true)
            for row in group.rows.clone(), key = row.token.clone() {
                TokenRow(s = s, path = path.clone(), row = row.clone())
            }
        }
    }
}

/// A tone group: a row a tone, which opens to its tokens.
#[component]
fn ToneTree(
    #[prop(required, static)] s: Studio,
    #[prop(required, static)] path: String,
    #[prop(required, static)] section: ToneSection,
    #[prop(required, static)] open: Signal<BTreeSet<String>>,
) -> Element {
    let words = s.labels.get().theme_words;
    let title = (words.tone_heading)(&section.name, section.tones.len());
    ui! {
        Stack(gap = StackGap::Xs) {
            Typography(content = title, kind = TypographyKind::Overline, muted = true)
            for tone in section.tones.clone(), key = tone.name.clone() {
                ToneRow(s = s, path = path.clone(), group = section.name.clone(), tone = tone.clone(), open = open)
            }
        }
    }
}

#[component]
fn ToneRow(
    #[prop(required, static)] s: Studio,
    #[prop(required, static)] path: String,
    #[prop(required, static)] group: String,
    #[prop(required, static)] tone: Tone,
    #[prop(required, static)] open: Signal<BTreeSet<String>>,
) -> Element {
    let words = s.labels.get().theme_words;
    let key = format!("{group}.{}", tone.name);
    let toggle: Rc<dyn Fn()> = {
        let key = key.clone();
        Rc::new(move || {
            let mut next = open.peek();
            if !next.remove(&key) {
                next.insert(key.clone());
            }
            open.set(next);
        })
    };
    let swatches = tone.swatches.clone();
    let rows = tone.rows.clone();
    let leading = ui! {
        Stack(axis = StackAxis::Row, gap = StackGap::Xs) {
            for hex in swatches.iter().enumerate().collect::<Vec<_>>(), key = hex.0 {
                Swatch(color = hex.1.clone(), width = SWATCH, height = SWATCH)
            }
        }
    };
    let count = (words.tone_tokens)(tone.rows.len());
    let trailing = ui! { Typography(content = count, kind = TypographyKind::Caption, muted = true) };
    ui! {
        Stack(gap = StackGap::Xs) {
            ListItem(label = tone.name.clone(), leading = Some(leading), trailing = Some(trailing), on_press = Some(toggle), styles = row_styles(false))
            if open.get().contains(&key) {
                ToneRows(s = s, path = path.clone(), rows = rows.clone())
            }
        }
    }
}

/// An open tone's tokens.
#[component]
fn ToneRows(#[prop(required, static)] s: Studio, #[prop(required, static)] path: String, #[prop(required, static)] rows: Vec<Row>) -> Element {
    ui! {
        Stack(gap = StackGap::Xs, padding = StackPadding::Sm) {
            for row in rows, key = row.token.clone() {
                TokenRow(s = s, path = path.clone(), row = row.clone())
            }
        }
    }
}

/// A row's height.
const ROW_HEIGHT: f32 = 26.0;

fn row_styles(mono: bool) -> ListItemSlotStyles {
    ListItemSlotStyles::default()
        .root(StyleRules {
            min_height: Some(Length::Px(ROW_HEIGHT).into()),
            padding_top: Some(Length::Px(0.0).into()),
            padding_bottom: Some(Length::Px(0.0).into()),
            ..Default::default()
        })
        .label(StyleRules {
            font_family: mono.then(|| FontFamily::System(MONO_FONT_STACK.into())),
            max_lines: Some(1),
            flex_shrink: Some(1.0.into()),
            min_width: Some(Length::Px(0.0).into()),
            ..Default::default()
        })
}

/// One token: a sample, its runtime name, its value, and what a derived or
/// changed one says under it. A press copies it.
#[component]
fn TokenRow(#[prop(required, static)] s: Studio, #[prop(required, static)] path: String, #[prop(required, static)] row: Row) -> Element {
    let words = s.labels.get().theme_words;
    let press: Rc<dyn Fn()> = {
        let (path, row) = (path.clone(), row.clone());
        Rc::new(move || copy_value(s, path.clone(), row.token.clone(), row.value.clone(), row.mode.clone()))
    };
    let sample = row.sample.clone();
    let changed = row.was.is_some();
    let dot_label = words.changed.clone();
    // The dot's place and the sample's are held in every row, so the names
    // line up.
    let leading = ui! {
        Stack(axis = StackAxis::Row, gap = StackGap::Xs, align = StackAlign::Center) {
            view(style = DotSeat()) {
                if changed {
                    view(style = ChangedDot(), test_id = "studio-token-changed") {}.a11y_label(dot_label.clone())
                }
            }
            view(style = SampleSeat()) {
                SampleView(sample = sample.clone(), words = words.clone())
            }
        }
    };
    let value = row.value.clone();
    let trailing = ui! { Typography(content = value, kind = TypographyKind::BodySm) };
    let note: Vec<String> = row.formula.iter().cloned().chain(row.was.iter().map(|w| (words.was)(w))).collect();
    let note = (!note.is_empty()).then(|| note.join(" · "));
    ui! {
        Stack(gap = StackGap::Xs) {
            ListItem(label = row.token.clone(), leading = Some(leading), trailing = Some(trailing), on_press = Some(press), styles = row_styles(true))
            if let Some(note) = note.clone() {
                Typography(content = note, kind = TypographyKind::Caption, muted = true)
            }
        }
    }
}

/// A swatch's side, a spacing bar's height and a radius box.
const SWATCH: f32 = 16.0;
const BAR_HEIGHT: f32 = 8.0;
const CORNER_BOX: (f32, f32) = (26.0, 18.0);
/// The changed dot's side.
const DOT: f32 = 7.0;
/// The widest sample: two swatches with their borders and the gap between,
/// which the 40 px bar also fits.
const SAMPLE_WIDTH: f32 = 40.0;

/// The picture beside a value.
#[component]
fn SampleView(#[prop(required, static)] sample: Sample, #[prop(static)] words: ThemeLabels) -> Element {
    match sample {
        Sample::None => ui! { view() {} },
        Sample::Color(colors) => ui! {
            Stack(axis = StackAxis::Row, gap = StackGap::Xs) {
                for hex in colors.into_iter().enumerate().collect::<Vec<_>>(), key = hex.0 {
                    Swatch(color = hex.1.clone(), width = SWATCH, height = SWATCH)
                }
            }
        },
        Sample::Bar(length) => {
            let size = move || StyleRules {
                width: Some(Length::Px(length).into()),
                height: Some(Length::Px(BAR_HEIGHT).into()),
                ..Default::default()
            };
            ui! { view(style = Bar()) { view(style = size) {} } }
        }
        Sample::Corner(radius) => {
            let radius = radius.min(CORNER_BOX.1 / 2.0);
            let r: Tokenized<Length> = Length::Px(radius).into();
            let rounded = StyleRules {
                width: Some(Length::Px(CORNER_BOX.0).into()),
                height: Some(Length::Px(CORNER_BOX.1).into()),
                border_top_left_radius: Some(r.clone()),
                border_top_right_radius: Some(r.clone()),
                border_bottom_left_radius: Some(r.clone()),
                border_bottom_right_radius: Some(r),
                ..Default::default()
            };
            ui! { view(style = StyleApplication::new(Corner::sheet()).with_inline(rounded.clone())) {} }
        }
        Sample::Type(size) => {
            let font = move || StyleRules { font_size: Some(Length::Px(size).into()), ..Default::default() };
            let text = words.type_sample.clone();
            ui! { text(style = font) { text } }
        }
    }
}

/// The checkerboard a colour with alpha sits on, as a picture.
pub(crate) fn checker(width: f32, height: f32) -> String {
    let svg = format!(
        "<svg xmlns='http://www.w3.org/2000/svg' width='{width}' height='{height}'><defs><pattern id='c' width='8' height='8' patternUnits='userSpaceOnUse'>\
         <rect width='8' height='8' fill='#ffffff'/><rect width='4' height='4' fill='#d4d4d4'/><rect x='4' y='4' width='4' height='4' fill='#d4d4d4'/>\
         </pattern></defs><rect width='100%' height='100%' fill='url(#c)'/></svg>"
    );
    format!("data:image/svg+xml,{}", logic::query_escape(&svg))
}

/// `children` over a checkerboard of this size, both at its top left: how a
/// colour or an image with alpha is drawn.
#[component]
pub(crate) fn OnChecker(#[prop(static)] width: f32, #[prop(static)] height: f32, children: Vec<Element>) -> Element {
    // Positioned, or the absolute layer is placed against whatever ancestor
    // is, the window for most of the studio (a browser's rule; the native
    // layout engine places it against the parent either way).
    let seat = move || StyleRules {
        width: Some(Length::Px(width).into()),
        height: Some(Length::Px(height).into()),
        position: Some(Position::Relative),
        ..Default::default()
    };
    ui! {
        view(style = seat) {
            Image(src = checker(width, height), width = Some(width), height = Some(height))
            view(style = OverChecker()) { children }
        }
    }
}

/// A block of one colour, over a checkerboard when it lets it show.
#[component]
pub(crate) fn Swatch(
    #[prop(required, static)] color: String,
    #[prop(static)] width: f32,
    #[prop(static)] height: f32,
) -> Element {
    let alpha = data::has_alpha(&color);
    let paint = move || StyleRules {
        width: Some(Length::Px(width).into()),
        height: Some(Length::Px(height).into()),
        background: Some(Tokenized::Literal(Color(color.clone()))),
        ..Default::default()
    };
    let painted = ui! { view(style = paint) {} };
    let painted = match alpha {
        true => ui! { OnChecker(width = width, height = height) { painted } },
        false => painted,
    };
    ui! {
        view(style = SwatchSeat(), test_id = "studio-swatch") { painted }
    }
}

/// A token or theme file's page.
#[component]
pub(crate) fn ThemeFilePage(#[prop(required, static)] s: Studio) -> Element {
    let page = memo(move || {
        let themes = s.themes.get();
        let current = s.current.get();
        let entry = themes.iter().find(|e| e.path == current)?.clone();
        let is_set = entry.kind == data::TOKEN_SET;
        // The token set's page shows the default theme's values.
        let of = match is_set {
            true => data::default_theme(&themes)?.clone(),
            false => entry.clone(),
        };
        let good = s.theming.good.get();
        let mut shown = data::shown(&of, &good);
        if is_set {
            shown = shown.or_as_it_is(&of);
            // The set's check covers every theme that fills it, so it
            // repeats the default theme's own findings.
            if entry.errors > 0 {
                shown.stale = true;
                let own = std::mem::replace(&mut shown.problems, entry.problems.clone());
                shown.problems.extend(own.into_iter().filter(|p| !entry.problems.contains(p)));
            }
        }
        let labels = s.labels.get().theme_words;
        let mut model = model_of(s, &of, &shown, &labels);
        if is_set {
            data::mark_not_set(&mut model, &entry.groups, &data::all_themes(&themes, &good));
        }
        Some((entry, of, shown, model))
    });
    let words = s.labels.get().theme_words;
    ui! {
        view(style = PageSeat(), test_id = "studio-theme-file") {
            scroll_view(style = PageScroll()) {
                Stack(padding = StackPadding::Lg, gap = StackGap::Lg) {
                    match page.get() {
                        Some((entry, of, shown, model)) => {
                            PageHead(s = s, entry = entry.clone(), resolved = shown.resolved.clone(), tokens = model.tokens, tones = model.tone_count)
                            if shown.stale {
                                ThemeProblems(s = s, path = entry.path.clone(), name = entry.name.clone().unwrap_or_default(), shown = shown.clone())
                            }
                            PageBody(s = s, path = of.path.clone(), model = model.clone())
                        }
                        None => {
                            // idealyst-lint-disable-next-line prefer-list-states -- the stage holds a page, not a list's rows
                            StateMessage(title = words.no_theme_title.clone(), body = Some(words.no_theme_body.clone()), test_id = "studio-no-theme")
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn PageHead(
    #[prop(required, static)] s: Studio,
    #[prop(required, static)] entry: Entry,
    #[prop(static)] resolved: Option<Resolved>,
    #[prop(static)] tokens: usize,
    #[prop(static)] tones: usize,
) -> Element {
    let labels = s.labels.get();
    let words = labels.theme_words.clone();
    let name = entry.name.clone().unwrap_or_else(|| logic::stem(&entry.path));
    let line = if entry.kind == data::TOKEN_SET {
        Some(words.set_names.clone())
    } else {
        resolved.map(|r| format!("{} · {}", summary(&r, &words, ", "), (words.counts)(tokens, tones)))
    };
    let path = entry.path.clone();
    let copied: Rc<dyn Fn() -> String> = {
        let path = path.clone();
        Rc::new(move || path.clone())
    };
    let default = entry.default;
    let tag = words.default_tag.clone();
    ui! {
        Stack(gap = StackGap::Xs) {
            Stack(axis = StackAxis::Row, gap = StackGap::Sm, align = StackAlign::Center, justify = StackJustify::Between, wrap = true) {
                Stack(axis = StackAxis::Row, gap = StackGap::Sm, align = StackAlign::Center) {
                    Typography(content = name, kind = TypographyKind::H3)
                    if default {
                        Tag(label = tag.clone(), test_id = Some("studio-default-theme"))
                    }
                }
                CopyForAgent(text = copied, labels = labels.clone(), test_id = Some("studio-theme-copy"))
            }
            if let Some(line) = line.clone() {
                Typography(content = line, kind = TypographyKind::BodySm, muted = true)
            }
            Typography(content = path, kind = TypographyKind::Caption, muted = true, font = Some(FontFamily::System(MONO_FONT_STACK.into())))
        }
    }
}

/// A card's width, and the columns' least width.
const CARD: f32 = 214.0;
const CARD_SWATCH: f32 = 56.0;
/// The border round a card's swatch row, and round each swatch's seat.
const SWATCH_BORDER: f32 = 1.0;
const COLUMN: f32 = 360.0;

#[component]
fn PageBody(#[prop(required, static)] s: Studio, #[prop(required, static)] path: String, #[prop(required, static)] model: ThemeModel) -> Element {
    let phone = s.form() == Form::Phone;
    let words = s.labels.get().theme_words;
    let colors: Vec<Group> = model.groups.iter().filter(|g| g.color).cloned().collect();
    let others: Vec<Group> = model.groups.iter().filter(|g| !g.color).cloned().collect();
    let half = move || StyleRules {
        flex_direction: Some(FlexDirection::Column),
        flex_grow: Some(1.0.into()),
        flex_basis: Some(Length::Percent(if phone { 100.0 } else { 45.0 }).into()),
        min_width: Some(Length::Px(0.0).into()),
        ..Default::default()
    };
    let open = signal(BTreeSet::<String>::new());
    let row_path = path.clone();
    let tone_path = path.clone();
    ui! {
        Stack(gap = StackGap::Lg) {
            for group in colors, key = group.name.clone() {
                ColorGroup(s = s, path = path.clone(), group = group.clone(), phone = phone)
            }
            view(style = Wrapped()) {
                for group in others, key = group.name.clone() {
                    Column(s = s, path = row_path.clone(), group = group.clone(), heading = heading(&group, &words), phone = phone)
                }
            }
            view(style = Wrapped()) {
                for section in model.tones, key = section.name.clone() {
                    view(style = half) {
                        ToneTree(s = s, path = tone_path.clone(), section = section.clone(), open = open)
                    }
                }
            }
        }
    }
}

/// A colour group's cards.
#[component]
fn ColorGroup(#[prop(required, static)] s: Studio, #[prop(required, static)] path: String, #[prop(required, static)] group: Group, #[prop(static)] phone: bool) -> Element {
    ui! {
        Stack(gap = StackGap::Sm) {
            Typography(content = group.name.clone(), kind = TypographyKind::Overline, muted = true)
            view(style = Wrapped()) {
                for row in group.rows, key = row.token.clone() {
                    ColorCard(s = s, path = path.clone(), row = row.clone(), phone = phone)
                }
            }
        }
    }
}

/// Another group as a column of the tab's rows, then the tokens a theme
/// gives no value.
#[component]
fn Column(
    #[prop(required, static)] s: Studio,
    #[prop(required, static)] path: String,
    #[prop(required, static)] group: Group,
    #[prop(required, static)] heading: String,
    #[prop(static)] phone: bool,
) -> Element {
    let column = move || StyleRules {
        flex_direction: Some(FlexDirection::Column),
        flex_grow: Some(1.0.into()),
        flex_basis: Some(if phone { Length::Percent(100.0) } else { Length::Px(COLUMN) }.into()),
        min_width: Some(if phone { Length::Px(0.0) } else { Length::Px(COLUMN) }.into()),
        ..Default::default()
    };
    let lacking: Vec<Row> = group.rows.iter().filter(|r| r.not_set.is_some()).cloned().collect();
    ui! {
        view(style = column) {
            TabGroup(s = s, path = path, group = group, heading = heading)
            for row in lacking, key = row.token.clone() {
                NotSet(s = s, row = row.clone())
            }
        }
    }
}

#[component]
fn NotSet(#[prop(required, static)] s: Studio, #[prop(required, static)] row: Row) -> Element {
    let words = s.labels.get().theme_words;
    let line = format!("{}: {}", row.token, (words.not_set)(row.not_set.as_deref().unwrap_or_default()));
    ui! { Typography(content = line, kind = TypographyKind::Caption, tone = Some(tone::Danger.into())) }
}

/// A colour's card: a swatch split by mode, the name, each mode's value (a
/// press copies it) and the formula.
#[component]
fn ColorCard(
    #[prop(required, static)] s: Studio,
    #[prop(required, static)] path: String,
    #[prop(required, static)] row: Row,
    #[prop(static)] phone: bool,
) -> Element {
    let words = s.labels.get().theme_words;
    let card = move || StyleRules {
        width: Some(if phone { Length::Percent(48.0) } else { Length::Px(CARD) }.into()),
        ..Default::default()
    };
    // Each part keeps the card's share, less the borders of the row and of
    // its own seat. A phone's card is narrower than the parts add up to:
    // the seats shrink and clip them.
    let card_inside = if phone { CARD / 2.0 } else { CARD } - 2.0 * SWATCH_BORDER;
    let part = card_inside / row.colors.len().max(1) as f32 - 2.0 * SWATCH_BORDER;
    let not_set = row.not_set.as_deref().map(|theme| (words.not_set)(theme));
    let note: Vec<String> = row.formula.iter().cloned().chain(row.was.iter().map(|w| (words.was)(w))).collect();
    let note = (!note.is_empty()).then(|| note.join(" · "));
    let changed = row.was.is_some();
    let dot_label = words.changed.clone();
    let colors = row.colors.clone();
    let hexes = row.colors.clone();
    let token = row.token.clone();
    ui! {
        view(style = card, test_id = "studio-color-card") {
            Stack(gap = StackGap::Xs) {
                view(style = CardSwatch()) {
                    for color in colors.into_iter().enumerate().collect::<Vec<_>>(), key = color.0 {
                        Swatch(color = color.1.hex.clone(), width = part, height = CARD_SWATCH)
                    }
                }
                Stack(axis = StackAxis::Row, gap = StackGap::Xs, align = StackAlign::Center) {
                    if changed {
                        view(style = ChangedDot(), test_id = "studio-token-changed") {}.a11y_label(dot_label.clone())
                    }
                    Typography(content = token.clone(), kind = TypographyKind::Caption, font = Some(FontFamily::System(MONO_FONT_STACK.into())))
                }
                Stack(axis = StackAxis::Row, gap = StackGap::Xs, wrap = true) {
                    for color in hexes.into_iter().enumerate().collect::<Vec<_>>(), key = color.0 {
                        HexButton(s = s, path = path.clone(), token = token.clone(), hex = color.1.hex.clone(), mode = color.1.mode.clone())
                    }
                }
                if let Some(note) = note.clone() {
                    Typography(content = note, kind = TypographyKind::Caption, muted = true)
                }
                if let Some(line) = not_set.clone() {
                    Typography(content = line, kind = TypographyKind::Caption, tone = Some(tone::Danger.into()))
                }
            }
        }
    }
}

#[component]
fn HexButton(
    #[prop(required, static)] s: Studio,
    #[prop(required, static)] path: String,
    #[prop(required, static)] token: String,
    #[prop(required, static)] hex: String,
    #[prop(required, static)] mode: String,
) -> Element {
    let press: Rc<dyn Fn()> = {
        let (path, token, hex, mode) = (path.clone(), token.clone(), hex.clone(), mode.clone());
        Rc::new(move || copy_value(s, path.clone(), token.clone(), hex.clone(), mode.clone()))
    };
    ui! { Button(label = hex.clone(), on_click = press, variant = ButtonVariant::Ghost, size = ButtonSize::Sm) }
}

stylesheet! {
    PageSeat<idea_ui::IdeaThemeRef> {
        base(t) {
            flex_direction: FlexDirection::Column,
            flex_grow: 1.0,
            min_height: Length::Px(0.0),
            min_width: Length::Px(0.0),
            background: t.color.surface(),
        }
    }
}

stylesheet! {
    PageScroll<idea_ui::IdeaThemeRef> {
        base(_t) {
            flex_grow: 1.0,
            flex_shrink: 1.0,
            flex_basis: Length::Px(0.0),
            min_height: Length::Px(0.0),
        }
    }
}

stylesheet! {
    Wrapped<idea_ui::IdeaThemeRef> {
        base(t) {
            flex_direction: FlexDirection::Row,
            flex_wrap: FlexWrap::Wrap,
            gap: t.spacing.md(),
        }
    }
}

stylesheet! {
    CardSwatch<idea_ui::IdeaThemeRef> {
        base(t) {
            flex_direction: FlexDirection::Row,
            overflow: Overflow::Hidden,
            border_radius: t.radius.md(),
            border_width: SWATCH_BORDER,
            border_color: t.color.border(),
        }
    }
}

stylesheet! {
    SwatchSeat<idea_ui::IdeaThemeRef> {
        base(t) {
            overflow: Overflow::Hidden,
            // Shrinks below its block where a card is narrower than its
            // swatches, keeping its own border in sight.
            flex_shrink: 1.0,
            min_width: Length::Px(0.0),
            border_width: SWATCH_BORDER,
            border_color: t.color.border(),
        }
    }
}

stylesheet! {
    Bar<idea_ui::IdeaThemeRef> {
        base(t) {
            background: t.intent.primary.solid_bg(),
        }
    }
}

stylesheet! {
    OverChecker<idea_ui::IdeaThemeRef> {
        base(_t) {
            position: Position::Absolute,
            top: Length::Px(0.0),
            left: Length::Px(0.0),
        }
    }
}

stylesheet! {
    /// Where a row's changed dot goes.
    DotSeat<idea_ui::IdeaThemeRef> {
        base(_t) {
            width: Length::Px(DOT),
        }
    }
}

stylesheet! {
    /// Where a row's sample goes: wide enough for the widest.
    SampleSeat<idea_ui::IdeaThemeRef> {
        base(_t) {
            width: Length::Px(SAMPLE_WIDTH),
            flex_direction: FlexDirection::Row,
        }
    }
}

stylesheet! {
    Corner<idea_ui::IdeaThemeRef> {
        base(t) {
            border_width: 1.0,
            border_color: t.color.border(),
        }
    }
}

stylesheet! {
    ChangedDot<idea_ui::IdeaThemeRef> {
        base(t) {
            width: Length::Px(DOT),
            height: Length::Px(DOT),
            border_radius: t.radius.md(),
            background: t.intent.primary.solid_bg(),
        }
    }
}

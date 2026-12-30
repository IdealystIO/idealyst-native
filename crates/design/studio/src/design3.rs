//! A format-3 design's state and its settings-pane contents
//! (docs/specs/3868-design-primitives.md §4.2 Preview, §5.2, UI-7 to UI-9):
//! the theme and mode picked in the footer, and the opened component's
//! props, events and event log.
//!
//! - **Theme** and **mode** picks are kept while the page is open. The
//!   theme drawn is the picked one while the design offers it, else the
//!   default; the mode is the picked one while that theme has it, else
//!   System, else the theme's default.
//! - **Props**: one control per prop of the opened component, by its type
//!   ([`crate::logic::control_for`]). A value set here is held for its file
//!   while the page is open and sent to every frame, so phone and desktop
//!   show the same instance. With **Samples** on, a prop that would draw
//!   nothing holds a value made from its name ([`crate::logic::samples`]);
//!   a set value always wins.
//! - **Events it sends**: an optional event is bound (all start on) or left
//!   unset; a required one is always bound.
//! - **The `updates` pairing** (D-15): an event a frame reports whose
//!   prop declares `updates` sets that prop, and every frame redraws with
//!   it, so a placed Checkbox or Tabs responds to a click though the
//!   component itself never writes anything.
//! - **Event log**: each event and unrunnable call a frame reports, newest
//!   first, a repeat counted on its line.
//!
//! The words are [`PropsLabels`]. A format-2 design shows none of these.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use icons_lucide::X;
use idea_ui::{
    Autocomplete, Button, ButtonSize, ButtonVariant, ControlSize, ElementAlign, ElementSide, Field, FieldSize, IconButton,
    IconButtonVariant, List, ListItem, SegmentOption, SegmentedControl, Select, SelectOption, SelectSize, Stack, StackAlign,
    StackAxis, StackGap, StackJustify, Switch, Tag, Textarea, Tooltip, Typography, TypographyKind, MONO_FONT_STACK,
};
use idea_ui_layout::StateMessage;
use runtime_core::{
    component, effect, memo, rx, signal, stylesheet, ui, untrack, Element, FlexDirection, FontFamily, Length, Signal,
};
use serde_json::{json, Value as Json};

use crate::bridge;
use crate::logic::{self, ControlKind, Design3, Emitted, HarnessProp, LogLine, NumberError, Placed, SampleContext, ThemeChoice, Ty};
use crate::shell::Studio;

/// The most icon names an icon prop's list offers at once; typing narrows it.
const ICON_ROWS: usize = 50;
/// A line of the event log, and the most shown before it scrolls.
const LOG_LINE: f32 = 18.0;
const LOG_LINES_SHOWN: f32 = 6.0;

/// The settings pane's words (UI-7 to UI-9), English by default.
#[derive(Clone)]
pub struct PropsLabels {
    pub title: String,
    pub samples: String,
    /// One prop's button that returns it to unset.
    pub reset: String,
    pub reset_all: String,
    /// A prop's state when it holds a sample.
    pub sample: String,
    pub unset: String,
    pub on: String,
    pub off: String,
    pub cant_set: String,
    pub not_a_number: String,
    pub whole_numbers: String,
    pub add_item: String,
    pub no_props_title: String,
    pub no_props_body: String,
    pub screen_title: String,
    pub app_title: String,
    pub screen_body: String,
    pub placed_here: String,
    /// The tag on a placed component written in Rust.
    pub rust: String,
    pub events_sent: String,
    pub optional_event: String,
    pub log_title: String,
    pub clear: String,
    pub log_empty_component: String,
    pub log_empty_screen: String,
    pub not_run: String,
    pub not_run_tooltip: String,
    /// The stage's action under a drawing that draws nothing.
    pub turn_samples_on: String,
    /// A Rust component's props the format has no type for: `Set in Rust:
    /// {names}`.
    pub set_in_rust: Rc<dyn Fn(&str) -> String>,
    /// `Follows {event}`.
    pub follows: Rc<dyn Fn(&str) -> String>,
    pub between: Rc<dyn Fn(f64, f64) -> String>,
    pub at_least: Rc<dyn Fn(f64) -> String>,
    pub at_most: Rc<dyn Fn(f64) -> String>,
    /// A list's title: `{name} · {n} items`.
    pub items: Rc<dyn Fn(&str, usize) -> String>,
    /// A list inside a list item: `{n} items`.
    pub item_count: Rc<dyn Fn(usize) -> String>,
    /// A list item's row: `{i} · {text}`.
    pub item_row: Rc<dyn Fn(usize, &str) -> String>,
    pub remove_item: Rc<dyn Fn(usize) -> String>,
    /// The prop an event updated: `→ {prop}`.
    pub updated_to: Rc<dyn Fn(&str) -> String>,
    /// How many times a line came in a row: `×{n}`.
    pub repeated: Rc<dyn Fn(u32) -> String>,
}

impl PropsLabels {
    /// The English words.
    pub fn english() -> Self {
        PropsLabels {
            title: "Props".into(),
            samples: "Samples".into(),
            reset: "Reset".into(),
            reset_all: "Reset all".into(),
            sample: "Sample".into(),
            unset: "Unset".into(),
            on: "On".into(),
            off: "Off".into(),
            cant_set: "Can't be set here".into(),
            not_a_number: "Not a number".into(),
            whole_numbers: "Whole numbers only".into(),
            add_item: "Add item".into(),
            no_props_title: "No props to set".into(),
            no_props_body: "This component draws the same wherever it is placed. Its look still follows the theme.".into(),
            screen_title: "A screen takes no props".into(),
            app_title: "An app takes no props".into(),
            screen_body: "Open a component it places to try that component's props.".into(),
            placed_here: "Placed here".into(),
            rust: "Rust".into(),
            events_sent: "Events it sends".into(),
            optional_event: "Optional. Off draws it with nobody listening.".into(),
            log_title: "Events".into(),
            clear: "Clear".into(),
            log_empty_component: "Use the component in a frame. Each event it sends shows here.".into(),
            log_empty_screen: "Use the screen in a frame. Each action it runs shows here.".into(),
            not_run: "not run here".into(),
            not_run_tooltip: "This calls your app's Rust. The preview only records it.".into(),
            turn_samples_on: "Turn samples on".into(),
            set_in_rust: Rc::new(|names| format!("Set in Rust: {names}")),
            follows: Rc::new(|event| format!("Follows {event}")),
            between: Rc::new(|min, max| format!("Between {min} and {max}")),
            at_least: Rc::new(|min| format!("At least {min}")),
            at_most: Rc::new(|max| format!("At most {max}")),
            items: Rc::new(|name, n| format!("{name} · {n} items")),
            item_count: Rc::new(|n| format!("{n} items")),
            item_row: Rc::new(|i, text| format!("{i} · {text}")),
            remove_item: Rc::new(|i| format!("Remove item {i}")),
            updated_to: Rc::new(|prop| format!("→ {prop}")),
            repeated: Rc::new(|n| format!("×{n}")),
        }
    }
}

impl Default for PropsLabels {
    fn default() -> Self {
        Self::english()
    }
}

/// What a frame is sent is made from: the values set, the events off, the
/// samples switch, and what samples are made from.
#[derive(Clone)]
struct Inputs {
    theme: String,
    set: BTreeMap<String, Json>,
    off: BTreeSet<String>,
    samples: bool,
    images: Vec<String>,
}

/// What `i` sends a frame drawing `design`: its props and event bindings.
fn frame_state(design: &Design3, i: &Inputs) -> (BTreeMap<String, Json>, BTreeMap<String, bool>) {
    let theme = design.theme_for(&i.theme);
    let cx = SampleContext { theme: design.theme_choice(&theme), images: &i.images };
    (logic::sent_props(design, i.samples, cx, &i.set), logic::bindings(design, &i.off))
}

/// The harness's per-file state: values set and events turned off.
type Kept = (BTreeMap<String, Json>, BTreeSet<String>);

/// The format-3 state: page-lifetime signals, a copy of handles.
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct Format3 {
    /// The open design's controls, `None` for a format-2 design or before
    /// its first revision.
    pub(crate) design: Signal<Option<Design3>>,
    /// The mode picked (a picker id, `""` for none) and the theme (`""` for
    /// none); kept across files.
    pub(crate) look: Signal<String>,
    pub(crate) theme: Signal<String>,
    /// What the pickers show: the mode and theme drawn.
    pub(crate) mode_value: Signal<String>,
    pub(crate) theme_value: Signal<String>,
    /// The values set for the open file's props, as model literals by name.
    pub(crate) values: Signal<BTreeMap<String, Json>>,
    /// The open file's optional events turned off.
    pub(crate) off: Signal<BTreeSet<String>>,
    /// The other files' values and events, for when they open again.
    kept: Signal<BTreeMap<String, Kept>>,
    /// The file `values` and `off` belong to.
    path: Signal<String>,
    /// Whether empty props hold samples (D-59).
    pub(crate) samples: Signal<bool>,
    /// The project's images, which image samples and pickers read.
    pub(crate) images: Signal<Vec<String>>,
    /// The event log, newest first.
    pub(crate) events: Signal<Vec<LogLine>>,
}

impl Format3 {
    pub(crate) fn new() -> Self {
        Format3 {
            design: signal(None),
            look: signal(String::new()),
            theme: signal(String::new()),
            mode_value: signal(String::new()),
            theme_value: signal(String::new()),
            values: signal(BTreeMap::new()),
            off: signal(BTreeSet::new()),
            kept: signal(BTreeMap::new()),
            path: signal(String::new()),
            samples: signal(true),
            images: signal(Vec::new()),
            events: signal(Vec::new()),
        }
    }

    /// `path` opened: its props and events are what was set for it, and the
    /// log starts empty. A reconnect (the same path) keeps them. The theme,
    /// mode and samples switch stay as they are.
    pub(crate) fn open(self, path: &str) {
        self.design.set(None);
        let old = self.path.peek();
        if old == path {
            return;
        }
        let (values, off) = (self.values.peek(), self.off.peek());
        let next = self.kept.peek().get(path).cloned().unwrap_or_default();
        if !old.is_empty() {
            self.kept.update(|k| {
                let mut k = k.clone();
                k.insert(old.clone(), (values.clone(), off.clone()));
                k
            });
        }
        self.values.set(next.0);
        self.off.set(next.1);
        self.events.set(Vec::new());
        self.path.set(path.to_owned());
    }

    /// A revision arrived with `source`. Whether the renders must be
    /// mounted afresh: the design changed format, which a drawn frame
    /// can't take in place.
    pub(crate) fn on_source(self, source: &str) -> bool {
        let next = Design3::read(source);
        let was = self.design.peek();
        let remount = was.is_some() != next.is_some();
        if was != next {
            self.design.set(next);
        }
        remount
    }

    /// Keep the pickers' values at what is drawn.
    pub(crate) fn watch_pickers(self) {
        effect(move || {
            let theme = self.drawn_theme().unwrap_or_default();
            let mode = self.mode_choice().unwrap_or_default();
            untrack(|| {
                if self.theme_value.peek() != theme {
                    self.theme_value.set(theme.clone());
                }
                if self.mode_value.peek() != mode {
                    self.mode_value.set(mode.clone());
                }
            });
        });
    }

    /// The theme drawn. TRACKED.
    pub(crate) fn drawn_theme(self) -> Option<String> {
        let picked = self.theme.get();
        self.design.get().map(|d| d.theme_for(&picked)).filter(|t| !t.is_empty())
    }

    /// The drawn theme's modes. TRACKED.
    pub(crate) fn theme_choice(self) -> Option<ThemeChoice> {
        let theme = self.drawn_theme()?;
        self.design.get()?.theme_choice(&theme).cloned()
    }

    /// The mode drawn, as a picker id. TRACKED.
    pub(crate) fn mode_choice(self) -> Option<String> {
        self.theme_choice().map(|t| logic::mode_for(&t, &self.look.get()))
    }

    /// The sample `name` holds, if samples are on and it has one. TRACKED.
    fn sample_of(self, name: &str) -> Option<Json> {
        if !self.samples.get() {
            return None;
        }
        let theme = self.theme_choice();
        let images = self.images.get();
        let design = self.design.get()?;
        logic::samples(&design, SampleContext { theme: theme.as_ref(), images: &images }).remove(name)
    }

    /// What prop `name` draws with: the value set, else its sample, else
    /// `default`. TRACKED.
    fn shown(self, name: &str, default: Option<&Json>) -> Option<Json> {
        self.values.with(|v| v.get(name).cloned()).or_else(|| self.sample_of(name)).or_else(|| default.cloned())
    }

    fn inputs(self) -> Inputs {
        Inputs {
            theme: self.theme.peek(),
            set: self.values.peek(),
            off: self.off.peek(),
            samples: self.samples.peek(),
            images: self.images.peek(),
        }
    }

    /// The request a frame reads for `source` at `route`. Read from the
    /// source itself and the committed theme and props: a signal written
    /// earlier in this turn (a revision's own `on_source`) reads its old
    /// value until the flush.
    pub(crate) fn request(self, source: &str, route: Option<&str>) -> String {
        Self::request_with(source, route, &self.inputs())
    }

    fn request_with(source: &str, route: Option<&str>, i: &Inputs) -> String {
        match Design3::read(source) {
            Some(d) => {
                let theme = Some(d.theme_for(&i.theme)).filter(|t| !t.is_empty());
                let (props, events) = frame_state(&d, i);
                logic::request3(source, route, theme.as_deref(), &props, &events)
            }
            None => logic::request(source, route),
        }
    }

    /// Rewrite the request the frames read and tell the drawn ones, so a
    /// frame mounted later starts as they are. `i` is passed in, not read
    /// back: the caller has just staged it.
    fn push(i: &Inputs) {
        let request: Json = serde_json::from_str(&bridge::request()).unwrap_or_default();
        let Some(source) = request["source"].as_str() else { return };
        bridge::set_request(Self::request_with(source, request["route"].as_str(), i));
        if let Some(design) = Design3::read(source) {
            let (props, events) = frame_state(&design, i);
            bridge::control_all(&json!({"props": props, "events": events}).to_string());
        }
    }

    /// Tell the drawn frames the props and events `source` gets: a revision
    /// taken in place may add a prop with a sample or an event.
    pub(crate) fn send(self, source: &str) {
        if let Some(design) = Design3::read(source) {
            let (props, events) = frame_state(&design, &self.inputs());
            bridge::control_all(&json!({"props": props, "events": events}).to_string());
        }
    }

    /// Pick theme `name` in every frame.
    pub(crate) fn pick_theme(self, name: String) {
        if self.theme.peek() == name {
            return;
        }
        bridge::control_all(&json!({"theme": name}).to_string());
        Self::push(&Inputs { theme: name.clone(), ..self.inputs() });
        self.theme.set(name);
    }

    /// Pick a mode: the frames follow ([`crate::shell::watch_state`]).
    pub(crate) fn pick_look(self, id: String) {
        self.look.set(id);
    }

    /// The project's images changed.
    pub(crate) fn set_images(self, images: Vec<String>) {
        if self.images.peek() != images {
            Self::push(&Inputs { images: images.clone(), ..self.inputs() });
            self.images.set(images);
        }
    }

    pub(crate) fn set_samples(self, on: bool) {
        if self.samples.peek() != on {
            Self::push(&Inputs { samples: on, ..self.inputs() });
            self.samples.set(on);
        }
    }

    /// Set prop `name` to `value` (`None`: back to unset).
    fn set(self, name: &str, value: Option<Json>) {
        let mut set = self.values.peek();
        let changed = match value {
            Some(v) => set.insert(name.to_owned(), v.clone()) != Some(v),
            None => set.remove(name).is_some(),
        };
        if changed {
            Self::push(&Inputs { set: set.clone(), ..self.inputs() });
            self.values.set(set);
        }
    }

    /// Bind event `name` (`on`) or leave it unset.
    fn bind(self, name: &str, on: bool) {
        let mut off = self.off.peek();
        let changed = if on { off.remove(name) } else { off.insert(name.to_owned()) };
        if changed {
            Self::push(&Inputs { off: off.clone(), ..self.inputs() });
            self.off.set(off);
        }
    }

    /// Whether anything is set, for **Reset all**. TRACKED.
    fn any_set(self) -> bool {
        !self.values.with(BTreeMap::is_empty) || !self.off.with(BTreeSet::is_empty)
    }

    /// **Reset all**: set props and events go; the samples switch stays.
    fn reset_all(self) {
        if !self.values.peek().is_empty() || !self.off.peek().is_empty() {
            Self::push(&Inputs { set: BTreeMap::new(), off: BTreeSet::new(), ..self.inputs() });
            self.values.set(BTreeMap::new());
            self.off.set(BTreeSet::new());
        }
    }

    /// A frame reported an `emit` or a call it can't run: log it, and hold
    /// the value an event reports for the prop it `updates`.
    pub(crate) fn on_event(self, data: &str) {
        let (Some(emitted), Some(design)) = (Emitted::parse(data), self.design.peek()) else { return };
        let updated = logic::paired(&design, &self.values.peek(), &emitted);
        let (line, not_run) = (emitted.line(), emitted.call);
        let prop = updated.as_ref().map(|(prop, _)| prop.clone());
        self.events.update(|log| logic::logged(log, line.clone(), prop.clone(), not_run));
        if let Some((_, set)) = updated {
            if set != self.values.peek() {
                Self::push(&Inputs { set: set.clone(), ..self.inputs() });
                self.values.set(set);
            }
        }
    }

    /// Whether the log has anything to show for the open design. TRACKED.
    pub(crate) fn logs(self) -> bool {
        self.events.with(|e| !e.is_empty())
            || self.design.get().is_some_and(|d| d.kind != "component" || d.calls || d.events().next().is_some())
    }
}

// ---- the Props tab -----------------------------------------------------------

/// The Props tab's body: the opened component's props and events, or why a
/// screen or app has none, then what it places.
#[component]
pub(crate) fn HarnessPanel(#[prop(required, static)] s: Studio, #[prop(static)] labels: PropsLabels) -> Element {
    let f = s.d3;
    ui! {
        // Rebuilt for each revision, and each theme (tone and token choices).
        match f.design.get().map(|d| (d, f.drawn_theme())) {
            Some((design, _theme)) => {
                Panel(s = s, design = design.clone(), labels = labels.clone())
            }
            None => {}
        }
    }
}

#[component]
fn Panel(#[prop(required, static)] s: Studio, #[prop(required, static)] design: Design3, #[prop(static)] labels: PropsLabels) -> Element {
    let f = s.d3;
    let props: Vec<HarnessProp> = design.values().cloned().collect();
    let events: Vec<HarnessProp> = design.events().cloned().collect();
    let component_kind = design.kind == "component";
    let nothing = design.props.is_empty();
    let places = design.places.clone();
    let heading = component_kind && !props.is_empty();
    let blank = if !component_kind {
        let title = if design.kind == "app" { labels.app_title.clone() } else { labels.screen_title.clone() };
        Some((title, labels.screen_body.clone()))
    } else if nothing && design.rust_props.is_empty() {
        Some((labels.no_props_title.clone(), labels.no_props_body.clone()))
    } else {
        None
    };
    let names: Vec<String> = design.rust_props.iter().map(|p| format!("`{p}`")).collect();
    let in_rust = (!names.is_empty()).then(|| {
        let line = (labels.set_in_rust)(&names.join(", "));
        ui! { Typography(content = line, kind = TypographyKind::Caption, muted = true, test_id = "studio-rust-props") }
    });
    // Each section takes its own copy of the words.
    let heading = heading.then(|| ui! { Heading(f = f, labels = labels.clone()) });
    let blank = blank.map(|(title, body)| ui! { StateMessage(title = title, body = Some(body), test_id = "studio-no-props") });
    let events = (!events.is_empty()).then(|| ui! { Events(f = f, events = events, labels = labels.clone()) });
    let places = (!places.is_empty()).then(|| ui! { PlacedHere(s = s, places = places, labels = labels.clone()) });
    ui! {
        view(test_id = "studio-props") {
            Stack(gap = StackGap::Md) {
                heading
                blank
                for prop in props {
                    PropRow(f = f, prop = prop.clone(), labels = labels.clone())
                }
                in_rust
                events
                places
            }
        }
    }
}

/// **Props**, the **Samples** switch and **Reset all**.
#[component]
fn Heading(#[prop(required, static)] f: Format3, #[prop(static)] labels: PropsLabels) -> Element {
    let samples = signal(untrack(|| f.samples.get()));
    effect(move || {
        let on = f.samples.get();
        untrack(|| {
            if samples.peek() != on {
                samples.set(on);
            }
        });
    });
    let toggle: Rc<dyn Fn(bool)> = Rc::new(move |on| {
        samples.set(on);
        f.set_samples(on);
    });
    let reset: Rc<dyn Fn()> = Rc::new(move || f.reset_all());
    let idle = rx!(!f.any_set());
    ui! {
        Stack(axis = StackAxis::Row, gap = StackGap::Sm, align = StackAlign::Center, justify = StackJustify::Between, wrap = true) {
            Typography(content = labels.title.clone(), kind = TypographyKind::Overline, muted = true)
            Stack(axis = StackAxis::Row, gap = StackGap::Sm, align = StackAlign::Center) {
                Switch(label = Some(labels.samples.clone()), value = samples, on_change = toggle, size = ControlSize::Sm, test_id = Some("studio-samples"))
                Button(label = labels.reset_all.clone(), on_click = reset, size = ButtonSize::Sm, variant = ButtonVariant::Ghost, disabled = idle)
            }
        }
    }
}

/// Where a control reads its value and writes it: the prop itself, a field
/// of a record, or a field of a list item. `get` is tracked.
#[derive(Clone)]
struct Binding {
    get: Rc<dyn Fn() -> Option<Json>>,
    set: Rc<dyn Fn(Option<Json>)>,
}

impl Binding {
    fn field(&self, key: String) -> Binding {
        let (get, parent, k) = (self.get.clone(), self.clone(), key.clone());
        Binding {
            get: Rc::new(move || logic::field_of(get().as_ref(), &k)),
            set: Rc::new(move |v| (parent.set)(Some(logic::with_field(untrack(|| (parent.get)()).as_ref(), &key, v)))),
        }
    }

    fn item(&self, i: usize) -> Binding {
        let (get, parent) = (self.get.clone(), self.clone());
        Binding {
            get: Rc::new(move || logic::items_of(get().as_ref()).get(i).cloned()),
            set: Rc::new(move |v| {
                let mut items = logic::items_of(untrack(|| (parent.get)()).as_ref());
                if let (Some(slot), Some(v)) = (items.get_mut(i), v) {
                    *slot = v;
                    (parent.set)(Some(logic::list_of(items)));
                }
            }),
        }
    }
}

/// One of the component's own props: its name and state, its control, its
/// doc.
#[component]
fn PropRow(#[prop(required, static)] f: Format3, #[prop(required, static)] prop: HarnessProp, #[prop(static)] labels: PropsLabels) -> Element {
    let binding = {
        let (name, default) = (prop.name.clone(), prop.default.clone());
        let written = prop.name.clone();
        Binding { get: Rc::new(move || f.shown(&name, default.as_ref())), set: Rc::new(move |v| f.set(&written, v)) }
    };
    let follows = f.design.peek().and_then(|d| d.updated_by(&prop.name).map(str::to_owned));
    let name = prop.name.clone();
    let is_set = {
        let name = name.clone();
        memo(move || f.values.with(|v| v.contains_key(&name)))
    };
    let sampled = {
        let name = name.clone();
        memo(move || !f.values.with(|v| v.contains_key(&name)) && f.sample_of(&name).is_some())
    };
    let reset: Rc<dyn Fn()> = {
        let name = name.clone();
        Rc::new(move || f.set(&name, None))
    };
    // Each closure below owns its words.
    let (follows_word, reset_word, sample_word) = (labels.follows.clone(), labels.reset.clone(), labels.sample.clone());
    let following = follows.map(|event| follows_word(&event));
    let following = following.map(|line| ui! { Typography(content = line, kind = TypographyKind::Overline, muted = true) });
    let state = ui! {
        Stack(axis = StackAxis::Row, gap = StackGap::Xs, align = StackAlign::Center) {
            following
            match (is_set.get(), sampled.get()) {
                (true, _) => {
                    Button(label = reset_word.clone(), on_click = reset.clone(), size = ButtonSize::Sm, variant = ButtonVariant::Ghost)
                }
                (false, true) => {
                    Typography(content = sample_word.clone(), kind = TypographyKind::Overline, muted = true)
                }
                _ => {}
            }
        }
    };
    ui! { Editor(f = f, prop = prop, binding = binding, state = Some(state), in_item = false, labels = labels) }
}

/// The keys a `choice`, `tone` or `token` prop offers in the drawn theme.
fn keys_of(f: Format3, ty: &Ty) -> Vec<String> {
    match ty {
        Ty::Choice(keys) => keys.clone(),
        Ty::Tone(group) => untrack(|| f.theme_choice()).and_then(|t| t.tones.get(group).cloned()).unwrap_or_default(),
        Ty::Token(kind) => untrack(|| f.theme_choice())
            .map(|t| t.tokens.iter().filter(|(_, k)| *k == kind).map(|(name, _)| name.clone()).collect())
            .unwrap_or_default(),
        _ => Vec::new(),
    }
}

/// The literal of `ty` a control's `text` sets; `""` is unset for the types
/// that can't hold nothing.
fn literal_of(ty: &Ty, text: &str) -> Option<Json> {
    match ty {
        Ty::Text => Some(json!({"text": text})),
        _ if text.is_empty() => None,
        Ty::Bool => Some(json!({"bool": text == "true"})),
        Ty::Choice(_) => Some(json!({"choice": text})),
        Ty::Tone(_) => Some(json!({"tone": text})),
        Ty::Token(_) => Some(json!({"token": text})),
        Ty::Icon => Some(json!({"icon": text.trim()})),
        Ty::Image => Some(json!({"image": text.trim()})),
        _ => None,
    }
}

/// A signal holding `binding`'s value as a control's text, following it
/// whenever the value itself changes (a reset, a sample, an event).
fn text_of(binding: &Binding) -> Signal<String> {
    let get = binding.get.clone();
    let now = untrack(|| get());
    let text = signal(now.as_ref().map(logic::literal_text).unwrap_or_default());
    let last = RefCell::new(now);
    effect(move || {
        let now = get();
        if *last.borrow() != now {
            let shown = now.as_ref().map(logic::literal_text).unwrap_or_default();
            last.replace(now);
            untrack(|| {
                if text.peek() != shown {
                    text.set(shown.clone());
                }
            });
        }
    });
    text
}

/// A change to a control's text: show it, and set the literal it reads as.
fn typed(ty: &Ty, text: Signal<String>, binding: &Binding) -> Rc<dyn Fn(String)> {
    let (ty, set) = (ty.clone(), binding.set.clone());
    Rc::new(move |value: String| {
        text.set(value.clone());
        set(literal_of(&ty, &value));
    })
}

/// One value of a type: its name (with `state`), the control, the doc.
#[component]
fn Editor(
    #[prop(required, static)] f: Format3,
    #[prop(required, static)] prop: HarnessProp,
    #[prop(required, static)] binding: Binding,
    #[prop(static)] state: Option<Element>,
    #[prop(static)] in_item: bool,
    #[prop(static)] labels: PropsLabels,
) -> Element {
    let keys = keys_of(f, &prop.ty);
    let kind = logic::control_for(&prop.ty, prop.optional, &keys, in_item);
    let name = prop.name.clone();
    let doc = prop.doc.clone();
    let unset = prop.optional.then(|| labels.unset.clone());
    let mut state = state;
    let control: Element = match kind {
        ControlKind::Switch => {
            let on = signal(untrack(|| (binding.get)()).is_some_and(|v| v["bool"] == true));
            let get = binding.get.clone();
            effect(move || {
                let now = get().is_some_and(|v| v["bool"] == true);
                untrack(|| {
                    if on.peek() != now {
                        on.set(now);
                    }
                });
            });
            let set = binding.set.clone();
            let toggle: Rc<dyn Fn(bool)> = Rc::new(move |value| {
                on.set(value);
                set(Some(json!({"bool": value})));
            });
            ui! { Switch(value = on, on_change = toggle, size = ControlSize::Sm, accessibility_label = Some(name.clone())) }
        }
        ControlKind::BoolSelect => {
            let text = text_of(&binding);
            let change = typed(&prop.ty, text, &binding);
            let options = vec![
                SelectOption::new("", labels.unset.clone()),
                SelectOption::new("true", labels.on.clone()),
                SelectOption::new("false", labels.off.clone()),
            ];
            ui! { view { Select(value = text, on_change = change, options = options, size = SelectSize::Sm) }.a11y_label(name.clone()) }
        }
        ControlKind::Segments => {
            let text = text_of(&binding);
            let change = typed(&prop.ty, text, &binding);
            let options: Vec<SegmentOption> = keys.iter().map(|k| SegmentOption::new(k.clone(), k.clone())).collect();
            ui! {
                view {
                    SegmentedControl(value = rx!(text.get()), on_change = change, options = options, size = ControlSize::Sm, block = true)
                }.a11y_label(name.clone())
            }
        }
        ControlKind::Select => {
            let text = text_of(&binding);
            let change = typed(&prop.ty, text, &binding);
            let options: Vec<SelectOption> = keys.iter().map(|k| SelectOption::new(k.clone(), k.clone())).collect();
            ui! {
                view { Select(value = text, on_change = change, options = options, size = SelectSize::Sm, placeholder = unset.clone()) }
                    .a11y_label(name.clone())
            }
        }
        ControlKind::Text => {
            let text = text_of(&binding);
            let change = typed(&prop.ty, text, &binding);
            if untrack(|| text.get()).contains('\n') {
                ui! { Textarea(value = text, on_change = change, rows = 2u32, max_rows = 5u32, size = FieldSize::Sm, placeholder = unset.clone(), accessibility_label = Some(name.clone())) }
            } else {
                ui! { Field(value = text, on_change = change, size = FieldSize::Sm, placeholder = unset.clone(), accessibility_label = Some(name.clone())) }
            }
        }
        ControlKind::Number => ui! { NumberField(prop = prop.clone(), binding = binding.clone(), labels = labels.clone()) },
        ControlKind::IconSearch => ui! { IconField(binding = binding.clone(), placeholder = unset.clone(), name = name.clone()) },
        ControlKind::ImageSearch => ui! { ImageField(f = f, binding = binding.clone(), placeholder = unset.clone(), name = name.clone()) },
        ControlKind::Record => {
            let fields = match &prop.ty {
                Ty::Record(fields) => fields.clone(),
                _ => Vec::new(),
            };
            ui! {
                view(style = Indent()) {
                    Stack(gap = StackGap::Sm) {
                        for field in fields {
                            Editor(f = f, prop = HarnessProp::new(&field.0, field.1.clone()), binding = binding.field(field.0.clone()), in_item = in_item, labels = labels.clone())
                        }
                    }
                }
            }
        }
        ControlKind::List => ui! { ListEditor(f = f, prop = prop.clone(), binding = binding.clone(), state = state.take(), labels = labels.clone()) },
        ControlKind::ReadOnly => {
            let get = binding.get.clone();
            let count = labels.item_count.clone();
            let line = rx!(match get() {
                Some(v) if v.get("list").is_some() => count(logic::items_of(Some(&v)).len()),
                Some(v) => logic::one_line(&v),
                None => String::new(),
            });
            ui! { Typography(content = line, kind = TypographyKind::Caption, muted = true) }
        }
        ControlKind::Unknown => {
            let get = binding.get.clone();
            let value = rx!(get().map(|v| v.to_string()).unwrap_or_default());
            ui! {
                Stack(gap = StackGap::Xs) {
                    Typography(content = value, kind = TypographyKind::Caption, muted = true, font = Some(FontFamily::System(MONO_FONT_STACK.into())))
                    Typography(content = labels.cant_set.clone(), kind = TypographyKind::Caption, muted = true)
                }
            }
        }
    };
    // A switch sits on the name's own line; a list carries its own title.
    let inline = kind == ControlKind::Switch;
    let titled = kind == ControlKind::List;
    let (beside, below) = if inline { (Some(control), None) } else { (None, Some(control)) };
    let header = (!titled).then(|| {
        let shown_name = name;
        let mut trailing: Vec<Element> = state.into_iter().collect();
        trailing.extend(beside);
        ui! {
            Stack(axis = StackAxis::Row, gap = StackGap::Sm, align = StackAlign::Center, justify = StackJustify::Between, wrap = true) {
                Typography(content = shown_name, kind = TypographyKind::BodySm)
                Stack(axis = StackAxis::Row, gap = StackGap::Sm, align = StackAlign::Center) {
                    trailing
                }
            }
        }
    });
    let note = (!doc.is_empty()).then(|| ui! { Typography(content = doc, kind = TypographyKind::Overline, muted = true) });
    ui! {
        Stack(gap = StackGap::Xs) {
            header
            below
            note
        }
    }
}

/// A number field: a number in limits is set; anything else keeps the last
/// good value and says why.
#[component]
fn NumberField(#[prop(required, static)] prop: HarnessProp, #[prop(required, static)] binding: Binding, #[prop(static)] labels: PropsLabels) -> Element {
    let text = text_of(&binding);
    let error: Signal<Option<String>> = signal(None);
    // A value from elsewhere (a reset) drops the reason.
    let get = binding.get.clone();
    let (min, max, integer) = (prop.min, prop.max, prop.integer);
    effect(move || {
        let now = get();
        untrack(|| {
            if logic::number_value(&text.peek(), min, max, integer).ok() == now && error.peek().is_some() {
                error.set(None);
            }
        });
    });
    let set = binding.set.clone();
    let optional = prop.optional;
    let words = labels.clone();
    let change: Rc<dyn Fn(String)> = Rc::new(move |value: String| {
        text.set(value.clone());
        if value.trim().is_empty() && optional {
            error.set(None);
            return set(None);
        }
        match logic::number_value(&value, min, max, integer) {
            Ok(literal) => {
                error.set(None);
                set(Some(literal));
            }
            Err(why) => error.set(Some(match (why, min, max) {
                (NumberError::NotANumber, ..) => words.not_a_number.clone(),
                (NumberError::Whole, ..) => words.whole_numbers.clone(),
                (NumberError::Range, Some(min), Some(max)) => (words.between)(min, max),
                (NumberError::Range, Some(min), None) => (words.at_least)(min),
                (NumberError::Range, None, max) => (words.at_most)(max.unwrap_or_default()),
            })),
        }
    });
    let placeholder = prop.optional.then(|| labels.unset.clone());
    ui! {
        Field(value = text, on_change = change, error = rx!(error.get()), placeholder = placeholder, size = FieldSize::Sm, accessibility_label = Some(prop.name.clone()))
    }
}

/// The lucide names an icon prop offers, each with its icon. Other text is
/// taken as typed.
#[component]
fn IconField(#[prop(required, static)] binding: Binding, #[prop(static)] placeholder: Option<String>, #[prop(static)] name: String) -> Element {
    let text = text_of(&binding);
    let change = typed(&Ty::Icon, text, &binding);
    let query = signal(String::new());
    let on_query: Rc<dyn Fn(String)> = Rc::new(move |q| query.set(q));
    let options = rx!(icon_options(&query.get(), &text.get()));
    ui! {
        view {
            Autocomplete(value = text, on_change = change, on_query = Some(on_query), options = options, filter = false, allow_free_text = true, clearable = true, size = SelectSize::Sm, placeholder = placeholder.clone())
        }.a11y_label(name.clone())
    }
}

/// The icons matching `query`, at most [`ICON_ROWS`], with the one held
/// first so it reads in the field.
fn icon_options(query: &str, held: &str) -> Vec<SelectOption> {
    let option = |i: &icons_lucide::IconEntry| SelectOption::new(format!("lucide::{}", i.name), i.name).with_icon(i.data);
    let wanted = query.trim().trim_start_matches("lucide::").to_lowercase();
    let held = held.strip_prefix("lucide::").and_then(|n| icons_lucide::ALL.iter().find(|i| i.name == n));
    let mut out: Vec<SelectOption> = held.map(option).into_iter().collect();
    out.extend(
        icons_lucide::ALL
            .iter()
            .filter(|i| i.name.contains(&wanted) && held.is_none_or(|h| h.name != i.name))
            .take(ICON_ROWS)
            .map(option),
    );
    out
}

/// The project's images; any path or address is taken as typed.
#[component]
fn ImageField(
    #[prop(required, static)] f: Format3,
    #[prop(required, static)] binding: Binding,
    #[prop(static)] placeholder: Option<String>,
    #[prop(static)] name: String,
) -> Element {
    let text = text_of(&binding);
    let change = typed(&Ty::Image, text, &binding);
    let options = rx!(f.images.get().into_iter().map(|p| SelectOption::new(p.clone(), p)).collect::<Vec<_>>());
    ui! {
        view {
            Autocomplete(value = text, on_change = change, options = options, allow_free_text = true, clearable = true, size = SelectSize::Sm, placeholder = placeholder.clone())
        }.a11y_label(name.clone())
    }
}

/// A list: its title, with `state` at the end of its line, an item per row
/// with one open at a time, **Add item**.
#[component]
fn ListEditor(
    #[prop(required, static)] f: Format3,
    #[prop(required, static)] prop: HarnessProp,
    #[prop(required, static)] binding: Binding,
    #[prop(static)] state: Option<Element>,
    #[prop(static)] labels: PropsLabels,
) -> Element {
    let item_ty = match &prop.ty {
        Ty::List(item) => (**item).clone(),
        _ => Ty::Unknown,
    };
    let get = binding.get.clone();
    let count = memo(move || logic::items_of(get().as_ref()).len());
    let open: Signal<Option<usize>> = signal(None);
    let (name, items) = (prop.name.clone(), labels.items.clone());
    let title = rx!(items(&name, count.get()));
    let add: Rc<dyn Fn()> = {
        let (binding, ty, name) = (binding.clone(), item_ty.clone(), prop.name.clone());
        Rc::new(move || {
            let mut list = logic::items_of(untrack(|| (binding.get)()).as_ref());
            let theme = untrack(|| f.theme_choice());
            let images = f.images.peek();
            let cx = SampleContext { theme: theme.as_ref(), images: &images };
            let Some(item) = logic::sample_item(&ty, &name, list.len() + 1, cx) else { return };
            open.set(Some(list.len()));
            list.push(item);
            (binding.set)(Some(logic::list_of(list)));
        })
    };
    let (row_name, add_word) = (prop.name.clone(), labels.add_item.clone());
    ui! {
        Stack(gap = StackGap::Xs) {
            Stack(axis = StackAxis::Row, gap = StackGap::Sm, align = StackAlign::Center, justify = StackJustify::Between, wrap = true) {
                Typography(content = title, kind = TypographyKind::BodySm)
                state
            }
            match (count.get(), open.get()) {
                (n, at) => {
                    ItemRows(f = f, name = row_name.clone(), ty = item_ty.clone(), binding = binding.clone(), count = *n, at = *at, open = open, labels = labels.clone())
                }
            }
            Button(label = add_word, on_click = add, size = ButtonSize::Sm, variant = ButtonVariant::Ghost)
        }
    }
}

/// A list's rows, `at` the open one.
#[component]
fn ItemRows(
    #[prop(required, static)] f: Format3,
    #[prop(static)] name: String,
    #[prop(required, static)] ty: Ty,
    #[prop(required, static)] binding: Binding,
    #[prop(static)] count: usize,
    #[prop(static)] at: Option<usize>,
    #[prop(required, static)] open: Signal<Option<usize>>,
    #[prop(static)] labels: PropsLabels,
) -> Element {
    ui! {
        Stack(gap = StackGap::Xs) {
            for i in 0..count {
                ItemRow(f = f, name = name.clone(), ty = ty.clone(), binding = binding.clone(), i = i, open = open, shown = at == Some(i), labels = labels.clone())
            }
        }
    }
}

/// A list item: a bordered row that opens to its fields, with its ✕.
#[component]
fn ItemRow(
    #[prop(required, static)] f: Format3,
    #[prop(static)] name: String,
    #[prop(required, static)] ty: Ty,
    #[prop(required, static)] binding: Binding,
    #[prop(static)] i: usize,
    #[prop(required, static)] open: Signal<Option<usize>>,
    #[prop(static)] shown: bool,
    #[prop(static)] labels: PropsLabels,
) -> Element {
    let item = binding.item(i);
    let title = {
        let (get, ty, row) = (item.get.clone(), ty.clone(), labels.item_row.clone());
        rx!(row(i + 1, &get().map(|v| logic::item_text(&ty, &v)).unwrap_or_default()))
    };
    let press: Rc<dyn Fn()> = Rc::new(move || open.set((!shown).then_some(i)));
    let remove: Rc<dyn Fn()> = {
        let binding = binding.clone();
        Rc::new(move || {
            let mut list = logic::items_of(untrack(|| (binding.get)()).as_ref());
            if i < list.len() {
                list.remove(i);
                open.set(None);
                (binding.set)(Some(logic::list_of(list)));
            }
        })
    };
    let remove_label = (labels.remove_item)(i + 1);
    let fields: Vec<(String, Ty)> = match &ty {
        Ty::Record(fields) => fields.clone(),
        other => vec![(name.clone(), other.clone())],
    };
    let record = matches!(ty, Ty::Record(_));
    ui! {
        view(style = ItemBox()) {
            Stack(gap = StackGap::Sm) {
                Stack(axis = StackAxis::Row, gap = StackGap::Xs, align = StackAlign::Center, justify = StackJustify::Between) {
                    Button(label = title, on_click = press, size = ButtonSize::Sm, variant = ButtonVariant::Ghost)
                    IconButton(icon = Some(X), label = Some(remove_label.clone()), tooltip = Some(remove_label.clone()), on_click = remove, variant = IconButtonVariant::Ghost)
                }
                if shown {
                    for field in fields {
                        Editor(f = f, prop = HarnessProp::new(&field.0, field.1.clone()), binding = if record { item.field(field.0.clone()) } else { item.clone() }, in_item = true, labels = labels.clone())
                    }
                }
            }
        }
    }
}

/// **Events it sends**: each event as its caller binds it, with its doc and,
/// when optional, a switch.
#[component]
fn Events(#[prop(required, static)] f: Format3, #[prop(static)] events: Vec<HarnessProp>, #[prop(static)] labels: PropsLabels) -> Element {
    ui! {
        view(style = Ruled(), test_id = "studio-event-bindings") {
            Stack(gap = StackGap::Sm) {
                Typography(content = labels.events_sent.clone(), kind = TypographyKind::Overline, muted = true)
                for event in events {
                    EventRow(f = f, event = event.clone(), labels = labels.clone())
                }
            }
        }
    }
}

#[component]
fn EventRow(#[prop(required, static)] f: Format3, #[prop(required, static)] event: HarnessProp, #[prop(static)] labels: PropsLabels) -> Element {
    let name = event.name.clone();
    let signature = event.signature();
    let on = signal(untrack(|| !f.off.with(|o| o.contains(&name))));
    {
        let name = name.clone();
        effect(move || {
            let now = !f.off.with(|o| o.contains(&name));
            untrack(|| {
                if on.peek() != now {
                    on.set(now);
                }
            });
        });
    }
    let toggle: Rc<dyn Fn(bool)> = {
        let name = name.clone();
        Rc::new(move |value| {
            on.set(value);
            f.bind(&name, value);
        })
    };
    let optional = event.optional;
    let doc = event.doc.clone();
    let documented = !doc.is_empty();
    let spoken = signature.clone();
    ui! {
        Stack(gap = StackGap::Xs) {
            Stack(axis = StackAxis::Row, gap = StackGap::Sm, align = StackAlign::Center, justify = StackJustify::Between) {
                Typography(content = signature.clone(), kind = TypographyKind::BodySm)
                if optional {
                    Switch(value = on, on_change = toggle.clone(), size = ControlSize::Sm, accessibility_label = Some(spoken.clone()))
                }
            }
            if documented {
                Typography(content = doc.clone(), kind = TypographyKind::Overline, muted = true)
            }
            if optional {
                Typography(content = labels.optional_event.clone(), kind = TypographyKind::Overline, muted = true)
            }
        }
    }
}

/// **Placed here**: the project components the open file places; a row
/// opens one.
#[component]
fn PlacedHere(#[prop(required, static)] s: Studio, #[prop(static)] places: Vec<Placed>, #[prop(static)] labels: PropsLabels) -> Element {
    ui! {
        view(style = Ruled(), test_id = "studio-placed") {
            Stack(gap = StackGap::Xs) {
                Typography(content = labels.placed_here.clone(), kind = TypographyKind::Overline, muted = true)
                List {
                    for placed in places {
                        PlacedRow(s = s, placed = placed.clone(), labels = labels.clone())
                    }
                }
            }
        }
    }
}

#[component]
fn PlacedRow(#[prop(required, static)] s: Studio, #[prop(required, static)] placed: Placed, #[prop(static)] labels: PropsLabels) -> Element {
    let path = untrack(|| {
        s.models
            .get()
            .into_iter()
            .find(|e| e.kind == "component" && logic::entry_name(e) == placed.name)
            .map(|e| e.path)
            // With no design file, one read from Rust opens by its path.
            .or_else(|| (!placed.rust).then(|| format!("app::{}", placed.name)))
    });
    let open = path.map(|path| Rc::new(move || s.open_file(path.clone())) as Rc<dyn Fn()>);
    let tag = placed.rust.then(|| ui! { Tag(label = labels.rust.clone()) });
    ui! {
        ListItem(label = placed.name.clone(), on_press = open, trailing = tag)
    }
}

// ---- the event log -----------------------------------------------------------

/// Each event the component sent, newest first, at the settings pane's foot.
#[component]
pub(crate) fn EventLog(#[prop(required, static)] f: Format3, #[prop(static)] labels: PropsLabels) -> Element {
    let clear: Rc<dyn Fn()> = Rc::new(move || f.events.set(Vec::new()));
    let events = f.events;
    let screen = untrack(|| f.design.get().is_some_and(|d| d.kind != "component"));
    let empty = if screen { labels.log_empty_screen.clone() } else { labels.log_empty_component.clone() };
    let words = labels.clone();
    ui! {
        view(style = Ruled(), test_id = "studio-events") {
            Stack(gap = StackGap::Xs) {
                Stack(axis = StackAxis::Row, align = StackAlign::Center, justify = StackJustify::Between) {
                    Typography(content = labels.log_title.clone(), kind = TypographyKind::Overline, muted = true)
                    Button(label = labels.clear.clone(), on_click = clear, size = ButtonSize::Sm, variant = ButtonVariant::Ghost)
                }
                // A line of text, not a `StateMessage`: the foot holds six
                // lines, and a state's icon and padding push the words under
                // the window's edge.
                if events.get().is_empty() {
                    Typography(content = empty.clone(), kind = TypographyKind::Caption, muted = true)
                } else {
                    LogLines(events = events, labels = words.clone())
                }
            }
        }
    }
}

/// The log's lines, scrolling past six.
#[component]
fn LogLines(#[prop(required, static)] events: Signal<Vec<LogLine>>, #[prop(static)] labels: PropsLabels) -> Element {
    ui! {
        scroll_view(style = LogScroll()) {
            Stack(gap = StackGap::None) {
                for line in events, key = format!("{}-{}", line.n, line.count) {
                    LogRow(line = line.clone(), labels = labels.clone())
                }
            }
        }
    }
}

/// A log line: the call, what it updated, whether it ran, how often.
#[component]
fn LogRow(#[prop(required, static)] line: LogLine, #[prop(static)] labels: PropsLabels) -> Element {
    let text = line.text.clone();
    let updated = line.updated.clone().map(|prop| (labels.updated_to)(&prop));
    let (not_run, count) = (line.not_run, line.count);
    let mono = || Some(FontFamily::System(MONO_FONT_STACK.into()));
    ui! {
        view(style = LogRowStyle()) {
            Stack(axis = StackAxis::Row, gap = StackGap::Xs, align = StackAlign::Center) {
                Tooltip(text = text.clone(), side = ElementSide::Above, align = ElementAlign::Start) {
                    Typography(content = text.clone(), kind = TypographyKind::Overline, lines = Some(1u32), font = mono())
                }
                match updated.clone() {
                    Some(updated) => {
                        Typography(content = updated, kind = TypographyKind::Overline, muted = true, font = mono())
                    }
                    None => {}
                }
                if not_run {
                    Tooltip(text = labels.not_run_tooltip.clone(), side = ElementSide::Above) {
                        Typography(content = labels.not_run.clone(), kind = TypographyKind::Overline, muted = true)
                    }
                }
                if count > 1 {
                    Typography(content = (labels.repeated)(count), kind = TypographyKind::Overline, muted = true)
                }
            }
        }
    }
}

stylesheet! {
    Indent<idea_ui::IdeaThemeRef> {
        base(t) {
            padding_left: t.spacing.sm(),
        }
    }
}

stylesheet! {
    ItemBox<idea_ui::IdeaThemeRef> {
        base(t) {
            flex_direction: FlexDirection::Column,
            border_width: 1.0,
            border_color: t.color.border(),
            border_radius: t.radius.sm(),
            padding: t.spacing.xs(),
        }
    }
}

stylesheet! {
    Ruled<idea_ui::IdeaThemeRef> {
        base(t) {
            border_top_width: 1.0,
            border_top_color: t.color.border(),
            padding_top: t.spacing.sm(),
        }
    }
}

stylesheet! {
    LogScroll<idea_ui::IdeaThemeRef> {
        base(_t) {
            max_height: Length::Px(LOG_LINE * LOG_LINES_SHOWN),
        }
    }
}

stylesheet! {
    LogRowStyle<idea_ui::IdeaThemeRef> {
        base(_t) {
            height: Length::Px(LOG_LINE),
            justify_content: runtime_core::JustifyContent::Center,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::SettingsPane;
    use idea_ui::{install_idea_theme, light_theme};

    struct Mounted {
        h: host_mock::Harness,
        s: Studio,
        _realized: Box<dyn std::any::Any>,
    }

    impl Mounted {
        /// The settings pane of `source`, mounted on host-mock.
        fn new(source: &str) -> Mounted {
            bridge::fake::reset();
            bridge::set_request(String::new());
            let h = host_mock::Harness::new();
            let (tree, s) = h.world.enter(|| {
                install_idea_theme(light_theme());
                let s = Studio::new("design/x.component.json".into());
                s.d3.open("design/x.component.json");
                s.d3.on_source(source);
                bridge::set_request(s.d3.request(source, None));
                (ui! { SettingsPane(s = s) }, s)
            });
            h.flush();
            let realized = h.mount(tree);
            h.flush();
            Mounted { h, s, _realized: Box::new(realized) }
        }

        fn act(&self, f: impl FnOnce(Studio)) {
            self.h.world.enter(|| f(self.s));
            self.h.flush();
        }

        fn texts(&self) -> Vec<String> {
            fn walk(h: &host_mock::Harness, node: u32, out: &mut Vec<String>) {
                if let Some(created) = h.kind_of(node).and_then(|k| k.strip_prefix("text ").map(str::to_owned)) {
                    let live = h.shared.live_text.borrow().get(&node).cloned();
                    // The mock records a created text in its `{:?}` form.
                    out.push(live.unwrap_or_else(|| serde_json::from_str(&created).unwrap_or(created)));
                }
                for c in h.children_of(node) {
                    walk(h, c, out);
                }
            }
            let mut out = Vec::new();
            for root in self.h.live_roots() {
                walk(&self.h, root, &mut out);
            }
            out
        }

        fn says(&self, text: &str) -> bool {
            self.texts().iter().any(|t| t == text)
        }

        fn request(&self) -> Json {
            serde_json::from_str(&bridge::request()).expect("a request")
        }
    }

    /// A component upload with `props`, under two themes whose tone groups
    /// differ.
    fn upload(props: Json, body: Json) -> String {
        let theme = |name: &str, members: &[&str]| {
            json!({"name": name, "default_mode": "system",
                "modes": [{"name": "light", "scheme": "light", "values": {}}],
                "groups": {"intent": {"members": members}}, "kinds": {"color-primary": "color"}})
        };
        json!({
            "format": 3, "kind": "component", "path": "design/x.component.json", "root": "app::X",
            "definitions": {"app::X": {"name": "X", "props": props, "body": body}},
            "themes": [], "offered": ["brand", "night"], "theme": "brand",
            "resolved": [theme("brand", &["primary", "danger"]), theme("night", &["calm", "loud"])],
        })
        .to_string()
    }

    fn badge() -> String {
        upload(
            json!([
                {"name": "label", "type": "text", "default": {"text": ""}},
                {"name": "remove_label", "type": "text", "default": {"text": "Remove"}, "label": true, "doc": "Read out."},
                {"name": "size", "type": {"choice": ["sm", "md"]}, "default": {"choice": "md"}, "doc": "How big."},
                {"name": "tone", "type": {"tone": "intent"}},
                {"name": "filled", "type": "bool", "default": {"bool": false}, "doc": "A solid fill."},
                {"name": "count", "type": "number", "optional": true, "min": 0.0, "max": 100.0, "integer": true},
                {"name": "swatch", "type": {"token": "color"}},
                {"name": "items", "type": {"list": {"record": {"id": "text", "title": "text"}}}, "default": {"list": []}},
                {"name": "on_change", "type": {"event": ["text"]}, "args": ["value"], "optional": true, "updates": "label", "doc": "Picked."},
                {"name": "on_remove", "type": {"event": []}, "optional": true},
                {"name": "on_press", "type": {"event": []}},
            ]),
            json!([{"id": "a", "c": "app::Dot"}, {"id": "b", "c": "text", "props": {"on_press": {"call": "app::save"}}}]),
        )
    }

    /// UI-7's table: a control for each type.
    #[test]
    fn a_control_per_row_of_the_type_table() {
        let short: Vec<String> = vec!["sm".into(), "md".into()];
        let long: Vec<String> = (0..5).map(|i| format!("k{i}")).collect();
        let wide: Vec<String> = vec!["a".repeat(13), "b".repeat(13)];
        let ty = |t: &Ty, keys: &[String]| logic::control_for(t, false, keys, false);
        assert_eq!(ty(&Ty::Text, &[]), ControlKind::Text);
        assert_eq!(ty(&Ty::Bool, &[]), ControlKind::Switch);
        assert_eq!(logic::control_for(&Ty::Bool, true, &[], false), ControlKind::BoolSelect);
        assert_eq!(ty(&Ty::Number, &[]), ControlKind::Number);
        assert_eq!(ty(&Ty::Choice(short.clone()), &short), ControlKind::Segments);
        assert_eq!(ty(&Ty::Choice(long.clone()), &long), ControlKind::Select);
        assert_eq!(ty(&Ty::Choice(wide.clone()), &wide), ControlKind::Select);
        assert_eq!(ty(&Ty::Tone("intent".into()), &short), ControlKind::Segments);
        assert_eq!(ty(&Ty::Icon, &[]), ControlKind::IconSearch);
        assert_eq!(ty(&Ty::Image, &[]), ControlKind::ImageSearch);
        assert_eq!(ty(&Ty::Token("color".into()), &short), ControlKind::Select);
        assert_eq!(ty(&Ty::Record(Vec::new()), &[]), ControlKind::Record);
        assert_eq!(ty(&Ty::List(Box::new(Ty::Text)), &[]), ControlKind::List);
        assert_eq!(logic::control_for(&Ty::List(Box::new(Ty::Text)), false, &[], true), ControlKind::ReadOnly);
        assert_eq!(logic::control_for(&Ty::Record(Vec::new()), false, &[], true), ControlKind::ReadOnly);
        assert_eq!(ty(&Ty::Unknown, &[]), ControlKind::Unknown);
    }

    /// The pane lists the props in order, the events as they are bound, and
    /// what the component places.
    #[test]
    fn the_pane_lists_props_events_and_what_is_placed() {
        let m = Mounted::new(&badge());
        for text in ["Props", "label", "size", "tone", "count", "swatch", "items · 3 items", "Events it sends", "on_change(value)", "on_remove()", "Placed here", "Dot", "Rust", "Add item"] {
            assert!(m.says(text), "{text:?} in {:?}", m.texts());
        }
        assert!(!m.says("Slots"));
        assert!(m.says("Follows on_change"), "the updates pair says so: {:?}", m.texts());
    }

    /// #4147 bug 10: a bool's and a choice's doc were dropped.
    #[test]
    fn regression_4147_10_bool_and_choice_props_show_their_doc() {
        let m = Mounted::new(&badge());
        for doc in ["How big.", "A solid fill.", "Read out."] {
            assert!(m.says(doc), "{doc:?} in {:?}", m.texts());
        }
    }

    /// #4147 bug 5: empty defaults drew blank frames. They are sampled; set
    /// values win; the copied reference leaves samples out.
    #[test]
    fn regression_4147_5_empty_defaults_are_sampled() {
        let m = Mounted::new(&badge());
        let props = m.request()["props"].clone();
        assert_eq!(props["tone"], json!({"tone": "primary"}));
        assert_eq!(props["swatch"], json!({"token": "color-primary"}));
        assert_eq!(props["items"]["list"][1]["record"], json!({"id": {"text": "2"}, "title": {"text": "Title 2"}}));
        assert_eq!(props.get("label"), None, "an event updates it");
        assert_eq!(props.get("remove_label"), None, "a label with a default");
        assert_eq!(props.get("count"), None, "optional");
        assert!(m.says("Sample"));

        m.act(|s| s.d3.set("tone", Some(json!({"tone": "danger"}))));
        assert_eq!(m.request()["props"]["tone"], json!({"tone": "danger"}), "a set value wins");
        let reference = m.h.world.enter(|| m.s.head_reference());
        assert_eq!(reference, r#"design/x.component.json › X with {"tone":{"tone":"danger"}}"#);

        m.act(|s| s.d3.set_samples(false));
        assert_eq!(m.request()["props"], json!({"tone": {"tone": "danger"}}));
    }

    /// #4147 bug 5: a `label` prop with an empty default drew a blank Badge
    /// with Samples on. It is sampled like any other empty text; a label
    /// that already says something is left alone.
    #[test]
    fn regression_4147_5_a_label_with_an_empty_default_is_sampled() {
        let props = json!([
            {"name": "label", "type": "text", "default": {"text": ""}, "label": true},
            {"name": "remove_label", "type": "text", "default": {"text": "Remove"}, "label": true},
        ]);
        let m = Mounted::new(&upload(props, json!([])));
        assert_eq!(m.request()["props"], json!({"label": {"text": "Label"}}));
        assert!(m.says("Sample"));
        m.act(|s| s.d3.set_samples(false));
        assert_eq!(m.request()["props"], json!({}));
    }

    /// Review finding 18: a record's fields were drawn by letter (`age`
    /// before `name`). They follow the upload's `field_order`, nested
    /// records included.
    #[test]
    fn regression_review_18_record_fields_keep_their_declared_order() {
        let props = json!([{"name": "who", "type": {"record": {"name": "text", "age": "number", "pet": {"record": {"nick": "text", "kind": "text"}}}}}]);
        let mut source: Json = serde_json::from_str(&upload(props, json!([]))).expect("an upload");
        source["field_order"] = json!({"who": [["name", null], ["age", null], ["pet", [["nick", null], ["kind", null]]]]});
        let m = Mounted::new(&source.to_string());
        let texts = m.texts();
        let at = |name: &str| texts.iter().position(|t| t == name).unwrap_or_else(|| panic!("no {name} in {texts:?}"));
        assert!(at("name") < at("age") && at("age") < at("pet"), "{texts:?}");
        assert!(at("nick") < at("kind"), "{texts:?}");
    }

    /// Required number, text and image samples, made from names.
    #[test]
    fn samples_are_made_from_names_and_stay_in_limits() {
        let cx = SampleContext { theme: None, images: &[] };
        assert_eq!(logic::words("remove_label"), "Remove label");
        assert_eq!(logic::sample(&Ty::Text, "remove_label", cx), Some(json!({"text": "Remove label"})));
        assert_eq!(logic::sample(&Ty::Icon, "icon", cx), Some(json!({"icon": "lucide::star"})));
        assert_eq!(logic::sample(&Ty::Image, "photo", cx), Some(json!({"image": logic::SAMPLE_IMAGE})));
        let images = vec!["/assets/a.png".to_string()];
        assert_eq!(logic::sample(&Ty::Image, "photo", SampleContext { theme: None, images: &images }), Some(json!({"image": "/assets/a.png"})));
        let mut count = HarnessProp::new("count", Ty::Number);
        count.min = Some(2.5);
        count.integer = true;
        let design = Design3 { props: vec![count], ..Design3::default() };
        assert_eq!(logic::samples(&design, cx)["count"], json!({"number": 3}));
    }

    /// #4147 bug 6: root events were always unset. Optional ones start bound;
    /// a required one has no switch.
    #[test]
    fn regression_4147_6_root_events_start_bound() {
        let m = Mounted::new(&badge());
        assert_eq!(m.request()["events"], json!({"on_change": true, "on_remove": true}));
        m.act(|s| s.d3.bind("on_remove", false));
        assert_eq!(m.request()["events"], json!({"on_change": true, "on_remove": false}));
        m.act(|s| s.d3.bind("on_remove", true));
        assert_eq!(m.request()["events"]["on_remove"], json!(true));
        assert!(m.says("Optional. Off draws it with nobody listening."));
    }

    /// #4147 bug 7: a tone's choices came from the starting theme.
    #[test]
    fn regression_4147_7_tone_choices_read_the_picked_theme() {
        let m = Mounted::new(&badge());
        assert!(m.says("primary") && m.says("danger"));
        m.act(|s| s.d3.pick_theme("night".into()));
        assert!(m.says("calm") && m.says("loud") && !m.says("danger"), "{:?}", m.texts());
        assert_eq!(m.request()["props"]["tone"], json!({"tone": "calm"}), "and so does its sample");
    }

    /// **Reset all** clears set props and events, leaving samples on.
    #[test]
    fn reset_all_clears_props_and_events() {
        let m = Mounted::new(&badge());
        m.act(|s| {
            s.d3.set("tone", Some(json!({"tone": "danger"})));
        });
        m.act(|s| s.d3.bind("on_remove", false));
        assert!(m.says("Reset"));
        m.act(|s| s.d3.reset_all());
        assert_eq!(m.request()["props"]["tone"], json!({"tone": "primary"}), "back to its sample");
        assert_eq!(m.request()["events"]["on_remove"], json!(true));
        assert!(!m.says("Reset"));
        assert!(m.h.world.enter(|| m.s.d3.samples.peek()));
    }

    /// What is set is kept per file while the page is open.
    #[test]
    fn each_file_keeps_its_props_and_events() {
        let m = Mounted::new(&badge());
        m.act(|s| s.d3.set("tone", Some(json!({"tone": "danger"}))));
        m.act(|s| s.d3.open("design/other.component.json"));
        assert!(m.h.world.enter(|| m.s.d3.values.peek()).is_empty());
        m.act(|s| s.d3.open("design/x.component.json"));
        assert_eq!(m.h.world.enter(|| m.s.d3.values.peek())["tone"], json!({"tone": "danger"}));
    }

    /// A number that isn't one, or is out of limits, keeps the last good
    /// value and says why.
    #[test]
    fn an_invalid_number_keeps_the_last_good_value() {
        let props = json!([{"name": "count", "type": "number", "min": 0.0, "max": 100.0, "integer": true, "default": {"number": 4}}]);
        let m = Mounted::new(&upload(props, json!([])));
        let change = m.h.shared.text_input_changes.borrow().last().cloned().expect("the number field");
        let typed = |text: &str| {
            m.act(|_| change(text.to_string()));
            m.request()["props"]["count"].clone()
        };
        assert_eq!(typed("12"), json!({"number": 12}));
        for (text, why) in [("12x", "Not a number"), ("2.5", "Whole numbers only"), ("500", "Between 0 and 100")] {
            assert_eq!(typed(text), json!({"number": 12}), "{text}");
            assert!(m.says(why), "{why:?} in {:?}", m.texts());
        }
        assert_eq!(typed("7"), json!({"number": 7}));
        assert!(!m.says("Between 0 and 100"));
    }

    /// An event sets the prop it `updates`, which then reads as set; the log
    /// counts repeats and marks calls the preview can't run.
    #[test]
    fn the_log_counts_repeats_and_marks_what_did_not_run() {
        let m = Mounted::new(&badge());
        assert!(m.says("Use the component in a frame. Each event it sends shows here."));
        m.act(|s| s.d3.on_event(r#"{"event":"on_change","args":[{"text":"2"}]}"#));
        assert_eq!(m.request()["props"]["label"], json!({"text": "2"}));
        m.act(|s| s.d3.on_event(r#"{"event":"on_change","args":[{"text":"2"}]}"#));
        m.act(|s| s.d3.on_event(r#"{"call":"save","args":[{"text":"a1"}]}"#));
        for text in [r#"on_change("2")"#, "→ label", "×2", r#"save("a1")"#, "not run here"] {
            assert!(m.says(text), "{text:?} in {:?}", m.texts());
        }
        m.act(|s| s.d3.events.set(Vec::new()));
        assert!(!m.says("×2"));
    }

    /// The log keeps its newest 100 lines.
    #[test]
    fn the_log_keeps_a_hundred_lines() {
        let mut log = Vec::new();
        for i in 0..logic::EVENT_LOG_LINES + 5 {
            log = logic::logged(&log, i.to_string(), None, false);
        }
        assert_eq!(log.len(), logic::EVENT_LOG_LINES);
        assert_eq!(log[0].text, (logic::EVENT_LOG_LINES + 4).to_string());
        let again = logic::logged(&log, log[0].text.clone(), None, false);
        assert_eq!((again.len(), again[0].count), (logic::EVENT_LOG_LINES, 2));
    }

    /// A component with nothing to set says so, with no Samples or Reset all.
    /// UI-2: a library's Rust component lists the props a design can't set,
    /// and one with no others isn't said to have none.
    #[test]
    fn props_the_format_lacks_are_named() {
        let with = |props: Json| -> Mounted {
            let mut source: Json = serde_json::from_str(&upload(props, json!([]))).unwrap();
            source["rust"] = json!({"path": "ui::Chart", "declarative": false, "file": "a.rs", "line": 1, "rust_props": ["on_layout", "source"]});
            Mounted::new(&source.to_string())
        };
        let line = "Set in Rust: `on_layout`, `source`";
        let some = with(json!([{"name": "label", "type": "text", "optional": true}]));
        assert!(some.says(line) && some.says("label"), "{:?}", some.texts());
        let none = with(json!([]));
        assert!(none.says(line) && !none.says("No props to set"), "{:?}", none.texts());
    }

    #[test]
    fn a_component_with_no_props_says_so() {
        let m = Mounted::new(&upload(json!([]), json!([])));
        assert!(m.says("No props to set"));
        assert!(!m.says("Props") || m.texts().iter().filter(|t| *t == "Props").count() == 1, "only the tab");
        assert!(!m.says("Reset all") && !m.says("Events"));
    }
}

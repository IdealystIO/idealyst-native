//! The studio's format-3 controls (docs/specs/3868-design-primitives.md
//! §4.2 Preview, §5.2): the footer's mode switch and theme picker, and in
//! the sidebar the props harness and the event log of the opened
//! component.
//!
//! - **Mode switch** (Light, Dark, Both, System), shown when the theme has
//!   a light and a dark mode. Light, Dark and System are a `control` to
//!   each drawn frame, which re-tints in place (`update_tokens`), keeping
//!   state and scroll. Both mounts every width twice, light and dark side
//!   by side; switching to or from it mounts fresh frames.
//! - **Theme picker**, shown when the design offers more than one theme:
//!   a `control` to each frame, in place too.
//! - **Props harness**: one control per prop of the opened component
//!   (text, number, bool, choice, tone, icon, image). A value set here is
//!   held for the session of that file and sent to every frame, so phone
//!   and desktop show the same instance. Lists, records, slots and tokens
//!   keep their defaults.
//! - **The `updates` pairing** (D-15): an event a frame reports whose
//!   prop declares `updates` sets that prop in the harness, and every
//!   frame redraws with it, so a placed Checkbox or Tabs responds to a
//!   click though the component itself never writes anything.
//! - **Event log**: each root event a frame reports, newest first, with
//!   its arguments and the prop it updated.
//!
//! A format-2 design shows none of these. Every word they show is in
//! [`DesignLabels`], English by default.

use std::collections::BTreeMap;
use std::rc::Rc;

use idea_ui::{
    Button, ButtonSize, ButtonVariant, ControlSize, Field, FieldSize, SegmentOption, SegmentedControl, Select, SelectOption, SelectSize, Stack,
    StackAlign, StackAxis, StackGap, StackJustify, Switch, Typography, TypographyKind,
};
use idea_ui_layout::{Blank, ListPhase, ListStates};
use runtime_core::{component, effect, rx, signal, ui, untrack, Element, Signal};
use serde_json::{json, Value as Json};

use crate::bridge;
use crate::logic::{self, Control, Design3, Emitted, HarnessProp, Look};

/// The words of the format-3 controls. Interpolated ones are functions,
/// so a translation controls the word order.
#[derive(Clone)]
pub struct DesignLabels {
    /// The mode switch's options.
    pub light: String,
    pub dark: String,
    pub both: String,
    pub system: String,
    /// The theme picker's placeholder, and a theme's option from its name.
    pub theme_placeholder: String,
    pub theme_option: Rc<dyn Fn(&str) -> String>,
    /// The props panel's heading, and its button that puts every prop back
    /// to its default.
    pub props_title: String,
    pub reset: String,
    /// Under a prop the harness can't set (a list, a slot, a token).
    pub fixed: String,
    /// A number field's placeholder.
    pub number_placeholder: String,
    /// The event log's heading, its clear button and its empty state.
    pub events_title: String,
    pub clear: String,
    pub events_empty_title: String,
    pub events_empty_body: String,
}

impl DesignLabels {
    /// The English words.
    pub fn english() -> Self {
        DesignLabels {
            light: "Light".into(),
            dark: "Dark".into(),
            both: "Both".into(),
            system: "System".into(),
            theme_placeholder: "Theme".into(),
            theme_option: Rc::new(|name| format!("Theme: {name}")),
            props_title: "Props".into(),
            reset: "Reset".into(),
            fixed: "Its default (not set here)".into(),
            number_placeholder: "Number".into(),
            events_title: "Events".into(),
            clear: "Clear".into(),
            events_empty_title: "No events yet".into(),
            events_empty_body: "Use the component in a render: each event it sends shows here.".into(),
        }
    }

    fn look(&self, look: Look) -> String {
        match look {
            Look::Light => self.light.clone(),
            Look::Dark => self.dark.clone(),
            Look::Both => self.both.clone(),
            Look::System => self.system.clone(),
        }
    }
}

impl Default for DesignLabels {
    fn default() -> Self {
        Self::english()
    }
}

impl PartialEq for DesignLabels {
    /// Labels are set once for the page; a panel never rebuilds for them.
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

/// The format-3 state: page-lifetime signals, a copy of handles.
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct Format3 {
    /// The open design's controls, `None` for a format-2 design or before
    /// its first revision.
    pub(crate) design: Signal<Option<Design3>>,
    /// The mode switch (a [`Look`] id); kept across files.
    pub(crate) look: Signal<String>,
    /// The theme picked, `""` for the design's own start.
    pub(crate) theme: Signal<String>,
    /// The harness's props, as model literals by prop name.
    pub(crate) values: Signal<BTreeMap<String, Json>>,
    /// The event log, newest first, each line with its number (the
    /// rows' key: two calls can read alike).
    pub(crate) events: Signal<Vec<(u64, String)>>,
}

impl Format3 {
    pub(crate) fn new() -> Self {
        Format3 {
            design: signal(None),
            look: signal(Look::System.id().to_string()),
            theme: signal(String::new()),
            values: signal(BTreeMap::new()),
            events: signal(Vec::new()),
        }
    }

    /// Another file opened: its harness and log start empty.
    pub(crate) fn reset(self) {
        self.design.set(None);
        self.theme.set(String::new());
        self.values.set(BTreeMap::new());
        self.events.set(Vec::new());
    }

    /// A revision arrived with `source`. Whether the renders must be
    /// mounted afresh: the design changed format, which a drawn frame
    /// can't take in place.
    pub(crate) fn on_source(self, source: &str) -> bool {
        let next = Design3::read(source);
        let was = self.design.peek();
        let remount = was.is_some() != next.is_some();
        if let Some(d) = &next {
            let theme = self.theme.peek();
            if theme.is_empty() || !d.themes.contains(&theme) {
                self.theme.set(d.theme.clone().unwrap_or_default());
            }
        }
        if was != next {
            self.design.set(next);
        }
        remount
    }

    /// The mode the renders are drawn in, when the theme has a light and a
    /// dark mode to switch between.
    pub(crate) fn look(self) -> Option<Look> {
        self.design.get().filter(|d| d.light_and_dark).map(|_| Look::from_id(&self.look.get()))
    }

    /// The request a frame reads for `source` at `route`. Read from the
    /// source itself and the committed theme and props: a signal written
    /// earlier in this turn (a revision's own `on_source`) reads its old
    /// value until the flush, so the theme falls back to the source's
    /// start when the picked one isn't offered (or isn't committed yet).
    pub(crate) fn request(self, source: &str, route: Option<&str>) -> String {
        self.request_with(source, route, &self.theme.peek(), &self.values.peek())
    }

    fn request_with(self, source: &str, route: Option<&str>, theme: &str, values: &BTreeMap<String, Json>) -> String {
        match Design3::read(source) {
            Some(d) => {
                let theme = Some(theme.to_owned()).filter(|t| d.themes.contains(t)).or(d.theme);
                logic::request3(source, route, theme.as_deref(), values)
            }
            None => logic::request(source, route),
        }
    }

    /// Rewrite the request the frames read with `theme` and `values`, so
    /// a frame mounted later starts as the drawn ones are. Passed in, not
    /// read back: the caller has just staged them.
    fn rerequest(self, theme: &str, values: &BTreeMap<String, Json>) {
        let request: Json = serde_json::from_str(&bridge::request()).unwrap_or_default();
        if let Some(source) = request["source"].as_str() {
            bridge::set_request(self.request_with(source, request["route"].as_str(), theme, values));
        }
    }

    /// Hold `values` as the harness's props and send them to every frame.
    fn push_props(self, values: BTreeMap<String, Json>) {
        self.rerequest(&self.theme.peek(), &values);
        bridge::control_all(&json!({"props": values}).to_string());
        self.values.set(values);
    }

    /// Pick theme `name` in every frame.
    pub(crate) fn pick_theme(self, name: String) {
        if self.theme.peek() == name {
            return;
        }
        self.rerequest(&name, &self.values.peek());
        bridge::control_all(&json!({"theme": name}).to_string());
        self.theme.set(name);
    }

    /// Switch the look. Whether the renders must be mounted afresh (to or
    /// from Both, which changes how many there are); otherwise each frame
    /// switches in place.
    pub(crate) fn pick_look(self, id: String) -> bool {
        let was = Look::from_id(&self.look.peek());
        let next = Look::from_id(&id);
        if was == next {
            return false;
        }
        self.look.set(next.id().to_string());
        if was == Look::Both || next == Look::Both {
            return true;
        }
        bridge::control_all(&json!({"mode": next.id()}).to_string());
        false
    }

    /// Set prop `name` to `value` (`None`: back to its default).
    fn set(self, name: &str, value: Option<Json>) {
        let mut values = self.values.peek();
        let changed = match value {
            Some(v) => values.insert(name.to_owned(), v.clone()) != Some(v),
            None => values.remove(name).is_some(),
        };
        if changed {
            self.push_props(values);
        }
    }

    fn clear(self) {
        if !self.values.peek().is_empty() {
            self.push_props(BTreeMap::new());
        }
    }

    /// A frame reported an `emit` at its root: log it, and hold the value
    /// it reports when its event `updates` a prop.
    pub(crate) fn on_event(self, data: &str) {
        let (Some(emitted), Some(design)) = (Emitted::parse(data), self.design.peek()) else { return };
        let updated = logic::paired(&design, &self.values.peek(), &emitted);
        let line = emitted.line(updated.as_ref().map(|(prop, _)| prop.as_str()));
        let log = self.events.peek();
        let number = log.first().map_or(0, |(n, _)| n + 1);
        self.events.set(logic::logged(&log, (number, line)));
        if let Some((_, values)) = updated {
            if values != self.values.peek() {
                self.push_props(values);
            }
        }
    }
}

/// The footer's mode switch, when the theme has a light and a dark mode.
#[component]
pub(crate) fn LookSwitch(
    #[prop(required, static)] f: Format3,
    #[prop(required, static)] on_pick: Rc<dyn Fn(String)>,
    #[prop(static)] labels: DesignLabels,
) -> Element {
    let options: Vec<SegmentOption> = Look::ALL.into_iter().map(|l| SegmentOption::new(l.id(), labels.look(l))).collect();
    ui! {
        if f.look().is_some() {
            SegmentedControl(value = rx!(f.look.get()), on_change = on_pick.clone(), options = options.clone(), size = ControlSize::Sm)
        }
    }
}

/// The footer's theme picker, when the design offers several themes.
#[component]
pub(crate) fn ThemePicker(#[prop(required, static)] f: Format3, #[prop(static)] labels: DesignLabels) -> Element {
    let pick: Rc<dyn Fn(String)> = Rc::new(move |name: String| f.pick_theme(name));
    ui! {
        match f.design.get().map(|d| d.themes).filter(|themes| themes.len() > 1) {
            Some(themes) => {
                Select(
                    value = f.theme,
                    on_change = pick.clone(),
                    options = themes.iter().map(|t| SelectOption::new(t.clone(), (labels.theme_option)(t))).collect::<Vec<_>>(),
                    placeholder = Some(labels.theme_placeholder.clone()),
                    size = SelectSize::Sm,
                    test_id = Some("studio-theme"),
                )
            }
            None => {}
        }
    }
}

/// The opened component's props and its events, in the sidebar.
#[component]
pub(crate) fn HarnessPanel(#[prop(required, static)] f: Format3, #[prop(static)] labels: DesignLabels) -> Element {
    ui! {
        match f.design.get().filter(|d| d.kind == "component" && !d.props.is_empty()).map(|d| d.props) {
            Some(props) => {
                Stack(gap = StackGap::Lg) {
                    PropsList(f = f, props = props.clone(), labels = labels.clone())
                    EventLog(f = f, labels = labels.clone())
                }
            }
            None => {}
        }
    }
}

/// One control per prop the harness can set.
#[component]
fn PropsList(#[prop(required, static)] f: Format3, #[prop(static)] props: Vec<HarnessProp>, #[prop(static)] labels: DesignLabels) -> Element {
    let reset: Rc<dyn Fn()> = Rc::new(move || f.clear());
    let shown: Vec<HarnessProp> = props.into_iter().filter(|p| p.control != Control::Event).collect();
    ui! {
        view(test_id = "studio-props") {
            Stack(gap = StackGap::Sm) {
                Stack(axis = StackAxis::Row, align = StackAlign::Center, justify = StackJustify::Between) {
                    Typography(content = labels.props_title.clone(), kind = TypographyKind::Overline, muted = true)
                    Button(label = labels.reset.clone(), on_click = reset, size = ButtonSize::Sm, variant = ButtonVariant::Ghost)
                }
                for prop in shown {
                    PropRow(f = f, prop = prop.clone(), labels = labels.clone())
                }
            }
        }
    }
}

/// One prop: its name, and the control that sets it.
#[component]
fn PropRow(#[prop(required, static)] f: Format3, #[prop(required, static)] prop: HarnessProp, #[prop(static)] labels: DesignLabels) -> Element {
    let name = prop.name.clone();
    // What the harness holds, else the default, as the control's text.
    let current = {
        let (name, default) = (name.clone(), prop.default.clone());
        move || f.values.with(|v| v.get(&name).cloned()).or_else(|| default.clone()).map(|v| logic::literal_text(&v)).unwrap_or_default()
    };
    // The control's own value, following the harness (a reset, or a value
    // an event reported).
    let text = signal(untrack(&current));
    let on = signal(untrack(&current) == "true");
    effect(move || {
        let now = current();
        untrack(|| {
            if text.peek() != now {
                text.set(now.clone());
            }
            if on.peek() != (now == "true") {
                on.set(now == "true");
            }
        });
    });
    let set: Rc<dyn Fn(String)> = {
        let prop = prop.clone();
        Rc::new(move |value: String| {
            text.set(value.clone());
            f.set(&prop.name, prop.literal(&value));
        })
    };
    let toggle: Rc<dyn Fn(bool)> = {
        let set = set.clone();
        Rc::new(move |value: bool| set(value.to_string()))
    };
    let help = Some(prop.doc.clone()).filter(|d| !d.is_empty());
    match &prop.control {
        Control::Bool => ui! {
            Switch(label = Some(name.clone()), value = on, on_change = toggle, size = ControlSize::Sm)
        },
        Control::Choice(keys) | Control::Tone(keys) => {
            let options: Vec<SelectOption> = keys.iter().map(|k| SelectOption::new(k.clone(), k.clone())).collect();
            ui! {
                Stack(gap = StackGap::Xs) {
                    Typography(content = name.clone(), kind = TypographyKind::BodySm)
                    Select(value = text, on_change = set, options = options, size = SelectSize::Sm)
                }
            }
        }
        Control::Number => ui! {
            Field(label = Some(name.clone()), value = text, on_change = set, placeholder = Some(labels.number_placeholder.clone()), help = help, size = FieldSize::Sm)
        },
        Control::Text | Control::Icon | Control::Image => ui! {
            Field(label = Some(name.clone()), value = text, on_change = set, help = help, size = FieldSize::Sm)
        },
        Control::Fixed | Control::Event => ui! {
            Stack(gap = StackGap::Xs) {
                Typography(content = name.clone(), kind = TypographyKind::BodySm)
                Typography(content = labels.fixed.clone(), kind = TypographyKind::Caption, muted = true)
            }
        },
    }
}

/// Each event the component sent, newest first.
#[component]
fn EventLog(#[prop(required, static)] f: Format3, #[prop(static)] labels: DesignLabels) -> Element {
    let clear: Rc<dyn Fn()> = Rc::new(move || f.events.set(Vec::new()));
    let events = f.events;
    let blank = Blank::new(labels.events_empty_title.clone()).body(labels.events_empty_body.clone());
    ui! {
        view(test_id = "studio-events") {
            Stack(gap = StackGap::Sm) {
                Stack(axis = StackAxis::Row, align = StackAlign::Center, justify = StackJustify::Between) {
                    Typography(content = labels.events_title.clone(), kind = TypographyKind::Overline, muted = true)
                    Button(label = labels.clear.clone(), on_click = clear, size = ButtonSize::Sm, variant = ButtonVariant::Ghost)
                }
                ListStates(
                    phase = ListPhase::Ready,
                    is_empty = rx!(events.get().is_empty()),
                    blank = blank,
                    rows = move || ui! {
                        Stack(gap = StackGap::Xs) {
                            for entry in events, key = entry.0 {
                                Typography(content = entry.1.clone(), kind = TypographyKind::Caption)
                            }
                        }
                    },
                )
            }
        }
    }
}

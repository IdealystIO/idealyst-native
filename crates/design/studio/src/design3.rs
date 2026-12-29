//! A format-3 design's state (docs/specs/3868-design-primitives.md §4.2
//! Preview, §5.2): the theme and mode picked in the footer, and the opened
//! component's props harness and event log, which the settings pane shows.
//!
//! - **Theme** and **mode** picks are kept while the page is open. The
//!   theme drawn is the picked one while the design offers it, else the
//!   default; the mode is the picked one while that theme has it, else
//!   System, else the theme's default.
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
//! A format-2 design shows none of these.

use std::collections::BTreeMap;
use std::rc::Rc;

use idea_ui::{
    Button, ButtonSize, ButtonVariant, ControlSize, Field, FieldSize, Select, SelectOption, SelectSize, Stack, StackAlign, StackAxis,
    StackGap, StackJustify, Switch, Typography, TypographyKind,
};
use idea_ui_layout::{Blank, ListPhase, ListStates};
use runtime_core::{component, effect, rx, signal, ui, untrack, Element, Signal};
use serde_json::{json, Value as Json};

use crate::bridge;
use crate::labels::DesignLabels;
use crate::logic::{self, Control, Design3, Emitted, HarnessProp, ThemeChoice};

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
            look: signal(String::new()),
            theme: signal(String::new()),
            mode_value: signal(String::new()),
            theme_value: signal(String::new()),
            values: signal(BTreeMap::new()),
            events: signal(Vec::new()),
        }
    }

    /// Another file opened: its harness and log start empty. The theme and
    /// mode stay picked.
    pub(crate) fn reset(self) {
        self.design.set(None);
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

    /// The request a frame reads for `source` at `route`. Read from the
    /// source itself and the committed theme and props: a signal written
    /// earlier in this turn (a revision's own `on_source`) reads its old
    /// value until the flush.
    pub(crate) fn request(self, source: &str, route: Option<&str>) -> String {
        self.request_with(source, route, &self.theme.peek(), &self.values.peek())
    }

    fn request_with(self, source: &str, route: Option<&str>, theme: &str, values: &BTreeMap<String, Json>) -> String {
        match Design3::read(source) {
            Some(d) => {
                let theme = Some(d.theme_for(theme)).filter(|t| !t.is_empty());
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

    /// Pick a mode: the frames follow ([`crate::shell::watch_state`]).
    pub(crate) fn pick_look(self, id: String) {
        self.look.set(id);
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

/// The opened component's props and its events, in the settings pane.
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

//! `Select` — controlled dropdown. Ported to the extensible
//! namespace; same API as the closed-enum
//! [`crate::components::select`]. The component's only stylable axis
//! today is `size` (trigger height) — adding a Tone trait would let
//! authors color the trigger when the value carries semantic meaning
//! (e.g. selecting an alert level). Not wired yet; lands here when
//! there's a concrete use case.
//!
//! `disabled` (reactive) makes the Select read-only: the trigger's
//! pressable is disabled (it won't open, and it leaves keyboard focus), the
//! trigger sheet's `state disabled` overlay dims it, and an open menu
//! closes if the Select goes disabled under it.
//!
//! ```ignore
//! ui! {
//!     Select(
//!         value = value,
//!         on_change = on_change,
//!         options = vec![
//!             SelectOption::new("apple", "Apple"),
//!             SelectOption::new("pear", "Pear"),
//!         ],
//!     )
//! }
//! ```
//!
//! A row can carry a muted second line under its label —
//! `SelectOption::new("pear", "Pear").with_description("Soft once ripe")`.
//! It is drawn in the menu only; the trigger shows the label.
//!
//! A row can lead with an icon,
//! `SelectOption::new("star", "Star").with_icon(icons_lucide::STAR)`. It is
//! decorative (hidden from assistive technology, so the label names the row)
//! and drawn in the menu only. Every row of both `Select` and `Autocomplete`
//! is idea-ui's own composed views, so it looks the same on every backend.
//!
//! `SelectOption::new("night", "Night").rule_before()` draws a rule above that
//! row, parting it from the ones before without naming them.
//!
//! `leading_icon` puts a glyph before the value in the trigger, naming what
//! is picked; `icon` replaces the chevron instead.
//!
//! Consecutive rows that name the same group sit under one heading —
//! `SelectOption::new("m", "Meters").group("Drilling")`. A heading can't be
//! picked or take the keyboard cursor, and a group with no rows left (a filter
//! emptied it) draws no heading. Order the list so a group's rows are adjacent,
//! and put ungrouped rows first: a row with no group after a grouped one reads
//! as part of the group above it.
//!
//! `options` is reactive: pass a `Signal<Vec<SelectOption>>` (or `rx!`)
//! and rows that arrive later — a fetch that lands after mount — appear in
//! the trigger label and the menu, even while it is open. Pass the signal
//! itself, not `opts.get()`: a `.get()` at the call site is read once, like
//! any prop.

use std::rc::Rc;

use std::time::Duration;

use runtime_core::animation::{AnimProp, AnimatedValue, TweenTo};
use runtime_core::stylesheet;
use runtime_core::primitives::overlay::{overlay, BackdropMode};
use runtime_core::primitives::portal::{AnchorTarget, ElementAlign, ElementSide, ViewportPlacement};
use runtime_core::{
    component, each_keyed, effect, rx, signal, ui, EachKey, EachRowBuild, Color, Element, FillRule, IconData, IdealystSchema,
    IntoElement, Length, Position, PressableHandle, Reactive, LiveValue, Ref, Signal, StyleApplication, StyleSheet, ViewHandle,
    component_styles, AlignItems, Cursor, FlexDirection, JustifyContent, TextAlign,
};

use idea_theme::theme::IdeaThemeRef;

// The `icon` primitive builder — the Select trigger's chevron.
use runtime_core::icon;
use crate::components::icon::Icon;

component_styles! {
    /// The styled sections of [`Select`] — and of the whole dropdown
    /// family: `Autocomplete`, `Menu`/`SubMenu` and the date pickers drop
    /// the same `menu` panel and `option` rows, and the date pickers' field
    /// is a `trigger`, so restyling these slots restyles every dropdown.
    pub Select<IdeaThemeRef> {
        /// The always-visible button. Mirrors Field's shape (background,
        /// border, size arms, and Field's phone floor: at least
        /// `MIN_TOUCH_TARGET_PX` tall through the `Sm` band,
        /// `trigger_touch_target`) so a Select sits next to a Field without
        /// juddering.
        slot trigger {
            extend(trigger_touch_target)
            base(t) {
                background: t.color.control(),
                color: t.color.text(),
                padding_vertical: t.spacing.sm(),
                padding_horizontal: t.spacing.md(),
                border_radius: t.radius.md(),
                border_width: 1.0,
                border_color: t.color.border(),
                font_size: t.typography.body_size(),
                text_align: TextAlign::Left,
                min_width: 160.0,
                // Row: label on the left, chevron on the right.
                flex_direction: FlexDirection::Row,
                align_items: AlignItems::Center,
                justify_content: JustifyContent::SpaceBetween,
                gap: t.spacing.sm(),
                cursor: Cursor::Pointer,
            }
            // When the menu is open, highlight with the focus ring (like Field).
            variant open {
                #[default]
                off(_t) {}
                on(t) {
                    border_color: t.color.focus_ring(),
                }
            }
            variant size {
                sm(t) {
                    padding_vertical: t.spacing.xs(),
                    padding_horizontal: t.spacing.sm(),
                    font_size: t.typography.body_sm_size(),
                }
                #[default]
                md(t) {
                    padding_vertical: t.spacing.sm(),
                    padding_horizontal: t.spacing.md(),
                    font_size: t.typography.body_size(),
                }
                lg(t) {
                    padding_vertical: t.spacing.md(),
                    padding_horizontal: t.spacing.lg(),
                    font_size: t.typography.body_lg_size(),
                }
            }
            state hovered(t) {
                border_color: t.color.border_hover(),
            }
            // Keyboard/pointer focus paints the same indigo ring as `open` and as
            // Field's `state focused` — the cross-platform focus indicator that
            // replaces the native macOS ring (suppressed in the pressable host).
            state focused(t) {
                border_color: t.color.focus_ring(),
            }
            // `Select(disabled = …)`: dimmed like a disabled Field, with the
            // default arrow instead of the base's hand cursor.
            state disabled(_t) {
                opacity: 0.55,
                cursor: Cursor::Default,
            }
            transitions {
                background: 250ms EaseInOut,
                border_color: 150ms EaseOut,
                color: 250ms EaseInOut,
            }
        }

        /// The value (or placeholder) in the trigger — the date pickers'
        /// too. Its own ink and type, sized with the trigger: native text
        /// takes none from the pressable around it.
        slot label {
            base(t) {
                color: t.color.text(),
                font_size: t.typography.body_size(),
            }
            variant size {
                sm(t) { font_size: t.typography.body_sm_size() }
                #[default]
                md(t) { font_size: t.typography.body_size() }
                lg(t) { font_size: t.typography.body_lg_size() }
            }
        }

        /// The dropdown panel, rendered inside an overlay.
        slot menu {
            base(t) {
                // NO font_family pin, deliberately. The menu portals under
                // `<body>` (outside the app tree's inherited font), which used
                // to need an `active_font_family()` pin here against the
                // browser-serif fallback — but a dynamic font is the one thing
                // that disqualifies a sheet from preminting, and the pin is
                // redundant now: the theme's default text font is DECLARED ON
                // THE DOCUMENT ROOT on every build (live publication +
                // premint's `--iy-default-font` hook), so a portal inherits it
                // through `<body>`, and the live static path additionally
                // folds it into fontless rules at apply. Pinned by
                // `select_menu_sheet_premints_and_rides_the_default_font`.
                background: t.color.surface(),
                border_radius: t.radius.md(),
                border_width: 1.0,
                border_color: t.color.border(),
                padding: t.spacing.xs(),
                gap: Length::Px(2.0),
                flex_direction: FlexDirection::Column,
                min_width: 200.0,
                shadow: runtime_core::Shadow {
                    x: 0.0,
                    y: 8.0,
                    blur: 24.0,
                    color: runtime_core::Color("rgba(15, 17, 21, 0.18)".into()).into(),
                },
            }
            transitions {
                background: 250ms EaseInOut,
                border_color: 250ms EaseInOut,
            }
        }

        /// One row in the menu. On a phone it is floored at the tap
        /// target's height ([`crate::touch`]), as a `Menu` row is, with its
        /// text centred in the row.
        slot option {
            extend(option_touch_target)
            base(t) {
                // A column whose text sits in the middle of the row, so the
                // phone floor adds space above and below the label evenly.
                justify_content: JustifyContent::Center,
                background: Color("transparent".into()),
                color: t.color.text(),
                padding_vertical: t.spacing.xs(),
                padding_horizontal: t.spacing.sm(),
                border_radius: t.radius.sm(),
                font_size: t.typography.body_size(),
                text_align: TextAlign::Left,
                cursor: Cursor::Pointer,
            }
            // `on` = the COMMITTED selection (solid primary). `cursor` = the
            // keyboard cursor resting on a row that is NOT the selection
            // (Autocomplete's ArrowUp/ArrowDown position) — styled like the
            // hover state, since pointer hover and keyboard cursor mean the
            // same thing: "Enter/click commits this row". Two distinct looks so
            // an open menu never shows two solid rows. Select uses only
            // `on`/`off`.
            variant active {
                #[default]
                off(_t) {}
                cursor(t) {
                    background: t.color.surface_alt(),
                }
                on(t) {
                    background: t.intent.primary.solid_bg(),
                    color: t.intent.primary.solid_text(),
                }
            }
            // `on` = an Autocomplete MULTI-select row: a leading checkbox
            // beside the label, centred on it, the same shape as a
            // checkable `Menu` item. A single-select row holds only its
            // text, so it keeps the default column.
            variant multi {
                #[default]
                off(_t) {}
                on(t) {
                    flex_direction: FlexDirection::Row,
                    align_items: AlignItems::Center,
                    // In a row the base's centring would move the checkbox
                    // and label to the middle of the row's width.
                    justify_content: JustifyContent::FlexStart,
                    gap: t.spacing.sm(),
                }
            }
            state hovered(t) {
                background: t.color.surface_alt(),
            }
            transitions {
                background: 150ms EaseOut,
                color: 150ms EaseOut,
            }
        }

        /// A group's heading above its rows ([`SelectOption::group`]): muted
        /// and quiet, on the rows' text column. Not a row: it never presses
        /// or takes the keyboard cursor.
        slot option_group {
            base(t) {
                color: t.color.text_muted(),
                font_size: t.typography.overline_size(),
                font_weight: runtime_core::FontWeight::SemiBold,
                letter_spacing: 0.8,
                text_transform: runtime_core::TextTransform::Uppercase,
                padding_vertical: t.spacing.xs(),
                padding_horizontal: t.spacing.sm(),
            }
        }

        /// Sets a row's icon ([`SelectOption::with_icon`]) beside its text;
        /// a row without one never builds it.
        slot option_lead {
            base(t) {
                flex_direction: FlexDirection::Row,
                align_items: AlignItems::Center,
                gap: t.spacing.sm(),
            }
        }

        /// Stacks a row's label over its optional description
        /// (`SelectOption::with_description`); a row without one renders
        /// the bare label and never builds it.
        slot option_body {
            base(_t) {
                flex_direction: FlexDirection::Column,
            }
        }

        /// The row's label text. It carries its own size and color because
        /// native text widgets (UILabel / TextView / NSTextField) don't
        /// inherit the row's — without them the label on the committed
        /// solid-primary row kept the plain text color on iOS. Its `active`
        /// arm tracks the row's `on`; `cursor`/hover rows keep the plain
        /// text color.
        slot option_label {
            base(t) {
                font_size: t.typography.body_size(),
                color: t.color.text(),
            }
            variant active {
                #[default]
                off(t) { color: t.color.text() }
                on(t)  { color: t.intent.primary.solid_text() }
            }
            transitions {
                color: 150ms EaseOut,
            }
        }

        /// A row's muted second line — the theme's help/caption treatment.
        /// On the committed (`on`, solid primary) row the muted color would
        /// lose contrast, so it takes the solid text color.
        slot option_description {
            base(t) {
                color: t.color.text_muted(),
                font_size: t.typography.body_sm_size(),
            }
            variant active {
                #[default]
                off(t) { color: t.color.text_muted() }
                on(t)  { color: t.intent.primary.solid_text() }
            }
            transitions {
                color: 150ms EaseOut,
            }
        }
    }
}

/// The trigger's phone tap target: the height half of the shared floor,
/// as on Field's input. The trigger keeps its own `min_width`.
fn trigger_touch_target(s: &mut runtime_core::SlotRestyle<'_, SelectStyles>) {
    crate::touch::touch_target_height(s);
}

/// An option row's phone tap target: the height half of the shared floor,
/// the same rule a `Menu` row takes. A row already spans its panel, so it
/// needs no width floor.
fn option_touch_target(s: &mut runtime_core::SlotRestyle<'_, SelectStyles>) {
    crate::touch::touch_target_height(s);
}

/// Full-bleed, fully-transparent backdrop for the open menu: it catches the
/// outside click (and a re-press of the trigger) that dismisses the dropdown,
/// without dimming the page. Mirrors `Popover`'s backdrop. `backdrop_style`
/// *replaces* the backdrop's styling, so this must set the full-viewport inset
/// itself — a background-only sheet would collapse to zero and catch nothing.
fn transparent_backdrop_sheet() -> std::rc::Rc<StyleSheet> {
    SelectBackdropSheet::sheet()
}

// `stylesheet!` (LINK-time), not `premint_as`: the dropdown constructs on
// OPEN, which the premint dump's crawl never does — see `popover.rs`.
stylesheet! {
    SelectBackdropSheet<()> {
        base(_t) {
            position: Position::Absolute,
            top: Length::Px(0.0),
            left: Length::Px(0.0),
            right: Length::Px(0.0),
            bottom: Length::Px(0.0),
            background: Color("transparent".into()),
        }
    }
}

use idea_theme::tokens;

/// Default trigger affordance: lucide's `chevron-down`, rotated when the
/// menu opens. Authors override it via [`SelectProps::icon`]. Shared with
/// `Autocomplete`'s disclosure chevron.
/// The row's `active` arm for a committed (`on`) or plain (`off`) row.
pub(crate) fn option_active(selected: bool) -> SelectActive {
    if selected {
        SelectActive::On
    } else {
        SelectActive::Off
    }
}

/// The side of a menu row's option icon ([`SelectOption::with_icon`]).
const OPTION_ICON_PX: f32 = 16.0;

pub(crate) const CHEVRON_DOWN: IconData = IconData {
    view_box: (24, 24),
    paths: &["M6 9l6 6 6-6"],
    fill_rule: FillRule::NonZero,
    filled: false
};

/// How fast the trigger chevron flips between its closed (0°) and open
/// (180°) positions. Short + eased-out so it feels snappy, not floaty.
const CHEVRON_SPIN_MS: u64 = 130;

/// Point size of the Select trigger's chevron at every trigger size.
const SELECT_CHEVRON_PX: f32 = 16.0;

/// A muted `glyph` that rotates 180° while `open` is true, tweening over
/// [`CHEVRON_SPIN_MS`]. The disclosure affordance shared by `Select`'s
/// trigger and `Autocomplete`'s chevron button, so both flip identically.
/// Wrapped in a bound view because `RotateZ` animates a `ViewHandle`.
pub(crate) fn rotating_chevron(test_id: crate::testing::Id, glyph: IconData, size_px: f32, open: Signal<bool>) -> Element {
    let glyph = icon(glyph)
        .size(size_px)
        .color(|| tokens().color.text_muted().resolve())
        .into_element();
    with_test_id!(runtime_core::view(vec![glyph]), crate::testing::part(test_id, "chevron")).bind(turn_with(open, 180.0)).into_element()
}

/// A view handle whose rotation follows `open`: `open_degrees` while it
/// reads true, 0 while false, tweening over [`CHEVRON_SPIN_MS`]. It
/// starts where `open` is, so an affordance mounted open doesn't spin on
/// mount. Bind it to the view holding the glyph: `RotateZ` animates a
/// `ViewHandle`.
pub(crate) fn turn_with(open: Signal<bool>, open_degrees: f32) -> Ref<ViewHandle> {
    let handle: Ref<ViewHandle> = Ref::new();
    let rot = AnimatedValue::new(if open.peek() { open_degrees } else { 0.0 });
    rot.bind(handle, AnimProp::RotateZ);
    effect!({
        let target = if open.get() { open_degrees } else { 0.0 };
        if rot.get() != target || rot.is_animating() {
            let animation = TweenTo::new(target, Duration::from_millis(CHEVRON_SPIN_MS)).ease_out();
            rot.animate(animation);
        }
    });
    handle
}

/// One published snapshot of an option list. Compares by IDENTITY: a
/// signal's guarded `set` skips equal writes, `SelectOption` can't be
/// compared (its label is `Reactive`), and every publish is a fresh `Rc`,
/// so each new list from the host counts as a change.
#[derive(Clone)]
pub(crate) struct OptionList(Rc<Vec<SelectOption>>);

impl PartialEq for OptionList {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl std::ops::Deref for OptionList {
    type Target = [SelectOption];
    fn deref(&self) -> &[SelectOption] {
        &self.0
    }
}

/// The live option list behind [`Select`] and `Autocomplete`, as a signal
/// of a shared snapshot. Reading it is an `Rc` clone rather than a `Vec`
/// clone (a `Reactive::Static` `.get()` clones the whole list), and every
/// reader in one pass sees the same snapshot. A static list gets a signal
/// nothing writes; a live one gets a scope-owned effect that republishes
/// each change. Must run in a component body (the effect's owner).
///
/// The effect's first run only subscribes: the signal already holds those
/// rows. Publishing them again would stage a write (a new `Rc` is a new
/// value), so the trigger label's build-time read would log
/// `idealyst[staged-read]` and every reader would run twice at mount.
pub(crate) fn live_options(
    options: Reactive<Vec<SelectOption>>,
) -> runtime_core::ReadSignal<OptionList> {
    let list = signal(OptionList(Rc::new(options.get_untracked())));
    if !options.is_static() {
        let mut seeded = true;
        options.bind(move |v| {
            if !std::mem::take(&mut seeded) {
                list.set(OptionList(Rc::new(v)));
            }
        });
    }
    list.read_only()
}

/// One selectable row in a [`Select`] (and in `Autocomplete`'s dropdown).
/// `id` is the value committed to the bound signal when chosen; `label` is
/// what the user sees; the optional `description` is a muted second line
/// drawn under the label in the menu row — a hint, or a note on what
/// picking the row does.
///
/// ```ignore
/// SelectOption::new("form_entry.address", "Address")
///     .with_description("as its one-line label")
/// ```
///
/// The description belongs to the MENU ROW only: the Select trigger, the
/// Autocomplete input, and the multi-select summary keep showing just the
/// label. `Autocomplete`'s filter matches it as well as the label.
#[derive(Clone, IdealystSchema, runtime_core::Remote)]
pub struct SelectOption {
    /// Stable value committed to the `Select`'s `value` signal when this
    /// row is chosen. Compared against the current value to mark the
    /// selected row.
    pub id: String,
    /// Row label. `LiveValue<String>` — static or live (signal/`rx!`).
    pub label: LiveValue<String>,
    /// Optional muted second line under the label in the menu row (smaller
    /// type, the theme's muted text color). `None` (the default from
    /// [`SelectOption::new`]) draws the label alone. Static or live
    /// (signal/`rx!`). Set it with [`SelectOption::with_description`].
    pub description: Option<LiveValue<String>>,
    /// The heading this row sits under in the menu. Consecutive rows naming
    /// the same group share one non-selectable heading; `None` (the default
    /// from [`SelectOption::new`]) draws no heading. Set it with
    /// [`SelectOption::group`].
    pub group: Option<String>,
    /// Optional icon drawn before the label in the menu row, in `Select`
    /// and `Autocomplete` alike (the trigger and the input show the label
    /// alone). Decorative: hidden from assistive technology, so the label
    /// must name the row by itself. `None` (the default) draws no icon.
    /// Set it with [`SelectOption::with_icon`].
    pub icon: Option<IconData>,
    /// Draw a rule above this row in the menu, setting it and the rows after
    /// it apart from those before; above its group's heading when the group
    /// starts here. Nothing is drawn above the menu's first row, so a list
    /// filtered down to this row has no stray rule. Set it with
    /// [`SelectOption::rule_before`].
    pub rule_before: bool,
    /// Optional robot/E2E test id for this option's menu row (the
    /// pressable that picks it) — in `Select` and `Autocomplete` alike.
    /// Set it with [`SelectOption::test_id`]. Inert outside a robot build.
    pub test_id: Option<&'static str>,
}

/// Same text (both static) or the same live source (both reactive, one
/// `Rc`). A live source can't be compared by value without reading it.
fn live_text_eq(a: &LiveValue<String>, b: &LiveValue<String>) -> bool {
    match (a, b) {
        (LiveValue::Static(a), LiveValue::Static(b)) => a == b,
        (LiveValue::Dynamic(a), LiveValue::Dynamic(b)) => Rc::ptr_eq(a, b),
        _ => false,
    }
}

/// Equal when the ids and groups match and the labels (and descriptions) are the same
/// text (both static) or the same live source (both reactive, one `Rc`).
/// This is what lets a host keep its rows in a `Signal<Vec<SelectOption>>`
/// (signals skip equal writes) and pass that signal as `options`.
impl PartialEq for SelectOption {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
            && self.test_id == other.test_id
            && self.group == other.group
            && self.icon == other.icon
            && self.rule_before == other.rule_before
            && live_text_eq(&self.label, &other.label)
            && match (&self.description, &other.description) {
                (None, None) => true,
                (Some(a), Some(b)) => live_text_eq(a, b),
                _ => false,
            }
    }
}

/// A design model and `idealyst docs` edit an option in a select as a
/// record of its id, label, description and group heading; the code is the
/// builder chain. A test id and an icon are the app's to set in code. Compiled only in a
/// previews build (`#[prop_control]`).
#[runtime_core::prop_control]
impl runtime_core::previews::PropControl for SelectOption {
    fn control() -> runtime_core::previews::Control {
        use runtime_core::previews::{Control, PropControl};
        Control::Group(vec![
            ("id".to_string(), Control::Text),
            ("label".to_string(), Control::Text),
            ("description".to_string(), <Option<String> as PropControl>::control()),
            ("group".to_string(), <Option<String> as PropControl>::control()),
        ])
    }
    fn to_value(&self) -> runtime_core::previews::ControlValue {
        use runtime_core::previews::{ControlValue, PropControl};
        ControlValue::Group(vec![
            ControlValue::Text(self.id.clone()),
            ControlValue::Text(self.label.get_untracked()),
            self.description.as_ref().map(|d| d.get_untracked()).to_value(),
            self.group.to_value(),
        ])
    }
    fn from_value(value: &runtime_core::previews::ControlValue) -> Option<Self> {
        use runtime_core::previews::{ControlValue, PropControl};
        let ControlValue::Group(parts) = value else { return None };
        let [ControlValue::Text(id), ControlValue::Text(label), description, group] = parts.as_slice() else { return None };
        let mut option = SelectOption::new(id.clone(), label.clone());
        if let Some(description) = <Option<String> as PropControl>::from_value(description)? {
            option = option.with_description(description);
        }
        if let Some(group) = <Option<String> as PropControl>::from_value(group)? {
            option = option.group(group);
        }
        Some(option)
    }
    fn code(&self) -> Option<String> {
        let mut code = format!("SelectOption::new({:?}, {:?})", self.id, self.label.get_untracked());
        if let Some(description) = &self.description {
            code += &format!(".with_description({:?})", description.get_untracked());
        }
        if let Some(group) = &self.group {
            code += &format!(".group({group:?})");
        }
        Some(code)
    }
    fn imports(_: &runtime_core::previews::ControlValue) -> Vec<String> {
        vec![concat!(module_path!(), "::SelectOption").to_string()]
    }
}

impl SelectOption {
    /// A row with an id and a label, and no description.
    pub fn new(id: impl Into<String>, label: impl Into<LiveValue<String>>) -> Self {
        Self { id: id.into(), label: label.into(), description: None, group: None, icon: None, rule_before: false, test_id: None }
    }

    /// Give this option's menu row a robot/E2E test id.
    pub fn test_id(mut self, id: &'static str) -> Self {
        self.test_id = Some(id);
        self
    }

    /// Draw `icon` before the label in this option's menu row.
    pub fn with_icon(mut self, icon: IconData) -> Self {
        self.icon = Some(icon);
        self
    }

    /// Draw a rule above this row in the menu.
    pub fn rule_before(mut self) -> Self {
        self.rule_before = true;
        self
    }

    /// Draw this row under a group heading in the menu.
    pub fn group(mut self, name: impl Into<String>) -> Self {
        self.group = Some(name.into());
        self
    }

    /// Add a muted second line under the label in the menu row. Static
    /// (`&str`/`String`) or live (`Signal<String>`/`rx!`).
    pub fn with_description(mut self, description: impl Into<LiveValue<String>>) -> Self {
        self.description = Some(description.into());
        self
    }
}

/// One entry of a menu's row list: a group heading, or the option at this
/// index of the full list.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum MenuEntry {
    /// A heading. `key` is unique within the menu: the same group name can
    /// head two separate runs of rows.
    Heading { name: String, key: String },
    /// The rule above a row that asked for one
    /// ([`SelectOption::rule_before`]).
    Rule { key: String },
    /// A row: an index into the options.
    Row(usize),
}

/// The menu's entries for the `shown` option indices, in order: a heading
/// wherever the group changes, so a group with no shown rows has none. Headings
/// live only here. Keyboard navigation walks `shown`, so the cursor can't land
/// on one. Pure so the grouping is unit-tested without a backend.
pub(crate) fn menu_entries(options: &[SelectOption], shown: &[usize]) -> Vec<MenuEntry> {
    let mut entries = Vec::with_capacity(shown.len());
    let mut current: Option<&str> = None;
    let mut runs: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
    for &i in shown {
        let Some(option) = options.get(i) else { continue };
        // Never above the first thing in the menu.
        if option.rule_before && !entries.is_empty() {
            entries.push(MenuEntry::Rule { key: format!("__rule/{i}") });
        }
        let group = option.group.as_deref();
        if group != current {
            if let Some(name) = group {
                let run = runs.entry(name).or_insert(0);
                entries.push(MenuEntry::Heading { name: name.to_string(), key: format!("__group/{run}/{name}") });
                *run += 1;
            }
            current = group;
        }
        entries.push(MenuEntry::Row(i));
    }
    entries
}

/// A group's heading in a menu. Text, not a pressable: it can't be picked.
pub(crate) fn option_group_heading(name: String, style_override: Option<&runtime_core::SlotOverride>) -> Element {
    runtime_core::text(name)
        .with_style(SelectStyles::option_group().overridden(style_override))
        .into_element()
}

/// The rule a row's [`SelectOption::rule_before`] draws: the same hairline
/// as between list rows. Not a row: it never presses or takes the cursor.
pub(crate) fn option_rule() -> Element {
    ui! { view(style = crate::components::divider::DividerStyles::root()) {} }
}

/// The content of a menu row: the label alone, or — when the option has a
/// description — a column of the label over the muted description, with
/// the option's icon (if any) before either. Shared by `Select`'s and
/// `Autocomplete`'s rows so both draw them identically. `selected` is read live by both texts' styles: the
/// committed row paints solid primary, so the label and description take
/// the solid text color there. Each text carries its own color because
/// native text widgets don't inherit the row's.
pub(crate) fn option_text(
    label: LiveValue<String>,
    description: Option<LiveValue<String>>,
    icon: Option<IconData>,
    selected: impl Fn() -> bool + 'static,
) -> Element {
    let selected = Rc::new(selected);
    let solid = selected.clone();
    let active = move || {
        let selected = selected.clone();
        Reactive::Dynamic(Rc::new(move || option_active(selected())))
    };
    // `label` is a `LiveValue<String>` — routed through `IntoTextSource`
    // (Static→Static, Dynamic→Bound) so a live label re-paints its row.
    let label = runtime_core::text(label)
        .with_style(SelectStyles::option_label().set(active()))
        .into_element();
    let body = match description {
        None => label,
        Some(description) => {
            let description = runtime_core::text(description)
                .with_style(SelectStyles::option_description().set(active()))
                .into_element();
            runtime_core::view(vec![label, description])
                .with_style(SelectStyles::option_body())
                .into_element()
        }
    };
    let Some(data) = icon else {
        return body;
    };
    // `None` paints in the theme's text color; the committed solid row
    // needs the solid text color its label takes.
    let color = rx!(solid().then(|| idea_theme::tokens().intent.primary.solid_text().resolve()));
    let glyph = ui! { Icon(data = data, color = color, size = OPTION_ICON_PX) };
    let glyph = runtime_core::view(vec![glyph]).a11y_hidden(true).into_element();
    runtime_core::view(vec![glyph, body])
        .with_style(SelectStyles::option_lead())
        .into_element()
}

// Reactive-by-default: `#[props]` rewrites each scalar-DATA field `T` →
// `Reactive<T>`. AUTO-SKIPPED: `value` (a `Signal` reactive source) and
// `on_change` (an `Rc` handler). `options` is a `Vec`, which the macro
// skips as a list, so it opts in with `#[prop(reactive)]`: it is DATA (rows
// loaded after mount are the common case), not an element list.
// `size` routes into the reactive `trigger_style` sink; `placeholder` is read
// live inside the trigger's label text source. `icon` is structural (the
// chevron is built once into a bound view) — see the TODO in the body.
#[runtime_core::props(styles = SelectStyles)]
#[derive(IdealystSchema)]
pub struct SelectProps {
    /// Controlled selected value — the `id` of the chosen
    /// [`SelectOption`]. The host owns the signal; selecting a row sets
    /// it via `on_change`.
    pub value: Signal<String>,
    /// Fires with the chosen option's `id` when the user picks a row.
    pub on_change: Rc<dyn Fn(String)>,
    /// The rows to offer in the dropdown menu. Reactive: pass a
    /// `Signal<Vec<SelectOption>>` (or `rx!`) for rows that change after
    /// mount; a plain `vec![…]` is a fixed list.
    #[prop(example = vec![
        SelectOption::new("free", "Free"),
        SelectOption::new("pro", "Pro").with_description("For growing teams"),
        SelectOption::new("enterprise", "Enterprise").with_description("SSO and audit logs"),
    ])]
    #[prop(reactive)]
    #[schema(constraint = "reactive: static Vec<SelectOption> or Signal/rx!")]
    pub options: Vec<SelectOption>,
    /// Trigger height. Default Md.
    pub size: SelectSize,
    /// Text shown on the trigger when no option matches `value`.
    /// `Reactive<Option<String>>`.
    #[prop(example = Some(String::from("Choose a plan")))]
    pub placeholder: Option<String>,
    /// Trailing affordance icon, rotated 180° while the menu is open.
    /// Defaults to a chevron when `None`; pass `Some(icons_lucide::…)` to
    /// customize it.
    pub icon: Option<IconData>,
    /// A glyph before the value, naming what the picker picks (a palette for
    /// a theme). Decorative: hidden from assistive technology, so the value
    /// or `placeholder` must still name the choice. The chevron stays. `None`
    /// (the default) draws nothing and leaves the trigger as it was.
    #[prop(static)]
    pub leading_icon: Option<IconData>,
    /// Make the Select read-only. While `true` the trigger does not open
    /// the menu (mouse, keyboard and programmatic presses alike), is out of
    /// keyboard focus, and dims (the trigger sheet's `state disabled`
    /// overlay); `on_change` therefore never fires. An open menu closes if
    /// the Select becomes disabled. Default `false`. Reactive: pass a
    /// `Signal<bool>`/`rx!` and it enables and disables in place.
    #[schema(constraint = "reactive: static bool or Signal/rx!")]
    pub disabled: bool,
    /// Caps the dropdown's width, in pixels. Longer option labels and
    /// descriptions wrap onto further lines inside the cap. `None` (the
    /// default) sizes the menu to its longest row.
    #[prop(static)]
    #[schema(constraint = "pixels, > 0")]
    pub max_width: Option<f32>,
    /// Optional robot/E2E test id, forwarded to the trigger (the pressable
    /// that opens the menu). Each option's row takes its own
    /// [`SelectOption::test_id`]. Inert outside a robot build.
    pub test_id: Option<&'static str>,
    /// Below `Sm`, open the options in a bottom sheet rather than a menu
    /// anchored to the trigger. Default `true`; `false` keeps the anchored
    /// menu at every width.
    #[prop(static)]
    pub sheet_on_phone: bool,
}

impl Default for SelectProps {
    fn default() -> Self {
        Self {
            value: runtime_core::signal(String::new()),
            on_change: Rc::new(|_| {}),
            options: Reactive::Static(Vec::new()),
            size: Reactive::Static(SelectSize::default()),
            placeholder: Reactive::Static(None),
            icon: Reactive::Static(None),
            leading_icon: None,
            disabled: Reactive::Static(false),
            max_width: None,
            test_id: None,
            sheet_on_phone: true,
            styles: Default::default(),
        }
    }
}

/// Controlled dropdown: a pressable trigger showing the selected
/// option's label (or `placeholder`), opening an anchored menu of
/// [`SelectOption`] rows. Choosing a row fires `on_change` and closes
/// the menu.
#[component]
pub fn Select(props: SelectProps) -> Element {
    let test_id = props.test_id;
    let value = props.value;
    // Re-anchored: a pick closes the menu that fired it (see
    // `anchor_to_component`).
    let on_change = super::anchor_to_component(props.on_change.clone());
    let max_width = props.max_width;
    let size = props.size.clone();
    let placeholder = props.placeholder.clone();
    let options = live_options(props.options.clone());
    // TODO(reactive-sweep): `icon` is read once to build the chevron glyph +
    // bound rotation view (structural). A live `icon` source would need the
    // chevron rebuilt — route it once the trigger affordance is restructured
    // to swap the glyph reactively. Snapshot for now.
    let icon_data = props.icon.get().unwrap_or(CHEVRON_DOWN);

    let open: Signal<bool> = signal(false);
    // This open is a sheet: decided at each open by the width, and held
    // until it closes.
    let sheet_open: Signal<bool> = signal(false);
    let sheet_choice = super::picker_sheet::SheetChoice::new(props.sheet_on_phone);
    let trigger_ref: Ref<PressableHandle> = Ref::new();

    let label_placeholder = placeholder.clone();
    // `placeholder` is read LIVE inside the trigger's label source, so a
    // reactive placeholder re-paints the empty-trigger text in place.
    // (Plain closure into `text(...)` — the reactive text-source
    // conversion is implicit; an explicit `into_text_source` spelling
    // would be redundant.)
    let label_source = move || {
        options
            .get()
            .iter()
            .find(|o| o.id == value.get())
            .map(|o| o.label.get())
            .or_else(|| label_placeholder.get())
            .unwrap_or_default()
    };
    let mut label_style = SelectStyles::label().set(size.clone());
    // The trigger spreads its children apart, so with a glyph before it the
    // value takes the room between and stays next to the glyph.
    if props.leading_icon.is_some() {
        label_style = label_style.inline(runtime_core::StyleRules {
            flex_grow: Some(1.0.into()),
            flex_shrink: Some(1.0.into()),
            min_width: Some(Length::Px(0.0).into()),
            ..Default::default()
        });
    }
    let label_child = runtime_core::text(label_source)
        .with_style(label_style.overridden(props.styles.label.as_ref()))
        .into_element();
    let lead = props.leading_icon.map(|data| {
        let glyph = icon(data)
            .size(SELECT_CHEVRON_PX)
            .color(|| tokens().color.text_muted().resolve())
            .into_element();
        ui! { view { glyph }.a11y_hidden(true) }
    });

    // Trailing chevron that rotates 180° while the menu is open.
    let chevron = rotating_chevron(test_id, icon_data, SELECT_CHEVRON_PX, open);

    // `size` and `open` are read live, so a reactive `size` re-resolves the
    // trigger height in place.
    let trigger_style = SelectStyles::trigger()
        .set(size.clone())
        // Highlight (focus-ring border) while the menu is open.
        .set(Reactive::Dynamic(Rc::new(move || SelectOpen::from(open.get()))))
        .overridden(props.styles.trigger.as_ref());
    // Open on press; the menu's dismiss backdrop handles close — clicking
    // away OR clicking the trigger again lands on the (invisible) backdrop
    // and dismisses, so an open Select closes on the next click anywhere.
    let on_open: Rc<dyn Fn()> = Rc::new(move || {
        sheet_open.set(sheet_choice.now());
        open.set(true);
    });
    let parts: Vec<Element> = lead.into_iter().chain([label_child, chevron]).collect();
    let trigger = runtime_core::pressable(parts, move || (on_open)())
        .with_style(trigger_style)
        .bind(trigger_ref);
    let trigger = with_test_id!(trigger, props.test_id);
    // `disabled` rides the trigger pressable's own binding: the mount
    // handler's press block (so the menu never opens — mouse, keyboard or
    // programmatic), the host's `set_disabled` (out of keyboard focus), and
    // the DISABLED state bit (the sheet's `state disabled` dim). Attached
    // only when the Select can be disabled (Button / Switch parity).
    let trigger = match props.disabled.live() {
        LiveValue::Static(false) => trigger,
        LiveValue::Static(true) => trigger.disabled(true),
        live => {
            // Going disabled while the menu is open closes it: the press
            // block only stops NEW opens, and a read-only Select must not
            // keep offering rows to pick. Scope-adopted like the chevron
            // effect above.
            let close_on_disable = live.clone();
            effect!({
                if close_on_disable.get() {
                    open.set(false);
                    sheet_open.set(false);
                }
            });
            trigger.disabled(move || live.get())
        }
    };
    let trigger = trigger.into_element();

    let menu_on_change = on_change.clone();
    let styles = props.styles.clone();
    let menu_close: Rc<dyn Fn()> = Rc::new(move || {
        open.set(false);
        sheet_open.set(false);
    });
    // The menu and the sheet exist only while open: each open builds one
    // fresh (rows reflect the current `value`), each close takes it down,
    // the sheet after its slide out.
    let (sheet_close, sheet_styles) = (menu_close.clone(), props.styles.clone());
    let build_sheet = move || {
        let (rows_change, rows_close, rows_styles) = (on_change.clone(), sheet_close.clone(), sheet_styles.clone());
        super::picker_sheet::picker_sheet(crate::testing::part(test_id, "sheet"), Some(sheet_close.clone()), move || {
            vec![option_rows(value, options, rows_change.clone(), rows_close.clone(), &rows_styles)]
        })
    };
    ui! {
        view {
            trigger
            if open.get() && !sheet_open.get() {
                {
                    menu_build(
                        test_id,
                        value,
                        options,
                        menu_on_change.clone(),
                        menu_close.clone(),
                        trigger_ref,
                        max_width,
                        &styles,
                    )
                }
            }
            if open.get() && sheet_open.get() {
                { build_sheet() }
            }
        }
    }
}

/// One menu row: commits its id and closes on press, paints `active: on`
/// while it is the committed value.
fn menu_row(
    opt_id: String,
    opt_label: LiveValue<String>,
    opt_description: Option<LiveValue<String>>,
    opt_icon: Option<IconData>,
    opt_test_id: Option<&'static str>,
    value: Signal<String>,
    on_change: Rc<dyn Fn(String)>,
    menu_close: Rc<dyn Fn()>,
    styles: &SelectSlotStyles,
) -> Element {
    let on_click: Rc<dyn Fn()> = Rc::new({
        let opt_id = opt_id.clone();
        move || {
            (on_change)(opt_id.clone());
            (menu_close)();
        }
    });
    let selected_id = opt_id.clone();
    // The keys reach the row in an open menu (`menu_keys`); `lit` is their
    // highlight, drawn with the selected row's wash.
    let handle: Ref<PressableHandle> = Ref::new();
    let lit = runtime_core::signal(false);
    crate::components::menu_keys::key_row(move || handle.with(|h| runtime_core::primitives::portal::AnchorableHandle::rect(h)), lit, on_click.clone());
    let row_style = SelectStyles::option()
        .set(Reactive::Dynamic(Rc::new(move || option_active(value.get() == opt_id || lit.get()))))
        .overridden(styles.option.as_ref());
    let text_child =
        option_text(opt_label, opt_description, opt_icon, move || value.get() == selected_id);
    let row = runtime_core::pressable(vec![text_child], move || (on_click)()).with_style(row_style).bind(handle);
    with_test_id!(row, opt_test_id).into_element()
}

/// The option rows, headed by group: the anchored menu's and the sheet's.
/// Keyed by option id so a list that changes while open (rows loaded after
/// mount) adds and drops rows in place instead of rebuilding the panel.
fn option_rows(
    value: Signal<String>,
    options: runtime_core::ReadSignal<OptionList>,
    on_change: Rc<dyn Fn(String)>,
    menu_close: Rc<dyn Fn()>,
    styles: &SelectSlotStyles,
) -> Element {
    let row_close = menu_close;
    let row_styles = styles.clone();
    each_keyed(move || {
        let options = options.get();
        let shown: Vec<usize> = (0..options.len()).collect();
        menu_entries(&options, &shown)
            .into_iter()
            .map(|entry| {
                let option = match entry {
                    MenuEntry::Heading { name, key } => {
                        let group_style = row_styles.option_group.clone();
                        let build: EachRowBuild =
                            Box::new(move || vec![option_group_heading(name, group_style.as_ref())]);
                        return (EachKey::new(key), build);
                    }
                    MenuEntry::Rule { key } => {
                        let build: EachRowBuild = Box::new(|| vec![option_rule()]);
                        return (EachKey::new(key), build);
                    }
                    MenuEntry::Row(i) => &options[i],
                };
                let opt_id = option.id.clone();
                let opt_label = option.label.clone();
                let opt_description = option.description.clone();
                let opt_icon = option.icon;
                let opt_test_id = option.test_id;
                let on_change = on_change.clone();
                let menu_close = row_close.clone();
                let styles = row_styles.clone();
                let build: EachRowBuild = Box::new(move || {
                    vec![menu_row(
                        opt_id,
                        opt_label,
                        opt_description,
                        opt_icon,
                        opt_test_id,
                        value,
                        on_change,
                        menu_close,
                        &styles,
                    )]
                });
                (EachKey::new(option.id.clone()), build)
            })
            .collect()
    })
}

fn menu_build(
    test_id: crate::testing::Id,
    value: Signal<String>,
    options: runtime_core::ReadSignal<OptionList>,
    on_change: Rc<dyn Fn(String)>,
    menu_close: Rc<dyn Fn()>,
    trigger_ref: Ref<PressableHandle>,
    max_width: Option<f32>,
    styles: &SelectSlotStyles,
) -> Element {
    let rows = option_rows(value, options, on_change, menu_close.clone(), styles);

    // Click-away + re-press-to-close: a FULLSCREEN, transparent dismiss
    // backdrop. An anchored overlay's own backdrop only fills its small
    // anchored box (the portal is positioned at the trigger, and there's no
    // `position: fixed` to escape it), so it can't catch a click elsewhere.
    // A fullscreen `overlay()` portal IS viewport-sized, so its transparent
    // Dismiss backdrop catches every outside click — including on the trigger,
    // which it covers while open — and fires `on_dismiss`.
    let catcher_close = menu_close.clone();
    let catcher = overlay(Vec::new())
        // FullScreen so the portal (and its inset-0 backdrop) is viewport-sized
        // — the default Center placement sizes the portal to its (empty)
        // content, collapsing the backdrop to 0×0.
        .placement(ViewportPlacement::FullScreen)
        .backdrop(BackdropMode::Dismiss)
        .backdrop_style(StyleApplication::new(transparent_backdrop_sheet()))
        // Never trap focus: `overlay()` defaults the trap ON (it's there for
        // `Modal`), and a trapping EMPTY portal bounces focus out of every
        // sibling portal — including the anchored menu beside it. See
        // `popover::dismiss_catcher` for the full note.
        .trap_focus(false)
        .on_dismiss(move || (catcher_close)())
        .into_element();

    // The anchored menu sits ABOVE the catcher (same layer, rendered after).
    // Its own backdrop is None — the catcher owns dismissal; Escape still
    // closes via this `on_dismiss`.
    // Cap + scroll the option list so a long list (e.g. every category in a
    // filter) scrolls within a bounded panel instead of running off-screen.
    let panel = crate::components::menu_panel::scrolling_menu_panel(test_id, vec![rows], max_width);

    let anchored = runtime_core::anchored_overlay(
        AnchorTarget::from(trigger_ref),
        vec![panel],
    )
    .side(ElementSide::Below)
    .align(ElementAlign::Start)
    .offset(4.0)
    .backdrop(BackdropMode::None)
    .trap_focus(false)
    .on_dismiss(move || (menu_close)())
    .into_element();

    runtime_core::view(vec![catcher, anchored]).into_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Regression: the trigger's label was a bare `text` relying on the
    /// trigger's ink and type, which native text does not inherit — iOS drew
    /// it in the system's black at 17pt on a dark theme. It wears the
    /// `label` slot; so does a date picker's trigger.
    #[test]
    fn regression_trigger_label_carries_its_own_ink() {
        with_test_world(|| {
            install_idea_theme(light_theme());
            crate::test_support::assert_text_carries_ink(Select(SelectProps::default()));
            crate::test_support::assert_text_carries_ink(crate::components::date_picker::picker_trigger(
                || "Nov 13, 2026".to_string(),
                runtime_core::signal(false),
                Reactive::Static(SelectSize::default()),
                runtime_core::Ref::new(),
                None,
            ));
        });
    }
    use crate::test_support::{classify, P};
    use idea_theme::testing::with_test_world;
    use idea_theme::theme::{install_idea_theme, light_theme};
    use runtime_core::resolve_style;

    fn grouped() -> Vec<SelectOption> {
        vec![
            SelectOption::new("total", "Total"),
            SelectOption::new("meters", "Meters").group("Drilling"),
            SelectOption::new("holes", "Holes").group("Drilling"),
            SelectOption::new("hours", "Hours").group("Work hours"),
        ]
    }

    fn shape(entries: &[MenuEntry]) -> Vec<String> {
        entries
            .iter()
            .map(|e| match e {
                MenuEntry::Heading { name, .. } => format!("# {name}"),
                MenuEntry::Rule { .. } => "---".to_string(),
                MenuEntry::Row(i) => i.to_string(),
            })
            .collect()
    }

    #[test]
    fn menu_entries_head_each_group_and_hide_an_emptied_one() {
        with_test_world(|| {
            let options = grouped();
            assert_eq!(
                shape(&menu_entries(&options, &[0, 1, 2, 3])),
                ["0", "# Drilling", "1", "2", "# Work hours", "3"],
            );
            assert_eq!(shape(&menu_entries(&options, &[2, 3])), ["# Drilling", "2", "# Work hours", "3"]);
            assert_eq!(shape(&menu_entries(&options, &[0, 3])), ["0", "# Work hours", "3"], "no empty heading");
            assert!(menu_entries(&options, &[]).is_empty());
        });
    }

    /// Each entry becomes an `each_keyed` row, whose keys must be unique: a
    /// group name that heads two separate runs must not collide.
    #[test]
    fn menu_entries_keys_stay_unique_when_a_group_repeats() {
        with_test_world(|| {
            let options = vec![
                SelectOption::new("a", "A").group("G"),
                SelectOption::new("b", "B").group("H"),
                SelectOption::new("c", "C").group("G"),
            ];
            let keys: std::collections::HashSet<String> = menu_entries(&options, &[0, 1, 2])
                .into_iter()
                .filter_map(|e| match e {
                    MenuEntry::Heading { key, .. } => Some(key),
                    MenuEntry::Rule { .. } | MenuEntry::Row(_) => None,
                })
                .collect();
            assert_eq!(keys.len(), 3);
        });
    }

    #[test]
    fn a_rule_before_a_row_parts_it_from_the_rows_above() {
        with_test_world(|| {
            let mut options = grouped();
            options[0] = options[0].clone().rule_before();
            options[3] = options[3].clone().rule_before();
            assert_eq!(
                shape(&menu_entries(&options, &[0, 1, 2, 3])),
                ["0", "# Drilling", "1", "2", "---", "# Work hours", "3"],
                "above its group's heading, and nothing above the first row",
            );
            assert_eq!(shape(&menu_entries(&options, &[3])), ["# Work hours", "3"], "no stray rule once filtered");
            let plain = SelectOption::new("a", "A");
            assert!(plain.clone().rule_before() != plain, "a signal write adding a rule must not be skipped");
        });
    }

    #[test]
    fn a_changed_group_makes_options_unequal() {
        with_test_world(|| {
            let plain = SelectOption::new("a", "A");
            assert!(plain.clone().group("G") != plain, "a signal write of a regrouped row must not be skipped");
            assert!(plain.clone().group("G") == plain.group("G"));
        });
    }


    /// Regression: the open menu's fullscreen catcher must NOT trap focus.
    /// `overlay()` defaults the trap ON, and a trapping EMPTY portal installs
    /// a document-level `focusin` bounce that pulls focus out of every sibling
    /// — including whatever the app has focused behind the Select, and any
    /// focusable content in the anchored menu beside it. See
    /// `popover::dismiss_catcher` for the full note.
    #[test]
    fn regression_select_catcher_does_not_trap_focus() {
        with_test_world(|| {
            install_idea_theme(light_theme());
            let trigger: Ref<PressableHandle> = Ref::new();
            let el = menu_build(
                None,
                runtime_core::signal(String::new()),
                live_options(Reactive::Static(vec![SelectOption::new("a", "A")])),
                Rc::new(|_| {}),
                Rc::new(|| {}),
                trigger,
                None,
                &SelectSlotStyles::default(),
            );
            let kids = match classify(el) {
                P::View { children, .. } => children,
                _ => panic!("the open menu wraps [catcher, anchored] in a View"),
            };
            for (i, portal) in kids.into_iter().flat_map(crate::test_support::portals).enumerate() {
                match portal {
                    P::Portal { trap_focus, .. } => assert!(
                        !trap_focus,
                        "Select portal {i} traps focus — an empty trapping portal steals focus \
                         from the rest of the page while the menu is open"
                    ),
                    _ => panic!("both of the open menu's children must be Portals"),
                }
            }
    });
    }

    // Regression: on macOS the Select trigger showed AppKit's native blue focus
    // ring (the pressable host opted into `NSFocusRingTypeExterior`) instead of
    // the indigo border a Field paints on focus. The fix suppresses the native
    // ring, drives `StateBits::FOCUSED` from the pressable's first-responder
    // transitions, and adds a `state focused` overlay here. This pins the
    // author-visible half: focus resolves the theme focus-ring border. The
    // native ring suppression + FOCUSED driving live in the macOS backend and
    // need a main-thread NSApp, so they're covered by the robot screenshot pass.
    #[test]
    fn regression_select_trigger_focus_paints_focus_ring_border() {
        with_test_world(|| {
            install_idea_theme(light_theme());

            // The focus-ring color the trigger must resolve to when focused.
            let ring = tokens().color.focus_ring().resolve();

            let focused = resolve_style(
                &SelectStyles::trigger().into_style_application().with("__state_focused", "on"),
            );
            let focused_border = focused
                .border_top_color
                .clone()
                .expect("a focused trigger must set a border color")
                .resolve();
            assert_eq!(
                focused_border, ring,
                "a focused Select trigger must paint the theme focus-ring border, not the native ring"
            );

            // Without focus the border is the resting neutral border — proving the
            // ring comes from the `focused` state, not the base.
            let base = resolve_style(&SelectStyles::trigger().into_style_application());
            let base_border = base
                .border_top_color
                .clone()
                .expect("the trigger reserves a border in its base")
                .resolve();
            assert_ne!(
                base_border, ring,
                "the resting trigger border must NOT already be the focus ring"
            );
    });
    }

    /// The `[label, description]` texts of a menu row's text body, plus the
    /// description's resolved style — `None` description when the row is the
    /// bare label.
    fn row_texts(row: Element) -> (Option<String>, Option<(Option<String>, Rc<runtime_core::StyleRules>)>) {
        let P::Pressable { mut children, .. } = classify(row) else {
            panic!("a menu row is a pressable");
        };
        assert_eq!(children.len(), 1, "a Select row holds one text body");
        match classify(children.remove(0)) {
            P::Text { text, .. } => (text, None),
            P::View { children, .. } => {
                let mut kids = children.into_iter().map(classify);
                let Some(P::Text { text: label, .. }) = kids.next() else {
                    panic!("the body's first child is the label text");
                };
                let Some(P::Text { text: desc, style: Some(style), .. }) = kids.next() else {
                    panic!("the body's second child is the styled description text");
                };
                assert!(kids.next().is_none(), "the body is exactly [label, description]");
                (label, Some((desc, style.resolve())))
            }
            _ => panic!("a row body is a text or a [label, description] view"),
        }
    }

    /// Feature: a picker row "form_entry.address" can carry the muted note
    /// "as its one-line label" under its label. The description draws as a
    /// second text in the row — muted color, small type — and a row with no
    /// description stays the bare label (no wrapper view).
    #[test]
    fn select_row_draws_muted_description_under_label() {
        with_test_world(|| {
            install_idea_theme(light_theme());
            let value = runtime_core::signal(String::new());
            let row = menu_row(
                "form_entry.address".to_string(),
                LiveValue::Static("Address".to_string()),
                Some(LiveValue::Static("as its one-line label".to_string())),
                None,
                None,
                value,
                Rc::new(|_| {}),
                Rc::new(|| {}),
                &SelectSlotStyles::default(),
            );
            let (label, desc) = row_texts(row);
            assert_eq!(label.as_deref(), Some("Address"));
            let (desc_text, rules) = desc.expect("a described row draws the description");
            assert_eq!(desc_text.as_deref(), Some("as its one-line label"));
            assert_eq!(
                rules.color.clone().map(|c| c.resolve()),
                Some(tokens().color.text_muted().resolve()),
                "the description is the theme's muted text color"
            );
            assert_eq!(
                rules.font_size.clone().map(|f| f.resolve()),
                Some(tokens().typography.body_sm_size().resolve()),
                "the description is the small (help-text) type size"
            );

            let bare = menu_row(
                "plain".to_string(),
                LiveValue::Static("Plain".to_string()),
                None,
                None,
                None,
                value,
                Rc::new(|_| {}),
                Rc::new(|| {}),
                &SelectSlotStyles::default(),
            );
            let (label, desc) = row_texts(bare);
            assert_eq!(label.as_deref(), Some("Plain"));
            assert!(desc.is_none(), "no description → the label alone, no second line");
        });
    }

    /// The resolved style on a menu row's LABEL text (the bare text, or the
    /// first child of the `[label, description]` body).
    fn row_label_style(row: Element) -> Rc<runtime_core::StyleRules> {
        let P::Pressable { mut children, .. } = classify(row) else {
            panic!("a menu row is a pressable");
        };
        let label = match classify(children.remove(0)) {
            P::Text { style, .. } => style,
            P::View { mut children, .. } => match classify(children.remove(0)) {
                P::Text { style, .. } => style,
                _ => panic!("the body's first child is the label text"),
            },
            _ => panic!("a row body is a text or a [label, description] view"),
        };
        label.expect("the label carries its own style").resolve()
    }

    /// Regression: on iOS the committed row's label rendered black on a
    /// black primary fill. The row's solid text color was set only on the
    /// pressable, which reaches the label through the CSS cascade on web
    /// but not on native (UILabel doesn't inherit color). The label must
    /// carry the color itself — committed and resting.
    #[test]
    fn regression_ios_select_committed_label_black_on_primary() {
        with_test_world(|| {
            install_idea_theme(light_theme());
            let value = runtime_core::signal("a".to_string());
            let row = |id: &str, desc: Option<&str>| {
                menu_row(
                    id.to_string(),
                    LiveValue::Static(id.to_uppercase()),
                    desc.map(|d| LiveValue::Static(d.to_string())),
                    None,
                    None,
                    value,
                    Rc::new(|_| {}),
                    Rc::new(|| {}),
                    &SelectSlotStyles::default(),
                )
            };
            let solid = Some(tokens().intent.primary.solid_text().resolve());
            let plain = Some(tokens().color.text().resolve());
            let color = |r: &Rc<runtime_core::StyleRules>| r.color.clone().map(|c| c.resolve());

            assert_eq!(color(&row_label_style(row("a", None))), solid,
                "the committed bare label takes the solid text color");
            assert_eq!(color(&row_label_style(row("a", Some("note")))), solid,
                "the committed described label takes the solid text color");
            assert_eq!(color(&row_label_style(row("b", None))), plain,
                "an uncommitted label is the plain text color");
            assert_eq!(
                row_label_style(row("b", None)).font_size.clone().map(|f| f.resolve()),
                Some(tokens().typography.body_size().resolve()),
                "the label sets the row's body size itself"
            );
        });
    }

    /// On the committed row (solid primary) the muted color would vanish
    /// into the fill, so the description switches to the solid text color.
    #[test]
    fn select_description_on_committed_row_uses_solid_text() {
        with_test_world(|| {
            install_idea_theme(light_theme());
            let value = runtime_core::signal("a".to_string());
            let row = menu_row(
                "a".to_string(),
                LiveValue::Static("A".to_string()),
                Some(LiveValue::Static("note".to_string())),
                None,
                None,
                value,
                Rc::new(|_| {}),
                Rc::new(|| {}),
                &SelectSlotStyles::default(),
            );
            let (_, desc) = row_texts(row);
            let (_, rules) = desc.unwrap();
            // The committed row's own text color (`active: on`).
            let row_on = resolve_style(
                &SelectStyles::option().set(SelectActive::On).into_style_application(),
            );
            assert_eq!(
                rules.color.clone().map(|c| c.resolve()),
                row_on.color.clone().map(|c| c.resolve()),
                "the description on the solid committed row matches the row's text color"
            );
            assert_ne!(
                rules.color.clone().map(|c| c.resolve()),
                Some(tokens().color.text_muted().resolve()),
                "muted text on the solid primary fill loses contrast"
            );
        });
    }

    /// `with_description` is additive: `new` keeps the two-field shape
    /// (description `None`), and equality accounts for the description so a
    /// `Signal<Vec<SelectOption>>` republishes when only a note changes.
    #[test]
    fn select_option_description_builder_and_equality() {
        with_test_world(|| {
            let plain = SelectOption::new("a", "A");
            assert!(plain.description.is_none());
            let noted = SelectOption::new("a", "A").with_description("note");
            assert_eq!(noted.description.as_ref().and_then(|d| d.static_value()).as_deref(), Some("note"));
            assert!(plain != noted, "a description makes the row differ");
            assert!(noted == SelectOption::new("a", "A").with_description("note"));
            assert!(noted != SelectOption::new("a", "A").with_description("other"));
        });
    }

    // Field report: on web the Select dropdown options rendered in the
    // browser's serif default (Times), not the app font. Root cause: the
    // menu renders inside a portal that mounts under `<body>`, escaping the
    // app tree's inherited `font-family` — and the menu sheet pinned no font
    // of its own, so its text fell out of the cascade. The fix stamps the
    // theme font on the `SelectMenu` panel so the whole dropdown subtree
    // inherits it. This test fails before the fix (`font_family` is `None`).
    #[test]
    fn select_menu_sheet_premints_and_rides_the_default_font() {
        with_test_world(|| {
            install_idea_theme(light_theme());

            // The contract INVERTED with the default-font root declaration:
            // the sheet must NOT pin a font (a dynamic `font_family` is the
            // one premint disqualifier — it kept SelectMenu off build-time
            // CSS, and opening any Select panicked under `--premint-only`).
            // The portal-font guarantee now rides the default-font
            // machinery: the theme font is declared on the DOCUMENT ROOT on
            // every build, so a `<body>`-mounted portal inherits it, and
            // the live static path folds it at apply. That machinery is
            // pinned by the runtime-vocabulary font tests and
            // backend-ssr's `regression_reactive_styled_node_inherits_theme_font`.
            let resolved = resolve_style(&SelectStyles::menu().into_style_application());
            assert!(
                resolved.font_family.is_none(),
                "the menu sheet must not pin a font — that disqualifies it \
                 from preminting; portals get the theme font from the root"
            );
            assert!(
                SelectStyles::menu().into_style_application().preminted_class_list().is_some(),
                "the menu sheet must premint: it first constructs when a \
                 Select OPENS, so only build-time CSS can style it under \
                 --premint-only"
            );
    });
    }
    /// LumiTask #3778: at 390 a Select's trigger measured 35 px tall beside
    /// Field inputs of the same height, both under the 44 pt phone floor.
    /// Field's input now takes the floor, and the trigger, which mirrors
    /// Field's shape, takes it too: at every size through the `Sm` band,
    /// height alone (it keeps its own `min_width`), released at `Md`.
    #[test]
    fn regression_3778_select_trigger_meets_the_touch_floor_on_phones_only() {
        use crate::touch::MIN_TOUCH_TARGET_PX;
        use runtime_core::StyleApplication;
        fn at(app: &StyleApplication, overlays: &[&'static str]) -> Rc<runtime_core::StyleRules> {
            resolve_style(&overlays.iter().fold(app.clone(), |a, axis| a.with(*axis, "on")))
        }
        let min_h = |r: &runtime_core::StyleRules| r.min_height.as_ref().map(|t| t.resolve());
        with_test_world(|| {
            install_idea_theme(light_theme());
            let floor = Some(Length::Px(MIN_TOUCH_TARGET_PX));
            for size in [SelectSize::Sm, SelectSize::Md, SelectSize::Lg] {
                let trigger = SelectStyles::trigger().set(size).into_style_application();
                let wide = at(&trigger, &["__bp_sm", "__bp_md"]);
                for phone in [&[][..], &["__bp_sm"]] {
                    let rules = at(&trigger, phone);
                    assert_eq!(min_h(&rules), floor, "{size:?} at {phone:?}");
                    assert_eq!(rules.min_width, wide.min_width, "{size:?}: the height alone");
                }
                assert_eq!(min_h(&wide), Some(Length::Auto), "{size:?} releases at Md");
            }
        });
    }

    /// CrewForge #3612: at 390 wide a Select's and an Autocomplete's option
    /// rows were shorter than a Menu's. Menu floored its `item` slot at the
    /// phone tap target and the shared `option` slot (Select, Autocomplete
    /// and the date pickers' footer row) had no floor. Every arm a row can
    /// be drawn with (Select's `active` on/off, Autocomplete's keyboard
    /// `cursor` and `multi` rows) now matches Menu's row: 44 tall on `Xs`
    /// and `Sm`, its natural height from the release breakpoint up.
    #[test]
    fn regression_3612_option_rows_take_menus_touch_floor() {
        use crate::components::menu::MenuStyles;
        use crate::touch::MIN_TOUCH_TARGET_PX;
        use runtime_core::StyleApplication;

        fn at(app: StyleApplication, overlays: &[&'static str]) -> Rc<runtime_core::StyleRules> {
            resolve_style(&overlays.iter().fold(app, |app, axis| app.with(*axis, "on")))
        }
        fn min_height(rules: &runtime_core::StyleRules) -> Option<Length> {
            rules.min_height.as_ref().map(|t| t.resolve())
        }
        with_test_world(|| {
            install_idea_theme(light_theme());
            let menu_row = MenuStyles::item().into_style_application();
            let floor = Some(Length::Px(MIN_TOUCH_TARGET_PX));
            assert_eq!(min_height(&at(menu_row.clone(), &[])), floor, "Menu's row is the reference");
            let rows = [
                ("Select row", SelectStyles::option().into_style_application()),
                ("Select's chosen row", SelectStyles::option().set(SelectActive::On).into_style_application()),
                ("Autocomplete cursor row", SelectStyles::option().set(SelectActive::Cursor).into_style_application()),
                ("Autocomplete multi row", SelectStyles::option().set(SelectMulti::On).into_style_application()),
            ];
            for (what, row) in rows {
                for phone in [&[][..], &["__bp_sm"]] {
                    let rules = at(row.clone(), phone);
                    assert_eq!(min_height(&rules), floor, "{what} at {phone:?} is floored like a Menu row");
                    assert_eq!(rules.min_width, None, "{what}: the height alone; a row spans its panel");
                }
                let wide = at(row.clone(), &["__bp_sm", "__bp_md"]);
                assert_eq!(
                    min_height(&wide),
                    min_height(&at(menu_row.clone(), &["__bp_sm", "__bp_md"])),
                    "{what} releases where a Menu row does"
                );
            }
            // The floor's extra height goes above and below the label; a
            // multi row (checkbox + label in a row) keeps them at its start.
            let single = at(SelectStyles::option().into_style_application(), &[]);
            assert_eq!(single.justify_content, Some(JustifyContent::Center));
            let multi = at(SelectStyles::option().set(SelectMulti::On).into_style_application(), &[]);
            assert_eq!(multi.justify_content, Some(JustifyContent::FlexStart));
            assert_eq!(multi.align_items, Some(AlignItems::Center));
        });
    }
}

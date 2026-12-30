//! The file side (spec 3868 UI-2): **Files | Images**, the filter, the
//! designs in their groups with the dependency crates' components, and
//! **Follow edits** at the foot.

use std::rc::Rc;

use icons_lucide::{CHEVRON_DOWN, CHEVRON_RIGHT, SEARCH, X};
use idea_ui::{
    tone, ToneRef, Adornment, ControlSize, ElementAlign, ElementSide, Field, FieldSize, FieldStyles, Icon, List, ListItem,
    ListItemSlotStyles, SegmentOption, SegmentedControl, Stack, StackAlign, StackAxis, StackGap, StackJustify, StackPadding,
    Switch, Tag, Tooltip, Typography, TypographyKind,
};
use idea_ui_layout::{Action, Blank, ListPhase, ListStates};
use runtime_core::accessibility::AccessibilityTraits;
use runtime_shared::primitives::key::{KeyEvent, KeyOutcome};
use runtime_core::{component, rx, stylesheet, ui, Element, FlexDirection, FontWeight, IconData, Length, StyleRules};

use crate::assets::AssetsPanel;
use crate::footer::FOOT_HEIGHT;
use crate::logic::{self, Group, Heading, ListRow, Mark};
use crate::shell::{Form, Studio};

pub(crate) const FILES_SIDE: &str = "files";
pub(crate) const IMAGES_SIDE: &str = "images";

/// A row's height with a mouse, and on a phone's touch.
const ROW_HEIGHT: f32 = 28.0;
const PHONE_ROW_HEIGHT: f32 = 44.0;
/// An adornment's glyph on a small field, as the kit draws it.
const ADORNMENT_PX: f32 = 14.0;
const CHEVRON_PX: f32 = 16.0;
/// The changed-since-opened dot.
const DOT: f32 = 7.0;

#[component]
pub(crate) fn Sidebar(#[prop(required, static)] s: Studio) -> Element {
    let labels = s.labels.get();
    let options = vec![SegmentOption::new(FILES_SIDE, labels.files.clone()), SegmentOption::new(IMAGES_SIDE, labels.images.clone())];
    let pick: Rc<dyn Fn(String)> = Rc::new(move |id: String| s.side.set(id));
    let follow: Rc<dyn Fn(bool)> = Rc::new(move |on: bool| s.follow.set(on));
    ui! {
        view(style = SideColumn(), test_id = "studio-files") {
            Stack(padding = StackPadding::Sm, gap = StackGap::Sm) {
                SegmentedControl(value = rx!(s.side.get()), on_change = pick, options = options, size = ControlSize::Sm, block = true)
            }
            scroll_view(style = SideScroll()) {
                Stack(padding = StackPadding::Sm, gap = StackGap::Sm) {
                    if s.side.get() == IMAGES_SIDE {
                        AssetsPanel(s = s)
                    } else {
                        Files(s = s)
                    }
                }
            }
            view(style = SideFoot()) {
                Tooltip(text = labels.follow_tooltip.clone(), side = ElementSide::Above, align = ElementAlign::Start) {
                    Switch(label = Some(labels.follow.clone()), value = s.follow, on_change = follow, size = ControlSize::Sm, test_id = Some("studio-follow"))
                }
            }
        }.a11y_label(s.labels.get().files)
    }
}

/// The filter, and the designs.
#[component]
fn Files(#[prop(required, static)] s: Studio) -> Element {
    let labels = s.labels.get();
    let empty_project = move || s.listed.get() && s.models.get().is_empty() && s.themes.get().is_empty();
    // The crates' rows aren't the project's designs: with none of those the
    // blank state shows, over the crates.
    let no_rows = runtime_core::memo(move || {
        let own = |section: &logic::Section| matches!(section.heading, Heading::Group(_));
        let narrowed = !s.filter.get().is_empty();
        !s.sections().iter().any(|section| narrowed || own(section))
    });
    let crates_alone = move || s.listed.get() && no_rows.get() && s.filter.get().is_empty() && !s.crates.get().is_empty();
    let phase = rx!(match (s.listed.get(), s.lost.get()) {
        (true, _) => ListPhase::Ready,
        (false, false) => ListPhase::Loading,
        (false, true) => ListPhase::Failed(s.labels.get().unreachable_body),
    });
    let blank = Blank::new(labels.no_designs_title.clone()).body(labels.no_designs_body.clone());
    let clear = Action::new(labels.clear_search.clone(), Rc::new(move || s.filter.set(String::new())));
    let retry: Rc<dyn Fn()> = Rc::new(move || s.reconnect());
    let no_match = {
        let labels = labels.clone();
        rx!((labels.no_match)(&s.filter.get()))
    };
    ui! {
        Stack(gap = StackGap::Sm) {
            if !empty_project() {
                Filter(s = s)
            }
            ListStates(
                phase = phase,
                is_empty = rx!(no_rows.get()),
                narrowed = rx!(!s.filter.get().is_empty()),
                blank = blank,
                no_match = no_match,
                no_match_action = Some(clear),
                failed_title = labels.unreachable_title.clone(),
                on_retry = Some(retry),
                retry_label = labels.try_again.clone(),
                rows = move || ui! { Groups(s = s) },
            )
            if crates_alone() {
                Groups(s = s)
            }
            if s.models.get().len() + s.themes.get().len() >= logic::MAX_LISTED {
                Typography(content = s.labels.get().first_500, kind = TypographyKind::Caption, muted = true)
            }
        }
    }
}

/// The filter field: `search`, or ✕ once it has text. One field for both, so
/// typing never rebuilds it and loses focus.
#[component]
fn Filter(#[prop(required, static)] s: Studio) -> Element {
    let labels = s.labels.get();
    let change: Rc<dyn Fn(String)> = Rc::new(move |text: String| s.filter.set(text));
    let key: Rc<dyn Fn(&KeyEvent) -> KeyOutcome> = Rc::new(move |e: &KeyEvent| {
        if s.file_key(&e.key) {
            KeyOutcome::PreventDefault
        } else {
            KeyOutcome::Default
        }
    });
    let end = Adornment::element(move || ui! { FilterEnd(s = s) });
    ui! {
        Field(value = s.filter, on_change = change, on_key_down = Some(key), placeholder = Some(labels.filter_placeholder.clone()),
            accessibility_label = Some(labels.filter_placeholder.clone()), trailing = end, size = FieldSize::Sm,
            test_id = Some("studio-filter"))
    }
}

/// The filter's trailing end, drawn like the kit's own adornments.
#[component]
fn FilterEnd(#[prop(required, static)] s: Studio) -> Element {
    let name = s.labels.get().clear_filter;
    ui! {
        view(style = Unshrunk()) {
            if s.filter.get().is_empty() {
                Glyph(data = SEARCH)
            } else {
                pressable(on_click = move || s.filter.set(String::new()), style = FieldStyles::adornment()) {
                    Glyph(data = X)
                }.a11y_label(name.clone())
            }
        }
    }
}

/// An adornment's glyph, muted and at the small field's size.
#[component]
fn Glyph(#[prop(required, static)] data: IconData) -> Element {
    ui! { Icon(data = data, size = ADORNMENT_PX, color = Some(idea_ui::tokens().color.text_muted().resolve())) }
}

/// One thing the list draws: a group's heading or a row.
#[derive(Clone, Debug, PartialEq)]
struct Item {
    key: String,
    heading: Option<Heading>,
    row: Option<ListRow>,
    phone: bool,
}

#[component]
fn Groups(#[prop(required, static)] s: Studio) -> Element {
    // A memo of everything a row is built from. Which row is open or under
    // the arrow keys is not in it, nor which crate is open: a row and a
    // heading read that themselves, so a press or an arrow restyles them in
    // place and keyboard focus stays there.
    let items = runtime_core::memo(move || {
        let phone = s.form() == Form::Phone;
        let mut out = Vec::new();
        for section in s.sections() {
            out.push(Item { key: format!("{:?}|{phone}", section.heading), heading: Some(section.heading), row: None, phone });
            for row in section.rows {
                out.push(Item { key: format!("{row:?}|{phone}"), heading: None, row: Some(row), phone });
            }
        }
        out
    });
    ui! {
        List {
            for item in items, key = item.key.clone() {
                ListEntry(s = s, item = item.clone())
            }
        }
    }
}

#[component]
fn ListEntry(#[prop(required, static)] s: Studio, #[prop(required, static)] item: Item) -> Element {
    let labels = s.labels.get();
    let Some(row) = item.row.clone() else {
        let heading = match item.heading {
            Some(Heading::Crate { name, package, version, count }) => {
                let tip = (labels.crate_tooltip)(&package, &version);
                return ui! { CrateHeading(s = s, name = name, tip = tip, count = count, phone = item.phone) };
            }
            Some(Heading::Group(Group::Apps)) => labels.apps.clone(),
            Some(Heading::Group(Group::Screens)) => labels.screens.clone(),
            Some(Heading::Group(Group::Components)) => labels.components.clone(),
            _ => labels.themes.clone(),
        };
        return ui! {
            view(style = GroupHeading()) {
                Typography(content = heading, kind = TypographyKind::Overline, muted = true)
            }
        };
    };
    let height = if item.phone { PHONE_ROW_HEIGHT } else { ROW_HEIGHT };
    let styles = ListItemSlotStyles::default().root(StyleRules {
        min_height: Some(Length::Px(height).into()),
        padding_top: Some(Length::Px(0.0).into()),
        padding_bottom: Some(Length::Px(0.0).into()),
        ..Default::default()
    });
    let target = row.path.clone();
    let press: Rc<dyn Fn()> = Rc::new(move || s.open_file(target.clone()));
    let mark = row.mark.clone();
    let phone = item.phone;
    let trailing = (mark.is_some() || phone).then(|| {
        ui! {
            view(style = Unshrunk()) {
                Stack(axis = StackAxis::Row, gap = StackGap::Xs, align = StackAlign::Center, justify = StackJustify::End) {
                    if let Some(mark) = mark { RowMark(s = s, mark = mark) }
                    if phone { Icon(data = CHEVRON_RIGHT, size = CHEVRON_PX) }
                }
            }
        }
    });
    let (path, name) = (row.path.clone(), row.name.clone());
    let open_path = path.clone();
    let open = move || s.current.get() == open_path;
    let cursor_path = path.clone();
    let is_open = open.clone();
    // The name is the row's leading element: the label's style can't follow
    // which row is open, and a rebuilt row would drop focus.
    let leading = ui! {
        view(style = NameSeat()) {
            Typography(content = name, kind = TypographyKind::BodySm, lines = Some(1),
                weight = rx!(is_open().then_some(FontWeight::SemiBold)))
        }
    };
    let active = rx!(open() || s.cursor.get() == cursor_path);
    ui! {
        Tooltip(text = row.tip.clone(), side = ElementSide::Below, align = ElementAlign::Start) {
            ListItem(
                label = "",
                leading = Some(leading),
                active = active,
                on_press = Some(press),
                trailing = trailing,
                styles = styles,
            )
        }
    }
}

/// A dependency crate's heading: its name and count, and a chevron for
/// whether its rows show.
#[component]
fn CrateHeading(
    #[prop(required, static)] s: Studio,
    #[prop(static)] name: String,
    #[prop(static)] tip: String,
    #[prop(static)] count: usize,
    #[prop(static)] phone: bool,
) -> Element {
    let heading = (s.labels.get().crate_heading)(&name, count);
    let (press, shown, expanded) = (name.clone(), name.clone(), name);
    let chevron = rx!(if s.crate_open(&shown) { CHEVRON_DOWN } else { CHEVRON_RIGHT });
    let touch = if phone { CrateRowTouch::On } else { CrateRowTouch::Off };
    ui! {
        Tooltip(text = tip, side = ElementSide::Below, align = ElementAlign::Start) {
            pressable(on_click = move || s.toggle_crate(&press), style = CrateRow().touch(touch), test_id = "studio-crate") {
                view(style = NameSeat()) {
                    Typography(content = heading.clone(), kind = TypographyKind::BodySm, muted = true, lines = Some(1))
                }
                view(style = Unshrunk()) {
                    Icon(data = chevron, size = CHEVRON_PX, color = Some(idea_ui::tokens().color.text_muted().resolve()))
                }
            }.a11y_label(heading.clone()).a11y_state(rx!(match s.crate_open(&expanded) {
                true => AccessibilityTraits::EXPANDED,
                false => AccessibilityTraits::COLLAPSED,
            }))
        }
    }
}

/// A row's mark, with what it means for assistive technology.
#[component]
fn RowMark(#[prop(required, static)] s: Studio, #[prop(required, static)] mark: Mark) -> Element {
    let labels = s.labels.get();
    let (tag, tip, tag_tone): (String, String, Option<ToneRef>) = match &mark {
        Mark::Unreadable(why) => (labels.cant_read.clone(), why.clone().unwrap_or_else(|| labels.cant_read.clone()), Some(tone::Danger.into())),
        Mark::Format(n) => ((labels.format_tag)(*n), labels.format_mark_tooltip.clone(), Some(tone::Neutral.into())),
        Mark::Errors(n) => (labels.error_mark.clone(), (labels.errors_tooltip)(*n), Some(tone::Danger.into())),
        Mark::Json => (labels.json_mark.clone(), labels.json_mark_tooltip.clone(), Some(tone::Warning.into())),
        Mark::Rust => (labels.rust_mark.clone(), labels.rust_mark_tooltip.clone(), Some(tone::Neutral.into())),
        Mark::Changed => (String::new(), labels.changed_mark.clone(), None),
    };
    ui! {
        Tooltip(text = tip.clone()) {
            if let Some(tag_tone) = tag_tone.clone() {
                Tag(label = tag.clone(), tone = tag_tone, test_id = Some("studio-mark"))
            } else {
                view(style = Dot(), test_id = "studio-changed") {}.a11y_label(tip.clone())
            }
        }
    }
}

stylesheet! {
    SideColumn<idea_ui::IdeaThemeRef> {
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
    SideScroll<idea_ui::IdeaThemeRef> {
        base(_t) {
            flex_grow: 1.0,
            flex_shrink: 1.0,
            flex_basis: Length::Px(0.0),
            min_height: Length::Px(0.0),
        }
    }
}

stylesheet! {
    SideFoot<idea_ui::IdeaThemeRef> {
        base(t) {
            flex_direction: FlexDirection::Row,
            flex_shrink: 0.0,
            align_items: runtime_core::AlignItems::Center,
            min_height: Length::Px(FOOT_HEIGHT),
            padding_left: t.spacing.sm(),
            padding_right: t.spacing.sm(),
            border_top_width: 1.0,
            border_top_color: t.color.border(),
        }
    }
}

stylesheet! {
    // The name gives way to the mark, and is cut with an ellipsis.
    NameSeat<idea_ui::IdeaThemeRef> {
        base(_t) {
            flex_direction: FlexDirection::Column,
            flex_shrink: 1.0,
            min_width: Length::Px(0.0),
        }
    }
}

stylesheet! {
    // A mark or glyph keeps its width: "Can't read" stays on one line.
    Unshrunk<idea_ui::IdeaThemeRef> {
        base(_t) {
            flex_direction: FlexDirection::Row,
            align_items: runtime_core::AlignItems::Center,
            flex_shrink: 0.0,
        }
    }
}

stylesheet! {
    // A group's heading stands on its rows' text column, off the card's edge.
    GroupHeading<idea_ui::IdeaThemeRef> {
        base(t) {
            flex_direction: FlexDirection::Column,
            padding_left: t.spacing.md(),
            padding_right: t.spacing.md(),
            padding_top: t.spacing.xs(),
        }
    }
}

stylesheet! {
    // A crate's heading: a row to press, on the same column as the others.
    CrateRow<idea_ui::IdeaThemeRef> {
        base(t) {
            flex_direction: FlexDirection::Row,
            align_items: runtime_core::AlignItems::Center,
            justify_content: runtime_core::JustifyContent::SpaceBetween,
            gap: t.spacing.xs(),
            padding_left: t.spacing.md(),
            padding_right: t.spacing.md(),
        }
        variant touch {
            #[default]
            off(_t) { min_height: Length::Px(ROW_HEIGHT) }
            on(_t) { min_height: Length::Px(PHONE_ROW_HEIGHT) }
        }
        state hovered(t) { background: t.color.surface_alt() }
    }
}

stylesheet! {
    Dot<idea_ui::IdeaThemeRef> {
        base(t) {
            width: Length::Px(DOT),
            height: Length::Px(DOT),
            border_radius: t.radius.md(),
            background: t.intent.primary.solid_bg(),
        }
    }
}

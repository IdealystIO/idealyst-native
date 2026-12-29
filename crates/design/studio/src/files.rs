//! The file side (spec 3868 UI-2): **Files | Images**, the filter, the
//! designs in their groups, and **Follow edits** at the foot.

use std::rc::Rc;

use icons_lucide::{CHEVRON_RIGHT, SEARCH, X};
use idea_ui::{
    tone, ToneRef, Adornment, ControlSize, ElementAlign, ElementSide, Field, FieldSize, FieldStyles, Icon, List, ListItem,
    ListItemSlotStyles, SegmentOption, SegmentedControl, Stack, StackAlign, StackAxis, StackGap, StackJustify, StackPadding,
    Switch, Tag, Tooltip, Typography, TypographyKind,
};
use idea_ui_layout::{Action, Blank, ListPhase, ListStates};
use runtime_shared::primitives::key::{KeyEvent, KeyOutcome};
use runtime_core::{component, rx, stylesheet, ui, Element, FlexDirection, FontWeight, IconData, Length, StyleRules};

use crate::assets::AssetsPanel;
use crate::footer::FOOT_HEIGHT;
use crate::logic::{self, Group, Mark, Row};
use crate::shell::{Form, Studio};

pub(crate) const FILES_SIDE: &str = "files";
pub(crate) const IMAGES_SIDE: &str = "images";

/// A row's height with a mouse, and on a phone's touch.
const ROW_HEIGHT: f32 = 28.0;
const PHONE_ROW_HEIGHT: f32 = 44.0;
/// An adornment's glyph on a small field, as the kit draws it.
const ADORNMENT_PX: f32 = 14.0;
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
    let rows = runtime_core::memo(move || logic::grouped(&s.models.get(), &s.themes.get(), &s.filter.get()));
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
                is_empty = rx!(rows.get().is_empty()),
                narrowed = rx!(!s.filter.get().is_empty()),
                blank = blank,
                no_match = no_match,
                no_match_action = Some(clear),
                failed_title = labels.unreachable_title.clone(),
                on_retry = Some(retry),
                retry_label = labels.try_again.clone(),
                rows = move || ui! { Groups(s = s) },
            )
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
    heading: Option<Group>,
    row: Option<Row>,
    mark: Option<Mark>,
    phone: bool,
}

#[component]
fn Groups(#[prop(required, static)] s: Studio) -> Element {
    // A memo of everything a row is built from. Which row is open or under
    // the arrow keys is not in it: a row reads that itself, so a press or an
    // arrow restyles it in place and keyboard focus stays on it.
    let items = runtime_core::memo(move || {
        let (models, themes, seen) = (s.models.get(), s.themes.get(), s.seen.get());
        let phone = s.form() == Form::Phone;
        let mut out = Vec::new();
        for (group, rows) in logic::grouped(&models, &themes, &s.filter.get()) {
            out.push(Item { key: format!("{group:?}"), heading: Some(group), row: None, mark: None, phone });
            for row in rows {
                let mark = models.iter().chain(&themes).find(|e| e.path == row.path).and_then(|e| logic::mark(e, &models, &seen));
                let key = format!("{}|{}|{mark:?}|{phone}", row.path, row.name);
                out.push(Item { key, heading: None, row: Some(row), mark, phone });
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
            Some(Group::Apps) => labels.apps.clone(),
            Some(Group::Screens) => labels.screens.clone(),
            Some(Group::Components) => labels.components.clone(),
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
    let mark = item.mark.clone();
    let phone = item.phone;
    let trailing = (mark.is_some() || phone).then(|| {
        ui! {
            view(style = Unshrunk()) {
                Stack(axis = StackAxis::Row, gap = StackGap::Xs, align = StackAlign::Center, justify = StackJustify::End) {
                    if let Some(mark) = mark { RowMark(s = s, mark = mark) }
                    if phone { Icon(data = CHEVRON_RIGHT, size = 16.0) }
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
        Tooltip(text = path, side = ElementSide::Below, align = ElementAlign::Start) {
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

/// A row's mark, with what it means for assistive technology.
#[component]
fn RowMark(#[prop(required, static)] s: Studio, #[prop(required, static)] mark: Mark) -> Element {
    let labels = s.labels.get();
    let (tag, tip, tag_tone): (String, String, Option<ToneRef>) = match &mark {
        Mark::Unreadable(why) => (labels.cant_read.clone(), why.clone().unwrap_or_else(|| labels.cant_read.clone()), Some(tone::Danger.into())),
        Mark::Format(n) => ((labels.format_tag)(*n), labels.format_mark_tooltip.clone(), Some(tone::Neutral.into())),
        Mark::Errors(n) => (labels.error_mark.clone(), (labels.errors_tooltip)(*n), Some(tone::Danger.into())),
        Mark::Json => (labels.json_mark.clone(), labels.json_mark_tooltip.clone(), Some(tone::Warning.into())),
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
    Dot<idea_ui::IdeaThemeRef> {
        base(t) {
            width: Length::Px(DOT),
            height: Length::Px(DOT),
            border_radius: t.radius.md(),
            background: t.intent.primary.solid_bg(),
        }
    }
}

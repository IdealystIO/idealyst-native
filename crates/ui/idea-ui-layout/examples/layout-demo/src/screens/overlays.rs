//! The overlays: each is anchored or centred with a pointer and a
//! bottom sheet on a phone. Open each one at 390 and at 1440.

use std::collections::BTreeSet;
use std::rc::Rc;

use icons_lucide::{COPY, PENCIL, TRASH};
use idea_ui::{size, variant, AnchorTarget, Button, Field, Stack, StackAlign, StackAxis, StackGap, Typography};
use idea_ui_layout::{
    dialog_block, Action, ActionMenu, ActionMenuSurface, AdaptivePopover, Dialog, DialogFooter, DialogHeight, DialogPhone,
    DrillCx, DrillSheet, FieldGrid, Page, PageHeader, Section, Sheet, SheetActionRow, SheetCheckRow, SheetHeading,
    SheetPickRow, SheetPushRow, SplitMode, SplitView,
};
use runtime_core::{component, rx, signal, stylesheet, ui, Element, Length, PressableHandle, Ref, Signal};

use super::noop;
use crate::Shell;

const GROUPINGS: [&str; 3] = ["Heading", "Shift", "Crew"];

/// More places than a sheet has room for: the drill sheet's long pane.
fn place(n: usize) -> String {
    format!("Level {}, heading {}", n / 6 + 1, n % 6 + 1)
}
const PLACES: usize = 30;

/// A session's verbs in groups: one unavailable now, one in flight, and
/// the two that end things in a section of their own.
fn session_actions() -> Vec<Action> {
    vec![
        Action::new("Rename", noop()).icon(PENCIL),
        Action::new("Copy transcript", noop()).icon(COPY).busy(true),
        Action::section("Session", vec![
            Action::new("Stop its turn", noop()).disabled(true),
            Action::new("End session", noop()).icon(TRASH),
        ]),
    ]
}

const SETTINGS: [&str; 3] = ["General", "Appearance", "Notifications"];

fn row_actions() -> Vec<Action> {
    vec![
        Action::new("Rename", noop()).icon(PENCIL),
        Action::new("Duplicate", noop()).icon(COPY),
        Action::new("Delete", noop()).icon(TRASH),
    ]
}

#[component]
pub(crate) fn OverlaysScreen(#[prop(static)] shell: Shell) -> Element {
    // A menu opened from the screen's own trigger.
    let menu_open = signal(false);
    let menu_button: Ref<PressableHandle> = Ref::new();
    let open_menu: Rc<dyn Fn()> = Rc::new(move || menu_open.set(true));

    // A popover of free-form content.
    let filter_open = signal(false);
    let filter_button: Ref<PressableHandle> = Ref::new();
    let open_filter: Rc<dyn Fn()> = Rc::new(move || filter_open.set(true));
    let day = signal(true);
    let night = signal(false);
    let toggle_day: Rc<dyn Fn()> = Rc::new(move || day.set(!day.get()));
    let toggle_night: Rc<dyn Fn()> = Rc::new(move || night.set(!night.get()));

    // A sheet with levels.
    let drill_open = signal(false);
    let level: Signal<Option<usize>> = signal(None);
    let grouping = signal(0_usize);
    let archived = signal(false);
    let places: Signal<BTreeSet<usize>> = signal(BTreeSet::new());
    let open_drill: Rc<dyn Fn()> = Rc::new(move || {
        level.set(None);
        drill_open.set(true);
    });
    let close_drill: Rc<dyn Fn()> = Rc::new(move || drill_open.set(false));
    let drill_root: Rc<dyn Fn(DrillCx) -> Element> = Rc::new(move |cx| {
        let push = cx.push.clone();
        let to_grouping: Rc<dyn Fn()> = { let push = push.clone(); Rc::new(move || push(0)) };
        let to_places: Rc<dyn Fn()> = Rc::new(move || push(1));
        let toggle: Rc<dyn Fn()> = Rc::new(move || archived.set(!archived.get()));
        ui! {
            Stack(gap = StackGap::Xs) {
                SheetPushRow(
                    label = "Group by".to_string(),
                    summary = rx!(GROUPINGS[grouping.get()].to_string()),
                    on_press = to_grouping,
                )
                SheetPushRow(
                    label = "Places".to_string(),
                    summary = rx!(match places.get().len() {
                        0 => "Any".to_string(),
                        n => format!("{n} selected"),
                    }),
                    on_press = to_places,
                )
                SheetCheckRow(label = "Include archived".to_string(), checked = rx!(archived.get()), on_press = toggle)
            }
        }
    });
    let drill_title: Rc<dyn Fn(usize) -> String> = Rc::new(|i| ["Group by", "Places"][i].to_string());
    let clear_places: Rc<dyn Fn()> = Rc::new(move || places.set(BTreeSet::new()));
    let reset_drill: Rc<dyn Fn()> = {
        let clear_places = clear_places.clone();
        Rc::new(move || {
            grouping.set(0);
            archived.set(false);
            clear_places();
        })
    };
    // Only the pane of places has something to clear.
    let drill_action: Rc<dyn Fn(usize, DrillCx) -> Option<Element>> = Rc::new(move |i, _| {
        (i == 1).then(|| {
            ui! { Button(label = "Clear", variant = variant::Ghost, size = size::Sm, on_click = clear_places.clone()) }
        })
    });
    let drill_pane: Rc<dyn Fn(usize, DrillCx) -> Element> = Rc::new(move |i, cx| {
        let back = cx.back.clone();
        if i == 1 {
            return ui! {
                Stack(gap = StackGap::Xs) {
                    for n in 0..PLACES, key = n {
                        SheetCheckRow(
                            label = place(n),
                            checked = rx!(places.get().contains(&n)),
                            on_press = Rc::new(move || {
                                let mut now = places.get();
                                if !now.remove(&n) {
                                    now.insert(n);
                                }
                                places.set(now);
                            }) as Rc<dyn Fn()>,
                        )
                    }
                }
            };
        }
        ui! {
            Stack(gap = StackGap::Xs) {
                for choice in GROUPINGS.iter().enumerate(), key = choice.0 {
                    SheetPickRow(
                        label = choice.1.to_string(),
                        selected = { let i = choice.0; rx!(grouping.get() == i) },
                        on_press = {
                            let i = choice.0;
                            let back = back.clone();
                            let pick: Rc<dyn Fn()> = Rc::new(move || {
                                grouping.set(i);
                                back();
                            });
                            pick
                        },
                    )
                }
            }
        }
    });

    // A form dialog.
    let dialog_open = signal(false);
    let name = signal("Bolts used".to_string());
    let unit = signal("each".to_string());
    let open_dialog: Rc<dyn Fn()> = Rc::new(move || dialog_open.set(true));
    let close_dialog: Rc<dyn Fn()> = Rc::new(move || dialog_open.set(false));
    let cancel = close_dialog.clone();
    let save = close_dialog.clone();

    // A long form: the whole screen on a phone, the card from `Sm`.
    let report_open = signal(false);
    let crew = signal("Crew 4".to_string());
    let shift = signal("Night".to_string());
    let reason = signal(String::new());
    let notes = signal(String::new());
    let open_report: Rc<dyn Fn()> = Rc::new(move || report_open.set(true));
    let close_report: Rc<dyn Fn()> = Rc::new(move || report_open.set(false));
    let report_cancel = close_report.clone();
    let report_save = close_report.clone();

    // A dialog of panes: categories beside the open one.
    let settings_open = signal(false);
    let category = signal(0_usize);
    let open_settings: Rc<dyn Fn()> = Rc::new(move || settings_open.set(true));
    let close_settings: Rc<dyn Fn()> = Rc::new(move || settings_open.set(false));

    // A plain sheet, at every width.
    let sheet_open = signal(false);
    let open_sheet: Rc<dyn Fn()> = Rc::new(move || sheet_open.set(true));
    let close_sheet: Rc<dyn Fn()> = Rc::new(move || sheet_open.set(false));
    let sheet_done = close_sheet.clone();
    // One of a set: the sort the sheet's pick rows choose between.
    let newest_first = signal(true);
    let pick_newest: Rc<dyn Fn()> = Rc::new(move || newest_first.set(true));
    let pick_oldest: Rc<dyn Fn()> = Rc::new(move || newest_first.set(false));

    ui! {
        Page(
            header = ui! { PageHeader(title = "Overlays".to_string(), leading = Some(shell.leading()), status = move || shell.style_picker()) },
            body = ui! {
                Stack(gap = StackGap::Lg) {
                    Section(title = "ActionMenu".to_string(), subtitle = Some("A ⋮ and its verbs: an anchored menu, or an action sheet on a phone".to_string())) {
                        Stack(axis = StackAxis::Row, gap = StackGap::Sm, align = StackAlign::Center) {
                            Typography(content = "Heading 12".to_string())
                            ActionMenu(actions = row_actions(), heading = Some("Heading 12".to_string()))
                        }
                    }
                    Section(title = "Grouped ActionMenu".to_string(), subtitle = Some("A busy verb, an unavailable one, and a section".to_string())) {
                        Stack(axis = StackAxis::Row, gap = StackGap::Sm, align = StackAlign::Center) {
                            Typography(content = "Session 3".to_string())
                            ActionMenu(actions = session_actions(), test_id = Some("session-menu"))
                        }
                    }
                    Section(title = "ActionMenuSurface".to_string(), subtitle = Some("The same surface behind a trigger of the screen's own".to_string())) {
                        Stack(axis = StackAxis::Row) {
                            Button(label = "Row actions", variant = variant::Outlined, on_click = open_menu.clone(), bind_to = Some(menu_button))
                        }
                    }
                    Section(title = "AdaptivePopover".to_string(), subtitle = Some("Free-form content: a popover, or a titled sheet on a phone".to_string())) {
                        Stack(axis = StackAxis::Row) {
                            Button(label = "Filter shifts", variant = variant::Outlined, on_click = open_filter.clone(), bind_to = Some(filter_button))
                        }
                    }
                    Section(title = "DrillSheet".to_string(), subtitle = Some("A sheet whose rows push panes, one height at every level: the phone form of a menu with submenus".to_string())) {
                        Stack(axis = StackAxis::Row) {
                            Button(label = "View options", variant = variant::Outlined, on_click = open_drill.clone())
                        }
                    }
                    Section(title = "Dialog".to_string(), subtitle = Some("A form: a top-anchored card, or a sheet on a phone".to_string())) {
                        Stack(axis = StackAxis::Row) {
                            Button(label = "Edit field", variant = variant::Outlined, on_click = open_dialog.clone())
                        }
                    }
                    Section(title = "Full-screen Dialog".to_string(), subtitle = Some("A long form: the whole screen on a phone, the card from Sm".to_string())) {
                        Stack(axis = StackAxis::Row) {
                            Button(label = "Crew report", variant = variant::Outlined, on_click = open_report.clone())
                        }
                    }
                    Section(title = "Filling Dialog".to_string(), subtitle = Some("Panes in a dialog: the card as tall as the window allows, the whole screen on a phone".to_string())) {
                        Stack(axis = StackAxis::Row) {
                            Button(label = "Settings", variant = variant::Outlined, on_click = open_settings.clone())
                        }
                    }
                    Section(title = "Sheet".to_string(), subtitle = Some("The bottom sheet itself, at every width".to_string())) {
                        Stack(axis = StackAxis::Row) {
                            Button(label = "Open a sheet", variant = variant::Outlined, on_click = open_sheet.clone())
                        }
                    }
                }
            },
        ) {
            ActionMenuSurface(open = menu_open, target = Some(AnchorTarget::from(menu_button)), actions = row_actions())
            AdaptivePopover(
                open = filter_open,
                target = Some(AnchorTarget::from(filter_button)),
                title = Some("Filter shifts".to_string()),
                content = move || ui! {
                    Stack(gap = StackGap::Xs) {
                        SheetCheckRow(label = "Day".to_string(), checked = rx!(day.get()), on_press = toggle_day.clone())
                        SheetCheckRow(label = "Night".to_string(), checked = rx!(night.get()), on_press = toggle_night.clone())
                    }
                },
            )
            DrillSheet(
                open = rx!(drill_open.get()),
                on_dismiss = close_drill.clone(),
                level = level,
                title = "View options".to_string(),
                action = move || ui! {
                    Button(label = "Clear all", variant = variant::Ghost, size = size::Sm, on_click = reset_drill.clone())
                },
                root = drill_root.clone(),
                pane_title = drill_title.clone(),
                pane_action = drill_action.clone(),
                pane = drill_pane.clone(),
                footer = { let done = close_drill.clone(); move || ui! { Button(label = "Done", block = true, on_click = done.clone()) } },
            )
            Dialog(
                open = dialog_open,
                title = "Edit field".to_string(),
                on_close = close_dialog.clone(),
                body = move || ui! {
                    FieldGrid(columns = 2_usize) {
                        Field(label = Some("Label".to_string()), value = name)
                        Field(label = Some("Unit".to_string()), value = unit)
                    }
                },
                footer = move || ui! {
                    DialogFooter {
                        Button(label = "Cancel", variant = variant::Ghost, block = dialog_block(), on_click = cancel.clone())
                        Button(label = "Save", block = dialog_block(), on_click = save.clone())
                    }
                },
            )
            Dialog(
                open = report_open,
                title = "Crew report".to_string(),
                phone = DialogPhone::FullScreen,
                on_close = close_report.clone(),
                body = move || ui! {
                    FieldGrid(columns = 2_usize) {
                        Field(label = Some("Crew".to_string()), value = crew)
                        Field(label = Some("Shift".to_string()), value = shift)
                        Field(label = Some("Reason".to_string()), value = reason)
                        Field(label = Some("Notes".to_string()), value = notes)
                    }
                },
                footer = move || ui! {
                    DialogFooter {
                        Button(label = "Cancel", variant = variant::Ghost, block = dialog_block(), on_click = report_cancel.clone())
                        Button(label = "Submit", block = dialog_block(), on_click = report_save.clone())
                    }
                },
            )
            Dialog(
                open = settings_open,
                title = "Settings".to_string(),
                height = DialogHeight::Fill,
                max_height = Some(640.0),
                width = 760.0,
                on_close = close_settings.clone(),
                body = move || ui! {
                    SplitView(
                        mode = SplitMode::Nav,
                        first = ui! {
                            Stack(gap = StackGap::Xs) {
                                for name in SETTINGS.iter().enumerate(), key = name.0 {
                                    SheetActionRow(
                                        label = name.1.to_string(),
                                        on_press = { let i = name.0; let pick: Rc<dyn Fn()> = Rc::new(move || category.set(i)); pick },
                                    )
                                }
                            }
                        },
                        // The open destination scrolls itself, as on a
                        // `Blank` page.
                        second = ui! {
                            scroll_view(style = PaneScroll()) {
                                Stack(gap = StackGap::Md) {
                                    Typography(content = rx!(SETTINGS[category.get()].to_string()))
                                    for n in 0..30_usize, key = n {
                                        Typography(content = format!("Setting {}", n + 1))
                                    }
                                }
                            }
                        },
                        open = rx!(true),
                    )
                },
            )
            Sheet(
                open = rx!(sheet_open.get()),
                on_dismiss = close_sheet.clone(),
                content = move || ui! {
                    Stack(gap = StackGap::Xs) {
                        SheetHeading(text = "Heading 12".to_string())
                        SheetActionRow(label = "Open".to_string(), on_press = sheet_done.clone())
                        SheetActionRow(label = "Share".to_string(), on_press = sheet_done.clone())
                        SheetHeading(text = "Sort".to_string())
                        SheetPickRow(label = "Newest first".to_string(), selected = rx!(newest_first.get()), on_press = pick_newest.clone())
                        SheetPickRow(label = "Oldest first".to_string(), selected = rx!(!newest_first.get()), on_press = pick_oldest.clone())
                    }
                },
            )
        }
    }
}

stylesheet! {
    // A pane's scroller: the pane's height, scrolling what is taller.
    PaneScroll<idea_ui::IdeaThemeRef> {
        base(_t) {
            flex_grow: 1.0,
            flex_shrink: 1.0,
            min_height: Length::Px(0.0),
        }
    }
}

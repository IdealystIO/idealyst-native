//! A `Flow` in a dialog: a walk over the screen, its title, step line
//! and verbs its own, and a step-less `Flow` for the receipt at the end.

use std::rc::Rc;

use idea_ui::{Alert, Button, Field, Stack, StackGap, Typography};
use idea_ui_layout::{
    Action, ActionBar, Dialog, DialogFrame, DialogPhone, Flow, FlowHost, FlowStep, Page, PageHeader, PageVariant,
    PhoneActions,
};
use runtime_core::{component, rx, signal, ui, Element};

use crate::Shell;

/// The walk's last step; one past it is the receipt.
const CONFIRM: usize = 2;
/// How many areas the Site step lists: enough to scroll on a phone.
const AREAS: usize = 14;

#[component]
pub(crate) fn CheckinScreen(#[prop(static)] shell: Shell) -> Element {
    let open = signal(false);
    let page = signal(0_usize);
    let start: Rc<dyn Fn()> = Rc::new(move || {
        page.set(0);
        open.set(true);
    });
    let close: Rc<dyn Fn()> = Rc::new(move || open.set(false));
    let walk_close = close.clone();
    ui! {
        Page(
            variant = PageVariant::Content,
            header = ui! {
                PageHeader(title = "Check in".to_string(), leading = Some(shell.leading()), status = move || shell.style_picker())
            },
            body = ui! {
                Stack(gap = StackGap::Md) {
                    Typography(
                        content = "A walk that opens over the screen: the same Flow as a wizard, hosted in a bare dialog.".to_string(),
                        muted = true,
                    )
                    Button(label = "Check in", on_click = start.clone())
                }
            },
        )
        Dialog(
            open = open,
            frame = DialogFrame::Bare,
            phone = DialogPhone::FullScreen,
            on_close = close.clone(),
            body = move || {
                let close = walk_close.clone();
                ui! {
                    match page.get() > CONFIRM {
                        true => { Receipt(on_done = close.clone()) }
                        false => { Walk(page = page, on_close = close.clone()) }
                    }
                }
            },
        )
    }
}

/// The steps of the walk, one `Flow` whose step and verbs follow `page`.
#[component]
fn Walk(#[prop(required)] page: runtime_core::Signal<usize>, #[prop(required)] on_close: Rc<dyn Fn()>) -> Element {
    let name = signal(String::new());
    let note = signal(String::new());
    let next: Rc<dyn Fn()> = Rc::new(move || page.set(page.get() + 1));
    let back: Rc<dyn Fn()> = Rc::new(move || page.set(page.get().saturating_sub(1)));
    let jump: Rc<dyn Fn(usize)> = Rc::new(move |i| page.set(i));
    let steps = move || {
        let at = page.get();
        vec![
            FlowStep::new("Who").subtitle("The worker checking in").status((at > 0).then(|| name.get())),
            FlowStep::new("Site").subtitle("Where they are working today").status((at > 1).then(|| "Area 3".to_string())),
            FlowStep::new("Note").subtitle("Anything the supervisor should know").optional(),
        ]
    };
    ui! {
        Flow(
            host = FlowHost::Dialog { title: "Check in".to_string(), on_close: on_close.clone() },
            steps = rx!(steps()),
            current = rx!(page.get()),
            on_step = Some(jump.clone()),
            body = ui! {
                match page.get() {
                    0 => { Field(label = Some("Name".to_string()), value = name) }
                    1 => {
                        Stack(gap = StackGap::Sm) {
                            for area in 1..=AREAS, key = area {
                                Typography(content = format!("Area {area} · North Ramp"))
                            }
                        }
                    }
                    _ => { Field(label = Some("Note".to_string()), value = note) }
                }
            },
            // The last step's verb is the walk's own.
            actions = ui! {
                match page.get() == CONFIRM {
                    true => {
                        ActionBar(
                            primary = Some(Action::new("Check in", next.clone())),
                            secondary = vec![Action::new("Back", back.clone())],
                            pinned = true,
                            phone = PhoneActions::Row,
                        )
                    }
                    false => {
                        ActionBar(
                            primary = Some(Action::new("Next", next.clone())),
                            secondary = vec![Action::new("Back", back.clone())],
                            pinned = true,
                            phone = PhoneActions::Row,
                        )
                    }
                }
            },
        )
    }
}

/// The end of the walk: a `Flow` with no steps, so no step line.
#[component]
fn Receipt(#[prop(required)] on_done: Rc<dyn Fn()>) -> Element {
    ui! {
        Flow(
            host = FlowHost::Dialog { title: "Checked in".to_string(), on_close: on_done.clone() },
            notice = Some(ui! { Alert(title = "Checked in at 7:02".to_string()) }),
            body = ui! { Typography(content = "The supervisor sees them on today's board.".to_string(), muted = true) },
            actions = ui! { ActionBar(primary = Some(Action::new("Done", on_done.clone())), pinned = true) },
        )
    }
}

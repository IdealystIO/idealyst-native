//! One page per platform under `/platforms/`, picked from the top bar's
//! Platforms menu. Each page covers only what is true of that platform.
//!
//! Facts come from the CLI (`crates/tools/cli/src/cmd`), the build
//! crates (`crates/tools/build/*`), the backends and the guides in `docs/`.

pub mod android;
pub mod gpu;
pub mod ios;
pub mod linux;
pub mod macos;
pub mod server;
pub mod terminal;
pub mod web;
pub mod windows;

// Shown on the Server page; compiled here only to prove it builds.
#[cfg(test)]
mod server_sample;

use idealyst::{component, derived, ui, Element, Signal};

use crate::styles::{
    Body, CodeLine, Command, CommandRow, Eyebrow, GapMark, GapRow, Inner, Narrow, Pill,
    PillActive, PipeArrow, PipeStep, PipeStepLast, PipeTool, PipeWhat, Pipeline as PipelineStyle,
    Section, SectionTone, TopicBody, TopicHead, TopicList, TopicRow, ViewName, ViewNative,
    ViewRow, ViewRowFirst, ViewTable, H1, H2,
};

/// The top of a platform page: its name, what it is, and the command
/// that builds it.
#[component]
pub(crate) fn PlatformHeader(
    #[prop(static)] name: &'static str,
    #[prop(static)] lead: &'static str,
    #[prop(static)] cmd: &'static str,
) -> Element {
    ui! {
        view(style = Section()) {
            view(style = Inner()) {
                text(style = Eyebrow()) { "Platform" }
                text(style = H1()) { name }
                text(style = Body()) { lead }
                view(style = Command()) {
                    text(style = CodeLine()) { cmd }
                }
            }
        }
    }
}

/// A titled list of topics: the topic on the left, what to know on the
/// right.
#[component]
pub(crate) fn Topics(
    #[prop(static)] title: &'static str,
    #[prop(static)] intro: &'static str,
    #[prop(static)] items: &'static [(&'static str, &'static str)],
    #[prop(static)] panel: bool,
) -> Element {
    let tone = if panel { SectionTone::Panel } else { SectionTone::Paper };
    ui! {
        view(style = Section().tone(tone)) {
            view(style = Inner()) {
                text(style = H2()) { title }
                if !intro.is_empty() {
                    text(style = Body()) { intro }
                }
                view(style = TopicList()) {
                    for (head, body) in items.iter() {
                        view(style = TopicRow()) {
                            text(style = TopicHead()) { *head }
                            text(style = TopicBody()) { *body }
                        }
                    }
                }
            }
        }
    }
}

/// How the app is built, as the tools it passes through, in order. The
/// last step is what comes out.
#[component]
pub(crate) fn PipelineSteps(
    #[prop(static)] title: &'static str,
    #[prop(static)] intro: &'static str,
    #[prop(static)] steps: &'static [(&'static str, &'static str)],
) -> Element {
    let last = steps.len() - 1;
    ui! {
        view(style = Section()) {
            view(style = Inner()) {
                text(style = H2()) { title }
                text(style = Body()) { intro }
                view(style = PipelineStyle()) {
                    for (i, (tool, what)) in steps.iter().enumerate() {
                        if i > 0 {
                            text(style = PipeArrow()) { "→" }
                        }
                        view(style = PipeStep().last(if i == last { PipeStepLast::Yes } else { PipeStepLast::No })) {
                            text(style = PipeTool()) { *tool }
                            text(style = PipeWhat()) { *what }
                        }
                    }
                }
            }
        }
    }
}

/// Commands and what each one does.
#[component]
pub(crate) fn Commands(
    #[prop(static)] title: &'static str,
    #[prop(static)] items: &'static [(&'static str, &'static str)],
    #[prop(static)] panel: bool,
) -> Element {
    let tone = if panel { SectionTone::Panel } else { SectionTone::Paper };
    ui! {
        view(style = Section().tone(tone)) {
            view(style = Inner()) {
                text(style = H2()) { title }
                view(style = TopicList()) {
                    for (cmd, what) in items.iter() {
                        view(style = CommandRow()) {
                            view(style = Command()) {
                                text(style = CodeLine()) { *cmd }
                            }
                            text(style = Body()) { *what }
                        }
                    }
                }
            }
        }
    }
}

/// What each primitive becomes on this platform.
#[component]
pub(crate) fn ViewMap(
    #[prop(static)] title: &'static str,
    #[prop(static)] intro: &'static str,
    #[prop(static)] rows: &'static [(&'static str, &'static str)],
    #[prop(static)] panel: bool,
) -> Element {
    let tone = if panel { SectionTone::Panel } else { SectionTone::Paper };
    ui! {
        view(style = Section().tone(tone)) {
            view(style = Inner()) {
                text(style = H2()) { title }
                text(style = Body()) { intro }
                view(style = ViewTable()) {
                    for (i, (prim, native)) in rows.iter().enumerate() {
                        view(style = ViewRow().first(if i == 0 { ViewRowFirst::Yes } else { ViewRowFirst::No })) {
                            text(style = ViewName()) { *prim }
                            text(style = ViewNative()) { *native }
                        }
                    }
                }
            }
        }
    }
}

/// What the platform doesn't have yet, said plainly.
#[component]
pub(crate) fn NotYet(
    #[prop(static)] title: &'static str,
    #[prop(static)] items: &'static [&'static str],
    #[prop(static)] panel: bool,
) -> Element {
    let tone = if panel { SectionTone::Panel } else { SectionTone::Paper };
    ui! {
        view(style = Section().tone(tone)) {
            view(style = Narrow()) {
                text(style = H2()) { title }
                for item in items.iter() {
                    view(style = GapRow()) {
                        text(style = GapMark()) { "–" }
                        text(style = TopicBody()) { *item }
                    }
                }
            }
        }
    }
}

/// One choice in a pill picker: highlighted while `picked == index`.
#[component]
pub(crate) fn Choice(
    #[prop(static)] index: usize,
    #[prop(static)] label: &'static str,
    #[prop(required)] picked: Signal<usize>,
) -> Element {
    let style = Pill().active(derived(move || {
        if picked.get() == index {
            PillActive::On
        } else {
            PillActive::Off
        }
    }));
    ui! {
        button(label = label, on_click = move || picked.set(index), style = style)
    }
}

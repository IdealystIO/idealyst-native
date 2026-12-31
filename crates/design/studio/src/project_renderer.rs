//! The project's own renderer in the page (spec 3868 §8.7): which renderer
//! the frames load, what is boxed in them, and asking the server for a build.
//!
//! The server says how the project renderer is (`/live/project`'s `renderer`
//! event, S-11) and which renderer each revision draws with. The frames load
//! the project's when a revision asks for it, one was built and it draws
//! here; else the stock one, which boxes what it lacks.
//!
//! [`ProjectNotice`] is a placeholder: plain lines and one plain button. The
//! designed states are UI-15's, which WP-X14 builds in its place.

use std::collections::BTreeMap;
use std::rc::Rc;

use idea_ui::{Button, ButtonSize, ButtonVariant, Typography, TypographyKind};
use runtime_core::{component, signal, stylesheet, ui, Element, FlexDirection, Signal};

use crate::bridge;
use crate::labels::DesignLabels;
use crate::logic::{self, Problem};
use crate::shell::Studio;

/// The `renderer` event's data, apart from the catalogs.
#[derive(Clone, Debug, Default, PartialEq, serde::Deserialize)]
#[serde(default)]
pub(crate) struct Status {
    pub(crate) state: String,
    /// The newest finished build, whatever the state.
    pub(crate) id: Option<String>,
    pub(crate) first: bool,
    pub(crate) error: Option<String>,
    pub(crate) problems: Vec<Problem>,
    pub(crate) old_inside: Vec<OldInside>,
}

/// A hand-written component with an older copy of a declarative one in it.
#[derive(Clone, Debug, Default, PartialEq, serde::Deserialize)]
pub(crate) struct OldInside {
    pub(crate) component: String,
    pub(crate) holds: String,
}

/// The state above, as the page keeps it.
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct ProjectRenderer {
    status: Signal<Status>,
    /// The revision drawn asks for the project renderer.
    wanted: Signal<bool>,
    /// The build that can't draw here, and why: the stock renderer draws in
    /// its place until there is another.
    refused: Signal<Option<(String, String)>>,
    /// The native nodes drawn as the box because they stopped with an error,
    /// by path. The frames read them from the bridge, with their request.
    boxed: Signal<BTreeMap<String, String>>,
}

/// What the notice's button does.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Press {
    Build,
    Unbox,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Notice {
    pub(crate) lines: Vec<String>,
    pub(crate) button: Option<(String, Press)>,
}

impl ProjectRenderer {
    pub(crate) fn new() -> Self {
        bridge::set_boxed(BTreeMap::new());
        ProjectRenderer { status: signal(Status::default()), wanted: signal(false), refused: signal(None), boxed: signal(BTreeMap::new()) }
    }

    /// The server's `renderer` event.
    pub(crate) fn on_event(self, data: &str) {
        if let Ok(status) = serde_json::from_str(data) {
            self.status.set(status);
        }
    }

    /// A revision that draws with `renderer` arrived.
    pub(crate) fn on_revision(self, renderer: &str) {
        self.wanted.set(renderer == "project");
    }

    /// The build the frames load, or `None` for the stock renderer. TRACKED.
    pub(crate) fn build_drawn(self) -> Option<String> {
        let id = self.status.with(|s| s.id.clone()).filter(|_| self.wanted.get())?;
        (!self.refused.with(|r| r.as_ref().is_some_and(|(refused, _)| *refused == id))).then_some(id)
    }

    /// The build `id` can't draw here.
    pub(crate) fn refuse(self, id: String, why: String) {
        self.refused.set(Some((id, why)));
    }

    /// Draw the native node at `path`, which stopped with `error`, as the
    /// box. `false` when it is already: a report of a frame that is going.
    pub(crate) fn box_native(self, path: &str, error: &str) -> bool {
        let mut boxed = bridge::boxed();
        if boxed.insert(path.to_owned(), error.to_owned()).is_some() {
            return false;
        }
        bridge::set_boxed(boxed.clone());
        self.boxed.set(boxed);
        true
    }

    /// Draw every native node as itself again.
    pub(crate) fn unbox(self) {
        bridge::set_boxed(BTreeMap::new());
        self.boxed.set(BTreeMap::new());
    }

    /// Ask the server for a build. Its `renderer` events then follow it.
    fn build(self) {
        runtime_core::driver::spawn_detached(async move {
            let (status, body) = crate::assets::post("/renderer/build").await;
            if status != 200 {
                let error = serde_json::from_str::<serde_json::Value>(&body).ok().and_then(|v| v["error"].as_str().map(str::to_owned));
                self.status.update(|s| Status { state: "failed".into(), error: Some(error.unwrap_or_else(|| format!("HTTP {status}"))), ..s.clone() });
                runtime_shared::host::request_flush();
            }
        });
    }

    /// What to say of the drawing on screen, if anything. TRACKED.
    pub(crate) fn notice(self, labels: &DesignLabels) -> Option<Notice> {
        let words = &labels.project;
        let boxed = self.boxed.get();
        if !boxed.is_empty() {
            let lines = boxed.iter().map(|(path, error)| (words.stopped)(path, error)).collect();
            return Some(Notice { lines, button: Some((labels.try_again.clone(), Press::Unbox)) });
        }
        if !self.wanted.get() {
            return None;
        }
        let status = self.status.get();
        let build = |word: &str| Some((word.to_owned(), Press::Build));
        let (lines, button) = match status.state.as_str() {
            "none" => (vec![words.none.clone()], build(&words.build)),
            "building" if status.first => (vec![words.building_first.clone()], None),
            "building" => (vec![words.building.clone()], None),
            "behind" => (vec![words.behind.clone()], build(&words.rebuild)),
            "failed" | "unavailable" => {
                let errors: Vec<&Problem> = status.problems.iter().filter(|p| p.is_error()).collect();
                let shown = errors.iter().take(logic::SHOWN_ERRORS).map(|p| format!("{} {}", p.place(), p.message).trim().to_owned());
                let more = errors.len().saturating_sub(logic::SHOWN_ERRORS);
                let lines = status.error.clone().into_iter().chain(shown).chain((more > 0).then(|| (labels.and_more)(more)));
                (lines.collect(), build(&labels.try_again))
            }
            _ => (Vec::new(), None),
        };
        let refused = self.refused.get().filter(|(id, _)| status.id.as_ref() == Some(id)).map(|(_, why)| why);
        let old = status.old_inside.iter().map(|old| (words.old_inside)(&old.component, &old.holds));
        let lines: Vec<String> = lines.into_iter().chain(refused).chain(old).collect();
        // An old copy, or a build that can't draw, of a build that is current.
        let button = button.or_else(|| build(&words.rebuild).filter(|_| status.state == "ready"));
        (!lines.is_empty()).then_some(Notice { lines, button })
    }
}

/// How a frame's `protocol` differs from this page's, said as the side to
/// update; `None` when they speak the same.
pub(crate) fn protocol_mismatch(protocol: Option<u64>, labels: &DesignLabels) -> Option<String> {
    let own = u64::from(design_model::stock::PROTOCOL);
    match protocol.unwrap_or(0) {
        theirs if theirs < own => Some(labels.project.old_framework.clone()),
        theirs if theirs > own => Some(labels.project.old_tools.clone()),
        _ => None,
    }
}

/// The words of [`ProjectNotice`].
#[derive(Clone)]
pub struct ProjectLabels {
    /// Nothing was ever built, and the button that asks for the first build.
    pub none: String,
    pub build: String,
    pub building_first: String,
    pub building: String,
    /// Hand-written Rust changed since the build.
    pub behind: String,
    pub rebuild: String,
    /// The renderer speaks an older or a newer protocol than the page.
    pub old_framework: String,
    pub old_tools: String,
    /// A component boxed because of an error, from its path and the message.
    pub stopped: Rc<dyn Fn(&str, &str) -> String>,
    /// A hand-written component with an older copy of a declarative one, from
    /// their names.
    pub old_inside: Rc<dyn Fn(&str, &str) -> String>,
}

impl ProjectLabels {
    pub fn english() -> Self {
        ProjectLabels {
            none: "This design uses components written in Rust, drawn as boxes until the project is built. The first build takes minutes and a few gigabytes of disk.".into(),
            build: "Build".into(),
            building_first: "Building the project's components. This takes minutes the first time.".into(),
            building: "Building the project's components".into(),
            behind: "The project's Rust changed since this was built.".into(),
            rebuild: "Rebuild".into(),
            old_framework: "The project's idealyst release is older than the design tools, so its components can't draw here. Update idealyst in the project.".into(),
            old_tools: "The design tools are older than the project's idealyst release, so its components can't draw here. Update design-mcp.".into(),
            stopped: Rc::new(|path, error| format!("{path} stopped with an error: {error}")),
            old_inside: Rc::new(|component, holds| format!("{component} still shows the old {holds}")),
        }
    }
}

/// How the project's own components are drawn now, when that needs saying: a
/// placeholder for UI-15 (WP-X14).
#[component]
pub(crate) fn ProjectNotice(#[prop(required, static)] s: Studio) -> Element {
    ui! {
        match s.project.notice(&s.labels.get()) {
            None => {}
            Some(notice) => {
                view(style = NoticeBox(), test_id = "studio-project") {
                    for line in notice.lines.clone() {
                        Typography(content = line, kind = TypographyKind::BodySm)
                    }
                    if let Some((label, press)) = notice.button.clone() {
                        Button(label = label, on_click = pressed(s, press), size = ButtonSize::Sm, variant = ButtonVariant::Outlined)
                    }
                }
            }
        }
    }
}

fn pressed(s: Studio, press: Press) -> Rc<dyn Fn()> {
    Rc::new(move || match press {
        Press::Build => s.project.build(),
        Press::Unbox => s.unbox(),
    })
}

stylesheet! {
    NoticeBox<idea_ui::IdeaThemeRef> {
        base(t) {
            flex_direction: FlexDirection::Column,
            align_items: runtime_core::AlignItems::FlexStart,
            gap: t.spacing.sm(),
            padding_bottom: t.spacing.md(),
        }
    }
}

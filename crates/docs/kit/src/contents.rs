//! "On this page": the sections of the open page, and which one is being read.

use idea_theme::IdeaThemeRef;
use idea_ui::Collapsible;
use idealyst::accessibility::{AccessibilityTraits, Role};
use idealyst::{
    component, component_styles, AlignSelf, current_breakpoint, derived, effect, memo, signal, stylesheet, ui, Breakpoint,
    Element, FlexDirection, FontWeight, Position, ReadSignal, Ref, Signal, ViewHandle,
};

use crate::theme::space;
use crate::context::{self, PageCx, ScrollCx};
use crate::index::Entry;
use crate::theme::mark;

/// How far down the window a section's top has to rise for it to be the one
/// being read.
const READING_LINE: f32 = 0.30;
/// Within this many px of the end, the last section is being read: a short one
/// may never reach the line.
const END_SLACK: f32 = 8.0;
/// A page with fewer sections than this has no contents list.
const WORTH_LISTING: usize = 2;

/// Marks where a section starts, for the contents list. The section's own box
/// can't be asked: it is data, and holds no handle. Sections are built in the
/// order the page lists them, so a top's place says which section it is.
#[component]
pub(crate) fn SectionTop() -> Element {
    let top: Ref<ViewHandle> = Ref::new();
    if let Some(page) = context::page() {
        page.sections.borrow_mut().push(top);
    }
    ui! { view(style = Top(), a11y_hidden = true, bind = top) {} }
}

stylesheet! {
    // Over the section, so it takes no gap in its column.
    Top<IdeaThemeRef> { base(_t) { position: Position::Absolute, top: 0.0, left: 0.0, width: 1.0, height: 1.0 } }
}

/// The contents list beside the page, on a window with room for it.
#[component]
pub(crate) fn Contents() -> Element {
    let page = context::page().filter(|p| p.entry.page.headings.len() >= WORTH_LISTING);
    let wide = memo(|| current_breakpoint().get() == Breakpoint::Xl);
    ui! {
        if let Some(page) = page {
            if wide.get() {
                view(style = ContentsStyles::panel(), a11y_role = Role::Navigation, a11y_label = "On this page") {
                    text(style = ContentsStyles::title()) { "On this page" }
                    ContentsLinks(entry = page.entry, reading = Some(reading(&page, context::site().scroll)))
                }
            }
        }
    }
}

/// The same list, closed, after the summary. For narrower windows.
#[component]
pub(crate) fn FoldedContents() -> Element {
    let page = context::page().filter(|p| p.entry.page.headings.len() >= WORTH_LISTING);
    let wide = memo(|| current_breakpoint().get() == Breakpoint::Xl);
    let open = signal(false);
    ui! {
        if let Some(page) = page {
            if !wide.get() {
                Collapsible(title = "On this page", value = open, on_change = move |now| open.set(now)) {
                    ContentsLinks(entry = page.entry)
                }
            }
        }
    }
}

/// One link per section. With `reading`, the one it names is lit.
#[component]
fn ContentsLinks(#[prop(static, required)] entry: Entry, reading: Option<ReadSignal<usize>>) -> Element {
    ui! {
        view(style = ContentsStyles::list()) {
            for (i, (id, title)) in entry.page.headings.iter().enumerate() {
                ContentsLink(entry = entry, id = *id, title = *title, at = i, reading = reading)
            }
        }
    }
}

#[component]
fn ContentsLink(
    #[prop(static, required)] entry: Entry,
    #[prop(static)] id: &'static str,
    #[prop(static)] title: &'static str,
    #[prop(static)] at: usize,
    reading: Option<ReadSignal<usize>>,
) -> Element {
    let current = memo(move || reading.is_some_and(|r| r.get() == at));
    // Called once for each part that lights.
    let state = move || derived(move || if current.get() { ContentsCurrent::On } else { ContentsCurrent::Off });
    let traits = move || if current.get() { AccessibilityTraits::CURRENT } else { AccessibilityTraits::empty() };
    ui! {
        link(route = &entry.page.route, params = (), anchor = id, a11y_traits = traits) {
            view(style = ContentsStyles::row()) {
                view(style = ContentsStyles::bar().current(state())) {}
                text(style = ContentsStyles::label().current(state())) { title }
            }
        }
    }
}

component_styles! {
    pub(crate) Contents<IdeaThemeRef> {
        axis current { #[default] off, on }
        slot panel {
            base(t) {
                flex_direction: FlexDirection::Column,
                gap: t.spacing.sm(),
                width: 200.0,
                flex_shrink: 0.0,
                // As tall as its list, not as the page: a stretched one has nowhere
                // to stick.
                align_self: AlignSelf::FlexStart,
                position: Position::Sticky,
                top: 48.0,
                margin_top: space::section(),
            }
        }
        slot title { base(t) { font_size: t.typography.body_sm_size(), font_weight: FontWeight::Medium, color: t.color.text_muted() } }
        slot list { base(_t) { flex_direction: FlexDirection::Column } }
        slot row { base(t) { flex_direction: FlexDirection::Row, gap: t.spacing.sm(), padding_vertical: t.spacing.xs() } }
        slot bar {
            base(t) { width: 3.0, border_radius: t.radius.sm(), background: t.color.border() }
            variant current { off(_t) {} on(_t) { background: mark() } }
        }
        slot label {
            base(t) {
                font_size: t.typography.body_size(),
                line_height: 20.0,
                flex_grow: 1.0,
                flex_basis: 0.0,
                color: t.color.text_muted(),
            }
            variant current { off(_t) {} on(t) { color: t.color.text(), font_weight: FontWeight::Medium } }
            state hovered(t) { color: t.color.text() }
        }
    }
}

/// Which section is being read: the last whose top has passed the reading
/// line. Worked out again on every scroll.
fn reading(page: &PageCx, scroll: ScrollCx) -> ReadSignal<usize> {
    let sections = page.sections.clone();
    let count = page.entry.page.headings.len();
    let now: Signal<usize> = signal(0);
    effect!({
        let y = scroll.y.get();
        let Some(window) = scroll.window.with(|h| h.absolute_frame()).flatten() else { return };
        let content = scroll.content.with(|h| h.absolute_frame()).flatten().map_or(0.0, |f| f.height);
        let line = window.y + window.height * READING_LINE;
        let passed = sections
            .borrow()
            .iter()
            .filter(|top| top.with(|h| h.absolute_frame()).flatten().is_some_and(|f| f.y <= line))
            .count();
        // `y > 0`: the first run is before the page has been laid out.
        let at_end = y > 0.0 && y + window.height >= content - END_SLACK;
        now.set(if at_end { count - 1 } else { passed.saturating_sub(1) });
    });
    now.read_only()
}

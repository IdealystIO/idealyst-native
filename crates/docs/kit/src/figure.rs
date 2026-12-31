//! `Figure`: a drawing that moves in steps, with one way to pause it.
//!
//! The frame owns whether it moves. The drawing asks, with [`figure_playing`],
//! and says what it is showing, with [`figure_caption`].

use icons_lucide::{PAUSE, PLAY};
use idea_theme::IdeaThemeRef;
use idealyst::accessibility::Role;
use idealyst::{
    after_ms_scoped, component, component_styles, effect, memo, reduce_motion, signal, ui, AlignItems, Element,
    FlexDirection, FontWeight, JustifyContent, Overflow, ReadSignal, Ref, Signal, ViewHandle,
};

use crate::context;

/// Shared by a figure's drawing and its frame.
#[derive(Clone, Copy)]
pub(crate) struct FigureState {
    /// The app is running. False in the static page, where nothing moves.
    live: Signal<bool>,
    /// The reader hasn't paused it.
    wanted: Signal<bool>,
    in_view: Signal<bool>,
    caption: Signal<String>,
}

impl FigureState {
    fn new() -> Self {
        let live = signal(false);
        // A server-rendered page drops timers, so there this stays false.
        after_ms_scoped(0, move || live.set(true));
        Self { live, wanted: signal(true), in_view: signal(true), caption: signal(String::new()) }
    }

    /// The reader can start and stop it.
    fn can_move(self) -> bool {
        self.live.get() && !reduce_motion().get()
    }
}

/// The state of the figure being built. Its drawing is built first and its
/// frame right after, so the first caller makes it.
fn state() -> FigureState {
    match context::page() {
        Some(page) => *page.figure.borrow_mut().get_or_insert_with(FigureState::new),
        None => FigureState::new(),
    }
}

/// Whether the figure's drawing should be moving. False while it is paused, off
/// screen, or the reader asked for less motion.
///
/// Call it in the drawing component's body. A drawing starts on its last step
/// and moves on from there, so one that never moves shows the whole story.
pub fn figure_playing() -> ReadSignal<bool> {
    let state = state();
    memo(move || state.can_move() && state.wanted.get() && state.in_view.get()).read_only()
}

/// A setter for the line under the figure: what the current step shows.
pub fn figure_caption(text: impl Into<String>) -> impl Fn(&str) + Clone + 'static {
    let caption = state().caption;
    caption.set(text.into());
    move |text: &str| caption.set(text.to_string())
}

/// A drawing. `alt` says what it shows, for a reader who can't see it.
#[component(declarative, children)]
pub fn Figure(#[prop(static)] alt: String, children: Vec<Element>) -> Element {
    ui! { FigureFrame(alt = alt) { children } }
}

#[component(children)]
pub(crate) fn FigureFrame(#[prop(static)] alt: String, children: Vec<Element>) -> Element {
    let state = state();
    // Taken, so the page's next figure makes its own.
    if let Some(page) = context::page() {
        page.figure.borrow_mut().take();
    }
    let frame: Ref<ViewHandle> = Ref::new();
    let scroll = context::site().scroll;
    effect!({
        scroll.y.get();
        let window = scroll.window.with(|h| h.absolute_frame()).flatten();
        let here = frame.with(|h| h.absolute_frame()).flatten();
        if let (Some(w), Some(f)) = (window, here) {
            state.in_view.set(f.y < w.y + w.height && f.y + f.height > w.y);
        }
    });
    let wanted = state.wanted;
    ui! {
        view(style = FigureStyles::root(), bind = frame) {
            view(style = FigureStyles::drawing(), a11y_role = Role::Image, a11y_label = alt) { children }
            view(style = FigureStyles::bar()) {
                text(style = FigureStyles::caption(), a11y_hidden = true) { state.caption }
                if state.can_move() {
                    pressable(style = FigureStyles::button(), on_click = move || wanted.set(!wanted.peek())) {
                        icon(
                            data = move || if wanted.get() { PAUSE } else { PLAY },
                            size = 14.0,
                            color = || idea_ui::tokens().color.text().resolve(),
                        )
                        text(style = FigureStyles::button_label()) {
                            move || if wanted.get() { "Pause" } else { "Play" }
                        }
                    }
                }
            }
        }
    }
}

component_styles! {
    pub(crate) Figure<IdeaThemeRef> {
        slot root {
            base(t) {
                flex_direction: FlexDirection::Column,
                background: t.color.background(),
                border_width: 1.0,
                border_color: t.color.border(),
                border_radius: t.radius.lg(),
                overflow: Overflow::Hidden,
            }
        }
        slot drawing { base(t) { flex_direction: FlexDirection::Column, padding_vertical: t.spacing.xl(), padding_horizontal: t.spacing.xl() } }
        slot bar {
            base(t) {
                flex_direction: FlexDirection::Row,
                align_items: AlignItems::Center,
                justify_content: JustifyContent::SpaceBetween,
                gap: t.spacing.md(),
                min_height: 48.0,
                padding_horizontal: t.spacing.lg(),
                border_top_width: 1.0,
                border_top_color: t.color.border(),
            }
        }
        slot caption { base(t) { font_size: t.typography.body_size(), line_height: 20.0, flex_grow: 1.0, flex_basis: 0.0, color: t.color.text_muted() } }
        slot button {
            base(t) {
                flex_direction: FlexDirection::Row,
                align_items: AlignItems::Center,
                gap: t.spacing.xs(),
                padding_vertical: t.spacing.xs(),
                padding_horizontal: t.spacing.sm(),
                border_radius: t.radius.sm(),
            }
            state hovered(t) { background: t.color.surface_alt() }
        }
        slot button_label { base(t) { font_size: t.typography.body_sm_size(), font_weight: FontWeight::Medium, color: t.color.text() } }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use idealyst::runtime_vocabulary::backend::runtime_shared::app_state::{set_overrides, Overrides};

    /// Whether a figure in a running app can move, for a reader who did or
    /// didn't ask for less motion.
    fn can_move(asked_for_less: bool) -> bool {
        set_overrides(Overrides { reduce_motion: Some(asked_for_less), ..Default::default() });
        let world = idealyst::__World::new();
        let state = world.enter(FigureState::new);
        // Timers don't run here, and this is what the first one does.
        state.live.set(true);
        world.flush();
        let can = world.enter(|| state.can_move());
        set_overrides(Overrides::default());
        can
    }

    /// T-13: it holds the step it starts on, its last, and has no button.
    #[test]
    fn a_figure_is_still_for_a_reader_who_asked_for_less_motion() {
        assert!(can_move(false));
        assert!(!can_move(true));
    }
}

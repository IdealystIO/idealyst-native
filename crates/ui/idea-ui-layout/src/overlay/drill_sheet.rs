//! [`DrillSheet`] — a sheet with levels, and the [`DrillCx`] its
//! builders move between them with.
//!
//! # How a push moves
//!
//! The two levels are layers over each other in a box that clips them. The
//! pane is parked one window width to the right and slides in over the
//! root, which drifts left beneath it, both on `transform_transition` (the
//! `AppShell` drawer's mechanism, so every backend plays it its own way).
//! The distances are px from the window's width, not percent of the layer:
//! Android snaps a percent translate instead of animating it. Nothing fades,
//! and under reduced motion nothing slides: the levels swap at once.
//!
//! The root stays mounted under a pane, so it keeps its scroll and state.
//! Once the pane has covered it, it is `display: none`: out of the Tab
//! order and of the accessibility tree. A pane is mounted when it is pushed
//! and leaves the tree once it has slid out.

use std::cell::RefCell;
use std::rc::Rc;

use icons_lucide::CHEVRON_LEFT;
use idea_ui::{
    tone, typography_kind, variant, Button, ButtonSlotStyles, IconButton, Modal, ModalPresentation, ModalSection,
    ModalSlotStyles, Typography,
};
use runtime_core::{
    after_animation_frame, after_ms_scoped, component, effect, on_cleanup, reduce_motion, rx, signal, stylesheet, ui,
    untrack, viewport_size, AlignItems, DisplayKind, Easing, Element, FlexDirection, IdealystSchema, JustifyContent,
    Length, Overflow, PointerEvents, Position, Reactive, ScheduledTask, Signal, StyleApplication, StyleRules, Tokenized,
    Transform, Transition,
};

use super::dialog::{bare_body, section_bleed, DialogFoot};
use crate::OptionalSlot;

/// The default [`DrillSheetProps::height_fraction`]: the sheet's height as
/// a fraction of the window's.
pub const DRILL_SHEET_HEIGHT_FRACTION: f32 = 0.74;

/// How long a pane takes to slide in or out. The curve covers 95% of the way
/// in the first half of it, so the rest is the settle.
const SLIDE_MS: u32 = 350;
/// When a slide is over: its length, plus the frames before it starts and
/// some slack, so a layer is never taken away while it still shows.
const SETTLED_MS: i32 = SLIDE_MS as i32 + 70;
/// How far the root drifts left under a pane, as a fraction of the width.
const ROOT_DRIFT: f32 = 0.28;
/// A level's header row, in px: a touch target plus its hairline's room.
const HEAD_MIN_HEIGHT: f32 = 48.0;
/// The widest the back control's label gets before it ends in "…", so a
/// long parent title leaves room for the pane's own.
const BACK_LABEL_MAX: f32 = 120.0;

/// How tall a [`DrillSheet`] is.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Default, IdealystSchema, runtime_core::Remote, runtime_core::PropControl)]
#[non_exhaustive]
pub enum DrillHeight {
    /// One height for every level, `height_fraction` of the window: the top
    /// edge and the footer stay put as panes come and go, and a long level
    /// scrolls. The default.
    #[default]
    Fixed,
    /// As tall as the level on show, up to a sheet's cap. The top edge
    /// moves with each push. For a sheet whose levels are all short.
    Content,
}

/// What a [`DrillSheet`]'s builders move between levels with.
#[derive(Clone)]
pub struct DrillCx {
    /// Push the pane at this index over the root.
    pub push: Rc<dyn Fn(usize)>,
    /// Pop to the root.
    pub back: Rc<dyn Fn()>,
    /// Close the sheet.
    pub done: Rc<dyn Fn()>,
}

/// Builds a pane, from its index.
type PaneBuilder = Rc<dyn Fn(usize, DrillCx) -> Element>;
/// Builds the end of a pane's header, or nothing for a pane without one.
type PaneAction = Rc<dyn Fn(usize, DrillCx) -> Option<Element>>;

#[runtime_core::props]
#[derive(IdealystSchema)]
pub struct DrillSheetProps {
    /// Robot id for the surface and its work. Parts use the same id with a suffix.
    #[prop(static)]
    pub test_id: Option<&'static str>,
    /// Whether the sheet is up: see [`SheetProps::open`](super::SheetProps).
    pub open: bool,
    /// Close the sheet.
    #[prop(static)]
    pub on_dismiss: Rc<dyn Fn()>,
    /// Which level is showing: `None` the root, `Some(i)` pane `i`.
    /// Owned by the caller and created outside whatever rebuilds this:
    /// where the sheet lands on open (the root, or one pane) is the
    /// caller's decision.
    pub level: Signal<Option<usize>>,
    /// The root's title, centred in its header row. It is also the label of
    /// a pane's back control and the dialog's accessible name. Empty (the
    /// default) with no `action`: the root has no header row, and the back
    /// control is the chevron alone.
    pub title: String,
    /// The end of the root's header row: "Clear all". Unset draws nothing.
    #[prop(static)]
    pub action: OptionalSlot,
    /// Builds the root: the push rows and anything beside them.
    /// `cx.push(i)` is what a row's press does.
    #[prop(static)]
    pub root: Rc<dyn Fn(DrillCx) -> Element>,
    /// The title over pane `i`, centred in its header row.
    #[prop(static)]
    pub pane_title: Rc<dyn Fn(usize) -> String>,
    /// The end of pane `i`'s header row: "Clear". `None` (the default for
    /// every pane) draws nothing.
    #[prop(static)]
    pub pane_action: Rc<dyn Fn(usize, DrillCx) -> Option<Element>>,
    /// Builds pane `i`'s body, under its title. `cx.back()` pops;
    /// `cx.done()` closes. Built on each push.
    #[prop(static)]
    pub pane: Rc<dyn Fn(usize, DrillCx) -> Element>,
    /// The back control's words, drawn and spoken, in place of `title`.
    /// Read as a pane is pushed. Unset, it draws `title` and is named by
    /// [`LayoutLabels::back_to`](crate::LayoutLabels::back_to), or by
    /// [`LayoutLabels::back`](crate::LayoutLabels::back) with no title.
    pub back_label: Option<String>,
    /// A foot pinned under the levels, still while they move: a full-width
    /// apply button. Built on each open. Unset draws none.
    #[prop(static)]
    pub footer: OptionalSlot,
    /// One height for every level (`Fixed`, the default), or the height of
    /// the level on show.
    #[prop(static)]
    pub height: DrillHeight,
    /// The `Fixed` height as a fraction of the window's (default
    /// [`DRILL_SHEET_HEIGHT_FRACTION`]). Never more than 92% of the safe
    /// height above the keyboard.
    pub height_fraction: f32,
}

impl Default for DrillSheetProps {
    fn default() -> Self {
        Self {
            test_id: None,
            open: Reactive::Static(false),
            on_dismiss: Rc::new(|| {}),
            level: signal(None),
            title: Reactive::Static(String::new()),
            action: OptionalSlot::default(),
            root: Rc::new(|_| ui! { view {} }),
            pane_title: Rc::new(|_| String::new()),
            pane_action: Rc::new(|_, _| None),
            pane: Rc::new(|_, _| ui! { view {} }),
            back_label: Reactive::Static(None),
            footer: OptionalSlot::default(),
            height: DrillHeight::Fixed,
            height_fraction: Reactive::Static(DRILL_SHEET_HEIGHT_FRACTION),
        }
    }
}

fn drill_cx(level: Signal<Option<usize>>, dismiss: Rc<dyn Fn()>) -> DrillCx {
    DrillCx {
        push: Rc::new(move |i| level.set(Some(i))),
        back: Rc::new(move || level.set(None)),
        done: Rc::new(move || dismiss()),
    }
}

/// A sheet with levels: the phone form of a menu with submenus (rule
/// `menus`). The root is a list of [`SheetPushRow`](super::SheetPushRow)s
/// and whatever the caller puts beside them; pressing one slides its pane
/// in over the root, and back slides it out.
///
/// The sheet keeps one height at every level, so its top edge and its
/// footer stay under the thumb; a long level scrolls between them. Each
/// level has a header row: the root's `title` and `action`, and over a pane
/// a back control labelled with the root's title, the pane's title and its
/// `pane_action`. The system Back pops a pane before it closes the sheet.
///
/// ```ignore
/// DrillSheet(
///     open = rx!(open.get()),
///     on_dismiss = dismiss.clone(),
///     level = level,
///     title = "Filters".to_string(),
///     action = move || ui! { Button(label = "Clear all", variant = variant::Ghost, on_click = clear_all.clone()) },
///     root = Rc::new(move |cx| root_rows(cx)),
///     pane_title = Rc::new(move |i| dims[i].label.clone()),
///     pane = Rc::new(move |i, cx| pane_body(i, cx)),
///     footer = move || ui! { Button(label = "Apply", block = true, on_click = apply.clone()) },
/// )
/// ```
#[component]
pub fn DrillSheet(props: &DrillSheetProps) -> Element {
    let test_id = props.test_id;
    let level = props.level;
    let title = props.title;
    let on_dismiss = props.on_dismiss.clone();
    // Back goes one step; Escape and the backdrop close the sheet.
    let on_back: Rc<dyn Fn()> = {
        let dismiss = on_dismiss.clone();
        Rc::new(move || match level.peek() {
            Some(_) => level.set(None),
            None => dismiss(),
        })
    };
    let fixed = props.height == DrillHeight::Fixed;
    let fraction = props.height_fraction;
    let sheet_height = rx!(fixed.then(|| viewport_size().get().height * fraction.get()));
    let footer: ModalSection = match props.footer.0.clone() {
        Some(foot) => (move || {
            let foot = foot();
            ui! { view(style = DialogFoot()) { foot } }
        })
        .into(),
        None => ModalSection::default(),
    };
    let content = {
        let action = props.action.clone();
        let root = props.root.clone();
        let pane_title = props.pane_title.clone();
        let pane_action = props.pane_action.clone();
        let pane = props.pane.clone();
        let back_label = props.back_label;
        let dismiss = on_dismiss.clone();
        move || {
            ui! {
                DrillLevels(
                    test_id = test_id,
                    level = level,
                    title = title,
                    action = action.clone(),
                    root = root.clone(),
                    pane_title = pane_title.clone(),
                    pane_action = pane_action.clone(),
                    pane = pane.clone(),
                    back_label = back_label,
                    fixed = fixed,
                    dismiss = dismiss.clone(),
                )
            }
        }
    };
    ui! {
        Modal(
            test_id = test_id,
            open = props.open,
            presentation = ModalPresentation::Sheet,
            on_dismiss = Some(on_dismiss.clone()),
            on_back = Some(on_back),
            sheet_height = sheet_height,
            // Each level brings its own scroller.
            scrolls = false,
            accessibility_label = rx!(Some(title.get()).filter(|t| !t.is_empty())),
            styles = drill_styles(),
            content = content,
            footer = footer,
        )
    }
}

/// The sheet edge to edge, as [`Sheet`](super::Sheet) is, with the levels
/// and the foot drawing their own padding.
fn drill_styles() -> ModalSlotStyles {
    let edge_to_edge =
        StyleRules { max_width: Some(Tokenized::Literal(Length::pct(100.0))), ..Default::default() };
    let mut styles = section_bleed().surface(edge_to_edge);
    styles.body = bare_body().body;
    styles
}

/// The two levels, layered, for one open of the sheet.
#[component]
fn DrillLevels(
    #[prop(static)] test_id: Option<&'static str>,
    #[prop(required)] level: Signal<Option<usize>>,
    title: String,
    #[prop(static)] action: OptionalSlot,
    #[prop(required)] root: Rc<dyn Fn(DrillCx) -> Element>,
    #[prop(required)] pane_title: Rc<dyn Fn(usize) -> String>,
    #[prop(required)] pane_action: PaneAction,
    #[prop(required)] pane: PaneBuilder,
    back_label: Option<String>,
    #[prop(static)] fixed: bool,
    #[prop(required)] dismiss: Rc<dyn Fn()>,
) -> Element {
    let start = level.peek();
    // The pane in the tree: it outlives `level` by its slide out.
    let shown = signal(start);
    // Whether the root sits at its drifted place, and whether the pane has
    // finished covering it.
    let drifted = signal(start.is_some());
    let covered = signal(start.is_some());
    effect!({
        let to = level.get();
        let still = untrack(|| reduce_motion().get());
        match to {
            Some(_) => {
                shown.set(to);
                drifted.set(true);
                if still {
                    covered.set(true);
                } else {
                    after_ms_scoped(SETTLED_MS, move || covered.set(true));
                }
            }
            None => {
                let was_covered = covered.peek();
                covered.set(false);
                if was_covered && !still {
                    after_paint(move || drifted.set(false));
                } else {
                    drifted.set(false);
                }
                if still {
                    shown.set(None);
                } else if shown.peek().is_some() {
                    after_ms_scoped(SETTLED_MS, move || shown.set(None));
                }
            }
        }
    });

    let layer = move |on_top: bool, covered: bool, x: f32| -> StyleApplication {
        let mut inline =
            StyleRules { transform: Some(vec![Transform::TranslateX(Length::Px(x))]), ..Default::default() };
        if reduce_motion().get() {
            inline.transform_transition = Some(Transition::new(0, Easing::EaseOut));
        }
        DrillLayer()
            // At a fixed height both layers fill the box. Hugging, the
            // level on show is in flow and gives the sheet its height.
            .place(if on_top && !fixed { DrillLayerPlace::Flow } else { DrillLayerPlace::Fill })
            .reach(if on_top { DrillLayerReach::On } else { DrillLayerReach::Off })
            .covered(if covered { DrillLayerCovered::Yes } else { DrillLayerCovered::No })
            .into_style_application()
            .with_inline(inline)
    };
    let width = move || viewport_size().get().width;
    let root_style =
        move || layer(level.get().is_none(), covered.get(), if drifted.get() { -ROOT_DRIFT * width() } else { 0.0 });
    let pane_style = move || layer(level.get().is_some(), false, if level.get().is_some() { 0.0 } else { width() });

    let root_cx = drill_cx(level, dismiss.clone());
    let root_body = root(root_cx);
    let has_action = action.is_set();
    ui! {
        view(style = DrillBox()) {
            view(style = root_style) {
                if has_action || !title.get().is_empty() {
                    DrillHead(title = title, trailing = action.build())
                }
                DrillBody { root_body }
            }
            view(style = pane_style) {
                match shown.get() {
                    Some(i) => {
                        {
                            let cx = drill_cx(level, dismiss.clone());
                            let trailing = pane_action(*i, cx.clone());
                            let heading = pane_title(*i);
                            let back = cx.back.clone();
                            let body = pane(*i, cx);
                            ui! {
                                DrillHead(
                                    title = heading,
                                    leading = Some(ui! {
                                        DrillBack(test_id = test_id, parent = title.get(), label = back_label.get(), on_press = back)
                                    }),
                                    trailing = trailing,
                                )
                                DrillBody { body }
                            }
                        }
                    }
                    None => {}
                }
            }
        }
    }
}

/// Run `f` once what this turn drew has been painted, unless the effect
/// that called this runs again first.
///
/// The root needs it on the way back: it comes back from `display: none`,
/// and a view has no place to slide FROM until it has been drawn there.
/// Two frames, because a browser runs a frame's callbacks before it styles
/// that frame.
fn after_paint(f: impl FnOnce() + 'static) {
    let second: Rc<RefCell<Option<ScheduledTask>>> = Rc::default();
    let first = after_animation_frame({
        let second = second.clone();
        move || {
            let task = after_animation_frame(f);
            *second.borrow_mut() = Some(task);
        }
    });
    on_cleanup(move || {
        drop(first);
        second.borrow_mut().take();
    });
}

/// A level's header row: `title` centred between the two ends, whatever
/// their widths, until it needs their room.
#[component]
fn DrillHead(title: String, leading: Option<Element>, trailing: Option<Element>) -> Element {
    ui! {
        view(style = DrillHeadRow()) {
            view(style = DrillHeadEnd()) {
                if let Some(leading) = leading {
                    leading
                }
            }
            view(style = DrillHeadTitle()) {
                Typography(content = title, kind = typography_kind::H4, lines = Some(1))
            }
            view(style = DrillHeadEnd().side(DrillHeadEndSide::Trailing)) {
                if let Some(trailing) = trailing {
                    trailing
                }
            }
        }
    }
}

/// The back control over a pane: the chevron and the parent level's title,
/// or the chevron alone when there is nothing to call it.
#[component]
fn DrillBack(
    #[prop(static)] test_id: Option<&'static str>,
    /// The parent level's title.
    #[prop(static)]
    parent: String,
    /// The app's own words for the control.
    #[prop(static)]
    label: Option<String>,
    #[prop(required)] on_press: Rc<dyn Fn()>,
) -> Element {
    let words = crate::layout_labels();
    let test_id = idea_ui::testing::part(test_id, "back");
    let (drawn, name) = match label {
        Some(label) => (label.clone(), label),
        None if parent.is_empty() => (String::new(), words.back.clone()),
        None => {
            let name = (words.back_to)(&parent);
            (parent, name)
        }
    };
    if drawn.is_empty() {
        return ui! {
            IconButton(
                icon = Some(CHEVRON_LEFT),
                variant = variant::Ghost,
                tone = tone::Neutral,
                label = Some(name),
                on_click = on_press,
                test_id = test_id,
            )
        };
    }
    ui! {
        Button(
            label = drawn,
            leading_icon = Some(CHEVRON_LEFT),
            variant = variant::Ghost,
            tone = tone::Neutral,
            accessibility_label = Some(name),
            on_click = on_press,
            styles = back_styles(),
            test_id = test_id,
        )
    }
}

/// The back button's label on one line, its chevron near the sheet's edge.
fn back_styles() -> ButtonSlotStyles {
    let t = idea_ui::tokens();
    ButtonSlotStyles::default()
        .root(StyleRules {
            padding_left: Some(t.spacing.xs()),
            padding_right: Some(t.spacing.sm()),
            ..Default::default()
        })
        .label(StyleRules {
            max_lines: Some(1),
            max_width: Some(Tokenized::Literal(Length::Px(BACK_LABEL_MAX))),
            ..Default::default()
        })
}

/// A level's body: the part that scrolls.
#[component]
fn DrillBody(children: Vec<Element>) -> Element {
    ui! {
        // No spring when it fits: a drag down on a sheet that bounces reads
        // as a dismissal that failed.
        scroll_view(style = DrillScroll(), always_bounce = false) {
            view(style = DrillScrolled()) { children }
        }
    }
}

stylesheet! {
    // What clips the layers: a parked pane and a drifted root are outside it.
    DrillBox<idea_ui::IdeaThemeRef> {
        base(_t) {
            position: Position::Relative,
            flex_direction: FlexDirection::Column,
            flex_grow: 1.0,
            flex_shrink: 1.0,
            min_height: Length::Px(0.0),
            overflow: Overflow::Hidden,
        }
    }
}

stylesheet! {
    // One level. Opaque, so the pane covers the root it slides over. The
    // insets hold for both places: they move a `Relative` box by nothing,
    // and a native view keeps the last inset it was given.
    DrillLayer<idea_ui::IdeaThemeRef> {
        base(t) {
            top: Length::Px(0.0),
            right: Length::Px(0.0),
            bottom: Length::Px(0.0),
            left: Length::Px(0.0),
            flex_direction: FlexDirection::Column,
            background: t.color.surface(),
        }
        variant place {
            #[default]
            fill(_t) { position: Position::Absolute }
            flow(_t) {
                position: Position::Relative,
                flex_grow: 1.0,
                flex_shrink: 1.0,
                min_height: Length::Px(0.0),
            }
        }
        variant reach {
            #[default]
            on(_t) { pointer_events: PointerEvents::Auto }
            off(_t) { pointer_events: PointerEvents::None }
        }
        variant covered {
            #[default]
            no(_t) { display: DisplayKind::Flex }
            yes(_t) { display: DisplayKind::None }
        }
        transitions {
            // SLIDE_MS, on a curve close to an iOS navigation push: off
            // quickly, then a long settle.
            transform: 350ms cubic_bezier(0.32, 0.72, 0.0, 1.0),
        }
    }
}

stylesheet! {
    DrillHeadRow<idea_ui::IdeaThemeRef> {
        base(t) {
            flex_direction: FlexDirection::Row,
            align_items: AlignItems::Center,
            flex_shrink: 0.0,
            gap: t.spacing.xs(),
            min_height: HEAD_MIN_HEIGHT,
            padding_horizontal: t.spacing.sm(),
            border_bottom_width: 1.0,
            border_color: t.color.border(),
        }
    }
}

stylesheet! {
    // The two ends share what the title leaves, so the title is centred on
    // the row. Neither goes under its control's width.
    DrillHeadEnd<idea_ui::IdeaThemeRef> {
        base(_t) {
            flex_direction: FlexDirection::Row,
            align_items: AlignItems::Center,
            flex_grow: 1.0,
            flex_shrink: 1.0,
            flex_basis: Length::Px(0.0),
            min_width: Length::Auto,
        }
        variant side {
            #[default]
            leading(_t) { justify_content: JustifyContent::FlexStart }
            trailing(_t) { justify_content: JustifyContent::FlexEnd }
        }
    }
}

stylesheet! {
    DrillHeadTitle<idea_ui::IdeaThemeRef> {
        base(_t) {
            flex_shrink: 1.0,
            min_width: Length::Px(0.0),
        }
    }
}

stylesheet! {
    // Takes the height the header leaves: from its content's height, so a
    // hugging sheet has one to hug, growing and shrinking to a fixed one.
    DrillScroll<idea_ui::IdeaThemeRef> {
        base(_t) {
            flex_direction: FlexDirection::Column,
            flex_grow: 1.0,
            flex_shrink: 1.0,
            flex_basis: Length::Auto,
            min_height: Length::Px(0.0),
        }
    }
}

stylesheet! {
    // Its own height inside the scroller, or there is nothing to scroll.
    DrillScrolled<idea_ui::IdeaThemeRef> {
        base(t) {
            flex_direction: FlexDirection::Column,
            flex_shrink: 0.0,
            padding_horizontal: t.spacing.lg(),
            padding_vertical: t.spacing.md(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The stylesheet states the slide's length as a literal; the timers
    /// that take a layer away wait on the constant.
    #[test]
    fn the_layers_slide_for_as_long_as_the_timers_wait() {
        idea_theme::testing::with_test_world(|| {
            let rules = runtime_core::resolve_style(&DrillLayer().into_style_application());
            let slide = rules.transform_transition.as_ref().expect("a layer slides");
            assert_eq!(slide.duration_ms, SLIDE_MS);
            assert_eq!(slide.easing, Easing::CubicBezier(0.32, 0.72, 0.0, 1.0));
            assert!(SETTLED_MS > SLIDE_MS as i32);
        });
    }
}

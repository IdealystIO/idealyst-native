//! [`ToolbarButton`] — a toolbar control that opens something: Filter,
//! Columns, a date window.

use std::rc::Rc;

use idea_ui::{tone, variant, Button, IconButton};
use runtime_core::{
    component, component_styles, rx, stylesheet, ui, AlignItems, Element, FlexDirection, FontWeight, IconData, IdealystSchema,
    JustifyContent, Length, PointerEvents, Position, PressableHandle, Reactive, Ref,
};

use crate::width::is_phone;

#[runtime_core::props]
#[derive(IdealystSchema)]
pub struct ToolbarButtonProps {
    /// What the control is: "Filter".
    #[prop(static)]
    pub label: String,
    /// Its glyph. With one, a phone draws the glyph alone; without one
    /// the label stays, whole.
    #[prop(static)]
    pub icon: Option<IconData>,
    /// How many things are on behind it (filters applied). Zero draws
    /// nothing; more is counted in the label and marked on the glyph.
    pub count: usize,
    /// The glyph alone at every width, with the count as a number on its
    /// corner: for a control that stands beside the search glyph as its
    /// pair. Needs an `icon`; without one the label stays.
    #[prop(static)]
    pub compact: bool,
    /// Open what it opens.
    #[prop(static)]
    pub on_press: Rc<dyn Fn()>,
    /// Filled with the button's handle, to anchor what it opens (an
    /// [`AdaptivePopover`](crate::AdaptivePopover)'s `target`).
    #[prop(static)]
    pub bind_to: Option<Ref<PressableHandle>>,
    /// The button's robot/E2E id.
    #[prop(static)]
    pub test_id: Option<&'static str>,
}

impl Default for ToolbarButtonProps {
    fn default() -> Self {
        Self {
            label: String::new(),
            icon: None,
            count: Reactive::Static(0),
            compact: false,
            on_press: Rc::new(|| {}),
            bind_to: None,
            test_id: None,
        }
    }
}

/// A toolbar control that opens a panel (rule `filter-panel`). From 640
/// up, an outlined button with its glyph and label, the count after it
/// ("Filter · 2"). On a phone, the glyph alone with a dot while
/// anything is on: a toolbar control collapses to its glyph, it never
/// takes a shorter label.
///
/// `compact` is the glyph at every width, the count a number on its
/// corner (nothing at zero).
///
/// ```ignore
/// ToolbarButton(
///     label = "Filter".to_string(),
///     icon = Some(LIST_FILTER),
///     count = rx!(filters.get().len()),
///     on_press = open_filters.clone(),
///     bind_to = Some(filter_button),
/// )
/// ```
#[component]
pub fn ToolbarButton(props: &ToolbarButtonProps) -> Element {
    let label = props.label.clone();
    let glyph = props.icon;
    let count = props.count.clone();
    let on_press = props.on_press.clone();
    let bind_to = props.bind_to;
    let test_id = props.test_id;
    let counted: Reactive<String> = {
        let (label, count) = (label.clone(), count.clone());
        rx!(match count.get() {
            0 => label.clone(),
            n => format!("{label} · {n}"),
        }).into()
    };
    let marked: Reactive<bool> = {
        let count = count.clone();
        rx!(count.get() > 0).into()
    };
    let compact = props.compact;
    // The forms hold different elements, so they are a `match`.
    ui! {
        match (compact || is_phone(), glyph) {
            (true, Some(glyph)) if compact => {
                view(style = ToolbarGlyphSeat()) {
                    IconButton(
                        icon = Some(*glyph),
                        variant = variant::Outlined,
                        tone = tone::Neutral,
                        on_click = on_press.clone(),
                        bind_to = bind_to,
                        label = Some(label.clone()),
                        test_id = test_id,
                    )
                    BadgeCount(count = count.clone())
                }
            }
            (true, Some(glyph)) => {
                view(style = ToolbarGlyphSeat()) {
                    IconButton(
                        icon = Some(*glyph),
                        variant = variant::Outlined,
                        tone = tone::Neutral,
                        on_click = on_press.clone(),
                        bind_to = bind_to,
                        label = Some(label.clone()),
                        test_id = test_id,
                    )
                    BadgeDot(on = marked.clone())
                }
            }
            _ => {
                Button(
                    label = counted.clone(),
                    leading_icon = glyph,
                    variant = variant::Outlined,
                    tone = tone::Neutral,
                    on_click = on_press.clone(),
                    bind_to = bind_to,
                    test_id = test_id,
                )
            }
        }
    }
}

/// The dot on a toolbar glyph that says something is on behind it.
///
/// ```ignore
/// BadgeDot(on = rx!(!search.get().is_empty()))
/// ```
#[component(declarative)]
pub(super) fn BadgeDot(
    /// Whether the dot shows.
    on: bool,
) -> Element {
    ui! {
        if on {
            view(style = BadgeDotStyles::root())
        }
    }
}

component_styles! {
    BadgeDot<idea_ui::IdeaThemeRef> {
        // An 8px dot, a quarter of it past the glyph's corner. Out of flow
        // and deaf: it marks the button, it is not part of it.
        slot root {
            base(t) {
                position: Position::Absolute,
                top: Length::Px(-2.0),
                right: Length::Px(-2.0),
                width: Length::Px(8.0),
                height: Length::Px(8.0),
                border_radius: t.radius.pill(),
                background: t.intent.primary.solid_bg(),
                pointer_events: PointerEvents::None,
            }
        }
    }
}

/// The number on a compact toolbar glyph's corner.
///
/// ```ignore
/// BadgeCount(count = rx!(filters.get().len()))
/// ```
#[component(declarative)]
fn BadgeCount(
    /// The number shown. Nothing is drawn at zero.
    count: usize,
) -> Element {
    ui! {
        if count.ne(0) {
            view(style = BadgeCountStyles::root()) {
                text(style = BadgeCountStyles::digits()) { "{count}" }
            }
        }
    }
}

component_styles! {
    BadgeCount<idea_ui::IdeaThemeRef> {
        // A pill standing 6px past the glyph's top-right corner, 16px high
        // and at least as wide (a circle round one digit), wider for more
        // digits. Out of flow and deaf, as the dot is.
        slot root {
            base(t) {
                position: Position::Absolute,
                top: Length::Px(-6.0),
                right: Length::Px(-6.0),
                min_width: Length::Px(16.0),
                height: Length::Px(16.0),
                padding_horizontal: t.spacing.xs(),
                flex_direction: FlexDirection::Row,
                align_items: AlignItems::Center,
                justify_content: JustifyContent::Center,
                border_radius: t.radius.pill(),
                background: t.intent.primary.solid_bg(),
                pointer_events: PointerEvents::None,
            }
        }

        slot digits {
            base(t) {
                color: t.intent.primary.solid_text(),
                // idealyst-lint-disable-next-line theme-only -- sized to the 16px pill, not to the type scale
                font_size: 11.0,
                font_weight: FontWeight::SemiBold,
                line_height: 16.0,
            }
        }
    }
}

stylesheet! {
    // The glyph's own box, so the dot has a corner to stand in.
    ToolbarGlyphSeat<idea_ui::IdeaThemeRef> {
        base(_t) {
            flex_direction: FlexDirection::Row,
            position: Position::Relative,
            flex_shrink: 0.0,
        }
    }
}

//! `List` / `ListItem` — a bordered, divided vertical list of rows.
//!
//! ```ignore
//! ui! {
//!     List {
//!         ListItem(label = "Profile", on_press = on_profile)
//!         ListItem(label = "Billing", on_press = on_billing, trailing = Some(badge))
//!         ListItem(label = "Sign out", on_press = on_signout)
//!     }
//! }
//! ```
//!
//! `List` draws the surrounding surface + border and inserts a hairline
//! divider between consecutive items (none before the first). Each
//! `ListItem` is a row with optional leading/trailing content; passing
//! `on_press` makes the whole row clickable with a hover highlight, and
//! on phones at least
//! [`MIN_TOUCH_TARGET_PX`](crate::touch::MIN_TOUCH_TARGET_PX) tall (the
//! kit's tap-target floor, [`crate::touch`]), its natural height from
//! `touch::touch_target_release()` up. A row without `on_press` keeps its
//! natural height at every width.

use std::rc::Rc;

use runtime_core::{
    component, component_styles, ui, AlignItems, ChildList, Color, Cursor, Element, FlexDirection,
    IdealystSchema, IntoElement, Length, Reactive, SlotRestyle, StateBits, StyleRules, TextAlign,
};

use crate::components::divider::DividerStyles;
use crate::theme::IdeaThemeRef;

// =============================================================================
// List
// =============================================================================

component_styles! {
    /// The styled sections of [`List`].
    pub List<IdeaThemeRef> {
        slot root {
            base(t) {
                flex_direction: FlexDirection::Column,
                background: t.color.surface(),
                border_top_width: 1.0,
                border_right_width: 1.0,
                border_bottom_width: 1.0,
                border_left_width: 1.0,
                border_top_color: t.color.border(),
                border_right_color: t.color.border(),
                border_bottom_color: t.color.border(),
                border_left_color: t.color.border(),
                border_top_left_radius: t.radius.lg(),
                border_top_right_radius: t.radius.lg(),
                border_bottom_left_radius: t.radius.lg(),
                border_bottom_right_radius: t.radius.lg(),
                overflow: runtime_core::Overflow::Hidden,
            }
        }
    }
}

// Reactive-by-default: only field is `children` (a LIST, auto-skipped);
// `#[props]` is a no-op here but kept for uniformity with the family.
#[runtime_core::props(styles = ListStyles)]
#[derive(IdealystSchema)]
pub struct ListProps {
    /// The rows (typically [`ListItem`]s); hairline dividers are
    /// inserted between consecutive rows.
    #[prop(example = ui! {
        ListItem(label = "Inbox")
        ListItem(label = "Starred")
        ListItem(label = "Archive")
    })]
    pub children: Vec<Element>,
}

impl Default for ListProps {
    fn default() -> Self {
        Self { children: Vec::new(), styles: Default::default() }
    }
}

/// Renders a bordered surface wrapping its rows, with a hairline
/// divider between each consecutive pair.
#[component(children)]
pub fn List(props: ListProps) -> Element {
    let mut items: Vec<Element> = Vec::with_capacity(props.children.len());
    for c in props.children {
        ChildList::append_to(c, &mut items);
    }

    // Interleave a hairline divider between consecutive rows.
    let mut kids: Vec<Element> = Vec::with_capacity(items.len() * 2);
    for (i, item) in items.into_iter().enumerate() {
        if i > 0 {
            kids.push(ui! { view(style = DividerStyles::root()) {} });
        }
        kids.push(item);
    }

    let root_style = ListStyles::root().overridden(props.styles.root.as_ref());
    ui! { view(style = root_style) { kids } }
}

// =============================================================================
// ListItem
// =============================================================================

component_styles! {
    /// The styled sections of [`ListItem`].
    pub ListItem<IdeaThemeRef> {
        /// The row. A pressable row (one with an `on_press`) is at least
        /// `MIN_TOUCH_TARGET_PX` tall on phones (`root_arms`).
        slot root {
            extend(root_arms)
            base(t) {
                flex_direction: FlexDirection::Row,
                align_items: AlignItems::Center,
                gap: t.spacing.sm(),
                padding_vertical: t.spacing.sm(),
                padding_horizontal: t.spacing.md(),
                background: Color("transparent".into()),
                color: t.color.text(),
                font_size: t.typography.body_size(),
                text_align: TextAlign::Left,
            }
            variant active {
                #[default]
                off(_t) {}
                on(t) { background: t.color.surface_alt() }
            }
            // A row with an `on_press` shows a pointer (the "anything pressable
            // shows a pointer" rule). A variant arm rather than a computed layer
            // so the rule premints — a constant closure defeats premint for the
            // whole sheet without expressing anything a variant can't.
            //
            // A plain row is no tap target, so it opts out of the phone
            // floor: an arm outranks the floor at every width.
            variant interactive {
                #[default]
                off(_t) { min_height: Length::Auto }
                on(_t) { cursor: Cursor::Pointer }
            }
            // The hover and focus wash live in `interactive_wash`: only a
            // row with an `on_press` shows them.
            transitions { background: 120ms EaseOut }
        }
        /// The row's label. Its own ink and type: native text takes none
        /// from the row around it.
        slot label {
            base(t) {
                color: t.color.text(),
                font_size: t.typography.body_size(),
            }
        }
    }
}

/// The root slot's `extend` hook: the pressable row's wash and its phone
/// tap target, [`touch_target_height`](crate::touch::touch_target_height)
/// (`MIN_TOUCH_TARGET_PX` tall through the `Sm` band, its natural height
/// from `touch::touch_target_release()` up). The height alone: a row spans
/// its list. The floor goes on the base and the plain row's
/// `interactive: off` arm takes it back off, because a breakpoint overlay
/// can't be scoped to an arm. An app restyle that gives every row a
/// `min_height` gives it to that arm too.
fn root_arms(s: &mut SlotRestyle<'_, ListItemStyles>) {
    interactive_wash(s);
    crate::touch::touch_target_height(s);
}

/// The row wash on hover and on focus, for a pressable row only: a plain
/// row is a `view`, and a hover state on it would wash a row that does
/// nothing when clicked. Compounds on `interactive: on` rather than
/// `state` blocks, which would apply to every row. Focus mirrors hover,
/// replacing the native macOS ring.
fn interactive_wash(s: &mut SlotRestyle<'_, ListItemStyles>) {
    for state in [StateBits::HOVERED, StateBits::FOCUSED] {
        s.compound((ListItemInteractive::On, state), |t| StyleRules {
            background: Some(t.color.surface_alt()),
            ..Default::default()
        });
    }
}

// Reactive-by-default: `#[props]` wraps the scalar `active` → `Reactive<bool>`
// (routes to the row style sink below). `label` is already reactive; the
// `on_press` handler and `leading`/`trailing` element slots auto-skip.
#[runtime_core::props(styles = ListItemStyles)]
#[derive(IdealystSchema)]
pub struct ListItemProps {
    /// Row label. `Reactive<String>` — static or live.
    #[prop(example = "Inbox")]
    pub label: Reactive<String>,
    /// When `Some`, the row is clickable (hover highlight + handler).
    pub on_press: Option<Rc<dyn Fn()>>,
    /// Optional leading element (icon, avatar).
    pub leading: Option<Element>,
    /// Optional trailing element (badge, chevron), pushed to the right.
    pub trailing: Option<Element>,
    /// Render the row in its highlighted/selected state. `Reactive<bool>` —
    /// static or live (signal/`rx!`); the row re-styles in place.
    pub active: bool,
    /// Optional robot/E2E test id, forwarded to the row — the pressable
    /// when `on_press` is set, the plain view otherwise. Inert outside a
    /// robot build.
    pub test_id: Option<&'static str>,
}

impl Default for ListItemProps {
    fn default() -> Self {
        Self {
            label: Reactive::Static(String::new()),
            on_press: None,
            leading: None,
            trailing: None,
            active: Reactive::Static(false),
            test_id: None,
            styles: Default::default(),
        }
    }
}

fn spacer() -> Element {
    runtime_core::view(Vec::new())
        .with_style(crate::components::spacer::SpacerStyles::root())
        .into_element()
}

/// A single list row: optional leading element, label, and a trailing
/// element pushed to the right edge. With `on_press` set the whole row
/// is tappable with a hover highlight.
#[component]
pub fn ListItem(props: ListItemProps) -> Element {
    let active = props.active.clone();

    let mut kids: Vec<Element> = Vec::with_capacity(4);
    if let Some(l) = props.leading {
        kids.push(l);
    }
    kids.push(
        runtime_core::text(props.label)
            .with_style(ListItemStyles::label().overridden(props.styles.label.as_ref()))
            .into_element(),
    );
    if let Some(tr) = props.trailing {
        kids.push(spacer());
        kids.push(tr);
    }

    // Clickable rows show a pointer (the "anything pressable shows a pointer"
    // rule); static rows don't. `on_press` is known at build time, so the
    // `interactive` arm is fixed per row; `active` may be live and re-styles
    // the row in place.
    let style = ListItemStyles::root()
        .set(active.map(ListItemActive::from))
        .set(ListItemInteractive::from(props.on_press.is_some()))
        .overridden(props.styles.root.as_ref());

    match props.on_press {
        Some(cb) => with_test_id!(runtime_core::pressable(kids, move || (cb)()), props.test_id)
            .with_style(style)
            .into_element(),
        None => with_test_id!(runtime_core::view(kids), props.test_id).with_style(style).into_element(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// LumiTask #3778: at 390 idea-ui-layout's `SidebarItem`, which is a
    /// pressable ListItem row, measured 34 px tall, under the 44 pt phone
    /// floor. A pressable row is floored through the `Sm` band (height
    /// alone, active or not) and released at `Md`; a plain row is no tap
    /// target and keeps its natural height at every width.
    #[test]
    fn regression_3778_pressable_list_rows_meet_the_touch_floor_on_phones_only() {
        use crate::touch::MIN_TOUCH_TARGET_PX;
        use runtime_core::{resolve_style, Length, StyleApplication};
        fn at(app: &StyleApplication, overlays: &[&'static str]) -> Rc<StyleRules> {
            resolve_style(&overlays.iter().fold(app.clone(), |a, axis| a.with(*axis, "on")))
        }
        let min_h = |r: &StyleRules| r.min_height.as_ref().map(|t| t.resolve());
        with_test_world(|| {
            install();
            let floor = Some(Length::Px(MIN_TOUCH_TARGET_PX));
            for active in [ListItemActive::Off, ListItemActive::On] {
                let pressable = ListItemStyles::root().set(ListItemInteractive::On).set(active).into_style_application();
                for phone in [&[][..], &["__bp_sm"]] {
                    let rules = at(&pressable, phone);
                    assert_eq!(min_h(&rules), floor, "pressable {active:?} at {phone:?}");
                    assert_eq!(rules.min_width, None, "the height alone: a row spans its list");
                }
                assert_eq!(min_h(&at(&pressable, &["__bp_sm", "__bp_md"])), Some(Length::Auto), "released at Md");
                let plain = ListItemStyles::root().set(active).into_style_application();
                for overlays in [&[][..], &["__bp_sm"], &["__bp_sm", "__bp_md"]] {
                    assert_eq!(min_h(&at(&plain, overlays)), Some(Length::Auto), "plain {active:?} at {overlays:?}");
                }
            }
        });
    }

    /// Regression: the label was a bare `text` relying on the row's ink and
    /// type, which native text does not inherit (system black on a dark
    /// theme). It wears the `label` slot.
    #[test]
    fn regression_list_item_label_carries_its_own_ink() {
        with_test_world(|| {
            install();
            crate::test_support::assert_text_carries_ink(ListItem(ListItemProps {
                label: Reactive::Static("Row".to_string()),
                ..Default::default()
            }));
        });
    }
    use crate::test_support::{classify, P};
    use idea_theme::testing::with_test_world;
    use runtime_core::Cursor;

    fn install() {
        use idea_theme::theme::{install_idea_theme, light_theme};
        install_idea_theme(light_theme());
    }

    /// The pointer cursor on a pressable row rides the sheet's `interactive`
    /// variant (not a `with_computed` layer) so the rule premints. Pins the
    /// observable behavior: pressable rows get a pointer, plain rows keep
    /// the default.
    #[test]
    fn regression_pressable_list_item_keeps_pointer_cursor() {
        with_test_world(|| {
            install();
            let el = ListItem(ListItemProps {
                label: Reactive::Static("Row".to_string()),
                on_press: Some(std::rc::Rc::new(|| {})),
                ..Default::default()
            });
            let style = match classify(el) {
                P::Pressable { style, .. } => style.expect("pressable row carries a style"),
                _ => panic!("a row with on_press builds a pressable"),
            };
            assert_eq!(style.resolve().cursor, Some(Cursor::Pointer));
        });
    }

    /// The row's resolved style with `state` on.
    fn with_state(el: Element, state: &str) -> runtime_core::StyleRules {
        let style = match classify(el) {
            P::Pressable { style, .. } | P::View { style, .. } => style.expect("row carries a style"),
            _ => panic!("a row builds a pressable or a view"),
        };
        let app = match style {
            crate::test_support::TStyle::App(app) => app,
            crate::test_support::TStyle::AppFn(f) => f(),
            _ => panic!("the row is styled by its sheet"),
        };
        (*runtime_core::resolve_style(&app.with(format!("__state_{state}"), "on"))).clone()
    }

    fn row(pressable: bool) -> Element {
        ListItem(ListItemProps {
            label: Reactive::Static("Row".to_string()),
            on_press: pressable.then(|| std::rc::Rc::new(|| {}) as std::rc::Rc<dyn Fn()>),
            ..Default::default()
        })
    }

    /// Regression (CrewForge, idealyst #477): a row with no `on_press`
    /// washed on hover and on focus like a clickable one, so a static row
    /// looked pressable. Only a pressable row shows the wash.
    #[test]
    fn regression_list_item_without_on_press_has_no_hover_wash() {
        with_test_world(|| {
            install();
            let rest = with_state(row(false), "none").background;
            for state in ["hovered", "focused"] {
                assert_eq!(with_state(row(false), state).background, rest, "a plain row ignores {state}");
                assert_ne!(with_state(row(true), state).background, rest, "a pressable row washes on {state}");
            }
        });
    }

    #[test]
    fn regression_inert_list_item_has_no_pointer_cursor() {
        with_test_world(|| {
            install();
            let el = ListItem(ListItemProps {
                label: Reactive::Static("Row".to_string()),
                ..Default::default()
            });
            let style = match classify(el) {
                P::View { style, .. } => style.expect("row carries a style"),
                _ => panic!("a row without on_press builds a view"),
            };
            assert_ne!(style.resolve().cursor, Some(Cursor::Pointer));
        });
    }
}

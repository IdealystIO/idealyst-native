//! `Breadcrumbs` — a horizontal trail of navigational links ending in
//! the current page.
//!
//! ```ignore
//! ui! {
//!     Breadcrumbs(items = vec![
//!         Crumb::linked("Home", Rc::new(move || go_home())),
//!         Crumb::linked("Library", Rc::new(move || go_library())),
//!         Crumb::new("Settings"), // last = current, not clickable
//!     ])
//! }
//! ```
//!
//! The last crumb renders as the current page (bold, no link);
//! every earlier crumb with an `on_press` is clickable.
//!
//! When the trail is what names the page (no title row under it), give
//! the current crumb the heading role so screen readers and locators
//! find the page's heading there: `current_role = Some(Role::Header)`.

use std::rc::Rc;

use runtime_core::{
    component, component_styles, icon, ui, AlignItems, Color, Cursor, Element, FlexDirection, FontWeight,
    IconData, IdealystSchema, IntoElement, Length, LiveValue, Reactive, Role, StyleRules, Tokenized, signal,
};

use crate::theme::IdeaThemeRef;
use idea_theme::tokens;

component_styles! {
    /// The styled sections of [`Breadcrumbs`].
    pub Breadcrumbs<IdeaThemeRef> {
        slot row {
            base(t) {
                flex_direction: FlexDirection::Row,
                align_items: AlignItems::Center,
                gap: t.spacing.xs(),
            }
        }

        slot crumb {
            base(t) {
                color: t.color.text_muted(),
                font_size: t.typography.body_sm_size(),
                background: Color("transparent".into()),
                padding_vertical: 0.0,
                padding_horizontal: t.spacing.xs(),
                border_radius: t.radius.sm(),
            }
            variant current {
                #[default]
                off(_t) {}
                on(t) {
                    color: t.color.text(),
                    font_weight: FontWeight::SemiBold,
                }
            }
            // A linked (non-current) crumb shows a pointer. An axis arm rather
            // than a computed layer so the rule premints.
            variant interactive {
                #[default]
                off(_t) {}
                on(_t) { cursor: Cursor::Pointer }
            }
            state hovered(t) { color: t.color.text() }
            // Focus mirrors hover (text brighten) — replaces the native macOS ring.
            state focused(t) { color: t.color.text() }
            transitions { color: 120ms EaseOut }
        }

        /// A linked crumb's label — the `crumb` slot's ink and type, which
        /// native text does not take from the pressable around it. `lit`
        /// follows the pressable's hover and focus, the brighten the `crumb`
        /// states give a plain crumb.
        slot crumb_label {
            base(t) {
                color: t.color.text_muted(),
                font_size: t.typography.body_sm_size(),
            }
            variant lit {
                #[default]
                off(_t) {}
                on(t) { color: t.color.text() }
            }
            transitions { color: 120ms EaseOut }
        }

        slot separator {
            base(t) {
                color: t.color.text_muted(),
                font_size: t.typography.body_sm_size(),
            }
        }
    }
}

/// Pixel size of an icon separator — matches the crumb text's `body-sm`
/// line so the glyph sits on the same baseline as the labels.
const SEPARATOR_ICON_PX: f32 = 14.0;

/// One crumb. `Crumb::new(label)` is a plain (non-clickable) crumb;
/// `Crumb::linked(label, on_press)` is clickable.
#[derive(Clone, IdealystSchema, runtime_core::Remote)]
pub struct Crumb {
    /// Crumb text. `LiveValue<String>` — static or live (signal/`rx!`).
    pub label: LiveValue<String>,
    /// When `Some` (and not the last crumb), the crumb is a clickable
    /// link firing this handler.
    pub on_press: Option<Rc<dyn Fn()>>,
}

impl Crumb {
    pub fn new(label: impl Into<LiveValue<String>>) -> Self {
        Self { label: label.into(), on_press: None }
    }
    pub fn linked(label: impl Into<LiveValue<String>>, on_press: Rc<dyn Fn()>) -> Self {
        Self { label: label.into(), on_press: Some(on_press) }
    }
}

/// A design model and `idealyst docs` edit a crumb in a trail as its label,
/// whether it links back, and the handler a linked crumb runs (`on_press`:
/// the model's handler in a live design, a no-op in a preview). Compiled
/// only in a previews build.
#[runtime_core::prop_control]
impl runtime_core::previews::PropControl for Crumb {
    fn control() -> runtime_core::previews::Control {
        use runtime_core::previews::Control;
        Control::Group(vec![
            ("label".to_string(), Control::Text),
            ("linked".to_string(), Control::Bool),
            ("on_press".to_string(), Control::Handler),
        ])
    }
    fn to_value(&self) -> runtime_core::previews::ControlValue {
        use runtime_core::previews::ControlValue;
        ControlValue::Group(vec![
            ControlValue::Text(self.label.get_untracked()),
            ControlValue::Bool(self.on_press.is_some()),
            ControlValue::Handler,
        ])
    }
    fn from_value(value: &runtime_core::previews::ControlValue) -> Option<Self> {
        use runtime_core::previews::{ControlValue, PropControl};
        let ControlValue::Group(parts) = value else { return None };
        let [ControlValue::Text(label), ControlValue::Bool(linked), on_press] = parts.as_slice() else { return None };
        Some(if *linked {
            Crumb::linked(label.clone(), <Rc<dyn Fn()> as PropControl>::from_value(on_press)?)
        } else {
            Crumb::new(label.clone())
        })
    }
    fn code(&self) -> Option<String> {
        let label = self.label.get_untracked();
        Some(match self.on_press {
            Some(_) => format!("Crumb::linked({label:?}, Rc::new(|| {{}}))"),
            None => format!("Crumb::new({label:?})"),
        })
    }
    fn imports(value: &runtime_core::previews::ControlValue) -> Vec<String> {
        let mut paths = vec![concat!(module_path!(), "::Crumb").to_string()];
        if matches!(value, runtime_core::previews::ControlValue::Group(parts) if parts.get(1) == Some(&runtime_core::previews::ControlValue::Bool(true))) {
            paths.push("std::rc::Rc".to_string());
        }
        paths
    }
}

// Reactive-by-default: `#[props]` wraps the scalar `separator`/`separator_icon`
// → `Reactive<…>`; `items` (a `Vec<Crumb>`) is auto-skipped (collections aren't
// sink-consumed — the trail drives the imperative child build). `Crumb.label`
// is already reactive and routes live to its `text()` sink. The separator props
// are snapshotted at build (they drive the imperative separator structure — see
// the TODO in the body).
#[runtime_core::props(styles = BreadcrumbsStyles)]
#[derive(IdealystSchema)]
pub struct BreadcrumbsProps {
    /// Robot id for the surface and its work. Parts use the same id with a suffix.
    #[prop(static)]
    pub test_id: Option<&'static str>,
    /// The trail, root-first. The last item renders as the current page
    /// (emphasized, not clickable).
    #[prop(example = vec![
        Crumb::linked("Home", Rc::new(|| {})),
        Crumb::linked("Components", Rc::new(|| {})),
        Crumb::new("Breadcrumbs"),
    ])]
    pub items: Vec<Crumb>,
    /// Separator glyph between crumbs. Default `/`. Ignored when
    /// [`separator_icon`](Self::separator_icon) is `Some`.
    pub separator: String,
    /// Optional icon separator (e.g. `icons_lucide::CHEVRON_RIGHT`). When
    /// `Some`, an icon is drawn between crumbs instead of the text glyph;
    /// `None` falls back to the [`separator`](Self::separator) string — so
    /// both forms are supported.
    pub separator_icon: Option<IconData>,
    /// Accessibility role of the current (last) crumb. Default `None`:
    /// plain text. `Some(Role::Header)` makes it the page's heading, for
    /// a page whose title is the trail itself.
    pub current_role: Option<Role>,
}

impl Default for BreadcrumbsProps {
    fn default() -> Self {
        Self {
            test_id: None,
            items: Vec::new(),
            separator: Reactive::Static("/".to_string()),
            separator_icon: Reactive::Static(None),
            current_role: Reactive::Static(None),
            styles: Default::default(),
        }
    }
}


/// Renders a horizontal trail of crumbs joined by `separator`. Earlier
/// linked crumbs are clickable; the last crumb is the current page.
#[component]
pub fn Breadcrumbs(props: BreadcrumbsProps) -> Element {
    let n = props.items.len();
    // TODO(reactive-sweep): route `separator`/`separator_icon` reactively. They
    // drive the imperative separator STRUCTURE woven between crumbs (a text
    // glyph vs an icon element), which a live signal can't swap in place
    // without a `switch`/`when` per separator. Snapshotted at build; a live
    // separator won't update. (`Crumb.label` is already routed live to `text()`
    // below.)
    let sep = props.separator.get();
    let sep_icon = props.separator_icon.get();
    // Snapshotted at build, like Typography's `a11y_role`.
    let current_role = props.current_role.get();

    let mut kids: Vec<Element> = Vec::with_capacity(n * 2);
    for (i, crumb) in props.items.into_iter().enumerate() {
        let is_current = i + 1 == n;
        let item: Element = match crumb.on_press {
            // A clickable crumb: pressable + a pointer cursor so it reads as
            // interactive (the current/last crumb and plain crumbs stay
            // default-cursor text).
            Some(cb) if !is_current => {
                let (hovered, focused) = (signal(false), signal(false));
                let label = runtime_core::text(crumb.label)
                    .with_style(
                        BreadcrumbsStyles::crumb_label()
                            .set(Reactive::Dynamic(Rc::new(move || {
                                BreadcrumbsLit::from(hovered.get() || focused.get())
                            })))
                            .overridden(props.styles.crumb_label.as_ref()),
                    )
                    .into_element();
                runtime_core::pressable(vec![label], move || (cb)())
                    .with_style(
                        BreadcrumbsStyles::crumb()
                            .set(BreadcrumbsInteractive::On)
                            .overridden(props.styles.crumb.as_ref()),
                    )
                    .on_hover(move |on| hovered.set(on))
                    .on_focus(move |on| focused.set(on))
                    .into_element()
            }
            _ => {
                let label = runtime_core::text(crumb.label).with_style(
                    BreadcrumbsStyles::crumb()
                        .set(BreadcrumbsCurrent::from(is_current))
                        .overridden(props.styles.crumb.as_ref()),
                );
                match current_role {
                    Some(role) if is_current => label.a11y_role(role).into_element(),
                    _ => label.into_element(),
                }
            }
        };
        kids.push(item);
        if !is_current {
            // Icon separator when provided, else the text glyph — both forms
            // are supported. The icon is tinted muted to match the glyph.
            // Both are hidden from assistive tech, which would read "slash"
            // between two crumbs.
            let sep_el = match sep_icon {
                Some(data) => icon(data)
                    .with_style(BreadcrumbsStyles::separator().overridden(props.styles.separator.as_ref()).inline(
                        StyleRules {
                            width: Some(Tokenized::Literal(Length::Px(SEPARATOR_ICON_PX))),
                            height: Some(Tokenized::Literal(Length::Px(SEPARATOR_ICON_PX))),
                            ..Default::default()
                        },
                    ))
                    .color(|| {
                        tokens().color.text_muted().resolve()
                    })
                    .a11y_hidden(true)
                    .into_element(),
                None => runtime_core::text(sep.clone())
                    .with_style(BreadcrumbsStyles::separator().overridden(props.styles.separator.as_ref()))
                    .a11y_hidden(true)
                    .into_element(),
            };
            kids.push(sep_el);
        }
    }

    let row_style = BreadcrumbsStyles::row().overridden(props.styles.row.as_ref());
    crate::testing::tag(ui! { view(style = row_style) { kids } }, props.test_id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use idea_theme::testing::with_test_world;
    use idea_theme::theme::{install_idea_theme, light_theme};

    /// Regression: a linked crumb's label was a bare `text` inside the crumb
    /// pressable, relying on its ink and type, which native text does not
    /// inherit. It wears `crumb_label`; the current crumb and separators
    /// already carried their own.
    #[test]
    fn regression_linked_crumb_label_carries_its_own_ink() {
        with_test_world(|| {
            install_idea_theme(light_theme());
            crate::test_support::assert_text_carries_ink(Breadcrumbs(BreadcrumbsProps {
                items: vec![Crumb::linked("Home", Rc::new(|| {})), Crumb::new("Here")],
                ..Default::default()
            }));
        });
    }

    /// The roles of every text node in the trail, in order.
    fn text_roles(el: Element) -> Vec<(String, Option<Role>)> {
        use crate::test_support::{classify, P};
        fn walk(el: Element, out: &mut Vec<(String, Option<Role>)>) {
            match classify(el) {
                P::Text { text, accessibility, .. } => out.push((text.unwrap_or_default(), accessibility.role)),
                P::View { children, .. } | P::Pressable { children, .. } => {
                    for c in children {
                        walk(c, out);
                    }
                }
                _ => {}
            }
        }
        let mut out = Vec::new();
        walk(el, &mut out);
        out
    }

    /// Regression (CrewForge): with the trail naming the page, the page
    /// had no heading at all: neither `Crumb` nor the props could give the
    /// current crumb a role, so an app drew its own trail to get one.
    #[test]
    fn regression_current_crumb_can_be_the_page_heading() {
        with_test_world(|| {
            install_idea_theme(light_theme());
            let items = || vec![Crumb::linked("Projects", Rc::new(|| {})), Crumb::new("Copper Creek Mine")];
            let roles = text_roles(Breadcrumbs(BreadcrumbsProps {
                items: items(),
                current_role: Reactive::Static(Some(Role::Header)),
                ..Default::default()
            }));
            assert_eq!(
                roles,
                vec![
                    ("Projects".to_string(), None),
                    ("/".to_string(), None),
                    ("Copper Creek Mine".to_string(), Some(Role::Header)),
                ],
                "only the current crumb takes the role"
            );
            let plain = text_roles(Breadcrumbs(BreadcrumbsProps { items: items(), ..Default::default() }));
            assert!(plain.iter().all(|(_, r)| r.is_none()), "no role unless asked: {plain:?}");
        });
    }

    /// Regression (#4395): the separator is decoration, which a screen reader
    /// read out between crumbs.
    #[test]
    fn regression_4395_the_separator_is_hidden_from_assistive_tech() {
        use crate::test_support::{classify, P};
        with_test_world(|| {
            install_idea_theme(light_theme());
            let items = vec![Crumb::linked("Projects", Rc::new(|| {})), Crumb::new("Copper Creek Mine")];
            let trail = classify(Breadcrumbs(BreadcrumbsProps { items, ..Default::default() }));
            let hidden: Vec<(String, bool)> = trail
                .children()
                .into_iter()
                .filter_map(|c| match classify(c) {
                    P::Text { text, accessibility, .. } => Some((text.unwrap_or_default(), accessibility.hidden)),
                    _ => None,
                })
                .collect();
            assert_eq!(hidden, vec![("/".to_string(), true), ("Copper Creek Mine".to_string(), false)]);
        });
    }
}

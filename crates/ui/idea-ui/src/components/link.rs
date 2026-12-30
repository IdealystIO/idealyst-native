//! `Link` — a styled link: to a URL, or to an in-app action.
//!
//! ```ignore
//! ui! { Link(label = "Read the docs", url = "https://example.com/docs") }
//! ui! { Link(label = "Show 1 archived", on_press = Some(show_archived)) }
//! ```
//!
//! `ui!` routes the PascalCase `Link` tag to this component; the
//! lowercase `link` tag is the framework's in-app routing primitive.
//!
//! With a `url`, Link wraps the framework's `external_link` primitive: on
//! web a real `<a href>`, on native the platform URL opener. `target`
//! picks the tab on web: by default an `http(s)` URL opens a new tab and a
//! `mailto:` / `tel:` / `sms:` stays in this one.
//!
//! ```ignore
//! ui! { Link(label = "Brochure (PDF)", url = "/brochure.pdf", target = LinkTarget::SameWindow) }
//! ```
//!
//! With `on_press`, Link is an in-app ACTION drawn as link text
//! (underlined, in the text color): it runs the callback and goes nowhere.
//! It is a `pressable` — a button to assistive tech (an action is not
//! navigation, so it must not announce as a link or offer "open in new
//! tab"), Tab-focusable and activated by Enter / Space on web, a native
//! press target elsewhere. `on_press` wins over `url` when both are set.
//!
//! For *in-app* route navigation, use the framework's
//! `link(&route, params, children)` primitive directly — that needs a typed
//! `Route`, which is app-specific and out of scope for a generic UI
//! component.

use std::rc::Rc;

use runtime_core::{component, component_styles, ui, Cursor, Element, FontWeight, LinkTarget};

use crate::theme::IdeaThemeRef;

component_styles! {
    /// The styled sections of [`Link`].
    pub Link<IdeaThemeRef> {
        /// The link text.
        slot text {
            base(t) {
                color: t.intent.primary.fg(),
                font_size: t.typography.body_size(),
                font_weight: FontWeight::Medium,
                // Web gets this free from the UA stylesheet (`a[href]` is
                // `cursor: pointer`); no native backend has an equivalent, and
                // the framework imposes no default cursor on any primitive. So
                // without declaring it the SAME author code shows a hand on web
                // and an arrow everywhere else — the divergence CLAUDE.md §7
                // exists to prevent. Declaring it in the sheet converges them
                // and stays overridable.
                cursor: Cursor::Pointer,
            }
            /// `on`: an in-app action (`on_press`) — underlined text in
            /// the body text color, so it reads as a link inside prose
            /// without the URL link's accent.
            variant action {
                #[default]
                off(_t) {}
                on(t) {
                    color: t.color.text(),
                    underline: true,
                }
            }
            state hovered(t) { color: t.intent.primary.solid_bg() }
            // Focus mirrors hover (color brighten) — an inline text link takes a
            // text affordance, not a box ring. Replaces the native macOS ring.
            state focused(t) { color: t.intent.primary.solid_bg() }
            transitions { color: 120ms EaseOut }
        }

        /// The pressable around an action link's text: no chrome, a
        /// pointer, and a soft tint while keyboard-focused. The focus is on
        /// this node, not on the text inside it, so the text slot's
        /// `focused` state never fires for an action link; a tint (not a
        /// border) marks it without shifting the text off the line.
        slot action {
            base(t) {
                cursor: Cursor::Pointer,
                border_radius: t.radius.sm(),
                background: runtime_core::Color("transparent".into()),
            }
            state focused(t) { background: t.intent.primary.soft_bg() }
            transitions { background: 120ms EaseOut }
        }
    }
}

/// Renders a styled link: the label text wrapped in the framework's
/// `external_link` primitive (a real `<a>` on web, the platform URL opener
/// on native), or — with `on_press` — in a `pressable` that runs the action.
#[component(declarative)]
pub fn Link(
    /// Link text. `Reactive<String>` — static or live.
    #[prop(example = "Read the docs")]
    label: String,
    /// Destination URL (`https:`, `mailto:`, `tel:`, …). Ignored when
    /// `on_press` is set.
    #[prop(example = "https://example.com")]
    url: String,
    /// Makes the link an in-app action: pressing it (click, tap, Enter /
    /// Space) runs this instead of opening a URL. It renders as a button
    /// to assistive tech, named by `label`. Default `None` (a URL link).
    on_press: Option<Rc<dyn Fn()>>,
    /// Where a `url` link opens on web: `Auto` (default) opens an
    /// `http(s)` URL in a new tab and keeps `mailto:` / `tel:` / `sms:` in
    /// this one; `SameWindow` or `NewTab` choose for every URL. Server
    /// rendering writes the same. Native ignores it. Read once, at mount.
    #[prop(static)]
    target: LinkTarget,
    /// Optional robot/E2E test id, forwarded to the interactive node (the
    /// `<a>` or the action's pressable). Inert outside a robot build.
    #[prop(static)]
    test_id: Option<&'static str>,
    /// Per-instance slot overrides — one optional override per slot of [`LinkStyles`], layered over that slot's style on this element (after the theme, every restyle and every state).
    #[prop(static)]
    styles: LinkSlotStyles,
) -> Element {
    // A live `label` or `url` is written into the same nodes. The action's
    // accessible name follows its label.
    ui! {
        if let Some(press) = on_press {
            pressable(
                on_click = press,
                a11y_label = label,
                style = LinkStyles::action().overridden(styles.action.as_ref()),
                test_id = test_id,
            ) {
                text(style = LinkStyles::text().set(LinkAction::On).overridden(styles.text.as_ref())) { label }
            }
        } else {
            link(external = url, target = target, test_id = test_id) {
                text(style = LinkStyles::text().set(LinkAction::Off).overridden(styles.text.as_ref())) { label }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{classify, P};
    use idea_theme::testing::with_test_world;
    use runtime_core::{resolve_style, Cursor, IntoElement, Reactive};
    use std::cell::Cell;

    fn theme() {
        idea_theme::theme::install_idea_theme(idea_theme::theme::light_theme());
    }

    fn action(label: Reactive<String>, on_press: Rc<dyn Fn()>) -> Element {
        let on_press = Some(on_press);
        ui! { Link(label = label, on_press = on_press) }
    }

    /// CrewForge's ask: a link that runs an in-app action ("Show 1
    /// archived") instead of opening a URL. It is a pressable — a button to
    /// assistive tech, keyboard-activated on web — named by its label, and
    /// pressing it runs `on_press`.
    #[test]
    fn on_press_link_is_a_named_pressable_that_runs_the_action() {
        with_test_world(|| {
            theme();
            let pressed = Rc::new(Cell::new(0));
            let count = pressed.clone();
            let props = action(Reactive::Static("Show 1 archived".into()), Rc::new(move || count.set(count.get() + 1)));
            match classify(props) {
                P::Pressable { on_click, accessibility, children, .. } => {
                    assert_eq!(accessibility.label.as_deref(), Some("Show 1 archived"));
                    assert_eq!(accessibility.role, None, "the pressable's own (button) role, not a link role");
                    assert!(matches!(classify(children.into_iter().next().unwrap()), P::Text { .. }));
                    on_click();
                    assert_eq!(pressed.get(), 1, "pressing the link runs on_press");
                }
                _ => panic!("an on_press Link renders a pressable"),
            }
        });
    }

    /// A live label names the action too, and the name follows it: the
    /// mounted half is `tests/declarative_snapshots.rs`' `link_live`.
    #[test]
    fn on_press_link_with_a_live_label_is_named_by_it() {
        with_test_world(|| {
            theme();
            let n = runtime_core::signal(1);
            let props = action(runtime_core::rx!(format!("Show {} archived", n.get())).into(), Rc::new(|| {}));
            match classify(props) {
                P::Pressable { accessibility, .. } => {
                    assert_eq!(accessibility.label.as_deref(), Some("Show 1 archived"))
                }
                _ => panic!("an on_press Link renders a pressable"),
            }
        });
    }

    /// A `url` link is still the `external_link` primitive (not a
    /// pressable), and its text keeps the accent look; the action link's
    /// text is underlined in the body text color.
    #[test]
    fn url_link_keeps_external_link_and_action_text_is_underlined() {
        with_test_world(|| {
            theme();
            let url = ui! { Link(label = "Docs", url = "https://example.com") };
            assert!(
                !matches!(classify(url), P::Pressable { .. }),
                "a url Link stays the external_link primitive"
            );
            let url_text = resolve_style(&LinkStyles::text().into_style_application());
            assert_eq!(url_text.underline, None);
            assert_eq!(url_text.color.as_ref().and_then(|c| c.name()), Some("intent-primary-fg"));

            let props = action(Reactive::Static("Undo".into()), Rc::new(|| {}));
            let P::Pressable { children, .. } = classify(props) else { panic!("pressable") };
            let text = match classify(children.into_iter().next().unwrap()) {
                P::Text { style, .. } => style.expect("styled text").resolve(),
                _ => panic!("the label is a text node"),
            };
            assert_eq!(text.underline, Some(true));
            assert_eq!(text.color.as_ref().and_then(|c| c.name()), Some("color-text"));
            assert_eq!(text.cursor, Some(Cursor::Pointer));
        });
    }

    /// A link must show the pointer affordance on EVERY backend.
    ///
    /// Web gets it free from the UA stylesheet (`a[href]` is
    /// `cursor: pointer`); no native backend has an equivalent, and the
    /// framework deliberately imposes no default cursor on any primitive.
    /// So an undeclared cursor here means identical author code renders a
    /// hand on web and a plain arrow on GTK/AppKit — exactly the
    /// cross-platform divergence CLAUDE.md §7 forbids, and exactly how it
    /// was reported ("cursor changes don't work" on Linux, while the same
    /// docs site looked right in a browser).
    #[test]
    fn regression_link_declares_the_pointer_cursor_for_native_backends() {
        with_test_world(|| {
            theme();
            let rules = resolve_style(&LinkStyles::text().into_style_application());
            assert_eq!(
                rules.cursor,
                Some(Cursor::Pointer),
                "the link text slot must declare `cursor: Pointer`. Web would still look \
                 correct without it (the UA gives `<a href>` a hand), which is \
                 what let this hide — native backends show an arrow.",
            );
        });
    }
}

//! What `AccessibilityProps` write to an `android.view.View`.
//!
//! [`A11yWrites::of`] resolves the props to the value each View setter
//! receives; `imp::a11y` performs the writes. Every value is written on an
//! update, so a cleared prop clears the view. A view being created needs no
//! write that leaves it as a fresh view already is
//! ([`A11yWrites::is_fresh_state`]): most views carry no accessibility
//! props at all, and the seven setters, each a JNI call, were most of the
//! cost of creating a label.
//!
//! Un-gated so the tests run on the host.

use runtime_shared::accessibility::{AccessibilityProps, AccessibilityTraits, CheckedState, LiveRegionPriority, Role};

/// `View.IMPORTANT_FOR_ACCESSIBILITY_AUTO` — let the platform decide.
/// We use this as the "no override" baseline so the platform's
/// heuristic for unlabelled containers (drop them from the tree)
/// continues to work.
pub(crate) const IMPORTANT_AUTO: i32 = 0;
/// `View.IMPORTANT_FOR_ACCESSIBILITY_YES` — force TalkBack focus
/// regardless of subtree content. We flip to this when the author
/// supplied a `label`, when the resolved role implies a focusable
/// element (Button, Link, Slider, …), and on every `text`.
pub(crate) const IMPORTANT_YES: i32 = 1;
/// `View.IMPORTANT_FOR_ACCESSIBILITY_NO_HIDE_DESCENDANTS` — drop this
/// element AND every descendant from the a11y tree. The
/// "hide an entire subtree" semantics matches iOS
/// `accessibilityElementsHidden` and web `aria-hidden="true"`.
pub(crate) const IMPORTANT_NO_HIDE_DESCENDANTS: i32 = 4;

/// `View.ACCESSIBILITY_LIVE_REGION_NONE` (0) / `POLITE` (1) / `ASSERTIVE` (2).
/// Documented in the public Android SDK; the integer values are
/// stable across releases.
pub(crate) const LIVE_REGION_NONE: i32 = 0;
pub(crate) const LIVE_REGION_POLITE: i32 = 1;
pub(crate) const LIVE_REGION_ASSERTIVE: i32 = 2;

/// The two layers that disable a view, as bits of the mask `imp::a11y`
/// keeps on the view: the author's `disabled` (`set_disabled`) and the
/// `DISABLED` accessibility trait.
pub(crate) const HOLD_AUTHOR: i32 = 1;
pub(crate) const HOLD_A11Y: i32 = 2;

/// `source` starts or stops disabling a view held by `holds`: the new mask,
/// and the `setEnabled` value to write (`None` writes nothing).
///
/// The view is enabled only when neither layer holds it, so dropping the
/// trait never undoes `set_disabled`, and `set_disabled(false)` leaves a view
/// the trait still disables as it is. A trait that never disabled the view
/// writes nothing, so it can't re-enable one disabled by anything else.
pub(crate) fn hold_enabled(holds: i32, source: i32, disabled: bool) -> (i32, Option<bool>) {
    let next = if disabled { holds | source } else { holds & !source };
    if source == HOLD_A11Y && !disabled && holds & HOLD_A11Y == 0 {
        return (next, None);
    }
    (next, Some(next == 0))
}

/// The value each accessibility setter receives for one view.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct A11yWrites {
    /// `setContentDescription`; `None` clears it.
    pub(crate) content_description: Option<String>,
    /// `setTooltipText` (API 26+); `None` clears it.
    pub(crate) tooltip: Option<String>,
    /// `setAccessibilityPaneTitle` (API 28+), the identifier; `None`
    /// clears it.
    pub(crate) pane_title: Option<String>,
    /// `setImportantForAccessibility`.
    pub(crate) important: i32,
    /// `setAccessibilityLiveRegion`.
    pub(crate) live_region: i32,
    /// `setAccessibilityHeading` (API 28+).
    pub(crate) heading: bool,
    /// `setSelected`.
    pub(crate) selected: bool,
    /// The `DISABLED` trait, applied through [`hold_enabled`].
    pub(crate) disabled: bool,
}

/// The importance a primitive's own view starts with, and returns to when no
/// prop decides it. A `text` is important, as a `TextView` is: Android drops
/// an unimportant view from the tree TalkBack gets, so its text could not be
/// reached, nor read as part of the pressable around it (#4395, #4341). Its
/// views (`RustLabel`, `RustSelectableText`) are constructed that way, so
/// creating a text still writes nothing.
///
/// By the primitive's role and not the author's: a `text` given another role
/// is still a text.
fn base_importance(inferred_role: Option<Role>) -> i32 {
    if inferred_role == Some(Role::Text) {
        IMPORTANT_YES
    } else {
        IMPORTANT_AUTO
    }
}

impl A11yWrites {
    /// Resolve `props` for a view whose primitive's default role is
    /// `inferred_role`. An explicit `props.role` wins.
    pub(crate) fn of(props: &AccessibilityProps, inferred_role: Option<Role>) -> Self {
        let role = props.role.or(inferred_role);
        // A labelled overlay (a dialog) keeps its content readable: a
        // `contentDescription` on it would be all TalkBack reads, so its
        // label is the pane title instead.
        let names_container = role.is_some_and(Role::labels_a_container);
        let content_description = if names_container { None } else { compose_label(props) };
        // An `icon` or `image` with nothing to say is decoration: in the
        // tree, TalkBack reads it as "Unlabelled" after the text beside it.
        // One the author gave the image role stays, as asked.
        let decoration = props.role.is_none()
            && inferred_role == Some(Role::Image)
            && content_description.is_none()
            && props.hint.is_none();
        // Important-for-accessibility: hidden > labelled/role-forced > the
        // primitive's own.
        let important = if props.hidden {
            IMPORTANT_NO_HIDE_DESCENDANTS
        } else if (props.label.is_some() && !names_container)
            || (role.is_some_and(role_forces_focus) && !decoration)
        {
            IMPORTANT_YES
        } else {
            base_importance(inferred_role)
        };
        let live_region = match props.live_region {
            Some(LiveRegionPriority::Polite) => LIVE_REGION_POLITE,
            Some(LiveRegionPriority::Assertive) => LIVE_REGION_ASSERTIVE,
            // UPDATES_FREQUENTLY acts as an implicit `polite` live region
            // when no explicit `live_region` is set — matches the web
            // backend's behavior.
            None if props.traits.contains(AccessibilityTraits::UPDATES_FREQUENTLY) => {
                LIVE_REGION_POLITE
            }
            None => LIVE_REGION_NONE,
        };
        Self {
            content_description,
            tooltip: props.hint.clone(),
            pane_title: if names_container { props.label.clone() } else { props.identifier.clone() },
            important,
            live_region,
            heading: matches!(role, Some(Role::Header)),
            // Android has no "current" attribute. Its own navigation marks
            // the open destination selected (a BottomNavigationView item, a
            // NavigationView row), which TalkBack reads as "selected".
            selected: props
                .traits
                .intersects(AccessibilityTraits::SELECTED | AccessibilityTraits::CURRENT),
            disabled: props.traits.contains(AccessibilityTraits::DISABLED),
        }
    }

    /// True when every write leaves the newly constructed view of a
    /// primitive as it is: no description, tooltip or pane title, the
    /// primitive's own importance ([`base_importance`]), no live region, not
    /// a heading, not selected, enabled. Not every widget constructs with
    /// those (a `RecyclerView` raises its importance), so
    /// `imp::a11y::apply_new` names the views it may skip.
    pub(crate) fn is_fresh_state(&self, inferred_role: Option<Role>) -> bool {
        *self
            == Self {
                content_description: None,
                tooltip: None,
                pane_title: None,
                important: base_importance(inferred_role),
                live_region: LIVE_REGION_NONE,
                heading: false,
                selected: false,
                disabled: false,
            }
    }
}

/// Build the TalkBack-visible contentDescription: author label first,
/// then a comma-separated tail of state flags that Android has no
/// first-class setter for (CHECKED, EXPANDED, COLLAPSED, PRESSED,
/// UNPRESSED, REQUIRED, READONLY, INVALID, MIXED, BUSY). `None` means "no override" —
/// TalkBack falls back to the View's natural announcement.
///
/// Per-flag string keys are English literals for v1. Localization
/// belongs to the framework's i18n layer (not wired through to a11y
/// yet); when it lands, this function should pull the strings from
/// the host's resource table instead.
fn compose_label(props: &AccessibilityProps) -> Option<String> {
    match (props.label.clone(), state_tail(props)) {
        (None, None) => None,
        (Some(b), None) => Some(b),
        (None, Some(t)) => Some(t),
        (Some(b), Some(t)) => Some(format!("{b}, {t}")),
    }
}

/// Tail string assembled from state flags that don't have a
/// first-class Android View setter. Kept terse — TalkBack reads the
/// whole `contentDescription`, so verbose phrasing here would clog
/// the announcement.
fn state_tail(props: &AccessibilityProps) -> Option<String> {
    let traits = props.traits;
    let mut parts: Vec<&'static str> = Vec::new();
    match props.checked_state() {
        Some(CheckedState::Mixed) => parts.push("mixed"),
        Some(CheckedState::Checked) => parts.push("checked"),
        Some(CheckedState::Unchecked) => parts.push("not checked"),
        None => {}
    }
    if traits.contains(AccessibilityTraits::EXPANDED) {
        parts.push("expanded");
    } else if traits.contains(AccessibilityTraits::COLLAPSED) {
        parts.push("collapsed");
    }
    // A toggle button (web `aria-pressed`).
    if traits.contains(AccessibilityTraits::PRESSED) {
        parts.push("on");
    } else if traits.contains(AccessibilityTraits::UNPRESSED) {
        parts.push("off");
    }
    if traits.contains(AccessibilityTraits::BUSY) {
        parts.push("busy");
    }
    if traits.contains(AccessibilityTraits::REQUIRED) {
        parts.push("required");
    }
    if traits.contains(AccessibilityTraits::READONLY) {
        parts.push("read only");
    }
    if traits.contains(AccessibilityTraits::INVALID) {
        parts.push("invalid");
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join(", "))
    }
}

/// Does this role imply the element should be marked
/// `importantForAccessibility = YES` even without an explicit label?
/// Matches the iOS `role_forces_accessibility_element` policy — roles
/// that should *be* the focused element get forced into the AX tree.
fn role_forces_focus(role: Role) -> bool {
    matches!(
        role,
        Role::Button
            | Role::Link
            | Role::NavigationLink
            | Role::Image
            | Role::Header
            | Role::SearchField
            | Role::Slider
            | Role::Switch
            | Role::Checkbox
            | Role::RadioButton
            | Role::Tab
            | Role::ProgressBar
            | Role::Spinner
            | Role::MenuItem
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn regression_android_creating_a_plain_view_or_label_writes_no_accessibility_state() {
        // The bug: every created view paid seven accessibility setter JNI
        // calls that only restated a fresh view's defaults, about a third
        // of creating a label in a mounted list.
        for role in [None, Some(Role::Text), Some(Role::Group)] {
            assert!(
                A11yWrites::of(&AccessibilityProps::default(), role).is_fresh_state(role),
                "{role:?}"
            );
        }
    }

    /// REGRESSION (#4395, #4341): a `text` was left at `AUTO`, which drops it
    /// from TalkBack's tree. `tests/a11y_tree_host.rs` shows what that did.
    #[test]
    fn regression_4395_4341_a_text_is_important_for_accessibility() {
        let important = |props: &AccessibilityProps| A11yWrites::of(props, Some(Role::Text)).important;
        assert_eq!(important(&AccessibilityProps::default()), IMPORTANT_YES);
        // Another role, or a state, doesn't take a text out of the tree.
        assert_eq!(important(&AccessibilityProps { role: Some(Role::Group), ..Default::default() }), IMPORTANT_YES);
        let current = AccessibilityProps { traits: AccessibilityTraits::CURRENT, ..Default::default() };
        assert_eq!(important(&current), IMPORTANT_YES);
        assert_eq!(important(&AccessibilityProps { hidden: true, ..Default::default() }), IMPORTANT_NO_HIDE_DESCENDANTS);
        // A plain container stays the platform's to drop.
        assert_eq!(A11yWrites::of(&AccessibilityProps::default(), None).important, IMPORTANT_AUTO);

        // Creation writes nothing for a text, so its views must construct
        // important: a `TextView` does, and nothing resets the selectable one.
        let label = include_str!("../runtime/kotlin/io/idealyst/runtime/RustLabel.kt");
        assert!(label.contains("importantForAccessibility = IMPORTANT_FOR_ACCESSIBILITY_YES"));
        let factory = include_str!("../runtime/kotlin/io/idealyst/runtime/RustViewFactory.kt");
        let selectable = &factory[factory.find("fun selectableText(").expect("selectableText")..];
        let selectable = &selectable[..selectable.find("\n    }").expect("its end")];
        assert!(!selectable.contains("importantForAccessibility"), "{selectable}");
    }

    /// REGRESSION (#4395): TalkBack read a push row as "Places. Any.
    /// Unlabelled", the last word being its chevron.
    #[test]
    fn regression_4395_an_unnamed_icon_is_not_read() {
        let important = |props: &AccessibilityProps| A11yWrites::of(props, Some(Role::Image)).important;
        assert_eq!(important(&AccessibilityProps::default()), IMPORTANT_AUTO);
        for named in [
            AccessibilityProps { label: Some("Warning".into()), ..Default::default() },
            AccessibilityProps { hint: Some("Late".into()), ..Default::default() },
            AccessibilityProps { traits: AccessibilityTraits::BUSY, ..Default::default() },
            AccessibilityProps { role: Some(Role::Image), ..Default::default() },
        ] {
            assert_eq!(important(&named), IMPORTANT_YES, "{named:?}");
        }
    }

    #[test]
    fn any_prop_that_changes_the_view_is_written_on_create() {
        let cases = [
            AccessibilityProps { label: Some("Save".into()), ..Default::default() },
            AccessibilityProps { hint: Some("Saves".into()), ..Default::default() },
            AccessibilityProps { identifier: Some("save".into()), ..Default::default() },
            AccessibilityProps { hidden: true, ..Default::default() },
            AccessibilityProps { live_region: Some(LiveRegionPriority::Polite), ..Default::default() },
            AccessibilityProps { traits: AccessibilityTraits::SELECTED, ..Default::default() },
            AccessibilityProps { traits: AccessibilityTraits::DISABLED, ..Default::default() },
            AccessibilityProps { traits: AccessibilityTraits::BUSY, ..Default::default() },
            AccessibilityProps { role: Some(Role::Header), ..Default::default() },
        ];
        for props in cases {
            for role in [None, Some(Role::Text)] {
                // A label or a header role makes a view important, which a
                // text is already; both still write something else.
                assert!(!A11yWrites::of(&props, role).is_fresh_state(role), "{role:?} {props:?}");
            }
        }
        // A role that forces focus (a button, a switch) is written too.
        for role in [Some(Role::Button), Some(Role::Switch)] {
            assert!(!A11yWrites::of(&AccessibilityProps::default(), role).is_fresh_state(role), "{role:?}");
        }
    }

    /// REGRESSION (#4030): dropping a live `DISABLED` trait never called
    /// `setEnabled(true)`, so the control stayed dead.
    #[test]
    fn regression_live_disabled_trait_reenables_4030() {
        let (holds, write) = hold_enabled(0, HOLD_A11Y, true);
        assert_eq!(write, Some(false));
        assert_eq!(hold_enabled(holds, HOLD_A11Y, false), (0, Some(true)));
        // A trait that never disabled the view writes nothing.
        assert_eq!(hold_enabled(0, HOLD_A11Y, false), (0, None));
        assert_eq!(hold_enabled(HOLD_AUTHOR, HOLD_A11Y, false), (HOLD_AUTHOR, None));

        // The trait first, then `set_disabled(true)`: dropping the trait
        // leaves the view disabled.
        let (holds, _) = hold_enabled(0, HOLD_A11Y, true);
        let (holds, _) = hold_enabled(holds, HOLD_AUTHOR, true);
        let (holds, write) = hold_enabled(holds, HOLD_A11Y, false);
        assert_eq!(write, Some(false));
        assert_eq!(hold_enabled(holds, HOLD_AUTHOR, false), (0, Some(true)));

        // `set_disabled(true)` first, then the trait.
        let (holds, _) = hold_enabled(0, HOLD_AUTHOR, true);
        let (holds, _) = hold_enabled(holds, HOLD_A11Y, true);
        let (holds, write) = hold_enabled(holds, HOLD_A11Y, false);
        assert_eq!((holds, write), (HOLD_AUTHOR, Some(false)));

        // `set_disabled(false)` under a standing trait keeps it disabled.
        let (holds, _) = hold_enabled(HOLD_A11Y, HOLD_AUTHOR, true);
        assert_eq!(hold_enabled(holds, HOLD_AUTHOR, false), (HOLD_A11Y, Some(false)));
    }

    #[test]
    fn state_tail_empty_traits_is_none() {
        assert!(state_tail(&AccessibilityProps::default()).is_none());
    }

    #[test]
    fn state_tail_checked_and_expanded() {
        let traits = AccessibilityTraits::CHECKED | AccessibilityTraits::EXPANDED;
        let props = AccessibilityProps { traits, ..Default::default() };
        assert_eq!(state_tail(&props).as_deref(), Some("checked, expanded"));
    }

    /// #2788: a toggle button reports off as well as on.
    #[test]
    fn regression_toggle_button_says_on_and_off() {
        let tail = |traits| state_tail(&AccessibilityProps { traits, ..Default::default() });
        assert_eq!(tail(AccessibilityTraits::PRESSED).as_deref(), Some("on"));
        assert_eq!(tail(AccessibilityTraits::UNPRESSED).as_deref(), Some("off"));
        let labelled = AccessibilityProps { label: Some("Bold".into()), traits: AccessibilityTraits::UNPRESSED, ..Default::default() };
        assert_eq!(compose_label(&labelled).as_deref(), Some("Bold, off"));
    }

    #[test]
    fn state_tail_mixed_supersedes_checked() {
        let traits = AccessibilityTraits::MIXED | AccessibilityTraits::CHECKED;
        let props = AccessibilityProps { traits, ..Default::default() };
        assert_eq!(state_tail(&props).as_deref(), Some("mixed"));
    }

    #[test]
    fn state_tail_says_not_checked_for_an_authored_checkable_role() {
        let props = AccessibilityProps { role: Some(Role::Checkbox), ..Default::default() };
        assert_eq!(state_tail(&props).as_deref(), Some("not checked"));
    }

    #[test]
    fn compose_label_combines_base_and_tail() {
        let props = AccessibilityProps {
            label: Some("Submit".into()),
            traits: AccessibilityTraits::BUSY,
            ..Default::default()
        };
        assert_eq!(compose_label(&props).as_deref(), Some("Submit, busy"));
    }

    #[test]
    fn compose_label_no_base_only_tail() {
        let props = AccessibilityProps { traits: AccessibilityTraits::REQUIRED, ..Default::default() };
        assert_eq!(compose_label(&props).as_deref(), Some("required"));
    }

    #[test]
    fn compose_label_default_props_is_none() {
        assert!(compose_label(&AccessibilityProps::default()).is_none());
    }

    /// LumiTask #3114: a labelled dialog would have read as its label
    /// alone, hiding the dialog's content from TalkBack.
    #[test]
    fn regression_a_labelled_dialog_is_named_by_its_pane_title() {
        let props = AccessibilityProps { role: Some(Role::Dialog), label: Some("Settings".into()), ..Default::default() };
        let w = A11yWrites::of(&props, Some(Role::Button));
        assert_eq!(w.content_description, None);
        assert_eq!(w.pane_title.as_deref(), Some("Settings"));
        assert_eq!(w.important, IMPORTANT_AUTO);
        // A labelled group still reads as one element.
        let group = AccessibilityProps { role: Some(Role::Group), label: Some("Card".into()), ..Default::default() };
        let w = A11yWrites::of(&group, None);
        assert_eq!(w.content_description.as_deref(), Some("Card"));
        assert_eq!(w.important, IMPORTANT_YES);
    }

    /// LumiTask #3782: a labelled navigation landmark (a sidebar) keeps its
    /// links readable, named by its pane title, and the current item reads
    /// as selected.
    #[test]
    fn regression_navigation_is_a_named_container_and_current_reads_selected() {
        let nav = AccessibilityProps { role: Some(Role::Navigation), label: Some("Main".into()), ..Default::default() };
        let w = A11yWrites::of(&nav, None);
        assert_eq!(w.content_description, None, "a description would hide the links");
        assert_eq!(w.pane_title.as_deref(), Some("Main"));
        assert_eq!(w.important, IMPORTANT_AUTO);
        let current = AccessibilityProps { traits: AccessibilityTraits::CURRENT, ..Default::default() };
        let w = A11yWrites::of(&current, Some(Role::Button));
        assert!(w.selected);
        assert!(!w.is_fresh_state(Some(Role::Button)));
    }

    #[test]
    fn role_forces_focus_button() {
        assert!(role_forces_focus(Role::Button));
        assert!(!role_forces_focus(Role::Text));
        assert!(!role_forces_focus(Role::Group));
    }
}

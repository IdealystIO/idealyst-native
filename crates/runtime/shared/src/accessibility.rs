//! Accessibility (a11y) surface — cross-platform shape that every
//! backend maps to its native AX system (UIAccessibility on iOS,
//! AccessibilityNodeInfo on Android, ARIA on web, NSAccessibility on
//! macOS, a parallel semantics tree on wgpu/GPU backends, no-op on
//! Roku).
//!
//! See [`docs/accessibility-design.md`](../../../docs/accessibility-design.md)
//! for the full design rationale, per-platform mapping tables, and
//! migration plan. This module is the foundation that the rest of
//! the framework builds on:
//!
//! - [`Role`] — semantic widget role (`Button`, `Slider`, …).
//! - [`AccessibilityTraits`] — orthogonal per-element state flags
//!   (`SELECTED`, `DISABLED`, …).
//! - [`AccessibilityProps`] — the shape passed to every backend `create_*`.
//! - [`AccessibilityAction`] — custom rotor-menu / TalkBack-action
//!   entries.
//! - [`AccessibilityTree`] / [`AccessibilityNode`] — the parallel
//!   semantics tree GPU backends produce.
//! - `A11yOps::announce_for_accessibility` (capability trait method in
//!   `runtime-vocabulary`) — global live-region announcement hook.

use std::rc::Rc;

// ---------------------------------------------------------------------------
// Role — the cross-platform widget role taxonomy.
// ---------------------------------------------------------------------------

/// Semantic widget role. Every primitive has a default role; author
/// code overrides via [`AccessibilityProps::role`] only when the
/// primitive's visible shape differs from its a11y intent (a
/// `Pressable` styled as a navigation link sets `role: Some(NavigationLink)`).
///
/// Mappings to platform AX systems live in
/// [`docs/accessibility-design.md`](../../../docs/accessibility-design.md).
/// `#[non_exhaustive]` so adding a variant later isn't a breaking
/// change.
#[cfg_attr(feature = "remote-serde", derive(serde::Serialize, serde::Deserialize))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Role {
    // Structural
    Button,
    Link,
    Image,
    Text,
    Header,
    List,
    ListItem,
    Group,
    Separator,

    // Tabular: a table, its rows, and their cells. `ColumnHeader` is a
    // cell that labels its column.
    Table,
    Row,
    Cell,
    ColumnHeader,

    // Input
    TextField,
    TextArea,
    Switch,
    Slider,
    Checkbox,
    RadioButton,
    RadioGroup,
    ComboBox,
    SearchField,

    // Disclosure / navigation
    Tab,
    TabList,
    TabPanel,
    NavigationLink,
    MenuItem,
    Menu,
    MenuBar,
    Toolbar,
    /// A landmark holding the links that move between an app's pages or
    /// screens: a sidebar, a top bar's links, a pagination row (web
    /// `role="navigation"`, the `<nav>` landmark). Screen readers list
    /// landmarks so a user can jump straight to one. Give it a `label`
    /// when a screen has more than one ("Main", "Pages"); the label names
    /// the landmark, it does not replace what the landmark holds (see
    /// [`Role::labels_a_container`]).
    Navigation,

    // Feedback
    Alert,
    Status,
    ProgressBar,
    Spinner,

    // Container / overlay
    Dialog,
    AlertDialog,
    Drawer,
    Popover,
    Tooltip,
    Region,
}

// ---------------------------------------------------------------------------
// AccessibilityTraits — orthogonal per-element state flags.
// ---------------------------------------------------------------------------

bitflags::bitflags! {
    /// Per-element a11y state flags. Orthogonal to [`Role`]; compose
    /// freely (`SELECTED | DISABLED | EXPANDED`). Backends translate
    /// each flag to its platform's matching AX attribute — the
    /// observable behavior is "screen reader announces selected /
    /// disabled / expanded" on every platform.
    ///
    /// `u16` is intentional: each primitive carries an instance on
    /// every node, and 2 bytes vs. 12+ for a struct-of-bools adds up
    /// at thousands of nodes. The set is small and stable — adding a
    /// flag isn't a breaking change as long as we leave bits free.
    ///
    /// Flags excluded from this surface (folded into [`Role`] instead
    /// or rejected outright): `playsSound`, `startsMediaSession`,
    /// `causesPageTurn`. See `docs/accessibility-design.md` §2.
    #[derive(Default, Clone, Copy, Debug, PartialEq, Eq, Hash)]
    pub struct AccessibilityTraits: u16 {
        /// Element is currently selected (tab, list row, segment).
        const SELECTED   = 1 << 0;
        /// Interactive element is non-interactive (greyed-out).
        const DISABLED   = 1 << 1;
        /// Disclosable element is currently expanded.
        const EXPANDED   = 1 << 2;
        /// Disclosable element is currently collapsed.
        const COLLAPSED  = 1 << 3;
        /// Checkbox / radio / toggle is checked.
        const CHECKED    = 1 << 4;
        /// Tri-state checkbox in indeterminate "some children checked".
        const MIXED      = 1 << 5;
        /// Element is performing async work; screen-reader UX hints
        /// at a loading state.
        const BUSY       = 1 << 6;
        /// Form field must be filled to submit.
        const REQUIRED   = 1 << 7;
        /// Interactive element doesn't accept user input changes
        /// (display-only).
        const READONLY   = 1 << 8;
        /// Form field's current value fails validation.
        const INVALID    = 1 << 9;
        /// Hint to platform AX that this element's value updates often
        /// enough that announcements should be coalesced
        /// (iOS `.updatesFrequently`, web `aria-live=polite`).
        const UPDATES_FREQUENTLY = 1 << 10;
        /// Toggle button is on (pressed). A button that toggles carries
        /// this or [`UNPRESSED`](Self::UNPRESSED), so assistive tech says
        /// "on" as well as "off" (web `aria-pressed`). Not `SELECTED`, which
        /// ARIA defines only on a tab, a row and a column header.
        const PRESSED    = 1 << 11;
        /// Toggle button is off. The pair is set like `EXPANDED` /
        /// `COLLAPSED`: neither means the button doesn't toggle.
        const UNPRESSED  = 1 << 12;
        /// The item that stands for where the user is, in a set of
        /// navigation items: the sidebar row of the open screen, a
        /// pagination row's current page (web `aria-current="page"`).
        /// Not `SELECTED`, which ARIA defines only on a tab, a row and a
        /// column header, so a link or button carrying it says nothing.
        /// Native platforms have no "current" attribute; they announce
        /// it as selected (see `docs/accessibility-design.md` §2).
        const CURRENT    = 1 << 13;
    }
}

// ---------------------------------------------------------------------------
// LiveRegionPriority — how a backend should announce updates.
// ---------------------------------------------------------------------------

/// Priority for live-region announcements when an [`AccessibilityProps`]
/// label changes or when `A11yOps::announce_for_accessibility` is
/// called.
///
/// `Polite` queues behind the user's current screen-reader focus;
/// `Assertive` interrupts. Maps directly to ARIA `aria-live` values
/// and to per-platform announcement notification priority keys.
#[cfg_attr(feature = "remote-serde", derive(serde::Serialize, serde::Deserialize))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LiveRegionPriority {
    /// Queue the announcement behind any in-flight screen-reader
    /// speech. Use for non-critical status updates.
    Polite,
    /// Interrupt current speech and announce immediately. Use
    /// sparingly — for genuine alerts (form-submission failures,
    /// error toasts) that the user has to hear right now.
    Assertive,
}

// ---------------------------------------------------------------------------
// AccessibilityAction — custom rotor-menu / TalkBack actions.
// ---------------------------------------------------------------------------

/// Custom AX action attached to a primitive. Surfaces as a rotor entry
/// on VoiceOver, a TalkBack action in the per-element context menu, or
/// an ARIA-keyshortcuts widget on the web. Each entry is `(name,
/// handler)` — the framework's job is to dispatch the handler when
/// the user triggers the action via assistive technology.
///
/// Common uses: row-level "Delete" / "Archive" without showing visible
/// buttons; per-card "Open in new tab" / "Copy link"; per-message
/// "Reply" / "Flag".
#[derive(Clone)]
pub struct AccessibilityAction {
    /// Localized name shown in the rotor / context menu
    /// ("Delete", "Archive", "Show details").
    pub name: String,
    /// Fires when the user triggers the action via AT. Runs on the
    /// framework's reactive thread the same way a touch handler does;
    /// can synchronously update signals.
    pub handler: Rc<dyn Fn()>,
}

impl std::fmt::Debug for AccessibilityAction {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AccessibilityAction")
            .field("name", &self.name)
            .field("handler", &"<Rc<dyn Fn()>>")
            .finish()
    }
}

impl AccessibilityTraits {
    /// [`CHECKED`](Self::CHECKED) when `on`, else no traits: the usual body
    /// of a pressable's `a11y_state` binding for a two-state control.
    pub fn checked_if(on: bool) -> Self {
        if on {
            Self::CHECKED
        } else {
            Self::empty()
        }
    }
}

impl Role {
    /// A role whose element always has a checked state, so "no `CHECKED`
    /// trait" means "unchecked" rather than "not applicable".
    pub fn is_checkable(self) -> bool {
        matches!(self, Role::Checkbox | Role::RadioButton | Role::Switch)
    }

    /// The WAI-ARIA 1.2 role string; `None` for a role with no ARIA
    /// equivalent. The web and SSR backends both write this, so a server
    /// render and its hydrated element agree.
    pub fn aria(self) -> Option<&'static str> {
        Some(match self {
            Role::Button => "button",
            Role::Link | Role::NavigationLink => "link",
            Role::Image => "img",
            Role::Header => "heading",
            Role::List => "list",
            Role::ListItem => "listitem",
            Role::Group => "group",
            Role::Separator => "separator",
            Role::Table => "table",
            Role::Row => "row",
            Role::Cell => "cell",
            Role::ColumnHeader => "columnheader",
            Role::TextField | Role::TextArea => "textbox",
            Role::Switch => "switch",
            Role::Slider => "slider",
            Role::Checkbox => "checkbox",
            Role::RadioButton => "radio",
            Role::RadioGroup => "radiogroup",
            Role::ComboBox => "combobox",
            Role::SearchField => "searchbox",
            Role::Tab => "tab",
            Role::TabList => "tablist",
            Role::TabPanel => "tabpanel",
            Role::MenuItem => "menuitem",
            Role::Menu => "menu",
            Role::MenuBar => "menubar",
            Role::Toolbar => "toolbar",
            Role::Navigation => "navigation",
            Role::Alert => "alert",
            Role::Status => "status",
            Role::ProgressBar | Role::Spinner => "progressbar",
            Role::Dialog | Role::Drawer | Role::Popover => "dialog",
            Role::AlertDialog => "alertdialog",
            Role::Tooltip => "tooltip",
            Role::Region => "region",
            _ => return None,
        })
    }

    /// Whether an element of this role holds other elements whose label
    /// NAMES it rather than replacing what it holds: an overlay (a dialog,
    /// a drawer, a popover) or a landmark (navigation, a region). iOS and
    /// Android read a labelled view as one element and stop walking into
    /// it, so a labelled dialog or sidebar would hide its own content from
    /// VoiceOver and TalkBack; for these roles they keep the view a
    /// container and use the label as its name (Android: the pane title).
    pub fn labels_a_container(self) -> bool {
        matches!(
            self,
            Role::Dialog
                | Role::AlertDialog
                | Role::Drawer
                | Role::Popover
                | Role::Navigation
                | Role::Region
        )
    }

    /// Whether assistive tech reads an element of this role as one thing: a
    /// control or a leaf it lands on, with no way into what the element
    /// holds. iOS makes such a view an accessibility element, which hides its
    /// subviews.
    ///
    /// One with no label takes its name from its content (a `pressable`
    /// around a text is named by the text), as a browser names a `<button>`.
    /// A platform that doesn't do that itself gets it from its backend, with
    /// [`name_from_content`].
    pub fn reads_as_one_element(self) -> bool {
        matches!(
            self,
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
}

/// The name of an unlabelled element that reads as one
/// ([`Role::reads_as_one_element`]), from the names of what it holds in tree
/// order: a labelled descendant's label, a text's words. `None` when nothing
/// in it has a name.
///
/// Joined with a comma, as UIKit names a table cell after its labels, so a
/// row reads "Group by, Status" with a pause between the two.
pub fn name_from_content(names: impl IntoIterator<Item = String>) -> Option<String> {
    let names: Vec<String> = names
        .into_iter()
        .map(|name| name.trim().to_string())
        .filter(|name| !name.is_empty())
        .collect();
    (!names.is_empty()).then(|| names.join(", "))
}

/// What assistive tech is told about a checkable element.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheckedState {
    Unchecked,
    Checked,
    /// Indeterminate: a tri-state checkbox over a partly selected group.
    Mixed,
}

// ---------------------------------------------------------------------------
// AccessibilityProps — the shape passed to every `create_*`.
// ---------------------------------------------------------------------------

/// The accessibility prop bag attached to every primitive. Constructed
/// by the framework's builder layer; backends consume it inside
/// `create_*` and `update_accessibility`.
///
/// All fields are optional / defaulted: `AccessibilityProps::default()`
/// means "infer everything from the primitive type" (Backend reads the
/// primitive's default role, derives the label from visible content,
/// etc.). Author code overrides field-by-field.
///
/// The struct is `Clone` so the wgpu backend can own its own copy of
/// the props in its parallel semantics tree. Most backends pass
/// `&AccessibilityProps` through to per-attribute setter calls without
/// cloning.
#[derive(Clone, Debug, Default)]
pub struct AccessibilityProps {
    /// Author-supplied a11y label. `None` means "derive from the
    /// primitive's natural content" (Button's visible label, Text's
    /// content, Image's `alt`). Backends implement derivation; the
    /// framework doesn't pre-fill.
    ///
    /// Setting an explicit `Some(...)` opts the element into live-region
    /// announce-on-change semantics: if a reactive update changes this
    /// field, the backend re-announces via [`LiveRegionPriority`] from
    /// `live_region`. Visible-text changes do NOT auto-announce;
    /// author has to set an explicit label to opt in.
    pub label: Option<String>,

    /// Longer description ("Double tap to open menu", "Step 3 of 5").
    /// Maps to `accessibilityHint` (iOS/macOS), `aria-describedby`
    /// (web), the tail of `contentDescription` (Android).
    pub hint: Option<String>,

    /// Author override of the inferred role. `None` means "use the
    /// primitive's default role" — every primitive ships a default
    /// via [`default_role`]. Set this when the visible primitive's
    /// shape differs from its a11y intent (e.g. a `Pressable` styled
    /// as a navigation link sets `role: Some(NavigationLink)`).
    pub role: Option<Role>,

    /// Orthogonal state flags. Empty by default.
    pub traits: AccessibilityTraits,

    /// Hide from the accessibility tree entirely. Maps to
    /// `accessibilityElementsHidden` (iOS),
    /// `importantForAccessibility = NO_HIDE_DESCENDANTS` (Android),
    /// `aria-hidden="true"` (web), `isAccessibilityElement = false`
    /// (macOS). Use for purely-decorative content (background images,
    /// dividers).
    pub hidden: bool,

    /// Live-region priority. `None` = not a live region. Other values
    /// hint platform-AX to announce updates polite-ly or assertive-ly
    /// when this element's `label` changes.
    pub live_region: Option<LiveRegionPriority>,

    /// Custom AX actions exposed to assistive technology. Empty by
    /// default. Wired through to `accessibilityCustomActions`
    /// (iOS/macOS), Android's `addAction` slot, and web custom-widget
    /// dispatch.
    pub actions: Vec<AccessibilityAction>,

    /// Stable identifier for AX-driven external tooling (XCUITest's
    /// `accessibilityIdentifier`, web `id`, UIAutomator's resource
    /// name).
    ///
    /// **Separate from `test_id` for the Robot harness** — Robot ids
    /// are for the framework's in-process e2e harness; this
    /// `identifier` is the external AX hook visible to platform-AX
    /// tooling. The two serve different audiences and should not
    /// share a field.
    pub identifier: Option<String>,

    /// Where a heading sits in the page outline: `1` for the page's
    /// title, `2` for a section, `3` inside a section, down to `6`.
    /// Read only when the element's role is [`Role::Header`] (authored or
    /// inferred); `None` is a heading with no level. Values past 6 are
    /// read as 6 and `0` as 1, the range HTML headings have.
    ///
    /// The level rides beside the role, as `aria-level` rides beside
    /// `role="heading"` on the web and AccessKit's `level` beside
    /// `Role::Header`, so `Role` stays a plain `Copy` tag every backend
    /// matches on. Web and SSR write `aria-level`; the GPU engine sets
    /// AccessKit's `level`. UIKit, Android and AppKit expose only a
    /// heading flag, so there it is a heading with no level (see
    /// `docs/accessibility-design.md`).
    pub heading_level: Option<u8>,
}

impl AccessibilityProps {
    /// Returns true if every field is at its default value — backends
    /// can fast-path "no a11y overrides, infer everything" without
    /// reading individual fields.
    pub fn is_default(&self) -> bool {
        self.label.is_none()
            && self.hint.is_none()
            && self.role.is_none()
            && self.traits.is_empty()
            && !self.hidden
            && self.live_region.is_none()
            && self.actions.is_empty()
            && self.identifier.is_none()
            && self.heading_level.is_none()
    }

    /// The heading level every backend reports, in `1..=6`: `Some` only
    /// when the resolved role (authored, else `inferred_role`) is
    /// [`Role::Header`] and a [`heading_level`](Self::heading_level) is
    /// set.
    pub fn resolved_heading_level(&self, inferred_role: Option<Role>) -> Option<u8> {
        match self.role.or(inferred_role) {
            Some(Role::Header) => self.heading_level.map(|level| level.clamp(1, 6)),
            _ => None,
        }
    }

    /// The checked state every backend reports. `MIXED` wins over `CHECKED`.
    ///
    /// With neither trait the answer depends on [`role`](Self::role), the
    /// AUTHORED role and not a primitive's inferred one: a pressable that
    /// says it is a checkbox is unchecked, while a native toggle (inferred
    /// `Switch`) reports its own state, and a label written here would go
    /// stale when the user flips it.
    pub fn checked_state(&self) -> Option<CheckedState> {
        if self.traits.contains(AccessibilityTraits::MIXED) {
            Some(CheckedState::Mixed)
        } else if self.traits.contains(AccessibilityTraits::CHECKED) {
            Some(CheckedState::Checked)
        } else if self.role.is_some_and(Role::is_checkable) {
            Some(CheckedState::Unchecked)
        } else {
            None
        }
    }

    /// Every DOM attribute this bag controls, each with its value or `None`
    /// for "absent". The web backend writes or removes each one (so a
    /// reactive update can clear a stale value); the SSR backend prints the
    /// present ones. One table, so a hydrated element keeps what the server
    /// sent.
    ///
    /// `inferred_role` is the primitive's default, used when the author set
    /// no role.
    pub fn dom_attributes(
        &self,
        inferred_role: Option<Role>,
    ) -> [(&'static str, Option<&str>); 18] {
        let flag = |trait_: AccessibilityTraits| self.traits.contains(trait_).then_some("true");
        let t = self.traits;
        let role = self.role.or(inferred_role);
        [
            ("role", role.and_then(Role::aria)),
            (
                "aria-level",
                self.resolved_heading_level(inferred_role)
                    .map(|level| ["1", "2", "3", "4", "5", "6"][usize::from(level) - 1]),
            ),
            // A dialog blocks the page under it. Drawer and popover share
            // the `dialog` role but needn't be modal.
            ("aria-modal", matches!(role, Some(Role::Dialog | Role::AlertDialog)).then_some("true")),
            ("aria-label", self.label.as_deref()),
            // A free-form hint has no node for `aria-describedby` to point
            // at. Screen readers announce `title` as the description.
            ("title", self.hint.as_deref()),
            ("id", self.identifier.as_deref()),
            ("aria-hidden", self.hidden.then_some("true")),
            // ARIA defines `aria-selected` on a tab, a row and a column header
            // (and option / gridcell, which have no `Role` here); anywhere
            // else screen readers ignore it, so a toggle says `aria-pressed`.
            (
                "aria-selected",
                if matches!(role, Some(Role::Tab | Role::Row | Role::ColumnHeader)) {
                    flag(AccessibilityTraits::SELECTED)
                } else {
                    None
                },
            ),
            (
                "aria-pressed",
                if t.contains(AccessibilityTraits::PRESSED) {
                    Some("true")
                } else if t.contains(AccessibilityTraits::UNPRESSED) {
                    Some("false")
                } else {
                    None
                },
            ),
            // Every current item in this kit is a page or screen (a
            // sidebar row, a pagination page), so the token is `page`,
            // which screen readers announce as "current page".
            ("aria-current", t.contains(AccessibilityTraits::CURRENT).then_some("page")),
            ("aria-disabled", flag(AccessibilityTraits::DISABLED)),
            (
                "aria-expanded",
                if t.contains(AccessibilityTraits::EXPANDED) {
                    Some("true")
                } else if t.contains(AccessibilityTraits::COLLAPSED) {
                    Some("false")
                } else {
                    None
                },
            ),
            (
                "aria-checked",
                self.checked_state().map(|state| match state {
                    CheckedState::Unchecked => "false",
                    CheckedState::Checked => "true",
                    CheckedState::Mixed => "mixed",
                }),
            ),
            ("aria-busy", flag(AccessibilityTraits::BUSY)),
            ("aria-required", flag(AccessibilityTraits::REQUIRED)),
            ("aria-readonly", flag(AccessibilityTraits::READONLY)),
            ("aria-invalid", flag(AccessibilityTraits::INVALID)),
            (
                "aria-live",
                match self.live_region {
                    Some(LiveRegionPriority::Polite) => Some("polite"),
                    Some(LiveRegionPriority::Assertive) => Some("assertive"),
                    None => t.contains(AccessibilityTraits::UPDATES_FREQUENTLY).then_some("polite"),
                },
            ),
        ]
    }
}

// ---------------------------------------------------------------------------
// AccessibilityTree — parallel semantics tree produced by GPU backends.
// ---------------------------------------------------------------------------

/// Parallel semantics tree returned by `A11yOps::dump_accessibility_tree`
/// — only GPU/canvas backends implement it. Native widget backends
/// (iOS, Android, web, macOS) return `None` because their a11y data
/// lives on the widget; the platform AX walker traverses the widget
/// tree directly.
///
/// The wgpu backend builds this tree alongside its visual scene so the
/// host shell (winit on macOS, the iOS shell crate, AT-SPI on Linux)
/// can project it into the platform AX layer once per layout commit.
///
/// Design inspired by Flutter's [`SemanticsNode`](https://api.flutter.dev/flutter/semantics/SemanticsNode-class.html)
/// (parallel semantics tree, traversal order distinct from paint
/// order). See `docs/accessibility-design.md` §5.
#[derive(Clone, Debug)]
pub struct AccessibilityTree {
    pub root: AccessibilityNode,
}

/// One node in an [`AccessibilityTree`]. `children` are in traversal
/// order — top-to-bottom, left-to-right in LTR — distinct from paint
/// order so screen-reader navigation goes the user-meaningful way even
/// if z-ordering would suggest otherwise.
#[derive(Clone, Debug)]
pub struct AccessibilityNode {
    /// Stable id assigned by the backend. Host platform AX walker uses
    /// it as the AX element id (NSAccessibility children list, iOS
    /// `UIAccessibilityElement` array, AT-SPI object refs).
    pub id: u64,

    /// Resolved a11y props for this node — the backend has folded in
    /// any default-label derivation by the time the host reads this.
    pub props: AccessibilityProps,

    /// Default role inferred from the originating primitive. Author-
    /// supplied `props.role` has already taken precedence if set; this
    /// is the final value the host announces.
    pub role: Role,

    /// Bounds in the surface's coordinate space (device-independent
    /// pixels, origin top-left). The host converts to its platform's
    /// accessibility coordinate space.
    pub bounds: AccessibilityRect,

    /// Children in traversal order.
    pub children: Vec<AccessibilityNode>,
}

/// Rectangle in device-independent pixels, origin at top-left. Kept
/// local to this module to avoid coupling [`AccessibilityNode`] to a
/// graphics-coordinate type — backends and host shells convert to
/// their own coordinate spaces.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct AccessibilityRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

// ---------------------------------------------------------------------------
// PrimitiveKind + default_role table.
// ---------------------------------------------------------------------------

/// The set of primitive kinds the framework ships. Used by
/// [`default_role`] to map a primitive variant to its default a11y
/// role without coupling this module to the scene's element payloads.
///
/// Kept in lockstep with the builtin primitive set — the
/// `.claude/audits/accessibility-completeness.md` audit scans for
/// primitives without matching entries here. Control-flow constructs
/// (`when`, `switch`, `for`) are intentionally absent: they're
/// transparent containers with no a11y identity of their own; their
/// inner primitive's kind is used instead.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum PrimitiveKind {
    View,
    Text,
    Button,
    Pressable,
    Image,
    Icon,
    Link,
    TextInput,
    TextArea,
    Toggle,
    Slider,
    ScrollView,
    ActivityIndicator,
    Virtualizer,
    Graphics,
    Portal,
    Presence,
    External,
    Navigator,
    Lazy,
}

/// Default a11y role inferred from the primitive type. Author-supplied
/// [`AccessibilityProps::role`] overrides. Backends call this via
/// `props.role.unwrap_or_else(|| default_role(kind))`.
///
/// Returns `None` for non-interactive structural primitives (View,
/// Group containers, Presence wrappers, ReactiveAnchor) — the backend
/// is expected to either drop them from the AX tree entirely or treat
/// them as transparent passthrough. Author code that needs an explicit
/// role on a container sets `props.role` explicitly.
pub fn default_role(kind: PrimitiveKind) -> Option<Role> {
    match kind {
        // Interactive
        PrimitiveKind::Button => Some(Role::Button),
        PrimitiveKind::Pressable => Some(Role::Button),
        PrimitiveKind::Link => Some(Role::Link),
        PrimitiveKind::TextInput => Some(Role::TextField),
        PrimitiveKind::TextArea => Some(Role::TextArea),
        PrimitiveKind::Toggle => Some(Role::Switch),
        PrimitiveKind::Slider => Some(Role::Slider),

        // Content
        PrimitiveKind::Text => Some(Role::Text),
        PrimitiveKind::Image => Some(Role::Image),
        PrimitiveKind::Icon => Some(Role::Image),

        // Feedback
        PrimitiveKind::ActivityIndicator => Some(Role::Spinner),

        // Container / virtualized
        PrimitiveKind::Virtualizer => Some(Role::List),
        PrimitiveKind::ScrollView => None, // transparent; per-platform scroll affordance lives on the OS chrome
        PrimitiveKind::Portal => None,     // transparent; the portal-mounted content carries its own role
        PrimitiveKind::Presence => None,   // transparent; wrapped subtree carries its role

        // Structural
        PrimitiveKind::View => None,
        PrimitiveKind::Graphics => None, // GPU-rendered content lives in dump_accessibility_tree
        PrimitiveKind::External => None, // third-party content sets its own role
        PrimitiveKind::Navigator => None, // navigator container is transparent; screens carry their own role
        PrimitiveKind::Lazy => None,      // transparent; the chunk's mounted root carries its own role
    }
}


// ---------------------------------------------------------------------------
// Tests.
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    fn attr(props: &AccessibilityProps, name: &str) -> Option<String> {
        props
            .dom_attributes(Some(Role::Button))
            .iter()
            .find(|(n, _)| *n == name)
            .unwrap_or_else(|| panic!("{name} is in the table"))
            .1
            .map(str::to_string)
    }

    #[test]
    fn aria_checked_says_false_only_for_an_authored_checkable_role() {
        let with = |role, traits| AccessibilityProps { role, traits, ..Default::default() };
        let checkbox = Some(Role::Checkbox);
        let none = AccessibilityTraits::empty();
        for role in [Role::Checkbox, Role::RadioButton, Role::Switch] {
            assert_eq!(attr(&with(Some(role), none), "aria-checked").as_deref(), Some("false"));
        }
        assert_eq!(attr(&with(checkbox, AccessibilityTraits::CHECKED), "aria-checked").as_deref(), Some("true"));
        assert_eq!(
            attr(&with(checkbox, AccessibilityTraits::CHECKED | AccessibilityTraits::MIXED), "aria-checked").as_deref(),
            Some("mixed"),
            "MIXED wins over CHECKED"
        );
        assert_eq!(attr(&with(None, none), "aria-checked"), None, "a plain button has no checked state");
        assert_eq!(attr(&with(Some(Role::Tab), none), "aria-checked"), None);
    }

    /// #2788: a selected toggle button wrote `aria-selected`, which ARIA does
    /// not define on a button, so screen readers said nothing. A toggle says
    /// `aria-pressed`, off as well as on.
    #[test]
    fn regression_toggle_button_says_aria_pressed_not_aria_selected() {
        let with = |role, traits| AccessibilityProps { role, traits, ..Default::default() };
        let on = with(None, AccessibilityTraits::PRESSED);
        assert_eq!(attr(&on, "aria-pressed").as_deref(), Some("true"));
        let off = with(None, AccessibilityTraits::UNPRESSED);
        assert_eq!(attr(&off, "aria-pressed").as_deref(), Some("false"));
        assert_eq!(attr(&with(None, AccessibilityTraits::empty()), "aria-pressed"), None, "a plain button doesn't toggle");
        assert_eq!(attr(&with(None, AccessibilityTraits::SELECTED), "aria-selected"), None, "not on a button");
    }

    #[test]
    fn aria_selected_only_where_aria_defines_it() {
        let selected = |role| AccessibilityProps { role: Some(role), traits: AccessibilityTraits::SELECTED, ..Default::default() };
        for role in [Role::Tab, Role::Row, Role::ColumnHeader] {
            assert_eq!(attr(&selected(role), "aria-selected").as_deref(), Some("true"), "{role:?}");
        }
        for role in [Role::Button, Role::ListItem, Role::MenuItem, Role::Cell] {
            assert_eq!(attr(&selected(role), "aria-selected"), None, "{role:?}");
        }
    }

    #[test]
    fn a_heading_level_writes_aria_level_beside_the_heading_role() {
        let heading = |role, level| AccessibilityProps { role, heading_level: level, ..Default::default() };
        assert_eq!(attr(&heading(Some(Role::Header), Some(2)), "aria-level").as_deref(), Some("2"));
        assert_eq!(attr(&heading(Some(Role::Header), Some(2)), "role").as_deref(), Some("heading"));
        assert_eq!(attr(&heading(Some(Role::Header), None), "aria-level"), None, "a heading with no level");
        assert_eq!(attr(&heading(Some(Role::Header), Some(9)), "aria-level").as_deref(), Some("6"), "clamped");
        assert_eq!(attr(&heading(Some(Role::Header), Some(0)), "aria-level").as_deref(), Some("1"), "clamped");
        assert_eq!(attr(&heading(Some(Role::Button), Some(2)), "aria-level"), None, "only on a heading");
        assert_eq!(attr(&heading(None, Some(2)), "aria-level"), None, "no role, no level");
        assert!(!heading(None, Some(2)).is_default());
    }

    #[test]
    fn an_inferred_switch_leaves_the_checked_state_to_the_native_control() {
        let props = AccessibilityProps::default();
        let table = props.dom_attributes(Some(Role::Switch));
        assert!(table.iter().any(|(n, v)| *n == "role" && *v == Some("switch")));
        assert!(table.iter().any(|(n, v)| *n == "aria-checked" && v.is_none()));
    }

    #[test]
    fn updates_frequently_is_a_polite_live_region_unless_one_was_authored() {
        let frequent = AccessibilityProps {
            traits: AccessibilityTraits::UPDATES_FREQUENTLY,
            ..Default::default()
        };
        assert_eq!(attr(&frequent, "aria-live").as_deref(), Some("polite"));
        let authored = AccessibilityProps {
            live_region: Some(LiveRegionPriority::Assertive),
            ..frequent
        };
        assert_eq!(attr(&authored, "aria-live").as_deref(), Some("assertive"));
    }

    #[test]
    fn aria_maps_load_bearing_roles() {
        assert_eq!(Role::Button.aria(), Some("button"));
        assert_eq!(Role::Link.aria(), Some("link"));
        assert_eq!(Role::Switch.aria(), Some("switch"));
        assert_eq!(Role::Checkbox.aria(), Some("checkbox"));
        assert_eq!(Role::RadioButton.aria(), Some("radio"));
        assert_eq!(Role::TabList.aria(), Some("tablist"));
        assert_eq!(Role::Table.aria(), Some("table"));
        assert_eq!(Role::Row.aria(), Some("row"));
        assert_eq!(Role::Cell.aria(), Some("cell"));
        assert_eq!(Role::ColumnHeader.aria(), Some("columnheader"));
        assert_eq!(Role::Dialog.aria(), Some("dialog"));
        assert_eq!(Role::AlertDialog.aria(), Some("alertdialog"));
        // ARIA has no spinner: it is an indeterminate progressbar.
        assert_eq!(Role::Spinner.aria(), Some("progressbar"));
        assert_eq!(Role::Text.aria(), None, "ARIA has no first-class text role");
    }

    /// LumiTask #3114: an open idea-ui Modal read as a button, with no
    /// dialog role and no modal state.
    #[test]
    fn regression_a_dialog_is_modal_and_a_popover_is_not() {
        let dialog = AccessibilityProps { role: Some(Role::Dialog), label: Some("Settings".into()), ..Default::default() };
        assert_eq!(attr(&dialog, "role").as_deref(), Some("dialog"));
        assert_eq!(attr(&dialog, "aria-modal").as_deref(), Some("true"));
        assert_eq!(attr(&dialog, "aria-label").as_deref(), Some("Settings"));
        let alert = AccessibilityProps { role: Some(Role::AlertDialog), ..Default::default() };
        assert_eq!(attr(&alert, "aria-modal").as_deref(), Some("true"));
        let popover = AccessibilityProps { role: Some(Role::Popover), ..Default::default() };
        assert_eq!(attr(&popover, "role").as_deref(), Some("dialog"));
        assert_eq!(attr(&popover, "aria-modal"), None);
        assert_eq!(attr(&AccessibilityProps::default(), "aria-modal"), None);
    }

    /// LumiTask #3782: a sidebar had no landmark role and its open row no
    /// current state, so a screen reader could neither jump to the
    /// navigation nor tell which page was open.
    #[test]
    fn regression_navigation_landmark_and_current_page() {
        let nav = AccessibilityProps { role: Some(Role::Navigation), label: Some("Main".into()), ..Default::default() };
        assert_eq!(attr(&nav, "role").as_deref(), Some("navigation"));
        assert_eq!(attr(&nav, "aria-label").as_deref(), Some("Main"));
        assert_eq!(attr(&nav, "aria-modal"), None, "a landmark doesn't block the page");
        let current = AccessibilityProps { traits: AccessibilityTraits::CURRENT, ..Default::default() };
        assert_eq!(attr(&current, "aria-current").as_deref(), Some("page"));
        assert_eq!(attr(&current, "aria-selected"), None, "current is not selected");
        assert_eq!(attr(&AccessibilityProps::default(), "aria-current"), None);
        // The wire carries traits as raw bits, so the flag keeps its bit.
        assert_eq!(AccessibilityTraits::CURRENT.bits(), 1 << 13);
    }

    #[test]
    fn only_overlay_and_landmark_roles_are_named_containers() {
        for role in [Role::Dialog, Role::AlertDialog, Role::Drawer, Role::Popover, Role::Navigation] {
            assert!(role.labels_a_container(), "{role:?}");
        }
        for role in [Role::Group, Role::Button, Role::Text] {
            assert!(!role.labels_a_container(), "{role:?}");
        }
    }

    /// LumiTask #4329: a labelled region (idea-ui-nav's inline presenter)
    /// was one accessibility element on iOS, so VoiceOver couldn't reach
    /// anything inside it. Its label names it, as `aria-label` names a
    /// `role="region"`.
    #[test]
    fn regression_4329_a_labelled_region_keeps_its_contents_reachable() {
        assert!(Role::Region.labels_a_container());
    }

    use super::*;

    #[test]
    fn default_props_is_default() {
        let p = AccessibilityProps::default();
        assert!(p.is_default());
    }

    #[test]
    fn props_with_label_is_not_default() {
        let p = AccessibilityProps {
            label: Some("Submit".into()),
            ..Default::default()
        };
        assert!(!p.is_default());
    }

    #[test]
    fn traits_compose() {
        let t = AccessibilityTraits::SELECTED | AccessibilityTraits::DISABLED;
        assert!(t.contains(AccessibilityTraits::SELECTED));
        assert!(t.contains(AccessibilityTraits::DISABLED));
        assert!(!t.contains(AccessibilityTraits::CHECKED));
    }

    #[test]
    fn traits_default_is_empty() {
        let t = AccessibilityTraits::default();
        assert!(t.is_empty());
    }

    #[test]
    fn default_role_inferences_match_design_doc() {
        // Spot-check the load-bearing entries from `docs/accessibility-design.md` §3.
        assert_eq!(default_role(PrimitiveKind::Button), Some(Role::Button));
        assert_eq!(default_role(PrimitiveKind::Pressable), Some(Role::Button));
        assert_eq!(default_role(PrimitiveKind::Toggle), Some(Role::Switch));
        assert_eq!(default_role(PrimitiveKind::Slider), Some(Role::Slider));
        assert_eq!(default_role(PrimitiveKind::TextInput), Some(Role::TextField));
        assert_eq!(default_role(PrimitiveKind::TextArea), Some(Role::TextArea));
        assert_eq!(default_role(PrimitiveKind::Link), Some(Role::Link));
        assert_eq!(default_role(PrimitiveKind::Virtualizer), Some(Role::List));

        // Containers / transparents.
        assert_eq!(default_role(PrimitiveKind::View), None);
        assert_eq!(default_role(PrimitiveKind::ScrollView), None);
        assert_eq!(default_role(PrimitiveKind::Portal), None);
        assert_eq!(default_role(PrimitiveKind::Presence), None);
    }

    /// LumiTask #4396: a button or row named only by its text had no name on
    /// iOS and macOS.
    #[test]
    fn regression_4396_a_name_from_content_joins_what_has_words() {
        let name = |parts: &[&str]| name_from_content(parts.iter().map(|s| s.to_string()));
        assert_eq!(name(&["Save"]).as_deref(), Some("Save"));
        assert_eq!(name(&["Group by", " ", "", "Status "]).as_deref(), Some("Group by, Status"));
        assert_eq!(name(&["", "  "]), None, "nothing to say is no name");
        assert_eq!(name(&[]), None);
        assert!(Role::Button.reads_as_one_element());
        for role in [Role::Text, Role::Group, Role::ListItem, Role::Dialog, Role::Navigation] {
            assert!(!role.reads_as_one_element(), "{role:?} is walked into");
        }
    }

    #[test]
    fn live_region_priority_distinct() {
        // Sanity — the two priorities are distinguishable. Locked in
        // because backends pattern-match on these and a future
        // refactor that merges them would silently downgrade Assertive
        // to Polite on every backend.
        assert_ne!(LiveRegionPriority::Polite, LiveRegionPriority::Assertive);
    }

    #[test]
    fn role_is_copy_and_hashable() {
        // Required by the framework's resolution caches that key on
        // Role. If Role ever grows a non-Copy field, the caches need
        // updating — this test catches it at compile time.
        fn assert_copy<T: Copy>() {}
        fn assert_hash<T: std::hash::Hash + Eq>() {}
        assert_copy::<Role>();
        assert_hash::<Role>();
    }
}

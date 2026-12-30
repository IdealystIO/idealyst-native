//! Live scene state mirror used to serialize the *current* UI tree
//! for catch-up replay, instead of resending the full append-only
//! command log.
//!
//! Replaying the whole log would make a freshly connecting client
//! re-experience every transient state: open detail, close detail, type-and-delete in a
//! text field, scroll, etc. — all replayed in sequence on every
//! reconnect, producing visible flicker and unbounded memory growth.
//!
//! The scene model maintains the *current* state instead. Every
//! op on the recorder calls [`SceneModel::apply`]
//! with the command it just emitted; the model interprets the
//! command and updates its mirror. On client connect, the recorder
//! serializes the model into a topologically-ordered list of wire
//! `Command`s that, when replayed from scratch, reproduce exactly
//! what's on screen right now — nothing more.
//!
//! Live updates after connect continue to flow through the recorder's
//! append-only log (`commands_since(cursor)`) so already-connected
//! clients receive incremental mutations as they happen.

use std::collections::{HashMap, HashSet};

use wire::{
    AssetId, Command, NodeId, ScopeId, StyleId, TypefaceId, WireAccessibilityProps, WireRole,
    WireScreenOptions, WireStyleRules,
};

/// All scene state needed to regenerate the wire command stream for
/// a fresh client.
#[derive(Default)]
pub struct SceneModel {
    /// Per-node create command, with current property values baked
    /// in. `Update*` commands mutate the corresponding field of the
    /// stored Create in place so the snapshot always reflects the
    /// latest value (no need to also replay UpdateText / etc.).
    node_create: HashMap<NodeId, Command>,
    /// Parent → ordered children. Maintained by Insert, InsertMany,
    /// ClearChildren. Used to (a) emit Insert commands during
    /// snapshot in declaration order and (b) walk reachable subtrees.
    children: HashMap<NodeId, Vec<NodeId>>,
    /// Child → parent reverse lookup.
    parent_of: HashMap<NodeId, NodeId>,
    /// Registered style rules by id.
    styles: HashMap<StyleId, WireStyleRules>,
    /// Style rules whose `RegisterStyle` was followed by an
    /// `UnregisterStyle`, but which a still-live node referenced via
    /// `ApplyStyle`/`ApplyStyledStates`. Retained here (not in `styles`)
    /// so the snapshot can re-`RegisterStyle` them before the node's
    /// retained `ApplyStyle` runs. Without this, an unregister of a
    /// stylesheet whose styles are still applied to live nodes produced
    /// a snapshot with `ApplyStyle{id}` and no `RegisterStyle{id}` →
    /// replay bailed `UnknownStyle(id)` → all-white screenshot. Pruned
    /// when no node references the id any more (see `gc_retired_styles`).
    retired_styles: HashMap<StyleId, WireStyleRules>,
    /// Per-node style application command (`ApplyStyle`,
    /// `ApplyStyledStates` or `ApplyStyledVariants`). Cleared by
    /// `OnNodeUnstyled`.
    node_style: HashMap<NodeId, Command>,
    /// Nodes marked as container-query contexts (`MarkContainer`).
    node_container: HashSet<NodeId>,
    /// Nodes with `AttachStates` wired up.
    node_attach_states: HashSet<NodeId>,
    /// A node's latest `SetAnchor`, `SetScrollMarginTop` and
    /// `SetScrollPaddingTop`, keyed by node and which of the three.
    node_anchor: HashMap<(NodeId, u8), Command>,
    /// A node's latest live-prop update that no `Create*` or other map
    /// carries, keyed by node and [`live_slot`].
    node_live: HashMap<(NodeId, u8), Command>,
    /// Per-node `SetDisabled` value.
    node_disabled: HashMap<NodeId, bool>,
    /// A focusable view's latest `InstallOwnFocusHandler`,
    /// `InstallViewKeyHandlers`, `InstallViewTextHandler` and
    /// `SetFocusable`, replayed after the create in that order (the
    /// vocabulary's mount order). `FocusView` / `BlurView` are transient.
    node_focus: HashMap<NodeId, FocusCmds>,
    /// Per-node `ApplyPresence` command.
    node_presence: HashMap<NodeId, Command>,
    /// Per-icon-node static stroke progress.
    node_icon_stroke: HashMap<NodeId, f32>,
    /// Per-icon-node animation command. Naive snapshot replay (we
    /// don't adjust `from` based on elapsed time); acceptable for
    /// dev.
    node_icon_anim: HashMap<NodeId, Command>,
    /// Per-navigator: ordered list of mounted screens. `stack[0]` is
    /// the initial route (emitted as `NavigatorAttachInitial`);
    /// `stack[1..]` emit as `NavigatorPush`.
    navigators: HashMap<NodeId, Vec<ScreenEntry>>,
    /// Reverse lookup: scope_id → navigator that owns it. Used by
    /// `release_scope` (app-initiated swipe-back) to find which
    /// navigator's stack to mutate.
    scope_to_navigator: HashMap<u64, NodeId>,
    /// Per-navigator style-slot applications. Header / title /
    /// button / body.
    nav_style_slots: HashMap<NodeId, NavStyleSlots>,
    /// Per-navigator layout attachment (root + outlet). Carries the
    /// pair the wire client needs to wire up a serialized
    /// `.layout(...)` subtree — root is inserted into the navigator
    /// container, outlet records where subsequent screens mount.
    nav_layouts: HashMap<NodeId, (NodeId, NodeId)>,
    /// Latest installed theme tokens (`InstallThemeVariables`). Stored so
    /// the snapshot replays them FIRST — before any create that resolves
    /// a token. A fresh runtime-server client replays the snapshot on a
    /// thread with no theme installed; the moment a device-side handler
    /// resolves a token (e.g. the drawer's `color-background`), the
    /// thread-local token registry is empty and `Tokenized::resolve()`
    /// panics, aborting the apply batch → blank screen. Replaying the
    /// tokens up front installs the theme on the client's replay thread.
    theme_tokens: Option<Command>,
    /// Root node from the recorder's `finish(root)`. Anchors reachability
    /// — anything not in this subtree (and not a navigator screen)
    /// gets pruned during snapshot.
    root: Option<NodeId>,
    /// Registered assets (font / image / etc.) by id. Stored verbatim
    /// so a snapshot can replay the full `RegisterAsset` command;
    /// typefaces and (eventually) styles reference these by id.
    assets: HashMap<AssetId, Command>,
    /// Registered typefaces by id. Emitted after assets in the
    /// snapshot so per-face asset lookups resolve.
    typefaces: HashMap<TypefaceId, Command>,
    /// Per-node latest `(a11y, inferred_role)` from
    /// `Command::UpdateAccessibility`. Replayed as a fresh
    /// `UpdateAccessibility` after the node's `Create*` lands so a
    /// late-joining client sees the *current* a11y state, not the
    /// initial value baked into the create command — fresh
    /// runtime-server clients receive a `SceneModel` snapshot, NOT the
    /// command log.
    node_a11y: HashMap<NodeId, (WireAccessibilityProps, Option<WireRole>)>,
    /// Per-node safe-area opt-in command (`ApplySafeAreaPadding` /
    /// `ApplyScrollViewSafeAreaInset`). Replayed after the node's
    /// `Create*` so a late-joining client re-applies the device inset
    /// (the opt-in is idempotent and resolved client-side).
    node_safe_area: HashMap<NodeId, Command>,
    /// Per-node `MarkKeepsKeyboard`, replayed after `Create*`.
    node_keeps_keyboard: HashMap<NodeId, Command>,
    /// Per-node `MarkKeyboardAvoiding`, replayed after `Create*` like the
    /// safe-area opt-in (the client observes its own keyboard).
    node_keyboard_avoid: HashMap<NodeId, Command>,
    /// Per-text-input latest `UpdateTextInputKeyboard`, replayed after the
    /// node's `Create*` so a late-joining client shows the same soft
    /// keyboard (email / phone / digits) as the live one.
    node_text_input_keyboard: HashMap<NodeId, Command>,
    /// Per-text-input latest `UpdateTextInputContentSensitivity`, replayed
    /// like the keyboard hint.
    node_content_sensitivity: HashMap<NodeId, Command>,
    /// Per-text-input latest `UpdateTextInputReturnKey`, replayed like the
    /// keyboard hint.
    node_return_key: HashMap<NodeId, Command>,
    /// Per-portal latest `SetPortalHidden`, replayed after the create so a
    /// client that connects while a kept screen is behind gets its portal
    /// hidden too.
    node_portal_hidden: HashMap<NodeId, Command>,
    /// Per-text-input / text-area latest placeholder ink
    /// (`Update*PlaceholderColor`), replayed after the create like the
    /// keyboard hint.
    node_placeholder_color: HashMap<NodeId, Command>,
    /// Per-virtualizer latest `ConfigureVirtualizerAnchor` and
    /// `SetVirtualizerContentInset`, replayed after the create so a
    /// late-joining client's list opens anchored and inset like the live
    /// one.
    node_virtualizer_anchor: HashMap<NodeId, Command>,
    node_virtualizer_inset: HashMap<NodeId, Command>,
    /// Latest host-surface background (`SetAppBackground`), scrollbar theme
    /// (`SetScrollbarTheme`), and page metadata (`SetPageMetadata`) — each
    /// single-latest (the theme SDK re-emits on swap). Replayed in the
    /// snapshot so a late-joining client themes its host surface / scrollbar
    /// and sets its document title instead of leaving them at the default.
    host_background: Option<Command>,
    /// The theme's document-root font. Latest-wins and replayed in the
    /// snapshot for the same reason the background is: a client that
    /// joins after the theme was applied must not render in the
    /// browser's default face.
    default_text_font: Option<Command>,
    scrollbar_theme: Option<Command>,
    page_metadata: Option<Command>,
    /// Every `QueryFontMetrics` asked, by id. Replayed in the snapshot
    /// (after the typefaces they may name) so a client that joins or
    /// reconnects measures each spec and answers it.
    font_queries: Vec<Command>,
    /// Registered raw CSS sheets (`RegisterRawCss`) in registration order,
    /// deduped by content (navigator chrome registers the same layout sheet
    /// on every navigator).
    raw_css: Vec<String>,
}

const LIVE_SLOTS: u8 = 12;
/// `ObserveScrollEnd`'s [`live_slot`], which a threshold update edits.
const SCROLL_END_SLOT: u8 = 11;

/// Which of a node's live-prop updates `cmd` is (see `SceneModel::node_live`).
fn live_slot(cmd: &Command) -> u8 {
    match cmd {
        Command::SetPreservesFocus { .. } => 0,
        Command::SetPressableActivation { .. } => 1,
        Command::UpdateVirtualizerLayout { .. } => 2,
        Command::UpdateTextAreaPlaceholder { .. } => 3,
        Command::UpdateTextAreaLayout { .. } => 4,
        Command::UpdateActivityIndicatorColor { .. } => 5,
        Command::SetTextSelectable { .. } => 6,
        Command::UpdateButtonIcons { .. } => 7,
        Command::UpdateLinkNewTab { .. } => 8,
        Command::UpdatePortalTarget { .. } => 9,
        Command::UpdatePortalTrapFocus { .. } => 10,
        Command::ObserveScrollEnd { .. } => SCROLL_END_SLOT,
        other => unreachable!("not a live-prop update: {other:?}"),
    }
}

/// A focusable view's retained commands (see `SceneModel::node_focus`).
#[derive(Default)]
struct FocusCmds {
    keys: Option<Command>,
    text: Option<Command>,
    own_focus: Option<Command>,
    focusable: Option<Command>,
}

impl FocusCmds {
    fn in_order(&self) -> impl Iterator<Item = &Command> {
        [&self.own_focus, &self.keys, &self.text, &self.focusable].into_iter().flatten()
    }
}

/// One entry in a navigator's mounted-screen stack.
#[derive(Clone)]
pub struct ScreenEntry {
    pub screen: NodeId,
    pub scope: ScopeId,
    pub options: WireScreenOptions,
    pub url: String,
}

/// Captures the four style-slot Apply* commands a navigator can
/// receive. Each slot stores at most one command (last-write-wins).
#[derive(Default)]
struct NavStyleSlots {
    header: Option<Command>,
    title: Option<Command>,
    button: Option<Command>,
    body: Option<Command>,
}

impl SceneModel {
    pub fn new() -> Self {
        Self::default()
    }

    /// Single entry point for the recorder: interpret a freshly
    /// emitted wire `Command` and mutate the model to reflect it.
    /// This mirrors the same state the iOS / web client will reach
    /// when they apply the same command, so on snapshot we can
    /// re-derive the equivalent command stream.
    /// Has this node been created and not yet released?
    ///
    /// The model is the recorder's record of what the CLIENT has, so
    /// this is the authority on whether an op naming `node` can mean
    /// anything on the other end. See
    /// `WireRecordingBackend::virtualizer_data_changed` for the case
    /// that needed it.
    pub fn is_live(&self, node: &NodeId) -> bool {
        self.node_create.contains_key(node)
    }

    pub fn apply(&mut self, cmd: &Command) {
        match cmd {
            // -- Create commands. Stored verbatim; later Update*
            //    commands mutate the stored copy's relevant field.
            Command::CreateView { id, .. } => {
                self.node_create.insert(*id, cmd.clone());
            }
            Command::CreateText { id, .. }
            | Command::CreateButton { id, .. }
            | Command::CreatePressable { id, .. }
            | Command::CreateReactiveAnchor { id }
            | Command::CreateImage { id, .. }
            | Command::CreateIcon { id, .. }
            | Command::CreateTextInput { id, .. }
            | Command::CreateTextArea { id, .. }
            | Command::CreateExternal { id, .. }
            | Command::CreateToggle { id, .. }
            | Command::CreateSlider { id, .. }
            | Command::CreateScrollView { id, .. }
            | Command::CreateActivityIndicator { id, .. }
            | Command::CreateLink { id, .. }
            | Command::CreatePortal { id, .. }
            | Command::CreateGraphics { id, .. }
            | Command::CreateVirtualizer { id, .. } => {
                self.node_create.insert(*id, cmd.clone());
            }
            Command::CreateNavigator { id, .. } => {
                self.node_create.insert(*id, cmd.clone());
                self.navigators.entry(*id).or_default();
            }

            // -- Tree mutation.
            Command::Insert { parent, child } => {
                self.insert_child_internal(*parent, *child);
            }
            Command::InsertMany { parent, children } => {
                for c in children {
                    self.insert_child_internal(*parent, *c);
                }
            }
            Command::ClearChildren { node } => {
                if let Some(prev) = self.children.remove(node) {
                    for c in prev {
                        self.parent_of.remove(&c);
                    }
                }
            }

            // -- Updates: mutate the stored Create command's field.
            Command::UpdateText { node, content } => {
                if let Some(Command::CreateText { content: c, .. }) =
                    self.node_create.get_mut(node)
                {
                    *c = content.clone();
                }
            }
            Command::UpdateButtonLabel { node, label } => {
                if let Some(Command::CreateButton { label: l, .. }) =
                    self.node_create.get_mut(node)
                {
                    *l = label.clone();
                }
            }
            Command::UpdateImageSrc { node, src } => {
                if let Some(Command::CreateImage { src: s, .. }) =
                    self.node_create.get_mut(node)
                {
                    *s = src.clone();
                }
            }
            Command::UpdateLinkUrl { node, url } => {
                if let Some(Command::CreateLink { url: u, .. }) =
                    self.node_create.get_mut(node)
                {
                    *u = url.clone();
                }
            }
            Command::UpdateImageHints { node, hints } => {
                if let Some(Command::CreateImage { hints: h, .. }) =
                    self.node_create.get_mut(node)
                {
                    *h = Some(hints.clone());
                }
            }
            Command::UpdateImageAlt { node, alt } => {
                if let Some(Command::CreateImage { alt: a, .. }) =
                    self.node_create.get_mut(node)
                {
                    *a = alt.clone();
                }
            }
            Command::UpdateActivityIndicatorSize { node, size } => {
                if let Some(Command::CreateActivityIndicator { size: s, .. }) =
                    self.node_create.get_mut(node)
                {
                    *s = *size;
                }
            }
            Command::UpdateIconColor { node, color } => {
                if let Some(Command::CreateIcon { color: c, .. }) =
                    self.node_create.get_mut(node)
                {
                    *c = Some(color.clone());
                }
            }
            Command::UpdateIconData { node, data } => {
                if let Some(Command::CreateIcon { data: d, .. }) =
                    self.node_create.get_mut(node)
                {
                    *d = data.clone();
                }
            }
            Command::UpdateIconStroke { node, progress } => {
                self.node_icon_stroke.insert(*node, *progress);
            }
            Command::AnimateIconStroke { node, .. } => {
                self.node_icon_anim.insert(*node, cmd.clone());
            }
            Command::UpdateTextInputValue { node, value } => {
                if let Some(Command::CreateTextInput { initial_value: v, .. }) =
                    self.node_create.get_mut(node)
                {
                    *v = value.clone();
                }
            }
            Command::UpdateTextInputSecure { node, secure } => {
                // Fold the live mask into the snapshot create so a late-joining
                // AAS client renders the input in its current secure state.
                if let Some(Command::CreateTextInput { secure: s, .. }) =
                    self.node_create.get_mut(node)
                {
                    *s = *secure;
                }
            }
            Command::UpdateTextInputPlaceholder { node, placeholder } => {
                if let Some(Command::CreateTextInput { placeholder: p, .. }) =
                    self.node_create.get_mut(node)
                {
                    *p = placeholder.clone();
                }
            }
            Command::UpdateTextAreaValue { node, value } => {
                if let Some(Command::CreateTextArea { initial_value: v, .. }) =
                    self.node_create.get_mut(node)
                {
                    *v = value.clone();
                }
            }
            Command::UpdateToggleValue { node, value } => {
                if let Some(Command::CreateToggle { initial_value: v, .. }) =
                    self.node_create.get_mut(node)
                {
                    *v = *value;
                }
            }
            Command::UpdateSliderValue { node, value } => {
                if let Some(Command::CreateSlider { initial_value: v, .. }) =
                    self.node_create.get_mut(node)
                {
                    *v = *value;
                }
            }
            Command::SetFocusable { node, .. } => {
                self.node_focus.entry(*node).or_default().focusable = Some(cmd.clone());
            }
            Command::InstallViewKeyHandlers { node, .. } => {
                self.node_focus.entry(*node).or_default().keys = Some(cmd.clone());
            }
            Command::InstallViewTextHandler { node, .. } => {
                self.node_focus.entry(*node).or_default().text = Some(cmd.clone());
            }
            Command::InstallOwnFocusHandler { node, .. } => {
                self.node_focus.entry(*node).or_default().own_focus = Some(cmd.clone());
            }
            Command::SetDisabled { node, disabled } => {
                self.node_disabled.insert(*node, *disabled);
            }

            // Per-frame animation ticks intentionally don't update the
            // scene model. They're transient writes whose only role is
            // to drive the next frame's render. Reconnecting clients
            // get the snapshot's static state plus whatever live ticks
            // fire after they attach — no value in catching them up to
            // a frozen mid-animation frame from before they connected.
            Command::SetAnimatedF32 { .. } | Command::SetAnimatedColor { .. } => {}

            // -- Styles.
            Command::RegisterStyle { id, rules } => {
                self.styles.insert(*id, rules.clone());
                // A re-register of a previously-retired id supersedes the
                // retired copy (live registry wins).
                self.retired_styles.remove(id);
            }
            Command::UnregisterStyle { id } => {
                // If a live node still applies this style, retain its rules
                // so the snapshot can re-register before the node's
                // `ApplyStyle` replays. Otherwise drop it outright. This is
                // the fix for the `UnknownStyle` / all-white-screenshot
                // bug: an unregistered-but-still-applied style must survive
                // into the snapshot.
                if let Some(rules) = self.styles.remove(id) {
                    if self.style_id_referenced(*id) {
                        self.retired_styles.insert(*id, rules);
                    }
                }
            }
            Command::ApplyStyle { node, .. }
            | Command::ApplyStyledStates { node, .. }
            | Command::ApplyStyledVariants { node, .. } => {
                self.node_style.insert(*node, cmd.clone());
            }
            Command::MarkContainer { node } => {
                self.node_container.insert(*node);
            }
            Command::SetAnchor { node, .. } => {
                self.node_anchor.insert((*node, 0), cmd.clone());
            }
            Command::SetScrollMarginTop { node, .. } => {
                self.node_anchor.insert((*node, 1), cmd.clone());
            }
            Command::SetScrollPaddingTop { node, .. } => {
                self.node_anchor.insert((*node, 2), cmd.clone());
            }
            Command::SetPreservesFocus { node, .. }
            | Command::SetPressableActivation { node, .. }
            | Command::UpdateVirtualizerLayout { node, .. }
            | Command::UpdateTextAreaPlaceholder { node, .. }
            | Command::UpdateTextAreaLayout { node, .. }
            | Command::UpdateActivityIndicatorColor { node, .. }
            | Command::SetTextSelectable { node, .. }
            | Command::UpdateButtonIcons { node, .. }
            | Command::UpdateLinkNewTab { node, .. }
            | Command::UpdatePortalTarget { node, .. }
            | Command::UpdatePortalTrapFocus { node, .. }
            | Command::ObserveScrollEnd { node, .. } => {
                self.node_live.insert((*node, live_slot(cmd)), cmd.clone());
            }
            // The range goes into the create, so the replayed value isn't
            // clamped by the mount-time one.
            Command::UpdateSliderRange { node, min, max, step } => {
                if let Some(Command::CreateSlider { min: lo, max: hi, step: s, .. }) =
                    self.node_create.get_mut(node)
                {
                    (*lo, *hi, *s) = (*min, *max, *step);
                }
            }
            Command::UpdateKeyboardAvoiding { node, behavior, animated } => {
                self.node_keyboard_avoid.insert(
                    *node,
                    Command::MarkKeyboardAvoiding { node: *node, behavior: *behavior, animated: *animated },
                );
            }
            // Folded into the observer, so a replay installs it once.
            Command::UpdateScrollEndThreshold { node, px } => {
                let observe = (*node, SCROLL_END_SLOT);
                if let Some(Command::ObserveScrollEnd { threshold, .. }) = self.node_live.get_mut(&observe) {
                    *threshold = *px;
                }
            }
            Command::UpdateVirtualizerStartThreshold { node, px } => {
                if let Some(Command::ConfigureVirtualizerAnchor { start_reached_threshold, .. }) =
                    self.node_virtualizer_anchor.get_mut(node)
                {
                    *start_reached_threshold = *px;
                }
            }
            Command::AttachStates { node } => {
                self.node_attach_states.insert(*node);
            }
            Command::OnNodeUnstyled { node } => {
                self.node_style.remove(node);
                // The unstyled node may have been the last referent of a
                // retired style — drop any retired rules now unreferenced.
                self.gc_retired_styles();
            }

            // -- Presence.
            Command::ApplyPresence { node, .. } => {
                self.node_presence.insert(*node, cmd.clone());
            }

            // -- Navigator control plane.
            Command::NavigatorAttachInitial {
                navigator,
                screen,
                scope,
                options,
            } => {
                let entry = ScreenEntry {
                    screen: *screen,
                    scope: *scope,
                    options: options.clone(),
                    url: String::new(),
                };
                let stack = self.navigators.entry(*navigator).or_default();
                stack.clear();
                stack.push(entry);
                self.scope_to_navigator.insert(scope.0, *navigator);
            }
            Command::NavigatorPush {
                navigator,
                screen,
                scope,
                options,
                url,
                ..
            } => {
                let entry = ScreenEntry {
                    screen: *screen,
                    scope: *scope,
                    options: options.clone(),
                    url: url.clone(),
                };
                self.navigators.entry(*navigator).or_default().push(entry);
                self.scope_to_navigator.insert(scope.0, *navigator);
            }
            Command::NavigatorPop { navigator, count } => {
                if let Some(stack) = self.navigators.get_mut(navigator) {
                    for _ in 0..*count {
                        if stack.len() <= 1 {
                            break;
                        }
                        if let Some(popped) = stack.pop() {
                            self.scope_to_navigator.remove(&popped.scope.0);
                        }
                    }
                }
            }
            Command::NavigatorReplace {
                navigator,
                screen,
                scope,
                options,
                url,
                ..
            } => {
                let entry = ScreenEntry {
                    screen: *screen,
                    scope: *scope,
                    options: options.clone(),
                    url: url.clone(),
                };
                let stack = self.navigators.entry(*navigator).or_default();
                if let Some(prev) = stack.pop() {
                    self.scope_to_navigator.remove(&prev.scope.0);
                }
                stack.push(entry);
                self.scope_to_navigator.insert(scope.0, *navigator);
            }
            Command::NavigatorReset {
                navigator,
                screen,
                scope,
                options,
                url,
                ..
            } => {
                let entry = ScreenEntry {
                    screen: *screen,
                    scope: *scope,
                    options: options.clone(),
                    url: url.clone(),
                };
                let stack = self.navigators.entry(*navigator).or_default();
                for prev in stack.drain(..) {
                    self.scope_to_navigator.remove(&prev.scope.0);
                }
                stack.push(entry);
                self.scope_to_navigator.insert(scope.0, *navigator);
            }
            Command::NavigatorSelect {
                navigator,
                screen,
                scope,
                options,
                url,
            } => {
                // Select replaces the navigator's single visible screen
                // without draining a stack — semantically a single-slot
                // swap. We model this the same as a one-entry reset:
                // drop the previous active entry, push the new one.
                // (Select-style navigators don't carry a multi-entry
                // stack in this model.)
                let entry = ScreenEntry {
                    screen: *screen,
                    scope: *scope,
                    options: options.clone(),
                    url: url.clone(),
                };
                let stack = self.navigators.entry(*navigator).or_default();
                for prev in stack.drain(..) {
                    self.scope_to_navigator.remove(&prev.scope.0);
                }
                stack.push(entry);
                self.scope_to_navigator.insert(scope.0, *navigator);
            }
            Command::AttachNavigatorLayout {
                navigator,
                root,
                outlet,
            } => {
                self.nav_layouts.insert(*navigator, (*root, *outlet));
            }
            Command::ApplyNavigatorHeaderStyle { navigator, .. } => {
                self.nav_style_slots.entry(*navigator).or_default().header = Some(cmd.clone());
            }
            Command::ApplyNavigatorTitleStyle { navigator, .. } => {
                self.nav_style_slots.entry(*navigator).or_default().title = Some(cmd.clone());
            }
            Command::ApplyNavigatorButtonStyle { navigator, .. } => {
                self.nav_style_slots.entry(*navigator).or_default().button = Some(cmd.clone());
            }
            Command::ApplyNavigatorBodyStyle { navigator, .. } => {
                self.nav_style_slots.entry(*navigator).or_default().body = Some(cmd.clone());
            }

            Command::VirtualizerDataChanged { node, keys, size, .. } => {
                // The stored create carries the data as it is NOW, so a
                // late-joining client's list opens with the current keys
                // and sizes.
                if let Some(Command::CreateVirtualizer { initial_keys, initial_size, .. }) =
                    self.node_create.get_mut(node)
                {
                    *initial_keys = keys.clone();
                    *initial_size = size.clone();
                }
            }
            // Rows are not snapshotted: a client's virtualizer asks for
            // the rows it shows (`AppToDev::VirtualizerMountItem`), and
            // handle scrolls are transient.
            Command::VirtualizerAttachItem { .. }
            | Command::VirtualizerScrollToIndex { .. }
            | Command::VirtualizerScrollTo { .. }
            | Command::VirtualizerScrollToEnd { .. }
            | Command::VirtualizerHoldLeading { .. } => {}
            Command::ConfigureVirtualizerAnchor { node, .. } => {
                self.node_virtualizer_anchor.insert(*node, cmd.clone());
            }
            Command::SetVirtualizerContentInset { node, .. } => {
                self.node_virtualizer_inset.insert(*node, cmd.clone());
            }

            Command::Finish { root } => {
                self.root = Some(*root);
            }
            Command::ReleaseNode { node } => {
                self.forget_node(*node);
                // Releasing this node may have removed the last referent of
                // a retired style — collect any now-unreferenced rules.
                self.gc_retired_styles();
            }
            Command::ReleaseSubtree { root, nodes } => {
                // Off its parent's child list too, so a snapshot cannot
                // emit an `Insert` naming a node it no longer creates.
                if let Some(parent) = self.parent_of.get(root).copied() {
                    if let Some(siblings) = self.children.get_mut(&parent) {
                        siblings.retain(|c| c != root);
                    }
                }
                for node in nodes {
                    self.forget_node(*node);
                }
                self.gc_retired_styles();
            }
            Command::InstallThemeVariables { .. } => {
                // Store the latest theme tokens so the snapshot can replay
                // them FIRST (see `theme_tokens` + `snapshot_commands`). A
                // fresh client must install the theme on its replay thread
                // before any create that resolves a token (e.g. the drawer
                // handler's `color-background`), or it panics → blank.
                self.theme_tokens = Some(cmd.clone());
            }

            // -- Assets / typefaces. Stored verbatim so the snapshot
            //    can replay them on reconnect in the right order
            //    (assets first, typefaces second, styles third).
            Command::RegisterAsset { id, .. } => {
                self.assets.insert(*id, cmd.clone());
            }
            Command::UnregisterAsset { id, .. } => {
                self.assets.remove(id);
            }
            Command::RegisterTypeface { id, .. } => {
                self.typefaces.insert(*id, cmd.clone());
            }
            Command::UnregisterTypeface { id } => {
                self.typefaces.remove(id);
            }

            // -- Accessibility. Track latest per-node a11y so a fresh
            //    client's snapshot replay sees the current state.
            Command::UpdateAccessibility {
                id,
                a11y,
                inferred_role,
            } => {
                self.node_a11y.insert(*id, (a11y.clone(), *inferred_role));
            }
            // -- Safe-area opt-in. Persist per node so a fresh client's
            //    snapshot re-applies it (resolved against the client's
            //    own device insets).
            Command::ApplySafeAreaPadding { node, .. }
            | Command::ApplyScrollViewSafeAreaInset { node, .. } => {
                self.node_safe_area.insert(*node, cmd.clone());
            }
            Command::MarkKeepsKeyboard { node } => {
                self.node_keeps_keyboard.insert(*node, cmd.clone());
            }
            Command::MarkKeyboardAvoiding { node, .. } => {
                self.node_keyboard_avoid.insert(*node, cmd.clone());
            }
            Command::UpdateTextInputKeyboard { node, .. } => {
                self.node_text_input_keyboard.insert(*node, cmd.clone());
            }
            Command::UpdateTextInputContentSensitivity { node, .. } => {
                self.node_content_sensitivity.insert(*node, cmd.clone());
            }
            Command::UpdateTextInputReturnKey { node, .. } => {
                self.node_return_key.insert(*node, cmd.clone());
            }
            Command::SetPortalHidden { node, .. } => {
                self.node_portal_hidden.insert(*node, cmd.clone());
            }
            Command::UpdateTextInputPlaceholderColor { node, .. }
            | Command::UpdateTextAreaPlaceholderColor { node, .. } => {
                self.node_placeholder_color.insert(*node, cmd.clone());
            }
            // Live-region announcements are transient — they fire once
            // when posted and don't have a persistent identity to
            // replay. Skip from the snapshot the same way virtualizer
            // data-changed is skipped (a fresh client doesn't need to
            // re-hear past announcements).
            Command::AnnounceForAccessibility { .. } => {}
            // A focus move is the client's state at that moment; a client
            // joining later starts unfocused, as a fresh page does.
            Command::FocusView { .. } | Command::BlurView { .. } => {}

            // -- Host surface / document chrome. Single-latest each (the
            //    theme SDK re-emits on swap); raw CSS accumulates, deduped
            //    by content. Replayed in the snapshot so a fresh client
            //    themes its host surface and sets its document metadata.
            Command::SetAppBackground { .. } => {
                self.host_background = Some(cmd.clone());
            }
            Command::SetDefaultTextFont { .. } => {
                self.default_text_font = Some(cmd.clone());
            }
            Command::SetScrollbarTheme { .. } => {
                self.scrollbar_theme = Some(cmd.clone());
            }
            Command::SetPageMetadata { .. } => {
                self.page_metadata = Some(cmd.clone());
            }
            Command::RegisterRawCss { css } => {
                if !self.raw_css.iter().any(|existing| existing == css) {
                    self.raw_css.push(css.clone());
                }
            }
            Command::QueryFontMetrics { id, .. } => {
                let asked = self
                    .font_queries
                    .iter()
                    .any(|q| matches!(q, Command::QueryFontMetrics { id: known, .. } if known == id));
                if !asked {
                    self.font_queries.push(cmd.clone());
                }
            }
            // `Command` is `#[non_exhaustive]`; every variant this crate
            // knows is handled above.
            _ => {}
        }
    }

    /// `root` and every node under it, as the model has them assembled
    /// (root first, then depth-first). The recorder takes this at
    /// `release_subtree`, before the subtree's teardown detaches
    /// anything.
    pub fn subtree(&self, root: NodeId) -> Vec<NodeId> {
        let mut out = Vec::new();
        let mut stack = vec![root];
        while let Some(node) = stack.pop() {
            out.push(node);
            if let Some(kids) = self.children.get(&node) {
                stack.extend(kids.iter().rev().copied());
            }
        }
        out
    }

    /// Drop everything the model keeps for `node`, except its entry in
    /// its parent's child list (`ReleaseSubtree` detaches its root
    /// itself).
    fn forget_node(&mut self, node: NodeId) {
        self.node_create.remove(&node);
        self.children.remove(&node);
        self.parent_of.remove(&node);
        self.node_style.remove(&node);
        self.node_container.remove(&node);
        for kind in 0..3 {
            self.node_anchor.remove(&(node, kind));
        }
        self.node_attach_states.remove(&node);
        self.node_disabled.remove(&node);
        self.node_live.retain(|(n, _), _| *n != node);
        self.node_focus.remove(&node);
        self.node_presence.remove(&node);
        self.node_icon_stroke.remove(&node);
        self.node_icon_anim.remove(&node);
        self.node_a11y.remove(&node);
        self.node_safe_area.remove(&node);
        self.node_keeps_keyboard.remove(&node);
        self.node_keyboard_avoid.remove(&node);
        self.node_text_input_keyboard.remove(&node);
        self.node_content_sensitivity.remove(&node);
        self.node_return_key.remove(&node);
        self.node_portal_hidden.remove(&node);
        self.node_placeholder_color.remove(&node);
        self.node_virtualizer_anchor.remove(&node);
        self.node_virtualizer_inset.remove(&node);
        self.navigators.remove(&node);
        self.nav_style_slots.remove(&node);
        self.nav_layouts.remove(&node);
        self.scope_to_navigator.retain(|_, nav| *nav != node);
    }

    fn insert_child_internal(&mut self, parent: NodeId, child: NodeId) {
        // Re-parent: drop the child's previous parent association so
        // it doesn't appear twice in the snapshot's Insert sequence.
        if let Some(prev_parent) = self.parent_of.remove(&child) {
            if let Some(siblings) = self.children.get_mut(&prev_parent) {
                siblings.retain(|c| *c != child);
            }
        }
        self.children.entry(parent).or_default().push(child);
        self.parent_of.insert(child, parent);
    }

    // -----------------------------------------------------------------
    // Snapshot serialization
    // -----------------------------------------------------------------

    /// Build a fresh command stream that, applied to an empty client
    /// from scratch, reproduces the current scene. Order matters:
    /// styles must be registered before they're applied; nodes must
    /// exist before they're inserted or referenced as a navigator
    /// screen.
    ///
    /// Emit order:
    ///   0. `RegisterAsset` for every live asset, then
    ///      `RegisterTypeface` for every live typeface (faces
    ///      reference assets by id, so the order matters).
    ///   1. `RegisterStyle` for every live style.
    ///   2. `Create*` for every reachable node.
    ///   3. `Insert` for every parent→child edge.
    ///   4. Per-node style applications, state attach, disabled,
    ///      presence, icon stroke / animation, overlay backdrop
    ///      style.
    ///   5. Per-navigator: `NavigatorAttachInitial` + `NavigatorPush`,
    ///      then style-slot applications.
    ///   6. `Finish { root }` if a root was set.
    /// StyleIds a single `ApplyStyle` / `ApplyStyledStates` /
    /// `ApplyStyledVariants` command references (the base style plus any
    /// overlay styles). Empty for other commands.
    fn style_ids_of(cmd: &Command) -> Vec<StyleId> {
        match cmd {
            Command::ApplyStyle { style, .. } => vec![*style],
            Command::ApplyStyledStates { base, overlays, .. } => {
                let mut v = Vec::with_capacity(1 + overlays.len());
                v.push(*base);
                v.extend(overlays.iter().map(|(_, sid)| *sid));
                v
            }
            Command::ApplyStyledVariants { base, states, breakpoints, containers, .. } => {
                let mut v =
                    Vec::with_capacity(1 + states.len() + breakpoints.len() + containers.len());
                v.push(*base);
                v.extend(states.iter().map(|(_, sid)| *sid));
                v.extend(breakpoints.iter().map(|(_, sid)| *sid));
                v.extend(containers.iter().map(|(_, sid)| *sid));
                v
            }
            _ => Vec::new(),
        }
    }

    /// Is `id` referenced by any node's current `node_style` command?
    fn style_id_referenced(&self, id: StyleId) -> bool {
        self.node_style
            .values()
            .any(|cmd| Self::style_ids_of(cmd).contains(&id))
    }

    /// Drop retired style rules no node references any more. Bounds the
    /// `retired_styles` map across long sessions (many theme swaps /
    /// hot-reloads) so it can't grow without limit.
    fn gc_retired_styles(&mut self) {
        if self.retired_styles.is_empty() {
            return;
        }
        let referenced: HashSet<StyleId> = self
            .node_style
            .values()
            .flat_map(Self::style_ids_of)
            .collect();
        self.retired_styles.retain(|id, _| referenced.contains(id));
    }

    pub fn snapshot_commands(&self) -> Vec<Command> {
        let reachable = self.compute_reachable();
        let mut out = Vec::new();

        // Theme tokens FIRST — before any create that resolves a token
        // (e.g. the drawer handler's `color-background`). The client
        // installs them on its replay thread; without this a fresh client
        // panics on the first device-side token resolve → blank screen.
        if let Some(tokens) = &self.theme_tokens {
            out.push(tokens.clone());
        }

        // Host surface / document chrome — independent of the node tree, so
        // emit early. A late-joining client themes its host surface and
        // scrollbar, sets its document metadata, and registers any raw CSS
        // before the tree replays, instead of leaving them at the default.
        if let Some(font) = &self.default_text_font {
            out.push(font.clone());
        }
        if let Some(bg) = &self.host_background {
            out.push(bg.clone());
        }
        if let Some(scrollbar) = &self.scrollbar_theme {
            out.push(scrollbar.clone());
        }
        if let Some(meta) = &self.page_metadata {
            out.push(meta.clone());
        }
        for css in &self.raw_css {
            out.push(Command::RegisterRawCss { css: css.clone() });
        }

        // 0. Assets, then typefaces. Snapshot order matters: each
        //    typeface face references an asset by id.
        let mut asset_ids: Vec<AssetId> = self.assets.keys().copied().collect();
        asset_ids.sort_by_key(|a| a.0);
        for id in asset_ids {
            if let Some(c) = self.assets.get(&id) {
                out.push(c.clone());
            }
        }
        let mut typeface_ids: Vec<TypefaceId> = self.typefaces.keys().copied().collect();
        typeface_ids.sort_by_key(|t| t.0);
        for id in typeface_ids {
            if let Some(c) = self.typefaces.get(&id) {
                out.push(c.clone());
            }
        }
        // Font metrics questions, after the typefaces a spec may name, so
        // the client measures the registered face.
        out.extend(self.font_queries.iter().cloned());

        // 1. Styles. Emit every live style, plus any *retired* style
        //    (unregistered while still applied to a live node) so the
        //    node's retained `ApplyStyle` in step 4a has a registration to
        //    resolve against. Skipping the retired ones is exactly what
        //    produced the `UnknownStyle` replay bail / all-white
        //    screenshot.
        let mut style_ids: Vec<StyleId> = self
            .styles
            .keys()
            .chain(self.retired_styles.keys())
            .copied()
            .collect();
        style_ids.sort_by_key(|s| s.0);
        style_ids.dedup();
        for id in style_ids {
            // Live registry wins over a retired copy of the same id.
            if let Some(rules) = self.styles.get(&id).or_else(|| self.retired_styles.get(&id)) {
                out.push(Command::RegisterStyle {
                    id,
                    rules: rules.clone(),
                });
            }
        }

        // 2. Node creates. Sort for determinism.
        let mut node_ids: Vec<NodeId> = self
            .node_create
            .keys()
            .filter(|id| reachable.contains(id))
            .copied()
            .collect();
        node_ids.sort_by_key(|n| n.0);
        for id in &node_ids {
            if let Some(cmd) = self.node_create.get(id) {
                out.push(cmd.clone());
            }
        }

        // 3. Insert edges. Iterate parents in node-id order; emit
        //    each parent's children in original Insert order.
        for parent in &node_ids {
            if let Some(kids) = self.children.get(parent) {
                for child in kids {
                    if reachable.contains(child) {
                        out.push(Command::Insert {
                            parent: *parent,
                            child: *child,
                        });
                    }
                }
            }
        }

        // 4a. Container contexts, then style applications.
        for id in &node_ids {
            if self.node_container.contains(id) {
                out.push(Command::MarkContainer { node: *id });
            }
            // In-page anchor name and offsets: attributes of the node,
            // order-free against its children and styles.
            for kind in 0..3 {
                if let Some(cmd) = self.node_anchor.get(&(*id, kind)) {
                    out.push(cmd.clone());
                }
            }
        }
        for id in &node_ids {
            if let Some(cmd) = self.node_style.get(id) {
                out.push(cmd.clone());
            }
        }
        // 4b. State attach.
        for id in &node_ids {
            if self.node_attach_states.contains(id) {
                out.push(Command::AttachStates { node: *id });
            }
        }
        // 4c. Disabled.
        for id in &node_ids {
            if let Some(&d) = self.node_disabled.get(id) {
                out.push(Command::SetDisabled {
                    node: *id,
                    disabled: d,
                });
            }
        }
        // 4c'. A focusable view's handlers, then its focusability.
        for id in &node_ids {
            if let Some(f) = self.node_focus.get(id) {
                out.extend(f.in_order().cloned());
            }
        }
        // 4d. Presence.
        for id in &node_ids {
            if let Some(cmd) = self.node_presence.get(id) {
                out.push(cmd.clone());
            }
        }
        // 4e. Icon stroke + animation.
        for id in &node_ids {
            if let Some(&p) = self.node_icon_stroke.get(id) {
                out.push(Command::UpdateIconStroke {
                    node: *id,
                    progress: p,
                });
            }
            if let Some(cmd) = self.node_icon_anim.get(id) {
                out.push(cmd.clone());
            }
        }
        // 4f. Live a11y override. The node's `Create*` already
        // carries the *initial* a11y bag, but any subsequent
        // reactive a11y update replaces it via
        // `Command::UpdateAccessibility`. Replay the latest one so a
        // late-joining client mirrors the current state, not the
        // initial bag.
        for id in &node_ids {
            if let Some((a11y, inferred_role)) = self.node_a11y.get(id) {
                out.push(Command::UpdateAccessibility {
                    id: *id,
                    a11y: a11y.clone(),
                    inferred_role: *inferred_role,
                });
            }
        }
        // 4f½. Latest live-prop updates, in a fixed order per node.
        for id in &node_ids {
            for slot in 0..LIVE_SLOTS {
                if let Some(cmd) = self.node_live.get(&(*id, slot)) {
                    out.push(cmd.clone());
                }
            }
        }
        // 4g. Safe-area opt-in. Re-applied after Create so the client
        // backend resolves the current device inset (the recorder has
        // none). Idempotent — replaying it just re-sets the same extra.
        for id in &node_ids {
            if let Some(cmd) = self.node_safe_area.get(id) {
                out.push(cmd.clone());
            }
            if let Some(cmd) = self.node_keeps_keyboard.get(id) {
                out.push(cmd.clone());
            }
            if let Some(cmd) = self.node_keyboard_avoid.get(id) {
                out.push(cmd.clone());
            }
            if let Some(cmd) = self.node_text_input_keyboard.get(id) {
                out.push(cmd.clone());
            }
            if let Some(cmd) = self.node_content_sensitivity.get(id) {
                out.push(cmd.clone());
            }
            if let Some(cmd) = self.node_return_key.get(id) {
                out.push(cmd.clone());
            }
            if let Some(cmd) = self.node_portal_hidden.get(id) {
                out.push(cmd.clone());
            }
            if let Some(cmd) = self.node_placeholder_color.get(id) {
                out.push(cmd.clone());
            }
            if let Some(cmd) = self.node_virtualizer_anchor.get(id) {
                out.push(cmd.clone());
            }
            if let Some(cmd) = self.node_virtualizer_inset.get(id) {
                out.push(cmd.clone());
            }
        }
        // 5. Navigators.
        let mut nav_ids: Vec<NodeId> = self.navigators.keys().copied().collect();
        nav_ids.sort_by_key(|n| n.0);
        for nav_id in &nav_ids {
            let Some(stack) = self.navigators.get(nav_id) else {
                continue;
            };
            // AttachNavigatorLayout has to land before
            // NavigatorAttachInitial — the wire client sets the
            // navigator's outlet inside attach_layout, and
            // attach_initial mounts the screen into that outlet.
            // Reversed, the screen would end up in the bare
            // container alongside (or on top of) the layout's
            // sidebar.
            if let Some(&(root, outlet)) = self.nav_layouts.get(nav_id) {
                out.push(Command::AttachNavigatorLayout {
                    navigator: *nav_id,
                    root,
                    outlet,
                });
            }
            for (i, entry) in stack.iter().enumerate() {
                if i == 0 {
                    out.push(Command::NavigatorAttachInitial {
                        navigator: *nav_id,
                        screen: entry.screen,
                        scope: entry.scope,
                        options: entry.options.clone(),
                    });
                } else {
                    out.push(Command::NavigatorPush {
                        navigator: *nav_id,
                        screen: entry.screen,
                        scope: entry.scope,
                        options: entry.options.clone(),
                        url: entry.url.clone(),
                        // restore=true signals to web backends not to
                        // touch `history.pushState` (the browser
                        // already has these URLs from its own
                        // history). Native backends ignore.
                        restore: true,
                    });
                }
            }
            if let Some(slots) = self.nav_style_slots.get(nav_id) {
                for slot in [
                    &slots.header,
                    &slots.title,
                    &slots.button,
                    &slots.body,
                ] {
                    if let Some(cmd) = slot {
                        out.push(cmd.clone());
                    }
                }
            }
        }

        // 6. Finish.
        if let Some(root) = self.root {
            out.push(Command::Finish { root });
        }

        out
    }

    /// Walk the live tree from the finish-root plus every navigator's
    /// stack of screens; everything not reachable is pruned from the
    /// snapshot. Orphans typically come from popped screens or
    /// dismissed overlays.
    fn compute_reachable(&self) -> HashSet<NodeId> {
        let mut reachable = HashSet::new();
        let mut stack: Vec<NodeId> = Vec::new();

        if let Some(root) = self.root {
            stack.push(root);
        }
        // Navigators themselves and their currently-mounted screens
        // are always reachable, even if they aren't connected via
        // `Insert` to the finish-root (e.g. host-attached
        // navigators on native).
        for (nav_id, screens) in &self.navigators {
            stack.push(*nav_id);
            for entry in screens {
                stack.push(entry.screen);
            }
        }
        // Navigator layouts: the layout's root + its subtree only
        // reach the snapshot via this stash. Without it the layout
        // is pruned and `AttachNavigatorLayout` ships with NodeIds
        // the client has never seen → `UnknownNode` on replay.
        for (root, _outlet) in self.nav_layouts.values() {
            stack.push(*root);
        }

        while let Some(id) = stack.pop() {
            if !reachable.insert(id) {
                continue;
            }
            if let Some(kids) = self.children.get(&id) {
                for c in kids {
                    if !reachable.contains(c) {
                        stack.push(*c);
                    }
                }
            }
        }
        reachable
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wire::{
        WireAssetSource, WireAssetTag, WireFontWeight, WireFontStyle, WireSystemFallback,
        WireTypefaceFace,
    };

    fn register_asset(id: u64, kind: WireAssetTag) -> Command {
        Command::RegisterAsset {
            id: wire::AssetId(id),
            kind,
            source: WireAssetSource::Bundled {
                path: format!("path/{id}.bin"),
            },
        }
    }

    fn register_typeface(id: u64, family: &str, face_asset_id: u64) -> Command {
        Command::RegisterTypeface {
            id: wire::TypefaceId(id),
            family_name: family.to_string(),
            faces: vec![WireTypefaceFace {
                weight: WireFontWeight::Regular,
                style: WireFontStyle::Normal,
                asset: wire::AssetId(face_asset_id),
            }],
            fallback: WireSystemFallback::SansSerif,
        }
    }

    fn register_style(id: u64) -> Command {
        Command::RegisterStyle {
            id: wire::StyleId(id),
            rules: WireStyleRules::default(),
        }
    }

    fn variant_name(cmd: &Command) -> &'static str {
        match cmd {
            Command::RegisterAsset { .. } => "RegisterAsset",
            Command::RegisterTypeface { .. } => "RegisterTypeface",
            Command::RegisterStyle { .. } => "RegisterStyle",
            _ => "Other",
        }
    }

    #[test]
    fn snapshot_emits_assets_before_typefaces_before_styles() {
        let mut model = SceneModel::new();
        // Apply in arbitrary order — snapshot ordering is what we
        // care about, not insert order.
        model.apply(&register_style(10));
        model.apply(&register_typeface(20, "Inter", 1));
        model.apply(&register_asset(1, WireAssetTag::Font));

        let snap = model.snapshot_commands();
        let kinds: Vec<&'static str> = snap.iter().map(variant_name).collect();

        let asset_idx = kinds.iter().position(|k| *k == "RegisterAsset").unwrap();
        let typeface_idx = kinds.iter().position(|k| *k == "RegisterTypeface").unwrap();
        let style_idx = kinds.iter().position(|k| *k == "RegisterStyle").unwrap();
        assert!(asset_idx < typeface_idx, "assets must come before typefaces");
        assert!(typeface_idx < style_idx, "typefaces must come before styles");
    }

    #[test]
    fn snapshot_preserves_full_asset_command() {
        let mut model = SceneModel::new();
        model.apply(&register_asset(7, WireAssetTag::Font));
        let snap = model.snapshot_commands();
        let asset = snap
            .iter()
            .find(|c| matches!(c, Command::RegisterAsset { .. }))
            .expect("RegisterAsset should appear in snapshot");
        match asset {
            Command::RegisterAsset { id, kind, source } => {
                assert_eq!(*id, wire::AssetId(7));
                assert_eq!(*kind, WireAssetTag::Font);
                match source {
                    WireAssetSource::Bundled { path } => assert_eq!(path, "path/7.bin"),
                    _ => panic!("expected Bundled source"),
                }
            }
            _ => unreachable!(),
        }
    }

    #[test]
    fn unregister_removes_from_snapshot() {
        let mut model = SceneModel::new();
        model.apply(&register_asset(1, WireAssetTag::Font));
        model.apply(&register_typeface(2, "Inter", 1));

        // Sanity: both present.
        let snap = model.snapshot_commands();
        assert!(snap.iter().any(|c| matches!(c, Command::RegisterAsset { .. })));
        assert!(snap.iter().any(|c| matches!(c, Command::RegisterTypeface { .. })));

        model.apply(&Command::UnregisterAsset {
            id: wire::AssetId(1),
            kind: WireAssetTag::Font,
        });
        model.apply(&Command::UnregisterTypeface {
            id: wire::TypefaceId(2),
        });

        let snap = model.snapshot_commands();
        assert!(!snap.iter().any(|c| matches!(c, Command::RegisterAsset { .. })));
        assert!(!snap.iter().any(|c| matches!(c, Command::RegisterTypeface { .. })));
    }

    #[test]
    fn re_registering_overwrites_in_place() {
        // Hot-reload re-registers the same id with potentially-new
        // source data. Snapshot should reflect the latest, not both.
        let mut model = SceneModel::new();
        model.apply(&register_asset(1, WireAssetTag::Font));
        let updated = Command::RegisterAsset {
            id: wire::AssetId(1),
            kind: WireAssetTag::Font,
            source: WireAssetSource::Remote {
                url: "https://cdn.example.com/new.ttf".to_string(),
            },
        };
        model.apply(&updated);

        let snap = model.snapshot_commands();
        let assets: Vec<_> = snap
            .iter()
            .filter(|c| matches!(c, Command::RegisterAsset { .. }))
            .collect();
        assert_eq!(assets.len(), 1, "exactly one entry per asset id");
        match assets[0] {
            Command::RegisterAsset { source, .. } => match source {
                WireAssetSource::Remote { url } => {
                    assert_eq!(url, "https://cdn.example.com/new.ttf");
                }
                _ => panic!("expected Remote (the latest registration)"),
            },
            _ => unreachable!(),
        }
    }

    /// Build a reachable node + a style applied to it, then unregister
    /// the style. Models the field scenario: an idea-ui / raw-primitive
    /// stylesheet whose `Rc` drops (scope teardown) emits
    /// `UnregisterStyle` while the styled node is still live.
    fn model_with_styled_node_then_unregister(style_id: u64) -> SceneModel {
        let mut model = SceneModel::new();
        let node = wire::NodeId(1);
        model.apply(&Command::CreateView {
            id: node,
            a11y: Default::default(),
        });
        model.apply(&register_style(style_id));
        model.apply(&Command::ApplyStyle {
            node,
            style: wire::StyleId(style_id),
        });
        // Node is the finish-root so reachability keeps it (and its
        // ApplyStyle) in the snapshot.
        model.apply(&Command::Finish { root: node });
        // Stylesheet torn down while the node still references it.
        model.apply(&Command::UnregisterStyle {
            id: wire::StyleId(style_id),
        });
        model
    }

    /// E3 regression: a style unregistered while still applied to a live
    /// node MUST stay registerable in the snapshot, so replay doesn't bail
    /// `UnknownStyle` and render an all-white frame. The snapshot's
    /// `RegisterStyle{id}` must precede the node's `ApplyStyle{style:id}`.
    #[test]
    fn regression_unregistered_but_applied_style_survives_snapshot() {
        let model = model_with_styled_node_then_unregister(67);
        let snap = model.snapshot_commands();

        let reg_idx = snap.iter().position(|c| {
            matches!(c, Command::RegisterStyle { id, .. } if *id == wire::StyleId(67))
        });
        let apply_idx = snap.iter().position(|c| {
            matches!(c, Command::ApplyStyle { style, .. } if *style == wire::StyleId(67))
        });

        let reg_idx = reg_idx.expect(
            "RegisterStyle(67) must be in the snapshot even though it was unregistered — \
             a still-applied style can't go missing or replay hits UnknownStyle",
        );
        let apply_idx = apply_idx.expect("ApplyStyle(67) should still be in the snapshot");
        assert!(
            reg_idx < apply_idx,
            "RegisterStyle must come before the ApplyStyle that resolves it",
        );
    }

    /// A late-joining browser client gets the same declarative styling
    /// the live one did: the snapshot replays the container mark and the
    /// node's `ApplyStyledVariants`, and an overlay style unregistered
    /// while still applied stays registered ahead of it — the same
    /// retention `ApplyStyle` gets, extended to every overlay axis.
    #[test]
    fn snapshot_replays_styled_variants_and_keeps_their_overlay_styles() {
        let mut model = SceneModel::new();
        let node = wire::NodeId(1);
        model.apply(&Command::CreateView { id: node, a11y: Default::default() });
        model.apply(&Command::MarkContainer { node });
        for id in [10, 11, 12, 13] {
            model.apply(&register_style(id));
        }
        model.apply(&Command::ApplyStyledVariants {
            node,
            base: wire::StyleId(10),
            states: vec![(vec![wire::WireStateBit::Hovered], wire::StyleId(11))],
            breakpoints: vec![(wire::WireBreakpoint::Md, wire::StyleId(12))],
            containers: vec![(400.0, wire::StyleId(13))],
        });
        model.apply(&Command::Finish { root: node });
        for id in [11, 12, 13] {
            model.apply(&Command::UnregisterStyle { id: wire::StyleId(id) });
        }

        let snap = model.snapshot_commands();
        let pos = |pred: &dyn Fn(&Command) -> bool| snap.iter().position(|c| pred(c));
        let apply = pos(&|c| matches!(c, Command::ApplyStyledVariants { node: n, .. } if *n == node))
            .expect("the node's ApplyStyledVariants replays");
        assert!(
            pos(&|c| matches!(c, Command::MarkContainer { node: n } if *n == node)).is_some(),
            "the container mark replays",
        );
        for id in [10, 11, 12, 13] {
            let reg = pos(&|c| {
                matches!(c, Command::RegisterStyle { id: sid, .. } if *sid == wire::StyleId(id))
            })
            .unwrap_or_else(|| panic!("style {id} stays registered while applied"));
            assert!(reg < apply, "style {id} registers before the apply that names it");
        }

        model.apply(&Command::ReleaseNode { node });
        assert!(model.retired_styles.is_empty(), "releasing the node frees its overlay styles");
        assert!(!model.node_container.contains(&node), "and its container mark");
    }

    /// A reconnecting client rebuilds the scene from the snapshot: an
    /// anchor's name and both offsets must come back with it (the web
    /// client's `id` is what a `#name` reaches before the app scrolls),
    /// keeping only the latest of each, and go when the node does.
    #[test]
    fn snapshot_replays_anchor_name_and_scroll_offsets() {
        let mut model = SceneModel::new();
        let (scroller, view) = (wire::NodeId(1), wire::NodeId(2));
        model.apply(&Command::CreateView { id: scroller, a11y: Default::default() });
        model.apply(&Command::CreateView { id: view, a11y: Default::default() });
        model.apply(&Command::Insert { parent: scroller, child: view });
        model.apply(&Command::SetAnchor { node: view, name: "team".into() });
        model.apply(&Command::SetScrollMarginTop { node: view, px: 8.0 });
        model.apply(&Command::SetScrollMarginTop { node: view, px: 12.0 });
        model.apply(&Command::SetScrollPaddingTop { node: scroller, px: 72.0 });
        model.apply(&Command::Finish { root: scroller });

        let snap = model.snapshot_commands();
        let has = |pred: &dyn Fn(&Command) -> bool| snap.iter().filter(|c| pred(c)).count();
        assert_eq!(has(&|c| matches!(c, Command::SetAnchor { node, name } if *node == view && name == "team")), 1);
        assert_eq!(has(&|c| matches!(c, Command::SetScrollMarginTop { node, .. } if *node == view)), 1);
        assert_eq!(
            has(&|c| matches!(c, Command::SetScrollMarginTop { node, px } if *node == view && *px == 12.0)),
            1,
            "the latest margin wins"
        );
        assert_eq!(has(&|c| matches!(c, Command::SetScrollPaddingTop { node, px } if *node == scroller && *px == 72.0)), 1);

        model.apply(&Command::ReleaseNode { node: view });
        assert!(!model.node_anchor.keys().any(|(n, _)| *n == view), "released with its node");
    }

    /// Bound check: once the styled node is released, the retired style is
    /// no longer referenced and must NOT linger in the snapshot (or the
    /// `retired_styles` map across a long session).
    #[test]
    fn retired_style_pruned_once_node_released() {
        let mut model = model_with_styled_node_then_unregister(81);
        assert!(
            model.retired_styles.contains_key(&wire::StyleId(81)),
            "while the node is live the retired style is retained",
        );

        model.apply(&Command::ReleaseNode { node: wire::NodeId(1) });
        assert!(
            !model.retired_styles.contains_key(&wire::StyleId(81)),
            "releasing the last referent must GC the retired style",
        );

        let snap = model.snapshot_commands();
        assert!(
            !snap
                .iter()
                .any(|c| matches!(c, Command::RegisterStyle { id, .. } if *id == wire::StyleId(81))),
            "an unreferenced retired style should not appear in the snapshot",
        );
    }

    /// A re-`RegisterStyle` of a retired id promotes it back to the live
    /// registry (and drops the retired copy), so the snapshot emits the
    /// fresh rules exactly once.
    #[test]
    fn re_register_supersedes_retired_style() {
        let mut model = model_with_styled_node_then_unregister(42);
        assert!(model.retired_styles.contains_key(&wire::StyleId(42)));

        model.apply(&register_style(42));
        assert!(!model.retired_styles.contains_key(&wire::StyleId(42)));
        assert!(model.styles.contains_key(&wire::StyleId(42)));

        let regs: Vec<_> = model
            .snapshot_commands()
            .into_iter()
            .filter(|c| matches!(c, Command::RegisterStyle { id, .. } if *id == wire::StyleId(42)))
            .collect();
        assert_eq!(regs.len(), 1, "exactly one RegisterStyle(42) in the snapshot");
    }

    #[test]
    fn host_chrome_persists_in_snapshot() {
        let mut model = SceneModel::new();
        model.apply(&Command::SetAppBackground {
            color: wire::WireColor("#0b0d10".into()),
        });
        model.apply(&Command::SetScrollbarTheme {
            thumb: wire::WireColor("#888".into()),
            track: wire::WireColor("#222".into()),
        });
        model.apply(&Command::SetPageMetadata {
            meta: wire::WirePageMetadata {
                title: Some("Docs".into()),
                ..Default::default()
            },
        });
        // The same sheet registered twice (navigator chrome on two
        // navigators) must dedupe to a single entry in the snapshot.
        model.apply(&Command::RegisterRawCss {
            css: ".nav{display:flex}".into(),
        });
        model.apply(&Command::RegisterRawCss {
            css: ".nav{display:flex}".into(),
        });

        let snap = model.snapshot_commands();
        assert!(
            snap.iter().any(|c| matches!(c, Command::SetAppBackground { color } if color.0 == "#0b0d10")),
            "host background must replay in the snapshot",
        );
        assert!(snap.iter().any(|c| matches!(c, Command::SetScrollbarTheme { .. })));
        assert!(
            snap.iter().any(|c| matches!(c, Command::SetPageMetadata { meta } if meta.title.as_deref() == Some("Docs"))),
            "page metadata must replay in the snapshot",
        );
        let css_count = snap
            .iter()
            .filter(|c| matches!(c, Command::RegisterRawCss { .. }))
            .count();
        assert_eq!(css_count, 1, "duplicate raw CSS must dedupe in the snapshot");
    }

    /// Reactive `Update*` variants must fold their live value into the stored
    /// `Create*` so a late-joining client's snapshot renders the CURRENT state,
    /// not the create-time value. Covers the secure/placeholder folds that
    /// shipped with reactive-by-default props (the live password show/hide /
    /// placeholder-edit case).
    #[test]
    fn reactive_text_input_updates_fold_into_snapshot_create() {
        let mut model = SceneModel::new();
        let node = wire::NodeId(1);
        model.apply(&Command::CreateTextInput {
            id: node,
            initial_value: String::new(),
            placeholder: None,
            on_change: wire::HandlerId(0),
            secure: false,
            a11y: Default::default(),
        });
        model.apply(&Command::UpdateTextInputSecure { node, secure: true });
        model.apply(&Command::UpdateTextInputPlaceholder {
            node,
            placeholder: Some("Password".into()),
        });
        match model.node_create.get(&node) {
            Some(Command::CreateTextInput { secure, placeholder, .. }) => {
                assert!(*secure, "UpdateTextInputSecure must fold into the snapshot Create");
                assert_eq!(
                    placeholder.as_deref(),
                    Some("Password"),
                    "UpdateTextInputPlaceholder must fold into the snapshot Create",
                );
            }
            other => panic!("expected a folded CreateTextInput, got {other:?}"),
        }
    }

    /// A late-joining client must show the same placeholder ink as the live
    /// one: the latest `UpdateTextInputPlaceholderColor` replays after the
    /// create, and a released node drops it.
    #[test]
    fn placeholder_color_replays_in_snapshot_after_create() {
        let mut model = SceneModel::new();
        let node = wire::NodeId(1);
        model.apply(&Command::CreateTextInput {
            id: node,
            initial_value: String::new(),
            placeholder: Some("Name".into()),
            on_change: wire::HandlerId(0),
            secure: false,
            a11y: Default::default(),
        });
        model.apply(&Command::UpdateTextInputPlaceholderColor { node, color: Some(wire::WireColor("#111".into())) });
        model.apply(&Command::UpdateTextInputPlaceholderColor { node, color: Some(wire::WireColor("#eee".into())) });
        model.apply(&Command::Finish { root: node });
        let snap = model.snapshot_commands();
        let create = snap
            .iter()
            .position(|c| matches!(c, Command::CreateTextInput { id, .. } if *id == node))
            .expect("snapshot creates the input");
        let inks: Vec<(usize, Option<wire::WireColor>)> = snap
            .iter()
            .enumerate()
            .filter_map(|(i, c)| match c {
                Command::UpdateTextInputPlaceholderColor { node: n, color } if *n == node => Some((i, color.clone())),
                _ => None,
            })
            .collect();
        assert_eq!(inks.len(), 1, "only the latest ink replays: {snap:?}");
        assert_eq!(inks[0].1.as_ref().map(|c| c.0.as_str()), Some("#eee"), "latest wins");
        assert!(inks[0].0 > create, "the ink replays after the create");

        model.apply(&Command::ReleaseNode { node });
        assert!(
            !model.snapshot_commands().iter().any(|c| matches!(c, Command::UpdateTextInputPlaceholderColor { .. })),
            "a released node's ink is dropped"
        );
    }

    /// #4319: a late-joining client gets the `keeps_keyboard` mark after
    /// the node it marks, and a released node drops it.
    #[test]
    fn regression_4319_keeps_keyboard_replays_in_snapshot_after_create() {
        let mut model = SceneModel::new();
        let node = wire::NodeId(1);
        model.apply(&Command::CreateView { id: node, a11y: Default::default() });
        model.apply(&Command::MarkKeepsKeyboard { node });
        model.apply(&Command::Finish { root: node });
        let snap = model.snapshot_commands();
        let create = snap.iter().position(|c| matches!(c, Command::CreateView { .. })).expect("create");
        let mark = snap.iter().position(|c| matches!(c, Command::MarkKeepsKeyboard { .. })).expect("mark");
        assert!(mark > create, "{snap:?}");
    }

    /// A late-joining client must get the text input's soft-keyboard hint:
    /// the latest `UpdateTextInputKeyboard` replays AFTER the node's
    /// `CreateTextInput` (the client can't apply it to a node it hasn't
    /// made), and a released node drops it. Without the replay, an email
    /// field rendered for a second device showed the default keyboard.
    #[test]
    fn regression_text_input_keyboard_replays_in_snapshot_after_create() {
        let mut model = SceneModel::new();
        let node = wire::NodeId(1);
        model.apply(&Command::CreateTextInput {
            id: node,
            initial_value: String::new(),
            placeholder: None,
            on_change: wire::HandlerId(0),
            secure: false,
            a11y: Default::default(),
        });
        model.apply(&Command::UpdateTextInputKeyboard {
            node,
            keyboard: wire::WireKeyboardKind::Email,
        });
        model.apply(&Command::UpdateTextInputKeyboard {
            node,
            keyboard: wire::WireKeyboardKind::Phone,
        });
        model.apply(&Command::Finish { root: node });
        let snap = model.snapshot_commands();
        let create = snap
            .iter()
            .position(|c| matches!(c, Command::CreateTextInput { id, .. } if *id == node))
            .expect("snapshot creates the input");
        let keyboards: Vec<(usize, wire::WireKeyboardKind)> = snap
            .iter()
            .enumerate()
            .filter_map(|(i, c)| match c {
                Command::UpdateTextInputKeyboard { node: n, keyboard } if *n == node => {
                    Some((i, *keyboard))
                }
                _ => None,
            })
            .collect();
        assert_eq!(keyboards.len(), 1, "only the latest kind replays: {snap:?}");
        assert_eq!(keyboards[0].1, wire::WireKeyboardKind::Phone, "latest wins");
        assert!(keyboards[0].0 > create, "the hint replays after the create");

        model.apply(&Command::ReleaseNode { node });
        assert!(
            !model
                .snapshot_commands()
                .iter()
                .any(|c| matches!(c, Command::UpdateTextInputKeyboard { .. })),
            "a released node's hint is dropped",
        );
    }

    /// The latest content sensitivity replays after the create, and goes
    /// with its node, as the keyboard hint does.
    #[test]
    fn text_input_content_sensitivity_replays_in_snapshot_after_create() {
        let mut model = SceneModel::new();
        let node = wire::NodeId(1);
        model.apply(&Command::CreateTextInput {
            id: node,
            initial_value: String::new(),
            placeholder: None,
            on_change: wire::HandlerId(1),
            secure: false,
            a11y: Default::default(),
        });
        for sensitivity in [wire::WireContentSensitivity::Sensitive, wire::WireContentSensitivity::NotSensitive] {
            model.apply(&Command::UpdateTextInputContentSensitivity { node, sensitivity });
        }
        model.apply(&Command::Finish { root: node });
        let sent = |model: &SceneModel| -> Vec<wire::WireContentSensitivity> {
            let snap = model.snapshot_commands();
            let create = snap.iter().position(|c| matches!(c, Command::CreateTextInput { .. })).unwrap_or(usize::MAX);
            snap.iter()
                .enumerate()
                .filter_map(|(i, c)| match c {
                    Command::UpdateTextInputContentSensitivity { sensitivity, .. } => {
                        assert!(i > create, "after the create");
                        Some(*sensitivity)
                    }
                    _ => None,
                })
                .collect()
        };
        assert_eq!(sent(&model), [wire::WireContentSensitivity::NotSensitive]);
        model.apply(&Command::ReleaseNode { node });
        assert!(sent(&model).is_empty());
    }

    /// The latest return key replays after the create, and goes with its
    /// node, as the keyboard hint does.
    #[test]
    fn text_input_return_key_replays_in_snapshot_after_create() {
        let mut model = SceneModel::new();
        let node = wire::NodeId(1);
        model.apply(&Command::CreateTextInput {
            id: node,
            initial_value: String::new(),
            placeholder: None,
            on_change: wire::HandlerId(1),
            secure: false,
            a11y: Default::default(),
        });
        for key in [wire::WireReturnKey::Next, wire::WireReturnKey::Go] {
            model.apply(&Command::UpdateTextInputReturnKey { node, key });
        }
        model.apply(&Command::Finish { root: node });
        let sent = |model: &SceneModel| -> Vec<wire::WireReturnKey> {
            let snap = model.snapshot_commands();
            let create = snap.iter().position(|c| matches!(c, Command::CreateTextInput { .. })).unwrap_or(usize::MAX);
            snap.iter()
                .enumerate()
                .filter_map(|(i, c)| match c {
                    Command::UpdateTextInputReturnKey { key, .. } => {
                        assert!(i > create, "after the create");
                        Some(*key)
                    }
                    _ => None,
                })
                .collect()
        };
        assert_eq!(sent(&model), [wire::WireReturnKey::Go]);
        model.apply(&Command::ReleaseNode { node });
        assert!(sent(&model).is_empty());
    }

    /// LumiTask #363: a kept screen's portal hidden over the proxy stays
    /// hidden for a client that connects later. The latest
    /// `SetPortalHidden` replays after the create and goes with its node.
    #[test]
    fn regression_portal_hidden_replays_in_snapshot_after_create() {
        let mut model = SceneModel::new();
        let node = wire::NodeId(1);
        model.apply(&Command::CreatePortal {
            id: node,
            target: wire::WirePortalTarget::Viewport(wire::WireViewportPlacement::Center),
            on_dismiss: None,
            trap_focus: false,
            a11y: Default::default(),
        });
        for hidden in [false, true] {
            model.apply(&Command::SetPortalHidden { node, hidden });
        }
        model.apply(&Command::Finish { root: node });
        let sent = |model: &SceneModel| -> Vec<bool> {
            let snap = model.snapshot_commands();
            let create = snap.iter().position(|c| matches!(c, Command::CreatePortal { .. })).unwrap_or(usize::MAX);
            snap.iter()
                .enumerate()
                .filter_map(|(i, c)| match c {
                    Command::SetPortalHidden { hidden, .. } => {
                        assert!(i > create, "after the create");
                        Some(*hidden)
                    }
                    _ => None,
                })
                .collect()
        };
        assert_eq!(sent(&model), [true]);
        model.apply(&Command::ReleaseNode { node });
        assert!(sent(&model).is_empty());
    }

    /// Every return key has its own wire value, and an unknown one from a
    /// newer peer decodes to the platform's own.
    #[test]
    fn return_key_wire_mirror_is_distinct_and_tolerant() {
        use runtime_shared::primitives::text_input::ReturnKey;
        let wired: std::collections::HashSet<_> =
            ReturnKey::ALL.iter().map(|k| format!("{:?}", crate::convert_out::return_key_to_wire(*k))).collect();
        assert_eq!(wired.len(), ReturnKey::ALL.len());
        let unknown: wire::WireReturnKey = serde_json::from_str("\"Join\"").unwrap();
        assert_eq!(unknown, wire::WireReturnKey::Default);
    }

    /// The wire mirror covers every runtime kind distinctly, and an
    /// unknown kind from a newer peer decodes to the general keyboard.
    #[test]
    fn wire_keyboard_kind_is_distinct_per_kind_and_falls_back() {
        use runtime_shared::primitives::text_input::KeyboardKind;
        let wired: Vec<_> =
            KeyboardKind::ALL.iter().map(|k| crate::convert_out::keyboard_kind_to_wire(*k)).collect();
        for (i, a) in wired.iter().enumerate() {
            for b in &wired[i + 1..] {
                assert_ne!(a, b, "two kinds share a wire value: {wired:?}");
            }
        }
        let unknown: wire::WireKeyboardKind = serde_json::from_str("\"Hologram\"").unwrap();
        assert_eq!(unknown, wire::WireKeyboardKind::Default);
    }
}

#[cfg(test)]
mod liveness_tests {
    use super::*;

    fn create_virtualizer(id: u64) -> Command {
        Command::CreateVirtualizer {
            id: NodeId(id),
            overscan: 0.0,
            layout: Default::default(),
            initial_size: wire::WireItemSize { measured: false, sizes: Vec::new() },
            initial_keys: Vec::new(),
            a11y: Default::default(),
            item_diff: false,
        }
    }

    /// A late-joining client's list opens with the data as it is now,
    /// anchored and inset like the live one.
    #[test]
    fn a_snapshot_carries_a_virtualizers_current_data_anchor_and_inset() {
        let mut m = SceneModel::new();
        m.apply(&create_virtualizer(7));
        m.apply(&Command::Finish { root: NodeId(7) });
        m.apply(&Command::VirtualizerDataChanged {
            node: NodeId(7),
            keys: vec![4, 5],
            size: wire::WireItemSize { measured: true, sizes: vec![30.0, 40.0] },
            changed: vec![4],
        });
        m.apply(&Command::ConfigureVirtualizerAnchor {
            node: NodeId(7),
            anchor: wire::WireListAnchor::End,
            start_reached_threshold: 50.0,
            on_start_reached: true,
            on_at_end: false,
        });
        m.apply(&Command::SetVirtualizerContentInset { node: NodeId(7), start: 0.0, end: 64.0 });
        let snap = m.snapshot_commands();
        let create = snap.iter().find_map(|c| match c {
            Command::CreateVirtualizer { initial_keys, initial_size, .. } => Some((initial_keys, initial_size)),
            _ => None,
        });
        let (keys, size) = create.expect("the list is in the snapshot");
        assert_eq!(keys, &vec![4, 5]);
        assert_eq!(size.sizes, vec![30.0, 40.0]);
        assert!(size.measured);
        assert!(snap.iter().any(|c| matches!(
            c,
            Command::ConfigureVirtualizerAnchor { node: NodeId(7), anchor: wire::WireListAnchor::End, .. }
        )));
        assert!(snap.iter().any(|c| matches!(
            c,
            Command::SetVirtualizerContentInset { node: NodeId(7), end, .. } if *end == 64.0
        )));
        // Released, the list takes its anchor and inset with it.
        m.apply(&Command::ReleaseNode { node: NodeId(7) });
        assert!(!m
            .snapshot_commands()
            .iter()
            .any(|c| matches!(c, Command::ConfigureVirtualizerAnchor { .. } | Command::SetVirtualizerContentInset { .. })));
    }

    /// The recorder's model is its record of what the CLIENT has, so it
    /// is the authority on whether an op naming a node can mean
    /// anything on the other end.
    #[test]
    fn a_node_is_live_between_its_create_and_its_release() {
        let mut m = SceneModel::new();
        assert!(!m.is_live(&NodeId(7)), "never created");
        m.apply(&create_virtualizer(7));
        assert!(m.is_live(&NodeId(7)));
        m.apply(&Command::ReleaseNode { node: NodeId(7) });
        assert!(!m.is_live(&NodeId(7)), "released");
    }

    fn create_view(id: u64) -> Command {
        Command::CreateView { id: NodeId(id), a11y: Default::default() }
    }

    /// REGRESSION (dev web builds: every left screen kept its nodes): a
    /// released subtree stays in the model unless every node of it is
    /// forgotten. Before `ReleaseSubtree` the model kept each discarded
    /// screen's creates, edges and styles for the life of the session.
    #[test]
    fn regression_a_released_subtree_is_forgotten_whole_and_detached() {
        let mut m = SceneModel::new();
        // 1 ─┬─ 2 ─┬─ 3
        //    │     └─ 4
        //    └─ 5          (5 is a sibling that stays)
        for id in 1..=5 {
            m.apply(&create_view(id));
        }
        m.apply(&Command::Insert { parent: NodeId(1), child: NodeId(2) });
        m.apply(&Command::Insert { parent: NodeId(2), child: NodeId(3) });
        m.apply(&Command::Insert { parent: NodeId(2), child: NodeId(4) });
        m.apply(&Command::Insert { parent: NodeId(1), child: NodeId(5) });

        let nodes = m.subtree(NodeId(2));
        assert_eq!(nodes, vec![NodeId(2), NodeId(3), NodeId(4)], "root first, depth-first");

        m.apply(&Command::ReleaseSubtree { root: NodeId(2), nodes });
        for id in 2..=4 {
            assert!(!m.is_live(&NodeId(id)), "n{id} is forgotten");
        }
        assert!(m.is_live(&NodeId(1)) && m.is_live(&NodeId(5)), "the rest stays");
        assert_eq!(m.children.get(&NodeId(1)), Some(&vec![NodeId(5)]), "the root is off its parent");
    }

    /// The bug this exists for: a virtualizer's data effect and its
    /// node have different lifetimes. A screen swap releases the node,
    /// and an effect scheduled in the same flush still fires. Against a
    /// real backend the call lands on a detached view and nothing
    /// observes it; over the wire the client validates every node id
    /// and `apply_batch` stops at the first bad op — so ONE stale
    /// notification drops the rest of the frame.
    ///
    /// On CrewForge that was the entire content pane after a sign-in:
    /// the shell painted, the screen did not, and the only clue was
    /// `UnknownNode(NodeId(559))`.
    #[test]
    fn regression_a_released_virtualizer_is_not_live_so_its_data_change_is_droppable() {
        let mut m = SceneModel::new();
        m.apply(&create_virtualizer(559));
        // The screen swap.
        m.apply(&Command::ReleaseNode { node: NodeId(559) });
        // The late data effect asks whether it may still speak.
        assert!(
            !m.is_live(&NodeId(559)),
            "a released virtualizer must not be reported live, or the recorder \
             will emit an op the client refuses and lose the rest of the frame"
        );
    }
}

#[cfg(test)]
mod default_font_tests {
    use super::*;

    fn set_font(name: &str) -> Command {
        Command::SetDefaultTextFont {
            font: Some(wire::WireFontFamily::System(name.to_string())),
        }
    }

    /// The theme's document-root font had no wire command at all: the
    /// recorder took `StyleOps::apply_default_text_font`'s trait no-op,
    /// so the family was published inside the sidecar and consumed by
    /// nothing. Statically-sheeted text still looked right (the font
    /// folds into that path's own `StyleRules.font_family`) while every
    /// reactively-styled node fell back to the browser default — so a
    /// wire-mode page rendered in TWO fonts at once, Times beside the
    /// theme's.
    #[test]
    fn regression_the_default_text_font_is_replayed_to_a_late_joiner() {
        let mut m = SceneModel::new();
        m.apply(&set_font("Public Sans"));
        let snap = m.snapshot_commands();
        assert!(
            snap.iter().any(|c| matches!(c, Command::SetDefaultTextFont { font: Some(_) })),
            "a client joining after the theme applied must not render in the browser default"
        );
    }

    /// Latest wins, like every other host-surface command beside it — a
    /// theme swap must not leave the old face in the snapshot.
    #[test]
    fn a_later_font_supersedes_an_earlier_one() {
        let mut m = SceneModel::new();
        m.apply(&set_font("First"));
        m.apply(&set_font("Second"));
        let fonts: Vec<_> = m
            .snapshot_commands()
            .into_iter()
            .filter(|c| matches!(c, Command::SetDefaultTextFont { .. }))
            .collect();
        assert_eq!(fonts.len(), 1, "latest-wins, not accumulate");
        match &fonts[0] {
            Command::SetDefaultTextFont { font: Some(wire::WireFontFamily::System(n)) } => {
                assert_eq!(n, "Second");
            }
            other => panic!("wrong font survived: {other:?}"),
        }
    }

    /// An app that never sets one adds nothing to the snapshot.
    #[test]
    fn no_default_font_adds_nothing_to_the_snapshot() {
        let m = SceneModel::new();
        assert!(!m
            .snapshot_commands()
            .iter()
            .any(|c| matches!(c, Command::SetDefaultTextFont { .. })));
    }
}

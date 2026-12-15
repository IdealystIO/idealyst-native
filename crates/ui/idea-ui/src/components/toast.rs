//! `Toast` — transient, auto-dismissing notifications.
//!
//! Set `ToastHost(test_id = Some("alerts"))` to wait for all entering or leaving cards. A
//! card defaults to `alerts_card`. Name one notification with
//! `Toast::new("Saved").test_id("saved").push()`.
//!
//! Toasts are pushed imperatively from anywhere (event handlers,
//! async completions) and rendered by a single [`ToastHost`] mounted
//! once near the app root:
//!
//! ```ignore
//! // Mount the host once (top of your app tree):
//! ui! { ToastHost(placement = ToastPlacement::Top) }
//!
//! // One-liners:
//! idea_ui::push_toast("Saved!", tone::Success);
//! idea_ui::push_toast_with("Upload failed", tone::Danger, variant::Filled);
//!
//! // Configured, via the builder — body line, a trailing action, and an
//! // opt-out/custom close:
//! idea_ui::Toast::new("Upload failed")
//!     .tone(tone::Danger)
//!     .variant(variant::Filled)
//!     .body("Server returned 503.")
//!     .action(|| ui! { Button(label = "Retry", on_click = retry) })
//!     .push();
//!
//! // Fully custom content (the closure receives the toast id):
//! idea_ui::push_toast_node(|id| ui! {
//!     Alert(title = "Synced", close = AlertClose::Button(Rc::new(move || dismiss_toast(id))))
//! });
//! ```
//!
//! Each toast fades + slides in (via the framework's `presence`
//! primitive), shows for [`TOAST_SHOW_MS`], then animates out and
//! removes itself.
//!
//! A standard toast renders an [`Alert`](crate::Alert) surface, so toasts
//! carry the same `tone` × `variant` styling, tone icon and theme tokens as
//! Alert (an `AlertStyles` restyle reaches them), inherit Alert's
//! native text-color fix — a `Filled` toast's text would otherwise vanish
//! on iOS/Android, which don't cascade color from the container fill — and
//! get a ✕ close affordance (on by default) wired to [`dismiss_toast`].
//! Every toast, standard or [`push_toast_node`], sits on the `surface` slot:
//! an opaque, shadowed layer, so a translucent fill doesn't show the page
//! underneath.
//!
//! The queue is a process-global (thread-local) signal created with
//! `unscope` so it outlives any one render scope — a scoped signal would
//! be disposed with whichever component first created it.

use std::cell::Cell;
use std::rc::Rc;

use idea_theme::compat::SignalModify as _;
use runtime_core::primitives::overlay::BackdropMode;
use runtime_core::primitives::portal::{PortalLayer, ViewportPlacement};
use runtime_core::{
    after_ms_detached, component, component_styles, presence, ui, unscope, AlignItems, Easing, Element,
    FlexDirection, IdealystSchema, IntoElement, JustifyContent, Length, PointerEvents, PresenceAnim, PresenceState,
    Reactive, Signal, StyleRules, Tokenized,
};

use idea_theme::extensible::ToneRef;

// A standard toast renders an `Alert` (see module docs). `ui!` references
// the `Alert` type alias `#[component]` generates; `AlertClose` configures
// its close affordance.
use crate::components::alert::{Alert, AlertClose, AlertVariant};
use crate::theme::IdeaThemeRef;

component_styles! {
    /// The styled sections of [`ToastHost`] (a standard toast's surface is
    /// an [`Alert`](crate::Alert) — restyle that through `AlertStyles`).
    pub Toast<IdeaThemeRef> {
        /// The positioner filling the portal strip: it pushes the stack into
        /// the requested region. Top/bottom strips are full-width, so it is
        /// a row whose `justify_content` picks the horizontal band; the
        /// middle side strips are full-height, so it is a column, centered
        /// vertically, `align_items` picking the side. The edge gap rides
        /// the inline layer.
        slot positioner {
            base(_t) {}
            variant position {
                top_left(_t) { flex_direction: FlexDirection::Row, justify_content: JustifyContent::FlexStart, width: Length::Percent(100.0) }
                top_center(_t) { flex_direction: FlexDirection::Row, justify_content: JustifyContent::Center, width: Length::Percent(100.0) }
                top_right(_t) { flex_direction: FlexDirection::Row, justify_content: JustifyContent::FlexEnd, width: Length::Percent(100.0) }
                middle_left(_t) { flex_direction: FlexDirection::Column, justify_content: JustifyContent::Center, align_items: AlignItems::FlexStart, height: Length::Percent(100.0) }
                middle_center(_t) {}
                middle_right(_t) { flex_direction: FlexDirection::Column, justify_content: JustifyContent::Center, align_items: AlignItems::FlexEnd, height: Length::Percent(100.0) }
                #[default]
                bottom_left(_t) { flex_direction: FlexDirection::Row, justify_content: JustifyContent::FlexStart, width: Length::Percent(100.0) }
                bottom_center(_t) { flex_direction: FlexDirection::Row, justify_content: JustifyContent::Center, width: Length::Percent(100.0) }
                bottom_right(_t) { flex_direction: FlexDirection::Row, justify_content: JustifyContent::FlexEnd, width: Length::Percent(100.0) }
            }
        }

        /// The column of floating toasts. Capped width so a long message
        /// wraps rather than spanning the viewport.
        slot stack {
            base(t) {
                flex_direction: FlexDirection::Column,
                align_items: AlignItems::Stretch,
                gap: t.spacing.sm(),
                padding: t.spacing.md(),
                width: 360.0,
                max_width: Length::pct(100.0),
            }
        }

        /// One card. Re-enables hit-testing under the click-through host —
        /// otherwise the close ✕ and any action inside a toast would be
        /// dead.
        slot card {
            base(_t) {
                pointer_events: PointerEvents::Auto,
            }
        }

        /// The opaque, raised layer under a toast's content, inside the
        /// enter/exit animation so it fades with the content. A toast floats
        /// over arbitrary app content: the Alert's own fill is translucent
        /// in the dark theme's Soft wash (and absent for Ghost/Outlined), so
        /// without this layer the page shows through. The radius matches
        /// Alert's, so the Alert's border traces this layer's edge.
        slot surface {
            base(t) {
                flex_direction: FlexDirection::Column,
                align_items: AlignItems::Stretch,
                background: t.color.surface(),
                border_radius: t.radius.md(),
                shadow: runtime_core::Shadow {
                    x: 0.0,
                    y: 6.0,
                    blur: 20.0,
                    color: t.effect.shadow(),
                },
            }
        }
    }
}

/// How long a toast stays fully visible before it begins exiting.
pub const TOAST_SHOW_MS: i32 = 3200;
/// Duration of the enter/exit fade-slide.
pub const TOAST_ANIM_MS: u32 = 200;
/// Vertical slide distance (px) of the enter/exit animation.
const TOAST_SLIDE_PX: f32 = 8.0;
/// Default gap (px) between the toast stack and the viewport edge(s) it
/// hugs. Override per-host via [`ToastHostProps::edge_gap`].
pub const TOAST_EDGE_GAP: f32 = 16.0;

// =============================================================================
// Global queue
// =============================================================================

/// One queued toast. Constructed by the `push_toast*` family / the
/// [`Toast`] builder; consumed by [`ToastHost`]'s reactive list.
#[derive(Clone, runtime_core::Remote)]
pub struct ToastEntry {
    /// Optional per-notification robot id.
    pub test_id: Option<&'static str>,
    /// Process-unique id. Pass to [`dismiss_toast`] to close early.
    pub id: u64,
    /// Content builder, re-run by the card's `presence`. Built by the
    /// [`Toast`] builder (the standard Alert surface) or supplied via
    /// [`push_toast_node`]. Private: a toast is constructed through the
    /// builder / push functions, never field-by-field.
    render: Rc<dyn Fn() -> Element>,
    /// Flips to `true` when the toast begins its exit animation. The
    /// card's `presence` reads it by looking the entry up in the queue.
    ///
    /// This is a plain `bool` carried inside the queue's `Signal<Vec<_>>`
    /// — NOT a per-entry `Signal` — so it costs no arena slot and is
    /// reclaimed with the entry when [`remove_toast`] drops it. (A
    /// per-toast `unscope`d signal would leak one arena slot per toast
    /// shown, since there is no public `Signal::dispose` reachable here.)
    pub leaving: bool,
}

/// Equality for `Signal<Vec<ToastEntry>>` (world signals carry an
/// equality cut; `T: PartialEq` is required on the
/// guarded `set`). `render` is closure identity — pointer equality is
/// the honest comparison; `id`/`leaving` carry the queue's observable
/// state, so a `leaving` flip or membership change always notifies.
impl PartialEq for ToastEntry {
    fn eq(&self, other: &Self) -> bool {
        self.test_id == other.test_id && self.id == other.id
            && self.leaving == other.leaving
            && Rc::ptr_eq(&self.render, &other.render)
    }
}

impl Default for ToastEntry {
    fn default() -> Self {
        Self {
            test_id: None,
            id: 0,
            render: Rc::new(|| runtime_core::view(Vec::new()).into_element()),
            leaving: false,
        }
    }
}

runtime_tls::thread_local! {
    static NEXT_ID: Cell<u64> = const { Cell::new(0) };
}

/// The toast queue, lazily created off any render scope.
///
/// Stored the same way idea-theme's active-theme slot is: signals are
/// world-backed and worlds are transient (one per SSR request), so the
/// handle lives in the WORLD's typed context and each world lazily
/// creates its own queue.
fn queue() -> Signal<Vec<ToastEntry>> {
    #[derive(Clone)]
    struct ToastQueue(Signal<Vec<ToastEntry>>);
    if let Some(q) = runtime_core::inject::<ToastQueue>() {
        LAST_QUEUE.with(|h| h.set(Some(q.0)));
        return q.0;
    }
    // Both the signal and its provision are world-root: a context entry is
    // owned by the scope that made it, and this runs from whichever render
    // scope first raised a toast. Scope-owned, the queue would stop being
    // injectable on that subtree's unmount and the next toast would build a
    // second queue that no mounted ToastHost is rendering.
    let sig = unscope(|| {
        let sig = runtime_core::signal(Vec::new());
        runtime_core::provide(ToastQueue(sig));
        sig
    });
    // Park the HANDLE for the outside-enter push path (below).
    LAST_QUEUE.with(|h| h.set(Some(sig)));
    sig
}

runtime_tls::thread_local! {
    /// The queue handle from the most recent in-world [`queue`] call
    /// (`ToastHost`'s build parks it here). Exists because the imperative
    /// `push_toast*`/`dismiss_toast` API is documented as callable "from
    /// anywhere" — and on web, anywhere includes event handlers, which
    /// the backend dispatches OUTSIDE `World::enter` by design (author
    /// callbacks stage writes through CAPTURED handles; see
    /// backend-web's dispatch-site glue). `queue()`'s `inject` lookup
    /// needs the ambient world, so the first `push_toast` from a click
    /// handler panicked with the kernel's outside-enter message. Writes
    /// through this parked handle are the sanctioned staged-write shape,
    /// and a handle from a dead world degrades to a safe no-op
    /// (generational signal handles).
    static LAST_QUEUE: Cell<Option<Signal<Vec<ToastEntry>>>> = const { Cell::new(None) };
}

/// The queue handle for the IMPERATIVE API (`push_toast*` /
/// `dismiss_toast` / internal timers): the parked handle when one
/// exists, else the in-world `queue()` (tests and in-render pushes that
/// precede any `ToastHost`). Callers outside a reactive context before
/// any host has built get `None` — there is nothing that could render
/// the toast yet, so the push is dropped (with a dev log) rather than
/// panicking.
fn queue_for_push() -> Option<Signal<Vec<ToastEntry>>> {
    if let Some(h) = LAST_QUEUE.with(|h| h.get()) {
        return Some(h);
    }
    if runtime_core::world_is_entered() {
        return Some(queue());
    }
    None
}

fn next_id() -> u64 {
    NEXT_ID.with(|n| {
        let v = n.get();
        n.set(v.wrapping_add(1));
        v
    })
}

// =============================================================================
// Builder + push API
// =============================================================================

/// The toast's close affordance. Mirrors [`AlertClose`] but defaults to
/// `Auto` (a toast shows a × unless you opt out), and `Custom` carries
/// only the *look* — the toast wires the dismiss for you.
enum ToastClose {
    /// Standard × wired to dismiss this toast (the default).
    Auto,
    /// No close affordance.
    Off,
    /// Caller-supplied close *look*, wrapped so a press dismisses.
    Custom(Rc<dyn Fn() -> Element>),
}

/// Fluent builder for a configured toast. Start with [`Toast::new`], chain
/// options, then [`push`](Toast::push). The `push_toast`/`push_toast_with`
/// one-liners delegate here.
///
/// `action` and `close_with` take a thunk (`|| ui! { … }`) rather than a
/// built element: the card may rebuild its surface and `Element` isn't
/// `Clone`, so the slot has to be re-buildable.
pub struct Toast {
    test_id: crate::testing::Id,
    message: String,
    body: Option<String>,
    tone: ToneRef,
    variant: AlertVariant,
    action: Option<Rc<dyn Fn() -> Element>>,
    close: ToastClose,
}

impl Toast {
    /// Start a toast with `message` as its title. Defaults: neutral tone,
    /// the default variant, no body, no action, close ✕ on.
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            test_id: None,
            message: message.into(),
            body: None,
            tone: idea_theme::extensible::tone::Neutral.into(),
            variant: AlertVariant::default(),
            action: None,
            close: ToastClose::Auto,
        }
    }

    /// Name this notification for robot lookup and enter/exit waits.
    pub fn test_id(mut self, id: &'static str) -> Self {
        self.test_id = Some(id);
        self
    }

    /// Semantic palette (Success/Danger/…).
    pub fn tone(mut self, tone: impl Into<ToneRef>) -> Self {
        self.tone = tone.into();
        self
    }

    /// Surface treatment (Filled/Soft/Outlined/Ghost, or an app value of
    /// Alert's variant axis).
    pub fn variant(mut self, variant: impl Into<AlertVariant>) -> Self {
        self.variant = variant.into();
        self
    }

    /// A second detail line beneath the title.
    pub fn body(mut self, body: impl Into<String>) -> Self {
        self.body = Some(body.into());
        self
    }

    /// Trailing action slot — e.g. an "Undo"/"Retry" `Button`. A thunk
    /// (see the type docs).
    pub fn action(mut self, action: impl Fn() -> Element + 'static) -> Self {
        self.action = Some(Rc::new(action));
        self
    }

    /// Toggle the close ×. `true` (the default) shows it; `false` removes
    /// it.
    pub fn closable(mut self, closable: bool) -> Self {
        self.close = if closable { ToastClose::Auto } else { ToastClose::Off };
        self
    }

    /// Replace the default × with your own close *look*; a press still
    /// dismisses the toast. A thunk (see the type docs).
    pub fn close_with(mut self, close: impl Fn() -> Element + 'static) -> Self {
        self.close = ToastClose::Custom(Rc::new(close));
        self
    }

    /// Enqueue the toast. Returns its id (pass to [`dismiss_toast`] to
    /// close it early).
    pub fn push(self) -> u64 {
        enqueue(move |id| ToastEntry { test_id: self.test_id, id, render: self.into_render(id), leaving: false })
    }

    /// Build the re-runnable content closure for this toast, given the id
    /// the queue assigned it. Shared by [`push`](Self::push) and tests.
    fn into_render(self, id: u64) -> Rc<dyn Fn() -> Element> {
        let Toast { message, body, tone, variant, action, close, .. } = self;
        Rc::new(move || {
            let action_node = action.as_ref().map(|build| build());
            let close = match &close {
                ToastClose::Off => AlertClose::None,
                ToastClose::Auto => AlertClose::Button(Rc::new(move || dismiss_toast(id))),
                ToastClose::Custom(look) => {
                    // The author supplies the look; we wrap it so a press
                    // dismisses this toast.
                    let look = look();
                    AlertClose::Custom(
                        runtime_core::pressable(vec![look], move || dismiss_toast(id))
                            .into_element(),
                    )
                }
            };
            ui! {
                Alert(
                    title = message.clone(),
                    body = body.clone(),
                    tone = tone.clone(),
                    variant = variant.clone(),
                    action = action_node,
                    close = close,
                )
            }
        })
    }
}

/// Push a standard toast (default variant, close × on). Returns the
/// toast's id (pass to [`dismiss_toast`] to close it early).
///
/// From remote code it pushes onto the APP's queue (see
/// [`push_standard_toast`]), where the app's `ToastHost` shows it.
pub fn push_toast(message: impl Into<String>, tone: impl Into<ToneRef>) -> u64 {
    push_standard_toast(message.into(), tone.into(), AlertVariant::default())
}

/// Push a standard toast with an explicit variant.
pub fn push_toast_with(
    message: impl Into<String>,
    tone: impl Into<ToneRef>,
    variant: impl Into<AlertVariant>,
) -> u64 {
    push_standard_toast(message.into(), tone.into(), variant.into())
}

/// What [`push_toast`] / [`push_toast_with`] do, with a concrete signature:
/// a `#[host_fn]`, so remote code's toast lands on the app's queue (the
/// queue is the app's; a bundle's own copy has no `ToastHost`). The tone and
/// variant cross by key. Toasts built from closures — a [`Toast`] with an
/// `action`, [`push_toast_node`] — stay in whichever side builds them.
#[runtime_core::host_fn]
pub fn push_standard_toast(message: String, tone: ToneRef, variant: AlertVariant) -> u64 {
    Toast::new(message).tone(tone).variant(variant).push()
}

/// Push a toast whose content is built by `render` — full control over the
/// surface. `render` receives the toast's id so it can wire its own
/// dismiss/close/actions (e.g. `dismiss_toast(id)`), and is re-run by the
/// card on each render (so it may read signals). Returns the id.
///
/// [`Alert`](crate::Alert) is the recommended surface; the [`Toast`]
/// builder covers the common Alert-shaped cases without the id plumbing.
pub fn push_toast_node(render: impl Fn(u64) -> Element + 'static) -> u64 {
    let render = Rc::new(render);
    enqueue(move |id| ToastEntry {
        test_id: None,
        id,
        render: Rc::new(move || render(id)),
        leaving: false,
    })
}

/// Allocate an id, enqueue the built entry, and schedule its auto-dismiss
/// lifecycle.
///
/// The two timers begin the exit after the show window and remove the
/// entry after the exit animation completes. They're imperative,
/// off-scope timers (push is called from anywhere, not inside a component
/// body), so they're detached: the runtime owns them, they fire once, then
/// sweep away.
fn enqueue(build: impl FnOnce(u64) -> ToastEntry) -> u64 {
    let id = next_id();
    let Some(q) = queue_for_push() else {
        runtime_core::log_warn!(
            "push_toast: no reactive context and no ToastHost has mounted yet — toast dropped"
        );
        return id;
    };
    q.modify(|v| v.push(build(id)));
    after_ms_detached(TOAST_SHOW_MS, move || begin_leaving(id));
    after_ms_detached(TOAST_SHOW_MS + TOAST_ANIM_MS as i32, move || remove_toast(id));
    id
}

/// Begin dismissing a toast immediately (e.g. on a close click). The
/// card animates out, then removes itself. A `#[host_fn]`: from remote
/// code it dismisses the app's toast.
#[runtime_core::host_fn]
pub fn dismiss_toast(id: u64) {
    let Some(q) = queue_for_push() else { return };
    if q.with_untracked(|v| v.iter().any(|e| e.id == id)) {
        begin_leaving(id);
        after_ms_detached(TOAST_ANIM_MS as i32, move || remove_toast(id));
    }
}

/// Flip an entry's `leaving` flag through the queue signal so every
/// `ToastCard` reading the queue re-evaluates its `present()`.
fn begin_leaving(id: u64) {
    // Timer callbacks (`after_ms_detached`) also fire outside enter.
    let Some(q) = queue_for_push() else { return };
    q.modify(|v| {
        if let Some(e) = v.iter_mut().find(|e| e.id == id) {
            e.leaving = true;
        }
    });
}

fn remove_toast(id: u64) {
    let Some(q) = queue_for_push() else { return };
    q.modify(|v| v.retain(|e| e.id != id));
}

// =============================================================================
// ToastCard
// =============================================================================

// Reactive-by-default: the one field is a `ToastEntry` (a custom
// element-builder + flag struct, NOT scalar data) — `#[prop(static)]` so the
// macro leaves it as-is. The entry's `leaving` flag is read reactively out of
// the global queue inside `ToastCard`, not via prop reactivity.
#[runtime_core::props(styles = ToastStyles)]
#[derive(IdealystSchema)]
pub struct ToastCardProps {
    /// Also hold the host's id while this notification moves.
    #[prop(static)]
    pub host_test_id: Option<&'static str>,
    /// Robot id for the surface and its work. Parts use the same id with a suffix.
    #[prop(static)]
    pub test_id: Option<&'static str>,
    /// The queued toast this card renders. Supplied by [`ToastHost`]'s
    /// reactive list, not authored directly.
    #[prop(static)]
    pub entry: ToastEntry,
}

impl Default for ToastCardProps {
    fn default() -> Self {
        Self {
            test_id: None,
            host_test_id: None,
            entry: ToastEntry::default(),
            styles: Default::default(),
        }
    }
}

/// One toast surface. Renders the entry's content builder (the standard
/// [`Alert`](crate::Alert) surface, or caller-supplied content) and
/// fades/slides itself in and out via `presence`, driven by the entry's
/// `leaving` flag.
#[component]
pub fn ToastCard(props: &ToastCardProps) -> Element {
    let entry = props.entry.clone();
    let id = entry.id;
    let test_id = entry.test_id.or(props.test_id);
    let visible = move || queue().get().iter().any(|e| e.id == id && !e.leaving);
    crate::testing::transition(test_id, &[], TOAST_ANIM_MS, true, visible);
    crate::testing::transition(props.host_test_id, &[], TOAST_ANIM_MS, true, visible);
    let render = entry.render.clone();

    // The card content on its opaque layer, re-run by `presence`.
    let styles = props.styles.clone();
    let surface = move || {
        runtime_core::view(vec![render()])
            .with_style(ToastStyles::surface().overridden(styles.surface.as_ref()))
            .into_element()
    };

    let card = presence(surface)
        // Reactively read this entry's `leaving` flag from the queue. If
        // the entry is already gone, it's leaving (present = false).
        .present(move || {
            queue()
                .get()
                .iter()
                .find(|e| e.id == id)
                .map_or(false, |e| !e.leaving)
        })
        .enter(PresenceAnim::new(
            PresenceState::default().opacity(0.0).translate_y(-TOAST_SLIDE_PX),
            TOAST_ANIM_MS,
            Easing::EaseOut,
        ))
        .exit(PresenceAnim::new(
            PresenceState::default().opacity(0.0).translate_y(-TOAST_SLIDE_PX),
            TOAST_ANIM_MS,
            Easing::EaseIn,
        ));

    // The `ToastHost` overlay is click-through (`pointer-events: none` on
    // web) so the empty viewport strip it fills doesn't swallow clicks.
    // The cards must opt back into hit-testing — otherwise the close × and
    // any action button inside a toast would be dead. Wrap each card in a
    // view that re-enables pointer events for the card's box only (the gaps
    // between cards stay transparent). No-op on native backends.
    // Every slot is composed for the premint dump whether or not a toast
    // showed during its crawl, so the card's class has CSS even though a
    // card first builds at push time.
    with_test_id!(runtime_core::view(vec![card.into_element()]), test_id)
        .with_style(ToastStyles::card().overridden(props.styles.card.as_ref()))
        .into_element()
}

// =============================================================================
// ToastHost
// =============================================================================

/// Where the toast stack anchors on the viewport — any of the nine
/// regions of a 3×3 grid (the three vertical bands × the three
/// horizontal bands). Default [`BottomLeft`](ToastPlacement::BottomLeft).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Default, IdealystSchema, runtime_core::Remote, runtime_core::PropControl)]
pub enum ToastPlacement {
    /// Top edge, hugging the leading (left) side.
    TopLeft,
    /// Top edge, horizontally centered.
    TopCenter,
    /// Top edge, hugging the trailing (right) side.
    TopRight,
    /// Vertically centered, hugging the leading (left) side.
    MiddleLeft,
    /// Dead center of the viewport.
    MiddleCenter,
    /// Vertically centered, hugging the trailing (right) side.
    MiddleRight,
    /// Bottom edge, hugging the leading (left) side. The default —
    /// the least intrusive spot for transient notifications.
    #[default]
    BottomLeft,
    /// Bottom edge, horizontally centered.
    BottomCenter,
    /// Bottom edge, hugging the trailing (right) side.
    BottomRight,
}

impl ToastPlacement {
    /// Which viewport strip the portal anchors to. The horizontal band
    /// (left/center/right) is resolved by the positioner's flex inside the
    /// strip, not the portal — `ViewportPlacement` has no corners, so the
    /// strip is full-width (top/bottom) or full-height (middle) and the
    /// stack is pushed within it. See [`Self::positioner_rules`].
    fn viewport(self) -> ViewportPlacement {
        use ToastPlacement::*;
        match self {
            TopLeft | TopCenter | TopRight => ViewportPlacement::Top,
            BottomLeft | BottomCenter | BottomRight => ViewportPlacement::Bottom,
            MiddleLeft => ViewportPlacement::Left,
            MiddleRight => ViewportPlacement::Right,
            MiddleCenter => ViewportPlacement::Center,
        }
    }

    /// The positioner slot's `position` arm for this placement.
    fn position(self) -> ToastPosition {
        use ToastPlacement::*;
        match self {
            TopLeft => ToastPosition::TopLeft,
            TopCenter => ToastPosition::TopCenter,
            TopRight => ToastPosition::TopRight,
            MiddleLeft => ToastPosition::MiddleLeft,
            MiddleCenter => ToastPosition::MiddleCenter,
            MiddleRight => ToastPosition::MiddleRight,
            BottomLeft => ToastPosition::BottomLeft,
            BottomCenter => ToastPosition::BottomCenter,
            BottomRight => ToastPosition::BottomRight,
        }
    }
}

/// Uniform `gap` padding for the positioner: the stack is pushed into a
/// corner, so the far-side padding is harmless and the hugged edges get
/// `gap`.
fn edge_gap_rules(gap: f32) -> StyleRules {
    let pad = Some(Tokenized::Literal(Length::Px(gap)));
    StyleRules {
        padding_top: pad.clone(),
        padding_right: pad.clone(),
        padding_bottom: pad.clone(),
        padding_left: pad,
        ..Default::default()
    }
}

// Reactive-by-default: `#[props]` wraps the scalar data props (`placement`
// enum, `edge_gap`) → `Reactive<…>`.
#[runtime_core::props(styles = ToastStyles)]
#[derive(IdealystSchema)]
pub struct ToastHostProps {
    /// Robot id for the surface and its work. Parts use the same id with a suffix.
    #[prop(static)]
    pub test_id: Option<&'static str>,
    /// Which of the nine viewport regions the toast stack anchors to.
    /// Default [`BottomLeft`](ToastPlacement::BottomLeft).
    pub placement: ToastPlacement,
    /// Gap (px) between the stack and the viewport edge(s) it hugs.
    /// Default [`TOAST_EDGE_GAP`].
    pub edge_gap: f32,
}

impl Default for ToastHostProps {
    fn default() -> Self {
        Self {
            test_id: None,
            placement: Reactive::Static(ToastPlacement::default()),
            edge_gap: Reactive::Static(TOAST_EDGE_GAP),
            styles: Default::default(),
        }
    }
}

/// Renders the process-global toast queue. Mount once near the app
/// root; the `push_toast*` family (from anywhere) enqueues entries that
/// appear here as a non-modal, touch-passthrough overlay anchored per
/// `placement`.
#[component]
pub fn ToastHost(props: &ToastHostProps) -> Element {
    let q = queue();
    // TODO(reactive-sweep): route `placement`/`edge_gap` reactively into the
    // portal `placement()` + the positioner sheet. Both drive STRUCTURE — the
    // viewport strip the portal anchors to and the positioner's flex rules —
    // captured by value into the portal builder + the (static) positioner
    // StyleSheet closure, not a reactive style sink. A live signal would need
    // the overlay rebuilt / the sheet re-derived on change. The host is mounted
    // once with fixed placement in practice, so snapshotting matches usage.
    let placement = props.placement.get();
    let gap = props.edge_gap.get();

    let styles = props.styles.clone();
    // The fixed-width stack of cards.
    let stack_style = ToastStyles::stack().overridden(styles.stack.as_ref());
    let test_id = props.test_id;
    let card_id = crate::testing::part(test_id, "card");
    let stack = ui! {
        view(style = stack_style) {
            for entry in q, key = entry.id {
                ToastCard(test_id = card_id, host_test_id = test_id, entry = entry, styles = styles.clone())
            }
        }
    };

    // The positioner pushes the stack into the requested region (the
    // `position` arm) with `gap` px from the hugged edge(s) (inline — a
    // continuous value).
    let positioner_style = ToastStyles::positioner()
        .set(placement.position())
        .inline(edge_gap_rules(gap))
        .overridden(props.styles.positioner.as_ref());
    let positioner = with_test_id!(runtime_core::view(vec![stack]), test_id).with_style(positioner_style).into_element();

    runtime_core::overlay(vec![positioner])
        .placement(placement.viewport())
        .backdrop(BackdropMode::None)
        .trap_focus(false)
        // Non-modal: the host fills a viewport strip (e.g. full-width along
        // the top) but must not swallow clicks in the empty band. The strip
        // passes pointer events through; only the cards (which re-enable
        // hit-testing) are interactive. See `ToastCard`.
        .click_through(true)
        // Above every other overlay, whenever it opened: a toast pushed
        // while a modal or drawer is up shows over its scrim and can be
        // dismissed, though the host mounted first.
        .layer(PortalLayer::Topmost)
        .into_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{classify, P, TStyle};
    use crate::components::alert::AlertStyles;
    use crate::variant;
    use idea_theme::extensible::tone;
    use idea_theme::testing::with_test_world;
    use idea_theme::theme::{install_idea_theme, light_theme};
    use runtime_core::{resolve_style, Color};

    /// User-reported (docs toast page, web): the FIRST `push_toast` from
    /// a click handler panicked with the kernel's "signal()/effect()
    /// called outside World::enter". Web dispatches author callbacks
    /// OUTSIDE the world by design (staged writes through captured
    /// handles), and the queue lookup was an in-world `inject`. The
    /// imperative API must work from outside a reactive context once any
    /// in-world caller (ToastHost's build) has parked the handle — and
    /// must DROP a pre-host outside-world push instead of panicking.
    /// Fails against the inject-only lookup: the outside-enter push
    /// panics at the world's TLS check.
    #[test]
    fn regression_push_toast_outside_world_enter_does_not_panic() {
        // A pre-host, out-of-world push has nowhere to render — dropped,
        // not a panic. (Fresh test thread ⇒ no parked handle yet.)
        let _ = push_toast("too early", tone::Neutral);

        let world = runtime_core::__World::new();
        world.enter(|| {
            install_idea_theme(light_theme());
            // ToastHost's build parks the queue handle in-world.
            let _ = queue();
        });

        // OUTSIDE enter — the web click-handler shape. Pre-fix this line
        // panicked at the kernel's outside-enter TLS check (the queue
        // lookup was an in-world `inject`); the toast's lifecycle timers
        // additionally run SYNCHRONOUSLY here (no scheduler in tests), so
        // the entry is pushed and auto-removed in the same turn — the
        // assertion below therefore drives the parked handle directly,
        // timer-free, to pin that outside-enter writes land.
        let _ = push_toast("hello", tone::Success);

        let q = queue_for_push().expect("the in-world build parked the handle");
        q.modify(|v| {
            v.push(ToastEntry { id: 424242, ..Default::default() });
        });
        world.flush();
        world.enter(|| {
            assert!(
                queue().get().iter().any(|e| e.id == 424242),
                "an outside-enter write through the parked handle commits on flush"
            );
        });
    }

    /// Regression (empty ToastHost swallowed clicks): the host overlay is
    /// click-through (`pointer-events: none` on web) so its viewport strip
    /// doesn't eat clicks in the empty band. Each card must therefore re-enable
    /// hit-testing on its own box — otherwise the close × and any action button
    /// inside a toast would be dead under the click-through ancestor. The card's
    /// outermost element must resolve `pointer-events: auto`.
    #[test]
    fn regression_toast_card_opts_into_pointer_events() {
        with_test_world(|| {
            let card = ToastCard(&ToastCardProps {
                entry: ToastEntry { id: 1, ..Default::default() },
                ..Default::default()
            });
            let pe = match classify(card) {
                P::View { style: Some(TStyle::App(app)), .. } => {
                    resolve_style(&app).pointer_events
                }
                _ => panic!("a toast card wraps its content in a styled view"),
            };
            assert_eq!(
                pe,
                Some(PointerEvents::Auto),
                "toast card must opt back into pointer-events under the click-through host",
            );
    });
    }

    /// Regression (dark theme: the page showed through a toast): a standard
    /// toast's Soft fill is a 16%-alpha wash in the dark theme, and nothing
    /// under it was opaque, so the sidebar text behind a bottom-left toast
    /// read through its title. The card's animated content must sit on an
    /// opaque, shadowed layer — inside `presence`, so it fades with the
    /// content rather than lingering as a blank box on exit.
    /// CrewForge: a toast pushed with a modal or drawer open drew under it —
    /// dimmed by the scrim, hidden by the drawer, not dismissable — because
    /// portals stacked by mount order and the host mounts first. The host's
    /// portal root is in the topmost layer (`TOPMOST_PORTAL_Z`, which every
    /// backend stacks above later normal portals) and still takes no hits.
    #[test]
    fn regression_toast_host_stacks_above_later_overlays() {
        use runtime_core::primitives::portal::TOPMOST_PORTAL_Z;
        with_test_world(|| {
            let host = ToastHost(&ToastHostProps::default());
            let mut portals = crate::test_support::portals(host);
            assert_eq!(portals.len(), 1, "one portal: the host has no backdrop");
            let rules = match portals.remove(0) {
                P::Portal { style: Some(TStyle::Rules(r)), .. } => r,
                _ => panic!("the host's portal root carries static rules"),
            };
            assert_eq!(rules.z_index, Some(TOPMOST_PORTAL_Z));
            assert_eq!(rules.pointer_events, Some(PointerEvents::None), "the strip stays click-through");
        });
    }

    #[test]
    fn regression_dark_toast_sits_on_an_opaque_surface() {
        with_test_world(|| {
            install_idea_theme(idea_theme::theme::dark_theme());
            let soft_alert = resolve_style(
                &AlertStyles::root().raw("tone", "success").set(AlertVariant::Soft).into_style_application(),
            );
            let wash = soft_alert.background.clone().expect("soft fill").resolve();
            assert!(wash.0.starts_with("rgba"), "precondition: the dark soft fill is translucent ({})", wash.0);

            let card = ToastCard(&ToastCardProps {
                entry: ToastEntry { id: 9, ..Default::default() },
                ..Default::default()
            });
            let presence = match classify(card) {
                P::View { mut children, .. } => children.remove(0),
                _ => panic!("a toast card is a view"),
            };
            let layer = match classify(presence) {
                P::Presence { child, .. } => child(),
                _ => panic!("the card animates its content through presence"),
            };
            let rules = match classify(layer) {
                P::View { style: Some(TStyle::App(app)), .. } => resolve_style(&app),
                _ => panic!("presence's child is the styled surface layer"),
            };
            let bg = rules.background.clone().expect("the surface layer is filled").resolve();
            assert!(!bg.0.starts_with("rgba") && !bg.0.eq_ignore_ascii_case("transparent"), "opaque fill, got {}", bg.0);
            assert!(rules.shadow.is_some(), "the toast is raised off the page");
        });
    }

    /// Walk the rendered tree and return the first `Text` node's resolved
    /// color (DFS, into Views and Pressables — enough for an Alert's
    /// title/body/close shape).
    fn first_text_color(el: Element) -> Option<Color> {
        match classify(el) {
            P::Text { style, .. } => {
                let app = match style? {
                    TStyle::App(a) => a,
                    _ => return None,
                };
                resolve_style(&app).color.clone().map(|c| c.resolve())
            }
            P::View { children, .. } | P::Pressable { children, .. } => {
                children.into_iter().find_map(first_text_color)
            }
            _ => None,
        }
    }

    fn alert_children(el: Element) -> Vec<Element> {
        match classify(el) {
            P::View { children, .. } => children,
            _ => panic!("a standard toast renders an Alert View"),
        }
    }

    /// Regression: a standard (Filled) toast must render its text in the
    /// intent foreground, not the default label color. A hand-rolled
    /// `view + text` surface that sets no `color` is fine on web (the
    /// container fill cascades), but on iOS/Android (no text-color
    /// inheritance) the title renders in the default dark color and
    /// vanishes on the solid fill. Routing the
    /// standard path through `Alert` carries Alert's per-node color
    /// stamping, so the title text node carries the intent foreground.
    #[test]
    fn regression_filled_toast_text_carries_intent_color() {
        with_test_world(|| {
            install_idea_theme(light_theme());

            let expected = resolve_style(
                &AlertStyles::root().raw("tone", "primary").set(AlertVariant::Filled).into_style_application(),
            )
            .color
            .clone()
            .expect("the filled container resolves a foreground")
            .resolve();

            let surface =
                Toast::new("Saved").tone(tone::Primary).variant(variant::Filled).into_render(1)();

            let title_color =
                first_text_color(surface).expect("the toast's title carries its own color");
            assert_eq!(title_color, expected, "toast title is the intent text color");
            assert_eq!(expected.0.to_ascii_lowercase(), "#ffffff");
    });
    }

    /// The builder shows a close × by default; `closable(false)` removes it
    /// (the Alert then renders just its content column).
    #[test]
    fn builder_closable_toggles_the_close() {
        with_test_world(|| {
            install_idea_theme(light_theme());

            let with_close = alert_children(Toast::new("hi").into_render(1)());
            assert_eq!(with_close.len(), 2, "content + default close ×");

            let no_close = alert_children(Toast::new("hi").closable(false).into_render(2)());
            assert_eq!(no_close.len(), 1, "closable(false) → content only");
    });
    }

    /// An action slot renders between the content and the (default) close.
    #[test]
    fn builder_action_renders_between_content_and_close() {
        with_test_world(|| {
            install_idea_theme(light_theme());

            let surface = Toast::new("hi")
                .action(|| runtime_core::text("Undo".to_string()).into_element())
                .into_render(7)();
            let mut children = alert_children(surface);
            assert_eq!(children.len(), 3, "content + action + close");
            match classify(children.remove(1)) {
                P::Text { .. } => {}
                _ => panic!("action slot renders the provided element"),
            }
    });
    }
}

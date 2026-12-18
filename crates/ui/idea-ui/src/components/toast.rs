//! `Toast` — transient, auto-dismissing notifications.
//!
//! Set `ToastHost(test_id = Some("alerts"))` to wait for all entering or leaving cards. A
//! card has the local name `card` by default. Name one notification with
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
//!     .action_button("Retry", retry)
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
//! ## What a standard toast draws, and how an app changes it
//!
//! A standard toast (every `push_toast*` and [`Toast`] builder toast) is a
//! [`ToastSpec`] — message, body, tone, variant, action, close — drawn by
//! [`StandardToast`]: a banner with the tone's icon, the title and body, an
//! optional action and a ✕ (on by default) wired to [`dismiss_toast`]. Its
//! styles are [`ToastStyles`]' own slots (`banner`, `main`, `icon`, `text`,
//! `title`, `body`, `action`, `action_label`, `close`, `glyph`) on the same
//! `tone` × `variant` axes as [`Alert`](crate::Alert), so the default look
//! is an Alert's while `ToastStyles::restyle` changes toasts without
//! touching inline Alerts (and an `AlertStyles` restyle no longer reaches
//! toasts). Each text and glyph slot carries the fill's foreground on its
//! own node — native text and icons inherit no color from their container.
//!
//! The `variant` axis adds [`ToastVariant::Inverse`], the snackbar look: a
//! near-black surface (the theme's `text` colour, so it flips to near-white
//! in the dark theme), `text_inverse` title, body, ✕ and action label, and
//! the tone's colour on the icon alone. Pick a variant app-wide with
//! `ToastHost(variant = Some(ToastVariant::Inverse))` (or
//! `ToastStyles::set_default(ToastVariant::Inverse)` at boot); a toast that
//! names its own (`push_toast_with`, [`Toast::variant`]) keeps it.
//!
//! To draw standard toasts entirely your own way, give the host a renderer:
//! `ToastHost(render = Some(Rc::new(|toast: ToastSpec| ui! { … })))`. It
//! runs for every standard toast without touching a call site; call
//! `StandardToast(spec = toast)` from it to fall back to the default.
//!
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
    after_ms_detached, component, component_styles, presence, ui, unscope, AlignItems, AlignSelf, Color, Cursor,
    Easing, Element, FlexDirection, FontWeight, IdealystSchema, IntoElement, JustifyContent, Length, PointerEvents,
    PresenceAnim, PresenceState, Reactive, Signal, SlotRestyle, SlotStyle, StyleRules, Tokenized,
};

use idea_theme::extensible::{semantic_tones, with_idea_theme, ToneRef};

use crate::components::alert::{auto_glyph, AlertVariant};
use crate::components::date_input::CLEAR_GLYPH;
use crate::components::tone_slots::{bordered_surface_arms, foreground_arms, pill_icon};
use crate::modifiers::{marker_into_axis, variant};
use crate::theme::IdeaThemeRef;

/// Line height of a standard toast's title — the line its icon and ✕
/// center on. The same as an Alert's, so the default look matches.
const TITLE_LINE_PX: f32 = 20.0;
/// Size of the tone icon and of the ✕ glyph.
const GLYPH_PX: f32 = 16.0;

component_styles! {
    /// The styled sections of [`ToastHost`] and of the standard toast it
    /// draws ([`StandardToast`]).
    pub Toast<IdeaThemeRef> {
        /// A standard toast's surface treatment: Alert's four tone-aware
        /// recipes, plus `inverse` (near-black surface, light text, the tone
        /// on the icon alone). Open: an app adds values with restyle arms.
        axis variant { filled, #[default] soft, outlined, ghost, inverse }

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
        /// over arbitrary app content: a Soft banner's fill is translucent
        /// in the dark theme (and absent for Ghost/Outlined), so without
        /// this layer the page shows through. The radius matches the
        /// banner's, so its border traces this layer's edge. Takes the
        /// toast's `variant` (a [`push_toast_node`] toast has none, so it
        /// keeps the default).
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
            variant variant {
                inverse(t) { background: t.color.text() }
            }
        }

        /// A standard toast's banner: the tone × variant fill with a 1px
        /// border on every variant (as Alert draws), a row of the `main`
        /// row, the action and the ✕.
        slot banner {
            extend(banner_surfaces)
            base(t) {
                flex_direction: FlexDirection::Row,
                align_self: AlignSelf::Stretch,
                align_items: AlignItems::Center,
                gap: t.spacing.md(),
                padding_vertical: t.spacing.md(),
                padding_horizontal: t.spacing.lg(),
                border_radius: t.radius.md(),
            }
            variant variant {
                inverse(t) {
                    background: t.color.text(),
                    color: t.color.text_inverse(),
                    border_width: 1.0,
                    border_color: t.color.text(),
                }
            }
        }

        /// The icon + title/body row. Grows to fill and may shrink
        /// (wrapping text), so the action and ✕ align to the far edge.
        slot main {
            base(t) {
                flex_direction: FlexDirection::Row,
                align_self: AlignSelf::Stretch,
                align_items: AlignItems::FlexStart,
                gap: t.spacing.sm(),
                flex_grow: 1.0,
                flex_shrink: 1.0,
                min_width: 0.0,
            }
        }

        /// The tone icon, centered on the title's line: the fill's
        /// foreground on the Alert variants, the tone's colour on
        /// `inverse` (a neutral or secondary tone keeps the light text
        /// colour there, since their fills are dark greys).
        slot icon {
            extend(icon_foregrounds)
            base(_t) {
                width: GLYPH_PX,
                height: GLYPH_PX,
                flex_shrink: 0.0,
                // idealyst-lint-disable-next-line theme-only -- centers the glyph on the title's fixed line box, as Alert does
                margin_top: (TITLE_LINE_PX - GLYPH_PX) / 2.0,
            }
            variant variant {
                inverse(t) { color: t.color.text_inverse() }
            }
        }

        /// The title/body column.
        slot text {
            base(_t) {
                flex_direction: FlexDirection::Column,
                flex_grow: 1.0,
                flex_shrink: 1.0,
                min_width: 0.0,
                // Below the theme's smallest spacing step (`xs` = 4px).
                // idealyst-lint-disable-next-line theme-only -- below the smallest spacing step; matches Alert's title/body gap
                gap: Length::Px(2.0),
            }
        }

        /// The title, in the fill's foreground.
        slot title {
            extend(text_foregrounds)
            base(t) {
                font_size: t.typography.body_size(),
                font_weight: FontWeight::SemiBold,
                line_height: TITLE_LINE_PX,
            }
            variant variant {
                inverse(t) { color: t.color.text_inverse() }
            }
        }

        /// The body line, in the fill's foreground.
        slot body {
            extend(text_foregrounds)
            base(t) {
                font_size: t.typography.body_sm_size(),
                font_weight: FontWeight::Normal,
                line_height: 18.0,
            }
            variant variant {
                inverse(t) { color: t.color.text_inverse() }
            }
        }

        /// The text button [`Toast::action_button`] draws: no fill, a
        /// small hit pad, dimmed until hovered. (An action from
        /// [`Toast::action`] is the author's own element and skips it.)
        slot action {
            base(t) {
                background: Color("transparent".into()),
                padding_vertical: t.spacing.xs(),
                padding_horizontal: t.spacing.sm(),
                border_radius: t.radius.sm(),
                align_items: AlignItems::Center,
                justify_content: JustifyContent::Center,
                cursor: Cursor::Pointer,
                flex_shrink: 0.0,
                opacity: 0.85,
            }
            state hovered(_t) { opacity: 1.0 }
            transitions {
                opacity: 150ms EaseOut,
            }
        }

        /// The action button's label, in the fill's foreground.
        slot action_label {
            extend(text_foregrounds)
            base(t) {
                font_size: t.typography.body_size(),
                font_weight: FontWeight::SemiBold,
                line_height: TITLE_LINE_PX,
            }
            variant variant {
                inverse(t) { color: t.color.text_inverse() }
            }
        }

        /// The built-in close button: a title-line-high square with no fill,
        /// at the banner's top corner, dimmed until hovered.
        slot close {
            base(_t) {
                background: Color("transparent".into()),
                padding: 0.0,
                align_self: AlignSelf::FlexStart,
                align_items: AlignItems::Center,
                justify_content: JustifyContent::Center,
                cursor: Cursor::Pointer,
                width: TITLE_LINE_PX,
                height: TITLE_LINE_PX,
                flex_shrink: 0.0,
                opacity: 0.7,
            }
            state hovered(_t) { opacity: 1.0 }
            transitions {
                opacity: 150ms EaseOut,
            }
        }

        /// The close button's ✕, in the fill's foreground.
        slot glyph {
            extend(text_foregrounds)
            base(_t) {
                width: GLYPH_PX,
                height: GLYPH_PX,
            }
            variant variant {
                inverse(t) { color: t.color.text_inverse() }
            }
        }
    }
}

fn banner_surfaces(s: &mut SlotRestyle<'_, ToastStyles>) {
    bordered_surface_arms(s, &semantic_tones());
}

fn text_foregrounds(s: &mut SlotRestyle<'_, ToastStyles>) {
    foreground_arms(s, &semantic_tones());
}

/// Tones whose fill is a grey: on the inverse surface their icon keeps the
/// light text colour, since a dark grey would vanish on near-black.
const GREY_TONES: [&str; 2] = ["neutral", "secondary"];

/// The Alert variants' foregrounds, plus one `(tone, inverse)` compound per
/// coloured tone putting the tone's solid fill on the icon. A compound
/// outranks the slot's single-axis `inverse` arm, so the text colour that
/// arm sets is what the grey tones keep.
fn icon_foregrounds(s: &mut SlotRestyle<'_, ToastStyles>) {
    let tones = semantic_tones();
    foreground_arms(s, &tones);
    with_idea_theme(|theme| {
        for tone in tones.iter().filter(|t| !GREY_TONES.contains(&t.key())) {
            s.raw_compound(
                &[("tone", tone.key()), ("variant", ToastVariant::Inverse.key())],
                StyleRules { color: Some(tone.fill_bg(theme)), ..Default::default() },
            );
        }
    });
}

marker_into_axis!(ToastVariant {
    variant::Filled => Filled,
    variant::Soft => Soft,
    variant::Outlined => Outlined,
    variant::Ghost => Ghost,
});

/// An Alert variant names the toast variant with the same key, so
/// `Toast::variant(AlertVariant::Filled)` and `push_toast_with(…,
/// variant::Filled)` keep working. An app value defined on Alert's axis
/// needs its own restyle arm on `ToastStyles` to style a toast.
impl From<AlertVariant> for ToastVariant {
    fn from(v: AlertVariant) -> Self {
        ToastVariant::define(v.key())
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
// What a toast is
// =============================================================================

/// A toast's close affordance. A toast shows the standard ✕ unless it opts
/// out, and a `Custom` look is wrapped so a press dismisses the toast.
#[derive(Clone, Default, runtime_core::Remote)]
pub enum ToastClose {
    /// The standard ✕, wired to dismiss this toast (the default).
    #[default]
    Auto,
    /// No close affordance.
    Off,
    /// A caller-supplied close *look* (a thunk, so the card can rebuild
    /// it); the toast wraps it so a press dismisses.
    Custom(Rc<dyn Fn() -> Element>),
}

/// A toast's trailing action.
#[derive(Clone, runtime_core::Remote)]
pub enum ToastAction {
    /// A text button the toast draws itself, in its `action` and
    /// `action_label` slots, so it is readable on every variant. A press
    /// runs `on_press`, then dismisses the toast.
    Button {
        /// The button's words ("Undo", "Retry").
        label: String,
        /// Runs on a press, before the toast dismisses.
        on_press: Rc<dyn Fn()>,
    },
    /// The author's own element, built verbatim (a thunk, so the card can
    /// rebuild it). It carries its own colours, so pick ones that read on
    /// the toast's variant.
    Element(Rc<dyn Fn() -> Element>),
}

/// Everything a standard toast shows: what [`Toast`] and the `push_toast*`
/// one-liners queue, and what a [`ToastHost`] `render` function receives.
#[derive(Clone, runtime_core::Remote)]
pub struct ToastSpec {
    /// The queue's id for this toast; [`ToastSpec::dismiss`] closes it.
    pub id: u64,
    /// Optional per-notification robot id.
    pub test_id: Option<&'static str>,
    /// The title line.
    pub message: String,
    /// An optional second line beneath the title.
    pub body: Option<String>,
    /// Semantic palette (Success/Danger/…).
    pub tone: ToneRef,
    /// The toast's variant: its own when the push named one, else the
    /// host's `variant`, else `None` (the axis default).
    pub variant: Option<ToastVariant>,
    /// The trailing action, if any.
    pub action: Option<ToastAction>,
    /// The close affordance.
    pub close: ToastClose,
}

impl ToastSpec {
    /// Begin dismissing this toast (what the standard ✕ does).
    pub fn dismiss(&self) {
        dismiss_toast(self.id);
    }
}

impl Default for ToastSpec {
    fn default() -> Self {
        Self {
            id: 0,
            test_id: None,
            message: String::new(),
            body: None,
            tone: idea_theme::extensible::tone::Neutral.into(),
            variant: None,
            action: None,
            close: ToastClose::Auto,
        }
    }
}

/// A host-level renderer for standard toasts: `ToastHost(render = …)`.
pub type ToastRender = Rc<dyn Fn(ToastSpec) -> Element>;

/// What a queued toast draws.
#[derive(Clone, runtime_core::Remote)]
enum ToastContent {
    /// A standard toast, drawn by the host's renderer or [`StandardToast`].
    Standard(Rc<ToastSpec>),
    /// [`push_toast_node`] content, re-run by the card.
    Node(Rc<dyn Fn() -> Element>),
}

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
    /// What the card draws: a standard toast's spec or
    /// [`push_toast_node`] content. Private: a toast is constructed
    /// through the builder / push functions, never field-by-field.
    content: ToastContent,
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
/// guarded `set`). The content is compared by identity — pointer equality
/// is the honest comparison for closures; `id`/`leaving` carry the queue's
/// observable state, so a `leaving` flip or membership change always
/// notifies.
impl PartialEq for ToastEntry {
    fn eq(&self, other: &Self) -> bool {
        let same_content = match (&self.content, &other.content) {
            (ToastContent::Standard(a), ToastContent::Standard(b)) => Rc::ptr_eq(a, b),
            (ToastContent::Node(a), ToastContent::Node(b)) => Rc::ptr_eq(a, b),
            _ => false,
        };
        self.test_id == other.test_id && self.id == other.id && self.leaving == other.leaving && same_content
    }
}

impl Default for ToastEntry {
    fn default() -> Self {
        Self {
            test_id: None,
            id: 0,
            content: ToastContent::Node(Rc::new(|| ui! { view {} })),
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

/// Fluent builder for a configured toast. Start with [`Toast::new`], chain
/// options, then [`push`](Toast::push). The `push_toast`/`push_toast_with`
/// one-liners delegate here.
///
/// `action` and `close_with` take a thunk (`|| ui! { … }`) rather than a
/// built element: the card may rebuild its surface and `Element` isn't
/// `Clone`, so the slot has to be re-buildable.
pub struct Toast {
    spec: ToastSpec,
}

impl Toast {
    /// Start a toast with `message` as its title. Defaults: neutral tone,
    /// the host's variant, no body, no action, close ✕ on.
    pub fn new(message: impl Into<String>) -> Self {
        Self { spec: ToastSpec { message: message.into(), ..Default::default() } }
    }

    /// Name this notification for robot lookup and enter/exit waits.
    pub fn test_id(mut self, id: &'static str) -> Self {
        self.spec.test_id = Some(id);
        self
    }

    /// Semantic palette (Success/Danger/…).
    pub fn tone(mut self, tone: impl Into<ToneRef>) -> Self {
        self.spec.tone = tone.into();
        self
    }

    /// Surface treatment (Filled/Soft/Outlined/Ghost, [`ToastVariant::Inverse`],
    /// or an app value of the toast's variant axis). Wins over the host's
    /// `variant`.
    pub fn variant(mut self, variant: impl Into<ToastVariant>) -> Self {
        self.spec.variant = Some(variant.into());
        self
    }

    /// A second detail line beneath the title.
    pub fn body(mut self, body: impl Into<String>) -> Self {
        self.spec.body = Some(body.into());
        self
    }

    /// Trailing action: your own element — e.g. a `Button`. A thunk (see
    /// the type docs). For a text button readable on every variant, use
    /// [`action_button`](Self::action_button).
    pub fn action(mut self, action: impl Fn() -> Element + 'static) -> Self {
        self.spec.action = Some(ToastAction::Element(Rc::new(action)));
        self
    }

    /// Trailing action drawn by the toast: a text button with `label` in
    /// the fill's foreground. A press runs `on_press`, then dismisses the
    /// toast.
    pub fn action_button(mut self, label: impl Into<String>, on_press: impl Fn() + 'static) -> Self {
        self.spec.action = Some(ToastAction::Button { label: label.into(), on_press: Rc::new(on_press) });
        self
    }

    /// Toggle the close ×. `true` (the default) shows it; `false` removes
    /// it.
    pub fn closable(mut self, closable: bool) -> Self {
        self.spec.close = if closable { ToastClose::Auto } else { ToastClose::Off };
        self
    }

    /// Replace the default × with your own close *look*; a press still
    /// dismisses the toast. A thunk (see the type docs).
    pub fn close_with(mut self, close: impl Fn() -> Element + 'static) -> Self {
        self.spec.close = ToastClose::Custom(Rc::new(close));
        self
    }

    /// Enqueue the toast. Returns its id (pass to [`dismiss_toast`] to
    /// close it early).
    pub fn push(self) -> u64 {
        enqueue(move |id| self.into_entry(id))
    }

    /// The queue entry for this toast under the id the queue assigned it.
    fn into_entry(self, id: u64) -> ToastEntry {
        let spec = ToastSpec { id, ..self.spec };
        ToastEntry { test_id: spec.test_id, id, content: ToastContent::Standard(Rc::new(spec)), leaving: false }
    }
}

/// Push a standard toast (the host's variant, close × on). Returns the
/// toast's id (pass to [`dismiss_toast`] to close it early).
///
/// From remote code it pushes onto the APP's queue (see
/// [`push_tone_toast`]), where the app's `ToastHost` shows it.
pub fn push_toast(message: impl Into<String>, tone: impl Into<ToneRef>) -> u64 {
    push_tone_toast(message.into(), tone.into())
}

/// Push a standard toast with an explicit variant (it wins over the host's).
pub fn push_toast_with(
    message: impl Into<String>,
    tone: impl Into<ToneRef>,
    variant: impl Into<AlertVariant>,
) -> u64 {
    push_standard_toast(message.into(), tone.into(), variant.into())
}

/// What [`push_toast`] does, with a concrete signature: a `#[host_fn]`, so
/// remote code's toast lands on the app's queue (the queue is the app's; a
/// bundle's own copy has no `ToastHost`). The toast takes the host's
/// variant. The tone crosses by key.
#[runtime_core::host_fn]
pub fn push_tone_toast(message: String, tone: ToneRef) -> u64 {
    Toast::new(message).tone(tone).push()
}

/// What [`push_toast_with`] does, with a concrete signature: a
/// `#[host_fn]` like [`push_tone_toast`]. The tone and variant cross by
/// key. Toasts built from closures — a [`Toast`] with an `action`,
/// [`push_toast_node`] — stay in whichever side builds them.
#[runtime_core::host_fn]
pub fn push_standard_toast(message: String, tone: ToneRef, variant: AlertVariant) -> u64 {
    Toast::new(message).tone(tone).variant(variant).push()
}

/// Push a toast whose content is built by `render` — full control over the
/// surface. `render` receives the toast's id so it can wire its own
/// dismiss/close/actions (e.g. `dismiss_toast(id)`), and is re-run by the
/// card on each render (so it may read signals). Returns the id. The
/// host's `render` and `variant` don't apply to it.
///
/// [`Alert`](crate::Alert) is the recommended surface; the [`Toast`]
/// builder covers the common cases without the id plumbing.
pub fn push_toast_node(render: impl Fn(u64) -> Element + 'static) -> u64 {
    let render = Rc::new(render);
    enqueue(move |id| ToastEntry {
        test_id: None,
        id,
        content: ToastContent::Node(Rc::new(move || render(id))),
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
// StandardToast
// =============================================================================

#[runtime_core::props(styles = ToastStyles)]
#[derive(IdealystSchema)]
pub struct StandardToastProps {
    /// Robot id for the banner. Its action and ✕ use the same id with an
    /// `action` / `close` suffix.
    #[prop(static)]
    pub test_id: Option<&'static str>,
    /// The toast to draw. A [`ToastHost`] passes each queued one; a
    /// `render` function passes the spec it received.
    #[prop(static)]
    pub spec: ToastSpec,
}

impl Default for StandardToastProps {
    fn default() -> Self {
        Self { test_id: None, spec: ToastSpec::default(), styles: Default::default() }
    }
}

/// The default look of a standard toast: a banner with the tone's icon,
/// the title and optional body, the optional action and the ✕, styled by
/// [`ToastStyles`] on the spec's tone and variant. Call it from a
/// [`ToastHost`] `render` function to fall back to the default.
#[component]
pub fn StandardToast(props: &StandardToastProps) -> Element {
    let spec = props.spec.clone();
    let styles = props.styles.clone();
    let test_id = props.test_id;
    let id = spec.id;

    let mut values = ToastStyles::values().raw("tone", spec.tone.key());
    if let Some(v) = spec.variant {
        values = values.set(v);
    }
    let slot = {
        let values = values.clone();
        move |s: SlotStyle<ToastStyles>| s.values(&values)
    };

    let icon_slot: Rc<dyn Fn() -> SlotStyle<ToastStyles>> = {
        let (slot, styles) = (slot.clone(), styles.clone());
        Rc::new(move || slot(ToastStyles::icon()).overridden(styles.icon.as_ref()))
    };
    let icon_node = pill_icon(auto_glyph(spec.tone.key()), &icon_slot);

    let title_style = slot(ToastStyles::title()).overridden(styles.title.as_ref());
    let body_node: Option<Element> = spec.body.clone().map(|body| {
        let body_style = slot(ToastStyles::body()).overridden(styles.body.as_ref());
        ui! { text(style = body_style) { body } }
    });

    let action_node: Option<Element> = match spec.action.clone() {
        None => None,
        Some(ToastAction::Element(build)) => Some(build()),
        Some(ToastAction::Button { label, on_press }) => {
            let label_style = slot(ToastStyles::action_label()).overridden(styles.action_label.as_ref());
            let label_node = ui! { text(style = label_style) { label } };
            let button = runtime_core::pressable(vec![label_node], move || {
                on_press();
                dismiss_toast(id);
            })
            .with_style(slot(ToastStyles::action()).overridden(styles.action.as_ref()));
            Some(with_test_id!(button, crate::testing::part(test_id, "action")).into_element())
        }
    };

    let close_node: Option<Element> = match spec.close.clone() {
        ToastClose::Off => None,
        ToastClose::Auto => {
            let glyph_slot: Rc<dyn Fn() -> SlotStyle<ToastStyles>> = {
                let (slot, styles) = (slot.clone(), styles.clone());
                Rc::new(move || slot(ToastStyles::glyph()).overridden(styles.glyph.as_ref()))
            };
            let glyph = pill_icon(CLEAR_GLYPH, &glyph_slot);
            let button = runtime_core::pressable(vec![glyph], move || dismiss_toast(id))
                .with_style(slot(ToastStyles::close()).overridden(styles.close.as_ref()))
                .a11y_label(crate::labels::ui_labels().dismiss.clone());
            Some(with_test_id!(button, crate::testing::part(test_id, "close")).into_element())
        }
        // The author supplies the look; it is wrapped so a press dismisses
        // this toast.
        ToastClose::Custom(look) => {
            let button = runtime_core::pressable(vec![look()], move || dismiss_toast(id))
                .a11y_label(crate::labels::ui_labels().dismiss.clone());
            Some(with_test_id!(button, crate::testing::part(test_id, "close")).into_element())
        }
    };

    let message = spec.message.clone();
    let main_style = slot(ToastStyles::main()).overridden(styles.main.as_ref());
    let text_style = slot(ToastStyles::text()).overridden(styles.text.as_ref());
    let banner_style = slot(ToastStyles::banner()).overridden(styles.banner.as_ref());
    crate::testing::tag(
        ui! {
            view(style = banner_style) {
                view(style = main_style) {
                    icon_node
                    view(style = text_style) {
                        text(style = title_style) { message }
                        body_node
                    }
                }
                action_node
                close_node
            }
        },
        test_id,
    )
}

// =============================================================================
// ToastCard
// =============================================================================

// Reactive-by-default: every field is a custom builder/data struct or a
// host-level setting captured at build — `#[prop(static)]` so the macro
// leaves them as-is. The entry's `leaving` flag is read reactively out of
// the global queue inside `ToastCard`, not via prop reactivity.
#[runtime_core::props(styles = ToastStyles)]
#[derive(IdealystSchema)]
pub struct ToastCardProps {
    /// Robot id for the surface and its work. Parts use the same id with a suffix.
    #[prop(static)]
    pub test_id: Option<&'static str>,
    /// The queued toast this card renders. Supplied by [`ToastHost`]'s
    /// reactive list, not authored directly.
    #[prop(static)]
    pub entry: ToastEntry,
    /// The host's variant, for a standard toast that names none.
    #[prop(static)]
    pub variant: Option<ToastVariant>,
    /// The host's renderer for standard toasts; `None` draws
    /// [`StandardToast`].
    #[prop(static)]
    pub render: Option<ToastRender>,
}

impl Default for ToastCardProps {
    fn default() -> Self {
        Self {
            test_id: None,
            entry: ToastEntry::default(),
            variant: None,
            render: None,
            styles: Default::default(),
        }
    }
}

/// One toast surface. Draws the entry's content — a standard toast through
/// the host's renderer or [`StandardToast`], or [`push_toast_node`]
/// content — and fades/slides itself in and out via `presence`, driven by
/// the entry's `leaving` flag.
#[component]
pub fn ToastCard(props: &ToastCardProps) -> Element {
    let entry = props.entry.clone();
    let id = entry.id;
    let test_id = entry.test_id.or(props.test_id);
    let content = entry.content.clone();
    let host_variant = props.variant;
    let render = props.render.clone();

    // The card content on its opaque layer, re-run by `presence`.
    let styles = props.styles.clone();
    let surface = move || {
        let (child, variant) = match &content {
            ToastContent::Standard(spec) => {
                let mut spec = (**spec).clone();
                spec.variant = spec.variant.or(host_variant);
                let variant = spec.variant;
                let child = match &render {
                    Some(render) => render(spec),
                    None => StandardToast(&StandardToastProps { spec, styles: styles.clone(), ..Default::default() }),
                };
                (child, variant)
            }
            ToastContent::Node(build) => (build(), None),
        };
        let mut layer = ToastStyles::surface();
        if let Some(v) = variant {
            layer = layer.set(v);
        }
        let layer = layer.overridden(styles.surface.as_ref());
        ui! { view(style = layer) { child } }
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
// enum, `edge_gap`) → `Reactive<…>`. `variant` and `render` are host-wide
// settings read when each card builds — `#[prop(static)]`.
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
    /// The variant of every standard toast that names none (a plain
    /// `push_toast`): e.g. `Some(ToastVariant::Inverse)` for the snackbar
    /// look. Default `None`: the axis default (Soft, unless the app
    /// changed it with `ToastStyles::set_default`).
    #[prop(static)]
    pub variant: Option<ToastVariant>,
    /// Draws every standard toast instead of [`StandardToast`]. Receives
    /// the toast's [`ToastSpec`] (its variant already resolved against
    /// `variant`); its element sits on the `surface` layer and animates
    /// like any card. [`push_toast_node`] toasts don't go through it.
    #[prop(static)]
    pub render: Option<ToastRender>,
}

impl Default for ToastHostProps {
    fn default() -> Self {
        Self {
            test_id: None,
            placement: Reactive::Static(ToastPlacement::default()),
            edge_gap: Reactive::Static(TOAST_EDGE_GAP),
            variant: None,
            render: None,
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
    let variant = props.variant;
    let render = props.render.clone();
    let stack = ui! {
        view(style = stack_style) {
            for entry in q, key = entry.id {
                ToastCard(
                    test_id = card_id,
                    entry = entry,
                    variant = variant,
                    render = render.clone(),
                    styles = styles.clone(),
                )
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

    // Non-modal: the host fills a viewport strip (e.g. full-width along the
    // top) but must not swallow clicks in the empty band. The strip passes
    // pointer events through (`click_through`); only the cards (which
    // re-enable hit-testing) are interactive. See `ToastCard`. The topmost
    // layer puts it above every other overlay, whenever it opened: a toast
    // pushed while a modal or drawer is up shows over its scrim and can be
    // dismissed, though the host mounted first.
    let viewport = placement.viewport();
    ui! {
        overlay(
            placement = viewport,
            backdrop = BackdropMode::None,
            trap_focus = false,
            click_through = true,
            layer = PortalLayer::Topmost,
        ) {
            positioner
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{classify, text_nodes, P, TStyle};
    use crate::components::alert::AlertStyles;
    use crate::variant;
    use idea_theme::extensible::tone;
    use idea_theme::testing::with_test_world;
    use idea_theme::theme::{install_idea_theme, light_theme};
    use idea_theme::extensible::Tone as _;
    use idea_theme::theme::IdeaTheme as _;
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
                P::View { style: Some(TStyle::App(app)), .. } => resolve_style(&app).pointer_events,
                _ => panic!("a toast card wraps its content in a styled view"),
            };
            assert_eq!(
                pe,
                Some(PointerEvents::Auto),
                "toast card must opt back into pointer-events under the click-through host",
            );
        });
    }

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

    /// The styled layer `presence` animates inside a card, and the content
    /// drawn on it.
    fn card_layer(props: ToastCardProps) -> (Rc<StyleRules>, Element) {
        let presence = match classify(ToastCard(&props)) {
            P::View { mut children, .. } => children.remove(0),
            _ => panic!("a toast card is a view"),
        };
        let layer = match classify(presence) {
            P::Presence { child, .. } => child(),
            _ => panic!("the card animates its content through presence"),
        };
        match classify(layer) {
            P::View { style: Some(TStyle::App(app)), mut children, .. } => (resolve_style(&app), children.remove(0)),
            _ => panic!("presence's child is the styled surface layer"),
        }
    }

    /// Regression (dark theme: the page showed through a toast): a standard
    /// toast's Soft fill is a 16%-alpha wash in the dark theme, and nothing
    /// under it was opaque, so the sidebar text behind a bottom-left toast
    /// read through its title. The card's animated content must sit on an
    /// opaque, shadowed layer — inside `presence`, so it fades with the
    /// content rather than lingering as a blank box on exit.
    #[test]
    fn regression_dark_toast_sits_on_an_opaque_surface() {
        with_test_world(|| {
            install_idea_theme(idea_theme::theme::dark_theme());
            let soft_banner = resolve_style(
                &ToastStyles::banner().raw("tone", "success").set(ToastVariant::Soft).into_style_application(),
            );
            let wash = soft_banner.background.clone().expect("soft fill").resolve();
            assert!(wash.0.starts_with("rgba"), "precondition: the dark soft fill is translucent ({})", wash.0);

            let (rules, _) = card_layer(ToastCardProps {
                entry: ToastEntry { id: 9, ..Default::default() },
                ..Default::default()
            });
            let bg = rules.background.clone().expect("the surface layer is filled").resolve();
            assert!(!bg.0.starts_with("rgba") && !bg.0.eq_ignore_ascii_case("transparent"), "opaque fill, got {}", bg.0);
            assert!(rules.shadow.is_some(), "the toast is raised off the page");
        });
    }

    /// Walk the rendered tree and return the first `Text` node's resolved
    /// color (DFS, into Views and Pressables — enough for a toast's
    /// title/body/close shape).
    fn first_text_color(el: Element) -> Option<Color> {
        text_nodes(el).into_iter().next()?.1?.color.clone().map(|c| c.resolve())
    }

    /// What the host draws for `toast` without a renderer.
    fn standard(toast: Toast) -> Element {
        StandardToast(&StandardToastProps { spec: toast.into_entry(1).spec().clone(), ..Default::default() })
    }

    impl ToastEntry {
        fn spec(&self) -> &ToastSpec {
            match &self.content {
                ToastContent::Standard(spec) => spec,
                ToastContent::Node(_) => panic!("a node toast has no spec"),
            }
        }
    }

    fn banner_children(el: Element) -> Vec<Element> {
        match classify(el) {
            P::View { children, .. } => children,
            _ => panic!("a standard toast renders a banner View"),
        }
    }

    /// Resolved rules of a slot under `(tone, variant)`.
    fn toast_slot(slot: SlotStyle<ToastStyles>, tone: &'static str, v: ToastVariant) -> Rc<StyleRules> {
        resolve_style(&slot.raw("tone", tone).set(v).into_style_application())
    }

    /// Regression: a standard (Filled) toast must render its text in the
    /// intent foreground, not the default label color. A hand-rolled
    /// `view + text` surface that sets no `color` is fine on web (the
    /// container fill cascades), but on iOS/Android (no text-color
    /// inheritance) the title renders in the default dark color and
    /// vanishes on the solid fill. Every text and glyph slot carries the
    /// intent foreground on its own node.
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

            let surface = standard(Toast::new("Saved").tone(tone::Primary).variant(variant::Filled));
            let title_color = first_text_color(surface).expect("the toast's title carries its own color");
            assert_eq!(title_color, expected, "toast title is the intent text color");
            assert_eq!(expected.0.to_ascii_lowercase(), "#ffffff");
        });
    }

    /// #3649: a standard toast's default look is an Alert's — same fill,
    /// border, padding, radius and foregrounds on every tone × Alert
    /// variant — now drawn through the toast's own slots.
    #[test]
    fn standard_toast_slots_default_to_the_alert_look() {
        with_test_world(|| {
            install_idea_theme(light_theme());
            type Pair = (fn() -> SlotStyle<AlertStyles>, fn() -> SlotStyle<ToastStyles>);
            let pairs: [Pair; 8] = [
                (AlertStyles::root, ToastStyles::banner),
                (AlertStyles::main, ToastStyles::main),
                (AlertStyles::icon, ToastStyles::icon),
                (AlertStyles::content, ToastStyles::text),
                (AlertStyles::title, ToastStyles::title),
                (AlertStyles::body, ToastStyles::body),
                (AlertStyles::close, ToastStyles::close),
                (AlertStyles::glyph, ToastStyles::glyph),
            ];
            for (tone, _) in ToneRef::builtins() {
                for (av, tv) in [
                    (AlertVariant::Filled, ToastVariant::Filled),
                    (AlertVariant::Soft, ToastVariant::Soft),
                    (AlertVariant::Outlined, ToastVariant::Outlined),
                    (AlertVariant::Ghost, ToastVariant::Ghost),
                ] {
                    for (alert, toast) in pairs {
                        let a = resolve_style(&alert().raw("tone", tone).set(av).into_style_application());
                        let t = toast_slot(toast(), tone, tv);
                        assert_eq!(*a, *t, "{tone}/{} differs from Alert's", tv.key());
                    }
                }
            }
            // The default variant is Alert's too.
            assert_eq!(ToastVariant::default(), ToastVariant::Soft);
        });
    }

    /// #3649: restyling a toast slot app-wide changes toasts and leaves
    /// inline Alerts alone (before, the only lever was `AlertStyles`,
    /// which moved every Alert with them).
    #[test]
    fn regression_toast_restyle_leaves_inline_alerts_alone() {
        with_test_world(|| {
            install_idea_theme(light_theme());
            let alert_before = resolve_style(&AlertStyles::title().raw("tone", "success").into_style_application());
            ToastStyles::restyle(|s| {
                s.title().base(|_| StyleRules { font_weight: Some(FontWeight::Bold), ..Default::default() });
            });
            let toast_title = resolve_style(&ToastStyles::title().raw("tone", "success").into_style_application());
            assert_eq!(toast_title.font_weight, Some(FontWeight::Bold), "the toast title takes the restyle");
            let alert_after = resolve_style(&AlertStyles::title().raw("tone", "success").into_style_application());
            assert_eq!(*alert_before, *alert_after, "an inline Alert's title is untouched");
        });
    }

    /// #3649: the Inverse look — the surface and banner in the theme's text
    /// colour, title/body/✕/action label in `text_inverse`, and the tone's
    /// colour on the icon alone (a grey tone's icon keeps the light text
    /// colour).
    #[test]
    fn inverse_toast_tints_only_the_icon() {
        with_test_world(|| {
            install_idea_theme(light_theme());
            let colors = with_idea_theme(|t| t.colors().clone());
            let dark = colors.text.resolve();
            let light = colors.text_inverse.resolve();
            let inv = ToastVariant::Inverse;

            let banner = toast_slot(ToastStyles::banner(), "success", inv);
            assert_eq!(banner.background.clone().map(|c| c.resolve()), Some(dark.clone()));
            assert_eq!(banner.border_top_width.as_ref().map(|w| w.resolve()), Some(1.0), "the same 1px box as every variant");
            for slot in [ToastStyles::title(), ToastStyles::body(), ToastStyles::glyph(), ToastStyles::action_label()] {
                assert_eq!(toast_slot(slot, "success", inv).color.clone().map(|c| c.resolve()), Some(light.clone()));
            }
            let success_fill = with_idea_theme(|t| tone::Success.fill_bg(t).resolve());
            let icon = toast_slot(ToastStyles::icon(), "success", inv);
            assert_eq!(icon.color.clone().map(|c| c.resolve()), Some(success_fill), "the tone lives on the icon");
            let neutral_icon = toast_slot(ToastStyles::icon(), "neutral", inv);
            assert_eq!(neutral_icon.color.clone().map(|c| c.resolve()), Some(light.clone()), "a grey tone's icon stays light");

            let surface = resolve_style(&ToastStyles::surface().set(inv).into_style_application());
            assert_eq!(surface.background.clone().map(|c| c.resolve()), Some(dark));
        });
    }

    /// #3649: `ToastHost(variant = …)` sets the variant of every toast that
    /// names none; a toast's own variant wins.
    #[test]
    fn host_variant_applies_to_toasts_that_name_none() {
        with_test_world(|| {
            install_idea_theme(light_theme());
            let dark = with_idea_theme(|t| t.colors().text.resolve());
            let card = |toast: Toast| {
                card_layer(ToastCardProps {
                    entry: toast.into_entry(3),
                    variant: Some(ToastVariant::Inverse),
                    ..Default::default()
                })
            };
            let (surface, banner) = card(Toast::new("Saved"));
            assert_eq!(surface.background.clone().map(|c| c.resolve()), Some(dark.clone()), "the surface takes the host's variant");
            let banner_bg = match classify(banner) {
                P::View { style: Some(s), .. } => s.resolve().background.clone().map(|c| c.resolve()),
                _ => panic!("a banner view"),
            };
            assert_eq!(banner_bg, Some(dark.clone()), "so does the banner");

            let (surface, _) = card(Toast::new("Saved").variant(variant::Filled));
            assert_ne!(surface.background.clone().map(|c| c.resolve()), Some(dark), "the toast's own variant wins");
        });
    }

    /// #3649: the host's renderer draws every standard toast, receiving its
    /// spec with the host variant resolved; node toasts skip it.
    #[test]
    fn host_renderer_draws_standard_toasts() {
        with_test_world(|| {
            install_idea_theme(light_theme());
            let seen: Rc<std::cell::RefCell<Vec<ToastSpec>>> = Default::default();
            let render: ToastRender = {
                let seen = seen.clone();
                Rc::new(move |spec: ToastSpec| {
                    seen.borrow_mut().push(spec.clone());
                    let words = format!("custom {}", spec.message);
                    ui! { text { words } }
                })
            };
            let props = |entry| ToastCardProps {
                entry,
                variant: Some(ToastVariant::Inverse),
                render: Some(render.clone()),
                ..Default::default()
            };
            let (_, drawn) = card_layer(props(
                Toast::new("Archived").tone(tone::Success).body("3 rows").action_button("Undo", || {}).into_entry(5),
            ));
            assert!(matches!(classify(drawn), P::Text { text: Some(t), .. } if t == "custom Archived"));
            let spec = seen.borrow()[0].clone();
            assert_eq!((spec.id, spec.message.as_str(), spec.body.as_deref()), (5, "Archived", Some("3 rows")));
            assert_eq!(spec.tone.key(), "success");
            assert_eq!(spec.variant, Some(ToastVariant::Inverse), "the host variant is resolved into the spec");
            assert!(matches!(spec.action, Some(ToastAction::Button { ref label, .. }) if label == "Undo"));
            assert!(matches!(spec.close, ToastClose::Auto));

            let node = ToastEntry {
                id: 6,
                content: ToastContent::Node(Rc::new(|| ui! { text { "node" } })),
                ..Default::default()
            };
            let (_, drawn) = card_layer(props(node));
            assert!(matches!(classify(drawn), P::Text { text: Some(t), .. } if t == "node"));
            assert_eq!(seen.borrow().len(), 1, "a push_toast_node toast does not go through the renderer");
        });
    }

    /// The renderer prop takes a closure in `ui!`.
    #[test]
    fn toast_host_render_takes_a_closure_in_ui() {
        with_test_world(|| {
            install_idea_theme(light_theme());
            let _host = ui! {
                ToastHost(
                    variant = Some(ToastVariant::Inverse),
                    render = |toast| ui! { StandardToast(spec = toast) },
                )
            };
        });
    }

    /// `action_button` draws a pressable label in the fill's foreground
    /// (readable on Inverse too).
    #[test]
    fn action_button_label_follows_the_variant() {
        with_test_world(|| {
            install_idea_theme(light_theme());
            let light = with_idea_theme(|t| t.colors().text_inverse.resolve());
            let mut children =
                banner_children(standard(Toast::new("Archived").variant(ToastVariant::Inverse).action_button("Undo", || {})));
            assert_eq!(children.len(), 3, "main + action + close");
            let label = match classify(children.remove(1)) {
                P::Pressable { mut children, .. } => children.remove(0),
                _ => panic!("the action button is a Pressable"),
            };
            let nodes = text_nodes(label);
            assert_eq!(nodes[0].0.as_deref(), Some("Undo"));
            assert_eq!(nodes[0].1.as_ref().and_then(|r| r.color.clone()).map(|c| c.resolve()), Some(light));
        });
    }

    /// `ToastStyles::set_default` changes the variant of every toast that
    /// names none, app-wide.
    #[test]
    fn set_default_makes_inverse_app_wide() {
        with_test_world(|| {
            install_idea_theme(light_theme());
            ToastStyles::set_default(ToastVariant::Inverse);
            let light = with_idea_theme(|t| t.colors().text_inverse.resolve());
            let title = first_text_color(standard(Toast::new("Saved").tone(tone::Success)));
            assert_eq!(title, Some(light));
        });
    }

    /// The builder shows a close × by default; `closable(false)` removes it
    /// (the banner then renders just its main row).
    #[test]
    fn builder_closable_toggles_the_close() {
        with_test_world(|| {
            install_idea_theme(light_theme());

            let with_close = banner_children(standard(Toast::new("hi")));
            assert_eq!(with_close.len(), 2, "content + default close ×");

            let no_close = banner_children(standard(Toast::new("hi").closable(false)));
            assert_eq!(no_close.len(), 1, "closable(false) → content only");
        });
    }

    /// An action slot renders between the content and the (default) close.
    #[test]
    fn builder_action_renders_between_content_and_close() {
        with_test_world(|| {
            install_idea_theme(light_theme());

            let surface = standard(Toast::new("hi").action(|| ui! { text { "Undo" } }));
            let mut children = banner_children(surface);
            assert_eq!(children.len(), 3, "content + action + close");
            match classify(children.remove(1)) {
                P::Text { .. } => {}
                _ => panic!("action slot renders the provided element"),
            }
        });
    }
}

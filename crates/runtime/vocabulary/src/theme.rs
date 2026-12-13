//! # Per-world theme / token / cohort state
//!
//! The installed token table, the pending backend-delivery queues, the
//! theme VERSION signal, and the static-style cohort that a theme swap
//! re-applies — as vocabulary policy on the world kernel.
//!
//! ## Where the state lives — per world, via world context
//!
//! All mutable theme state — the installed token table, the pending
//! delivery queues, the theme VERSION signal, the cohort slab, the
//! default text font, the host-surface slots — lives in a [`ThemeCtx`]
//! stored in the **owning world's context** (`runtime_world::provide`
//! keyed by type). Two worlds on one thread (app world + SSR
//! per-request worlds) therefore have fully independent themes; nothing
//! here is a thread-local.
//!
//! The version signal and the driver effect are created via
//! [`runtime_world::unscoped`] so they are **world-root-owned**: the
//! first styled node to mount lives in some subtree's `collect_owned`
//! scope, and a collected driver would die with that subtree while the
//! rest of the cohort lives on.
//!
//! Sheet **registration** (dedup + pregen + typeface registration +
//! dead-sheet sweep, [`ensure_sheet_registered`]) is ALSO per-world:
//! registration is backend-facing state and a world owns its backend.
//! What deliberately REMAINS thread-level is the **resolution cache**
//! behind `runtime_shared::resolve_style`. It is world-agnostic by
//! construction — keyed by token *names* (token-stable content keys) —
//! and [`update_tokens`] wipes it per swap (so `ComputedLayer` closures
//! re-run against the new theme).
//!
//! ## Delivery model
//!
//! - [`install_tokens`] / [`update_tokens`] record into the world's
//!   `ThemeCtx` and bump the world VERSION signal. Nothing touches the
//!   backend yet (it may not exist).
//! - Every sheet-attach ([`crate::style_attach`]) and the per-world
//!   **theme driver** effect drain the pending queues into the backend
//!   (`StyleOps::install_tokens` / `update_tokens`) — tokens first,
//!   host-surface settings after, the same ordering invariant
//!   `style::flush_pending_host_state` documents (web emits
//!   `body { background: var(--x) }`; the var must exist first).
//! - On a version bump the driver re-fires: drain updates → if the
//!   backend cascades token updates (web `var()`), stop — the browser
//!   re-tints — otherwise fan out every registered cohort entry's
//!   reapply closure (O(1) effects for N static nodes).
//!
//! ## `Tokenized::resolve()`
//!
//! `Tokenized::resolve()` reads runtime-shared's thread-local token
//! registry, not this ctx. The glue's `install_tokens` / `update_tokens`
//! seed that registry, and `ensure_token_read_hook` makes a resolve
//! inside a world effect subscribe to the version signal, so it re-runs
//! on a swap.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::{Rc, Weak};

use runtime_shared::assets::TypefaceId;
use runtime_shared::{Color, FontFamily, StyleRules, StyleSheet, TokenEntry, TokenValue, Tokenized};
use runtime_world::{effect, inject, provide, signal, unscoped, Signal};

use crate::caps::{AppEnvOps, AssetOps, StyleOps};

/// Opaque id of a cohort entry (index into the per-world slab).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(crate) struct CohortId(u32);

struct ThemeState {
    /// Every token installed since the last flush, pending backend
    /// delivery — MERGED by name (a later install's value wins, the
    /// token keeps its first position). NOT a latest-wins slot: two
    /// installs in one window (base theme + an extension's `tokens()`,
    /// say) are both real, and a single slot delivered only the second
    /// while `values` held both — the backend then rendered the first
    /// set's `var(--…)` references unresolved. Merging (rather than
    /// re-sending the whole `values` table) keeps the delivered order
    /// the author's install order, so a static render's `:root` block
    /// is deterministic.
    pending_install: Option<Vec<TokenEntry>>,
    /// Latest full palette declaration, pending backend delivery. Single
    /// slot, latest wins — the set is a complete description of what the
    /// app can switch between, so an older one is never interesting.
    pending_palettes: Option<Vec<runtime_shared::ThemePalette>>,
    /// Token-update batches pending backend delivery. Accumulate — every
    /// batch reaches the backend.
    pending_updates: Vec<Vec<TokenEntry>>,
    /// The authoritative per-world token VALUE table (`install` seeds,
    /// `update` overwrites). No per-token signals — the version signal
    /// + cohort fan-out carry re-application instead.
    values: HashMap<&'static str, TokenValue>,
    /// The theme's default text font — filled into a resolved rule's
    /// absent `font_family` at apply time.
    default_text_font: Option<FontFamily>,
    /// Set by `set_default_text_font`, drained by
    /// `flush_pending_host_state`. The font needs a PENDING slot like
    /// the other host state (app background, scrollbar) because the
    /// theme driver is only installed from the dynamic/preminted attach
    /// paths — a purely static live app never installs one, so a
    /// driver-only publish never reached the backend at all.
    pending_default_font: Option<Option<FontFamily>>,
    /// Host-surface background pending delivery.
    pending_app_background: Option<Tokenized<Color>>,
    /// Scrollbar theme pending delivery.
    pending_scrollbar: Option<(Tokenized<Color>, Tokenized<Color>)>,
    /// The static-style cohort: one reapply closure per registered node
    /// (or node batch). `Rc` so the fan-out can clone the list out of
    /// the borrow before running entries (entries re-enter this
    /// RefCell via `default_text_font()` / pending drains).
    cohort: Vec<Option<Rc<dyn Fn()>>>,
    cohort_free: Vec<u32>,
    /// One driver per world (cleared by the driver effect's cleanup on
    /// world teardown).
    driver_installed: bool,
    /// Set when a `StyleProp::Preminted` attach happened in this world:
    /// the driver then also (re)publishes the default text font at the
    /// document level on every version bump via
    /// `apply_default_text_font` (preminted classes reference
    /// `var(--iy-default-font)`).
    premint_used: bool,
    /// Per-world sheet registrations: sheet
    /// pointer → (liveness Weak, the pregenerated rules the backend was
    /// handed — kept so `unregister_stylesheet` can free them).
    registrations: HashMap<usize, (Weak<StyleSheet>, Rc<Vec<Rc<StyleRules>>>)>,
    /// Rule sets queued for `unregister_stylesheet` — populated by the
    /// dead-Weak sweep,
    /// drained on the next [`ensure_sheet_registered`].
    pending_unregister: Vec<Rc<Vec<Rc<StyleRules>>>>,
    /// Which token SET owns each token name in this world: the set's
    /// `TypeId` and its type name (for the error). Filled by
    /// [`ThemeCtx::claim_token_names`] on every typed install; see it for
    /// why a second owner is a hard error.
    owners: HashMap<&'static str, TokenOwner>,
    /// Typefaces already registered with this world's backend:
    /// `register_asset` + `register_typeface`
    /// fire once per `TypefaceId` no matter how many sheets reference
    /// it.
    registered_typefaces: HashSet<TypefaceId>,
}

impl Default for ThemeState {
    fn default() -> Self {
        ThemeState {
            pending_install: None,
            pending_palettes: None,
            pending_updates: Vec::new(),
            values: HashMap::new(),
            default_text_font: None,
            pending_default_font: None,
            pending_app_background: None,
            pending_scrollbar: None,
            cohort: Vec::new(),
            cohort_free: Vec::new(),
            driver_installed: false,
            premint_used: false,
            registrations: HashMap::new(),
            pending_unregister: Vec::new(),
            owners: HashMap::new(),
            registered_typefaces: HashSet::new(),
        }
    }
}

/// The per-world theme context: interior-mutable state + the world
/// VERSION signal. Cloneable (context values must be) — clones share
/// the same state.
#[derive(Clone)]
pub struct ThemeCtx {
    state: Rc<RefCell<ThemeState>>,
    /// Bumped once per install/update batch. World-root-owned. Style
    /// effects and the theme driver subscribe to it: per-token
    /// subscriptions go deaf behind the resolution cache; the version
    /// signal never does.
    version: Signal<u64>,
}

runtime_tls::thread_local! {
    /// The most recent ambient world's `ThemeCtx` — the HANDLER fallback.
    /// Platform event handlers run OUTSIDE `World::enter` (the flush
    /// driver commits afterwards), so the ambient free fns below cannot
    /// `inject` there; they fall back to this capture instead — capture,
    /// don't inject. Refreshed on every ambient [`theme_ctx`] call, so it
    /// tracks whichever world was ambient last; entered callers never
    /// consult it (per-world isolation is preserved wherever a world IS
    /// ambient), and a stale capture is inert, not dangerous — the ctx
    /// state is plain `Rc` memory and its version signal's writes no-op
    /// on a dead world. Found live: idea-theme's `set_theme` from the
    /// docs-shell dark-theme button panicked "outside World::enter"
    /// through the ambient `inject`.
    static LAST_CTX: RefCell<Option<ThemeCtx>> = const { RefCell::new(None) };
}

runtime_tls::thread_local! {
    static TOKEN_READ_HOOK_INSTALLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Make every `Tokenized::resolve()` of a token inside a world effect
/// subscribe that effect to the ambient world's theme [`version`
/// signal](version_signal), so it re-runs on a theme swap.
///
/// `resolve()` is documented as a reactive read, but it reads
/// `runtime_shared`'s token registry, whose signals belong to the legacy
/// arena and are invisible to a world effect. Component code resolves
/// tokens inside world effects all the time: every idea-ui icon tint is
/// `.color(move || fg.resolve())`. On web the CSS-variable cascade
/// re-tints class-styled nodes by itself, but a color stamped as a
/// literal only changes when its effect re-runs, so those icons kept the
/// first theme's color forever. The version bumps once per theme or
/// token batch, the same signal the style effects already subscribe to.
///
/// Installed once per thread, from the first [`theme_ctx`] and from
/// builtin registration, before any component effect can resolve a token.
pub(crate) fn ensure_token_read_hook() {
    if TOKEN_READ_HOOK_INSTALLED.with(|f| f.replace(true)) {
        return;
    }
    runtime_shared::install_token_read_hook(Rc::new(|| {
        // Only a running effect has anything to subscribe; a build-time
        // or handler read stays a plain read.
        if runtime_world::is_entered() && runtime_world::in_effect() {
            let _ = version_signal().get();
        }
    }));
}

/// The ambient world's theme context, created (and `provide`d) on first
/// use. Must run inside `World::enter` — same contract as every
/// creation-side kernel API. (Handler-side callers go through the free
/// fns below, which fall back to the last ambient world's ctx.)
pub fn theme_ctx() -> ThemeCtx {
    ensure_token_read_hook();
    if let Some(ctx) = inject::<ThemeCtx>() {
        LAST_CTX.with(|c| *c.borrow_mut() = Some(ctx.clone()));
        return ctx;
    }
    let ctx = ThemeCtx {
        state: Rc::new(RefCell::new(ThemeState::default())),
        // World-root-owned: the version signal must outlive whatever
        // mount scope first touched the theme (module docs).
        version: unscoped(|| signal(0u64)),
    };
    // The PROVISION is world-root too, not just the signal: `provide` binds
    // an entry to the ambient collector, and first-touch happens inside
    // whatever subtree's mount got here first. Scope-owned, the ctx would
    // stop being injectable the moment that subtree unmounted and the next
    // `theme_ctx()` would build a SECOND ctx around a fresh version signal
    // — silently orphaning every effect subscribed to the first.
    unscoped(|| provide(ctx.clone()));
    LAST_CTX.with(|c| *c.borrow_mut() = Some(ctx.clone()));
    ctx
}

/// The handler-safe ctx resolution every ambient free fn in this module
/// uses: the ambient world's ctx when entered, else the thread's last
/// ambient ctx. Only when NO world ever created a theme ctx does this
/// fall through to the ambient path's canonical outside-enter panic
/// (there is genuinely nothing to stage into).
fn theme_ctx_handler_safe() -> ThemeCtx {
    if !runtime_world::is_entered() {
        if let Some(ctx) = LAST_CTX.with(|c| c.borrow().clone()) {
            return ctx;
        }
    }
    theme_ctx()
}

/// The ambient world's theme VERSION signal. Reading it inside an
/// effect subscribes that effect to every subsequent theme/token change.
pub(crate) fn version_signal() -> Signal<u64> {
    theme_ctx().version
}

// ---------------------------------------------------------------------------
// The theme surface — METHODS on the capturable ctx, plus ambient
// free-fn conveniences.
//
// The free fns require the ambient world (`World::enter`), which holds
// during component builds, effects, and flushes — but NOT inside
// platform event handlers (a DOM `click` closure fires straight from
// the browser; the flush driver commits afterwards). A handler that
// swaps the theme must therefore CAPTURE the `ThemeCtx` at build time
// and call the method — the same handle-capture discipline world
// signals already impose. (Found live: the web-smoke "Swap theme"
// button panicked "outside World::enter" through the free fn.)
// ---------------------------------------------------------------------------

impl ThemeCtx {
    /// See [`install_tokens`]. Handler-safe (no ambient world needed).
    pub fn install_tokens(&self, tokens: &[TokenEntry]) {
        {
            let mut s = self.state.borrow_mut();
            for t in tokens {
                s.values.insert(t.name, t.value.clone());
            }
            let pending = s.pending_install.get_or_insert_with(Vec::new);
            for t in tokens {
                match pending.iter_mut().find(|p| p.name == t.name) {
                    Some(slot) => slot.value = t.value.clone(),
                    None => pending.push(t.clone()),
                }
            }
        }
        self.version.update(|v| v + 1);
    }

    /// See [`install_theme_palettes`]. Handler-safe (no ambient world
    /// needed).
    pub fn install_theme_palettes(&self, palettes: &[runtime_shared::ThemePalette]) {
        self.state.borrow_mut().pending_palettes = Some(palettes.to_vec());
        self.version.update(|v| v + 1);
    }

    /// See [`update_tokens`]. Handler-safe (no ambient world needed).
    pub fn update_tokens(&self, tokens: &[TokenEntry]) {
        {
            let mut s = self.state.borrow_mut();
            for t in tokens {
                s.values.insert(t.name, t.value.clone());
            }
            s.pending_updates.push(tokens.to_vec());
        }
        // Wipe runtime-shared's memoized resolution so subsequent resolves
        // re-run `ComputedLayer` closures against the new theme.
        // `reset_for_ssg_render` is the one PUBLIC entry that clears that
        // cache; its other clears are inert here (runtime-shared's
        // registrations / pending queues / typeface dedup are unused —
        // the per-world tables in this module own those roles).
        runtime_shared::reset_for_ssg_render();
        self.version.update(|v| v + 1);
    }

    /// See [`set_default_text_font`]. Handler-safe.
    pub fn set_default_text_font(&self, font: Option<FontFamily>) {
        let mut s = self.state.borrow_mut();
        s.default_text_font = font.clone();
        s.pending_default_font = Some(font);
        self.version.update(|v| v + 1);
    }

    /// See [`set_app_background`]. Handler-safe.
    pub fn set_app_background(&self, color: Tokenized<Color>) {
        self.state.borrow_mut().pending_app_background = Some(color);
        self.version.update(|v| v + 1);
    }

    /// See [`set_scrollbar_theme`]. Handler-safe.
    pub fn set_scrollbar_theme(&self, thumb: Tokenized<Color>, track: Tokenized<Color>) {
        self.state.borrow_mut().pending_scrollbar = Some((thumb, track));
        self.version.update(|v| v + 1);
    }

    /// Record that token set `owner` owns every name in `names`.
    ///
    /// A name may move between sets only along an EMBEDDING: a set that
    /// `#[tokens(flatten)]`s another (an app theme built on idea's) installs
    /// the embedded set's names by design, and the embedded set may still
    /// install them itself (idea-ui's own install). The outermost set
    /// becomes the owner, so a SECOND set embedding the same base is still
    /// a collision with the first. Re-claiming by the same set (a
    /// re-install, a swap) is a no-op.
    ///
    /// # Panics
    ///
    /// When a name is owned by a set that neither embeds nor is embedded
    /// by `owner`, in every build. Token names share one registry, so two
    /// unrelated sets installing one name would silently overwrite each
    /// other: whichever installed last would repaint the other's
    /// components (an app's `spacing.md` re-spacing all of idea-ui).
    /// Nothing is recorded for the failing call, so the first owner keeps
    /// the name.
    ///
    /// Untyped writes (`install_tokens` / `update_tokens` with raw
    /// entries — a theme editor's live edit, a tone's extension tokens)
    /// claim nothing and are not checked: they are the explicit override
    /// channel, not a second vocabulary.
    pub fn claim_token_names(&self, owner: TokenOwner, names: &[&'static str]) {
        let mut s = self.state.borrow_mut();
        for name in names {
            if let Some(current) = s.owners.get(name) {
                if !current.related(&owner) {
                    let other_name = current.name;
                    drop(s);
                    panic!(
                        "token `{name}` is already owned by token set `{other_name}`; \
                         `{owner_name}` cannot install it too — two token sets would overwrite \
                         each other's value. Rename one (`#[tokens(prefix = \"…\")]` or \
                         `#[tokens(rename = \"…\")]`), or embed one set in the other with \
                         `#[tokens(flatten)]`.",
                        owner_name = owner.name
                    );
                }
            }
        }
        for name in names {
            match s.owners.get(name) {
                // The current owner embeds the claimant: it stays the owner.
                Some(current) if current.embeds.contains(&owner.id) => {}
                _ => {
                    s.owners.insert(name, owner.clone());
                }
            }
        }
    }

    /// See [`token_value`]. Handler-safe.
    pub fn token_value(&self, name: &str) -> Option<TokenValue> {
        self.state.borrow().values.get(name).cloned()
    }

    /// See [`token_names`]. Handler-safe.
    pub fn token_names(&self) -> Vec<&'static str> {
        self.state.borrow().values.keys().copied().collect()
    }

    /// The world's theme VERSION signal (Copy handle) — for per-fire
    /// hot paths that captured the ctx at attach time (same rationale
    /// as [`Self::sheet_is_registered`]). Equivalent to the free
    /// `version_signal()` minus the per-call `inject`.
    pub(crate) fn version(&self) -> Signal<u64> {
        self.version
    }

    /// Ctx-based [`sheet_is_registered`] — for per-fire hot paths
    /// (style binding effects) that captured the ctx at attach time:
    /// skips the per-call `inject` world-context lookup the free fn
    /// pays (measured: 3 context lookups per node per fire on the
    /// dynamic style path — the js-framework-bench gate work).
    pub(crate) fn sheet_is_registered(&self, sheet: &Rc<StyleSheet>) -> bool {
        self.state
            .borrow()
            .registrations
            .contains_key(&(Rc::as_ptr(sheet) as usize))
    }

    /// Ctx-based [`default_text_font`] — same hot-path rationale as
    /// [`Self::sheet_is_registered`].
    pub(crate) fn default_text_font(&self) -> Option<FontFamily> {
        self.state.borrow().default_text_font.clone()
    }
}

/// Install the initial token set for the ambient world. Values are
/// recorded per-world and queued for the backend; the next sheet attach
/// or driver run delivers them (`StyleOps::install_tokens`). Several
/// installs before that delivery accumulate — the backend receives one
/// batch holding every installed token, a re-installed name carrying its
/// latest value. Re-install counts as a theme change (version bump).
/// Ambient convenience — from an event handler, capture [`theme_ctx`]
/// at build time and use [`ThemeCtx::install_tokens`].
pub fn install_tokens(tokens: &[TokenEntry]) {
    theme_ctx_handler_safe().install_tokens(tokens);
}

/// Push updated token values (a theme swap). Recorded per-world, queued
/// as an update batch, version bumped — on the owning world's next
/// flush the driver delivers the batch to the backend and (on
/// non-cascade backends) re-applies every cohort node; dynamic style
/// effects re-fire through their own version subscription. Ambient
/// convenience — from an event handler, capture [`theme_ctx`] at build
/// time and use [`ThemeCtx::update_tokens`].
pub fn update_tokens(tokens: &[TokenEntry]) {
    theme_ctx_handler_safe().update_tokens(tokens);
}

/// A token set claiming its names — see [`ThemeCtx::claim_token_names`].
#[derive(Clone, Debug)]
pub struct TokenOwner {
    /// The set's type.
    pub id: std::any::TypeId,
    /// Its type name, for the collision error.
    pub name: &'static str,
    /// Every set it embeds with `#[tokens(flatten)]`, transitively.
    pub embeds: Rc<[std::any::TypeId]>,
}

impl TokenOwner {
    /// Same set, or one embeds the other.
    fn related(&self, other: &TokenOwner) -> bool {
        self.id == other.id || self.embeds.contains(&other.id) || other.embeds.contains(&self.id)
    }
}

/// See [`ThemeCtx::claim_token_names`]. Handler-safe.
pub fn claim_token_names(owner: TokenOwner, names: &[&'static str]) {
    theme_ctx_handler_safe().claim_token_names(owner, names);
}

/// Declare every palette the app can switch between, so a STATIC render
/// can serialize them all. Complements [`install_tokens`], which still
/// carries the one active palette and drives every live backend.
///
/// A live app never needs this: it re-publishes tokens on each swap. A
/// server-rendered page does, because its HTML is written before the
/// reader's system preference (or stored choice) exists. Given the full
/// set, SSR emits `prefers-color-scheme` rules for the system default
/// plus `[data-theme="<name>"]` rules an app-supplied script can select
/// — so the first paint is right and never flashes the wrong theme.
///
/// Call it once, alongside the install of the active theme, and pass the
/// SAME token sets the app would install for each variant. Backends that
/// don't statically serialize (web, UIKit, …) ignore it.
pub fn install_theme_palettes(palettes: &[runtime_shared::ThemePalette]) {
    theme_ctx_handler_safe().install_theme_palettes(palettes);
}

/// Install the theme's default text [`FontFamily`] for the ambient
/// world (`None` clears). Filled into a resolved rule's absent
/// `font_family` at apply time — the cross-platform theme-font default.
/// A `FontFamily::Typeface` is registered with the backend (its faces,
/// then the family) when this reaches it, so a theme font needs no
/// stylesheet that names it. Bumps the version so
/// already-applied nodes re-fill.
pub fn set_default_text_font(font: Option<FontFamily>) {
    theme_ctx_handler_safe().set_default_text_font(font);
}

/// The ambient world's default text font, if any.
pub fn default_text_font() -> Option<FontFamily> {
    theme_ctx_handler_safe().state.borrow().default_text_font.clone()
}

/// Theme the host surface behind the rendered tree: single pending slot, delivered on the next
/// sheet attach / driver run, after tokens.
pub fn set_app_background(color: Tokenized<Color>) {
    theme_ctx_handler_safe().set_app_background(color);
}

/// Theme the platform scrollbar: single pending slot, same delivery as [`set_app_background`].
pub fn set_scrollbar_theme(thumb: Tokenized<Color>, track: Tokenized<Color>) {
    theme_ctx_handler_safe().set_scrollbar_theme(thumb, track);
}

/// The ambient world's current value for a token name, if installed
/// (the per-world table — see the module docs on `Tokenized::resolve`).
pub fn token_value(name: &str) -> Option<TokenValue> {
    theme_ctx_handler_safe().token_value(name)
}

/// Every token name the ambient world currently has a value for.
///
/// The enumeration half of [`token_value`], for tooling that walks the
/// LIVE table rather than a theme struct — a theme editor seeding one
/// control per token. It reaches what a static vocabulary list cannot:
/// EXTENSION tokens (a `tone!`'s `tokens = [...]` block) land in this
/// table through their theme's `tokens()` but have no accessor in any
/// vocabulary, so nothing generated from the accessor set can name
/// them.
///
/// Does not subscribe — the name SET is not a signal, and neither is
/// [`token_value`]. Re-read after an install if you need to see tokens
/// that appeared since.
///
/// Order is unspecified (hash order); sort before display.
pub fn token_names() -> Vec<&'static str> {
    theme_ctx_handler_safe().token_names()
}

/// Drain the pending host-level state into `backend` — tokens first
/// (install, then update batches), host-surface settings (default font,
/// app background, scrollbar, app key handler) after. Shared
/// by every sheet attach (so the first styled mount delivers the
/// pre-mount `install_tokens` BEFORE the first `register_stylesheet`)
/// and by the driver (so swaps reach
/// backends even when no new sheet registers).
pub(crate) fn flush_pending_host_state<H: StyleOps + AssetOps + crate::caps::AppEnvOps>(
    backend: &Rc<RefCell<H>>,
) {
    let ctx = theme_ctx();
    // Take everything out of the borrow first — backend calls may
    // re-enter theme state (e.g. a recorder that styles something).
    let (install, palettes, updates, app_bg, scrollbar, default_font) = {
        let mut s = ctx.state.borrow_mut();
        (
            s.pending_install.take(),
            s.pending_palettes.take(),
            std::mem::take(&mut s.pending_updates),
            s.pending_app_background.take(),
            s.pending_scrollbar.take(),
            s.pending_default_font.take(),
        )
    };
    if let Some(tokens) = install {
        backend.borrow_mut().install_tokens(&tokens);
    }
    // After `install_tokens`: the palettes are serialized RELATIVE to the
    // active token set (only the deltas are emitted), so the backend must
    // already hold it.
    if let Some(palettes) = palettes {
        backend.borrow_mut().install_theme_palettes(&palettes);
    }
    for batch in &updates {
        backend.borrow_mut().update_tokens(batch);
    }
    if let Some(font) = default_font {
        // A theme font that is a bundled typeface reaches nodes through the
        // default-font fill and the document-level font, never through a
        // sheet's pregenerated rules, so the sheet path below never sees it.
        // Register it here, before the backend first names the family.
        // Pinned by `regression_theme_default_typeface_registers_its_faces`.
        if let Some(FontFamily::Typeface(tf)) = &font {
            register_typeface_once(backend, tf);
        }
        backend.borrow_mut().apply_default_text_font(font.as_ref());
    }
    if let Some(color) = app_bg {
        backend.borrow_mut().set_app_background(&color);
    }
    if let Some((thumb, track)) = scrollbar {
        backend.borrow_mut().set_scrollbar_theme(&thumb, &track);
    }
}

/// Register a static-styled node's reapply closure with the ambient
/// world's cohort. Slab + freelist: O(1) effects for N static nodes.
pub(crate) fn cohort_register(reapply: Rc<dyn Fn()>) -> CohortId {
    let ctx = theme_ctx();
    let mut s = ctx.state.borrow_mut();
    if let Some(idx) = s.cohort_free.pop() {
        s.cohort[idx as usize] = Some(reapply);
        CohortId(idx)
    } else {
        let idx = s.cohort.len() as u32;
        s.cohort.push(Some(reapply));
        CohortId(idx)
    }
}

impl ThemeCtx {
    /// Remove a cohort entry. A METHOD (not an ambient-world free fn) on
    /// purpose: teardown runs from `Owned`/`Realized` drops, which
    /// happen OUTSIDE `World::enter` — the attach path captures the ctx
    /// at mount time so unregistration never consults the ambient world
    /// (whose absence would panic in a plain drop; regression:
    /// `sheet_static_cohort_reapplies_on_theme_swap`'s unmount step).
    pub(crate) fn cohort_unregister(&self, id: CohortId) {
        let mut s = self.state.borrow_mut();
        if let Some(slot) = s.cohort.get_mut(id.0 as usize) {
            if slot.take().is_some() {
                s.cohort_free.push(id.0);
            }
        }
    }
}

/// Mark that a preminted style was attached in this world — the driver
/// then also publishes the default text font at the document level.
pub(crate) fn mark_premint_used() {
    theme_ctx().state.borrow_mut().premint_used = true;
}

/// Pointer-keyed fast path: `true` iff this exact
/// `StyleSheet` instance is live-registered in the ambient world.
/// Steady-state style-effect re-fires use it to skip
/// [`ensure_sheet_registered`]'s sweep/flush prologue.
pub(crate) fn sheet_is_registered(sheet: &Rc<StyleSheet>) -> bool {
    let ctx = theme_ctx();
    let s = ctx.state.borrow();
    s.registrations.contains_key(&(Rc::as_ptr(sheet) as usize))
}

/// Ensure the backend has pre-generated state for `sheet`, on public
/// runtime-shared APIs:
///
/// 1. Drain the pending host state (tokens FIRST — web rules reference
///    `var(--…)`; the variable must exist before the rule parses).
/// 2. Sweep registrations whose `Weak<StyleSheet>` died into the
///    unregister queue; drain the queue (`unregister_stylesheet`).
/// 3. Already registered? Done.
/// 4. Pregenerate the sheet's resolvable rule set
///    (`runtime_shared::pregenerate`), register any typefaces the rules
///    reference (`register_asset` per face + `register_typeface`,
///    deduped per world), then `register_stylesheet`.
///
pub(crate) fn ensure_sheet_registered<H: StyleOps + AssetOps + AppEnvOps>(
    backend: &Rc<RefCell<H>>,
    sheet: &Rc<StyleSheet>,
) {
    flush_pending_host_state(backend);
    let ctx = theme_ctx();
    let key = Rc::as_ptr(sheet) as usize;

    // Sweep + collect the drain OUTSIDE the borrow (backend calls may
    // re-enter theme state).
    let (pending, already) = {
        let mut s = ctx.state.borrow_mut();
        let dead: Vec<usize> = s
            .registrations
            .iter()
            .filter(|(_, (weak, _))| weak.upgrade().is_none())
            .map(|(k, _)| *k)
            .collect();
        for k in dead {
            if let Some((_, rules)) = s.registrations.remove(&k) {
                s.pending_unregister.push(rules);
            }
        }
        (
            std::mem::take(&mut s.pending_unregister),
            s.registrations.contains_key(&key),
        )
    };
    for rules in &pending {
        backend.borrow_mut().unregister_stylesheet(&rules[..]);
    }
    if already {
        return;
    }

    // Pregenerate outside any borrow (sheet closures are arbitrary
    // author code). The SEEDING variant also populates the sheet's
    // pointer-keyed resolve fast path — without it every
    // `resolve_style` on this sheet takes the slow ResolutionKey path
    // and returns pointer-distinct rules, defeating backends'
    // pointer-keyed class caches (the create_10k bench-gate residual).
    let rules: Rc<Vec<Rc<StyleRules>>> = Rc::new(runtime_shared::pregenerate_and_seed(sheet));

    // Typeface registration BEFORE the sheet ships: every `apply_style`
    // referencing a typeface finds the family registered.
    for r in rules.iter() {
        if let Some(FontFamily::Typeface(tf)) = &r.font_family {
            register_typeface_once(backend, tf);
        }
    }

    backend.borrow_mut().register_stylesheet(&rules[..]);
    ctx.state
        .borrow_mut()
        .registrations
        .insert(key, (Rc::downgrade(sheet), rules));
}

/// Register `tf` with the backend once per world: `register_asset` for
/// each face, then `register_typeface`. Every path that hands a typeface
/// to the backend (a sheet's rules, the theme's default font) goes
/// through here so the per-world dedup set stays the one source of truth.
fn register_typeface_once<H: AssetOps>(
    backend: &Rc<RefCell<H>>,
    tf: &runtime_shared::assets::Typeface,
) {
    let fresh = theme_ctx()
        .state
        .borrow_mut()
        .registered_typefaces
        .insert(tf.id);
    if !fresh {
        return;
    }
    let mut b = backend.borrow_mut();
    for face in tf.faces {
        b.register_asset(face.asset, runtime_shared::assets::AssetTag::Font, &face.source);
    }
    b.register_typeface(tf.id, tf.family_name, tf.faces, tf.fallback);
}

/// Install (idempotently, per world) the theme driver: ONE world-root
/// effect that subscribes to the version signal (and the text-scale
/// signals, `crate::text_scaling`) and, on each theme or text-size
/// change, drains pending token/host state into the backend and — on
/// backends whose token updates don't cascade — fans out every cohort
/// entry's reapply closure. The preminted-host drain shares this
/// driver: premint apps register no sheets, so it can't ride sheet
/// registration.
pub(crate) fn ensure_theme_driver<H: StyleOps + AssetOps + crate::caps::AppEnvOps>(
    backend: &Rc<RefCell<H>>,
) {
    let ctx = theme_ctx();
    {
        let mut s = ctx.state.borrow_mut();
        if s.driver_installed {
            return;
        }
        s.driver_installed = true;
    }

    let backend = backend.clone();
    let version = ctx.version;
    let text_scale = crate::text_scaling::ctx();
    let state = Rc::downgrade(&ctx.state);
    // World-root-owned: the driver must outlive the mounting subtree
    // (module docs). Its cleanup clears the installed flag so a
    // hypothetical re-init after teardown reinstalls; with per-world
    // state this only matters if the ctx outlives the effect, which the
    // Weak makes safe either way.
    let _driver = unscoped(|| {
        effect(move || {
            // Subscribe: every install/update/font/host-surface change
            // bumps the version.
            let _ = version.get();
            // And the OS text size and the app's scaling: a change re-applies
            // the cohort, whose applies scale text (`crate::text_scaling`).
            text_scale.track();
            flush_pending_host_state(&backend);
            // A backend that scales text itself (web) takes the factor at
            // the document level; every other one gets its styles re-applied
            // at the scaled sizes by the cohort fan-out below.
            if backend.borrow().scales_text_itself() {
                let factor = text_scale.self_scaled_factor();
                backend.borrow_mut().apply_text_scale(factor);
            }
            let Some(state) = state.upgrade() else {
                return;
            };
            // EVERY world publishes the theme's default font at the
            // document level on every theme change — not just preminted
            // ones.
            //
            // Don't gate this on `premint_used` on the reasoning that only
            // preminted rule bodies read the `--iy-default-font`
            // variable. That covers the VARIABLE but not the font
            // itself: only a STATIC style
            // application gets the theme font folded into its own rules
            // (`style_attach::fill_default_text_font`). A reactive one
            // deliberately does not, and body / plain containers are
            // never styled by the framework at all — so gated, a live
            // build publishes no document font and all of them fall back
            // to the browser's serif (measured: `<body>` and every
            // top-level container rendering in Times on a live docs
            // build, while the preminted build rendered the theme sans).
            //
            // The backend half declares BOTH the variable and a real
            // inheritable `font-family` (see `StyleOps::apply_default_text_font`),
            // so publishing it unconditionally is what actually delivers
            // the theme font to those nodes. Pinned by
            // `regression_live_world_publishes_the_default_text_font`.
            let font = state.borrow().default_text_font.clone();
            backend.borrow_mut().apply_default_text_font(font.as_ref());
            // Cascade fast path: web's
            // `var()` cascade re-tints without per-node fan-out.
            if backend.borrow().token_updates_propagate_via_cascade() {
                return;
            }
            // Fan out. Clone the entries out of the borrow first — the
            // reapply closures re-enter theme state (default-font fill,
            // pending drains inside ensure_registered_with).
            let entries: Vec<Rc<dyn Fn()>> = state
                .borrow()
                .cohort
                .iter()
                .filter_map(|e| e.clone())
                .collect();
            for entry in entries {
                entry();
            }
        })
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use runtime_world::World;

    #[test]
    fn theme_state_is_per_world() {
        let a = World::new();
        let b = World::new();
        a.enter(|| {
            install_tokens(&[TokenEntry {
                name: "color-surface",
                value: TokenValue::Color(Color("#111".into())),
            }]);
        });
        b.enter(|| {
            install_tokens(&[TokenEntry {
                name: "color-surface",
                value: TokenValue::Color(Color("#fff".into())),
            }]);
        });
        a.flush();
        b.flush();
        let va = a.enter(|| token_value("color-surface"));
        let vb = b.enter(|| token_value("color-surface"));
        assert_eq!(va, Some(TokenValue::Color(Color("#111".into()))));
        assert_eq!(vb, Some(TokenValue::Color(Color("#fff".into()))));
    }

    /// The merge rule: installs pending in one
    /// window accumulate by name — a re-installed token takes the LATER
    /// value but keeps its first position; new names append.
    #[test]
    fn regression_pending_installs_merge_by_name_later_value_wins() {
        let world = World::new();
        world.enter(|| {
            let n = |name, v| TokenEntry { name, value: TokenValue::Number(v) };
            install_tokens(&[n("a", 1.0), n("b", 2.0)]);
            install_tokens(&[n("c", 3.0), n("a", 10.0)]);
            let pending = theme_ctx().state.borrow().pending_install.clone().expect("pending");
            let got: Vec<_> = pending.iter().map(|t| (t.name, t.value.clone())).collect();
            assert_eq!(
                got,
                vec![
                    ("a", TokenValue::Number(10.0)),
                    ("b", TokenValue::Number(2.0)),
                    ("c", TokenValue::Number(3.0)),
                ]
            );
        });
    }

    #[test]
    fn version_bumps_once_per_batch() {
        let world = World::new();
        world.enter(|| {
            let ctx = theme_ctx();
            let v0 = ctx.version.get();
            update_tokens(&[
                TokenEntry { name: "a", value: TokenValue::Number(1.0) },
                TokenEntry { name: "b", value: TokenValue::Number(2.0) },
            ]);
            world.flush();
            assert_eq!(ctx.version.get(), v0 + 1, "one bump per update batch");
        });
    }

    /// The idea-ui-docs dark-theme-button crash: `set_theme` →
    /// `update_tokens` runs from a platform event handler, OUTSIDE
    /// `World::enter`, where an ambient `inject` panics "outside
    /// World::enter". The swap must instead stage into the last ambient
    /// world's ctx (capture, don't inject), notify the version
    /// subscribers on that world's next flush, and keep per-world
    /// isolation for entered callers.
    #[test]
    fn regression_theme_swap_outside_enter_stages_and_commits_on_flush() {
        let world = World::new();
        let (ctx, fires) = world.enter(|| {
            install_tokens(&[TokenEntry {
                name: "color-surface",
                value: TokenValue::Color(Color("#fff".into())),
            }]);
            let ctx = theme_ctx();
            let version = ctx.version;
            let fires = Rc::new(std::cell::Cell::new(0usize));
            let fires_c = fires.clone();
            // Stand-in for the theme driver: subscribes to the version.
            let _d = unscoped(|| {
                effect(move || {
                    let _ = version.get();
                    fires_c.set(fires_c.get() + 1);
                })
            });
            (ctx, fires)
        });
        world.flush();
        let baseline = fires.get();

        // The handler: no ambient world. Must not panic, must stage.
        update_tokens(&[TokenEntry {
            name: "color-surface",
            value: TokenValue::Color(Color("#0a0e17".into())),
        }]);
        assert_eq!(
            world.enter(|| token_value("color-surface")),
            Some(TokenValue::Color(Color("#0a0e17".into()))),
            "the value table updates immediately (Rc state, not staged)"
        );

        // Commit on flush: the version subscribers (driver) re-fire once.
        world.flush();
        assert_eq!(fires.get(), baseline + 1, "swap committed on the owning world's flush");

        // Handler-safe pending delivery: the update batch is queued for
        // the backend drain.
        assert_eq!(ctx.state.borrow().pending_updates.len(), 1);

        // Entered callers still resolve per-world: a second world's
        // install lands in ITS ctx, not the captured one.
        let other = World::new();
        other.enter(|| {
            install_tokens(&[TokenEntry {
                name: "color-surface",
                value: TokenValue::Color(Color("#123".into())),
            }]);
        });
        assert_eq!(
            world.enter(|| token_value("color-surface")),
            Some(TokenValue::Color(Color("#0a0e17".into()))),
            "per-world isolation preserved for entered callers"
        );
    }

    /// `token_names` enumerates the live per-world table, including
    /// tokens no vocabulary can describe.
    ///
    /// That last part is the reason the fn exists: a theme editor
    /// generated from the idea vocabulary's accessor set can only offer
    /// controls for tokens that HAVE an accessor, so an extension's own
    /// tokens (a `tone!`'s `tokens = [...]` block, which reaches the
    /// world through the theme's `tokens()` and nothing else) would be
    /// invisible to it. Asserted with a name that deliberately belongs
    /// to no namespace.
    #[test]
    fn token_names_enumerates_the_world_including_extension_tokens() {
        let world = World::new();
        world.enter(|| {
            install_tokens(&[
                TokenEntry {
                    name: "color-surface",
                    value: TokenValue::Color(Color("#fff".into())),
                },
                TokenEntry {
                    name: "tone-hype-fill-bg",
                    value: TokenValue::Color(Color("#f0f".into())),
                },
            ]);

            let mut names = token_names();
            names.sort_unstable();
            assert_eq!(names, vec!["color-surface", "tone-hype-fill-bg"]);

            // Every enumerated name reads back through the sibling fn —
            // the pair is what an editor walks to seed its controls.
            for name in names {
                assert!(token_value(name).is_some(), "`{name}` enumerated but unreadable");
            }
        });

        // Per-world, like the rest of this surface: a second world does
        // not see the first world's tokens.
        let other = World::new();
        assert!(other.enter(token_names).is_empty(), "token tables are per-world");
    }

    /// An update REPLACES a value without adding a name — the set an
    /// editor rendered controls from stays stable across edits.
    #[test]
    fn token_names_is_stable_across_updates() {
        let world = World::new();
        world.enter(|| {
            install_tokens(&[TokenEntry {
                name: "color-surface",
                value: TokenValue::Color(Color("#fff".into())),
            }]);
            update_tokens(&[TokenEntry {
                name: "color-surface",
                value: TokenValue::Color(Color("#000".into())),
            }]);
            assert_eq!(token_names(), vec!["color-surface"]);
            assert_eq!(
                token_value("color-surface"),
                Some(TokenValue::Color(Color("#000".into()))),
            );
            assert_eq!(token_value("color-nope"), None, "unknown names read as absent");
        });
    }

    #[test]
    fn cohort_slab_recycles_slots() {
        let world = World::new();
        world.enter(|| {
            let a = cohort_register(Rc::new(|| {}));
            let b = cohort_register(Rc::new(|| {}));
            assert_ne!(a, b);
            let ctx = theme_ctx();
            ctx.cohort_unregister(a);
            let c = cohort_register(Rc::new(|| {}));
            assert_eq!(a, c, "freed slot is reused");
            ctx.cohort_unregister(b);
            ctx.cohort_unregister(c);
        });
    }
}

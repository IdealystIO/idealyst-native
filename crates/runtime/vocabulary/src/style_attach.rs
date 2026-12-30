//! Shared style-attachment service for the built-in handlers.
//!
//! # The seven [`StyleProp`] paths
//!
//! - **`Static`** — fully resolved [`StyleRules`], applied once at mount
//!   (`StyleOps::apply_style`), `on_node_unstyled` at teardown. The
//!   raw-rules path (no sheet, no theme participation).
//! - **`Dynamic`** — a resolved-rules closure re-applied by a binding
//!   effect; per-node `StateBits` signal + `attach_states` re-fire
//!   contract. The raw-rules reactive path.
//! - **`Sheet`** — a static [`StyleApplication`] (the `stylesheet!`
//!   fast path): registered + resolved through the runtime-shared sheet
//!   engine, applied once, and enrolled in the per-world **theme
//!   cohort** so a token swap re-applies it without a per-node effect
//!   (`attach_style_static`).
//! - **`SheetDynamic`** — a `StyleApplication` closure with a per-node
//!   binding effect: theme-version subscription, sheet pinning,
//!   interaction-state merge, breakpoint/container folds
//!   (`attach_style_reactive`).
//! - **`SignalClass`** — `signal_class!`-style discrete class selection.
//!   JS fast path on `supports_js_class_bindings` backends (per-value
//!   minted classes + one per-signal notifier effect — see
//!   [`signal_class`]); per-node-effect fallback elsewhere and for
//!   post-construction-wrapped specs.
//! - **`Preminted`** — a build-time-minted class stamped via
//!   `attach_html_class`; no `StyleRules` work, state overlays ship as
//!   pseudo-class CSS in the same asset.
//! - **`PremintedDynamic`** — the reactive peer of `Preminted`: a
//!   closure returning the class LIST, re-stamped by a per-node effect
//!   when its axis signals change. Still no engine — every arm's CSS is
//!   already in the shipped asset, so a discrete axis flip is a class
//!   swap.
//!
//! # Invariants
//!
//! - **Static-divert** (`attach_style_static`): on an event-driven
//!   backend, a STATIC sheet application whose sheet declares `state …`
//!   overlays is diverted to the dynamic path — the cohort has no state
//!   signal, and a no-op setter would silently lose hover/press/focus on
//!   native while web kept them in CSS.
//! - **Sheet pinning** (`attach_style_reactive`'s `_pinned_sheet`): the
//!   dynamic effect holds the latest `Rc<StyleSheet>` so the
//!   registration table's `Weak` stays upgradeable for the node's
//!   lifetime; without it a per-call inline sheet would be
//!   dead-swept while the node still wears its class.
//! - **Teardown ordering**: cohort unregister FIRST, `on_node_unstyled`
//!   second.
//! - **Registration fast path** (`is_registered`): steady-state
//!   re-fires skip `ensure_registered_with`'s sweep/flush prologue.
//! - **Native text defaults**: a `text` node on a backend without
//!   `keeps_own_text_defaults` gets the theme colour and font at the apply
//!   seam (`text_scaling::fill_text_defaults`), static and reactive alike.
//!   The font fill below covers what that leaves.
//! - **Default-font fill** (`fill_default_text_font`): a STATIC sheet
//!   application whose resolved rules set no `font_family` inherits the
//!   per-world theme font at apply time (`apply_sheet`). The DYNAMIC path
//!   deliberately does NOT fill (reactive nodes ride the
//!   `apply_default_text_font` document channel): filling there would
//!   mint different class hashes than SSR does, breaking SSR/live
//!   class-name parity.
//! - **State-overlay CSS order**: resolved from the sheet's CACHED axis
//!   slice in DECLARATION order (not axis-name order; the cached slice
//!   also avoids allocating the full key list per node per fire).
//!
//! # Known gaps
//!
//! - **Native container-query feedback**: there is no container-width
//!   signal yet. `mark_container` is emitted and web resolves
//!   `@container` in CSS; on event-driven backends container overlays
//!   resolve at width 0 (inert) — same as a node with no container
//!   ancestor.

use std::borrow::Cow;
use std::cell::RefCell;
use std::rc::Rc;

use runtime_shared::{
    resolve_style, Breakpoint, StateBits, StyleApplication, StyleRules, StyleSheet,
};
use runtime_world::{effect, Signal};

use crate::caps::{AppEnvOps, AssetOps, DocumentOps, StyleOps};
use crate::text_scaling;
use crate::viewport_units;
use crate::theme;

/// The capability bundle the style service needs. `StyleOps` for the
/// apply/token surface, `DocumentOps` for preminted class stamping,
/// `AssetOps` for typeface registration riding sheet registration,
/// `AppEnvOps` for the queued host-surface settings the token flush
/// delivers (`set_app_background`, …), wired through
/// `ensure_registered_with`'s closures.
pub trait StyleServices: StyleOps + DocumentOps + AssetOps + AppEnvOps {}
impl<T: StyleOps + DocumentOps + AssetOps + AppEnvOps> StyleServices for T {}

/// A primitive's style prop. See the module docs for the per-path
/// backend-call contract.
pub enum StyleProp {
    /// Resolved rules applied once at mount.
    Static(Rc<StyleRules>),
    /// A resolved-rules closure; a binding effect re-applies on every
    /// dependency change.
    Dynamic(Box<dyn Fn() -> Rc<StyleRules>>),
    /// A static sheet application (`stylesheet!`'s all-constant
    /// builder): sheet-engine resolution + theme-cohort enrollment.
    ///
    /// Boxed on purpose: `StyleApplication` inlines its `overrides:
    /// StyleRules` (~2.3 KB), and an unboxed variant makes EVERY prim
    /// payload ~2.5 KB — each builder-chain move then memcpys the whole
    /// struct (measured: ~0.33 µs/row of pure payload copying at 10k
    /// rows, +23% on the create-rows bench).
    /// One box per styled node keeps the moving parts pointer-sized.
    Sheet(Box<StyleApplication>),
    /// A sheet-application closure (`stylesheet!` builder with a
    /// reactive input): per-node binding effect through the sheet
    /// engine.
    SheetDynamic(Box<dyn Fn() -> StyleApplication>),
    /// Discrete signal→class selection (see [`signal_class`]). Boxed
    /// for the same size reason as `Sheet` (the spec carries Vecs +
    /// four Rcs — the largest remaining variant otherwise).
    SignalClass(Box<SignalClassProp>),
    /// A build-time-minted class (+ optional runtime slot overrides).
    Preminted {
        class: Cow<'static, str>,
        overrides: Option<Rc<StyleRules>>,
        /// Per-instance rules applied as an INLINE style alongside the
        /// class list — see `StyleApplication::with_inline`. Unlike
        /// `overrides` this does NOT drag the engine back in: it is
        /// applied directly to the node, and it wins over the classes in
        /// the cascade the same way the merge order says it does.
        inline: Option<Rc<StyleRules>>,
    },
    /// A build-time-minted class list that CHANGES — the reactive
    /// counterpart of [`StyleProp::Preminted`].
    ///
    /// The closure returns the whole space-separated class list and
    /// subscribes to whatever it reads, so a per-node effect re-stamps on
    /// change. Emitted by the `stylesheet!` builder when a variant axis
    /// got a reactive source (`Signal<E>` / `derived`) but nothing else
    /// forces the live engine.
    ///
    /// This is the shape that makes a selection UI premintable. Every arm
    /// of a discrete axis already has CSS in the shipped asset — the dump
    /// emits `-active-on` AND `-active-off` — so switching between them is
    /// a class swap, not a rule mint. Before this existed those styles
    /// fell through to `SheetDynamic` and dragged the whole style engine
    /// in: 46 of 68 fall-throughs on the component catalog were one
    /// nav-item sheet whose only reactivity was `active`.
    ///
    /// Unlike [`StyleProp::SignalClass`] this needs no single driving
    /// signal id, so it covers `derived(...)` closures reading several
    /// signals — which is what author code actually writes.
    ///
    /// `overrides` mirrors [`StyleProp::Preminted`]'s slot and exists for
    /// the same reason: a navigator screen-style fold layers runtime
    /// rules onto whatever the screen's style is, and no class list can
    /// carry those. The `stylesheet!` builder never emits it — its
    /// premint branch bails to the live path the moment any override is
    /// set — so in generated code this is always `None`.
    PremintedDynamic {
        class_of: Box<dyn Fn() -> String>,
        overrides: Option<Rc<StyleRules>>,
    },
}

/// Spec for a [`StyleProp::SignalClass`] binding, built over a
/// `runtime_world` signal by [`signal_class`].
pub struct SignalClassProp {
    /// The discrete values the signal takes (the JS fast path ships
    /// them to the backend's binding registry; the fallback path
    /// doesn't consult them).
    pub values: Vec<u32>,
    /// Pre-built application per value (parallel to `values`) — kept
    /// alive for the binding's lifetime so their sheets aren't
    /// dead-Weak-swept, and
    /// minted into per-value classes on the JS fast path.
    pub apps: Vec<StyleApplication>,
    /// Tracked read producing the application for the CURRENT value;
    /// runs inside the binding effect (fallback path).
    pub compute: Rc<dyn Fn() -> StyleApplication>,
    /// The Rc `compute` was CONSTRUCTED as. The JS fast path requires
    /// `Rc::ptr_eq(compute, pristine_compute)`: a wrapper layered onto
    /// `compute` afterwards (the navigator's `fold_style_overrides`
    /// wraps it with screen style overrides) invalidates the
    /// pre-built `apps` table, and minting stale apps would silently
    /// drop the overrides — such specs take the (correct, per-node
    /// effect) fallback instead.
    pub pristine_compute: Rc<dyn Fn() -> StyleApplication>,
    /// The driving signal's [`runtime_world::Signal::raw_id`] — keys
    /// the backend's JS binding registry and the per-world notifier
    /// dedup table.
    pub signal_id: u64,
    /// Untracked-safe read of the signal's current `u32` value (the
    /// backend's `value_reader`; also the notifier effect's tracked
    /// read).
    pub read_value: Rc<dyn Fn() -> u32>,
}

/// Build a [`StyleProp::SignalClass`] from a world `Signal`, its
/// discrete values, and a value→application mapping (the mapping runs
/// once per value at construction).
///
/// On a backend with `supports_js_class_bindings` (web), the attach
/// takes the **JS fast path**: per-value classes are minted at mount,
/// ONE per-signal notifier effect ships commits across the FFI, and the
/// JS dispatcher swaps classes on every subscribed node — zero per-node
/// Rust work per fire (a world-effect notifier, because world signals
/// have no `Signal::set` JS write hook). Other
/// backends, specs whose `compute` was wrapped after construction (see
/// [`SignalClassProp::pristine_compute`]), and sheets that declare a
/// `breakpoint`, `container` or `state` block (one flat class per value
/// can't carry those layers) use the per-node binding-effect fallback.
pub fn signal_class<F, V>(signal: Signal<V>, values: &[u32], mapping: F) -> StyleProp
where
    F: Fn(u32) -> StyleApplication + 'static,
    V: Copy + PartialEq + 'static,
    u32: From<V>,
{
    let mapping = Rc::new(mapping);
    let apps: Vec<StyleApplication> = values.iter().map(|&v| mapping(v)).collect();
    let compute: Rc<dyn Fn() -> StyleApplication> = {
        let mapping = mapping.clone();
        Rc::new(move || mapping(u32::from(signal.get())))
    };
    StyleProp::SignalClass(Box::new(SignalClassProp {
        values: values.to_vec(),
        apps,
        compute: compute.clone(),
        pristine_compute: compute,
        signal_id: signal.raw_id(),
        read_value: Rc::new(move || u32::from(signal.get())),
    }))
}

/// Conversions into [`StyleProp`] — what builders' `.style(...)` and the
/// glue's `.with_style(...)` accept: resolved rules (static), a sheet
/// application / bare sheet (sheet engine), a `StyleProp` verbatim
/// (`stylesheet!` builders convert through their generated
/// `IntoStyleProp` impl), or a closure returning any of the value forms
/// (dynamic).
pub trait IntoStyleProp {
    fn into_style_prop(self) -> StyleProp;
}

impl IntoStyleProp for StyleProp {
    fn into_style_prop(self) -> StyleProp {
        self
    }
}

/// An optional style: `None` is the empty rule set, so a prop typed
/// `Option<StyleRules>` (or any other style form) passes straight through.
impl<T: IntoStyleProp> IntoStyleProp for Option<T> {
    fn into_style_prop(self) -> StyleProp {
        match self {
            Some(style) => style.into_style_prop(),
            None => StyleRules::default().into_style_prop(),
        }
    }
}

impl IntoStyleProp for StyleRules {
    fn into_style_prop(self) -> StyleProp {
        StyleProp::Static(Rc::new(self))
    }
}

impl IntoStyleProp for Rc<StyleRules> {
    fn into_style_prop(self) -> StyleProp {
        StyleProp::Static(self)
    }
}

impl IntoStyleProp for StyleApplication {
    fn into_style_prop(self) -> StyleProp {
        // Preminted fast path for a RUNTIME-ASSEMBLED sheet (idea-theme's
        // component sheets — see `StyleSheet::premint_as`). The macro
        // plays the same trick on its generated builder, but these sheets
        // have no expansion site, so without this every idea-ui component
        // built on one fell through to `Sheet` and kept the live engine
        // linked.
        //
        // Both disqualifiers are runtime-valued layers the dump could not
        // have seen: `overrides` are per-call-site rules, and `computed`
        // is an arbitrary closure. Either one means this application's
        // resolved rules are not the ones any build-time class names.
        #[cfg(idealyst_premint)]
        {
            // Guard-aware (`preminted_attach_class_list`): a class with no
            // CSS in the shipped asset falls through to the live engine
            // rather than stamping a class nothing matches.
            if let Some(class) = self.preminted_attach_class_list() {
                return StyleProp::Preminted {
                    class: Cow::Owned(class),
                    overrides: None,
                    inline: self.inline().cloned(),
                };
            }
        }
        StyleProp::Sheet(Box::new(self))
    }
}

/// A bare sheet applies with no variant selection.
///
/// Routed through the `StyleApplication` impl rather than constructing
/// `Sheet` directly so a premintable sheet premints here too — the raw
/// sheet is one of the fall-through shapes the `--premint-only` panic
/// names, and it does not have to be.
impl IntoStyleProp for Rc<StyleSheet> {
    fn into_style_prop(self) -> StyleProp {
        StyleApplication::new(self).into_style_prop()
    }
}

/// The boxed form verbatim — lets a caller that already has the box
/// (the repeat handler's style-attachment carry, a navigator override
/// fold) avoid an unbox/rebox round-trip.
impl IntoStyleProp for Box<StyleApplication> {
    fn into_style_prop(self) -> StyleProp {
        // Premint check first (same conditions as the unboxed impl); the
        // box is kept, not round-tripped, on the live-engine fall-through.
        #[cfg(idealyst_premint)]
        {
            // Guard-aware — see the unboxed impl.
            if let Some(class) = self.preminted_attach_class_list() {
                return StyleProp::Preminted {
                    class: Cow::Owned(class),
                    overrides: None,
                    inline: self.inline().cloned(),
                };
            }
        }
        StyleProp::Sheet(self)
    }
}

/// What a dynamic style closure may return — sealed to the concrete
/// style value shapes so the blanket closure impl stays unambiguous.
/// Each output picks the closure's [`StyleProp`] arm.
pub trait DynStyleResult: sealed::Sealed {
    fn lift(f: Box<dyn Fn() -> Self>) -> StyleProp
    where
        Self: Sized;
}

mod sealed {
    pub trait Sealed {}
    impl Sealed for runtime_shared::StyleRules {}
    impl Sealed for std::rc::Rc<runtime_shared::StyleRules> {}
    impl Sealed for runtime_shared::StyleApplication {}
}

impl DynStyleResult for StyleRules {
    fn lift(f: Box<dyn Fn() -> Self>) -> StyleProp {
        StyleProp::Dynamic(Box::new(move || Rc::new(f())))
    }
}

impl DynStyleResult for Rc<StyleRules> {
    fn lift(f: Box<dyn Fn() -> Self>) -> StyleProp {
        StyleProp::Dynamic(f)
    }
}

impl DynStyleResult for StyleApplication {
    fn lift(f: Box<dyn Fn() -> Self>) -> StyleProp {
        StyleProp::SheetDynamic(f)
    }
}

impl<F, R> IntoStyleProp for F
where
    F: Fn() -> R + 'static,
    R: DynStyleResult + 'static,
{
    fn into_style_prop(self) -> StyleProp {
        R::lift(Box::new(move || self()))
    }
}

/// ONE cached empty sheet shared by every preminted-with-overrides site
/// (not one sheet per node). Only reachable from
/// the override branches, which `--premint-only` compiles out.
#[cfg(not(idealyst_premint_only))]
fn preminted_override_sheet() -> Rc<StyleSheet> {
    static KEY: u8 = 0;
    runtime_shared::cached_stylesheet(&KEY as *const u8 as usize, || {
        Rc::new(StyleSheet::r#static(StyleRules::default()))
    })
}

/// Register `f` to run when the enclosing realized subtree tears down
/// (its [`Owned`](runtime_world::Owned) drops).
///
/// Mechanism: a probe effect whose body reads no signals (so it never
/// re-fires) and returns `f` as its cleanup; the kernel runs effect
/// cleanups when the collected effect is freed, i.e. exactly at subtree
/// teardown, in effect-creation order. Handlers may call this at mount
/// time (inside a `MountCx` handler there is no running effect, so the
/// kernel's `on_cleanup` free function is unusable directly — it needs a
/// running effect; the probe provides one).
pub fn on_teardown(f: impl FnOnce() + 'static) {
    let mut slot = Some(f);
    let _ = effect(move || {
        let f = slot.take();
        move || {
            if let Some(f) = f {
                f();
            }
        }
    });
}

/// What a `--premint-only` build says when it meets a style it cannot
/// render.
///
/// Deliberately verbose: the flag is a promise the author made at build time
/// ("every style in this app is preminted"), and the failure surfaces far
/// from the call that broke it, so the message carries the whole diagnosis
/// and both exits.
#[cfg(idealyst_premint_only)]
const PREMINT_ONLY_VIOLATION: &str = "\
this bundle was built with --premint-only, which compiles OUT the runtime \
style engine, but a style reached `attach_style` that needs it.\n\n\
--premint mints a class at BUILD time only for an all-constant, \
override-free stylesheet BUILDER application — `style = Card()`. Passing the \
raw sheet instead (`style = card_style()`), a reactive input, a runtime slot \
override, `signal_class`, or a raw `StyleRules` closure all fall through to \
the live engine, which this build does not contain.\n\n\
Either move the offending style onto the builder form so its whole variant \
space premints, or drop --premint-only and keep the engine. --premint on its \
own is always safe.";

/// The guard-specific `--premint-only` panic: the application premints —
/// it has a class — but the loaded CSS asset contains no rule for it.
#[cfg(idealyst_premint_only)]
const PREMINT_ONLY_UNCRAWLED: &str = "\
this bundle was built with --premint-only, and this style premints — but \
the shipped CSS asset has no rule for its class. The sheet was constructed \
on a code path the build-time dump never executed (a subtree first built \
at runtime — a lazily-opened modal, a route the dump's crawl missed), so \
its CSS was never emitted.\n\n\
Construct the sheet on a path the dump reaches (module-level/cached \
construction runs at first use — make sure that first use happens during \
the dump's build pass), or drop --premint-only and keep the engine.";


// ---------------------------------------------------------------------------
// --premint-report
// ---------------------------------------------------------------------------

/// Build-time diagnostic: report every style that reaches the LIVE ENGINE.
///
/// `--premint-only` pays off only when an app's every style premints, and
/// one straggler forfeits the whole saving with a boot panic that names
/// the variant but not the source. This flag logs every straggler
/// instead of panicking.
///
/// It rides `--premint` rather than `--premint-only`, so the engine is
/// still present and **the app renders normally** — you get a complete
/// list from one working page load instead of a panic at the first
/// offender.
///
/// Each distinct fall-through logs ONCE (keyed on its own report line), so
/// 46 nav items produce one entry rather than 46. The line carries what
/// you need to find it in source: which `StyleProp` shape, whether the
/// sheet has build-time CSS at all, the runtime-valued layers that
/// disqualified it, and a content fingerprint of the resolved rules.
#[cfg(idealyst_premint_report)]
pub(crate) mod report {
    use super::{resolve_style, StyleApplication, StyleProp};
    use std::cell::RefCell;

    runtime_tls::thread_local! {
        static SEEN: RefCell<std::collections::BTreeSet<String>> =
            RefCell::new(std::collections::BTreeSet::new());
    }

    fn describe_app(kind: &str, app: &StyleApplication) -> String {
        let axes = app
            .variants
            .0
            .iter()
            .map(|(a, v)| format!("{a}={v}"))
            .collect::<Vec<_>>()
            .join(",");
        // WHERE the sheet was constructed. This is the field that makes the
        // report actionable: everything else identifies a sheet only to
        // someone who already knows the codebase, and locating the three
        // framework-owned fall-throughs on the catalog took a
        // property-by-property decode of the rules dump below.
        let origin = app
            .sheet
            .origin()
            .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
            .unwrap_or_else(|| "origin-unknown".to_string());
        // The resolved-rules content key disambiguates two sheets built at
        // one site (a per-size cache, a `match` over variants).
        let fingerprint = resolve_style(app).content_key();
        let fingerprint = fingerprint.chars().take(72).collect::<String>();
        format!(
            "{kind} at {origin} css={} overrides={} computed={} axes=[{}] rules={}",
            match app.sheet.premint_class() {
                Some(c) => c,
                None => "NONE-no-build-time-css",
            },
            app.has_overrides(),
            app.computed().map(|c| c.key.as_str()).unwrap_or("-"),
            axes,
            fingerprint,
        )
    }

    /// Called for every `attach_style`, before the arm runs.
    pub(crate) fn note(style: &StyleProp) {
        let line = match style {
            // These two ARE preminted — the whole point. Nothing to report.
            StyleProp::Preminted { .. } | StyleProp::PremintedDynamic { .. } => return,
            StyleProp::Static(rules) => format!(
                "Static (raw StyleRules — no stylesheet, so nothing to premint) rules={}",
                rules.content_key().chars().take(72).collect::<String>(),
            ),
            StyleProp::Dynamic(_) => {
                "Dynamic (raw StyleRules closure — no stylesheet to premint)".to_string()
            }
            StyleProp::Sheet(app) => {
                // An explicit `Sheet` whose application qualifies premints
                // under `--premint-only` (the arm converts it), so it is
                // not a fall-through the report should count — same
                // contract as the `SheetDynamic` probe below. Table cells
                // are the canonical shape.
                if app.preminted_attach_class_list().is_some() {
                    return;
                }
                describe_app("Sheet", app)
            }
            StyleProp::SheetDynamic(f) => {
                let app = f();
                // A premintable evaluation takes the reactive diversion in
                // `attach_sheet_dynamic` — classes stamped, engine never
                // reached — so it is NOT a fall-through (the report's
                // contract is "styles that reach the live engine"). Only
                // the closure's CURRENT value can be probed here; a
                // closure that premints now but returns an
                // override-carrying app later is caught by that later
                // evaluation on the next attach of the same shape.
                if app.preminted_attach_class_list().is_some() {
                    return;
                }
                describe_app("SheetDynamic", &app)
            }
            StyleProp::SignalClass(spec) => {
                describe_app("SignalClass", &(spec.pristine_compute)())
            }
        };
        let fresh = SEEN.with(|s| s.borrow_mut().insert(line.clone()));
        if !fresh {
            return;
        }
        let n = SEEN.with(|s| s.borrow().len());
        runtime_shared::log_warn!("[premint-report] #{n} {line}");
    }
}

// ===========================================================================
// Text a handler creates itself
// ===========================================================================
//
// An SDK handler that calls `TextOps::create_text` / `create_styled_text`
// styles that node through one of these instead of `StyleOps::apply_style`,
// so the node gets what a `text` element gets on a native host: the theme's
// colour and font where its rules name none, again on a theme swap, and the
// OS text size. A host with its own text defaults
// (`StyleOps::keeps_own_text_defaults`) is handed the rules as they are.

/// Style a text node as a `text` element is: `style`, or with `None` the
/// look of an unstyled `text`. Call once per node.
pub fn attach_text_style<H: StyleServices>(backend: &Rc<RefCell<H>>, node: &H::Node, style: Option<StyleProp>) {
    match style {
        Some(style) => {
            text_scaling::attaching_text(|| attach_style(backend, node, style));
        }
        None => text_scaling::follow_unstyled(backend, node, text_scaling::TextKind::Label),
    }
}

/// [`attach_text_style`] for rules the handler builds itself. A host with
/// its own text defaults gets a plain `apply_style`, with no teardown or
/// theme bookkeeping.
pub fn style_text<H: StyleServices>(backend: &Rc<RefCell<H>>, node: &H::Node, rules: Rc<StyleRules>) {
    if backend.borrow().keeps_own_text_defaults() {
        backend.borrow_mut().apply_style(node, &rules);
    } else {
        attach_text_style(backend, node, Some(StyleProp::Static(rules)));
    }
}

/// For a handler that re-applies its text nodes' rules from an effect of its
/// own: returns what turns a node's rules into the ones to apply. Call the
/// returned function inside that effect. On a native host it subscribes the
/// effect to theme swaps and the text size; elsewhere it returns the rules
/// unchanged and subscribes to nothing.
pub fn themed_text_rules<H: StyleServices>(
    backend: &Rc<RefCell<H>>,
) -> impl Fn(Rc<StyleRules>) -> Rc<StyleRules> + 'static {
    let host = text_scaling::attaching_text(|| text_scaling::TextHost::of(backend));
    let version = host.themed.then(|| {
        theme::ensure_theme_driver(backend);
        theme::theme_ctx().version()
    });
    move |rules| match version {
        Some(version) => {
            let _ = version.get();
            text_scaling::scale_rules(rules, host)
        }
        None => rules,
    }
}

/// Attach `style` to an already-created `node`. Returns the node's
/// interaction-state setter (`Rc<dyn Fn(StateBits, bool)>`) — a real
/// signal-flip on the event-driven dynamic paths, a no-op elsewhere — so
/// callers (the `disabled` bindings) can flip prop-driven bits like
/// `StateBits::DISABLED`.
///
/// Must run inside a `MountCx` handler (or any `collect_owned` scope with
/// the owning world ambient): the binding effect, the state signal, and
/// the teardown probe all register into the ambient collector and die
/// with the subtree.
pub fn attach_style<H: StyleServices>(
    backend: &Rc<RefCell<H>>,
    node: &H::Node,
    style: StyleProp,
) -> Rc<dyn Fn(StateBits, bool)> {
    // Every attach overwrites the slot, so a handler that links right
    // after its own attach can never pick up another node's cell.
    #[cfg(feature = "robot")]
    interaction_mirror::clear();
    style_mirror::begin();
    // Diagnostic only (`--premint-report`); compiled out otherwise. Sits
    // ahead of the match so it sees every shape without touching an arm.
    #[cfg(idealyst_premint_report)]
    report::note(&style);
    match style {
        StyleProp::Static(rules) => {
            // Every STATIC style fills the theme's default text font into
            // rules that set none (the reactive path doesn't — module
            // docs). The `is_none` guard skips the world-context lookup
            // for rules that carry their own font. Without this fill,
            // e.g. the empty-`if`-branch absolute placeholder would mint
            // a font-less class and change the SSG output.
            // A themed text is left unfilled: the apply seam reads the
            // theme font on every apply, so a theme swap moves it.
            let host = text_scaling::TextHost::of(backend);
            let rules = if rules.font_family.is_none() && !host.themed {
                fill_default_text_font(rules, theme::theme_ctx().default_text_font())
            } else {
                rules
            };
            // Viewport units on a backend without them: the rules must
            // re-resolve on every resize, which takes an effect. The
            // dynamic-rules path owns one (`crate::viewport_units`). A
            // premint-only build is CSS-only, whose backends keep the units.
            #[cfg(not(idealyst_premint_only))]
            if viewport_units::ViewportHost::of(backend).needs(&rules) {
                return attach_rules_dynamic(backend, node, Box::new(move || rules.clone()));
            }
            // Before the first apply, so the tokens and the default typeface
            // a themed text names have reached the backend.
            if host.themed {
                theme::ensure_theme_driver(backend);
            }
            let applied = text_scaling::scale_rules_untracked(rules.clone(), host);
            backend.borrow_mut().apply_style(node, &applied);
            let style_rec = style_mirror::current();
            style_rec.record(&applied);
            // Static rules that carry text re-apply when the OS text size
            // or the app's scaling changes: they join the theme cohort,
            // whose driver follows both (`crate::text_scaling`). Rules
            // without text, and backends that scale text themselves, stay
            // off it, as before.
            // A backend that scales text itself takes the factor from the
            // theme driver: make sure one runs for a tree of raw rules.
            if host.scales_itself && text_scaling::has_text(&rules) {
                theme::ensure_theme_driver(backend);
            }
            let cohort = if host.follows_in_cohort(&rules) {
                theme::ensure_theme_driver(backend);
                let ctx = theme::theme_ctx();
                let b = backend.clone();
                let n = node.clone();
                let id = theme::cohort_register(Rc::new(move || {
                    let applied = text_scaling::scale_rules_untracked(rules.clone(), host);
                    b.borrow_mut().apply_style(&n, &applied);
                    style_rec.record(&applied);
                }));
                Some((ctx, id))
            } else {
                None
            };
            // Teardown notification — the backend frees per-node style
            // state. The cohort entry goes first, so a re-apply never
            // reaches a node the backend has let go.
            let b = backend.clone();
            let n = node.clone();
            on_teardown(move || {
                if let Some((ctx, id)) = &cohort {
                    ctx.cohort_unregister(*id);
                }
                b.borrow_mut().on_node_unstyled(&n);
            });
            noop_setter()
        }
        // ---- live-engine arms ----
        //
        // Under `--cfg idealyst_premint_only` these are the only paths that
        // reach the runtime style engine (sheet registration, the token
        // cohort, `StyleRules` → CSS), so compiling them out is what drops
        // it — ~76 KB raw / ~23 KB brotli on a web build.
        //
        // `--premint` alone cannot: the `stylesheet!` macro's preminted fast
        // path FALLS THROUGH to `Sheet`/`SheetDynamic` for any reactive or
        // override-carrying application, so the engine stays named and
        // therefore linked even in an app whose every class preminted. That
        // fallthrough is why this has to be a separate, explicit promise
        // rather than something `--premint` implies.
        #[cfg(not(idealyst_premint_only))]
        StyleProp::Dynamic(f) => attach_rules_dynamic(backend, node, f),
        #[cfg(not(idealyst_premint_only))]
        StyleProp::Sheet(app) => attach_sheet_static(backend, node, *app),
        #[cfg(not(idealyst_premint_only))]
        StyleProp::SheetDynamic(f) => attach_sheet_dynamic(backend, node, f),
        // The promise was wrong: this build has no engine to fall back to.
        // Panic loudly rather than render the node unstyled — a silently
        // unstyled subtree is far harder to diagnose than a stack trace, and
        // it matches the loud-failure policy an unregistered payload gets at
        // realize.
        #[cfg(idealyst_premint_only)]
        StyleProp::Dynamic(_) => panic!("{}", PREMINT_ONLY_VIOLATION),
        #[cfg(idealyst_premint_only)]
        StyleProp::Sheet(app) => {
            // An EXPLICIT `Sheet` (the compose/introspect handover —
            // Table cells) bypasses the `IntoStyleProp` fast path by
            // design, so premint it HERE when the application qualifies:
            // under `--premint` the explicit spelling keeps the app on
            // the live engine for introspection, but this build has no
            // engine, and a qualifying application loses nothing by
            // stamping its classes.
            if let Some(class) = app.preminted_attach_class_list() {
                return attach_style(
                    backend,
                    node,
                    StyleProp::Preminted {
                        class: Cow::Owned(class),
                        overrides: None,
                        inline: app.inline().cloned(),
                    },
                );
            }
            // Split the failure diagnosis: a sheet WITH a class whose CSS
            // is missing was constructed after the dump's crawl; one
            // without a class is the ordinary violation.
            if app.preminted_class_list().is_some() {
                panic!("{}", PREMINT_ONLY_UNCRAWLED);
            }
            panic!("{}", PREMINT_ONLY_VIOLATION)
        }
        // NOT a blanket panic like its two neighbours: a reactive
        // application whose sheet premints needs no engine, and this arm
        // is where every one of idea-theme's runtime-assembled component
        // sheets lands (the blanket `Fn() -> StyleApplication` impl has no
        // expansion site to premint at). The panic moves inside, to the
        // evaluations that genuinely can't premint.
        #[cfg(idealyst_premint_only)]
        StyleProp::SheetDynamic(f) => attach_sheet_dynamic_preminted(backend, node, f),
        #[cfg(not(idealyst_premint_only))]
        StyleProp::SignalClass(spec) => {
            let spec = *spec;
            // JS fast path (web): pre-minted per-value classes + JS-side
            // fan-out — only when the spec is PRISTINE (a wrapped
            // `compute` means the apps table no longer reflects the
            // rendered style; minting it would drop the wrapper's
            // overrides — navigator screen-style overlays).
            //
            // ...and only when no value's sheet is LAYERED. The fast path
            // mints ONE flat class per value from `resolve(app)`
            // (`mint_class_for_app`), which holds the base and the selected
            // variants but none of the sheet's `breakpoint` / `container` /
            // `state` blocks — those reach a CSS backend only as the
            // `@media` / `@container` / pseudo-class layers
            // `apply_styled_variants` emits. A layered sheet behind
            // `signal_class` therefore lost its breakpoint arm on web
            // (CrewForge want_c5b3c05a: the chip measured the base 44px
            // with `breakpoint sm { min_height: 0 }` active) and its
            // hover/press styling with it. The per-node effect below
            // resolves every layer on every backend, so it is the path
            // for those sheets.
            if backend.borrow().supports_js_class_bindings()
                && Rc::ptr_eq(&spec.compute, &spec.pristine_compute)
                && !spec.apps.iter().any(|app| sheet_is_layered(&app.sheet))
            {
                return attach_signal_class_js(backend, node, spec);
            }
            // Fallback shape (see `signal_class`): the whole spec moves
            // into the closure so `apps` stays alive, pinning the
            // per-value sheets against the dead-Weak sweep (capture
            // lifetime).
            attach_sheet_dynamic(
                backend,
                node,
                Box::new(move || {
                    let _pin = &spec.apps;
                    (spec.compute)()
                }),
            )
        }
        #[cfg(idealyst_premint_only)]
        StyleProp::SignalClass(_) => panic!("{}", PREMINT_ONLY_VIOLATION),
        StyleProp::PremintedDynamic { class_of, overrides } => {
            debug_assert!(
                backend.borrow().supports_preminted_styles(),
                "StyleProp::PremintedDynamic reached a backend with no \
                 preminted support"
            );
            attach_preminted_dynamic(backend, node, Box::new(move || (class_of(), None)));
            // Overrides reach the engine, same as on the static arm.
            #[cfg(idealyst_premint_only)]
            if overrides.is_some() {
                panic!("{}", PREMINT_ONLY_VIOLATION);
            }
            #[cfg(not(idealyst_premint_only))]
            if let Some(rules) = overrides {
                return attach_sheet_static(
                    backend,
                    node,
                    StyleApplication::new(preminted_override_sheet())
                        .with_overrides((*rules).clone()),
                );
            }
            // No state setter: interaction states ride the preminted
            // pseudo-class CSS, exactly as on the static preminted path.
            noop_setter()
        }
        StyleProp::Preminted { class, overrides, inline } => {
            debug_assert!(
                backend.borrow().supports_preminted_styles(),
                "StyleProp::Preminted reached a backend with no preminted \
                 support — the stylesheet! macro must keep the full rules \
                 closure on native targets"
            );
            // Preminted rules bypass sheet registration entirely, so the
            // host-state flush (theme tokens → CSS vars, app background,
            // default document font) rides the per-world theme driver
            // instead.
            theme::mark_premint_used();
            theme::ensure_theme_driver(backend);
            theme::flush_pending_host_state(backend);
            {
                let b = backend.borrow();
                // One stamp per whitespace-separated segment (the delta
                // model: `iy-<hash>` + one `iy-<hash>-<axis>-<value>` per
                // selected axis; `classList.add` rejects spaces).
                for cls in class.split_whitespace() {
                    b.attach_html_class(node, cls);
                }
            }
            // The inline layer rides ON TOP of the stamped classes, applied
            // straight to the node. It carries only per-instance values the
            // build-time CSS could not name (see
            // `StyleApplication::with_inline`), so it needs no sheet, no
            // registration, and — the point — no engine.
            if let Some(rules) = &inline {
                backend.borrow_mut().apply_inline_style(node, rules);
            }
            // A preminted class carrying RUNTIME slot overrides layers a
            // real sheet application on top, which reaches the engine. The
            // `stylesheet!` macro never emits this shape — its preminted
            // fast path bails to the live path whenever any override is
            // set, so `overrides` is always `None` in generated code (only
            // hand-built `StyleProp`s in tests construct `Some`). Compiling
            // it out is therefore not a behavior change for real apps, and
            // it is what finally unanchors `attach_sheet_static` →
            // `ensure_sheet_registered`.
            #[cfg(idealyst_premint_only)]
            if overrides.is_some() {
                panic!("{}", PREMINT_ONLY_VIOLATION);
            }
            #[cfg(not(idealyst_premint_only))]
            if let Some(rules) = overrides {
                // Runtime slot overrides layer a normal static sheet
                // application on top of the preminted class (ONE cached
                // empty sheet for every override site, not one per node).
                return attach_sheet_static(
                    backend,
                    node,
                    StyleApplication::new(preminted_override_sheet())
                        .with_overrides((*rules).clone()),
                );
            }
            noop_setter()
        }
    }
}

/// The interaction bits a backend flips, mirrored into a plain cell the
/// robot reads (`ElementState::hovered` / `pressed`): robot state closures
/// must not read signals (they run outside any reactive context and must
/// subscribe nothing). The most recent attach parks its cell in a slot; a
/// handler that registered its node takes it right after its own
/// `attach_style` (`robot::link_interaction`). Handlers that style a node
/// without registering it never take the slot, and the next attach
/// overwrites it.
#[cfg(feature = "robot")]
pub(crate) mod interaction_mirror {
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    use runtime_shared::StateBits;

    runtime_tls::thread_local! {
        static LAST: RefCell<Option<Rc<Cell<StateBits>>>> = const { RefCell::new(None) };
        static LAST_SETTER: RefCell<Option<Rc<dyn Fn(StateBits, bool)>>> = const { RefCell::new(None) };
    }

    pub(crate) fn clear() {
        LAST.with(|l| *l.borrow_mut() = None);
        LAST_SETTER.with(|l| *l.borrow_mut() = None);
    }

    /// A fresh cell for one node, parked in the slot.
    pub(crate) fn new_cell() -> Rc<Cell<StateBits>> {
        let cell = Rc::new(Cell::new(StateBits::NONE));
        LAST.with(|l| *l.borrow_mut() = Some(cell.clone()));
        cell
    }

    pub(crate) fn flip(cell: &Cell<StateBits>, bit: StateBits, on: bool) {
        let bits = cell.get();
        cell.set(if on { bits.with(bit) } else { bits.without(bit) });
    }

    /// The state setter the backend was handed for the cell just parked:
    /// what the robot's hit-test tier lights `pressed` through on a backend
    /// it cannot inject input into.
    pub(crate) fn park_setter(setter: &Rc<dyn Fn(StateBits, bool)>) {
        LAST_SETTER.with(|l| *l.borrow_mut() = Some(setter.clone()));
    }

    /// The cell the last `attach_style` made, if it made one, and its setter.
    pub(crate) fn take() -> (Option<Rc<Cell<StateBits>>>, Option<Rc<dyn Fn(StateBits, bool)>>) {
        (LAST.with(|l| l.borrow_mut().take()), LAST_SETTER.with(|l| l.borrow_mut().take()))
    }
}

fn noop_setter() -> Rc<dyn Fn(StateBits, bool)> {
    Rc::new(|_, _| {})
}

/// The rules the framework last resolved and handed the backend for one
/// node — what the robot's `get_style` reports on a backend that receives
/// fully resolved rules (every native one; the web resolves its own CSS and
/// is read back from the browser instead). [`attach_style`] parks a fresh
/// record in a slot; every apply path of that attach, its later effect and
/// theme re-applies included, writes the rules it applies into it; the
/// handler that registered the node takes it right after
/// (`robot::link_interaction`), as it takes the interaction mirror. Without
/// the `robot` feature the record is a zero-sized no-op.
pub(crate) mod style_mirror {
    use std::rc::Rc;

    use runtime_shared::StyleRules;

    /// The shared slot one node's applies write.
    #[cfg(feature = "robot")]
    pub(crate) type Cell = Rc<std::cell::RefCell<Option<Rc<StyleRules>>>>;

    /// One node's record ([`record`](Self::record) is a no-op without
    /// `robot`, or for a node the robot doesn't register).
    #[derive(Clone, Default)]
    pub(crate) struct Record(#[cfg(feature = "robot")] Option<Cell>);

    impl Record {
        #[inline]
        pub(crate) fn record(&self, _rules: &Rc<StyleRules>) {
            #[cfg(feature = "robot")]
            if let Some(cell) = &self.0 {
                *cell.borrow_mut() = Some(_rules.clone());
            }
        }
    }

    #[cfg(feature = "robot")]
    runtime_tls::thread_local! {
        static LAST: std::cell::RefCell<Option<Cell>> = const { std::cell::RefCell::new(None) };
    }

    /// A fresh record for the attach starting now, parked in the slot.
    pub(crate) fn begin() {
        #[cfg(feature = "robot")]
        LAST.with(|l| *l.borrow_mut() = Some(Rc::new(std::cell::RefCell::new(None))));
    }

    /// The record of the attach in progress, for its apply paths to
    /// capture.
    pub(crate) fn current() -> Record {
        #[cfg(feature = "robot")]
        return Record(LAST.with(|l| l.borrow().clone()));
        #[cfg(not(feature = "robot"))]
        Record()
    }

    /// The record the last `attach_style` made.
    #[cfg(feature = "robot")]
    pub(crate) fn take() -> Option<Cell> {
        LAST.with(|l| l.borrow_mut().take())
    }
}

// ===========================================================================
// SignalClass JS fast path (world-effect notifier)
// ===========================================================================

/// Per-world table of signal→JS notifier effects (world context, like
/// `ThemeCtx`): at most ONE notifier per signal id, shared by every
/// binding to that signal.
///
/// SHARED between the class-binding path and the text-binding path: at
/// most ONE JS notifier per signal (the first registrant's stringifier
/// wins; both dispatchers tap the same `__idealystOnSignalChanged` value
/// cache) — two notifier effects for one signal would double-ship every
/// commit.
///
/// **Lifetime = the bindings'.** Each binding holds a [`NotifierLease`]
/// until its teardown; the notifier lives in its own [`Owned`] (not the
/// first binding's subtree, which could unmount while later-bound nodes
/// live on) and is freed when the LAST lease drops. Don't make it
/// world-root-owned: it would outlive the signal it reads — when one
/// flush both changes a component's memo (queuing the notifier) and
/// unmounts that component, the notifier would still run and read the
/// freed memo (`stale-signal-handle`; the Inspector's Disconnect). A
/// binding can't outlive its signal's scope, so neither can the
/// notifier, and a subtree's teardown frees it inside the same flush,
/// before its turn (`effect_is_live` then skips it).
///
/// [`Owned`]: runtime_world::Owned
#[derive(Clone, Default)]
struct SignalNotifiers(Rc<RefCell<std::collections::HashMap<u64, NotifierEntry>>>);

struct NotifierEntry {
    leases: usize,
    _owned: runtime_world::Owned,
}

/// Keeps one signal's JS notifier alive. Dropping the last lease for a
/// signal frees its notifier effect.
pub(crate) struct NotifierLease {
    registry: SignalNotifiers,
    signal_id: u64,
}

impl Drop for NotifierLease {
    fn drop(&mut self) {
        let freed = {
            let mut map = self.registry.0.borrow_mut();
            match map.get_mut(&self.signal_id) {
                Some(entry) if entry.leases > 1 => {
                    entry.leases -= 1;
                    None
                }
                Some(_) => map.remove(&self.signal_id),
                None => None,
            }
        };
        // Freed with no registry borrow held.
        drop(freed);
    }
}

/// Lease the per-signal JS notifier effect: if `signal_id` has none in
/// this world, run `install`, which creates the effect, and own
/// whatever it creates; otherwise share the existing one. `install` must
/// NOT wrap its effect in `unscoped`: that would move it out of the
/// notifier's own scope and back to the world root.
///
/// The effect's FIRST run happens synchronously at creation — i.e.
/// BEFORE the caller registers its binding — which seeds the JS-side
/// signal-value cache so the binding's registration-time initial paint
/// resolves.
pub(crate) fn acquire_signal_notifier(signal_id: u64, install: impl FnOnce()) -> NotifierLease {
    let registry = match runtime_world::inject::<SignalNotifiers>() {
        Some(r) => r,
        None => {
            let r = SignalNotifiers::default();
            // A world-lifetime service: published from whatever scope first
            // needs it, it must not stop being findable when that scope
            // unmounts (see `runtime_world::unscoped`).
            runtime_world::unscoped(|| runtime_world::provide(r.clone()));
            r
        }
    };
    let shared = registry.0.borrow_mut().get_mut(&signal_id).map(|e| e.leases += 1).is_some();
    if !shared {
        // Out of the caller's scope (the notifier outlives the first
        // binding's subtree), into one of its own.
        let ((), owned) = runtime_world::unscoped(|| runtime_world::collect_owned(install));
        registry.0.borrow_mut().insert(signal_id, NotifierEntry { leases: 1, _owned: owned });
    }
    NotifierLease { registry, signal_id }
}

#[cfg(not(idealyst_premint_only))]
/// Lease ONE effect for `signal_id` that ships the signal's committed
/// value to the backend's JS CLASS dispatcher
/// (`StyleOps::notify_signal_value_js`).
fn ensure_signal_notifier<H: StyleServices>(
    backend: &Rc<RefCell<H>>,
    signal_id: u64,
    read_value: Rc<dyn Fn() -> u32>,
) -> NotifierLease {
    acquire_signal_notifier(signal_id, || {
        let b = backend.clone();
        let _notifier = effect(move || {
            // Tracked read: re-fires on every committed change of the
            // signal; one FFI hop fans out to every JS-side subscriber.
            let value = read_value();
            b.borrow_mut().notify_signal_value_js(signal_id, value);
        });
    })
}

#[cfg(not(idealyst_premint_only))]
/// The JS fast path: mint one class per declared value, register the
/// (signal → value → class) table with the backend's JS dispatcher,
/// ensure the per-signal notifier, release on teardown. Zero per-node
/// Rust work per signal fire.
fn attach_signal_class_js<H: StyleServices>(
    backend: &Rc<RefCell<H>>,
    node: &H::Node,
    spec: SignalClassProp,
) -> Rc<dyn Fn(StateBits, bool)> {
    theme::ensure_theme_driver(backend);

    // Mint per-value classes. Registration first — mint_class_for_app
    // resolves against registered sheets.
    let mut class_names: Vec<String> = Vec::with_capacity(spec.apps.len());
    for app in &spec.apps {
        theme::ensure_sheet_registered(backend, &app.sheet);
        let class = backend.borrow_mut().mint_class_for_app(app).expect(
            "mint_class_for_app returned None for a SignalClass app — backends that \
             support JS class bindings must mint fresh classes for dynamic override content",
        );
        class_names.push(class);
    }

    // Notifier BEFORE binding registration (seeds the JS value cache —
    // see ensure_signal_notifier).
    let lease = ensure_signal_notifier(backend, spec.signal_id, spec.read_value.clone());

    let class_refs: Vec<&str> = class_names.iter().map(|s| s.as_str()).collect();
    let binding_id = backend.borrow_mut().register_reactive_class_binding(
        node,
        spec.signal_id,
        &spec.values,
        &class_refs,
        spec.read_value.clone(),
    );

    // Teardown: release the JS-side binding; the moved-in `apps` keep
    // the per-value sheets registration-pinned for the node's lifetime.
    let b = backend.clone();
    let apps = spec.apps;
    on_teardown(move || {
        let _pin = &apps;
        b.borrow_mut().release_reactive_class_binding(binding_id);
        drop(lease);
    });

    // Same no-op state setter the static path returns. A sheet with
    // `state` blocks never reaches this path (`sheet_is_layered`), so
    // there is no state to drive.
    noop_setter()
}

#[cfg(not(idealyst_premint_only))]
/// Whether `sheet` declares any overlay layer — a `breakpoint`,
/// `container` or `state` block. Those layers are applied as separate
/// rules over the base (`StyleOps::apply_styled_variants`), so a single
/// class minted from `resolve(app)` cannot carry them; see the
/// `SignalClass` arm of [`attach_style`]. Reads the sheet's cached axis
/// slices — no allocation.
fn sheet_is_layered(sheet: &StyleSheet) -> bool {
    !sheet.state_axes().is_empty()
        || !sheet.breakpoint_axes().is_empty()
        || !sheet.container_axes().is_empty()
}

// ===========================================================================
// Dynamic resolved-rules path
// ===========================================================================

#[cfg(not(idealyst_premint_only))]
fn attach_rules_dynamic<H: StyleServices>(
    backend: &Rc<RefCell<H>>,
    node: &H::Node,
    f: Box<dyn Fn() -> Rc<StyleRules>>,
) -> Rc<dyn Fn(StateBits, bool)> {
    // Per-node interaction-state signal. The binding effect subscribes,
    // so a native hover/press/focus flip (via the `attach_states`
    // setter) re-fires and re-applies — the event-driven contract.
    // Raw resolved rules carry no sheet, hence no state overlays to
    // merge; the re-fire is the whole contract here.
    let states = runtime_world::signal(StateBits::NONE);
    let b = backend.clone();
    let n = node.clone();
    let style_rec = style_mirror::current();
    let host = text_scaling::TextHost::of(backend);
    let vp = viewport_units::ViewportHost::of(backend);
    // A themed text takes its colour and font from the theme, so it
    // re-applies on a swap.
    let theme_version = host.themed.then(|| {
        theme::ensure_theme_driver(backend);
        theme::theme_ctx().version()
    });
    let _binding = effect(move || {
        let _ = states.get(); // subscribe: state flips re-apply
        if let Some(version) = theme_version {
            let _ = version.get();
        }
        // Tracked: a text-size change, and a viewport change for rules
        // with viewport units, re-run this effect.
        let rules = viewport_units::resolve(text_scaling::scale_rules(f(), host), vp);
        b.borrow_mut().apply_style(&n, &rules);
        style_rec.record(&rules);
    });
    // Teardown probe AFTER the binding effect, so `on_node_unstyled`
    // fires after the style effect's own teardown.
    let b = backend.clone();
    let n = node.clone();
    on_teardown(move || {
        b.borrow_mut().on_node_unstyled(&n);
    });
    // Scope-guarded: `states` is owned by THIS scope, and a backend wires
    // the setter to native input that outlives it — GTK emits
    // `focus-leave` while the framework unparents a focused widget, i.e.
    // during the very teardown that frees the signal. The resulting
    // stale-handle panic is raised inside a non-unwinding C trampoline and
    // ABORTS the process. See `crate::callback_guard`.
    let alive = crate::callback_guard::ScopeAlive::current();
    #[cfg(feature = "robot")]
    let mirror = interaction_mirror::new_cell();
    let raw: Rc<dyn Fn(StateBits, bool)> = Rc::new(move |bit, on| {
        states.update(move |bits| if on { bits.with(bit) } else { bits.without(bit) });
        #[cfg(feature = "robot")]
        interaction_mirror::flip(&mirror, bit, on);
    });
    let setter = alive.wrap2(raw);
    #[cfg(feature = "robot")]
    interaction_mirror::park_setter(&setter);
    backend.borrow_mut().attach_states(node, setter.clone());
    setter
}

// ===========================================================================
// Sheet paths
// ===========================================================================

#[cfg(not(idealyst_premint_only))]
/// Static sheet application.
fn attach_sheet_static<H: StyleServices>(
    backend: &Rc<RefCell<H>>,
    node: &H::Node,
    app: StyleApplication,
) -> Rc<dyn Fn(StateBits, bool)> {
    let handles_states_natively = backend.borrow().handles_states_natively();

    // Static-divert (module docs): an event-driven backend drives
    // hover/press/focus through the state machine, which lives on the
    // dynamic path. A static-styled node whose sheet declares `state`
    // overlays must get it — the cohort alone would silently lose
    // hover on native while web keeps it in CSS.
    if !handles_states_natively && !sheet_state_axes(&app.sheet).is_empty() {
        return attach_sheet_dynamic(backend, node, Box::new(move || app.clone()));
    }

    // Make sure the per-world theme driver is alive before registering.
    theme::ensure_theme_driver(backend);

    // Capture the ctx ONCE per node: the apply below, the cohort
    // reapply closure, and the teardown all use it — the per-call
    // `inject` world-context lookup is measurable at bulk-create scale
    // (10k rows × registration check per apply, the bench-gate work).
    let ctx = theme::theme_ctx();

    // Inline first apply (identical work to the dynamic effect's first
    // run, minus the effect). No container ancestor tracking on the new
    // core yet, so container overlays resolve at width 0 (module docs).
    let style_rec = style_mirror::current();
    // Captured here, at attach: the cohort's re-applies run later, outside
    // the attach that knows whether this node draws text.
    let host = text_scaling::TextHost::of(backend);
    apply_sheet(backend, node, &app, handles_states_natively, &ctx, &style_rec, true, host);

    // Enroll in the per-world cohort: ONE shared driver re-applies on
    // theme change instead of N per-node effects (`theme_cohort`
    // rationale). The application is shared with the reapply closure
    // via Rc — a `StyleApplication` transitively owns ~1 KB.
    let backend_for_cohort = backend.clone();
    let node_for_cohort = node.clone();
    let app = Rc::new(app);
    let app_for_cohort = app.clone();
    let ctx_for_cohort = ctx.clone();
    let cohort_id = theme::cohort_register(Rc::new(move || {
        apply_sheet(
            &backend_for_cohort,
            &node_for_cohort,
            &app_for_cohort,
            handles_states_natively,
            &ctx_for_cohort,
            &style_rec,
            false,
            host,
        );
    }));

    // Teardown: cohort unregister FIRST, then on_node_unstyled (module
    // docs). The `app` Rc rides in the closure
    // so the sheet stays pinned (registration Weak upgradeable) for the
    // node's lifetime. The ThemeCtx was captured above (ambient world
    // available) because the teardown itself runs from a plain drop,
    // outside `World::enter` (see `ThemeCtx::cohort_unregister`).
    let b = backend.clone();
    let n = node.clone();
    on_teardown(move || {
        let _pin = &app;
        ctx.cohort_unregister(cohort_id);
        b.borrow_mut().on_node_unstyled(&n);
    });

    // No state signal on the cohort path (the divert above handles
    // state-bearing sheets on event-driven backends; natively-handling
    // backends put states in CSS).
    noop_setter()
}

/// Stamp a reactive preminted class list onto `node`, swapping the
/// outgoing classes for the incoming ones on every re-evaluation.
///
/// Shared by [`StyleProp::PremintedDynamic`] (the macro's reactive
/// preminted form) and, under `--premint-only`, by the `SheetDynamic`
/// arm — a reactive application over a runtime-assembled sheet
/// (idea-theme's component sheets) lands there, and it needs the exact
/// same treatment.
fn attach_preminted_dynamic<H: StyleServices>(
    backend: &Rc<RefCell<H>>,
    node: &H::Node,
    // Per-evaluation parts: the class list to stamp plus the
    // application's INLINE layer, which the class cannot carry (a Grid's
    // `display:grid` + track list, a slider thumb's `left`). The static
    // `Preminted` arm applies its inline slot; the reactive paths must
    // too — dropping it rendered Grid as a flex column in every premint
    // build whose style arrived through the reactive diversion (which is
    // ALL Grids: the component always styles via closure).
    parts_of: Box<dyn Fn() -> (String, Option<Rc<StyleRules>>)>,
) {
    // Same host-state wiring as the static preminted arm: a preminted
    // class bypasses sheet registration, so tokens / app background /
    // default font ride the theme driver.
    theme::mark_premint_used();
    theme::ensure_theme_driver(backend);
    theme::flush_pending_host_state(backend);

    let b = backend.clone();
    let n = node.clone();
    // Classes stamped by the previous run, so the next one can take them
    // off. Held OUTSIDE the backend borrow — swapping needs both the list
    // and the backend, and nesting a RefCell borrow inside a backend
    // borrow is how this file's other paths have deadlocked before.
    let stamped: RefCell<Vec<String>> = RefCell::new(Vec::new());
    // Whether the previous run applied an inline layer, so a run whose
    // evaluation has none can CLEAR the stale one (empty rules overwrite
    // the node's inline style) instead of leaving it behind.
    let had_inline: RefCell<bool> = RefCell::new(false);
    let _binding = effect(move || {
        // Read FIRST: this is the tracked call, and it must run before any
        // borrow so a panic inside author code can't leave a borrow
        // outstanding.
        let (class, inline) = parts_of();

        let previous: Vec<String> = stamped.borrow_mut().drain(..).collect();
        let mut next: Vec<String> = class.split_whitespace().map(|c| c.to_string()).collect();
        // Reactive path ⇒ font INHERITANCE, not the theme-default hook —
        // the live reactive engine never folds the default font, so under
        // an author font on an ancestor these nodes must inherit it. The
        // class re-ranks the dump's (0,0,0) hook; see
        // `runtime_shared::PREMINT_FONT_INHERIT_CLASS`.
        next.push(runtime_shared::PREMINT_FONT_INHERIT_CLASS.to_string());
        if previous != next {
            let bb = b.borrow();
            for old in &previous {
                if !next.iter().any(|c| c == old) {
                    bb.detach_html_class(&n, old);
                }
            }
            for c in &next {
                if !previous.iter().any(|p| p == c) {
                    bb.attach_html_class(&n, c);
                }
            }
        }
        *stamped.borrow_mut() = next;
        // Inline layer, AFTER the classes (it beats them in the cascade,
        // matching the merge order — same contract as the static arm).
        match inline {
            Some(rules) => {
                b.borrow_mut().apply_inline_style(&n, &rules);
                *had_inline.borrow_mut() = true;
            }
            None => {
                if *had_inline.borrow() {
                    b.borrow_mut().apply_inline_style(&n, &Rc::new(StyleRules::default()));
                    *had_inline.borrow_mut() = false;
                }
            }
        }
    });
}

/// `SheetDynamic` under `--premint-only`: a reactive application whose
/// sheet DOES premint, re-derived per evaluation.
///
/// The blanket "SheetDynamic → panic" this replaces was too coarse. The
/// arm is where every reactive application over a runtime-assembled
/// sheet lands — idea-theme's component sheets reach it through the
/// blanket `Fn() -> StyleApplication` impl, which has no expansion site
/// to premint at and so cannot decide statically. But a *reactive*
/// selection over a preminted sheet is exactly the delta model's home
/// case: each evaluation picks variant arms, and each arm is already its
/// own CSS rule. Stamping the class list per evaluation needs no engine.
///
/// Deciding per evaluation rather than once is the load-bearing part: a
/// closure may legally return a premintable application on one run and an
/// override-carrying one on the next, so a probe at attach time would be
/// unsound. Non-premintable evaluations panic with the same violation
/// message the static arm uses — loud, and only when actually reached.
#[cfg(idealyst_premint_only)]
fn attach_sheet_dynamic_preminted<H: StyleServices>(
    backend: &Rc<RefCell<H>>,
    node: &H::Node,
    style: Box<dyn Fn() -> StyleApplication>,
) -> Rc<dyn Fn(StateBits, bool)> {
    attach_preminted_dynamic(
        backend,
        node,
        Box::new(move || {
            let app = style();
            match app.preminted_attach_class_list() {
                Some(list) => (list, app.inline().cloned()),
                // The sheet HAS a premint class but the loaded CSS asset
                // has no rule for it: it was constructed on a path the
                // dump's crawl never reached. Name that precisely — the
                // generic violation text would send the author hunting
                // for an override that doesn't exist.
                None if app.preminted_class_list().is_some() => {
                    panic!("{}", PREMINT_ONLY_UNCRAWLED)
                }
                None => panic!("{}", PREMINT_ONLY_VIOLATION),
            }
        }),
    );
    // No state setter: interaction states ride the preminted pseudo-class
    // CSS, exactly as on the static preminted path.
    noop_setter()
}

#[cfg(not(idealyst_premint_only))]
/// Dynamic sheet application.
fn attach_sheet_dynamic<H: StyleServices>(
    backend: &Rc<RefCell<H>>,
    node: &H::Node,
    style: Box<dyn Fn() -> StyleApplication>,
) -> Rc<dyn Fn(StateBits, bool)> {
    // The driver is what DELIVERS `update_tokens` to the backend on a
    // theme swap, so the dynamic path installs it too: an all-dynamic
    // tree must not rely on a static node existing somewhere (without
    // one, backends never see swaps and web `var()` values freeze). With
    // nothing pending and an empty cohort its runs are backend-invisible.
    theme::ensure_theme_driver(backend);
    let handles_states_natively = backend.borrow().handles_states_natively();

    // Captured ONCE per node; the binding effect below re-fires per
    // dependency change and must not pay a world-context `inject` per
    // version read / registration check / font fill (3 lookups per
    // node per fire — measured on the js-framework-bench shared-signal
    // style fan-out).
    let ctx = theme::theme_ctx();

    // Per-node active interaction states — event-driven backends only
    // (web pre-emits pseudo-class CSS, so it skips the slot).
    let states: Option<Signal<StateBits>> = if handles_states_natively {
        None
    } else {
        Some(runtime_world::signal(StateBits::NONE))
    };

    let text_host = text_scaling::TextHost::of(backend);
    let vp_host = viewport_units::ViewportHost::of(backend);
    let backend_for_effect = backend.clone();
    let node_for_effect = node.clone();
    let style_rec = style_mirror::current();
    // Classes stamped by the previous PREMINTED fire, so the next one
    // can take them off. Only ever non-empty on a `--premint` build
    // whose applications actually premint; a live-engine node leaves it
    // empty and pays nothing. Held OUTSIDE any backend borrow — see
    // `attach_preminted_dynamic` for the deadlock this shape avoids.
    #[cfg(idealyst_premint)]
    let stamped: RefCell<Vec<String>> = RefCell::new(Vec::new());
    // Whether the previous PREMINTED fire applied an inline layer, so a
    // fire without one clears the stale inline style (see
    // `attach_preminted_dynamic`).
    #[cfg(idealyst_premint)]
    let had_inline: RefCell<bool> = RefCell::new(false);
    // Sheet pin (module docs): holds the latest Rc<StyleSheet> so its
    // registration Weak stays upgradeable for this effect's lifetime.
    let mut _pinned_sheet: Option<Rc<StyleSheet>> = None;
    let _binding = effect(move || {
        #[cfg(feature = "debug-stats")]
        let _t_effect = runtime_shared::debug::now_micros();
        // Theme-version subscription — per-token reads go deaf behind
        // the resolution cache; the version signal never does.
        let _ = ctx.version().get();

        let app = style();

        // ---- Preminted diversion (`--premint` builds only) ----
        //
        // A reactive application over a premintable sheet needs no live
        // resolution: every arm of every discrete axis already has CSS in
        // the shipped asset, so a variant flip is a class SWAP. This is
        // what takes idea-theme's runtime-assembled component sheets off
        // the live engine — they have no macro expansion site, so they
        // reach this closure rather than `PremintedDynamic`.
        //
        // Decided PER EVALUATION, not probed once at attach: a closure
        // may legally return a premintable application on one run and an
        // override-carrying one on the next (see
        // `attach_sheet_dynamic_preminted`'s note). Unlike the
        // `--premint-only` arm this does not panic on a non-premintable
        // evaluation — it falls through to the live engine below, which
        // is exactly what a plain `--premint` build keeps the engine for.
        #[cfg(idealyst_premint)]
        {
            if let Some(class) = app.preminted_attach_class_list() {
                // Host-state wiring, same as the static preminted arm: a
                // preminted class bypasses sheet registration, so tokens /
                // app background / default document font ride the theme
                // driver instead. (`ensure_theme_driver` already ran for
                // this node above; the other two are idempotent.)
                theme::mark_premint_used();
                theme::flush_pending_host_state(&backend_for_effect);

                let previous: Vec<String> = stamped.borrow_mut().drain(..).collect();
                let mut next: Vec<String> =
                    class.split_whitespace().map(|c| c.to_string()).collect();
                // Reactive path ⇒ font INHERITANCE (never the theme-default
                // hook) — same contract as `attach_preminted_dynamic`; see
                // `runtime_shared::PREMINT_FONT_INHERIT_CLASS`.
                next.push(runtime_shared::PREMINT_FONT_INHERIT_CLASS.to_string());
                if previous != next {
                    let bb = backend_for_effect.borrow();
                    for old in &previous {
                        if !next.iter().any(|c| c == old) {
                            bb.detach_html_class(&node_for_effect, old);
                        }
                    }
                    for c in &next {
                        if !previous.iter().any(|p| p == c) {
                            bb.attach_html_class(&node_for_effect, c);
                        }
                    }
                }
                *stamped.borrow_mut() = next;

                // The inline layer rides alongside the classes rather than
                // through the engine — that is the whole point of
                // `with_inline` (continuously-varying per-instance values
                // like a progress fill width stay out of the cache
                // identity and off the class list).
                match app.inline() {
                    Some(rules) => {
                        backend_for_effect
                            .borrow_mut()
                            .apply_inline_style(&node_for_effect, rules);
                        *had_inline.borrow_mut() = true;
                    }
                    None => {
                        if *had_inline.borrow() {
                            backend_for_effect
                                .borrow_mut()
                                .apply_inline_style(&node_for_effect, &Rc::new(StyleRules::default()));
                            *had_inline.borrow_mut() = false;
                        }
                    }
                }
                return;
            }
            // Not premintable this fire — fall through to the live
            // engine. Any classes a PREVIOUS premintable fire stamped
            // must come off first, or they would keep applying underneath
            // the engine-minted style.
            let previous: Vec<String> = stamped.borrow_mut().drain(..).collect();
            if !previous.is_empty() {
                let bb = backend_for_effect.borrow();
                for old in &previous {
                    bb.detach_html_class(&node_for_effect, old);
                }
            }
        }

        // Registration fast path: steady-state re-fires skip the
        // sweep/flush prologue (`is_registered` contract).
        if !ctx.sheet_is_registered(&app.sheet) {
            theme::ensure_sheet_registered(&backend_for_effect, &app.sheet);
        }
        _pinned_sheet = Some(app.sheet.clone());

        if handles_states_natively {
            // Web: resolve base + every overlay axis; the browser does
            // the state/breakpoint/container switching in CSS. NOT
            // subscribed to the states signal — CSS owns transitions.
            //
            // NO default-font fill on this path (unlike `apply_sheet`):
            // only the static path fills. Filling here would mint
            // DIFFERENT class hashes than SSR does for every
            // reactive-styled node, breaking SSR/live class-name parity.
            //
            // Reactive nodes get the theme font by INHERITANCE instead:
            // the backend declares `font-family` at the document root in
            // `apply_default_text_font` (web sets it on `<html>`, SSR
            // emits it in the `:root` block). That is a real dependency,
            // not a nicety — a backend that publishes only the
            // `--iy-default-font` VARIABLE leaves these nodes with no
            // font-family at all, so they inherit past the root and hit
            // the browser's serif fallback while an identically-styled
            // STATIC sibling renders in the theme font. Pinned by
            // `regression_reactive_styled_node_inherits_theme_font`
            // (backend-ssr) and
            // `dynamic_sheet_path_does_not_fold_default_font` below.
            #[cfg(feature = "debug-stats")]
            let _t_resolve = runtime_shared::debug::now_micros();
            let base = text_scaling::fill_text_defaults(resolve_style(&app), text_host);
            let state_overlays = resolve_state_overlays(&app);
            let bp_overlays = resolve_breakpoint_overlays(&app);
            let cq_overlays = resolve_container_overlays(&app);
            #[cfg(feature = "debug-stats")]
            runtime_shared::debug::record_apply_phase(
                "nc_sheet_dyn_resolve",
                runtime_shared::debug::now_micros().saturating_sub(_t_resolve),
            );
            #[cfg(feature = "debug-stats")]
            let _t_apply = runtime_shared::debug::now_micros();
            backend_for_effect.borrow_mut().apply_styled_variants(
                &node_for_effect,
                &base,
                &state_overlays,
                &bp_overlays,
                &cq_overlays,
            );
            #[cfg(feature = "debug-stats")]
            runtime_shared::debug::record_apply_phase(
                "nc_sheet_dyn_apply",
                runtime_shared::debug::now_micros().saturating_sub(_t_apply),
            );
            #[cfg(feature = "debug-stats")]
            runtime_shared::debug::record_apply_phase(
                "nc_sheet_dyn_effect_total",
                runtime_shared::debug::now_micros().saturating_sub(_t_effect),
            );
        } else {
            // Event-driven: merge active state axes into the variant
            // set, then fold breakpoint/container overlays, then apply.
            let bits = states.expect("states signal exists when !handles_states_natively").get();
            let mut app = app;
            for axis in bits.active_axes() {
                app = app.with(axis, "on");
            }
            // Turn the active breakpoint/container layers on and resolve
            // once (see `with_active_responsive`). Container width 0: no
            // container-signal source yet (module docs).
            let resolved = resolve_style(&with_active_responsive(app, 0.0));
            // Tracked: a text-size change re-runs this effect, and so does
            // a viewport change when the rules carry viewport units.
            let resolved = viewport_units::resolve(text_scaling::scale_rules(resolved, text_host), vp_host);
            // No default-font fill (see the natively-handled branch
            // above).
            backend_for_effect
                .borrow_mut()
                .apply_style(&node_for_effect, &resolved);
            style_rec.record(&resolved);
        }
    });

    // Teardown probe after the binding effect (see the dynamic path).
    let b = backend.clone();
    let n = node.clone();
    on_teardown(move || {
        b.borrow_mut().on_node_unstyled(&n);
    });

    // Scope-guarded for the same reason as the dynamic-rules path above:
    // the state signal dies with this scope, the backend's native input
    // wiring does not. See `crate::callback_guard`.
    let setter: Rc<dyn Fn(StateBits, bool)> = match states {
        Some(sig) => {
            let alive = crate::callback_guard::ScopeAlive::current();
            #[cfg(feature = "robot")]
            let mirror = interaction_mirror::new_cell();
            let raw: Rc<dyn Fn(StateBits, bool)> = Rc::new(move |bit, on| {
                sig.update(move |bits| if on { bits.with(bit) } else { bits.without(bit) });
                #[cfg(feature = "robot")]
                interaction_mirror::flip(&mirror, bit, on);
            });
            let setter = alive.wrap2(raw);
            #[cfg(feature = "robot")]
            interaction_mirror::park_setter(&setter);
            setter
        }
        None => noop_setter(),
    };
    backend.borrow_mut().attach_states(node, setter.clone());
    setter
}

/// Resolve + apply one sheet application, shared by the mount-time apply
/// and the cohort reapply closure.
///
/// `follow_viewport` is true only for the mount-time apply, which runs
/// under the node's own scope: a responsive sheet then subscribes to the
/// viewport from an effect that scope owns. The cohort re-applies from
/// its driver, which lives for the whole mount; an effect created there
/// would be the driver's, outlive the node, and be one more on every
/// theme swap. The cohort's apply resolves against the current viewport
/// once.
pub(crate) fn apply_sheet<H: StyleServices>(
    backend: &Rc<RefCell<H>>,
    node: &H::Node,
    app: &StyleApplication,
    handles_states_natively: bool,
    ctx: &theme::ThemeCtx,
    style_rec: &style_mirror::Record,
    follow_viewport: bool,
    host: text_scaling::TextHost,
) {
    // Registration fast path (bulk-create hot spot): only pay the
    // sweep/flush prologue when the sheet is genuinely unregistered —
    // 10k identical rows hit this once, not 10k times.
    if !ctx.sheet_is_registered(&app.sheet) {
        theme::ensure_sheet_registered(backend, &app.sheet);
    }
    if handles_states_natively {
        let base = fill_default_text_font(resolve_style(app), ctx.default_text_font());
        let base = text_scaling::fill_text_defaults(base, host);
        let state_overlays = resolve_state_overlays(app);
        let bp_overlays = resolve_breakpoint_overlays(app);
        let cq_overlays = resolve_container_overlays(app);
        backend.borrow_mut().apply_styled_variants(
            node,
            &base,
            &state_overlays,
            &bp_overlays,
            &cq_overlays,
        );
    } else {
        // Not kept for a themed text: the apply seam reads the current one.
        let default_font = if host.themed { None } else { ctx.default_text_font() };
        // Scaled for the OS text size. Tracked where the caller tracks: the
        // responsive effect below re-runs on a text-size change; the
        // untracked mount and cohort applies rely on the cohort driver.
        let resolve_now = move |app: &StyleApplication, font: Option<runtime_shared::FontFamily>| {
            // Container width 0 — see `with_active_responsive`.
            let resolved = fill_default_text_font(resolve_style(&with_active_responsive(app.clone(), 0.0)), font);
            text_scaling::scale_rules(resolved, host)
        };

        let vp = viewport_units::ViewportHost::of(backend);
        // No breakpoint blocks (or a cohort re-apply) — resolve once and
        // subscribe to nothing, keeping the common node off the reactive
        // graph entirely. Untracked: the cohort runs this inside its
        // driver, and a tracked viewport read there would subscribe the
        // driver, re-applying the whole cohort on every breakpoint change
        // on top of each node's own effect.
        let once = if app.sheet.breakpoint_axes().is_empty() || !follow_viewport {
            let resolved = runtime_world::untrack(|| resolve_now(app, default_font.clone()));
            // Rules with viewport units follow the viewport like a
            // responsive sheet does (below); a cohort re-apply resolves
            // them against the current size once.
            if follow_viewport && vp.needs(&resolved) {
                None
            } else {
                Some(viewport_units::resolve_untracked(resolved, vp))
            }
        } else {
            None
        };
        if let Some(resolved) = once {
            backend.borrow_mut().apply_style(node, &resolved);
            style_rec.record(&resolved);
        } else {
            // RESPONSIVE. Backends that handle variants natively (web) never
            // reach this branch — they get every overlay and let `@media` do
            // the switching. Here the winning overlay is BAKED at apply time,
            // so without a subscription the first resolution is permanent:
            // the GTK docs app pinned its sidebar at boot width and would not
            // collapse when the window shrank.
            //
            // The dependency is the PER-WORLD viewport ctx, not
            // `runtime_shared::current_breakpoint()`. The latter is a legacy
            // thread-local-arena signal that a `runtime_world` effect cannot
            // subscribe to at all — reading it here would create an effect
            // that never re-runs, which looks fixed and isn't. Backends feed
            // the ctx via their `forward_viewport` seam.
            let backend = backend.clone();
            let node = node.clone();
            let app = app.clone();
            let style_rec = style_rec.clone();
            effect(move || {
                // Subscribes: `with_active_responsive` reads the bucket, and
                // `viewport_units::resolve` the size when the rules carry
                // viewport units, so this re-runs whenever either changes.
                let resolved = viewport_units::resolve(resolve_now(&app, default_font.clone()), vp);
                backend.borrow_mut().apply_style(&node, &resolved);
                style_rec.record(&resolved);
            });
        }
    }
}

// ===========================================================================
// Overlay resolution — state / breakpoint / container layers.
// ===========================================================================

#[cfg(not(idealyst_premint_only))]
/// The sheet's declared state-overlay axes — the CACHED per-sheet
/// slice (empty for the common no-`state`-block case). Not a
/// `variant_keys()` scan: that allocates the full key list per styled
/// node per fire — measured in the repeat enqueue loop at bulk-create
/// scale.
fn sheet_state_axes(sheet: &Rc<StyleSheet>) -> Vec<(StateBits, String)> {
    let cached = sheet.state_axes();
    if cached.is_empty() {
        return Vec::new();
    }
    cached
        .iter()
        .map(|(bit, axis)| (*bit, axis.clone()))
        .collect()
}

/// One overlay layer's share of the cascade: what `resolve(app + axis)`
/// gives the properties that layer's own block sets
/// ([`StyleSheet::layer_mask`] + [`StyleRules::restrict_to`]).
///
/// CSS backends (web, SSR) layer these as `@media` / `@container` /
/// pseudo-class rules over the base class. They must NOT receive the
/// FULL `resolve(app + axis)`, which re-states every base property: a
/// `.cls:hover` rule (specificity (0,2,0)) put the base `min_height` back
/// over an active `breakpoint sm` arm (CrewForge chips grew from 31px to
/// 44px on hover), and an `md` rule would put it back over `sm`. With only its
/// own properties a layer can't do either, and the values still come
/// from the full merge, so a variant or an override above the layer keeps
/// winning. The precedence is `StyleSheet::resolve`'s:
/// base < breakpoints < containers < author axes < states < compounds.
fn layer_share(app: &StyleApplication, axis: &str) -> Rc<StyleRules> {
    let full = resolve_style(&app.clone().with(axis.to_string(), "on"));
    Rc::new(full.restrict_to(&app.sheet.layer_mask(&app.variants, axis)))
}

/// Each declared state overlay's share ([`layer_share`]): `(bits, rules)`
/// pairs a natively-handling backend emits as pseudo-class CSS. Reads the
/// sheet's cached axis slice — allocation-free when no `state` blocks are
/// declared.
///
/// ORDER IS LOAD-BEARING: the slice is sorted by `StateBits::PRECEDENCE`
/// (hovered < focused < pressed < disabled), and CSS backends emit the
/// rules in this order, so equal-specificity state rules cascade exactly
/// as `StyleSheet::resolve`'s state pass merges them. The "disabled
/// suppresses interaction states" half of the contract is carried by the
/// selectors (`css::state_pseudo`'s `:not([disabled])`), since the browser
/// — not this function — decides which states are live.
pub(crate) fn resolve_state_overlays(app: &StyleApplication) -> Vec<(StateBits, Rc<StyleRules>)> {
    let axes = app.sheet.state_axes();
    if axes.is_empty() {
        return Vec::new();
    }
    axes.iter().map(|(bit, axis)| (*bit, layer_share(app, axis))).collect()
}

/// Breakpoint analog — `(bucket, share)`, ascending by rank (the order the
/// CSS backends stack the `@media` rules in).
fn resolve_breakpoint_overlays(app: &StyleApplication) -> Vec<(Breakpoint, Rc<StyleRules>)> {
    let axes = app.sheet.breakpoint_axes();
    if axes.is_empty() {
        return Vec::new();
    }
    let mut out: Vec<(Breakpoint, Rc<StyleRules>)> =
        axes.iter().map(|(bp, axis)| (*bp, layer_share(app, axis))).collect();
    out.sort_by_key(|(bp, _)| bp.rank());
    out
}

/// Container-query analog — `(min-width threshold px, share)` sorted
/// ascending by threshold.
fn resolve_container_overlays(app: &StyleApplication) -> Vec<(f32, Rc<StyleRules>)> {
    let axes = app.sheet.container_axes();
    if axes.is_empty() {
        return Vec::new();
    }
    let mut out: Vec<(f32, Rc<StyleRules>)> =
        axes.iter().map(|(threshold, axis)| (*threshold, layer_share(app, axis))).collect();
    out.sort_by(|(a, _), (b, _)| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    out
}

/// `app` with every responsive layer active right now turned on: the
/// breakpoints at or below the current viewport bucket, and the container
/// overlays whose threshold is `<=` `container_width`. Resolving the
/// result ONCE is how event-driven (native) backends fold responsive
/// styles: `StyleSheet::resolve` stacks the active layers mobile-first,
/// each adding only what its own block sets.
///
/// Not a merge of each layer's FULL resolution over the last: a full
/// resolution re-states every base property, so an `md` block that set
/// only `padding` would put the base `min_height` back over an active
/// `sm` arm's.
///
/// Reads the PER-WORLD viewport ctx, not `runtime_shared::current_breakpoint()`.
/// The legacy thread-local memo cannot be subscribed to from a world effect
/// (that is the whole reason `ViewportCtx` exists), so resolving against it
/// made the responsive re-apply depend on one value while resolving with
/// another. The ctx seeds from the shared thread-local value at creation,
/// so
/// seams that write `set_viewport_size` before the first build (SSR seed,
/// hydrate attribute, native samples) still classify correctly. The read
/// only happens when the sheet declares a breakpoint block, so a plain
/// node stays off the viewport graph. Container width is 0 while there is
/// no container-width signal (module docs): no container overlay
/// activates, matching a node with no container ancestor.
fn with_active_responsive(app: StyleApplication, container_width: f32) -> StyleApplication {
    let bps = app.sheet.breakpoint_axes();
    let cqs = app.sheet.container_axes();
    if bps.is_empty() && cqs.is_empty() {
        return app;
    }
    let mut on: Vec<String> = Vec::new();
    if !bps.is_empty() {
        let current = crate::viewport::viewport_ctx().breakpoint().get();
        on.extend(bps.iter().filter(|(bp, _)| bp.rank() <= current.rank()).map(|(_, axis)| axis.to_string()));
    }
    on.extend(cqs.iter().filter(|(t, _)| *t <= container_width).map(|(_, axis)| axis.to_string()));
    on.into_iter().fold(app, |app, axis| app.with(axis, "on"))
}

/// Fill an absent `font_family` with the PER-WORLD theme default (clones
/// only when it actually fills).
/// Takes the font by VALUE from the caller's captured `ThemeCtx`
/// (`ctx.default_text_font()`) so hot paths don't pay a world-context
/// `inject` per call.
fn fill_default_text_font(
    rules: Rc<StyleRules>,
    default_font: Option<runtime_shared::FontFamily>,
) -> Rc<StyleRules> {
    if rules.font_family.is_none() {
        if let Some(font) = default_font {
            let mut owned = (*rules).clone();
            owned.font_family = Some(font);
            return Rc::new(owned);
        }
    }
    rules
}

// ===========================================================================
// Tests — breakpoint + container overlay folding.
//
// The fold policy built on the style-engine primitives (`runtime-shared`
// tests `StyleSheet::resolve`'s layer order itself): which layers are
// active at a width, sort-by-rank-not-declaration-order, mobile-first
// cumulative layering, the same-`Rc` fast path when nothing is active,
// zero-width => base, the convergence property the native
// container-query feedback loop depends on, and the per-layer shares the
// CSS backends receive. Nothing else covers those: the scene-parity
// goldens record only the FINAL applied rules for the widths their
// fixtures happen to run at.
// ===========================================================================

#[cfg(test)]
mod overlay_merge_tests {
    use super::*;
    use runtime_shared::accessibility::AccessibilityProps;
    use runtime_scene::Host;
    use runtime_shared::container_query::container_axis_name;
    use runtime_shared::{Breakpoint, Length, StyleSheet, Tokenized, ViewportSize};
    use runtime_world::{collect_owned, World};

    fn px(p: f32) -> Option<Tokenized<Length>> {
        Some(Tokenized::Literal(Length::Px(p)))
    }

    fn width_of(rules: &StyleRules) -> Length {
        *rules
            .width
            .as_ref()
            .expect("width is set in these fixtures")
            .value()
    }

    /// Base `width: 100, height: 10`, `breakpoint md { width: 500 }`,
    /// `breakpoint lg { width: 900 }` — `lg` declared FIRST on purpose,
    /// so a resolver that merely preserved declaration order would fail.
    fn responsive_app() -> StyleApplication {
        let sheet = Rc::new(
            StyleSheet::new(|_vs| StyleRules {
                width: px(100.0),
                height: px(10.0),
                ..Default::default()
            })
            .variant("__bp_lg", "on", |_vs| StyleRules {
                width: px(900.0),
                ..Default::default()
            })
            .variant("__bp_md", "on", |_vs| StyleRules {
                width: px(500.0),
                ..Default::default()
            }),
        );
        StyleApplication::new(sheet)
    }

    fn at_width(world: &World, w: f32) {
        world.enter(|| crate::viewport::viewport_ctx().set(ViewportSize::new(w, 800.0)));
        world.flush();
    }

    #[test]
    fn resolve_breakpoint_overlays_sorts_ascending_and_holds_each_layers_share() {
        let app = responsive_app();
        let overlays = resolve_breakpoint_overlays(&app);
        assert_eq!(overlays.len(), 2, "two breakpoint overlays declared");
        assert_eq!(overlays[0].0, Breakpoint::Md, "sorted by rank, not declaration");
        assert_eq!(overlays[1].0, Breakpoint::Lg);
        assert_eq!(width_of(&overlays[0].1), Length::Px(500.0));
        assert_eq!(width_of(&overlays[1].1), Length::Px(900.0));
        // Only what the layer's own block sets: re-stating the base
        // `height` is what let one layer erase another in CSS.
        assert!(overlays[0].1.height.is_none() && overlays[1].1.height.is_none());
    }

    #[test]
    fn resolve_breakpoint_overlays_empty_without_breakpoint_blocks() {
        let sheet = Rc::new(StyleSheet::new(|_vs| StyleRules {
            width: px(100.0),
            ..Default::default()
        }));
        let app = StyleApplication::new(sheet);
        assert!(resolve_breakpoint_overlays(&app).is_empty());
    }

    #[test]
    fn with_active_responsive_layers_mobile_first_by_viewport_width() {
        let app = responsive_app();
        let base = resolve_style(&app);
        let world = World::new();
        let resolve_at = |w: f32| {
            at_width(&world, w);
            world.enter(|| resolve_style(&with_active_responsive(app.clone(), 0.0)))
        };

        // Below sm: nothing active → base width, and the SAME Rc back
        // (the application is untouched, so the resolution cache hits).
        let r = resolve_at(390.0);
        assert_eq!(width_of(&r), Length::Px(100.0));
        assert!(Rc::ptr_eq(&r, &base), "no active overlay must reuse the base Rc");

        // Md bucket: only md is active (lg is above).
        assert_eq!(width_of(&resolve_at(800.0)), Length::Px(500.0));

        // Lg bucket: md AND lg both active (min-width is cumulative);
        // lg wins the conflicting `width`.
        assert_eq!(width_of(&resolve_at(1100.0)), Length::Px(900.0));
    }

    /// #3861, native half: an arm's nested breakpoint resolves on width
    /// change through the same fold every event-driven backend uses, with
    /// no top-level breakpoint block on the sheet to turn the bucket on.
    #[test]
    fn regression_variant_arm_outranks_every_breakpoint_3861_native_fold() {
        let sheet = Rc::new(
            StyleSheet::new(|_vs| StyleRules { width: px(100.0), ..Default::default() })
                .variant("side", "text_right", |_vs| StyleRules { width: px(200.0), ..Default::default() })
                .variant_breakpoint("side", "text_right", Breakpoint::Lg, |_vs| StyleRules {
                    width: px(900.0),
                    ..Default::default()
                }),
        );
        let app = StyleApplication::new(sheet).with("side", "text_right");
        let world = World::new();
        let resolve_at = |w: f32| {
            at_width(&world, w);
            world.enter(|| resolve_style(&with_active_responsive(app.clone(), 0.0)))
        };
        assert_eq!(width_of(&resolve_at(800.0)), Length::Px(200.0));
        assert_eq!(width_of(&resolve_at(1100.0)), Length::Px(900.0));
        assert_eq!(width_of(&resolve_at(390.0)), Length::Px(200.0), "and back on a narrower window");
    }

    /// Base `width: 100`, `container (min_width: 600) { width: 900 }`,
    /// `container (min_width: 300) { width: 500 }` — larger threshold
    /// declared FIRST, again to prove sorting.
    fn container_app() -> StyleApplication {
        let sheet = Rc::new(
            StyleSheet::new(|_vs| StyleRules {
                width: px(100.0),
                ..Default::default()
            })
            .variant(container_axis_name(600.0), "on", |_vs| StyleRules {
                width: px(900.0),
                ..Default::default()
            })
            .variant(container_axis_name(300.0), "on", |_vs| StyleRules {
                width: px(500.0),
                ..Default::default()
            }),
        );
        StyleApplication::new(sheet)
    }

    #[test]
    fn resolve_container_overlays_sorts_ascending_and_resolves_each() {
        let app = container_app();
        let overlays = resolve_container_overlays(&app);
        assert_eq!(overlays.len(), 2, "two container overlays declared");
        assert_eq!(overlays[0].0, 300.0, "ascending by threshold");
        assert_eq!(overlays[1].0, 600.0);
        assert_eq!(width_of(&overlays[0].1), Length::Px(500.0));
        assert_eq!(width_of(&overlays[1].1), Length::Px(900.0));
    }

    #[test]
    fn resolve_container_overlays_empty_without_container_blocks() {
        let sheet = Rc::new(StyleSheet::new(|_vs| StyleRules {
            width: px(100.0),
            ..Default::default()
        }));
        let app = StyleApplication::new(sheet);
        assert!(resolve_container_overlays(&app).is_empty());
    }

    #[test]
    fn with_active_responsive_layers_mobile_first_by_container_width() {
        let app = container_app();
        let base = resolve_style(&app);
        let at = |w: f32| resolve_style(&with_active_responsive(app.clone(), w));

        let r = at(200.0);
        assert_eq!(width_of(&r), Length::Px(100.0));
        assert!(Rc::ptr_eq(&r, &base), "no active overlay must reuse the base Rc");
        assert_eq!(width_of(&at(450.0)), Length::Px(500.0));
        assert_eq!(width_of(&at(700.0)), Length::Px(900.0));
        // Exactly at a threshold is inclusive (min-width semantics).
        assert_eq!(width_of(&at(300.0)), Length::Px(500.0));
    }

    /// Container width 0 — which is what every non-web backend reports
    /// while there is no container-width signal (module docs) — activates
    /// nothing, so the node renders at its mobile-first base. This is the
    /// assertion that makes the documented gap SAFE rather than merely
    /// stated.
    #[test]
    fn with_active_responsive_zero_container_width_is_base() {
        let app = container_app();
        let base = resolve_style(&app);
        assert!(Rc::ptr_eq(&resolve_style(&with_active_responsive(app, 0.0)), &base));
    }

    /// Convergence: resolving at the SAME width twice yields identical
    /// rules. The native container-query feedback loop depends on it —
    /// after a restyle the container's width is unchanged (inline-size
    /// containment), so re-resolving must produce the same result and the
    /// change-guarded signal must not re-fire. Without this the loop
    /// oscillates forever.
    #[test]
    fn with_active_responsive_is_idempotent_at_fixed_container_width() {
        let app = container_app();
        let a = resolve_style(&with_active_responsive(app.clone(), 700.0));
        let b = resolve_style(&with_active_responsive(app, 700.0));
        assert_eq!(width_of(&a), width_of(&b));
    }

    /// Records what an EVENT-DRIVEN (native) backend is handed.
    #[derive(Default)]
    struct NativeHost {
        applied: Vec<Rc<StyleRules>>,
    }
    impl Host for NativeHost {
        type Node = u32;
        fn insert(&mut self, _p: &mut u32, _c: u32) {}
        fn insert_at(&mut self, _p: &mut u32, _c: u32, _i: usize) {}
        fn remove_child(&mut self, _p: &u32, _c: &u32) {}
        fn clear_children(&mut self, _n: &u32) {}
        fn create_anchor(&mut self) -> u32 {
            0
        }
        fn supports_splice(&self) -> bool {
            true
        }
    }
    impl crate::caps::ViewOps for NativeHost {
        fn create_view(&mut self, _a11y: &AccessibilityProps) -> u32 {
            0
        }
    }
    impl crate::caps::DocumentOps for NativeHost {}
    impl crate::caps::AssetOps for NativeHost {}
    impl crate::caps::AppEnvOps for NativeHost {}
    impl crate::caps::StyleOps for NativeHost {
        fn apply_style(&mut self, _node: &u32, style: &Rc<StyleRules>) {
            self.applied.push(style.clone());
        }
    }

    /// `base { min_height: 44, padding_top: 4 }`, `sm { min_height: 0 }`,
    /// `md { padding_top: 8 }`, and a `state hovered { background }`.
    fn chip_sheet() -> Rc<StyleSheet> {
        Rc::new(
            StyleSheet::new(|_vs| StyleRules {
                min_height: px(44.0),
                padding_top: px(4.0),
                ..Default::default()
            })
            .variant("__bp_sm", "on", |_vs| StyleRules { min_height: px(0.0), ..Default::default() })
            .variant("__bp_md", "on", |_vs| StyleRules { padding_top: px(8.0), ..Default::default() })
            .variant("__state_hovered", "on", |_vs| StyleRules {
                background: Some(Tokenized::Literal(runtime_shared::Color("#333333".into()))),
                ..Default::default()
            }),
        )
    }

    /// Regression (found while fixing CrewForge want_c5b3c05a): at >= 768px
    /// an `md` block that sets only `padding_top` reset the `sm` block's
    /// `min_height: 0` back to the base 44 on every native backend. Each
    /// active breakpoint was resolved in full (`resolve(app + md)` carries
    /// the base `min_height`) and merged over the last. Drives the real
    /// static-sheet path (`attach_style` → `apply_sheet`).
    #[test]
    fn regression_md_breakpoint_erases_sm_arm() {
        let world = World::new();
        let backend = Rc::new(RefCell::new(NativeHost::default()));
        let sheet = chip_sheet();
        at_width(&world, 800.0);
        let ((), _owned) = world.enter(|| {
            collect_owned(|| {
                let _s = attach_style(&backend, &1u32, StyleProp::Sheet(Box::new(StyleApplication::new(sheet.clone()))));
            })
        });
        world.flush();
        let applied = backend.borrow().applied.last().cloned().expect("a style was applied");
        assert_eq!(applied.padding_top, px(8.0), "md's own property applies");
        assert_eq!(applied.min_height, px(0.0), "sm's min_height survives md");
    }

    /// Bug: a hovered DISABLED control kept its hover paint on every
    /// event-driven backend (idea-ui `Select(disabled = true)` showed its
    /// hover border). Drives the real state-signal path: the backend's
    /// `attach_states` setter flips HOVERED, then DISABLED, then DISABLED
    /// off again — the raw hover bit stays set throughout, as a pointer
    /// resting on the control would leave it.
    #[test]
    fn regression_disabled_state_overrides_hovered_on_native() {
        let world = World::new();
        let backend = Rc::new(RefCell::new(NativeHost::default()));
        let hover_bg = || Some(Tokenized::Literal(runtime_shared::Color("#333333".into())));
        let sheet = Rc::new(
            StyleSheet::new(|_vs| StyleRules::default())
                .variant("__state_hovered", "on", move |_vs| StyleRules {
                    background: hover_bg(),
                    ..Default::default()
                })
                .variant("__state_disabled", "on", |_vs| StyleRules {
                    opacity: Some(Tokenized::Literal(0.5)),
                    ..Default::default()
                }),
        );
        let (setter, _owned) = world.enter(|| {
            collect_owned(|| {
                attach_style(&backend, &1u32, StyleProp::Sheet(Box::new(StyleApplication::new(sheet.clone()))))
            })
        });
        world.flush();
        let last = |b: &Rc<RefCell<NativeHost>>| b.borrow().applied.last().cloned().expect("a style was applied");

        world.enter(|| setter(StateBits::HOVERED, true));
        world.flush();
        assert_eq!(last(&backend).background, hover_bg(), "control: hover paints");

        world.enter(|| setter(StateBits::DISABLED, true));
        world.flush();
        let disabled = last(&backend);
        assert_eq!(disabled.background, None, "a disabled control shows no hover paint");
        assert_eq!(disabled.opacity, Some(Tokenized::Literal(0.5)), "the disabled dim applies");

        world.enter(|| setter(StateBits::DISABLED, false));
        world.flush();
        assert_eq!(
            last(&backend).background,
            hover_bg(),
            "re-enabled under a resting pointer, the hover comes straight back"
        );
    }

    /// CrewForge want_c5b3c05a, the half the CSS backends see: the state
    /// overlay they turn into `.cls:hover` (specificity (0,2,0)) carried
    /// the FULL resolution, base `min_height: 44` included, so a hovered
    /// chip lost its active `breakpoint sm { min_height: 0 }`. Each overlay
    /// must carry only what its own block sets.
    #[test]
    fn regression_state_overlay_erases_breakpoint_arm() {
        let app = StyleApplication::new(chip_sheet());
        let states = resolve_state_overlays(&app);
        let hover = &states.iter().find(|(b, _)| *b == StateBits::HOVERED).expect("hover overlay").1;
        assert!(hover.background.is_some(), "the state's own property is there");
        assert_eq!(hover.min_height, None, "the state must not re-state the base min_height");
        let bps = resolve_breakpoint_overlays(&app);
        assert_eq!(bps[0].1.min_height, px(0.0));
        assert_eq!(bps[1].1.min_height, None, "md must not re-state the base min_height over sm");
    }
}

// ===========================================================================
// Tests — the SignalClass JS fast path (the fallback path is covered by
// the scene-parity goldens; recorders report no JS-binding support).
// ===========================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use runtime_shared::accessibility::AccessibilityProps;
    use runtime_scene::Host;
    use runtime_world::{collect_owned, World};

    /// Minimal StyleServices host recording the JS-binding surface.
    #[derive(Default)]
    struct JsHost {
        registered: Vec<(u64, Vec<u32>, Vec<String>)>,
        released: Vec<u32>,
        notified: Vec<(u64, u32)>,
        minted: usize,
        next_binding: u32,
        /// `(state overlays, breakpoint overlays)` per
        /// `apply_styled_variants` call — the layered per-node path.
        layered: Vec<(usize, usize)>,
    }

    impl Host for JsHost {
        type Node = u32;
        fn insert(&mut self, _p: &mut u32, _c: u32) {}
        fn insert_at(&mut self, _p: &mut u32, _c: u32, _i: usize) {}
        fn remove_child(&mut self, _p: &u32, _c: &u32) {}
        fn clear_children(&mut self, _n: &u32) {}
        fn create_anchor(&mut self) -> u32 {
            0
        }
        fn supports_splice(&self) -> bool {
            true
        }
    }
    impl crate::caps::ViewOps for JsHost {
        fn create_view(&mut self, _a11y: &AccessibilityProps) -> u32 {
            0
        }
    }
    impl crate::caps::DocumentOps for JsHost {}
    impl crate::caps::AssetOps for JsHost {}
    impl crate::caps::AppEnvOps for JsHost {}
    impl crate::caps::StyleOps for JsHost {
        fn apply_style(&mut self, _node: &u32, _style: &Rc<StyleRules>) {}
        fn supports_js_class_bindings(&self) -> bool {
            true
        }
        // Web's shape: layers arrive declaratively.
        fn handles_states_natively(&self) -> bool {
            true
        }
        fn apply_styled_variants(
            &mut self,
            _node: &u32,
            _base: &Rc<StyleRules>,
            state_overlays: &[(StateBits, Rc<StyleRules>)],
            breakpoint_overlays: &[(Breakpoint, Rc<StyleRules>)],
            _container_overlays: &[(f32, Rc<StyleRules>)],
        ) {
            self.layered.push((state_overlays.len(), breakpoint_overlays.len()));
        }
        fn mint_class_for_app(&mut self, _app: &StyleApplication) -> Option<String> {
            self.minted += 1;
            Some(format!("iy-test-{}", self.minted))
        }
        fn register_reactive_class_binding(
            &mut self,
            _node: &u32,
            signal_id: u64,
            values: &[u32],
            classes: &[&str],
            _value_reader: Rc<dyn Fn() -> u32>,
        ) -> u32 {
            self.registered.push((
                signal_id,
                values.to_vec(),
                classes.iter().map(|s| s.to_string()).collect(),
            ));
            self.next_binding += 1;
            self.next_binding
        }
        fn release_reactive_class_binding(&mut self, binding_id: u32) {
            self.released.push(binding_id);
        }
        fn notify_signal_value_js(&mut self, signal_id: u64, value: u32) {
            self.notified.push((signal_id, value));
        }
    }

    fn test_app(v: u32) -> StyleApplication {
        // One cached sheet for the whole test module (mirrors
        // `stylesheet!` output); per-value apps differ by override.
        fn sheet() -> Rc<StyleSheet> {
            static KEY: u8 = 0;
            runtime_shared::cached_stylesheet(&KEY as *const u8 as usize, || {
                Rc::new(StyleSheet::r#static(StyleRules::default()))
            })
        }
        let mut rules = StyleRules::default();
        rules.opacity = Some(runtime_shared::Tokenized::Literal(if v == 0 { 0.25 } else { 0.75 }));
        StyleApplication::new(sheet()).with_overrides(rules)
    }

    /// The named bench-gate risk: a shared signal driving N
    /// signal-class nodes must fan out through ONE per-signal notifier
    /// (one `notify_signal_value_js` per commit), not N per-node
    /// effects. Also proves: per-value classes minted per node,
    /// binding registered with the signal's raw id, seeding first-run
    /// notify BEFORE registration, release on teardown, and notifier
    /// dedup across nodes.
    #[test]
    fn signal_class_js_fast_path_single_notifier_fan_out() {
        let world = World::new();
        let backend = Rc::new(RefCell::new(JsHost::default()));
        let (sig, owned) = world.enter(|| {
            let sig = runtime_world::signal(0u32);
            let ((), owned) = collect_owned(|| {
                for node in 0..3u32 {
                    let StyleProp::SignalClass(spec) =
                        signal_class(sig, &[0, 1], test_app)
                    else {
                        panic!("signal_class builds a SignalClass prop")
                    };
                    let _setter = attach_style(&backend, &node, StyleProp::SignalClass(spec));
                }
            });
            (sig, owned)
        });

        {
            let b = backend.borrow();
            assert_eq!(b.registered.len(), 3, "one binding per node");
            assert_eq!(b.minted, 6, "two classes minted per node");
            for (sid, values, classes) in &b.registered {
                assert_eq!(*sid, sig.raw_id());
                assert_eq!(values, &vec![0, 1]);
                assert_eq!(classes.len(), 2);
            }
            // Seeding: the notifier's creation run shipped the initial
            // value ONCE (deduped across the three nodes), before any
            // registration could rely on it.
            assert_eq!(b.notified, vec![(sig.raw_id(), 0)]);
        }

        // One commit → exactly ONE notify, regardless of node count.
        world.enter(|| sig.set(1));
        world.flush();
        assert_eq!(
            backend.borrow().notified.last(),
            Some(&(sig.raw_id(), 1)),
            "commit shipped the new value"
        );
        assert_eq!(
            backend.borrow().notified.len(),
            2,
            "shared-signal fan-out is ONE notify per commit, not per node"
        );

        // Teardown releases every binding.
        drop(owned);
        let released = backend.borrow().released.clone();
        assert_eq!(released.len(), 3, "each node's binding released");
    }

    /// Regression (CrewForge want_c5b3c05a, `signal_class` half): the JS
    /// fast path minted one flat class per value from `resolve(app)`, so a
    /// sheet's `breakpoint` and `state` blocks never reached the backend —
    /// on web the chip kept the base `min_height: 44` with
    /// `breakpoint sm { min_height: 0 }` active. A layered sheet must take
    /// the per-node path, which hands the backend every layer, and follow
    /// the signal there.
    #[test]
    fn regression_signal_class_over_layered_sheet_keeps_its_layers() {
        fn layered_app(v: u32) -> StyleApplication {
            fn sheet() -> Rc<StyleSheet> {
                static KEY: u8 = 0;
                runtime_shared::cached_stylesheet(&KEY as *const u8 as usize, || {
                    let px = |v: f32| Some(runtime_shared::Tokenized::Literal(runtime_shared::Length::Px(v)));
                    Rc::new(
                        StyleSheet::new(move |_| StyleRules { min_height: px(44.0), ..Default::default() })
                            .variant("__bp_sm", "on", move |_| StyleRules { min_height: px(0.0), ..Default::default() })
                            .variant("__state_hovered", "on", |_| StyleRules {
                                opacity: Some(runtime_shared::Tokenized::Literal(0.8)),
                                ..Default::default()
                            })
                            .variant("selected", "off", |_| StyleRules::default())
                            .variant("selected", "on", |_| StyleRules {
                                opacity: Some(runtime_shared::Tokenized::Literal(0.9)),
                                ..Default::default()
                            }),
                    )
                })
            }
            StyleApplication::new(sheet()).with("selected", if v == 1 { "on" } else { "off" })
        }

        let world = World::new();
        let backend = Rc::new(RefCell::new(JsHost::default()));
        let (sig, _owned) = world.enter(|| {
            let sig = runtime_world::signal(0u32);
            let ((), owned) = collect_owned(|| {
                let _setter = attach_style(&backend, &0u32, signal_class(sig, &[0, 1], layered_app));
            });
            (sig, owned)
        });
        {
            let b = backend.borrow();
            assert_eq!(b.minted, 0, "no flat per-value class for a layered sheet");
            assert!(b.registered.is_empty(), "no JS class binding for a layered sheet");
            assert_eq!(b.layered, vec![(1, 1)], "the hovered state and the sm breakpoint reach the backend");
        }

        world.enter(|| sig.set(1));
        world.flush();
        assert_eq!(
            backend.borrow().layered,
            vec![(1, 1), (1, 1)],
            "the flip re-applies with both layers still present"
        );
    }

    /// The class path holds the shared notifier by lease too: once every
    /// class binding to a signal is torn down its notifier is freed
    /// (living on would ship commits for bindings that no longer exist
    /// and outlive signals owned by the unmounted scope), and the next
    /// binding installs and seeds a fresh one.
    #[test]
    fn signal_class_notifier_is_freed_with_its_last_binding() {
        let world = World::new();
        let backend = Rc::new(RefCell::new(JsHost::default()));
        let bind = |sig| {
            let ((), owned) = collect_owned(|| {
                let StyleProp::SignalClass(spec) = signal_class(sig, &[0, 1], test_app) else {
                    panic!("signal_class builds a SignalClass prop")
                };
                let _setter = attach_style(&backend, &0u32, StyleProp::SignalClass(spec));
            });
            owned
        };
        let (sig, owned) = world.enter(|| {
            let sig = runtime_world::signal(0u32);
            (sig, bind(sig))
        });
        assert_eq!(backend.borrow().notified, vec![(sig.raw_id(), 0)]);

        drop(owned);
        world.enter(|| sig.set(1));
        world.flush();
        assert_eq!(backend.borrow().notified.len(), 1, "no binding left: nothing ships");

        let _again = world.enter(|| bind(sig));
        assert_eq!(backend.borrow().notified.last(), Some(&(sig.raw_id(), 1)), "a new binding re-seeds");
    }

    /// Host capturing the rules each apply path actually ships, so a
    /// test can compare the STATIC (`apply_style`) and DYNAMIC
    /// (`apply_styled_variants`) branches of the same sheet.
    /// `handles_states_natively` = true selects the dynamic branch that
    /// web/SSR take.
    /// Both paths land in `apply_styled_variants` on a native-states
    /// backend — the ONLY difference is the default-font fold — so
    /// applications are keyed by node id, not by method.
    #[derive(Default)]
    struct FontHost {
        applied: Vec<(u32, Rc<StyleRules>)>,
        /// Classes currently stamped, in attach order (the preminted
        /// diversion's surface). `&self` methods, hence the RefCell.
        classes: RefCell<Vec<String>>,
        /// Inline-layer applications, in order (the preminted paths'
        /// out-of-band surface for `with_inline` values).
        inlined: Vec<(u32, Rc<StyleRules>)>,
    }
    impl Host for FontHost {
        type Node = u32;
        fn insert(&mut self, _p: &mut u32, _c: u32) {}
        fn insert_at(&mut self, _p: &mut u32, _c: u32, _i: usize) {}
        fn remove_child(&mut self, _p: &u32, _c: &u32) {}
        fn clear_children(&mut self, _n: &u32) {}
        fn create_anchor(&mut self) -> u32 {
            0
        }
        fn supports_splice(&self) -> bool {
            true
        }
    }
    impl crate::caps::ViewOps for FontHost {
        fn create_view(&mut self, _a11y: &AccessibilityProps) -> u32 {
            0
        }
    }
    impl crate::caps::DocumentOps for FontHost {
        fn attach_html_class(&self, _node: &u32, class: &str) {
            self.classes.borrow_mut().push(class.to_string());
        }
        fn detach_html_class(&self, _node: &u32, class: &str) {
            self.classes.borrow_mut().retain(|c| c != class);
        }
    }
    impl crate::caps::AssetOps for FontHost {}
    impl crate::caps::AppEnvOps for FontHost {}
    impl crate::caps::StyleOps for FontHost {
        fn supports_preminted_styles(&self) -> bool {
            true
        }
        fn apply_style(&mut self, node: &u32, style: &Rc<StyleRules>) {
            self.applied.push((*node, style.clone()));
        }
        fn apply_inline_style(&mut self, node: &u32, style: &Rc<StyleRules>) {
            self.inlined.push((*node, style.clone()));
        }
        fn handles_states_natively(&self) -> bool {
            true
        }
        fn apply_styled_variants(
            &mut self,
            node: &u32,
            base: &Rc<StyleRules>,
            _s: &[(runtime_shared::StateBits, Rc<StyleRules>)],
            _b: &[(Breakpoint, Rc<StyleRules>)],
            _c: &[(f32, Rc<StyleRules>)],
        ) {
            self.applied.push((*node, base.clone()));
        }
    }

    /// The two apply paths treat the theme default font ASYMMETRICALLY,
    /// and that asymmetry is deliberate:
    ///
    /// - STATIC (`apply_sheet`) FOLDS the theme font into the node's own
    ///   resolved rules via `fill_default_text_font`.
    /// - DYNAMIC does NOT. Folding there would change the minted class
    ///   hash for every reactive-styled node and break SSR/live
    ///   class-name parity.
    ///
    /// This test pins the non-fold so nobody "fixes" the asymmetry by
    /// folding on both paths. The consequence — that a reactive node has
    /// NO font-family of its own and must inherit one — is what makes
    /// the document-root `font-family` declaration in
    /// `apply_default_text_font` load-bearing rather than decorative.
    /// Without it those nodes inherit past the root into the browser's
    /// serif fallback. See
    /// `regression_reactive_styled_node_inherits_theme_font`
    /// (backend-ssr) for the other half of the contract.
    #[test]
    fn dynamic_sheet_path_does_not_fold_default_font() {
        let world = World::new();
        let backend = Rc::new(RefCell::new(FontHost::default()));
        // A CLOSURE sheet, deliberately: `r#static` now auto-premints by
        // content, and a preminting sheet takes the class diversion under
        // the premint cfg — this test pins the LIVE ENGINE's font
        // asymmetry, so its fixture must be one the engine resolves.
        let sheet = Rc::new(StyleSheet::new(|_vs: &runtime_shared::VariantSet| {
            StyleRules::default()
        }));
        let theme_font = runtime_shared::FontFamily::System("Test Sans".into());

        world.enter(|| {
            crate::theme::set_default_text_font(Some(theme_font.clone()));
            let ((), _owned) = collect_owned(|| {
                // Static application of the sheet.
                let _s = attach_style(
                    &backend,
                    &1u32,
                    StyleProp::Sheet(Box::new(StyleApplication::new(sheet.clone()))),
                );
                // The SAME sheet, applied reactively.
                let sheet_dyn = sheet.clone();
                let _d = attach_style(
                    &backend,
                    &2u32,
                    StyleProp::SheetDynamic(Box::new(move || {
                        StyleApplication::new(sheet_dyn.clone())
                    })),
                );
            });
        });
        world.flush();

        let b = backend.borrow();
        let font_for = |node: u32| {
            b.applied
                .iter()
                .rev()
                .find(|(n, _)| *n == node)
                .unwrap_or_else(|| panic!("node {node} never had a style applied"))
                .1
                .font_family
                .clone()
        };
        let static_font = font_for(1);
        let dynamic_font = font_for(2);

        assert_eq!(
            static_font,
            Some(theme_font),
            "the static path folds the theme default into the node's own rules"
        );
        assert_eq!(
            dynamic_font, None,
            "the dynamic path must NOT fold the default font — folding changes \
             the minted class hash and breaks SSR/live class-name parity. These \
             nodes get the font by INHERITANCE from the document root instead \
             (see apply_default_text_font)."
        );
    }

    /// A sheet shaped like idea-theme's runtime-assembled component
    /// sheets: premintable, one discrete axis with a declared default.
    #[cfg(idealyst_premint)]
    fn premintable_sheet() -> Rc<StyleSheet> {
        use runtime_shared::VariantSet;
        StyleSheet::new(|_vs: &VariantSet| StyleRules::default())
            .variant("kind", "a", |_vs| StyleRules::default())
            .variant("kind", "b", |_vs| StyleRules::default())
            .variant_default("kind", "a")
            .premint_as("test.reactive.premint.v1")
    }

    /// The MINTED-CLASS GUARD at the conversion site: a preminting
    /// application whose base class is ABSENT from the installed minted
    /// set must not divert — the shipped CSS has no rule for it (the
    /// sheet was constructed on a path the dump's crawl never reached),
    /// so it falls back to `StyleProp::Sheet` and the live engine. With
    /// the class present, or with no set installed (native, tests, a
    /// failed asset load), the diversion proceeds as before.
    #[cfg(idealyst_premint)]
    #[test]
    fn regression_unminted_class_falls_back_to_the_engine() {
        let sheet = premintable_sheet();
        let base = sheet.premint_class().expect("sheet premints").to_string();

        assert!(
            matches!(
                StyleApplication::new(sheet.clone()).into_style_prop(),
                StyleProp::Preminted { .. }
            ),
            "disarmed guard: the conversion premints"
        );

        runtime_shared::install_minted_classes(["iy-notthisone".to_string()]);
        assert!(
            matches!(
                StyleApplication::new(sheet.clone()).into_style_prop(),
                StyleProp::Sheet(_)
            ),
            "armed set without the class: the conversion falls back to the engine"
        );

        runtime_shared::install_minted_classes([base]);
        assert!(
            matches!(
                StyleApplication::new(sheet).into_style_prop(),
                StyleProp::Preminted { .. }
            ),
            "armed set with the class: the conversion premints again"
        );
    }

    /// The reactive premint diversion must apply the application's
    /// INLINE layer alongside the stamped classes — and CLEAR it when a
    /// later evaluation carries none. Regression: dropping the layer
    /// entirely made `Grid` render as a flex column in premint
    /// builds (its `display:grid` + track list ride `with_inline`, and
    /// the component always styles via a closure, so every Grid took
    /// this path).
    #[cfg(idealyst_premint)]
    #[test]
    fn regression_reactive_premint_diversion_applies_inline_layer() {
        let world = World::new();
        let backend = Rc::new(RefCell::new(FontHost::default()));
        let sheet = premintable_sheet();

        let with_inline = world.enter(|| runtime_world::signal(true));
        let _owned = world.enter(|| {
            let sheet = sheet.clone();
            let ((), owned) = collect_owned(|| {
                let sheet = sheet.clone();
                let _s = attach_style(
                    &backend,
                    &7u32,
                    StyleProp::SheetDynamic(Box::new(move || {
                        let app = StyleApplication::new(sheet.clone());
                        if with_inline.get() {
                            app.with_inline(StyleRules {
                                flex_grow: Some(runtime_shared::Tokenized::Literal(1.0)),
                                ..Default::default()
                            })
                        } else {
                            app
                        }
                    })),
                );
            });
            owned
        });

        {
            let b = backend.borrow();
            let (_, rules) = b.inlined.last().expect(
                "the diversion must apply the inline layer alongside the classes",
            );
            assert_eq!(
                rules.flex_grow,
                Some(runtime_shared::Tokenized::Literal(1.0)),
                "the inline rules reach the backend out-of-band"
            );
            assert!(b.applied.is_empty(), "the live engine is never touched");
        }

        // An evaluation WITHOUT the layer must clear the stale inline
        // style (empty rules), not leave it behind.
        world.enter(|| with_inline.set(false));
        world.flush();
        let b = backend.borrow();
        let (_, rules) = b.inlined.last().expect("the clearing application");
        assert_eq!(
            **rules,
            StyleRules::default(),
            "a no-inline evaluation clears the previous inline layer"
        );
        assert!(b.applied.is_empty(), "still no engine involvement");
    }

    /// A REACTIVE application over a premintable sheet must swap CLASSES,
    /// never reach the live style engine.
    ///
    /// idea-theme's component sheets are assembled at runtime, so they
    /// have no macro expansion site and cannot be lowered to
    /// `PremintedDynamic` by the `stylesheet!` builder — they arrive here
    /// as a `Fn() -> StyleApplication`. Before the diversion every one of
    /// them fell through to the live engine, which is what kept the
    /// engine linked into a `--premint` build even when every arm of
    /// every axis already had build-time CSS.
    ///
    /// Both halves matter: classes are stamped AND `apply_style` /
    /// `apply_styled_variants` are never called, because reaching the
    /// engine at all is the cost this exists to avoid.
    #[cfg(idealyst_premint)]
    #[test]
    fn reactive_premintable_sheet_swaps_classes_without_touching_the_engine() {
        let world = World::new();
        let backend = Rc::new(RefCell::new(FontHost::default()));
        let sheet = premintable_sheet();
        let base = sheet.premint_class().expect("sheet premints").to_string();

        let kind = world.enter(|| runtime_world::signal(0u32));
        let _owned = world.enter(|| {
            let sheet = sheet.clone();
            let ((), owned) = collect_owned(|| {
                let sheet = sheet.clone();
                let _s = attach_style(
                    &backend,
                    &1u32,
                    StyleProp::SheetDynamic(Box::new(move || {
                        let arm = if kind.get() == 0 { "a" } else { "b" };
                        StyleApplication::new(sheet.clone()).with("kind", arm)
                    })),
                );
            });
            owned
        });

        // Order-insensitive: the swap logic detaches/attaches diffs, so
        // list POSITION varies across flips — and class order is
        // meaningless to CSS anyway (specificity + source order decide).
        let sorted = |v: &RefCell<Vec<String>>| {
            let mut c = v.borrow().clone();
            c.sort();
            c
        };
        let inherit = runtime_shared::PREMINT_FONT_INHERIT_CLASS.to_string();
        let mut expect_a = vec![base.clone(), format!("{base}-kind-a"), inherit.clone()];
        expect_a.sort();
        assert_eq!(
            sorted(&backend.borrow().classes),
            expect_a,
            "the reactive application stamped its preminted class list plus \
             the font-inherit re-rank (reactive = inherit, never the \
             theme-default hook)"
        );
        assert!(
            backend.borrow().applied.is_empty(),
            "the live style engine must not be reached for a premintable \
             reactive application — that is the whole point of the diversion"
        );

        // A variant flip is a class SWAP: the outgoing arm comes off, the
        // incoming arm goes on, and the base class stays put.
        world.enter(|| kind.set(1));
        world.flush();
        let mut expect_b = vec![base.clone(), format!("{base}-kind-b"), inherit];
        expect_b.sort();
        assert_eq!(
            sorted(&backend.borrow().classes),
            expect_b,
            "a variant flip swaps the arm class and keeps the base"
        );
        assert!(
            backend.borrow().applied.is_empty(),
            "the flip must not reach the engine either"
        );
    }

    /// The diversion decides PER EVALUATION, not once at attach. A
    /// closure that returns an override-carrying application — which no
    /// class list can express — must fall through to the live engine, and
    /// must first take off any classes an earlier premintable fire
    /// stamped, or they keep applying underneath the engine's style.
    #[cfg(idealyst_premint)]
    #[test]
    fn reactive_application_that_stops_preminting_falls_back_and_unstamps() {
        let world = World::new();
        let backend = Rc::new(RefCell::new(FontHost::default()));
        let sheet = premintable_sheet();
        let base = sheet.premint_class().expect("sheet premints").to_string();

        // 0 → premintable; 1 → carries overrides, so it cannot premint.
        let mode = world.enter(|| runtime_world::signal(0u32));
        let _owned = world.enter(|| {
            let sheet = sheet.clone();
            let ((), owned) = collect_owned(|| {
                let sheet = sheet.clone();
                let _s = attach_style(
                    &backend,
                    &1u32,
                    StyleProp::SheetDynamic(Box::new(move || {
                        let app = StyleApplication::new(sheet.clone());
                        if mode.get() == 0 {
                            app
                        } else {
                            app.with_overrides(StyleRules {
                                opacity: Some(runtime_shared::Tokenized::Literal(0.5)),
                                ..Default::default()
                            })
                        }
                    })),
                );
            });
            owned
        });

        assert!(!backend.borrow().classes.borrow().is_empty(), "premintable first fire stamped");
        assert!(backend.borrow().applied.is_empty(), "…and skipped the engine");

        world.enter(|| mode.set(1));
        world.flush();

        assert!(
            backend.borrow().classes.borrow().is_empty(),
            "classes from the premintable fire must come OFF when the \
             application stops preminting — otherwise they keep applying \
             underneath the engine-minted style"
        );
        assert!(
            !backend.borrow().applied.is_empty(),
            "the non-premintable evaluation falls through to the live engine"
        );
        let _ = base;
    }

    /// A spec whose `compute` was wrapped after construction (the
    /// navigator's `fold_style_overrides` shape) must NOT take the JS
    /// fast path — the pre-built apps table no longer reflects the
    /// rendered style, and minting it would drop the folded overrides.
    #[test]
    fn regression_folded_signal_class_skips_js_fast_path() {
        let world = World::new();
        let backend = Rc::new(RefCell::new(JsHost::default()));
        world.enter(|| {
            let sig = runtime_world::signal(0u32);
            let StyleProp::SignalClass(mut spec) = signal_class(sig, &[0, 1], test_app)
            else {
                panic!("signal_class builds a SignalClass prop")
            };
            // Wrap compute the way handlers/navigator.rs does.
            let inner = spec.compute.clone();
            spec.compute = Rc::new(move || inner());
            let ((), _owned) = collect_owned(|| {
                let node = 7u32;
                let _setter = attach_style(&backend, &node, StyleProp::SignalClass(spec));
            });
            assert!(
                backend.borrow().registered.is_empty(),
                "folded spec must take the per-node-effect fallback, not the JS binding"
            );
        });
    }

    /// An optional style passes through as its inner form, and `None` is
    /// the empty rule set (what `DragRegion(style = Some(rules))` relies on).
    #[test]
    fn an_optional_style_is_its_inner_style_or_the_empty_rules() {
        let rules = StyleRules { opacity: Some(0.5.into()), ..StyleRules::default() };
        match Some(rules).into_style_prop() {
            StyleProp::Static(r) => assert!(r.opacity.is_some()),
            _ => panic!("Some(rules) is a static style"),
        }
        match None::<StyleRules>.into_style_prop() {
            StyleProp::Static(r) => assert!(r.opacity.is_none()),
            _ => panic!("None is the empty static style"),
        }
    }
}

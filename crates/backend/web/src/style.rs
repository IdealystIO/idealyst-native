//! CSS conversion + shared stylesheet management for `WebBackend`.
//!
//! Two responsibilities:
//!
//! 1. **Value → CSS string converters.** Each framework enum
//!    (`FlexDirection`, `AlignItems`, …) has a tiny `fn _css(v) ->
//!    &'static str` that maps it to the matching CSS keyword. The
//!    top-level [`rules_to_css`] walks every `StyleRules` field and
//!    produces a CSS body suitable for a single class.
//!
//! 2. **Stylesheet rule index bookkeeping.** Rules are inserted into
//!    the shared `<style>` element via `insert_rule`; the returned
//!    index lets us delete them later. CSSOM shifts every existing
//!    index when one is inserted/deleted, so we maintain in-process
//!    mirrors (`pregen`, `dynamic` maps on `WebBackend`) and shift
//!    them in lockstep.

use crate::phase_timer::PhaseTimer;
use crate::{DynamicPtrEntry, DynamicRule, DynamicSlot, PregenEntry, WebBackend};
use runtime_shared::{Easing, StyleRules};
// CSS conversion lives in the shared, platform-neutral `css` crate so
// the web backend and the SSR backend emit byte-identical declarations.
use css::{hash_class_name, rules_to_css};
use web_glue::JsCast;

/// Is this the text primitive's node? Detected by tag: the text
/// primitive renders a `<span>`, and `apply_style` targets no other
/// `<span>` — button labels and spinner internals are created inside
/// their primitive and aren't style-attached by the scene. Consulted
/// ONLY when a `shadow` is present (see the callers), so the common
/// no-shadow path never pays this FFI, and the sole ambiguity — an
/// author putting a `shadow` directly on an `ActivityIndicator` (also a
/// styled span) — would get `text-shadow` instead of `box-shadow`, a
/// nonsensical combination we accept over threading a per-node text flag
/// through the perf-critical batched-text creation path.
fn is_text_span(node: &web_glue::dom::Node) -> bool {
    node.node_name().eq_ignore_ascii_case("span")
}

/// Map a framework [`Easing`] to its CSS `transition-timing-function`
/// keyword. Shared by the transition, presence, and icon-animation
/// paths so they can't drift.
///
/// `CubicBezier` has no `&'static str` form yet — it falls back to the
/// nearest stock keyword. (When custom cubic-beziers are needed, return
/// a `String` here and have callers own it.)
pub(crate) fn easing_to_css(e: Easing) -> &'static str {
    match e {
        Easing::Linear => "linear",
        Easing::Ease => "ease",
        Easing::EaseIn => "ease-in",
        Easing::EaseOut => "ease-out",
        Easing::EaseInOut => "ease-in-out",
        Easing::CubicBezier(_, _, _, _) => "ease",
    }
}

/// An always-parseable, inert rule used to backfill a CSSOM slot when the
/// real rule is rejected by the engine (see [`insert_rule_or_placeholder`]).
/// It targets a class no element ever carries, so it matches nothing.
const REJECTED_RULE_PLACEHOLDER: &str = ".__idl-rejected-rule{}";

/// What a retired rule group's slots hold until they are recycled (see
/// `WebBackend::retire_dynamic_rule`). Matches no element, so a
/// partly recycled group can never leave live overlays behind.
const RETIRED_RULE_PLACEHOLDER: &str = ".__idl-retired-rule{}";

/// Insert `rule` into `sheet` at `idx`, returning the index it landed at —
/// **without ever panicking on a browser rejection**.
///
/// `CSSStyleSheet.insertRule()` is specified to THROW a `SyntaxError` when
/// the engine can't parse the rule (most commonly a vendor-prefixed
/// selector like `::-webkit-scrollbar*` that Gecko doesn't recognize).
/// A `<style>`/`<link>` stylesheet silently *drops* such rules; the CSSOM
/// `insertRule` API rejects instead. An `.expect(...)` on that fallible
/// call would, under `panic = abort`, let a single browser-disliked rule
/// abort the entire WASM module before first paint — the Firefox
/// white-screen this guards against. A UI framework must treat unknown CSS
/// the way browsers do: inert, not fatal.
///
/// On rejection we insert [`REJECTED_RULE_PLACEHOLDER`] at the same index
/// so the slot stays physically occupied. Every absolute CSSOM index the
/// backend tracks (`pregen`, `dynamic`, `free_rule_indices`,
/// `app_bg_rule_index`, …) therefore stays valid — dropping the rule
/// outright would shift them all and corrupt the bookkeeping. We log the
/// first rejection so the portability slip is diagnosable, then stay quiet
/// (these rules re-insert on every theme re-apply; one warning is enough).
/// Format a `.class { body }` rule string. Manual concatenation to
/// avoid the `format!` machinery, which monomorphizes a path through
/// `Display` and pulls more code into the binary than this simple
/// join needs.
fn class_rule(class_name: &str, body: &str) -> String {
    let mut rule = String::with_capacity(class_name.len() + body.len() + 6);
    rule.push('.');
    rule.push_str(class_name);
    rule.push_str(" { ");
    rule.push_str(body);
    rule.push_str(" }");
    rule
}

fn insert_rule_or_placeholder(sheet: &web_glue::dom::CssStyleSheet, rule: &str, idx: u32) -> u32 {
    match sheet.insert_rule_with_index(rule, idx) {
        Ok(new_idx) => new_idx,
        Err(_) => {
            warn_rejected_rule_once(rule);
            // The placeholder is trivially valid, so this insert won't
            // itself reject; `unwrap_or(idx)` is a belt-and-suspenders
            // last resort that can't realistically fire.
            sheet
                .insert_rule_with_index(REJECTED_RULE_PLACEHOLDER, idx)
                .unwrap_or(idx)
        }
    }
}

/// Warn (once per thread) that the browser rejected a generated CSS rule.
/// Deduped because rejected rules re-insert on every theme re-apply and we
/// don't want to spam DevTools on each light/dark toggle.
fn warn_rejected_rule_once(rule: &str) {
    thread_local! {
        static WARNED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }
    WARNED.with(|w| {
        if !w.replace(true) {
            web_glue::dom::console::warn_1(
                &format!(
                    "idealyst: browser rejected a generated CSS rule; \
                     skipping it (further rejections silenced). \
                     First rejected rule: {rule}"
                )
                .into(),
            );
        }
    });
}

// ---------------------------------------------------------------------------
// Stylesheet rule-index management — split out of `impl WebBackend`.
// ---------------------------------------------------------------------------

impl WebBackend {
    /// Lazily creates the shared `<style>` element in document.head.
    ///
    /// On first creation we seed it with a UA-baseline reset for
    /// `<button>` — strips the browser's default outset border, gray
    /// background, and inherited-font override. The reset is scoped
    /// with `:where(button)`, which CSS gives a specificity of zero.
    /// Any author class rule the framework attaches via `apply_style`
    /// (specificity 0,1,0) wins automatically, so authors that want
    /// to put a border back on a Button just declare `border_width:
    /// 1.0` in their stylesheet and it works.
    ///
    /// Without this reset, the framework's `<button>` element comes
    /// in with the browser's chunky outset border showing through
    /// any class rule that doesn't explicitly zero out `border`.
    pub(crate) fn ensure_style_element(&mut self) -> web_glue::dom::HtmlStyleElement {
        if self.style_element.is_none() {
            let elem = self
                .doc
                .create_element("style")
                .expect("create style")
                .unchecked_into::<web_glue::dom::HtmlStyleElement>();
            let head = self.doc.head().expect("document has head");
            head.append_child(&elem).expect("append style to head");
            self.style_element = Some(elem);

            // Seed the resets at indices 0–13. We never delete or
            // shift these, so the rule recycler in `insert_rule`
            // doesn't need to know about them — it appends or
            // recycles at index ≥ 14.
            let sheet = self
                .style_element
                .as_ref()
                .unwrap()
                .sheet()
                .expect("sheet")
                .unchecked_into::<web_glue::dom::CssStyleSheet>();

            // Index 0 — universal `box-sizing: border-box`.
            //
            // The framework's box model is React-Native-style:
            // `padding`/`border_width` live INSIDE an element's
            // declared `width`/`height`. The browser's default
            // `content-box` adds padding OUTSIDE the declared size,
            // which silently breaks any percent-height layout
            // (e.g. a 100%-height sidebar with `padding: lg` ends
            // up 100vh + 2*lg tall and overflows the viewport).
            //
            // Apply universally — every framework-rendered element
            // expects border-box semantics. The specificity-0
            // selector loses to any author class rule that
            // explicitly sets `box-sizing`, so opting out per
            // element is still possible.
            // Shared with the SSR backend (which emits the same reset in
            // `<head>`) so both first-paints have border-box semantics.
            let _ = sheet.insert_rule_with_index(css::BOX_SIZING_RESET, 0);

            // Index 1 — `<button>` element reset.
            //
            // `:where(button)` has CSS specificity 0, so any author
            // class rule the framework attaches via `apply_style`
            // (specificity 0,1,0) wins automatically. Without this
            // reset, the browser's chunky outset border shows
            // through any class rule that doesn't explicitly zero
            // out `border`. Authors that want the border back just
            // set `border_width: 1.0` in their stylesheet.
            let _ = sheet.insert_rule_with_index(css::BUTTON_RESET, 1);

            // Index 2 — form-control font reset.
            //
            // The browser UA stylesheet defaults `<textarea>` to a
            // monospace face and form controls don't inherit the host's
            // body font the way ordinary text nodes do. Without this, a
            // framework `<textarea>` renders monospace even though its
            // stylesheet never asked for it. `:where(input, textarea)` is
            // specificity 0, so author classes (e.g. the fiddle's
            // code-editor monospace stylesheet) still win; author origin
            // also beats the UA origin, so the monospace default is
            // overridden. Shared with the SSR backend via `base_reset_css`.
            let _ = sheet.insert_rule_with_index(css::FORM_FONT_RESET, 2);

            // Index 3 — `<img>` object-fit default.
            //
            // The UA default for `<img>` is `object-fit: fill` (stretch),
            // but the framework's cross-backend default is `contain`
            // (aspect-fit) — the native backends letterbox, so web must
            // match or the same author code renders differently per
            // platform. `:where(img)` is specificity 0, so a minted author
            // class that sets `object-fit` (e.g. `ObjectFit::Cover`,
            // specificity 0,1,0) always wins. Shared with the SSR backend
            // via `base_reset_css`.
            let _ = sheet.insert_rule_with_index(css::IMG_FIT_RESET, 3);

            // Index 4 — the default text color.
            //
            // An icon with no color paints `currentColor` and an unstyled
            // text node inherits `color`; the native backends give both the
            // theme's `color-text`, so web must too, or they come out in
            // the browser's black on a dark theme. `var()` re-tints through
            // the cascade on a theme swap. Shared with the SSR backend via
            // `base_reset_css`.
            let _ = sheet.insert_rule_with_index(css::DEFAULT_TEXT_COLOR_RESET, 4);

            // Index 5 — a graphics `<canvas>` fills its parent by default.
            //
            // Zero specificity, so an author size (a minted class) wins (an
            // inline style here would beat every class). See
            // `css::GRAPHICS_FILL_RESET`. Web-only (SSR never stamps
            // `data-graphics-id`, so it is not in `base_reset_css`).
            let _ = sheet.insert_rule_with_index(css::GRAPHICS_FILL_RESET, 5);

            // Index 6 — every framework container is a flex column, as on
            // native. See `css::VIEW_FLEX_RESET`.
            let _ = sheet.insert_rule_with_index(css::VIEW_FLEX_RESET, 6);

            // Index 7 — no UA margin on `<pre>` (a `code_block`), as on
            // native. See `css::PRE_MARGIN_RESET`.
            let _ = sheet.insert_rule_with_index(css::PRE_MARGIN_RESET, 7);

            // Index 8 — a horizontal scroller's content is as wide as what
            // it holds, as on native. See `css::HSCROLL_CONTENT_RESET`.
            let _ = sheet.insert_rule_with_index(css::HSCROLL_CONTENT_RESET, 8);

            // Index 9 — a portal root's base `z-index`, below any `z_index`
            // its style sets. See `css::PORTAL_ROOT_RESET`. Web-only.
            let _ = sheet.insert_rule_with_index(css::PORTAL_ROOT_RESET, 9);

            // Index 10 — `touch-action: manipulation` everywhere, so a
            // phone browser never turns two quick presses into a
            // double-tap zoom. See `css::TOUCH_ACTION_RESET`.
            let _ = sheet.insert_rule_with_index(css::TOUCH_ACTION_RESET, 10);

            // Index 11 — the document fills the visible viewport
            // (`100dvh`), not the large one, so a phone browser's toolbar
            // never covers the bottom of the app. See
            // `css::ROOT_VIEWPORT_RESET`.
            //
            let _ = sheet.insert_rule_with_index(css::ROOT_VIEWPORT_RESET, 11);

            // Index 12 — a portal whose screen is behind is not drawn.
            // See `css::PORTAL_HIDDEN_RESET`. Web-only.
            let _ = sheet.insert_rule_with_index(css::PORTAL_HIDDEN_RESET, 12);

            // Index 13 — a word wider than its line breaks inside the
            // line, as a native label breaks it. See
            // `css::TEXT_WRAP_RESET`.
            //
            // These fourteen fixed resets occupy indices 0–13; author rules
            // append at sheet length (index 14+) or recycle deleted author
            // slots, so these indices never collide.
            let _ = sheet.insert_rule_with_index(css::TEXT_WRAP_RESET, 13);
        }
        self.style_element.as_ref().unwrap().clone()
    }

    pub(crate) fn sheet(&mut self) -> web_glue::dom::CssStyleSheet {
        let elem = self.ensure_style_element();
        elem.sheet()
            .expect("style element has no sheet")
            .unchecked_into::<web_glue::dom::CssStyleSheet>()
    }

    /// Insert a CSS rule into the shared sheet and return its index.
    ///
    /// O(1) regardless of how many rules are live. Two cases:
    ///
    /// - **Recycle slot.** If a previously-deleted rule index is
    ///   available, replace at that index via `deleteRule(idx)` +
    ///   `insertRule(rule, idx)`. CSSOM shifts everything after `idx`
    ///   down by one on the delete, then back up by one on the
    ///   insert — net zero change to other indices, so no
    ///   bookkeeping is needed on `pregen`/`dynamic` entries.
    /// - **Append.** Otherwise insert at the sheet's current
    ///   length. No existing index moves, no bookkeeping needed.
    ///
    /// This replaces the previous insert-at-0 path, which shifted
    /// every existing index up by 1 on every insertion. With 1000+
    /// dynamic rules churning under theme toggles, that was O(N²)
    /// per toggle and pegged the main thread.
    pub(crate) fn insert_rule(&mut self, class_name: &str, body: &str) -> u32 {
        self.insert_rule_raw(&class_rule(class_name, body))
    }

    /// Insert a complete, already-formatted CSS rule (selector + body,
    /// or a whole `@media (...) { … }` grouping) verbatim — unlike
    /// [`Self::insert_rule`], which prepends `.` to build a class
    /// selector. Used for breakpoint overlays, whose rule is a media
    /// grouping (`@media (min-width: …) { .ui-x { … } }`) that must NOT
    /// be class-prefixed. Shares the same recycle/append index logic so
    /// CSSOM index bookkeeping stays O(1).
    pub(crate) fn insert_rule_raw(&mut self, rule: &str) -> u32 {
        let sheet = self.sheet();
        if let Some(idx) = self.free_rule_indices.pop() {
            // Replace the deleted slot in place. The deleteRule
            // shifts indices > idx down by 1; the immediately-
            // following insertRule(rule, idx) shifts them back up.
            // Net: identical, so nothing else needs updating.
            let _ = sheet.delete_rule(idx);
            let new_idx = insert_rule_or_placeholder(&sheet, rule, idx);
            // CSSOM returns the inserted-at index; should equal `idx`.
            debug_assert_eq!(new_idx, idx);
            new_idx
        } else {
            // Append at sheet length. No existing index changes.
            let end = sheet.css_rules().map(|r| r.length()).unwrap_or(0);
            insert_rule_or_placeholder(&sheet, rule, end)
        }
    }

    /// Insert a GROUP of rules whose relative CSSOM order carries
    /// meaning, returning one index per rule in input order. Used for a
    /// dynamic class's `base + overlay` cohort: the base rule and its
    /// `@media` / `@container` overlays share the same class selector
    /// (equal specificity), so an overlay only wins because it sits
    /// LATER in the sheet — mobile-first cascade order.
    ///
    /// [`Self::insert_rule_raw`] recycles freed slots LIFO off
    /// `free_rule_indices`. A released group frees its slots base-first
    /// (see `release_dynamic_rule`), so re-minting the same group
    /// one-rule-at-a-time handed the base rule the overlay's (higher)
    /// slot and the overlay the base's (lower) slot — physically
    /// inverting the group. From then on the base rule beat its own
    /// `@media` overlay at every viewport width, so a `breakpoint lg`
    /// layout silently degraded to the mobile one after a styled
    /// subtree was rebuilt (released + re-applied), until a reload
    /// re-emitted the sheet in source order.
    ///
    /// Fixed here by drawing the group's recycled slots up front and
    /// sorting them ascending before assignment: rule `i` always lands
    /// at a lower physical index than rule `i + 1`. Slots not covered
    /// by the free list append at the sheet's end, which is greater
    /// than every recycled index, so ordering holds across the
    /// recycle/append boundary too.
    pub(crate) fn insert_rule_group(&mut self, rules: &[String]) -> Vec<u32> {
        let take = rules.len().min(self.free_rule_indices.len());
        let mut slots: Vec<u32> = self
            .free_rule_indices
            .split_off(self.free_rule_indices.len() - take);
        // `slots.len() == take <= rules.len()` — one rule group's worth of
        // indices, small and bounded. Insertion sort keeps ~4.5 KB of std
        // u32-sort machinery out of the wasm (`num::insertion_sort_by`).
        runtime_shared::num::insertion_sort_by(&mut slots, |a, b| a.cmp(b));
        let sheet = self.sheet();
        rules
            .iter()
            .enumerate()
            .map(|(i, rule)| {
                if let Some(&idx) = slots.get(i) {
                    // Same net-zero deleteRule + insertRule slot
                    // recycle as `insert_rule_raw`.
                    let _ = sheet.delete_rule(idx);
                    insert_rule_or_placeholder(&sheet, rule, idx)
                } else {
                    let end = sheet.css_rules().map(|r| r.length()).unwrap_or(0);
                    insert_rule_or_placeholder(&sheet, rule, end)
                }
            })
            .collect()
    }

    /// Mark a previously-inserted rule's slot free for re-use.
    /// O(1). Does not actually call `deleteRule` — that would shift
    /// every later index down and force us to walk every entry.
    /// Instead we record the slot in `free_rule_indices`; the next
    /// `insert_rule` recycles it via the `deleteRule + insertRule`
    /// trick above.
    ///
    /// For rules no element's class names (`@font-face`, the scrollbar
    /// theme). A class rule goes through [`Self::delete_class_rule`].
    pub(crate) fn delete_rule(&mut self, idx: u32) {
        self.free_rule_indices.push(idx);
    }

    /// Free the slot of a rule whose selector is a class.
    ///
    /// The rule physically remains in the sheet until its slot is
    /// recycled, and it must outlive the turn: a restyled node's class
    /// swap rides the batched class queue, so the node still carries
    /// the released class until that queue flushes. A slot recycled
    /// before then (another node minting a class in the same turn)
    /// leaves the node with no rule at all; one style recalc in that
    /// window — any layout read — drops it to unstyled, and its
    /// `transition` then animates from the unstyled value (a pinned
    /// sidebar's content jumping to `margin-left: 0` and sliding back).
    /// So with the batched path live the slot is quarantined until
    /// `flush_pending_classes` has applied the swaps.
    ///
    /// Used for pre-generated classes. Dynamic classes go through
    /// `release_dynamic_rule`, which defers the whole entry rather than
    /// single slots.
    pub(crate) fn delete_class_rule(&mut self, idx: u32) {
        if self.class_batch_is_live() {
            self.quarantined_rule_indices.push(idx);
            self.schedule_class_flush();
        } else {
            // Class swaps are synchronous `setAttribute`s here.
            self.free_rule_indices.push(idx);
        }
    }

    /// Whether this backend's class swaps ride the batched queue (and so
    /// a `flush_pending_classes` will come). The batch flushes on the
    /// INSTALLED backend only; any other instance (tests, a second
    /// backend) applies classes synchronously. `RefCell::as_ptr` takes no
    /// borrow.
    fn class_batch_is_live(&self) -> bool {
        let this: *const WebBackend = self;
        crate::WEB_BACKEND_HANDLE
            .with(|s| s.borrow().as_ref().and_then(|w| w.upgrade()))
            .is_some_and(|rc| std::ptr::eq(rc.as_ptr(), this))
    }
}

// ---------------------------------------------------------------------------
// register / unregister / apply / on_node_unstyled — the style-effect
// surface of the Backend trait. Lives here because it operates on the
// same `pregen` / `dynamic` maps as the rule-management above.
// ---------------------------------------------------------------------------

impl WebBackend {
    /// Pre-generation: for each rule, look up or mint a class.
    /// Pre-generated classes have a `refcount` that bumps once per
    /// registration; they're removed when refcount hits zero via
    /// `unregister_stylesheet`.
    pub(crate) fn impl_register_stylesheet(&mut self, rules: &[std::rc::Rc<StyleRules>]) {
        for r in rules {
            let key = r.content_key();
            let class_name = if let Some(entry) = self.pregen.get_mut(&key) {
                entry.refcount += 1;
                entry.name.clone()
            } else {
                let class_name = hash_class_name(&key);
                let body = rules_to_css(r);
                let rule_index = self.insert_rule(&class_name, &body);
                self.pregen.insert(
                    key,
                    PregenEntry {
                        name: class_name.clone(),
                        rule_index,
                        refcount: 1,
                    },
                );
                class_name
            };
            // Pointer-index this Rc so the hot apply path can skip
            // `content_key()` when the framework's resolution cache
            // hands us this exact Rc back. The pointer is stable for
            // the Rc's lifetime; we clear the entry in
            // `impl_unregister_stylesheet` when the matching
            // registration refcount hits zero.
            let ptr = std::rc::Rc::as_ptr(r);
            self.pregen_by_ptr.insert(ptr, class_name);
        }
    }

    /// Install or update the active theme's tokens as CSS custom
    /// properties on `:root`. First call inserts a single
    /// `:root { --t1: v1; --t2: v2; ... }` rule; subsequent calls
    /// reach into the same rule's `style` declaration and call
    /// `setProperty` for each token. Theme swap is then **N
    /// `setProperty` calls** for N tokens — no rule churn, no
    /// `className` mutation on any node, no resolution-cache wipe
    /// felt by the DOM.
    pub(crate) fn impl_install_theme_variables(
        &mut self,
        tokens: &[runtime_shared::TokenEntry],
    ) {
        // Token value → CSS string via the shared `css` crate, so web's
        // `:root` setProperty values and the SSR backend's `:root { … }`
        // block resolve a token identically (single source of truth).
        use css::token_value_css;

        if let Some(idx) = self.theme_root_rule_index {
            // Update path: reach into the existing :root rule and
            // setProperty each token. Browsers treat this as a single
            // style invalidation per changed value; no rule object is
            // created or destroyed.
            let sheet = self.sheet();
            if let Ok(rules) = sheet.css_rules() {
                if let Some(rule) = rules.get(idx) {
                    if let Ok(style_rule) = rule.dyn_into::<web_glue::dom::CssStyleRule>() {
                        let decl = style_rule.style();
                        for entry in tokens {
                            let prop = format!("--{}", entry.name);
                            let value = token_value_css(&entry.value);
                            // The third arg ("priority") is empty —
                            // we never want `!important` on token
                            // declarations.
                            let _ = decl.set_property(&prop, &value);
                        }
                        return;
                    }
                }
            }
            // Fall through to insertion if anything went wrong (rule
            // disappeared underneath us). This shouldn't happen, but
            // keeps us from getting stuck pointing at an invalid
            // index.
            self.theme_root_rule_index = None;
        }

        // Insert path: emit a single `:root { ... }` rule via the shared
        // `css` crate (same string the SSR backend ships). We bypass
        // `insert_rule` (which prepends `.` for class selectors) and call
        // the CSSOM directly, then track the index.
        let rule = css::tokens_to_root_css(tokens);
        if rule.is_empty() {
            return; // no tokens → nothing to insert
        }
        let sheet = self.sheet();
        let end = sheet.css_rules().map(|r| r.length()).unwrap_or(0);
        let idx = sheet
            .insert_rule_with_index(&rule, end)
            .expect("insert :root rule (append)");
        self.theme_root_rule_index = Some(idx);
    }

    /// Install or replace the `html, body { background: var(--…) }`
    /// rule that themes the host surface behind the framework's tree.
    /// Token-based: writes `var(--<name>)` for a `Tokenized::Token` so
    /// later `update_tokens` calls (which mutate `:root` in place)
    /// auto-repaint without a second call here. `Tokenized::Literal`
    /// gets the raw color value baked in.
    ///
    /// Re-call swaps the rule body — DELETE + re-insert at the same
    /// index rather than `setProperty`, because the value we're
    /// changing IS the `var()` reference (not the resolved color),
    /// and only the reference changes when the SDK re-targets.
    pub(crate) fn impl_set_app_background(&mut self, color: &runtime_shared::Tokenized<runtime_shared::Color>) {
        let value = match color.name() {
            Some(name) => format!("var(--{name})"),
            None => color.value().0.clone(),
        };
        let rule = format!("html, body {{ background: {value}; }}");
        let sheet = self.sheet();
        if let Some(idx) = self.app_bg_rule_index {
            let _ = sheet.delete_rule(idx);
            let new_idx = sheet
                .insert_rule_with_index(&rule, idx)
                .expect("re-insert app-bg rule");
            self.app_bg_rule_index = Some(new_idx);
        } else {
            let end = sheet.css_rules().map(|r| r.length()).unwrap_or(0);
            let idx = sheet
                .insert_rule_with_index(&rule, end)
                .expect("insert app-bg rule (append)");
            self.app_bg_rule_index = Some(idx);
        }
    }

    /// Install or replace the platform scrollbar theme rules.
    /// `scrollbar-color` covers Firefox / Chromium / Safari 18+; the
    /// `::-webkit-scrollbar` rules below it are the fallback for older
    /// Webkit (which ignores `scrollbar-color` once any
    /// `::-webkit-scrollbar` rule is present, so the two don't fight).
    ///
    /// The `::-webkit-scrollbar*` selectors are vendor-prefixed and Gecko
    /// (Firefox) rejects them — `insertRule` THROWS on an unparseable
    /// selector rather than dropping it the way a `<style>` sheet would.
    /// We deliberately do NOT feature-detect them away: the obvious probe,
    /// `CSS.supports("selector(::-webkit-scrollbar)")`, relies on `selector()`
    /// support that the very old-Webkit browsers these rules target may
    /// lack, so it would skip the fallback on exactly the engines that need
    /// it. Instead we emit the rules unconditionally and rely on the
    /// non-throwing [`insert_rule_or_placeholder`] path: on Blink/Webkit
    /// they parse and apply; on Gecko they become inert placeholders.
    /// Progressive enhancement, robust across every engine.
    ///
    /// `track` typically wants to be a transparent literal — register
    /// a token with value `transparent` if you want a track that
    /// follows the theme indirectly.
    pub(crate) fn impl_set_scrollbar_theme(
        &mut self,
        thumb: &runtime_shared::Tokenized<runtime_shared::Color>,
        track: &runtime_shared::Tokenized<runtime_shared::Color>,
    ) {
        let thumb_v = match thumb.name() {
            Some(n) => format!("var(--{n})"),
            None => thumb.value().0.clone(),
        };
        let track_v = match track.name() {
            Some(n) => format!("var(--{n})"),
            None => track.value().0.clone(),
        };
        let rules = [
            format!("html {{ scrollbar-color: {thumb_v} {track_v}; }}"),
            "::-webkit-scrollbar { width: 10px; height: 10px; }".to_string(),
            format!("::-webkit-scrollbar-track {{ background: {track_v}; }}"),
            format!(
                "::-webkit-scrollbar-thumb {{ background: {thumb_v}; border-radius: 5px; }}"
            ),
        ];
        // Drop any prior rules so re-targeting (different tokens) is
        // clean. Use the free-slot recycler — NOT a raw CSSOM
        // `deleteRule`. A real `deleteRule` physically removes the rule
        // and renumbers every later rule's index down by one, but the
        // absolute indices tracked in `pregen`, `dynamic`,
        // `free_rule_indices`, `app_bg_rule_index`, and
        // `theme_root_rule_index` are NOT updated to match. Because this
        // re-runs on every theme re-apply (a token/literal scrollbar
        // color change), a single toggle silently invalidates all of
        // those indices, and the next `insert_rule` recycle then deletes
        // the wrong physical rule — clobbering an unrelated, still-live
        // class. That is the theme-toggle layout corruption: shared CSS
        // classes vanish from the sheet while live nodes still reference
        // their class, so flex containers (segmented controls, the
        // toolbar) collapse to block flow. `self.delete_rule` records
        // the slot for reuse without touching the CSSOM; `insert_rule_raw`
        // recycles it in place (a net-zero `deleteRule`+`insertRule` at
        // the same index), so every tracked index stays valid.
        let prev: Vec<u32> = self.scrollbar_rule_indices.drain(..).collect();
        for idx in prev {
            self.delete_rule(idx);
        }
        let indices: Vec<u32> = rules.iter().map(|rule| self.insert_rule_raw(rule)).collect();
        self.scrollbar_rule_indices = indices;
    }

    pub(crate) fn impl_unregister_stylesheet(&mut self, rules: &[std::rc::Rc<StyleRules>]) {
        for r in rules {
            // Always drop the pointer-keyed entry — the Rc is going
            // away with this unregister, so its pointer will no
            // longer be valid for future apply-time lookups.
            let ptr = std::rc::Rc::as_ptr(r);
            self.pregen_by_ptr.remove(&ptr);

            let key = r.content_key();
            let should_drop = if let Some(entry) = self.pregen.get_mut(&key) {
                entry.refcount = entry.refcount.saturating_sub(1);
                entry.refcount == 0
            } else {
                false
            };
            if should_drop {
                if let Some(entry) = self.pregen.remove(&key) {
                    self.delete_class_rule(entry.rule_index);
                }
            }
        }
    }

    /// Snapshot the resolved gradient onto the node's animation
    /// state so the per-frame `set_animated_color(GradientStopColor)`
    /// writer can rebuild inline CSS without re-walking the
    /// stylesheet. No-op when the rules carry no gradient.
    ///
    /// Called from BOTH `impl_apply_style` and
    /// `impl_apply_styled_states` — the style engine picks one based on
    /// `StyleOps::handles_states_natively`, and we want the snapshot
    /// to land identically either way. Keeping the logic in one
    /// place prevents the two paths from drifting (a drift leaves
    /// animations broken on whichever path didn't get the change).
    pub(crate) fn snapshot_gradient_for_animation(
        &mut self,
        id: u32,
        gradient: Option<&runtime_shared::Gradient>,
    ) {
        let Some(g) = gradient else {
            return;
        };
        let mut stops = g.stops.clone();
        // Stable insertion sort: equal-offset stops are CSS hard stops whose
        // relative order is meaningful, and std's stable sort costs ~3 KB of
        // wasm for this one element type (`num::insertion_sort_by`).
        runtime_shared::num::insertion_sort_by(&mut stops, |a, b| {
            a.offset.partial_cmp(&b.offset).unwrap_or(std::cmp::Ordering::Equal)
        });
        let offsets: Vec<f32> = stops.iter().map(|s| s.offset).collect();
        let colors: Vec<[f32; 4]> = stops.iter().map(|s| color_to_srgb(&s.color.resolve())).collect();
        let shape = crate::animated::GradientShape {
            kind: match g.kind {
                runtime_shared::GradientKind::Linear { angle_deg } => {
                    crate::animated::GradientShapeKind::Linear { angle_deg }
                }
                runtime_shared::GradientKind::Radial { center, radius, extent } => {
                    crate::animated::GradientShapeKind::Radial { center, radius, extent }
                }
            },
            offsets,
        };
        let state = self.animated_states.entry(id).or_default();
        state.gradient_shape = Some(shape);
        state.gradient_stops = colors;
    }

    /// Apply a resolved style to a node.
    ///
    /// - If the rule's content matches a pre-generated class, set
    ///   `className` to it and clear any dynamic slot the node had.
    /// - Else, mint a fresh per-node dynamic class, replacing this
    ///   node's previous dynamic class atomically.
    /// Apply per-instance rules as an inline `style` attribute, layered on
    /// top of whatever classes the node already carries — the web half of
    /// `StyleApplication::with_inline`.
    ///
    /// Deliberately NOT `impl_apply_style`: that one mints (or looks up) a
    /// CLASS for the whole rule set and swaps the node's class slot, which
    /// would both defeat the purpose — a continuously-varying value would
    /// mint a class per value — and clobber the preminted classes stamped
    /// alongside it.
    ///
    /// Inline declarations beat any class rule in the CSS cascade
    /// regardless of specificity or source order, which is exactly the
    /// merge position the inline layer has in `resolve` (last, after
    /// overrides). So the two halves agree without any ordering work.
    ///
    /// Properties are set individually rather than by assigning
    /// `style.cssText`: the animation paths already write inline
    /// properties on these nodes (`background-image` for animated
    /// gradients, transforms), and replacing `cssText` would wipe them.
    pub(crate) fn apply_inline_style_impl(
        &mut self,
        node: &web_glue::dom::Node,
        style: &std::rc::Rc<StyleRules>,
    ) {
        use web_glue::JsCast;
        // Both casts, not just HtmlElement: an ICON node is an `<svg>`,
        // which is an SVGElement — the HtmlElement-only cast silently
        // no-op'd every inline layer on icons (the Checkbox checkmark's
        // `flex_shrink: 0` never landed).
        let decl = if let Some(element) = node.dyn_ref::<web_glue::dom::HtmlElement>() {
            element.style()
        } else if let Some(element) = node.dyn_ref::<web_glue::dom::SvgElement>() {
            element.style()
        } else {
            return;
        };
        // `rules_to_css_delta` lowers ONLY the properties this layer sets —
        // the delta form, not the full `rules_to_css` (which would also
        // apply framework defaults like the flex-direction pin and stomp
        // the classes underneath).
        let css = css::rules_to_css_delta(style);
        let mut set: Vec<String> = Vec::new();
        for declaration in css.split(';') {
            let declaration = declaration.trim();
            if declaration.is_empty() {
                continue;
            }
            let Some((prop, value)) = declaration.split_once(':') else {
                continue;
            };
            let prop = prop.trim();
            let _ = decl.set_property(prop, value.trim());
            set.push(prop.to_string());
        }
        // The layer REPLACES the previous inline layer: remove properties
        // the last application set that this one no longer names (a
        // cleared/shrunk `with_inline`). Per-property rather than
        // `set_css_text` so animation-driven inline writes (gradient
        // rebuilds, transforms) on the same attribute survive.
        let id = self.node_id(node);
        if let Some(previous) = self.inline_props.insert(id, set) {
            let current = self.inline_props.get(&id).expect("just inserted");
            for old in &previous {
                if !current.iter().any(|p| p == old) {
                    let _ = decl.remove_property(old);
                }
            }
        }
    }

    pub(crate) fn impl_apply_style(
        &mut self,
        node: &web_glue::dom::Node,
        style: &std::rc::Rc<StyleRules>,
    ) {
        let id = self.node_id(node);
        let key = style.content_key();

        // Background gradient: capture the shape (kind + per-stop
        // offsets) and the resolved stop colors onto the node's
        // animation state so the per-frame
        // `set_animated_color(GradientStopColor)` path can rebuild
        // the gradient CSS without re-walking the stylesheet. The
        // CSS class itself still carries the static gradient (so
        // initial paint hits the dedup cache); animation-driven
        // writes layer inline `style.backgroundImage` on top, which
        // CSS precedence resolves in favor of inline.
        self.snapshot_gradient_for_animation(id, style.background_gradient.as_ref());

        // Path 1: pre-generated cache hit.
        if let Some(entry) = self.pregen.get(&key) {
            let class_name = entry.name.clone();
            self.queue_class_apply(node, &class_name);
            // If we had a dynamic class previously, remove it now —
            // the pre-generated one is what's active.
            self.drop_dynamic_slot(id);
            return;
        }

        // Path 2: deduped dynamic mint via the same shared-Rc design
        // as `impl_apply_styled_states`. Bump-before-release ordering
        // preserves rule liveness when the new and old keys match.
        let shared = if let Some(entry) = self.dynamic_by_content.get(&key) {
            entry.shared.refcount.set(entry.shared.refcount.get() + 1);
            entry.shared.clone()
        } else {
            let class_name = hash_class_name(&key);
            let body = rules_to_css(style);
            let new_index = self.insert_rule(&class_name, &body);
            let shared = std::rc::Rc::new(DynamicPtrEntry {
                class_name,
                content_key: key.clone(),
                refcount: std::cell::Cell::new(1),
            });
            self.dynamic_by_content.insert(
                key,
                DynamicRule {
                    shared: shared.clone(),
                    rule_index: new_index,
                    state_rule_indices: Vec::new(),
                },
            );
            self.dynamic_by_ptr
                .insert(std::rc::Rc::as_ptr(style), shared.clone());
            shared
        };

        let class_for_queue = shared.class_name.clone();
        let prev = self.dynamic.insert(id, DynamicSlot { shared });
        if let Some(old) = prev {
            self.release_dynamic_rule(&old.shared);
        }
        // Queue AFTER the slot bookkeeping so the borrow doesn't
        // span the queue call (which itself takes `&mut self`).
        self.queue_class_apply(node, &class_for_queue);
    }

    pub(crate) fn impl_apply_styled_states(
        &mut self,
        node: &web_glue::dom::Node,
        base: &std::rc::Rc<StyleRules>,
        overlays: &[(runtime_shared::StateBits, std::rc::Rc<StyleRules>)],
    ) {
        // States-only entry: no breakpoint or container overlays.
        // Delegates to the superset so the two paths can never drift (the
        // gradient snapshot, cache-key, and dedup logic all live in one
        // place).
        self.impl_apply_styled_variants(node, base, overlays, &[], &[]);
    }

    /// Mark a node as a container-query containment context
    /// (`container-type: inline-size`), so descendant `@container` rules
    /// resolve against its inline-size. Applied as an **inline style**
    /// rather than a class because `queue_class_apply` does a full
    /// `className` replace on every restyle, which would wipe a container
    /// class; an inline style is independent of the node's styled class.
    /// See [`css::CONTAINER_TYPE_BODY`].
    pub(crate) fn impl_mark_container(&mut self, node: &web_glue::dom::Node) {
        if let Some(element) = node.dyn_ref::<web_glue::dom::HtmlElement>() {
            let _ = element.style().set_property("container-type", "inline-size");
        }
    }

    /// Superset of [`Self::impl_apply_styled_states`]: emits a node's
    /// interaction-state overlays as CSS pseudo-class rules AND its
    /// breakpoint overlays as `@media (min-width: …)` rules, all scoped
    /// to one base class. The browser then selects the active overlays
    /// natively — the key property for SSR, since the statically
    /// rendered HTML's stylesheet already encodes the responsive layout.
    pub(crate) fn impl_apply_styled_variants(
        &mut self,
        node: &web_glue::dom::Node,
        base: &std::rc::Rc<StyleRules>,
        overlays: &[(runtime_shared::StateBits, std::rc::Rc<StyleRules>)],
        breakpoint_overlays: &[(runtime_shared::Breakpoint, std::rc::Rc<StyleRules>)],
        container_overlays: &[(f32, std::rc::Rc<StyleRules>)],
    ) {
        // Outer phase covers the whole call — comparing this against
        // the sum of the sub-phases lets us see how much time is
        // unaccounted for (allocator, etc.).
        let _t_total = PhaseTimer::start("apply_styled_states");

        // No `dyn_ref` cast here: the class apply goes through
        // `queue_class_apply` which uses the Node directly (the
        // JS-side shim registers the Node as an Element on first
        // call) and only the rare fallback path needs the cast.
        let id = self.node_id(node);

        // Background gradient: snapshot the shape (kind + offsets) +
        // resolved stop colors onto the node's animation state so the
        // per-frame `GradientStopColor` writer can rebuild inline CSS
        // without re-walking the stylesheet. The class itself still
        // carries the static gradient via the dedup cache; this just
        // priors the animated-states slot. Done BEFORE the fast-path
        // pregen returns because any of them might apply, and the
        // snapshot is independent of which class-application path
        // wins. (Mirrors the same block in `impl_apply_style` — the
        // style engine dispatches to `apply_styled_states` whenever the
        // backend reports `handles_states_natively = true`, which is
        // every web view.)
        self.snapshot_gradient_for_animation(id, base.background_gradient.as_ref());

        // Text node with a shadow on any layer → route to the

        // Fast-fast path: pointer-keyed pregen hit. When the
        // framework's resolution cache returns the same
        // `Rc<StyleRules>` for many nodes (the 10k-row case, where
        // every "even" row gets one shared Rc), we can identify the
        // class by Rc identity without computing `content_key()` at
        // all. The pointer is stable for the Rc's lifetime; the
        // pregen_by_ptr map is populated alongside content-keyed
        // pregen during `register_stylesheet`, AND refreshed below
        // on the content-key-hit branch so post-theme-swap Rcs
        // (which carry new pointers) get cached after the first
        // row in the cohort pays the content-key lookup.
        if overlays.is_empty() && breakpoint_overlays.is_empty() && container_overlays.is_empty() {
            let ptr = std::rc::Rc::as_ptr(base);
            let ptr_hit = {
                let _t = PhaseTimer::start("pregen_lookup_ptr");
                self.pregen_by_ptr.get(&ptr).cloned()
            };
            if let Some(class_name) = ptr_hit {
                // Verify the cache entry isn't stale (same
                // pointer-recycling hazard as `dynamic_by_ptr`). The
                // pregen map is keyed by content; if the entry there
                // for THIS style's content_key still resolves to this
                // class name, the cache is consistent. On mismatch,
                // drop the stale ptr entry and fall through to the
                // content-keyed path.
                let verified = self
                    .pregen
                    .get(&base.content_key())
                    .map(|e| e.name == class_name)
                    .unwrap_or(false);
                if verified {
                    self.queue_class_apply(node, &class_name);
                    {
                        let _t = PhaseTimer::start("drop_dynamic_slot");
                        self.drop_dynamic_slot(id);
                    }
                    return;
                }
                self.pregen_by_ptr.remove(&ptr);
            }
            // Second fast path: pointer-keyed DYNAMIC hit. Same idea,
            // but for content the framework didn't pre-register —
            // typically `.override_*` builder methods on a reactive
            // style closure. The framework's `RESOLUTION_CACHE` hands
            // us the same `Rc<StyleRules>` for every node that
            // resolved to the same `(sheet, variants, overrides)`,
            // so after the first node in the cohort pays the
            // content-key path + mints + populates this map, every
            // subsequent node short-circuits here.
            //
            // Saves `content_key()` (~300-byte string format on every
            // call) for the hot reactive-style-cohort case.
            let dyn_ptr_hit = {
                let _t = PhaseTimer::start("dynamic_lookup_ptr");
                self.dynamic_by_ptr.get(&ptr).cloned()
            };
            if let Some(shared) = dyn_ptr_hit {
                // Verify the cached entry's content_key matches this
                // style's. The map keys by raw `*const StyleRules` —
                // the allocator readily reuses an address after the
                // original Rc drops, so a stale entry can map the
                // recycled pointer to an UNRELATED previous style's
                // class (the codeblock's per-span color Rc was
                // dropped and its address recycled for a section
                // Stack's flex-column Rc → flex node got the color
                // class). Recompute and compare; fall through to the
                // content-keyed path on mismatch so we either pick
                // up the correct cached entry by content or mint a
                // new one. Drop the stale ptr entry so it can't
                // cause the same mistake again.
                if shared.content_key != base.content_key() {
                    self.dynamic_by_ptr.remove(&ptr);
                } else {
                // Slot-already-has-this-class short-circuit. When
                // the SAME row's Effect re-fires but resolves to
                // the same content as last time (e.g. POINT bump on
                // an unrelated signal), the class hasn't changed —
                // skip the setAttribute round-trip entirely.
                let already_applied = self
                    .dynamic
                    .get(&id)
                    .map(|slot| std::rc::Rc::ptr_eq(&slot.shared, &shared))
                    .unwrap_or(false);
                if already_applied {
                    return;
                }

                // Refcount bump via interior mutability on the
                // shared `Rc<DynamicPtrEntry>` — no HashMap lookup,
                // no `content_key` hash on the hot path.
                shared.refcount.set(shared.refcount.get() + 1);
                let class_for_queue = shared.class_name.clone();
                let prev = self.dynamic.insert(id, DynamicSlot { shared });
                if let Some(old) = prev {
                    self.release_dynamic_rule(&old.shared);
                }
                self.queue_class_apply(node, &class_for_queue);
                return;
                }
            }
        }

        // Content-keyed fast path. Used when the Rc identity didn't
        // hit (e.g. the user passed `.override_*` builder methods
        // that produce a fresh Rc each time, but with content
        // identical to a pre-gen entry — including, critically,
        // every post-theme-swap Rc whose rules only reference
        // tokens via `var()`).
        let base_key = {
            let _t = PhaseTimer::start("content_key");
            base.content_key()
        };

        if overlays.is_empty() && breakpoint_overlays.is_empty() && container_overlays.is_empty() {
            let pregen_hit = {
                let _t = PhaseTimer::start("pregen_lookup");
                self.pregen.get(&base_key).map(|entry| entry.name.clone())
            };
            if let Some(class_name) = pregen_hit {
                self.queue_class_apply(node, &class_name);
                {
                    let _t = PhaseTimer::start("drop_dynamic_slot");
                    self.drop_dynamic_slot(id);
                }
                return;
            }
        }

        // Slow path: state overlays present, or no pregen hit. The
        // dynamic-by-content cache is the second line of defense —
        // when N reactive-styled nodes resolve to the same
        // `(base + overlays)` content (e.g. one shared signal driving
        // every row's background), they ALL share one minted class.
        // First node mints + inserts the rule; subsequent nodes bump
        // the refcount and just `setAttribute("class", …)`.
        //
        // Without this cache, every reactive-style fan-out paid
        // `rules_to_css + insert_rule + delete_rule` per node — at
        // 2000 rows that's ~17ms of pure rule churn for a one-signal
        // bump that visually flips two colors. Catastrophic for any
        // N rows × shared-signal pattern.
        //
        // Combined key: base + every state overlay + every breakpoint
        // overlay. Built through `css::variant_class_key` — the SINGLE
        // SOURCE shared with the SSR backend, so the same
        // `(base, states, breakpoints)` mints the IDENTICAL class on both
        // and SSR→web hydration can reuse the server's styling.
        let key = css::variant_class_key(&base_key, overlays, breakpoint_overlays, container_overlays);

        // Cache lookup. Refcount-bump-on-hit MUST happen before we
        // release the old slot below — if the previous slot pointed
        // at THIS same key, releasing first would briefly drop the
        // refcount to zero and delete the rules we're about to use.
        let shared = if let Some(entry) = self.dynamic_by_content.get(&key) {
            let _t = PhaseTimer::start("dynamic_cache_hit");
            entry.shared.refcount.set(entry.shared.refcount.get() + 1);
            entry.shared.clone()
        } else {
            // Cache miss: mint fresh class + insert rules.
            let class_name = {
                let _t = PhaseTimer::start("hash_class_name");
                hash_class_name(&key)
            };
            // The whole cohort's rule strings — base first, then the
            // breakpoint / container / state layers — assembled by the shared
            // `css::class_rule_group` (SSR and the premint style-dump lower
            // each layer through the same `css::layer_css` helpers) and
            // inserted as ONE ordered group. The
            // group insert (`insert_rule_group`) guarantees the base's
            // physical index is below every overlay's, which the
            // equal-specificity mobile-first cascade depends on; per-rule
            // inserts through the LIFO slot recycler would invert that
            // order on re-mint. All indices go in one vec so
            // `release_dynamic_rule` deletes them on teardown.
            let group_rules = {
                let _t = PhaseTimer::start("class_rule_group");
                css::class_rule_group(
                    &class_name,
                    base,
                    overlays,
                    breakpoint_overlays,
                    container_overlays,
                )
            };

            let indices = {
                let _t = PhaseTimer::start("insert_rule");
                self.insert_rule_group(&group_rules)
            };
            let base_idx = indices[0];
            let overlay_indices: Vec<u32> = indices[1..].to_vec();

            let shared = std::rc::Rc::new(DynamicPtrEntry {
                class_name,
                content_key: key.clone(),
                refcount: std::cell::Cell::new(1),
            });
            self.dynamic_by_content.insert(
                key,
                DynamicRule {
                    shared: shared.clone(),
                    rule_index: base_idx,
                    state_rule_indices: overlay_indices,
                },
            );
            // Mirror into the pointer cache only for the no-overlay
            // path — when overlays are present, distinct base Rcs can
            // share a base content but require distinct combined keys,
            // so pointer identity isn't a safe shortcut.
            if overlays.is_empty() && breakpoint_overlays.is_empty() && container_overlays.is_empty() {
                self.dynamic_by_ptr
                    .insert(std::rc::Rc::as_ptr(base), shared.clone());
            }
            shared
        };

        let class_for_queue = shared.class_name.clone();
        let prev = self.dynamic.insert(id, DynamicSlot { shared });
        if let Some(old) = prev {
            self.release_dynamic_rule(&old.shared);
        }
        self.queue_class_apply(node, &class_for_queue);
    }

    /// Drop one refcount on a dynamic-by-content entry. If the
    /// refcount hits zero, delete the CSS rules + clear both the
    /// content-keyed and pointer-keyed caches. Called by
    /// `drop_dynamic_slot` (node teardown) and by
    /// `impl_apply_styled_states` when a node's slot is replaced.
    ///
    /// The hot path decrements `shared.refcount` directly (interior
    /// mutability) and only consults the maps on the cold
    /// hit-zero branch — when we actually need `rule_index` + the
    /// rule indices to call `delete_rule`. Pre-this, every release
    /// hashed `content_key` to find the `dynamic_by_content` slot
    /// just to bump a counter; at 20 k Effects per SHARED fan-out
    /// that was ~6 ms of needless HashMap probing per bump.
    ///
    /// When the count hits zero the entry is NOT retired on the spot
    /// while the batched class path is live: it joins
    /// `pending_rule_releases` and stays in both maps, rules intact,
    /// until `flush_pending_classes` retires it. Two reasons:
    ///
    /// - A node that released the class may still carry it until the
    ///   queued class swap lands (the quarantine rule on
    ///   [`Self::delete_class_rule`]), so the rules must outlive the turn.
    /// - A screen swap unmounts the old instance and mounts the new one
    ///   in the same turn. Keeping the entry findable lets the new
    ///   instance REVIVE it (its cache hit bumps the count back from
    ///   zero) instead of minting a second copy of the same class. A
    ///   second copy lands in recycled slots below the first, so the two
    ///   copies' `@media` rules interleave; the moment one of the old
    ///   copy's slots was recycled, its leftover `(min-width: 640px)`
    ///   rule sat after the new `(min-width: 1024px)` rule and won —
    ///   CrewForge's page-toolbar gutter dropping 28 → 24px on every tab
    ///   switch (LumiTask #3671).
    pub(crate) fn release_dynamic_rule(&mut self, shared: &std::rc::Rc<DynamicPtrEntry>) {
        let new_count = shared.refcount.get().saturating_sub(1);
        shared.refcount.set(new_count);
        if new_count != 0 {
            return;
        }
        if self.class_batch_is_live() {
            self.pending_rule_releases.push(shared.clone());
            self.schedule_class_flush();
        } else {
            // Class swaps are synchronous `setAttribute`s here: nothing
            // can still carry the class, and no flush will come.
            self.retire_dynamic_rule(shared);
        }
    }

    /// Retire every entry `release_dynamic_rule` deferred this turn whose
    /// count is still zero. Called by `flush_pending_classes` after the
    /// class queue has applied its swaps, so no element carries a retired
    /// class any more.
    pub(crate) fn retire_pending_rule_releases(&mut self) {
        let pending = std::mem::take(&mut self.pending_rule_releases);
        for shared in &pending {
            self.retire_dynamic_rule(shared);
        }
    }

    /// Drop a dynamic entry whose count is zero: remove it from both
    /// caches and free all of its rule slots in one synchronous pass.
    ///
    /// A no-op when the entry was revived (count above zero) or already
    /// retired — an entry that hits zero twice in one turn sits in
    /// `pending_rule_releases` twice, and the map may by then hold a
    /// different entry for the key, hence the `Rc::ptr_eq` guard.
    ///
    /// A freed slot keeps its rule text until `insert_rule_raw` /
    /// `insert_rule_group` recycles it, and slots recycle one at a time
    /// as unrelated classes mint. For a single-rule class that leftover
    /// is inert: the class name is the hash of the rule content, so any
    /// later element carrying the class gets an identical body. For a
    /// RULE GROUP (base + `@media` / `@container` / state overlays) it is
    /// not: once some of the group's slots have been recycled, the rest
    /// form a partial copy, and a re-mint of the class into lower slots
    /// loses to it — the old base or a lower breakpoint overlay sitting
    /// after the new higher one. So a group's slots are overwritten with
    /// a never-matching placeholder here, all of them before this
    /// function returns. The extra `deleteRule` + `insertRule` per slot
    /// is paid only by groups; single-rule classes, the bulk of the
    /// churn, keep the free-list-only release.
    fn retire_dynamic_rule(&mut self, shared: &std::rc::Rc<DynamicPtrEntry>) {
        if shared.refcount.get() != 0 {
            return;
        }
        let owned = self
            .dynamic_by_content
            .get(shared.content_key.as_str())
            .is_some_and(|rule| std::rc::Rc::ptr_eq(&rule.shared, shared));
        if !owned {
            return;
        }
        let Some(rule) = self.dynamic_by_content.remove(shared.content_key.as_str()) else {
            return;
        };
        // The pointer-cache `retain` is O(N) on the map size, but the
        // map only holds one entry per unique resolved-Rc currently in
        // use, so this stays tiny.
        self.dynamic_by_ptr
            .retain(|_, v| !std::rc::Rc::ptr_eq(v, &rule.shared));
        let _t = PhaseTimer::start("delete_rule");
        if !rule.state_rule_indices.is_empty() {
            let sheet = self.sheet();
            for &idx in std::iter::once(&rule.rule_index).chain(&rule.state_rule_indices) {
                // Net-zero index change, as in the recycle path.
                let _ = sheet.delete_rule(idx);
                insert_rule_or_placeholder(&sheet, RETIRED_RULE_PLACEHOLDER, idx);
            }
        }
        // Past the class flush (or on the synchronous path), so the slots
        // go straight to the free list without quarantine.
        self.free_rule_indices.push(rule.rule_index);
        self.free_rule_indices.extend_from_slice(&rule.state_rule_indices);
    }

    /// Mint a class name for a `StyleApplication` without applying
    /// it to any node. Used by the SignalClass path to
    /// pre-resolve the (value → class) table at mount.
    ///
    /// Same shape as the slow path in `impl_apply_styled_states`
    /// (resolve → check caches → mint fresh CSS rule if needed →
    /// stash in `dynamic_by_content` + `dynamic_by_ptr`), but
    /// stops short of the per-node bookkeeping (`DynamicSlot`,
    /// setAttribute). The caller — the JS-side binding dispatcher
    /// — does the actual `setAttribute` itself on signal writes.
    ///
    /// We bump the `refcount` on a hit so the rule survives until
    /// the binding releases it via `release_dynamic_rule`; that
    /// release happens through the binding's drop guard at scope
    /// teardown.
    pub(crate) fn impl_mint_class_for_app(
        &mut self,
        app: &runtime_shared::StyleApplication,
    ) -> String {
        let resolved = runtime_shared::resolve_style(app);
        let key = resolved.content_key();

        // 1. Existing dynamic-by-content hit: bump refcount + reuse.
        if let Some(entry) = self.dynamic_by_content.get(&key) {
            entry.shared.refcount.set(entry.shared.refcount.get() + 1);
            return entry.shared.class_name.clone();
        }

        // 2. Pregen hit (pre-registered stylesheet rules — usually
        // hit for unmodified static styles, rare for SignalClass
        // apps which typically carry `.override_*` content).
        if let Some(entry) = self.pregen.get(&key) {
            return entry.name.clone();
        }

        // 3. Mint fresh: one flat rule (state_rule_indices empty). The
        // vocabulary never sends a sheet with `state` / `breakpoint` /
        // `container` blocks here — those layers need the rule group
        // `impl_apply_styled_variants` builds, so a layered `signal_class`
        // takes the per-node path instead (`sheet_is_layered` in
        // runtime-vocabulary's style_attach.rs).
        let class_name = hash_class_name(&key);
        let body = rules_to_css(&resolved);
        let rule_index = self.insert_rule(&class_name, &body);

        let shared = std::rc::Rc::new(DynamicPtrEntry {
            class_name: class_name.clone(),
            content_key: key.clone(),
            refcount: std::cell::Cell::new(1),
        });
        self.dynamic_by_content.insert(
            key,
            DynamicRule {
                shared: shared.clone(),
                rule_index,
                state_rule_indices: Vec::new(),
            },
        );
        self.dynamic_by_ptr
            .insert(std::rc::Rc::as_ptr(&resolved), shared);

        class_name
    }

    pub(crate) fn impl_on_node_unstyled(&mut self, node: &web_glue::dom::Node) {
        // Resolve the JS-side id for this DOM node. `node_id` is
        // the single source of truth — going through it here means
        // teardown sees the same id `apply_style` stamped state
        // under, even though the Rust wrapper pointer has no
        // relationship to the underlying JS object identity.
        //
        // `node_id` always goes through the JS-side WeakMap (no
        // Rust-side cache, by design — see `WebBackend::node_id`)
        // so this costs one FFI hop per unstyle. Acceptable —
        // teardown isn't on the per-frame hot path.
        //
        // The sub-cleanups (`drop_dynamic_slot`, `state_listeners
        // .remove`, `impl_drop_animated_state`, `release_styled_node`)
        // are idempotent on missing keys, so unstyling a never-
        // styled node is harmlessly a no-op. The WeakMap entry
        // node_id allocates will auto-clear when the DOM element
        // is GC'd, so no explicit cleanup is needed for it either.
        let id = self.node_id(node);
        self.drop_dynamic_slot(id);
        self.state_listeners.remove(&id);
        self.impl_drop_animated_state(id);
        self.release_styled_node(id);
    }
}

// ---------------------------------------------------------------------------
// CSS value converters — free functions, no backend state.
// ---------------------------------------------------------------------------

/// Resolve a `runtime_shared::Color` (a CSS-string wrapper) to a
/// concrete sRGB `[r, g, b, a]` in `0..=1`, used to seed the per-node
/// `gradient_stops` snapshot the animation path mutates. Parsing
/// lives in `runtime_shared::color`; unknown shapes (named colors,
/// `hsl(...)`) fall back to opaque black — the CSS class still
/// renders them correctly; this is only the seed for the animation
/// state machine.
pub(crate) fn color_to_srgb(c: &runtime_shared::Color) -> [f32; 4] {
    runtime_shared::color::parse_or(&c.0, runtime_shared::color::Rgba::BLACK).to_srgb_f32()
}


#[cfg(test)]
mod z_index_tests {
    use crate::WebBackend;
    use runtime_shared::{Length, StyleRules, Tokenized};
    use std::rc::Rc;
    use wasm_bindgen_test::wasm_bindgen_test;
    use web_glue::JsCast;

    // `elementsFromPoint` (the whole hit stack), not `elementFromPoint`:
    // an earlier test in the same page can leave an overlay over the
    // point, and only the two siblings' relative order is under test.
    web_glue::import! {
        fn js_above(a: u32, b: u32, x: f64, y: f64) -> u32 =
            "(a, b, x, y) => { const s = document.elementsFromPoint(x, y); \
             const ia = s.indexOf(G.get(a)), ib = s.indexOf(G.get(b)); \
             return ia >= 0 && (ib < 0 || ia < ib) ? 1 : 0; }";
    }

    /// Whether `a` is hit before `b` at (x, y) — `a` stacks above `b`.
    fn above(a: &web_glue::dom::Element, b: &web_glue::dom::Element, x: f64, y: f64) -> bool {
        let raw = |e: &web_glue::dom::Element| AsRef::<web_glue::JsValue>::as_ref(e).raw();
        unsafe { js_above(raw(a), raw(b), x, y) == 1 }
    }

    /// `z_index` raises a PLAIN flex item — no `position` — over a later
    /// sibling it overlaps, and the raised one is what the pointer hits
    /// (the contract every native backend matches). Without the property
    /// the later sibling covers the overlap on DOM order.
    #[wasm_bindgen_test]
    async fn z_index_raises_an_unpositioned_view_over_a_later_sibling() {
        crate::tests::install_mount();
        // The installed backend's class batch flushes on a scheduled
        // microtask, as at boot.
        crate::install_scheduler();
        // Installed as the app's backend, as at boot: a restyle's class
        // swap is batched to a microtask flushed on the INSTALLED backend.
        let shared = Rc::new(std::cell::RefCell::new(WebBackend::new("#app")));
        crate::install_text_batcher(&shared);
        let _ = shared.borrow_mut().sheet();
        let doc = web_glue::dom::window().unwrap().document().unwrap();

        let parent = crate::primitives::view::create(&mut shared.borrow_mut());
        let parent_el: web_glue::dom::Element = parent.clone().dyn_into().unwrap();
        // Views are flex columns through the global reset sheet; stated
        // inline so the test doesn't depend on which sheet an earlier test
        // in this page left installed. `z-index` on an unpositioned box
        // needs exactly that: a flex-item parent.
        parent_el
            .set_attribute(
                "style",
                "position:fixed;left:0;top:0;width:100px;display:flex;flex-direction:column",
            )
            .unwrap();
        doc.get_element_by_id("app").unwrap().append_child(&parent_el).unwrap();

        let first = crate::primitives::view::create(&mut shared.borrow_mut());
        let second = crate::primitives::view::create(&mut shared.borrow_mut());
        parent_el.append_child(&first).unwrap();
        parent_el.append_child(&second).unwrap();
        let first_el: web_glue::dom::Element = first.clone().dyn_into().unwrap();
        let second_el: web_glue::dom::Element = second.clone().dyn_into().unwrap();
        // The only element asked about is `first_el`.
        let top_is = |e: &web_glue::dom::Element, x, y| above(e, &second_el, x, y);

        let px = |v: f32| Some(Tokenized::Literal(Length::Px(v)));
        let first_rules = |z: Option<i32>| {
            Rc::new(StyleRules { height: px(100.0), z_index: z, ..Default::default() })
        };
        // Pulled up 50px so the two overlap between y = 50 and y = 100.
        shared.borrow_mut().apply_style_impl(
            &second,
            &Rc::new(StyleRules { height: px(100.0), margin_top: px(-50.0), ..Default::default() }),
        );

        // Let each batched class swap flush before hit-testing.
        shared.borrow_mut().apply_style_impl(&first, &first_rules(None));
        crate::tests::sleep_ms(0).await;
        assert!(!top_is(&first_el, 50.0, 75.0), "unset: the later sibling covers the overlap");

        shared.borrow_mut().apply_style_impl(&first, &first_rules(Some(2)));
        crate::tests::sleep_ms(0).await;
        assert!(top_is(&first_el, 50.0, 75.0), "z_index 2 lifts the first sibling over the second");
        let cs = web_glue::dom::window().unwrap().get_computed_style(&first_el).unwrap().unwrap();
        assert_eq!(cs.get_property_value("position").unwrap(), "static", "no position was forced");

        shared.borrow_mut().apply_style_impl(&first, &first_rules(None));
        crate::tests::sleep_ms(0).await;
        assert!(!top_is(&first_el, 50.0, 75.0), "removing it restores tree order");
        parent_el.remove();
    }
    /// The CrewForge report (11-18): collapsing `AppFrame`'s sidebar made
    /// the content snap to `margin-left: 0` and slide back out. A restyle
    /// releases the node's old rule while its class swap is still queued;
    /// another node minting a class in the same turn recycled that slot,
    /// so the first node carried a class with no rule until the queue
    /// flushed, and any style recalc in between rendered it unstyled.
    #[wasm_bindgen_test]
    async fn regression_a_released_rule_outlives_the_queued_class_swap() {
        crate::tests::install_mount();
        // The class batch flushes on a scheduled microtask.
        crate::install_scheduler();
        let shared = Rc::new(std::cell::RefCell::new(WebBackend::new("#app")));
        crate::install_text_batcher(&shared);
        let _ = shared.borrow_mut().sheet();
        let doc = web_glue::dom::window().unwrap().document().unwrap();
        let app = doc.get_element_by_id("app").unwrap();

        let seat = crate::primitives::view::create(&mut shared.borrow_mut());
        let other = crate::primitives::view::create(&mut shared.borrow_mut());
        app.append_child(&seat).unwrap();
        app.append_child(&other).unwrap();
        let seat_el: web_glue::dom::Element = seat.clone().dyn_into().unwrap();
        let margin = || {
            let cs = web_glue::dom::window().unwrap().get_computed_style(&seat_el).unwrap().unwrap();
            cs.get_property_value("margin-left").unwrap()
        };
        let px = |v: f32| Some(Tokenized::Literal(Length::Px(v)));
        let offset = |v: f32| Rc::new(StyleRules { margin_left: px(v), ..Default::default() });

        shared.borrow_mut().apply_style_impl(&seat, &offset(248.0));
        shared.borrow_mut().apply_style_impl(&other, &offset(7.0));
        crate::tests::sleep_ms(0).await;
        assert_eq!(margin(), "248px");

        // One turn: the seat restyles (its 248 rule is released, the swap
        // queued), then another node mints a fresh class.
        shared.borrow_mut().apply_style_impl(&seat, &offset(56.0));
        shared.borrow_mut().apply_style_impl(&other, &offset(9.0));
        assert_eq!(margin(), "248px", "still styled by the class it carries until the swap lands");
        crate::tests::sleep_ms(0).await;
        assert_eq!(margin(), "56px");

        // The slots do come back once the swaps are applied.
        let b = shared.borrow();
        assert!(b.quarantined_rule_indices.is_empty() && !b.free_rule_indices.is_empty());
        drop(b);
        seat_el.remove();
        let other_el: web_glue::dom::Element = other.dyn_into().unwrap();
        other_el.remove();
    }

    /// LumiTask #3671 (CrewForge #3645): switching tabs made the page
    /// toolbar's gutter drop from 28px to 24px for a frame or more.
    /// `PageToolbarSeat` carries a base rule plus `(min-width: 640px)` and
    /// `(min-width: 1024px)` overlays, which resolve by sheet order. The
    /// old page unmounted (entry dropped, slots quarantined with their
    /// rules still in the sheet) and the new page re-minted the same class
    /// as a SECOND copy in lower recycled slots; the old copy's slots were
    /// then recycled one at a time as unrelated classes minted, and while
    /// its 640 rule outlived its 1024 rule it sat after the new 1024 rule
    /// and won.
    ///
    /// This drives the stylesheet bookkeeping directly on the INSTALLED
    /// (batched) backend, which is where releases defer to the class
    /// flush, and checks after every step that the sheet holds exactly one
    /// live copy of the class, in ascending breakpoint order, and that the
    /// element's computed padding is the one the highest matching overlay
    /// sets. Overlays are `sm`/`md` (640/768px) rather than CrewForge's
    /// 1024 so the cascade check still bites in a small headless window;
    /// the ordering check does not depend on the viewport at all. A
    /// browser test because the bookkeeping is CSSOM indices, which only
    /// exist in a real `CSSStyleSheet`.
    #[wasm_bindgen_test]
    async fn regression_remounted_breakpoint_rules_never_lose_to_the_old_instance() {
        use runtime_shared::Breakpoint;
        crate::tests::install_mount();
        crate::install_scheduler();
        let shared = Rc::new(std::cell::RefCell::new(WebBackend::new("#app")));
        crate::install_text_batcher(&shared);
        let _ = shared.borrow_mut().sheet();
        let window = web_glue::dom::window().unwrap();
        let doc = window.document().unwrap();
        let app = doc.get_element_by_id("app").unwrap();

        let px = |v: f32| Some(Tokenized::Literal(Length::Px(v)));
        let pad = |v: f32| Rc::new(StyleRules { padding_left: px(v), ..Default::default() });
        let margin = |v: f32| Rc::new(StyleRules { margin_left: px(v), ..Default::default() });
        // Fresh Rcs per mount, as a rebuilt screen hands the backend.
        let seat = |b: &mut WebBackend, node: &web_glue::dom::Node| {
            b.apply_styled_variants_impl(
                node,
                &pad(16.0),
                &[],
                &[(Breakpoint::Sm, pad(24.0)), (Breakpoint::Md, pad(28.0))],
                &[],
            );
        };
        let new_node = || {
            let node = crate::primitives::view::create(&mut shared.borrow_mut());
            app.append_child(&node).unwrap();
            node
        };
        let class_of = |node: &web_glue::dom::Node| {
            let mut b = shared.borrow_mut();
            let id = b.node_id(node);
            b.dynamic.get(&id).expect("styled node holds a dynamic slot").shared.class_name.clone()
        };
        let unstyle = |node: &web_glue::dom::Node| {
            let mut b = shared.borrow_mut();
            let id = b.node_id(node);
            b.drop_dynamic_slot(id);
        };
        // The class's live rules in sheet order, each tagged by its
        // condition: "base", "640px" or "768px".
        let live_rules = |class: &str| -> Vec<&'static str> {
            let sheet = shared.borrow_mut().sheet();
            let rules = sheet.css_rules().unwrap();
            let needle = format!(".{class} ");
            let mut out = Vec::new();
            for i in 0..rules.length() {
                let text = rules.get(i).unwrap().css_text();
                if !text.contains(&needle) {
                    continue;
                }
                out.push(if text.contains("640px") {
                    "640px"
                } else if text.contains("768px") {
                    "768px"
                } else {
                    "base"
                });
            }
            out
        };
        let matches = |q: &str| window.match_media(q).unwrap().unwrap().matches();
        let expected_padding = if matches("(min-width: 768px)") {
            "28px"
        } else if matches("(min-width: 640px)") {
            "24px"
        } else {
            "16px"
        };
        // `carrier` is an element whose class attribute already names the
        // class: a mount's class swap lands at the flush, so same-turn
        // steps check an element styled in an earlier turn.
        let assert_one_ordered_copy = |class: &str, carrier: Option<&web_glue::dom::Node>, step: &str| {
            assert_eq!(
                live_rules(class),
                ["base", "640px", "768px"],
                "{step}: one copy of the class's rules, base then ascending breakpoints",
            );
            let Some(node) = carrier else { return };
            let el: &web_glue::dom::Element = node.unchecked_ref();
            let cs = window.get_computed_style(el).unwrap().unwrap();
            assert_eq!(
                cs.get_property_value("padding-left").unwrap(),
                expected_padding,
                "{step}: the highest matching breakpoint sets the padding",
            );
        };

        // Free slots BELOW the seat's rules, as a long-running page has:
        // three single-rule classes minted first, released after the seat.
        let fillers: Vec<_> = (0..3).map(|_| new_node()).collect();
        for (i, f) in fillers.iter().enumerate() {
            shared.borrow_mut().apply_style_impl(f, &margin(1.0 + i as f32));
        }
        let a = new_node();
        seat(&mut shared.borrow_mut(), &a);
        let class = class_of(&a);
        for f in &fillers {
            unstyle(f);
        }
        crate::tests::sleep_ms(0).await;
        assert_one_ordered_copy(&class, Some(&a), "A mounted");

        // Mount A, mount B, unmount A: B shares A's copy throughout.
        let b = new_node();
        seat(&mut shared.borrow_mut(), &b);
        assert_eq!(class_of(&b), class, "same content mints the same class");
        assert_one_ordered_copy(&class, Some(&a), "B mounted beside A");
        unstyle(&a);
        assert_one_ordered_copy(&class, Some(&a), "A unmounted, same turn");
        crate::tests::sleep_ms(0).await;
        assert_one_ordered_copy(&class, Some(&b), "A unmounted, after the flush");

        // The screen swap: the old instance unmounts and the new one
        // mounts in one turn. Pre-fix the new one minted a second copy
        // into the lower free slots here.
        let c = new_node();
        unstyle(&b);
        seat(&mut shared.borrow_mut(), &c);
        assert_one_ordered_copy(&class, Some(&b), "swap, same turn");
        crate::tests::sleep_ms(0).await;
        assert_one_ordered_copy(&class, Some(&c), "swap, after the flush");
        // Unrelated mints recycle free slots one at a time. Pre-fix the
        // first one overwrote the old copy's 768 rule and left its 640
        // rule after the new 768 rule: padding 24px at 768+.
        for (i, f) in fillers.iter().enumerate() {
            shared.borrow_mut().apply_style_impl(f, &margin(10.0 + i as f32));
            assert_one_ordered_copy(&class, Some(&c), &format!("unrelated mint {i}"));
        }

        // Released across turns: once retired, no rule of the class may
        // stay live, or a later re-mint into lower slots competes with
        // the leftovers.
        unstyle(&c);
        crate::tests::sleep_ms(0).await;
        assert_eq!(live_rules(&class), Vec::<&str>::new(), "a retired group leaves no live rule");
        let d = new_node();
        seat(&mut shared.borrow_mut(), &d);
        assert_one_ordered_copy(&class, None, "re-mounted after retirement");
        crate::tests::sleep_ms(0).await;
        assert_one_ordered_copy(&class, Some(&d), "re-mounted, after the flush");

        for node in fillers.iter().chain([&a, &b, &c, &d]) {
            let el: &web_glue::dom::Element = node.unchecked_ref();
            el.remove();
        }
    }
}

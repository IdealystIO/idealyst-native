//! Server-side rendering backend.
//!
//! `SsrBackend` is a headless renderer: instead of mutating a live DOM
//! (web) or a native view tree (iOS/Android), it accumulates an in-memory
//! HTML node tree and serializes it to a string. It runs on the host
//! (native) target — the same author tree that renders on every other
//! backend is realized once, synchronously, and emitted as HTML + a
//! `<head>` stylesheet for first paint, crawlers, and link unfurlers.
//!
//! The emitted markup is adoptable, not throwaway: the served page loads
//! the normal WebBackend wasm bundle, which HYDRATES this DOM. Because
//! styling reuses the same [`css::rules_to_css`] the web backend uses,
//! the first paint matches what the live app renders — no flash when the
//! bundle takes over.
//!
//! # Rendering surface
//!
//! [`newcore::render_to_string`] / [`newcore::render_path`] /
//! [`newcore::render_path_with`] are the per-request entry points,
//! [`newcore::render_all`] the SSG crawl, [`newcore::export_site`] the
//! static export built on it, `axum::router` (feature `axum`) the
//! production server and `newcore::serve` (feature `serve`) the preview
//! server. `docs/ssr.md` shows them in a hand-written `src/bin/ssr.rs`,
//! no CLI needed. The backend's capability implementation (the
//! `runtime_scene::Host` seam plus the 30 `runtime_vocabulary::caps`
//! traits) lives in [`newcore`]. The emitted bytes are pinned by the
//! committed goldens in `tests/goldens/` (`tests/newcore_byte_identity.rs`)
//! and by `websites/website/tests/ssg_parity.rs`.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

mod app_head;
#[cfg(any(feature = "serve", feature = "axum"))]
mod serve;
#[cfg(any(feature = "serve", feature = "axum"))]
pub use serve::{resolve_bundle_module, ServeConfig};
/// Production SSR on axum (feature `axum`): see [`axum::router`].
#[cfg(feature = "axum")]
pub mod axum;
mod animated;

// ===========================================================================
// Premint (build-time CSS) support. A premint build stamps deterministic
// `iy-*` classes that resolve against the content-addressed
// `premint.css` the web build emits — the server must (a) link that
// asset from every rendered document and (b) arm the same minted-class
// guard the hydrating client arms, so both sides make identical
// premint-vs-engine-fallback decisions per sheet. All of this is
// cfg-free: the generated SSR wrapper (which knows it was a premint
// build) installs the classes and passes the link; a non-premint server
// never calls either and nothing changes.
// ===========================================================================

/// The premint stylesheet a rendered document links, plus the guard
/// classes scanned out of it. Produced by [`resolve_premint_css`];
/// consumed by [`render_document`] (href + font families) and
/// [`install_premint_classes`] (classes).
#[derive(Clone, Debug)]
pub struct PremintCss {
    /// Root-absolute href, e.g. `/pkg/premint.<16 hex>.css`.
    pub href: String,
    /// Comma-joined `@font-face` family names in the asset — emitted as
    /// the `data-iy-font-families` attribute the hydrating client's
    /// typeface dedup reads (see backend-web's `register_typeface`).
    pub font_families: String,
    /// Every `iy-*` class the asset's selectors mention — the server's
    /// minted-class guard set.
    pub classes: Vec<String>,
}

/// Resolve the premint stylesheet staged by `idealyst build --web
/// --premint*` under `static_dir/pkg/` — the premint twin of
/// [`resolve_bundle_module`]: matches the content-addressed
/// `premint.<16 hex>.css` first (fingerprint naming per `build-web`'s
/// `fingerprint_pkg`; keep the matching rules in sync), falling back to
/// a plain `premint.css` (dev-shaped pkg). Reads the file once to scan
/// guard classes (`runtime_shared::scan_minted_classes`) and `@font-face`
/// family names (same `@font-face{font-family:"…"` prefix
/// `build_web::premint_font_families` scans — the dump emits that format
/// by construction; keep in sync).
pub fn resolve_premint_css(static_dir: &std::path::Path) -> Option<PremintCss> {
    let pkg = static_dir.join("pkg");
    let mut found: Option<(String, std::path::PathBuf)> = None;
    if let Ok(read) = std::fs::read_dir(&pkg) {
        for entry in read.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let Some(mid) = name
                .strip_prefix("premint.")
                .and_then(|rest| rest.strip_suffix(".css"))
            else {
                continue;
            };
            if mid.len() == 16 && mid.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
                found = Some((format!("/pkg/{name}"), entry.path()));
                break;
            }
        }
    }
    let (href, path) = match found {
        Some(hit) => hit,
        None => {
            let plain = pkg.join("premint.css");
            if !plain.is_file() {
                return None;
            }
            ("/pkg/premint.css".to_string(), plain)
        }
    };
    let text = std::fs::read_to_string(&path).ok()?;
    let mut font_families: Vec<&str> = Vec::new();
    for chunk in text.split("@font-face{font-family:\"").skip(1) {
        if let Some(end) = chunk.find('"') {
            let fam = &chunk[..end];
            if !font_families.contains(&fam) {
                font_families.push(fam);
            }
        }
    }
    Some(PremintCss {
        href,
        font_families: font_families.join(","),
        classes: runtime_shared::scan_minted_classes(&text),
    })
}

/// The premint guard classes for this server process — set once by the
/// generated wrapper at startup (from [`resolve_premint_css`]'s
/// `classes`); consumed by every render via
/// [`arm_minted_class_guard_if_installed`]. Process-global because the
/// guard itself (`runtime_shared`'s `MINTED_CLASSES`) is THREAD-local
/// and serve mode renders each request on a fresh thread.
static PREMINT_CLASSES: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();

/// Install the premint guard classes for every subsequent render in this
/// process. First install wins (matches the framework's other one-shot
/// installs); a non-premint server never calls this and the guard stays
/// disarmed exactly as today.
pub fn install_premint_classes(classes: Vec<String>) {
    let _ = PREMINT_CLASSES.set(classes);
}

/// The fonts every page preloads, when the app chose them: the build-ssr
/// wrapper installs `[package.metadata.idealyst.app.web].preload_fonts`
/// here at startup. Process-global for the same reason as
/// [`PREMINT_CLASSES`]: serve mode renders each request on a fresh thread.
static PRELOAD_FONTS: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();

/// Preload exactly `paths` on every page this process renders, in place
/// of every font the page's `@font-face` rules link. Each path is a
/// project-relative file (`"fonts/Inter-Bold.woff2"`), written as the
/// root-absolute URL the static bundle serves it at, the form the web
/// bundle's `index.html` and the dev server use for the same list. First
/// install wins. A server that never calls this keeps preloading every
/// linked font. [`DocumentOptions::preload_fonts`] overrides it for one
/// document.
pub fn install_preload_fonts(paths: Vec<String>) {
    let _ = PRELOAD_FONTS.set(paths);
}

pub use app_head::head_inner;

/// The app's own `<head>` content every page carries, when the app has
/// one: the build-ssr wrapper installs the inner HTML of the project's
/// `index.html` `<head>` here at startup. Process-global for the same
/// reason as [`PRELOAD_FONTS`].
static APP_HEAD: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// Carry `head` (the inner HTML of the app's `index.html` `<head>`, as
/// [`head_inner`] returns it) into every page this process renders, so a
/// server-rendered or exported page has the styles, meta and link tags
/// the dev document has. Elements the document writer emits for a page
/// (title, description, Open Graph, canonical, …) are de-duplicated in
/// the page's favour; see [`DocumentOptions::app_head`] for the rule.
/// First install wins. [`DocumentOptions::app_head`] overrides it for one
/// document.
pub fn install_app_head(head: String) {
    let _ = APP_HEAD.set(head);
}

/// Arm the thread-local minted-class guard from the process-global slot,
/// if one was installed. Called at the top of every render: serve mode's
/// fresh-thread-per-request means per-render install is the only correct
/// point, and export mode's single thread just re-installs idempotently.
///
/// Scanning ONLY premint.css matches the hydrating client's
/// scan-everything JS (it walks all `document.styleSheets`): the SSR
/// inline `<style>` contains no `iy-*` selectors, because preminted
/// attach bypasses `apply_style` and so never enters `head_css`.
pub(crate) fn arm_minted_class_guard_if_installed() {
    if let Some(classes) = PREMINT_CLASSES.get() {
        runtime_shared::install_minted_classes(classes.iter().cloned());
    }
}

/// `runtime_scene::Host` + the 30 capability traits on [`SsrBackend`],
/// plus the per-request-world render entries.
pub mod newcore;

/// A self-contained node handle — like a DOM node or a `UIView`, not an
/// arena index. Children splice in via interior mutability without
/// going through the backend, so a closure holding only the node can
/// attach into it.
pub type NodeRef = Rc<RefCell<HtmlNode>>;

/// One element in the accumulated HTML tree. Public only because it's
/// named by the backend's `Node` associated type; its fields are
/// private (build nodes via the capability-trait methods, not directly).
pub struct HtmlNode {
    tag: &'static str,
    /// Text content for leaf text nodes (escaped at serialization time).
    text: Option<String>,
    /// Inline CSS declaration body from `css::rules_to_css`.
    style: Option<String>,
    /// Extra attributes (e.g. `src`, `alt`) as (name, value) pairs.
    attrs: Vec<(&'static str, String)>,
    /// `true` for `ScrollView` nodes — emits `overflow: auto` ahead of
    /// any author style. Scrolling is the ScrollView primitive's job, not
    /// an `overflow` style (which the framework keeps clip-only), so this
    /// lives on the node, not in `StyleRules`. `overflow: auto` covers
    /// every [`ScrollAxis`](runtime_shared::ScrollAxis): a two-axis
    /// scroller scrolls both from first paint, and a one-axis one takes its
    /// cross-axis `hidden` when the web backend adopts the node.
    scroll: bool,
    /// `true` for the text primitive (`create_text`). A `shadow` on a text
    /// node lowers to `text-shadow` (hugging the glyphs) instead of
    /// `box-shadow`, matching the web backend; see `apply_style`.
    is_text: bool,
    /// The minted style class currently applied through
    /// `apply_style`/`apply_styled_variants` (ONE mutable styled-class
    /// slot per node — the web backend's per-node dynamic-slot model).
    /// A re-apply REPLACES this class instead of accumulating: a
    /// reactive style whose value changes between the mount-time apply
    /// and the request's flush (e.g. a scroll-spy TOC link resolving
    /// its `active` variant) must serialize wearing only the FINAL
    /// class, exactly like the live DOM after the same flush. Classes
    /// stamped via `attach_html_class` (structural markers,
    /// `ui-cq-container`) live outside this slot and are never removed.
    styled_class: Option<String>,
    /// The transform components animated values have written
    /// ([`animated`]), so a `TranslateY` write keeps a `TranslateX`.
    anim: animated::AnimatedState,
    children: Vec<NodeRef>,
}

impl HtmlNode {
    fn new(tag: &'static str) -> Self {
        Self {
            tag,
            text: None,
            style: None,
            attrs: Vec::new(),
            scroll: false,
            is_text: false,
            styled_class: None,
            anim: animated::AnimatedState::default(),
            children: Vec::new(),
        }
    }
}

/// Wrap a freshly-built node in a shareable handle.
fn nref(n: HtmlNode) -> NodeRef {
    Rc::new(RefCell::new(n))
}

/// Set (or replace) an attribute on a node.
fn set_attr(node: &NodeRef, name: &'static str, value: String) {
    let mut n = node.borrow_mut();
    if let Some(slot) = n.attrs.iter_mut().find(|(k, _)| *k == name) {
        slot.1 = value;
    } else {
        n.attrs.push((name, value));
    }
}

/// Remove an attribute from a node if present.
fn remove_attr(node: &NodeRef, name: &'static str) {
    node.borrow_mut().attrs.retain(|(k, _)| *k != name);
}

/// Write the accessibility attributes `web::a11y::apply` writes for the
/// same bag and inferred role (one table,
/// [`AccessibilityProps::dom_attributes`]): each present attribute is set,
/// each absent one removed. Every `create_*` calls it with the inferred
/// role the web backend's matching `create_*` passes, so a heading, list or
/// `aria-hidden` decoration is in the static HTML that crawlers and no-JS
/// readers see, and the hydrated element keeps what the server sent
/// (hydration adopts by tag; the client rewrites the same values).
///
/// [`AccessibilityProps::dom_attributes`]: runtime_shared::accessibility::AccessibilityProps::dom_attributes
pub(crate) fn apply_a11y_attrs(
    node: &NodeRef,
    a11y: &runtime_shared::accessibility::AccessibilityProps,
    inferred_role: Option<runtime_shared::accessibility::Role>,
) {
    for (attr, value) in a11y.dom_attributes(inferred_role) {
        match value {
            Some(value) => set_attr(node, attr, value.to_string()),
            None => remove_attr(node, attr),
        }
    }
}

/// Set a kind's keyboard attributes on `node` and remove the rest.
pub(crate) fn apply_keyboard_attrs(
    node: &NodeRef,
    kind: runtime_shared::primitives::text_input::KeyboardKind,
) {
    // The same table backend-web writes on the client
    // (`KeyboardKind::html_attrs`), so the markup hydrates unchanged.
    let set = kind.html_attrs();
    for name in runtime_shared::primitives::text_input::KeyboardKind::HTML_ATTRS {
        match set.iter().find(|(n, _)| *n == name) {
            Some((_, value)) => set_attr(node, name, (*value).to_string()),
            None => remove_attr(node, name),
        }
    }
}

/// The web backend's `enterkeyhint` for a return key, removed for `Default`.
pub(crate) fn apply_return_key_attr(node: &NodeRef, key: runtime_shared::primitives::text_input::ReturnKey) {
    match key.enterkeyhint() {
        Some(v) => set_attr(node, "enterkeyhint", v.to_string()),
        None => remove_attr(node, "enterkeyhint"),
    }
}

/// Append a space-separated class to a node's `class` attribute (so a
/// chrome handler can stamp `ui-nav-root` then `ui-nav-drawer-root` on
/// the same node, matching the live web navigator).
fn add_class(node: &NodeRef, class: &str) {
    let mut n = node.borrow_mut();
    if let Some(slot) = n.attrs.iter_mut().find(|(k, _)| *k == "class") {
        if !slot.1.split(' ').any(|c| c == class) {
            slot.1.push(' ');
            slot.1.push_str(class);
        }
    } else {
        n.attrs.push(("class", class.to_string()));
    }
}

/// Remove a single class token from a node's `class` attribute (keeps
/// the attribute, possibly empty-cleaned, and every other token).
fn remove_class(node: &NodeRef, class: &str) {
    let mut n = node.borrow_mut();
    if let Some(slot) = n.attrs.iter_mut().find(|(k, _)| *k == "class") {
        let remaining: Vec<&str> = slot.1.split(' ').filter(|c| *c != class && !c.is_empty()).collect();
        slot.1 = remaining.join(" ");
    }
    n.attrs.retain(|(k, v)| *k != "class" || !v.is_empty());
}

/// Outcome of [`set_styled_class`] — what happened to the node's
/// minted-class slot, so the backend can keep rule refcounts exact.
enum StyledClassChange {
    /// Same class as before — no ref changes.
    Unchanged,
    /// First minted class on this node.
    Fresh,
    /// Replaced a different minted class (the removed one).
    Swapped(String),
}

/// Swap the node's minted styled class (the ONE mutable slot
/// `apply_style`/`apply_styled_variants` own — see
/// [`HtmlNode::styled_class`]): removes the previously-minted class if
/// it differs, records + stamps the new one.
fn set_styled_class(node: &NodeRef, class: &str) -> StyledClassChange {
    let prev = node.borrow().styled_class.clone();
    let change = match prev {
        Some(prev) if prev == class => StyledClassChange::Unchanged,
        Some(prev) => {
            remove_class(node, &prev);
            StyledClassChange::Swapped(prev)
        }
        None => StyledClassChange::Fresh,
    };
    node.borrow_mut().styled_class = Some(class.to_string());
    add_class(node, class);
    change
}

/// Append an inline CSS declaration (`prop:value`) to a node's inline
/// style, merging with any existing one. Used for the drawer navigator's
/// per-instance `--drawer-width` custom property (see
/// `caps::DocumentOps::attach_html_style`) so the SSR first paint matches the width
/// the live web client sets on hydration.
fn add_inline_style(node: &NodeRef, prop: &str, value: &str) {
    let mut n = node.borrow_mut();
    let decl = format!("{prop}:{value}");
    match n.style.as_mut() {
        Some(existing) if !existing.is_empty() => {
            existing.push_str("; ");
            existing.push_str(&decl);
        }
        _ => n.style = Some(decl),
    }
}

/// Set (or replace) one inline declaration, keeping the others in place.
/// For values written more than once per render (an animated property);
/// [`add_inline_style`] appends.
fn set_inline_style(node: &NodeRef, prop: &str, value: &str) {
    let mut n = node.borrow_mut();
    let decl = format!("{prop}:{value}");
    let Some(existing) = n.style.as_mut().filter(|s| !s.is_empty()) else {
        n.style = Some(decl);
        return;
    };
    let prefix = format!("{prop}:");
    let mut parts: Vec<String> = existing.split("; ").map(str::to_string).collect();
    match parts.iter_mut().find(|p| p.starts_with(&prefix)) {
        Some(slot) => *slot = decl,
        None => parts.push(decl),
    }
    *existing = parts.join("; ");
}

/// `text(selectable = true)`: the inline `user-select: text` the web
/// backend's `mark_selectable` sets live.
pub(crate) fn mark_selectable(node: &NodeRef) {
    add_inline_style(node, "-webkit-user-select", "text");
    add_inline_style(node, "user-select", "text");
}

/// Take [`mark_selectable`] back off, for a live `selectable` going false.
pub(crate) fn unmark_selectable(node: &NodeRef) {
    let mut n = node.borrow_mut();
    let Some(style) = n.style.take() else { return };
    let kept: Vec<&str> = style
        .split(';')
        .map(str::trim)
        .filter(|d| !d.is_empty() && !d.starts_with("user-select:") && !d.starts_with("-webkit-user-select:"))
        .collect();
    if !kept.is_empty() {
        n.style = Some(kept.join("; "));
    }
}

fn serialize(node: &NodeRef, out: &mut String) {
    let n = node.borrow();
    out.push('<');
    out.push_str(n.tag);
    // ScrollView nodes get `overflow: auto` ahead of any author style.
    let author = n.style.as_deref().unwrap_or("");
    let style_attr: Option<String> = if n.scroll {
        Some(if author.is_empty() {
            "overflow: auto".to_string()
        } else {
            format!("overflow: auto; {author}")
        })
    } else if !author.is_empty() {
        Some(author.to_string())
    } else {
        None
    };
    if let Some(style) = &style_attr {
        out.push_str(" style=\"");
        escape_attr(style, out);
        out.push('"');
    }
    for (name, value) in &n.attrs {
        out.push(' ');
        out.push_str(name);
        out.push_str("=\"");
        escape_attr(value, out);
        out.push('"');
    }
    out.push('>');
    if is_void(n.tag) {
        return;
    }
    if let Some(text) = &n.text {
        escape_text(text, out);
    }
    for child in &n.children {
        serialize(child, out);
    }
    out.push_str("</");
    out.push_str(n.tag);
    out.push('>');
}

/// HTML void elements have no closing tag and take no children.
fn is_void(tag: &str) -> bool {
    matches!(tag, "img" | "input" | "br" | "hr" | "meta" | "link")
}

#[derive(Default)]
pub struct SsrBackend {
    root: Option<NodeRef>,
    metadata: runtime_shared::PageMetadata,
    /// Stylesheets registered via [`runtime_vocabulary::caps::DocumentOps::register_raw_css`] (e.g. the
    /// navigator layout sheet). Deduped, emitted in the document `<head>`.
    raw_css: Vec<String>,
    /// The active theme's tokens, captured from
    /// [`runtime_vocabulary::caps::StyleOps::install_tokens`] /
    /// [`runtime_vocabulary::caps::StyleOps::update_tokens`]. Emitted as
    /// a `:root { … }` block so the SSR first paint resolves
    /// `var(--token, fallback)` to the real theme value (matching the
    /// live web build, which installs the same variables at runtime).
    tokens: Vec<runtime_shared::TokenEntry>,
    /// Every palette the app declared via
    /// `caps::StyleOps::install_theme_palettes` — the inactive ones
    /// included. Emitted after the active `:root` block as
    /// `prefers-color-scheme` + `[data-theme]` rules so the served page
    /// paints the reader's theme on the FIRST frame instead of flashing
    /// the render-time one and correcting after the bundle boots. Empty
    /// for apps that declare nothing, in which case the emitted CSS is
    /// byte-identical to before.
    palettes: Vec<runtime_shared::ThemePalette>,
    /// The theme's default text font, captured from
    /// [`runtime_vocabulary::caps::StyleOps::apply_default_text_font`] (premint host driver).
    /// Emitted as `--iy-default-font` on `:root` so preminted rule
    /// bodies (`font-family: var(--iy-default-font, inherit)`) resolve
    /// on the SSR first paint exactly like the live web build.
    default_text_font: Option<runtime_shared::FontFamily>,
    /// Served URL per registered asset id (fonts/images), from
    /// [`runtime_vocabulary::caps::AssetOps::register_asset`] — or, for an `embed_asset!` image, a
    /// `data:` URI of its bytes. Fonts feed the `@font-face` rules
    /// below; image URLs are read at `create_image` time.
    asset_urls: HashMap<runtime_shared::assets::AssetId, String>,
    /// `@font-face` rules from [`runtime_vocabulary::caps::AssetOps::register_typeface`], emitted in
    /// `<head>` so the SSR first paint uses the real fonts (matching the
    /// live web build, which links the same served font files).
    font_faces: Vec<String>,
    /// Content-keyed style classes from [`runtime_vocabulary::caps::StyleOps::apply_style`]
    /// (`ui-<hash>` → declaration body), deduped — the same class+rule
    /// model the web backend uses, emitted as a `<head>` stylesheet
    /// instead of inline `style="…"`. `BTreeMap` for deterministic output.
    style_rules: std::collections::BTreeMap<String, String>,
    /// State-overlay rules (`.ui-<hash>:hover:not([disabled]){…}`,
    /// `.ui-<hash>[disabled]{…}`), keyed by `(class, precedence rank)` →
    /// `(selector suffix, body)` and emitted right after their class's
    /// base rule in `head_css`.
    ///
    /// Kept out of `style_rules` because that map orders by SELECTOR TEXT,
    /// which ranked a class's states alphabetically (`:active` < `:focus` <
    /// `:hover` < `[disabled]`) — so on the static first paint a hovered
    /// button's `:hover` rule beat its `:active` one, the opposite of the
    /// live web backend and of `StyleSheet::resolve`. The interaction rules
    /// tie on specificity, so source order is the precedence; keying by
    /// `StateBits::precedence_rank` makes it the one
    /// `runtime_shared::StateBits::PRECEDENCE` defines.
    state_rules: std::collections::BTreeMap<(String, usize), (&'static str, String)>,
    /// Responsive breakpoint overlays from 
    /// [`runtime_vocabulary::caps::StyleOps::apply_styled_variants`],
    /// emitted as `@media (min-width: …) { .ui-<hash> { … } }` rules so the
    /// SSR first paint already respects size boundaries — a mobile request
    /// gets the mobile layout in static HTML, with no JS/hydration needed
    /// to correct it. Same `css::breakpoint_media_rule` the web backend
    /// inserts at runtime, so the rule is byte-identical across both.
    ///
    /// Keyed by `{class}@{rank}` so the `BTreeMap` orders media rules
    /// **ascending by breakpoint rank within each class** — stacked
    /// min-width queries then cascade mobile-first (higher breakpoints,
    /// later in source, win on conflicting properties). Emitted AFTER the
    /// plain class rules in `head_css` so a matching `@media` overrides the
    /// base declaration.
    media_rules: std::collections::BTreeMap<String, String>,
    /// Wearer counts per minted class (how many nodes currently carry
    /// it in their [`HtmlNode::styled_class`] slot). When a re-apply
    /// swaps a node's class and the count hits zero, the superseded
    /// rule (plus its pseudo/media derivatives) is dropped from the
    /// head stylesheet — the web backend's dynamic-slot refcount model.
    /// Without this, a reactive style resolving to its final value at
    /// flush would leave the mount-time rule behind as a dead head entry.
    style_rule_refs: HashMap<String, u32>,
    /// Host-surface background captured from 
    /// [`runtime_vocabulary::caps::AppEnvOps::set_app_background`].
    /// Emitted in `<head>` as `html, body { background: …; }` so the SSR
    /// first paint matches what the web backend installs at runtime. For a
    /// `Tokenized::Token` we emit `var(--<name>)` (live-reactive after
    /// hydration via the `:root` setProperty path); for `Tokenized::Literal`
    /// we emit the resolved color value.
    app_bg: Option<runtime_shared::Tokenized<runtime_shared::Color>>,
    /// Scrollbar (thumb, track) captured from 
    /// [`runtime_vocabulary::caps::AppEnvOps::set_scrollbar_theme`].
    /// Emitted in `<head>` as `scrollbar-color` + `::-webkit-scrollbar-*`
    /// rules — same shape the web backend installs at runtime so the SSR
    /// first paint matches.
    scrollbar: Option<(
        runtime_shared::Tokenized<runtime_shared::Color>,
        runtime_shared::Tokenized<runtime_shared::Color>,
    )>,
    /// Whether the render created a portal root. `head_css` then carries
    /// `css::PORTAL_ROOT_RESET` (the root's base z-index); a page without
    /// one is byte-identical to a render that never knew about portals.
    has_portal: bool,
}

impl SsrBackend {
    pub fn new() -> Self {
        Self::default()
    }

    /// Book a node's minted-class change into the rule refcounts,
    /// dropping a superseded class's rules once nothing wears it (see
    /// [`Self::style_rule_refs`]). Node teardown does NOT decrement: a
    /// dropped node's rules stay in the head (the committed goldens pin
    /// that output).
    fn book_styled_class(&mut self, class: &str, change: StyledClassChange) {
        match change {
            StyledClassChange::Unchanged => {}
            StyledClassChange::Fresh => {
                *self.style_rule_refs.entry(class.to_string()).or_insert(0) += 1;
            }
            StyledClassChange::Swapped(prev) => {
                *self.style_rule_refs.entry(class.to_string()).or_insert(0) += 1;
                let dead = match self.style_rule_refs.get_mut(&prev) {
                    Some(n) => {
                        *n = n.saturating_sub(1);
                        *n == 0
                    }
                    None => false,
                };
                if dead {
                    self.style_rule_refs.remove(&prev);
                    // The base rule, its pseudo-class derivatives
                    // (`{class}:hover`, `{class}[disabled]`), and its
                    // media/container derivatives (`{class}@…`).
                    let pseudo_colon = format!("{prev}:");
                    let pseudo_attr = format!("{prev}[");
                    self.style_rules.retain(|k, _| {
                        k != &prev && !k.starts_with(&pseudo_colon) && !k.starts_with(&pseudo_attr)
                    });
                    self.state_rules.retain(|(class, _), _| class != &prev);
                    let media_prefix = format!("{prev}@");
                    self.media_rules.retain(|k, _| !k.starts_with(&media_prefix));
                }
            }
        }
    }

    /// Serialize the tree to an HTML string, rooted at the node passed to
    /// [`runtime_vocabulary::caps::LifecycleOps::finish`]. Empty string if nothing was mounted.
    pub fn into_html(&self) -> String {
        let mut out = String::new();
        if let Some(root) = &self.root {
            serialize(root, &mut out);
        }
        out
    }

    /// CSS for the document `<head>`, in cascade order:
    /// 1. base reset (`box-sizing`, `<button>` reset) — specificity 0, so
    ///    author classes win;
    /// 2. `@font-face` rules (real fonts on first paint);
    /// 3. the theme's `:root` token variables (so `var(--token, …)`
    ///    resolves to the real theme value, matching web);
    /// 3b. every OTHER declared palette
    ///    (`caps::StyleOps::install_theme_palettes`) as
    ///    `prefers-color-scheme` + `:root:where([data-theme=…])` blocks
    ///    carrying only the tokens that differ from (3). This is what
    ///    makes the first paint match the reader rather than the render
    ///    — without it a dark-preferring visitor sees the light palette
    ///    until the bundle boots. Empty unless the app declares
    ///    palettes, so single-theme output is byte-unchanged;
    /// 4. the portal root's base z-index (`css::PORTAL_ROOT_RESET`), only
    ///    when the render created a portal;
    /// 5. registered stylesheets (navigator layout, etc.);
    /// 6. the content-keyed per-node style classes (`apply_style`);
    /// 7. responsive `@media (min-width: …)` breakpoint overlays — LAST,
    ///    so a matching media query overrides the base class rule above it.
    pub fn head_css(&self) -> String {
        let mut out = css::base_reset_css();
        out.push_str(&self.font_faces.concat());
        out.push_str(&css::tokens_to_root_css(&self.tokens));
        // Directly after the active `:root` block, and before anything
        // that reads the variables: the alternate palettes, as
        // `prefers-color-scheme` + `[data-theme]` overrides. Deltas are
        // computed against `self.tokens`, hence the ordering.
        out.push_str(&css::theme_palettes_css(&self.tokens, &self.palettes));
        if let Some(ff) = &self.default_text_font {
            // BOTH the variable and a real, INHERITABLE `font-family`.
            //
            // The variable alone is what preminted rule bodies read
            // (`font-family: var(--iy-default-font, inherit)`), but only
            // STATIC style applications get the theme font folded into
            // their own rules (`fill_default_text_font`). A reactively
            // styled node deliberately skips that fold, so with the
            // variable alone it received no `font-family` from anywhere
            // and inherited — falling back to the browser's serif when no
            // ancestor set one, while an identically-styled static
            // sibling rendered in the theme font.
            //
            // Declaring `font-family` on `:root` is what makes the
            // "reactive nodes ride the document channel" contract in
            // `style_attach`'s dynamic branch actually true. It is
            // deliberately NOT a fold into the node's rules: folding
            // would change the minted class hash for every reactive node
            // and break SSR/live class-name parity, which is exactly why
            // the dynamic path doesn't fold. Inheritance costs no hash.
            let value = css::font_family_css_value(ff);
            out.push_str(&format!(
                ":root {{ {}: {value}; font-family: var({}); }}",
                css::DEFAULT_TEXT_FONT_VAR,
                css::DEFAULT_TEXT_FONT_VAR,
            ));
        }
        if let Some(color) = &self.app_bg {
            out.push_str(&format!(
                "html, body {{ background: {}; }}",
                color_css_value(color),
            ));
        }
        if let Some((thumb, track)) = &self.scrollbar {
            let thumb_v = color_css_value(thumb);
            let track_v = color_css_value(track);
            out.push_str(&format!(
                "html {{ scrollbar-color: {thumb_v} {track_v}; }}\
                 ::-webkit-scrollbar {{ width: 10px; height: 10px; }}\
                 ::-webkit-scrollbar-track {{ background: {track_v}; }}\
                 ::-webkit-scrollbar-thumb {{ background: {thumb_v}; border-radius: 5px; }}",
            ));
        }
        if self.has_portal {
            // Zero specificity, ahead of the minted classes, so a portal's
            // own `z_index` still wins (see the constant).
            out.push_str(css::PORTAL_ROOT_RESET);
        }
        out.push_str(&self.raw_css.concat());
        for (class, body) in &self.style_rules {
            out.push('.');
            out.push_str(class);
            out.push('{');
            out.push_str(body);
            out.push('}');
            // The class's state rules directly after its base rule, in
            // precedence order (see `state_rules`).
            let states = self
                .state_rules
                .range((class.clone(), 0)..=(class.clone(), usize::MAX));
            for (_, (pseudo, body)) in states {
                out.push('.');
                out.push_str(class);
                out.push_str(pseudo);
                out.push('{');
                out.push_str(body);
                out.push('}');
            }
        }
        for rule in self.media_rules.values() {
            out.push_str(rule);
        }
        out
    }
}

/// Render a `Tokenized<Color>` to its CSS value form: `var(--<name>)`
/// for a token reference (so live-reactive after hydration via `:root`
/// setProperty), the raw color string for a literal. Shared by SSR's
/// host-surface rules so the emitted CSS matches what the web backend
/// installs at runtime.
fn color_css_value(color: &runtime_shared::Tokenized<runtime_shared::Color>) -> String {
    match color.name() {
        Some(name) => format!("var(--{name})"),
        None => color.value().0.clone(),
    }
}



/// Escape text content: `&`, `<`, `>` (sufficient for element bodies).
fn escape_text(s: &str, out: &mut String) {
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(c),
        }
    }
}

/// Escape a double-quoted attribute value: text escapes plus `"`.
fn escape_attr(s: &str, out: &mut String) {
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(c),
        }
    }
}

// ---------------------------------------------------------------------------
// Microtask scheduler.
//
// SSR is synchronous and has no event loop, but handlers still defer
// work through `schedule_microtask` (e.g. portal placement); without an
// installed scheduler that runs INLINE, possibly inside a backend
// borrow. So SSR installs a scheduler that QUEUES microtasks, and
// `newcore::render_path` drains the queue after mount with no backend
// borrow held.
// ---------------------------------------------------------------------------

mod scheduler {
    use runtime_shared::scheduling::{ScheduleHandle, Scheduler};
    use std::cell::RefCell;
    use std::collections::VecDeque;

    thread_local! {
        static QUEUE: RefCell<VecDeque<Box<dyn FnOnce() + 'static>>> =
            RefCell::new(VecDeque::new());
    }

    struct NoopHandle;
    impl ScheduleHandle for NoopHandle {
        fn cancel(&mut self) {}
    }

    struct SsrScheduler;
    impl Scheduler for SsrScheduler {
        fn schedule_microtask(&self, f: Box<dyn FnOnce() + 'static>) {
            QUEUE.with(|q| q.borrow_mut().push_back(f));
        }
        // A static first paint has no frames or timers: drop these
        // callbacks (the live bundle drives animation on hydration), and
        // say so, so an animation settles at its target at once
        // (`AnimatedValue::animate`) instead of staying at its first
        // frame in the document.
        fn runs_frames(&self) -> bool {
            false
        }
        fn after_animation_frame(
            &self,
            _f: Box<dyn FnOnce() + 'static>,
        ) -> Box<dyn ScheduleHandle> {
            Box::new(NoopHandle)
        }
        fn after_ms(
            &self,
            _delay_ms: i32,
            _f: Box<dyn FnOnce() + 'static>,
        ) -> Box<dyn ScheduleHandle> {
            Box::new(NoopHandle)
        }
        fn raf_loop(&self, _f: Box<dyn FnMut() + 'static>) -> Box<dyn ScheduleHandle> {
            Box::new(NoopHandle)
        }
    }

    pub(crate) fn ensure_installed() {
        if !runtime_shared::scheduling::is_scheduler_installed() {
            runtime_shared::scheduling::install_scheduler(Box::new(SsrScheduler));
        }
    }

    /// Run every queued microtask (and any they enqueue) to completion.
    /// Called by `render_path` after `mount`, with no backend borrow held.
    pub(crate) fn drain() {
        loop {
            let next = QUEUE.with(|q| q.borrow_mut().pop_front());
            match next {
                Some(task) => task(),
                None => break,
            }
        }
    }
}


/// A rendered page: the body HTML (styles inline) plus the `<head>`
/// metadata an author screen declared via
/// [`runtime_shared::set_page_metadata`]. Slice that wires the page shell
/// turns `metadata` into `<title>` / `<meta>` / Open Graph tags.
pub struct RenderedPage {
    pub html: String,
    pub metadata: runtime_shared::PageMetadata,
    /// Stylesheets the render registered via
    /// [`runtime_vocabulary::caps::DocumentOps::register_raw_css`] (navigator layout sheet, etc.).
    /// [`render_document`] emits these in `<head>` so the server's first
    /// paint matches the live web layout.
    pub head_css: String,
}

/// Font URLs from the `@font-face` rules in `head_css`, in order, deduped.
/// `src:url("…")` only appears in `@font-face` (class rules use
/// `background[-image]:url(…)`), so a scan for that marker reliably yields
/// just the font files to preload.
fn font_src_urls(head_css: &str) -> Vec<&str> {
    const MARK: &str = "src:url(\"";
    let mut urls: Vec<&str> = Vec::new();
    let mut rest = head_css;
    while let Some(i) = rest.find(MARK) {
        rest = &rest[i + MARK.len()..];
        match rest.find('"') {
            Some(end) => {
                let url = &rest[..end];
                if !urls.contains(&url) {
                    urls.push(url);
                }
                rest = &rest[end..];
            }
            None => break,
        }
    }
    urls
}

/// MIME type for a font preload `<link type="…">`, by URL extension.
/// `None` for unknown extensions (the preload still works without it).
fn font_mime_type(url: &str) -> Option<&'static str> {
    let ext = url.rsplit('.').next()?;
    Some(match ext.to_ascii_lowercase().as_str() {
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "woff2" => "font/woff2",
        "woff" => "font/woff",
        _ => return None,
    })
}

fn push_meta_name(out: &mut String, name: &str, content: &str) {
    out.push_str("<meta name=\"");
    out.push_str(name);
    out.push_str("\" content=\"");
    escape_attr(content, out);
    out.push_str("\">");
}

fn push_meta_prop(out: &mut String, property: &str, content: &str) {
    out.push_str("<meta property=\"");
    out.push_str(property);
    out.push_str("\" content=\"");
    escape_attr(content, out);
    out.push_str("\">");
}

/// Wrap a [`RenderedPage`] in a complete HTML document: `<head>` with the
/// page's title / description / Open Graph tags (what crawlers and link
/// unfurlers read), and a `<body>` whose `#app` mount holds the
/// server-rendered screen.
///
/// `bundle_module` controls hydration:
/// - `None` — **just transmit the rendered screen.** No `<script>`; the
///   page is the SSR output verbatim (the right mode for SEO, link
///   unfurling, and a static preview — no JS, no duplication).
/// - `Some(path)` — also emit a module script that boots the WebBackend
///   bundle at `path` (e.g. `/pkg/website.js`), which **replaces**
///   `#app`'s contents on boot (the v1 "hydrate by replacing" path; see
///   the web backend's `finish`, which clears `#app` first). The bundle
///   must be current — an older bundle that predates that clear will
///   *append* a second copy instead of replacing.
///
/// `bundle_module` is developer-provided config, not user input.
///
/// `premint_css` links the build-time stylesheet (premint builds only).
/// Emitted independent of `bundle_module` — a `--ssg-static` page has no
/// wasm to repair anything, so the link is its ONLY source of CSS for
/// the `iy-*` classes the server stamped.
///
/// The document's `lang` is `"en"`; [`render_document_with`] takes it (and
/// the other inputs) as [`DocumentOptions`].
pub fn render_document(
    page: &RenderedPage,
    bundle_module: Option<&str>,
    extra_head: Option<&str>,
    premint_css: Option<&PremintCss>,
) -> String {
    render_document_with(
        page,
        &DocumentOptions { bundle_module, extra_head, premint_css, ..Default::default() },
    )
}

/// The inputs [`render_document_with`] takes besides the page. Each field
/// means what the same-named [`render_document`] argument does; `lang` is
/// the `<html lang>` value (a BCP 47 tag such as `en` or `fr-CA`, written
/// escaped as given).
///
/// `preload_fonts` picks the `<link rel="preload" as="font">` tags:
/// `Some(paths)` preloads exactly those project-relative files (an empty
/// slice preloads none); `None` uses the list [`install_preload_fonts`]
/// installed, and without one preloads every font the page's
/// `@font-face` rules link.
///
/// `app_head` is the inner HTML of the app's `index.html` `<head>`
/// ([`head_inner`]); `None` uses what [`install_app_head`] installed, if
/// anything. Its elements go right after the charset and viewport tags,
/// before the framework's preloads and styles (their place in the dev
/// document), filtered by this rule: the writer's `<meta charset>` always
/// wins; the app's `<meta name="viewport">` replaces the writer's
/// default; an app `<title>`, `<meta name|property>` or
/// `<link rel="canonical">` is dropped when this page's
/// [`PageMetadata`](runtime_shared::PageMetadata) writes the same key (so it fills in only what the
/// page leaves unset); a `<script>` loading the bundle (`pkg/` in its
/// `src` or body) and comments are dropped; everything else is kept
/// verbatim.
#[derive(Clone, Copy, Debug)]
pub struct DocumentOptions<'a> {
    pub bundle_module: Option<&'a str>,
    pub extra_head: Option<&'a str>,
    pub premint_css: Option<&'a PremintCss>,
    pub lang: &'a str,
    pub preload_fonts: Option<&'a [String]>,
    pub app_head: Option<&'a str>,
}

impl Default for DocumentOptions<'_> {
    /// No bundle, no extra head, no premint sheet, `lang` `"en"`, the
    /// installed font preloads: what `render_document(page, None, None,
    /// None)` writes.
    fn default() -> Self {
        DocumentOptions {
            bundle_module: None,
            extra_head: None,
            premint_css: None,
            lang: "en",
            preload_fonts: None,
            app_head: None,
        }
    }
}

/// The head elements [`render_document_with`] writes for a page with
/// metadata `m`, keyed as [`app_head`] matches them. Kept beside the
/// writer: a tag added there belongs here too.
fn page_writer_keys(m: &runtime_shared::PageMetadata) -> Vec<app_head::WriterKey> {
    use app_head::WriterKey::{Canonical, MetaName, MetaProperty, Title};
    let mut keys = Vec::new();
    if m.title.is_some() {
        keys.extend([Title, MetaProperty("og:title".into())]);
    }
    if m.description.is_some() {
        keys.extend([MetaName("description".into()), MetaProperty("og:description".into())]);
    }
    if m.og_image.is_some() {
        keys.push(MetaProperty("og:image".into()));
    }
    if m.canonical_url.is_some() {
        keys.push(Canonical);
    }
    if m.og_type.is_some() {
        keys.push(MetaProperty("og:type".into()));
    }
    if m.og_url.is_some() {
        keys.push(MetaProperty("og:url".into()));
    }
    if m.twitter_card.is_some() {
        keys.push(MetaName("twitter:card".into()));
        if m.title.is_some() {
            keys.push(MetaName("twitter:title".into()));
        }
        if m.description.is_some() {
            keys.push(MetaName("twitter:description".into()));
        }
        if m.og_image.is_some() {
            keys.push(MetaName("twitter:image".into()));
        }
    }
    if m.noindex {
        keys.push(MetaName("robots".into()));
    }
    keys
}

/// [`render_document`] with every input in one [`DocumentOptions`], so new
/// inputs (the document `lang` first) don't change its signature.
pub fn render_document_with(page: &RenderedPage, opts: &DocumentOptions<'_>) -> String {
    let DocumentOptions { bundle_module, extra_head, premint_css, lang, preload_fonts, app_head } = *opts;
    let m = &page.metadata;
    let app_head = app_head.or_else(|| APP_HEAD.get().map(String::as_str)).unwrap_or("");
    let app_elements = app_head::elements(app_head);
    let mut doc = String::from("<!DOCTYPE html>\n<html lang=\"");
    escape_attr(lang, &mut doc);
    doc.push_str("\">\n<head>");
    doc.push_str("<meta charset=\"utf-8\">");
    if !app_elements.iter().any(|e| e.writer_key() == Some(app_head::WriterKey::Viewport)) {
        doc.push_str(
            "<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">",
        );
    }
    // The app's own head (its `index.html`), minus what this page writes
    // itself: the rule on `DocumentOptions::app_head`.
    if !app_elements.is_empty() {
        let owned = page_writer_keys(m);
        for el in &app_elements {
            let dropped = el.is_bundle_script()
                || match el.writer_key() {
                    Some(app_head::WriterKey::Charset) => true,
                    Some(key) => owned.contains(&key),
                    None => false,
                };
            if !dropped {
                doc.push_str(el.html);
            }
        }
    }
    // Preload the fonts the page links, BEFORE the stylesheet that
    // references them, so the browser fetches them at top priority right
    // away. With `font-display:swap` this shrinks (ideally to zero on a
    // warm/fast connection) the window where text shows in the fallback
    // before the web font arrives — no "default font flash." Extracted
    // from the `@font-face` rules in `head_css` (`src:url("…")` only
    // appears there). `crossorigin` is mandatory: fonts are CORS-fetched
    // even same-origin, and the preload must match or it's ignored +
    // refetched (which is also why the bundle no longer re-injects its
    // own `@font-face` on hydration — see `backend-web` typeface dedup).
    // An app that chose its preloads (`preload_fonts`) gets exactly those:
    // a page linking many faces would otherwise fetch every one at top
    // priority, competing with the hero image.
    let chosen: Vec<String>;
    let urls: Vec<&str> = match preload_fonts.or_else(|| PRELOAD_FONTS.get().map(Vec::as_slice)) {
        Some(paths) => {
            chosen = paths
                .iter()
                .map(|p| if p.starts_with('/') { p.clone() } else { format!("/{p}") })
                .collect();
            chosen.iter().map(String::as_str).collect()
        }
        None => font_src_urls(&page.head_css),
    };
    for url in urls {
        doc.push_str("<link rel=\"preload\" as=\"font\" crossorigin");
        if let Some(ty) = font_mime_type(url) {
            doc.push_str(" type=\"");
            doc.push_str(ty);
            doc.push('"');
        }
        doc.push_str(" href=\"");
        escape_attr(url, &mut doc);
        doc.push_str("\">");
    }
    // Premint stylesheet link — BEFORE both inline <style>s below. The
    // ordering is load-bearing, not stylistic: engine fall-through and
    // override rules (`ui-*`, in `head_css`) must cascade AFTER premint
    // rules at their shared (0,1,0) specificity, mirroring the live web
    // document order (premint <link>, then the runtime <style>). Tag
    // shape kept in sync with `build_web::premint_css_link_tag`
    // (root-absolute href here; the `data-iy-font-families` attribute is
    // the hydrating client's typeface dedup input).
    if let Some(css) = premint_css {
        doc.push_str("<link rel=\"stylesheet\" href=\"");
        escape_attr(&css.href, &mut doc);
        doc.push('"');
        if !css.font_families.is_empty() {
            doc.push_str(" data-iy-font-families=\"");
            escape_attr(&css.font_families, &mut doc);
            doc.push('"');
        }
        doc.push('>');
    }
    // Baseline so a navigator app-shell works: no body margin, the
    // document fills the visible viewport (`css::ROOT_VIEWPORT_RESET`,
    // the rule the live web backend installs too), and the mount is a
    // flex column as tall as `body`. The navigator's body is a
    // ScrollView, so content scrolls inside it (sidebar stays put)
    // rather than the whole page scrolling. Not `100vh` on the mount:
    // that is the large viewport, which a phone browser's toolbar
    // overlaps.
    doc.push_str("<style>html,body{margin:0}");
    doc.push_str(css::ROOT_VIEWPORT_RESET);
    doc.push_str(
        "#app{display:flex;flex-direction:column;height:100%}\
         #app>*{flex:1;min-height:0}</style>",
    );
    // Stylesheets the render registered (navigator layout, etc.) — the
    // single source of truth shared with the live web backend, so the
    // first paint matches and there's no style-flash on hydration.
    if !page.head_css.is_empty() {
        doc.push_str("<style>");
        doc.push_str(&page.head_css);
        doc.push_str("</style>");
    }
    if let Some(title) = &m.title {
        doc.push_str("<title>");
        escape_text(title, &mut doc);
        doc.push_str("</title>");
        push_meta_prop(&mut doc, "og:title", title);
    }
    if let Some(desc) = &m.description {
        push_meta_name(&mut doc, "description", desc);
        push_meta_prop(&mut doc, "og:description", desc);
    }
    if let Some(img) = &m.og_image {
        push_meta_prop(&mut doc, "og:image", img);
    }
    if let Some(url) = &m.canonical_url {
        doc.push_str("<link rel=\"canonical\" href=\"");
        escape_attr(url, &mut doc);
        doc.push_str("\">");
    }
    if let Some(ty) = &m.og_type {
        push_meta_prop(&mut doc, "og:type", ty);
    }
    if let Some(url) = &m.og_url {
        push_meta_prop(&mut doc, "og:url", url);
    }
    // `twitter:*` mirrors the Open Graph values. X falls back to og:* for
    // title/description/image, but other unfurlers that read the card
    // don't, so the card brings its own copies.
    if let Some(card) = m.twitter_card {
        push_meta_name(&mut doc, "twitter:card", card.as_str());
        if let Some(title) = &m.title {
            push_meta_name(&mut doc, "twitter:title", title);
        }
        if let Some(desc) = &m.description {
            push_meta_name(&mut doc, "twitter:description", desc);
        }
        if let Some(img) = &m.og_image {
            push_meta_name(&mut doc, "twitter:image", img);
        }
    }
    if m.noindex {
        push_meta_name(&mut doc, "robots", "noindex");
    }
    // Caller-supplied head injection (favicon `<link>` tags today;
    // any other build-time-baked head metadata as it lands). Spliced
    // verbatim right before `</head>` so it sits after the framework-
    // owned tags (charset / viewport / preloads / styles / title) and
    // can override them by source order if it needs to.
    if let Some(snippet) = extra_head {
        if !snippet.is_empty() {
            doc.push_str(snippet);
        }
    }
    // Embed the viewport this page was rendered at, so a hydrating client
    // can seed the IDENTICAL value before its first render — making the
    // client's initial tree match the server's (clean DOM adoption) — then
    // read the real viewport and reactively reconcile. Without this, a
    // mobile client would render different nodes than the 1280px server
    // and adoption would diverge. See `WebBackend::hydrate`.
    doc.push_str("</head>\n<body><div id=\"app\" data-ssr-viewport=\"");
    doc.push_str(&format!("{}x{}", SSR_VIEWPORT.width as i32, SSR_VIEWPORT.height as i32));
    doc.push_str("\">");
    doc.push_str(&page.html);
    doc.push_str("</div>");
    if let Some(module) = bundle_module {
        doc.push_str("<script type=\"module\">import init from \"");
        doc.push_str(module);
        doc.push_str("\";init();</script>");
    }
    doc.push_str("</body>\n</html>");
    doc
}

/// Default viewport SSR assumes (desktop-ish). Responsive author code
/// reads `viewport_size()`; a server has no real window, so we pick a
/// sensible wide default for first paint.
const SSR_VIEWPORT: runtime_shared::ViewportSize = runtime_shared::ViewportSize::new(1280.0, 800.0);

/// Result of crawling an app's navigator hierarchy via
/// [`newcore::render_all`].
/// `pages` maps each rendered literal path (e.g. `/`, `/about`) to its
/// [`RenderedPage`]. `skipped_parameterized` lists any patterns with
/// `:placeholder` segments that the crawler skipped — those need an
/// explicit list of param values to be SSG'd (future work).
pub struct CrawlResult {
    pub pages: HashMap<String, RenderedPage>,
    pub skipped_parameterized: Vec<&'static str>,
}

/// What every page [`newcore::export_site`] writes carries besides its
/// render: the arguments [`render_document`] takes.
#[derive(Clone, Debug, Default)]
pub struct ExportOptions {
    /// The web bundle each page boots to hydrate (find a staged one with
    /// `resolve_bundle_module`). `None` writes static pages with no script.
    pub bundle_module: Option<String>,
    /// HTML spliced into every page's `<head>` (favicon links, …).
    pub extra_head: Option<String>,
    /// The premint stylesheet every page links (premint builds only; see
    /// [`resolve_premint_css`]).
    pub premint_css: Option<PremintCss>,
}

/// What [`newcore::export_site`] wrote.
#[derive(Debug)]
pub struct ExportReport {
    /// Every `index.html` written, sorted.
    pub written: Vec<std::path::PathBuf>,
    /// Route patterns with `:placeholder` segments, which the crawl
    /// cannot export without explicit parameter values.
    pub skipped_parameterized: Vec<&'static str>,
}

/// The file a static export writes route `path` to: `/` →
/// `<out>/index.html`, `/about` → `<out>/about/index.html`. One directory
/// per page, so a static host serving `index.html` as the index document
/// (S3 + CloudFront, GitHub Pages, nginx) resolves deep links with no
/// rewrite rule.
pub fn export_path(out_dir: &std::path::Path, path: &str) -> std::path::PathBuf {
    let rel = path.trim_start_matches('/').trim_end_matches('/');
    if rel.is_empty() {
        out_dir.join("index.html")
    } else {
        out_dir.join(rel).join("index.html")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use runtime_shared::accessibility::AccessibilityProps;
    use runtime_shared::{Color, Tokenized};
    // The rendering mechanism lives on the capability traits, so the
    // unit tests reach it through them; `Host` supplies the structural ops.
    use runtime_scene::Host;
    use runtime_vocabulary::caps::{
        AppEnvOps, AssetOps, DocumentOps, ExternalOps, LifecycleOps, LinkOps, PressableOps,
        ScrollOps, StyleOps, TextOps, ViewOps,
    };
    use runtime_shared::StyleRules;

    /// A `view { text }` realized through the real vocabulary handlers
    /// serializes to nested `<div><span>` markup — proving headless
    /// server execution of the author tree produces HTML end to end.
    #[test]
    fn view_with_text_renders_nested_html() {
        let html = newcore::render_to_string(|| {
            use runtime_vocabulary::builders::{text, view};
            view().child(text().content("hi")).build()
        });
        assert_eq!(html, r#"<div data-iv=""><span>hi</span></div>"#);
    }

    /// A styled-text node serializes to the nested-span structure the
    /// live web backend builds (outer `<span>`, one child `<span>` per
    /// run) with each styled run's deltas as an inline style whose
    /// tokenized colors emit as `var(--token, fallback)` — so the SSR
    /// first paint is theme-correct and hydration adopts the DOM
    /// as-is.
    #[test]
    fn styled_text_renders_run_spans_with_inline_var_styles() {
        use runtime_shared::styled_text::{TextRun, TextRunStyle};
        let runs = vec![
            TextRun::plain("the "),
            TextRun::styled(
                "ui!",
                TextRunStyle {
                    font_family: Some(runtime_shared::FontFamily::System(
                        "ui-monospace, monospace".into(),
                    )),
                    background: Some(Tokenized::token("color-surface-alt", Color("#eee".into()))),
                    ..Default::default()
                },
            ),
            TextRun::plain(" macro"),
        ];
        let html = newcore::render_to_string(move || {
            runtime_vocabulary::builders::text().runs(runs).build()
        });
        assert_eq!(
            html,
            "<span><span>the </span>\
             <span style=\"font-family: ui-monospace, monospace; \
             background-color: var(--color-surface-alt, #eee)\">ui!</span>\
             <span> macro</span></span>",
        );
    }

    /// Text content is HTML-escaped so author strings can't inject
    /// markup into the server-rendered page.
    #[test]
    fn text_content_is_escaped() {
        let html = newcore::render_to_string(|| {
            runtime_vocabulary::builders::text().content("a<b>&c").build()
        });
        assert_eq!(html, "<span>a&lt;b&gt;&amp;c</span>");
    }

    /// `apply_style` stamps a content-keyed class (`ui-<hash>`) on the
    /// node and records ONE matching rule in the head stylesheet — the
    /// same class+rule model the web backend uses, not an inline style.
    /// The class name is `css::hash_class_name(content_key)`, identical to
    /// web, and nodes sharing a style share one class/rule (dedup).
    #[test]
    fn apply_style_emits_class_and_rule() {
        let mut b = SsrBackend::new();
        let mut rules = StyleRules::default();
        rules.background = Some(Tokenized::Literal(Color("#ff0000".into())));
        let rules = Rc::new(rules);
        let expected_class = css::hash_class_name(&rules.content_key());

        let v1 = b.create_view(&AccessibilityProps::default());
        let v2 = b.create_view(&AccessibilityProps::default());
        b.apply_style(&v1, &rules);
        b.apply_style(&v2, &rules); // same style → same class, one rule

        // Both nodes carry the identical class; no inline style attr.
        let html_v1 = { let mut s = String::new(); serialize(&v1, &mut s); s };
        assert_eq!(html_v1, format!(r#"<div data-iv="" class="{expected_class}"></div>"#));

        // Exactly one deduped rule in the head stylesheet.
        let head = b.head_css();
        let rule = format!(".{expected_class}{{background: #ff0000}}");
        assert!(head.contains(&rule), "expected one rule {rule}, got: {head}");
        assert_eq!(head.matches(&format!(".{expected_class}{{")).count(), 1, "deduped");
        // Base reset is always present.
        assert!(head.contains("box-sizing: border-box"), "base reset present, got: {head}");
    }

    /// `shadow` is the BOX shadow on every node kind, and `text_shadow`
    /// is the glyph shadow — one field per CSS property. A text and a
    /// box node with identical rules therefore SHARE one class (the old
    /// single `shadow` field lowered per node kind, which forced
    /// shadowed text onto distinct `@t`-keyed classes and disqualified
    /// every shadowed sheet from preminting).
    #[test]
    fn shadow_fields_lower_one_property_each_and_classes_are_shared() {
        use runtime_shared::Shadow;
        let mut b = SsrBackend::new();
        let mut rules = StyleRules::default();
        rules.shadow = Some(Shadow { x: 1.0, y: 2.0, blur: 3.0, color: Color("#000000".into()).into() });
        rules.text_shadow =
            Some(Shadow { x: 4.0, y: 5.0, blur: 6.0, color: Color("#111111".into()).into() });
        let rules = Rc::new(rules);

        let txt = b.create_text("hi", &AccessibilityProps::default());
        let boxed = b.create_view(&AccessibilityProps::default());
        b.apply_style(&txt, &rules);
        b.apply_style(&boxed, &rules);

        // ONE shared content-keyed class for both node kinds.
        let class = css::hash_class_name(&rules.content_key());
        let txt_html = { let mut s = String::new(); serialize(&txt, &mut s); s };
        let box_html = { let mut s = String::new(); serialize(&boxed, &mut s); s };
        assert!(txt_html.contains(&class), "text node shares the class: {txt_html}");
        assert!(box_html.contains(&class), "box node shares the class: {box_html}");

        // The one rule body carries BOTH properties, each from its own field.
        let head = b.head_css();
        assert!(
            head.contains("box-shadow: 1px 2px 3px #000000"),
            "shadow → box-shadow, got: {head}"
        );
        assert!(
            head.contains("text-shadow: 4px 5px 6px #111111"),
            "text_shadow → text-shadow, got: {head}"
        );
        assert_eq!(head.matches(&format!(".{class}{{")).count(), 1, "one shared rule");
    }

    /// `apply_styled_states` emits the base rule plus a `:hover` pseudo
    /// rule, so hover styling works on the static first paint with no JS.
    #[test]
    fn apply_styled_states_emits_hover_rule() {
        use runtime_shared::StateBits;
        let mut b = SsrBackend::new();
        let v = b.create_view(&AccessibilityProps::default());
        let mut base = StyleRules::default();
        base.background = Some(Tokenized::Literal(Color("#ffffff".into())));
        let mut hover = StyleRules::default();
        hover.background = Some(Tokenized::Literal(Color("#eeeeee".into())));
        b.apply_styled_states(
            &v,
            &Rc::new(base),
            &[(StateBits::HOVERED, Rc::new(hover))],
        );
        let html = { let mut s = String::new(); serialize(&v, &mut s); s };
        let class = html
            .split("class=\"")
            .nth(1)
            .and_then(|s| s.split('"').next())
            .unwrap()
            .to_string();
        let head = b.head_css();
        assert!(head.contains(&format!(".{class}{{background: #ffffff}}")), "base rule, got: {head}");
        assert!(
            head.contains(&format!(".{class}:hover:not([disabled]){{background: #eeeeee}}")),
            "hover rule, guarded off while disabled, got: {head}"
        );
    }

    /// Bug: SSR kept state rules in the selector-text-ordered
    /// `style_rules` map, so a class's states landed alphabetically
    /// (`:active` < `:focus` < `:hover` < `[disabled]`): a hovered, pressed
    /// button's static first paint showed the hover style over the press
    /// one, and a focused, hovered field lost its focus ring — the reverse
    /// of `StyleSheet::resolve` and the live web backend. The rules must
    /// come out in `StateBits::PRECEDENCE` order (hovered < focused <
    /// pressed < disabled), and the interaction ones must not match a
    /// `[disabled]` element.
    #[test]
    fn regression_ssr_state_rules_follow_state_precedence() {
        use runtime_shared::StateBits;
        let mut b = SsrBackend::new();
        let v = b.create_view(&AccessibilityProps::default());
        let bg = |c: &str| {
            let mut r = StyleRules::default();
            r.background = Some(Tokenized::Literal(Color(c.into())));
            Rc::new(r)
        };
        b.apply_styled_states(
            &v,
            &bg("#ffffff"),
            &[
                (StateBits::HOVERED, bg("#aaaaaa")),
                (StateBits::FOCUSED, bg("#bbbbbb")),
                (StateBits::PRESSED, bg("#cccccc")),
                (StateBits::DISABLED, bg("#dddddd")),
            ],
        );
        let head = b.head_css();
        let at = |needle: &str| head.find(needle).unwrap_or_else(|| panic!("missing {needle}: {head}"));
        let hover = at(":hover:not([disabled]){background: #aaaaaa}");
        let focus = at(":focus-visible:not([disabled]){outline:none;background: #bbbbbb}");
        let active = at(":active:not([disabled]){background: #cccccc}");
        let disabled = at("[disabled]{background: #dddddd}");
        assert!(hover < focus && focus < active && active < disabled, "precedence order, got: {head}");
    }

    /// REGRESSION: re-applying a style to a node REPLACES its minted
    /// class (the web backend's one-mutable-dynamic-slot-per-node
    /// model) instead of accumulating both. The bug: a reactive style
    /// whose value changed between the mount-time apply and the
    /// request's flush (writes are staged — e.g. a scroll-spy TOC link
    /// resolving its `active` variant post-mount) serialized wearing
    /// BOTH classes, while the live DOM after the same flush carries
    /// only the final one — breaking SSG byte-parity and hydration
    /// adoption. Structural classes stamped
    /// via `attach_html_class` must survive the swap.
    #[test]
    fn regression_reapply_replaces_minted_class_keeps_structural() {
        let mut b = SsrBackend::new();
        let v = b.create_view(&AccessibilityProps::default());
        b.attach_html_class(&v, "ui-cq-container");

        let mut first = StyleRules::default();
        first.background = Some(Tokenized::Literal(Color("#111111".into())));
        let mut second = StyleRules::default();
        second.background = Some(Tokenized::Literal(Color("#222222".into())));
        let first = Rc::new(first);
        let second = Rc::new(second);
        let first_class = css::hash_class_name(&first.content_key());
        let second_class = css::hash_class_name(&second.content_key());

        b.apply_style(&v, &first);
        b.apply_style(&v, &second);

        let html = { let mut s = String::new(); serialize(&v, &mut s); s };
        assert!(
            html.contains(&format!("class=\"ui-cq-container {second_class}\"")),
            "node wears the structural class + ONLY the final minted class: {html}"
        );
        assert!(
            !html.contains(&first_class),
            "the superseded minted class must be removed: {html}"
        );

        // The superseded rule leaves the head stylesheet once nothing
        // wears it (web's dynamic-slot refcount model): a lingering
        // first-apply rule is a dead head entry.
        let head = b.head_css();
        assert!(
            !head.contains(&first_class),
            "superseded rule must be dropped from head_css: {head}"
        );
        assert!(head.contains(&second_class), "final rule stays: {head}");

        // Same contract through the variants entry (the path reactive
        // sheet styles actually take).
        let v2 = b.create_view(&AccessibilityProps::default());
        b.apply_styled_variants(&v2, &first, &[], &[], &[]);
        b.apply_styled_variants(&v2, &second, &[], &[], &[]);
        let html2 = { let mut s = String::new(); serialize(&v2, &mut s); s };
        assert!(
            html2.contains(&second_class) && !html2.contains(&first_class),
            "apply_styled_variants re-apply swaps the minted class too: {html2}"
        );

        // Shared classes survive a swap by ONE of their wearers: v2
        // still wears `second`; re-applying `first` to a third node and
        // back must not delete `second`'s rule while v2 wears it.
        let v3 = b.create_view(&AccessibilityProps::default());
        b.apply_style(&v3, &second); // second: worn by v, v2, v3
        b.apply_style(&v3, &first); // v3 swaps away; second still worn
        let head = b.head_css();
        assert!(
            head.contains(&second_class),
            "rule with remaining wearers must survive another node's swap: {head}"
        );
    }

    /// A disabled-state overlay must select on the `[disabled]`
    /// ATTRIBUTE, not the `:disabled` pseudo-class — pressables render
    /// as `<div disabled>`, which `:disabled` never matches (it only
    /// matches real form controls), so the overlay silently never
    /// applied in SSR output. Web already used `[disabled]`; this
    /// pins SSR to the shared `css::state_pseudo` fix.
    #[test]
    fn regression_ssr_disabled_overlay_uses_attribute_selector() {
        use runtime_shared::StateBits;
        let mut b = SsrBackend::new();
        let v = b.create_view(&AccessibilityProps::default());
        let mut base = StyleRules::default();
        base.background = Some(Tokenized::Literal(Color("#ffffff".into())));
        let mut disabled = StyleRules::default();
        disabled.background = Some(Tokenized::Literal(Color("#cccccc".into())));
        b.apply_styled_states(
            &v,
            &Rc::new(base),
            &[(StateBits::DISABLED, Rc::new(disabled))],
        );
        let head = b.head_css();
        assert!(
            head.contains("[disabled]{background: #cccccc}"),
            "disabled overlay must use the attribute selector, got: {head}"
        );
        assert!(
            !head.contains(":disabled"),
            "the :disabled pseudo-class is inert on div pressables, got: {head}"
        );
    }

    /// A focused-state overlay owns the focus indicator, so the SSR
    /// rule must suppress the UA outline exactly like the web backend's
    /// minted rule — otherwise the server-rendered first paint
    /// double-draws the native ring under the themed one until
    /// hydration replaces the sheet.
    #[test]
    fn regression_ssr_focus_overlay_suppresses_ua_outline() {
        use runtime_shared::StateBits;
        let mut b = SsrBackend::new();
        let v = b.create_view(&AccessibilityProps::default());
        let mut base = StyleRules::default();
        base.background = Some(Tokenized::Literal(Color("#ffffff".into())));
        let mut focused = StyleRules::default();
        focused.background = Some(Tokenized::Literal(Color("#ddddff".into())));
        b.apply_styled_states(
            &v,
            &Rc::new(base),
            &[(StateBits::FOCUSED, Rc::new(focused))],
        );
        let head = b.head_css();
        assert!(
            head.contains(":focus-visible:not([disabled]){outline:none;background: #ddddff}"),
            "focus overlay must prepend outline:none, got: {head}"
        );
    }

    /// `apply_styled_variants` emits the base rule plus an
    /// `@media (min-width: …)` rule per breakpoint overlay — so the SSR
    /// first paint already respects size boundaries (the whole point:
    /// a mobile request gets the mobile layout in static HTML). This is
    /// the SSR fix for the "sidebar pinned on initial mobile render" bug.
    #[test]
    fn apply_styled_variants_emits_breakpoint_media_rule() {
        use runtime_shared::{Breakpoint, Length};
        let mut b = SsrBackend::new();
        let v = b.create_view(&AccessibilityProps::default());

        // Mobile-first base width; widen at md and again at lg. Pass the
        // overlays out of rank order to prove emission order is by rank,
        // not call order.
        let mut base = StyleRules::default();
        base.width = Some(Tokenized::Literal(Length::Px(100.0)));
        let mut md = StyleRules::default();
        md.width = Some(Tokenized::Literal(Length::Px(500.0)));
        let mut lg = StyleRules::default();
        lg.width = Some(Tokenized::Literal(Length::Px(900.0)));

        b.apply_styled_variants(
            &v,
            &Rc::new(base),
            &[],
            &[
                (Breakpoint::Lg, Rc::new(lg)),
                (Breakpoint::Md, Rc::new(md)),
            ],
            &[],
        );

        let html = { let mut s = String::new(); serialize(&v, &mut s); s };
        let class = html
            .split("class=\"")
            .nth(1)
            .and_then(|s| s.split('"').next())
            .unwrap()
            .to_string();

        let head = b.head_css();
        // Base (mobile) rule.
        assert!(head.contains(&format!(".{class}{{width: 100px}}")), "base rule, got: {head}");
        // One @media rule per overlay, wrapping the same class.
        assert!(
            head.contains(&format!("@media (min-width: 768px) {{ .{class} {{ width: 500px }} }}")),
            "md media rule, got: {head}"
        );
        assert!(
            head.contains(&format!("@media (min-width: 1024px) {{ .{class} {{ width: 900px }} }}")),
            "lg media rule, got: {head}"
        );
        // Mobile-first cascade: the md (768) rule must precede the lg
        // (1024) rule in source so higher breakpoints win at matching widths.
        let md_at = head.find("min-width: 768px").expect("md present");
        let lg_at = head.find("min-width: 1024px").expect("lg present");
        assert!(md_at < lg_at, "md media rule must come before lg (ascending). head: {head}");
        // And both media rules come AFTER the base class rule.
        let base_at = head.find(&format!(".{class}{{width: 100px}}")).expect("base present");
        assert!(base_at < md_at, "base class rule must precede the media rules. head: {head}");
    }

    /// `apply_styled_variants` emits an `@container (min-width: …)` rule per
    /// container overlay (ascending by threshold), and `mark_container`
    /// tags the containment context with `container-type: inline-size` — so
    /// the SSR first paint already carries the container-responsive layout.
    #[test]
    fn apply_styled_variants_emits_container_query_rule() {
        use runtime_shared::Length;
        let mut b = SsrBackend::new();
        let container = b.create_view(&AccessibilityProps::default());
        b.mark_container(&container);
        let v = b.create_view(&AccessibilityProps::default());

        let mut base = StyleRules::default();
        base.width = Some(Tokenized::Literal(Length::Px(100.0)));
        let mut small = StyleRules::default();
        small.width = Some(Tokenized::Literal(Length::Px(500.0)));
        let mut large = StyleRules::default();
        large.width = Some(Tokenized::Literal(Length::Px(900.0)));

        // Pass out of threshold order to prove emission sorts ascending.
        b.apply_styled_variants(
            &v,
            &Rc::new(base),
            &[],
            &[],
            &[(600.0, Rc::new(large)), (300.0, Rc::new(small))],
        );

        let html = { let mut s = String::new(); serialize(&v, &mut s); s };
        let class = html
            .split("class=\"")
            .nth(1)
            .and_then(|s| s.split('"').next())
            .unwrap()
            .to_string();

        let head = b.head_css();
        assert!(head.contains(&format!(".{class}{{width: 100px}}")), "base rule, got: {head}");
        assert!(
            head.contains(&format!(
                "@container (min-width: 300px) {{ .{class} {{ width: 500px }} }}"
            )),
            "300px container rule, got: {head}"
        );
        assert!(
            head.contains(&format!(
                "@container (min-width: 600px) {{ .{class} {{ width: 900px }} }}"
            )),
            "600px container rule, got: {head}"
        );
        // Mobile-first cascade: lower threshold precedes higher in source.
        let small_at = head.find("min-width: 300px").expect("300 present");
        let large_at = head.find("min-width: 600px").expect("600 present");
        assert!(small_at < large_at, "300px rule must precede 600px (ascending). head: {head}");
        // The containment context carries `container-type: inline-size`.
        assert!(
            head.contains(&format!(".{} {{ container-type: inline-size }}", css::CONTAINER_TYPE_CLASS))
                || head.contains(&format!(".{}{{container-type: inline-size}}", css::CONTAINER_TYPE_CLASS)),
            "container-type rule present, got: {head}"
        );
        // And the container node wears the marker class.
        let chtml = { let mut s = String::new(); serialize(&container, &mut s); s };
        assert!(chtml.contains(css::CONTAINER_TYPE_CLASS), "container node wears marker class, got: {chtml}");
    }

    /// `create_pressable` is a clickable `<div>` with button a11y,
    /// matching the web pressable. It carries NO inline cursor — `cursor`
    /// is an author/component style property now (`StyleRules::cursor`),
    /// so the static paint and the live web pressable agree (neither
    /// stamps an inline cursor) and hydration adoption stays consistent.
    #[test]
    fn create_pressable_has_role_and_no_inline_cursor() {
        let mut b = SsrBackend::new();
        let node = b.create_pressable(Rc::new(|| {}), &AccessibilityProps::default());
        let html = { let mut s = String::new(); serialize(&node, &mut s); s };
        assert!(
            !html.contains("cursor"),
            "no framework-imposed inline cursor (it's a style property now), got: {html}"
        );
        assert!(html.contains(r#"role="button""#), "button role, got: {html}");
        assert!(html.contains(r#"tabindex="0""#), "focusable, got: {html}");
    }

    /// Regression: the SSR pressable dropped its `AccessibilityProps`, so a
    /// server-rendered `Button(accessibility_label = "Backspace")` /
    /// labelled IconButton was announced by its glyph (or nothing) until
    /// hydration. It carries the same `aria-label` / `title` /
    /// `aria-hidden` the web backend's `a11y::apply` writes.
    #[test]
    fn regression_ssr_pressable_carries_accessible_name() {
        let mut b = SsrBackend::new();
        let a11y = AccessibilityProps {
            label: Some("Back \"space\"".into()),
            hint: Some("Deletes one digit".into()),
            ..Default::default()
        };
        let node = b.create_pressable(Rc::new(|| {}), &a11y);
        let html = { let mut s = String::new(); serialize(&node, &mut s); s };
        assert!(html.contains(r#"aria-label="Back &quot;space&quot;""#), "escaped accessible name, got: {html}");
        assert!(html.contains(r#"title="Deletes one digit""#), "hint maps to title like web, got: {html}");
        assert!(!html.contains("aria-hidden"), "not hidden, got: {html}");

        let hidden = AccessibilityProps { hidden: true, ..Default::default() };
        let node = b.create_pressable(Rc::new(|| {}), &hidden);
        let html = { let mut s = String::new(); serialize(&node, &mut s); s };
        assert!(html.contains(r#"aria-hidden="true""#), "got: {html}");
        assert!(!html.contains("aria-label"), "no name when none given, got: {html}");
    }

    /// LumiTask #3782: a server-rendered view dropped its accessibility
    /// props, so a sidebar's navigation landmark (and any labelled view)
    /// was missing from the first paint. A view writes the web view's ARIA
    /// attributes; a pressable writes `aria-current` for the current page.
    #[test]
    fn regression_ssr_view_carries_navigation_landmark_and_current_page() {
        use runtime_shared::accessibility::{AccessibilityTraits, Role};
        let mut b = SsrBackend::new();
        let html_of = |node: &NodeRef| { let mut s = String::new(); serialize(node, &mut s); s };
        let nav = AccessibilityProps { role: Some(Role::Navigation), label: Some("Main".into()), ..Default::default() };
        let html = html_of(&b.create_view(&nav));
        assert!(html.contains(r#"role="navigation""#), "landmark role, got: {html}");
        assert!(html.contains(r#"aria-label="Main""#), "landmark name, got: {html}");
        assert!(!html.contains("tabindex"), "a landmark isn't focusable, got: {html}");

        let plain = html_of(&b.create_view(&AccessibilityProps::default()));
        assert!(!plain.contains("role=") && !plain.contains("aria-"), "a plain view stays bare, got: {plain}");

        let current = AccessibilityProps { traits: AccessibilityTraits::CURRENT, ..Default::default() };
        let html = html_of(&b.create_pressable(Rc::new(|| {}), &current));
        assert!(html.contains(r#"aria-current="page""#), "current page, got: {html}");
    }

    /// A reactive `when`/`switch`/`each` anchor is `display: contents`
    /// (layout-transparent), matching web — so a `position: sticky` child
    /// keeps the real parent as its containing block and keeps sticking.
    #[test]
    fn reactive_anchor_is_display_contents() {
        let mut b = SsrBackend::new();
        let node = b.create_anchor();
        let html = { let mut s = String::new(); serialize(&node, &mut s); s };
        assert_eq!(html, r#"<div style="display: contents"></div>"#);
    }

    /// REGRESSION: `create_element("canvas")` must emit a real `<canvas>`, not
    /// the `div` fallback. This is the enabler for GPU-external SSR: an SSR
    /// external handler emits the host `<canvas>` the web graphics primitive
    /// adopts via `hydrate_next("canvas")`. Before the fix `"canvas"` fell to
    /// the `_ => "div"` arm, so SSR served a `<div>` the client couldn't adopt
    /// (tag mismatch → the first hydration divergence + cascade).
    #[test]
    fn create_element_canvas_emits_canvas_not_div() {
        let mut b = SsrBackend::new();
        let node = b.create_element("canvas");
        let html = { let mut s = String::new(); serialize(&node, &mut s); s };
        assert_eq!(html, "<canvas></canvas>");
        // Contrast: an unknown tag still falls back to div (the intern is
        // deliberate, not a blanket passthrough).
        let div = b.create_element("marquee");
        let dhtml = { let mut s = String::new(); serialize(&div, &mut s); s };
        assert_eq!(dhtml, "<div></div>");
    }

    /// REGRESSION (before/after) — a GPU external (canvas) SSR-renders its HOST
    /// element only when its scene handler is registered. This is exactly the
    /// mechanism `canvas_core::register_ssr` uses (a local marker prim
    /// stands in here so `backend-ssr` stays SDK-free):
    ///
    /// * BEFORE (no handler): the caps fallback `create_external` emits
    ///   `<div>` — the tag the `<canvas>`-expecting web `graphics` primitive
    ///   can't adopt, so hydration diverges at the first node and cascades.
    ///   (This is also the whole reason `create_external` stays overridden:
    ///   the caps DEFAULT would `unimplemented!()`-panic.)
    /// * AFTER (registered handler): SSR emits the real `<canvas>` the client
    ///   adopts via `hydrate_next("canvas")`; the GPU surface attaches
    ///   post-hydration.
    #[test]
    fn external_gpu_host_ssr_renders_canvas_only_with_handler() {
        use std::any::{Any, TypeId};
        use std::rc::Rc;

        struct GpuCanvas; // stand-in for canvas_core::CanvasProps

        // BEFORE: nothing registered → the generic `<div>` fallback.
        let mut b = SsrBackend::new();
        let payload: Rc<dyn Any> = Rc::new(GpuCanvas);
        let before = b.create_external(
            TypeId::of::<GpuCanvas>(),
            "gpu-canvas",
            &payload,
            &AccessibilityProps::default(),
        );
        let before_html = { let mut s = String::new(); serialize(&before, &mut s); s };
        assert_eq!(before_html, "<div></div>", "no SSR handler → the un-adoptable div");

        // AFTER: register the host handler on the scene registry (what
        // `canvas_core::register_ssr` does) and render through it.
        let html = newcore::render_path_with(
            "/",
            |registry| {
                registry.register::<GpuCanvas, _>(|cx, _payload, _children| {
                    cx.backend().borrow_mut().create_element("canvas")
                });
            },
            || runtime_scene::item(GpuCanvas, Vec::new()),
        );
        assert_eq!(html.html, "<canvas></canvas>", "host handler → adoptable <canvas>");
    }

    /// `create_link` resets the browser's anchor defaults (so links don't
    /// render blue/underlined) — same inline reset the web link uses.
    #[test]
    fn create_link_applies_anchor_reset() {
        use runtime_shared::primitives::link::LinkConfig;
        let mut b = SsrBackend::new();
        let config = LinkConfig {
            route: "about",
            url: "/about".to_string(),
            external: false,
            new_tab: false,
            on_activate: Rc::new(|| {}),
        };
        let node = b.create_link(config, &AccessibilityProps::default());
        let html = { let mut s = String::new(); serialize(&node, &mut s); s };
        assert!(html.contains("text-decoration: none"), "anchor reset, got: {html}");
        assert!(html.contains(r#"href="/about""#), "href, got: {html}");
    }

    /// #3863: the server writes the same `target` as the client's anchor,
    /// from `LinkConfig::new_tab`. A `mailto:` link (`new_tab` false)
    /// gets none, so it doesn't open a blank tab before hydration either;
    /// an in-app link the author sent to a new tab gets one.
    #[test]
    fn regression_mailto_and_tel_links_opened_a_blank_new_tab() {
        use runtime_shared::primitives::link::{LinkConfig, LinkTarget};
        let html_of = |url: &str, external: bool, target: LinkTarget| {
            let mut b = SsrBackend::new();
            let config = LinkConfig {
                route: "",
                url: url.to_string(),
                external,
                new_tab: target.opens_new_tab(url, external),
                on_activate: Rc::new(|| {}),
            };
            let node = b.create_link(config, &AccessibilityProps::default());
            let mut s = String::new();
            serialize(&node, &mut s);
            s
        };
        let mail = html_of("mailto:a@b.co", true, LinkTarget::Auto);
        assert!(!mail.contains("target="), "a mailto link stays in this tab: {mail}");
        let web = html_of("https://x.dev", true, LinkTarget::Auto);
        assert!(web.contains(r#"target="_blank""#) && web.contains("noopener"), "{web}");
        let same = html_of("https://x.dev/a.pdf", true, LinkTarget::SameWindow);
        assert!(!same.contains("target="), "{same}");
        let in_app = html_of("/about", false, LinkTarget::NewTab);
        assert!(in_app.contains(r#"target="_blank""#), "{in_app}");
    }

    /// Regression: on native every node is a flex column; on web a container
    /// whose own style set no flex-container property was a block box, so a
    /// child's `flex-grow` / percentage height did nothing and the same layout
    /// collapsed on web only (nav-showcase's navigator outlets). Every
    /// container that holds author children carries the marker, and the head
    /// carries the one rule that makes a marked element a flex column.
    #[test]
    fn regression_views_are_flex_columns_like_native() {
        use runtime_shared::primitives::link::LinkConfig;
        let mut b = SsrBackend::new();
        let a11y = AccessibilityProps::default();
        let link = LinkConfig {
            route: "about",
            url: "/about".to_string(),
            external: false,
            new_tab: false,
            on_activate: Rc::new(|| {}),
        };
        let nodes = [
            ("view", b.create_view(&a11y)),
            ("pressable", b.create_pressable(Rc::new(|| {}), &a11y)),
            ("scroll_view", b.create_scroll_view(runtime_shared::ScrollAxis::Vertical, None, &a11y)),
            ("link", b.create_link(link, &a11y)),
        ];
        for (kind, node) in &nodes {
            let html = { let mut s = String::new(); serialize(node, &mut s); s };
            assert!(html.contains(r#"data-iv="""#), "{kind} carries the flex-column marker: {html}");
        }
        assert!(
            b.head_css().contains(css::VIEW_FLEX_RESET),
            "the head carries the rule the marker selects"
        );
    }

    /// A scroll view that scrolls along X carries the marker
    /// `css::HSCROLL_CONTENT_RESET` selects (its content is as wide as what
    /// it holds, as on native); a vertical one does not.
    #[test]
    fn regression_horizontal_scroll_view_marks_its_content_axis() {
        use runtime_shared::ScrollAxis;
        let mut b = SsrBackend::new();
        let a11y = AccessibilityProps::default();
        let marker = format!(r#"{}="""#, css::HSCROLL_MARKER_ATTR);
        for (axis, marked) in
            [(ScrollAxis::Horizontal, true), (ScrollAxis::Both, true), (ScrollAxis::Vertical, false)]
        {
            let node = b.create_scroll_view(axis, None, &a11y);
            let html = { let mut s = String::new(); serialize(&node, &mut s); s };
            assert_eq!(html.contains(&marker), marked, "{axis:?}: {html}");
        }
        assert!(b.head_css().contains(css::HSCROLL_CONTENT_RESET));
    }

    /// `render_document` wraps the body + metadata into a full HTML doc:
    /// `<head>` carries the title / description / OG tags unfurlers read,
    /// the body holds the SSR markup in `#app`, and a module script loads
    /// the real bundle.
    #[test]
    fn render_document_emits_head_and_shell() {
        let page = RenderedPage {
            html: "<div>hi</div>".into(),
            metadata: runtime_shared::PageMetadata {
                title: Some("Home".into()),
                description: Some("welcome".into()),
                og_image: Some("/og.png".into()),
                ..Default::default()
            },
            head_css: ".x{color:red}".into(),
        };
        let doc = render_document(&page, Some("/pkg/app.js"), None, None);

        assert!(doc.starts_with("<!DOCTYPE html>"));
        assert!(doc.contains("<title>Home</title>"));
        assert!(doc.contains(r#"<meta property="og:title" content="Home">"#));
        assert!(doc.contains(r#"<meta name="description" content="welcome">"#));
        assert!(doc.contains(r#"<meta property="og:image" content="/og.png">"#));
        assert!(doc.contains(r#"<div id="app" data-ssr-viewport="1280x800"><div>hi</div></div>"#));
        assert!(doc.contains(r#"import init from "/pkg/app.js";init();"#));
        // Registered stylesheets are emitted in <head>.
        assert!(doc.contains("<style>.x{color:red}</style>"));
        // The defaults: lang en, and no share tags nobody set.
        assert!(doc.contains("<html lang=\"en\">"));
        for absent in ["og:type", "og:url", "twitter:", "robots"] {
            assert!(!doc.contains(absent), "{absent} written though unset");
        }
    }

    /// T-4's unit half: the share tags, `noindex` and the document `lang`.
    #[test]
    fn render_document_with_writes_share_tags_lang_and_noindex() {
        let page = RenderedPage {
            html: String::new(),
            metadata: runtime_shared::PageMetadata {
                title: Some("Pricing · Acme".into()),
                description: Some("Plans & prices".into()),
                og_image: Some("https://acme.test/og.png".into()),
                canonical_url: Some("https://acme.test/pricing".into()),
                og_type: Some("website".into()),
                og_url: Some("https://acme.test/pricing".into()),
                twitter_card: Some(runtime_shared::TwitterCard::SummaryLargeImage),
                noindex: true,
            },
            head_css: String::new(),
        };
        let doc = render_document_with(&page, &DocumentOptions { lang: "fr-CA", ..Default::default() });
        assert!(doc.contains("<html lang=\"fr-CA\">"));
        assert!(doc.contains("<title>Pricing · Acme</title>"));
        assert!(doc.contains(r#"<meta property="og:type" content="website">"#));
        assert!(doc.contains(r#"<meta property="og:url" content="https://acme.test/pricing">"#));
        assert!(doc.contains(r#"<link rel="canonical" href="https://acme.test/pricing">"#));
        assert!(doc.contains(r#"<meta name="twitter:card" content="summary_large_image">"#));
        assert!(doc.contains(r#"<meta name="twitter:title" content="Pricing · Acme">"#));
        assert!(doc.contains(r#"<meta name="twitter:description" content="Plans &amp; prices">"#));
        assert!(doc.contains(r#"<meta name="twitter:image" content="https://acme.test/og.png">"#));
        assert!(doc.contains(r#"<meta name="robots" content="noindex">"#));
        // Every tag stays inside <head>.
        let head_end = doc.find("</head>").unwrap();
        assert!(doc.find("robots").unwrap() < head_end);
    }

    /// `render_document` is `render_document_with` at lang `en`, byte for byte.
    #[test]
    fn render_document_matches_render_document_with_defaults() {
        let page = RenderedPage {
            html: "<p>x</p>".into(),
            metadata: runtime_shared::PageMetadata { title: Some("T".into()), ..Default::default() },
            head_css: String::new(),
        };
        let old = render_document(&page, Some("/pkg/a.js"), Some("<link rel=\"icon\">"), None);
        let new = render_document_with(
            &page,
            &DocumentOptions {
                bundle_module: Some("/pkg/a.js"),
                extra_head: Some("<link rel=\"icon\">"),
                ..Default::default()
            },
        );
        assert_eq!(old, new);
    }

    /// A model-supplied `lang` can't break out of the attribute.
    #[test]
    fn render_document_with_escapes_lang() {
        let page = RenderedPage { html: String::new(), metadata: Default::default(), head_css: String::new() };
        let doc = render_document_with(&page, &DocumentOptions { lang: "en\"><script>", ..Default::default() });
        assert!(!doc.contains("<script>"));
        assert!(doc.contains("<html lang=\"en&quot;&gt;&lt;script&gt;\">"));
    }

    /// With no bundle module, the document is the rendered screen only —
    /// no `<script>` (pure SSR preview / SEO, no hydration).
    #[test]
    fn render_document_without_bundle_omits_script() {
        let page = RenderedPage {
            html: "<div>hi</div>".into(),
            metadata: Default::default(),
            head_css: String::new(),
        };
        let doc = render_document(&page, None, None, None);
        assert!(doc.contains(r#"<div id="app" data-ssr-viewport="1280x800"><div>hi</div></div>"#));
        assert!(!doc.contains("<script"), "no bundle => no script, got: {doc}");
    }

    /// The SSR shell fills the visible viewport, as the live web backend
    /// does: `100dvh` (with a `100%` fallback) on html/body and the mount
    /// at `100%` of body. A `100vh` mount is the large viewport, so iOS
    /// Safari's toolbar covered the bottom of the first paint.
    #[test]
    fn regression_ios_toolbar_clip_ssr_shell_fills_dynamic_viewport() {
        let page = RenderedPage {
            html: String::new(),
            metadata: Default::default(),
            head_css: String::new(),
        };
        let doc = render_document(&page, None, None, None);
        assert!(doc.contains(css::ROOT_VIEWPORT_RESET), "got: {doc}");
        assert!(!doc.contains("100vh"), "mount must not use the large viewport: {doc}");
        assert!(doc.contains("#app{display:flex;flex-direction:column;height:100%}"));
    }

    /// `font_src_urls` extracts ONLY `@font-face` `src:url(…)` — never a
    /// class rule's `background-image:url(…)` — so we preload fonts and
    /// nothing else.
    #[test]
    fn font_src_urls_extracts_only_font_face_srcs() {
        let css = "@font-face{font-weight:400;src:url(\"/fonts/A.ttf\") format(\"truetype\");}\
                   @font-face{font-weight:700;src:url(\"/fonts/B.ttf\");}\
                   .c{background-image:url(\"/img/x.png\")}";
        assert_eq!(font_src_urls(css), vec!["/fonts/A.ttf", "/fonts/B.ttf"]);
    }

    /// `extra_head` lets callers (the SSR wrapper binary, today) splice
    /// favicon `<link>` tags — baked at build time from
    /// `[package.metadata.idealyst.app.icon]` — into the document so
    /// every SSR-rendered page references the same icon set the
    /// `static_dir` path serves. The injection lands inside `<head>`,
    /// before the closing tag, after the framework-owned metadata.
    #[test]
    fn render_document_splices_extra_head_inside_head() {
        let page = RenderedPage {
            html: "<div>hi</div>".into(),
            metadata: Default::default(),
            head_css: String::new(),
        };
        let snippet =
            r#"<link rel="icon" type="image/x-icon" href="/favicon.ico" sizes="16x16">"#;
        let doc = render_document(&page, None, Some(snippet), None);
        assert!(
            doc.contains(snippet),
            "extra_head snippet must appear in the document, got: {doc}",
        );
        let snippet_pos = doc.find(snippet).unwrap();
        let head_close = doc.find("</head>").unwrap();
        assert!(
            snippet_pos < head_close,
            "extra_head must land BEFORE </head> (got snippet at {snippet_pos}, </head> at {head_close})",
        );
    }

    /// Empty `extra_head` must produce no change — equivalent to
    /// passing `None`. Lets the SSR wrapper always emit
    /// `Some(EXTRA_HEAD.to_string())` without conditional code paths
    /// for projects without an icon block.
    #[test]
    fn render_document_empty_extra_head_is_noop() {
        let page = RenderedPage {
            html: "<div>hi</div>".into(),
            metadata: Default::default(),
            head_css: String::new(),
        };
        let with_none = render_document(&page, None, None, None);
        let with_empty = render_document(&page, None, Some(""), None);
        assert_eq!(with_none, with_empty);
    }

    /// `DocumentOptions::preload_fonts` preloads exactly the chosen files,
    /// root-absolute, in place of every linked `@font-face` font; an empty
    /// list preloads none.
    #[test]
    fn document_preload_fonts_replaces_the_linked_fonts() {
        let page = RenderedPage {
            html: String::new(),
            metadata: Default::default(),
            head_css: "@font-face{font-family:\"P\";src:url(\"/fonts/P-Regular.woff2\")}\
                       @font-face{font-family:\"P\";src:url(\"/fonts/P-Italic.woff2\")}"
                .into(),
        };
        let chosen = vec!["fonts/P-Regular.woff2".to_string()];
        let doc = render_document_with(&page, &DocumentOptions { preload_fonts: Some(&chosen), ..Default::default() });
        assert!(
            doc.contains(r#"<link rel="preload" as="font" crossorigin type="font/woff2" href="/fonts/P-Regular.woff2">"#),
            "{doc}"
        );
        assert_eq!(doc.matches("rel=\"preload\"").count(), 1, "{doc}");
        let none = render_document_with(&page, &DocumentOptions { preload_fonts: Some(&[]), ..Default::default() });
        assert!(!none.contains("rel=\"preload\""), "{none}");
    }

    /// `render_document` preloads each linked font (with `crossorigin` +
    /// type, before the stylesheet) so the web font is ready by first
    /// paint — but does NOT preload non-font URLs (background images).
    /// REGRESSION GUARD: the preload must carry `crossorigin` or it's
    /// ignored and the font is fetched twice (the bug we hit).
    #[test]
    fn render_document_preloads_fonts_not_other_urls() {
        let page = RenderedPage {
            html: "<div>hi</div>".into(),
            metadata: Default::default(),
            head_css: "@font-face{font-family:\"Inter\";font-weight:400;font-display:swap;\
                       src:url(\"/fonts/Inter-Regular.ttf\") format(\"truetype\");}\
                       .x{background-image:url(\"/img/bg.png\")}"
                .into(),
        };
        let doc = render_document(&page, Some("/pkg/app.js"), None, None);
        assert!(
            doc.contains(
                r#"<link rel="preload" as="font" crossorigin type="font/ttf" href="/fonts/Inter-Regular.ttf">"#
            ),
            "font preload (with crossorigin) missing; got: {doc}"
        );
        assert_eq!(
            doc.matches("rel=\"preload\"").count(),
            1,
            "exactly one preload — the font, not the background image"
        );
    }

    /// REGRESSION GUARD: SSR must NEVER render the body of an
    /// `Element::Lazy`. On native targets the chunk's loader resolves
    /// synchronously on first poll (the chunk's `async fn` is just a
    /// regular fn compiled into the binary) — so if the trait default
    /// (`true`) wins through, the server emits the chunk's body. The
    /// client then hydrates that body against its own client-side
    /// placeholder, the tag-classes diverge, and the whole subtree
    /// remounts (cratering things like the home page's wgpu Simulator).
    /// The fix is this override returning `false`; this test pins it.
    #[test]
    fn renders_lazy_chunks_returns_false() {
        let b = SsrBackend::new();
        assert!(
            !b.renders_lazy_chunks(),
            "SSR must keep Element::Lazy at the placeholder (server can't paint \
             a lazy body; the live client loads the chunk after hydrating)"
        );
    }

    /// Theme tokens delivered via `install_tokens` are emitted as a
    /// The premint host driver publishes the theme's default text font
    /// through `apply_default_text_font`; SSR must emit it as the
    /// `--iy-default-font` `:root` variable so preminted rule bodies
    /// (`font-family: var(--iy-default-font, inherit)`) resolve on the
    /// server-rendered first paint. `None` clears it.
    #[test]
    fn regression_ssr_default_text_font_emits_root_variable() {
        let mut b = SsrBackend::new();
        b.apply_default_text_font(Some(&runtime_shared::FontFamily::System("Inter".into())));
        let head = b.head_css();
        assert!(
            head.contains("--iy-default-font: Inter;"),
            "default font var missing from head css: {head}"
        );

        b.apply_default_text_font(None);
        let head = b.head_css();
        assert!(
            !head.contains("--iy-default-font"),
            "cleared default font must not emit: {head}"
        );
    }

    /// A node whose style is attached REACTIVELY never gets the theme
    /// font folded into its own rules — `style_attach`'s dynamic branch
    /// deliberately skips `fill_default_text_font`, because folding
    /// would change the minted class hash and break SSR/live class-name
    /// parity. Its only supply is CSS inheritance from the document
    /// root.
    ///
    /// Publishing only the `--iy-default-font` VARIABLE does not supply
    /// it: the variable is read exclusively by PREMINTED rule bodies
    /// (`font-family: var(--iy-default-font, inherit)`), and the base
    /// reset declares `font-family` only on `:where(input, textarea)`.
    /// So with the variable alone these nodes inherited past the root
    /// and rendered in the browser's serif fallback, while an
    /// identically-styled STATIC sibling — whose class carries the
    /// folded font — rendered in the theme font.
    ///
    /// The document root must therefore declare a real, inheritable
    /// `font-family`, not just the variable. See the dynamic-branch
    /// comment in `runtime_vocabulary::style_attach`.
    #[test]
    fn regression_reactive_styled_node_inherits_theme_font() {
        let mut b = SsrBackend::new();
        b.apply_default_text_font(Some(&runtime_shared::FontFamily::System(
            "Inter, sans-serif".into(),
        )));
        let head = b.head_css();

        // The `:root` block must declare an inheritable font-family, not
        // merely define the custom property.
        let root_block = head
            .split(":root {")
            .find(|s| s.contains("--iy-default-font"))
            .and_then(|s| s.split('}').next())
            .unwrap_or_default()
            .to_string();
        assert!(
            root_block.contains("font-family:"),
            "the :root block must declare an inheritable font-family so \
             reactively-styled nodes (which never fold it) inherit the theme \
             font instead of the browser serif fallback; got: {head}"
        );

        // And it must resolve to the theme font, not some other stack.
        assert!(
            root_block.contains("Inter, sans-serif"),
            "the inherited font must be the theme's: {head}"
        );

        // Clearing removes the declaration too — otherwise the root keeps
        // pointing at an undefined variable.
        b.apply_default_text_font(None);
        let head = b.head_css();
        assert!(
            !head.contains("--iy-default-font"),
            "cleared default font must not leave a dangling declaration: {head}"
        );
    }

    /// `:root { … }` block in `head_css`, so the SSR first paint resolves
    /// `var(--token, fallback)` to the real theme value (matching the
    /// live web build). `update_tokens` merges (changed tokens only).
    #[test]
    fn install_tokens_emits_root_variables() {
        use runtime_shared::{Length, TokenEntry, TokenValue};
        let mut b = SsrBackend::new();
        b.install_tokens(&[
            TokenEntry { name: "color-text", value: TokenValue::Color(Color("#1a1a1f".into())) },
            TokenEntry { name: "spacing-md", value: TokenValue::Length(Length::Px(16.0)) },
        ]);
        let head = b.head_css();
        assert!(head.contains(":root{"), "expected a :root block, got: {head}");
        assert!(head.contains("--color-text:#1a1a1f;"), "got: {head}");
        assert!(head.contains("--spacing-md:16px;"), "got: {head}");

        // A partial update changes one token and leaves the rest intact.
        b.update_tokens(&[TokenEntry {
            name: "color-text",
            value: TokenValue::Color(Color("#000000".into())),
        }]);
        let head = b.head_css();
        assert!(head.contains("--color-text:#000000;"), "update should apply, got: {head}");
        assert!(head.contains("--spacing-md:16px;"), "unchanged token should persist, got: {head}");
    }

    /// A second `install_tokens` in a later flush adds to the `:root` set
    /// (later value wins per name) — the live web backend `setProperty`s
    /// onto its existing `:root` rule, so SSR must agree or the first
    /// paint loses the first install's tokens. SSR used to REPLACE the set.
    #[test]
    fn regression_second_install_tokens_keeps_the_first_installs_tokens() {
        use runtime_shared::{Length, TokenEntry, TokenValue};
        let mut b = SsrBackend::new();
        b.install_tokens(&[
            TokenEntry { name: "color-text", value: TokenValue::Color(Color("#1a1a1f".into())) },
            TokenEntry { name: "spacing-md", value: TokenValue::Length(Length::Px(16.0)) },
        ]);
        b.install_tokens(&[TokenEntry {
            name: "spacing-md",
            value: TokenValue::Length(Length::Px(20.0)),
        }]);
        let head = b.head_css();
        assert!(head.contains("--color-text:#1a1a1f;"), "first install must survive, got: {head}");
        assert!(head.contains("--spacing-md:20px;"), "later install wins per name, got: {head}");
        assert!(!head.contains("--spacing-md:16px;"), "no stale duplicate, got: {head}");
    }

    /// `set_app_background` + `set_scrollbar_theme` must emit the
    /// matching `<head>` CSS in `head_css`, and a `Tokenized::Token`
    /// must become `var(--<name>)` (not the resolved value) so the
    /// SSR-rendered page stays live-reactive to `update_tokens` swaps
    /// after hydration — matching what the web backend installs at
    /// runtime via `impl_set_app_background` /
    /// `impl_set_scrollbar_theme`. A `Tokenized::Literal` emits the
    /// raw color string verbatim.
    #[test]
    fn set_app_background_and_scrollbar_theme_emit_var_for_tokens() {
        use runtime_shared::Tokenized;
        let mut b = SsrBackend::new();
        b.set_app_background(&Tokenized::Token {
            name: "color-background",
            fallback: Color("#0f1115".into()),
        });
        b.set_scrollbar_theme(
            &Tokenized::Token {
                name: "color-border-strong",
                fallback: Color("#525868".into()),
            },
            &Tokenized::Literal(Color("transparent".into())),
        );
        let head = b.head_css();
        // Token reference → var(--…), so :root setProperty on swap
        // automatically repaints the body without a second SSR pass.
        assert!(
            head.contains("html, body { background: var(--color-background); }"),
            "expected body rule with var(--color-background), got: {head}"
        );
        // Scrollbar uses the same indirection for the thumb token;
        // the literal track stays as the raw `transparent` string.
        assert!(
            head.contains("scrollbar-color: var(--color-border-strong) transparent"),
            "expected scrollbar-color w/ var + literal, got: {head}"
        );
        assert!(
            head.contains("::-webkit-scrollbar-thumb { background: var(--color-border-strong)"),
            "expected webkit thumb to use var(--…), got: {head}"
        );

        // Literal-only call must NOT emit `var(--…)` — it should bake
        // the resolved color string in. Re-call replaces, not appends.
        b.set_app_background(&Tokenized::Literal(Color("#abcdef".into())));
        let head = b.head_css();
        assert!(
            head.contains("html, body { background: #abcdef; }"),
            "literal must bake the color value, got: {head}"
        );
        assert!(
            !head.contains("html, body { background: var("),
            "re-call must replace, not append, got: {head}"
        );
    }

    /// A registered typeface emits `@font-face` rules in `head_css`,
    /// linking the served font URL (matching the live web build) — so the
    /// SSR first paint uses the real font, not a fallback. `register_asset`
    /// must run first to supply the per-face served URL.
    #[test]
    fn register_typeface_emits_font_face_rules() {
        use runtime_shared::assets::{AssetId, AssetSource, AssetTag, SystemFallback, TypefaceFace, TypefaceId};
        use runtime_shared::{FontStyle, FontWeight};
        let mut b = SsrBackend::new();
        let reg = AssetId(7);
        let bold = AssetId(8);
        b.register_asset(reg, AssetTag::Font, &AssetSource::Bundled { path: "fonts/Inter-Regular.ttf" });
        b.register_asset(bold, AssetTag::Font, &AssetSource::Bundled { path: "fonts/Inter-Bold.ttf" });
        b.register_typeface(
            TypefaceId(1),
            "Inter",
            &[
                TypefaceFace { weight: FontWeight::Normal, style: FontStyle::Normal, asset: reg, source: AssetSource::Bundled { path: "fonts/Inter-Regular.ttf" } },
                TypefaceFace { weight: FontWeight::Bold, style: FontStyle::Normal, asset: bold, source: AssetSource::Bundled { path: "fonts/Inter-Bold.ttf" } },
            ],
            SystemFallback::SansSerif,
        );
        let head = b.head_css();
        assert!(head.contains("@font-face{font-family:\"Inter\""), "expected @font-face, got: {head}");
        assert!(head.contains("src:url(\"/fonts/Inter-Regular.ttf\")"), "got: {head}");
        assert!(head.contains("src:url(\"/fonts/Inter-Bold.ttf\")"), "got: {head}");
        assert!(head.contains("font-weight:700"), "got: {head}");
    }

    /// `resolve_premint_css` is the premint twin of
    /// `resolve_bundle_module`: it must find the fingerprinted asset,
    /// scan its guard classes and font families, and fall back to the
    /// dev-shaped plain name.
    #[test]
    fn resolve_premint_css_finds_fingerprinted_sheet_and_scans_it() {
        let tmp = tempfile::tempdir().unwrap();
        let pkg = tmp.path().join("pkg");
        std::fs::create_dir_all(&pkg).unwrap();
        std::fs::write(
            pkg.join("premint.b08a8039a578b8e9.css"),
            "@font-face{font-family:\"Inter\";src:url(\"/fonts/i.ttf\")}\
             .iy-aaa111{color:#111}.iy-bbb222{color:#222}",
        )
        .unwrap();
        let css = resolve_premint_css(tmp.path()).expect("resolved");
        assert_eq!(css.href, "/pkg/premint.b08a8039a578b8e9.css");
        assert_eq!(css.font_families, "Inter");
        assert_eq!(css.classes, vec!["iy-aaa111".to_string(), "iy-bbb222".to_string()]);
    }

    #[test]
    fn resolve_premint_css_dev_fallback_and_decoys() {
        let tmp = tempfile::tempdir().unwrap();
        let pkg = tmp.path().join("pkg");
        std::fs::create_dir_all(&pkg).unwrap();
        // Decoys: wrong hash width / non-hex must not match the
        // fingerprinted form…
        std::fs::write(pkg.join("premint.abc.css"), ".iy-x{}").unwrap();
        std::fs::write(pkg.join("premint.not-a-hash-yo.css"), ".iy-x{}").unwrap();
        // …but the plain dev-shaped name is the fallback.
        std::fs::write(pkg.join("premint.css"), ".iy-devclass{}").unwrap();
        let css = resolve_premint_css(tmp.path()).expect("dev fallback");
        assert_eq!(css.href, "/pkg/premint.css");
        assert_eq!(css.classes, vec!["iy-devclass".to_string()]);
        // Missing pkg entirely: graceful None (e.g. a non-premint build).
        assert!(resolve_premint_css(&tmp.path().join("nope")).is_none());
    }

    /// Premint × SSR/SSG head contract: the premint `<link>` must appear
    /// BEFORE both inline `<style>`s — engine fall-through/override
    /// `ui-*` rules share (0,1,0) specificity with premint rules, so
    /// source order decides, and the live web document order (premint
    /// link, then runtime `<style>`) must be reproduced. Also the
    /// `--ssg-static` posture (`bundle_module: None`): the link is the
    /// page's ONLY source of `iy-*` CSS — no wasm exists to repair a
    /// missing one — so it must be emitted independent of the bundle.
    #[test]
    fn regression_ssg_static_premint_pages_link_stylesheet() {
        let page = RenderedPage {
            html: "<div class=\"iy-aaa111\">hi</div>".into(),
            metadata: runtime_shared::PageMetadata::default(),
            head_css: ".ui-fallthrough{color:red}".into(),
        };
        let css = PremintCss {
            href: "/pkg/premint.b08a8039a578b8e9.css".into(),
            font_families: "Inter".into(),
            classes: vec!["iy-aaa111".into()],
        };
        // Static posture: no bundle module at all.
        let doc = render_document(&page, None, None, Some(&css));
        let link_at = doc
            .find("<link rel=\"stylesheet\" href=\"/pkg/premint.b08a8039a578b8e9.css\"")
            .expect("premint link emitted without a bundle");
        assert!(
            doc.contains("data-iy-font-families=\"Inter\""),
            "typeface-dedup attribute rides the link: {doc}"
        );
        let first_style_at = doc.find("<style>").expect("inline styles present");
        assert!(
            link_at < first_style_at,
            "premint link must precede the inline styles so ui-* rules \
             cascade after premint rules at equal specificity: {doc}"
        );
        assert!(!doc.contains("<script"), "static posture: no boot script");
    }
}

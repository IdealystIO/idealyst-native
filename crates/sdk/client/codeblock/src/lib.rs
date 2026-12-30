//! `codeblock` — read-only colored-text panel primitive.
//!
//! A flat sequence of `(text, color)` runs rendered as a **single
//! native node** on every platform that has a real handler. Built for
//! syntax-highlighted source display — the docs site renders ~140 line
//! tokenized snippets and ships dozens of them per page.
//!
//! ## Why this is a third-party primitive, not a framework one
//!
//! The single-node renderer earns its place on perf: the equivalent
//! composition (`view` + per-token styled `text`) generates 100–300×
//! more backend ops per re-render even with batched fast paths, because
//! the composition rebuilds every span while this primitive replaces one
//! node. But it isn't a platform-native widget and is expressible from
//! existing primitives, so per CLAUDE.md rule 3 it lives in a
//! third-party extension rather than the builtin vocabulary.
//!
//! ## Per-platform rendering
//!
//! [`register`] installs the payload handler on a scene
//! [`Registry`](runtime_scene::Registry). It type-dispatches ONCE at
//! registration (the toolbar SDK's pattern) so the concrete native
//! backends get their single-node handler and every other
//! caps-complete host gets the portable `<pre>`/span one:
//!
//! - **macOS** — an `NSScrollView` (horizontal) wrapping an
//!   `NSTextField` label with per-run `NSColor` ranges. One label per
//!   block.
//! - **iOS** — a `UIScrollView` (horizontal) containing an
//!   inset-honoring label whose `attributedText` is an
//!   `NSAttributedString` with per-run
//!   `NSForegroundColorAttributeName` ranges. One label per block.
//! - **Android** — a `RustCodeBlock` (HorizontalScrollView + TextView)
//!   that sets a `SpannableString` with one `ForegroundColorSpan` per
//!   run. One TextView per code block, regardless of token count.
//! - **Linux (GTK4)** — one `gtk::Label` carrying the concatenated runs
//!   with a `pango::AttrList` holding one foreground-colour range each.
//!   Deliberately NOT selectable: `gtk_label_set_selectable()` also makes
//!   the widget focusable, and GTK focuses the first focusable widget in a
//!   freshly mapped subtree, so a selectable code panel captured the caret
//!   on every navigation (see `linux.rs`).
//! - **Windows** — one painted colored-runs leaf via the Windows backend's
//!   `create_colored_code_leaf`, wrapped in a `create_view` so author box
//!   styling lands like everywhere else.
//! - **GPU (`render-wgpu`, with the `gpu` feature)** — one styled-text
//!   node (one text buffer with a color per run) in a horizontal
//!   scroll view; the author style lands on the text (see `gpu.rs`).
//!   Without the feature the GPU backend gets the portable handler and
//!   stacks one token per line.
//! - **Every other host (web, SSR, terminal, host-mock)** — one
//!   `create_element("pre")` outer node with one `create_text` child
//!   per run, each carrying its literal color. On web and SSR the
//!   `<pre>` carries an inline `overflow-x: auto`, so a long line
//!   scrolls sideways as the native scroll views do. Backends with no
//!   tag concept get a plain view (the `create_element` cap default),
//!   so the panel still renders; only the one-node-per-block
//!   optimization is absent.
//!
//! ## Padding is author-driven
//!
//! Handlers apply NO padding of their own. The author's `padding_*` (via
//! `.with_style` on the `code_block`) lands on the outer node; each
//! backend realizes it INSIDE the scroll region (CSS padding on the web
//! `<pre>`, label `textInsets` on iOS, documentView offset on macOS,
//! `setPadding` + `clipToPadding=false` on Android), so the padding
//! scrolls WITH the content — text sits inset at rest and reaches the
//! block's own edge mid-scroll, the `<pre> { padding }` observable model.
//! A handler-side inset would stack on author padding (doubling it and
//! clipping scrolled content before the block's edge) and make overlay
//! uses like the fiddle editor impossible to align.
//!
//! ## Usage
//!
//! ```ignore
//! use codeblock::code_block;
//!
//! // At app bootstrap: `register` IS the boot registration seam.
//! backend_web::newcore::start_in("#app", codeblock::register, app);
//!
//! // Inside an effect / arm body:
//! let spans: Vec<(String, Color)> = tokenize(source);
//! code_block(spans).with_style(my_codeblock_style())
//! ```
//!
//! An UNREGISTERED payload panics at realize (the scene contract), so a
//! missed `register` fails loud rather than rendering a silent
//! placeholder.
#![deny(missing_docs)]

use std::cell::RefCell;
use std::rc::Rc;

use runtime_scene::{item, Element, Host, MountCx, Registry};
use runtime_shared::accessibility::AccessibilityProps;
use runtime_shared::{Color, StyleRules, Tokenized};
use runtime_vocabulary::caps::TextOps;
use runtime_vocabulary::glue::IntoElement;
#[cfg(feature = "gpu")]
use runtime_vocabulary::style_attach::attach_text_style;
use runtime_vocabulary::style_attach::{attach_style, style_text, IntoStyleProp, StyleProp, StyleServices};

pub mod decoration;
pub mod editor;
pub mod rust;

pub use decoration::{
    flatten, Decoration, DecoratedRun, DecorationStyle, Underline, UnderlineStyle,
};
pub use editor::{code_editor, CodeEditorBuilder, EditorMetrics};

#[cfg(all(target_os = "android", not(target_arch = "wasm32")))]
mod android;
#[cfg(feature = "gpu")]
mod gpu;
#[cfg(all(target_os = "ios", not(target_arch = "wasm32")))]
mod ios;
#[cfg(all(target_os = "macos", not(target_arch = "wasm32")))]
mod macos;
#[cfg(all(target_os = "linux", not(target_arch = "wasm32")))]
mod linux;
#[cfg(all(target_os = "windows", not(target_arch = "wasm32")))]
mod windows;

/// The font a native code block draws in when the author's style sets
/// none: the platform's monospace at 13pt. Each native handler hands it to
/// its backend as the content's base text style, and the backend layers the
/// author's `font_family` / `font_size` / `font_weight` / `font_style` from
/// `.with_style` over it, so a size alone keeps the monospace face, as it
/// does on a web `<pre>`. Color is not a facet: every span carries its own,
/// on web too.
#[cfg(all(any(target_os = "ios", target_os = "android", target_os = "macos"), not(target_arch = "wasm32")))]
fn native_code_font() -> StyleRules {
    StyleRules {
        font_family: Some(runtime_shared::FontFamily::System("monospace".to_string())),
        font_size: Some(Tokenized::Literal(runtime_shared::Length::Px(CODE_FONT_SIZE))),
        ..Default::default()
    }
}

/// A native code block's default font size, in points (dp on Android).
#[cfg(all(any(target_os = "ios", target_os = "android", target_os = "macos"), not(target_arch = "wasm32")))]
const CODE_FONT_SIZE: f32 = 13.0;

/// Payload for a code block. Single-take style slot (the vocabulary
/// `PrimCell` discipline, inlined): the scene hands the handler a
/// shared `&Rc<Self>`, but `StyleProp` must move at mount.
struct CodeBlockPrim {
    spans: Vec<(String, Color)>,
    style: RefCell<Option<StyleProp>>,
}

/// Author-side builder returned by [`code_block`] — `.with_style(…)`
/// then element coercion.
pub struct CodeBlockBuilder {
    spans: Vec<(String, Color)>,
    style: Option<StyleProp>,
}

/// Construct a `CodeBlock` from a flat span list.
///
/// ```ignore
/// code_block(vec![
///     ("fn ".into(),      Color("#888".into())),
///     ("hello".into(),    Color("#0a0".into())),
///     ("() { … }".into(), Color("#444".into())),
/// ])
/// ```
pub fn code_block(spans: Vec<(String, Color)>) -> CodeBlockBuilder {
    CodeBlockBuilder { spans, style: None }
}

impl CodeBlockBuilder {
    /// Attach the author style — lands on the outer node (the `<pre>` /
    /// scroller).
    pub fn with_style(mut self, style: impl IntoStyleProp) -> Self {
        self.style = Some(style.into_style_prop());
        self
    }
}

/// So a call site can `.into()` a builder into an `Element` the way the
/// framework's own glue wrappers do — `ui!` child slots and any
/// `-> Element` position take it without naming `IntoElement`.
impl From<CodeBlockBuilder> for Element {
    fn from(b: CodeBlockBuilder) -> Element {
        b.into_element()
    }
}

impl IntoElement for CodeBlockBuilder {
    fn into_element(self) -> Element {
        item(
            CodeBlockPrim {
                spans: self.spans,
                style: RefCell::new(self.style),
            },
            Vec::new(),
        )
    }
}

/// Shared mount tail: the author style on the outer node, through the
/// standard style channel.
fn attach_author_style<H>(backend: &Rc<RefCell<H>>, node: &H::Node, prim: &CodeBlockPrim)
where
    H: StyleServices,
{
    if let Some(style) = prim.style.borrow_mut().take() {
        attach_style(backend, node, style);
    }
}

/// Portable mount handler: `<pre>` outer node, one text span per run
/// with its color applied as a literal rule, author style attached to
/// the `<pre>`. Generic over the caps traits so every caps-complete
/// host shares it — the web backend (`backend_web::newcore::start_in`'s
/// register seam) and the SSR backend
/// (`backend_ssr::newcore::render_path_with`) mount the identical
/// `<pre>`/span shape, which is what keeps the website's SSG parity
/// dumps aligned.
fn mount_code_block<H>(
    cx: &mut MountCx<'_, H>,
    prim: &Rc<CodeBlockPrim>,
    _children: Vec<Element>,
) -> H::Node
where
    H: StyleServices + TextOps,
{
    let backend = cx.backend().clone();
    let a11y = AccessibilityProps::default();
    let mut pre = backend.borrow_mut().create_element("pre");
    // A line wider than the block scrolls sideways, as each native
    // handler's scroll view does; author padding sits inside the scroll
    // region. Inline, not a class: the style engine replaces the whole
    // `class` attribute when the author style lands. Hosts without a
    // document keep the no-op.
    backend.borrow().attach_html_style(&pre, "overflow-x", "auto");
    for (text, color) in &prim.spans {
        let span = backend.borrow_mut().create_text(text, &a11y);
        let mut rules = StyleRules::default();
        rules.color = Some(Tokenized::Literal(color.clone()));
        style_text(&backend, &span, Rc::new(rules));
        backend.borrow_mut().insert(&mut pre, span);
    }
    attach_author_style(&backend, &pre, prim);
    pre
}

/// macOS single-node handler — `Registry<MacosBackend>`-concrete (the
/// AppKit widget graph has no caps-trait expression).
#[cfg(all(target_os = "macos", not(target_arch = "wasm32")))]
fn mount_code_block_macos(
    cx: &mut MountCx<'_, backend_macos::MacosBackend>,
    prim: &Rc<CodeBlockPrim>,
    _children: Vec<Element>,
) -> backend_macos::MacosNode {
    let backend = cx.backend().clone();
    let node = macos::build(&prim.spans, &mut backend.borrow_mut());
    attach_author_style(&backend, &node, prim);
    node
}

/// Linux (GTK4) single-node handler — `Registry<LinuxBackend>`-concrete.
/// One `gtk::Label` carrying the concatenated spans plus a per-run colour
/// `pango::AttrList` — the GTK analogue of the macOS NSAttributedString leaf.
#[cfg(all(target_os = "linux", not(target_arch = "wasm32")))]
fn mount_code_block_linux(
    cx: &mut MountCx<'_, backend_linux::LinuxBackend>,
    prim: &Rc<CodeBlockPrim>,
    _children: Vec<Element>,
) -> backend_linux::LinuxNode {
    let backend = cx.backend().clone();
    let node = linux::build(&prim.spans, &mut backend.borrow_mut());
    attach_author_style(&backend, &node, prim);
    node
}

/// Windows single-node handler — `Registry<WindowsBackend>`-concrete. One
/// painted colored-runs leaf in an author-styled view (see `windows.rs`).
#[cfg(all(target_os = "windows", not(target_arch = "wasm32")))]
fn mount_code_block_windows(
    cx: &mut MountCx<'_, backend_windows::WindowsBackend>,
    prim: &Rc<CodeBlockPrim>,
    _children: Vec<Element>,
) -> backend_windows::WindowsNode {
    let backend = cx.backend().clone();
    let node = windows::build(&prim.spans, &mut backend.borrow_mut());
    attach_author_style(&backend, &node, prim);
    node
}

/// iOS single-node handler — `Registry<IosBackend>`-concrete.
#[cfg(all(target_os = "ios", not(target_arch = "wasm32")))]
fn mount_code_block_ios(
    cx: &mut MountCx<'_, backend_ios::IosBackend>,
    prim: &Rc<CodeBlockPrim>,
    _children: Vec<Element>,
) -> backend_ios::IosNode {
    let backend = cx.backend().clone();
    let node = ios::build(&prim.spans, &mut backend.borrow_mut());
    attach_author_style(&backend, &node, prim);
    node
}

/// GPU single-node handler — `Registry<WgpuBackend>`-concrete, behind the
/// `gpu` feature (see `gpu.rs`).
#[cfg(feature = "gpu")]
fn mount_code_block_gpu(
    cx: &mut MountCx<'_, render_wgpu::WgpuBackend>,
    prim: &Rc<CodeBlockPrim>,
    _children: Vec<Element>,
) -> render_wgpu::WgpuNode {
    let backend = cx.backend().clone();
    let (scroll, text) = gpu::build(&prim.spans, &mut backend.borrow_mut());
    // The author style goes on the text node, so it is attached as a text's.
    attach_text_style(&backend, &text, prim.style.borrow_mut().take());
    scroll
}

/// Android single-node handler — `Registry<AndroidBackend>`-concrete.
#[cfg(all(target_os = "android", not(target_arch = "wasm32")))]
fn mount_code_block_android(
    cx: &mut MountCx<'_, backend_android::AndroidBackend>,
    prim: &Rc<CodeBlockPrim>,
    _children: Vec<Element>,
) -> jni::objects::GlobalRef {
    let backend = cx.backend().clone();
    let node = android::build(&prim.spans, &mut backend.borrow_mut());
    attach_author_style(&backend, &node, prim);
    node
}

/// Register the codeblock payload handler on a scene registry. Pass
/// this as the boot registration seam — the `register` argument of
/// `backend_web::newcore::start_in` /
/// `backend_ssr::newcore::render_path_with` / a native host's
/// `run_with` — against any caps-complete host.
///
/// The platform dispatch happens ONCE here, by registry type: on macOS
/// / Linux / Windows / iOS / Android the concrete native registry gets the single-node
/// handler, and anything else (including SSR + SSG builds that run on
/// those same host OSes) gets the portable `<pre>`/span handler. A cfg
/// split alone could not express that — `target_os = "macos"` is true
/// for a macOS SSG build too.
pub fn register<H>(registry: &mut Registry<H>)
where
    H: StyleServices + TextOps + 'static,
{
    // Before the `code_block` dispatch below, because those arms
    // `return` once they've claimed the registry.
    register_editor(registry);

    #[cfg(all(target_os = "macos", not(target_arch = "wasm32")))]
    {
        let any: &mut dyn std::any::Any = registry;
        if let Some(reg) = any.downcast_mut::<Registry<backend_macos::MacosBackend>>() {
            reg.register::<CodeBlockPrim, _>(mount_code_block_macos);
            return;
        }
    }
    #[cfg(all(target_os = "linux", not(target_arch = "wasm32")))]
    {
        let any: &mut dyn std::any::Any = registry;
        if let Some(reg) = any.downcast_mut::<Registry<backend_linux::LinuxBackend>>() {
            reg.register::<CodeBlockPrim, _>(mount_code_block_linux);
            return;
        }
    }

    // Without this arm Windows fell through to the portable `<pre>`/span
    // handler: one text node per token inside a view, and native views are
    // flex columns — so every token of a docs code panel stacked on its own
    // line, in the proportional UI font.
    #[cfg(all(target_os = "windows", not(target_arch = "wasm32")))]
    {
        let any: &mut dyn std::any::Any = registry;
        if let Some(reg) = any.downcast_mut::<Registry<backend_windows::WindowsBackend>>() {
            reg.register::<CodeBlockPrim, _>(mount_code_block_windows);
            return;
        }
    }
    #[cfg(all(target_os = "ios", not(target_arch = "wasm32")))]
    {
        let any: &mut dyn std::any::Any = registry;
        if let Some(reg) = any.downcast_mut::<Registry<backend_ios::IosBackend>>() {
            reg.register::<CodeBlockPrim, _>(mount_code_block_ios);
            return;
        }
    }
    #[cfg(all(target_os = "android", not(target_arch = "wasm32")))]
    {
        let any: &mut dyn std::any::Any = registry;
        if let Some(reg) = any.downcast_mut::<Registry<backend_android::AndroidBackend>>() {
            reg.register::<CodeBlockPrim, _>(mount_code_block_android);
            return;
        }
    }
    // Without this arm the GPU backend fell through to the portable
    // `<pre>`/span handler and stacked every token on its own line, as
    // Windows did before its arm.
    #[cfg(feature = "gpu")]
    {
        let any: &mut dyn std::any::Any = registry;
        if let Some(reg) = any.downcast_mut::<Registry<render_wgpu::WgpuBackend>>() {
            reg.register::<CodeBlockPrim, _>(mount_code_block_gpu);
            return;
        }
    }
    registry.register::<CodeBlockPrim, _>(mount_code_block::<H>);
}

/// Install the `code_editor` payload handler. Called FIRST from
/// [`register`], because the native `code_block` arms there return as
/// soon as they claim the registry. The editor has ONE handler on every
/// host (see `editor`'s module docs for why there is no per-backend
/// variant), so there is nothing to type-dispatch here.
fn register_editor<H>(registry: &mut Registry<H>)
where
    H: StyleServices + TextOps + 'static,
{
    registry.register::<editor::CodeEditorPrim, _>(editor::mount_code_editor::<H>);
}

/// Declare this SDK's payload kind **late-bound** instead of installing
/// its handler — the boot half of lazy registration. Pair with
/// [`register_from_chunk`] from inside a `#[component(lazy)]` body.
///
/// Only web code-splits, so on every other target this installs the
/// handler eagerly exactly as [`register`] does. That is deliberate:
/// deferring a kind nothing later registers leaves the payload parked
/// behind a placeholder forever, with no panic and no log, and native
/// has no chunk to arrive. Calling `defer` is therefore always safe —
/// it splits where splitting exists and is a plain `register` elsewhere.
pub fn defer<H>(registry: &mut Registry<H>)
where
    H: Host + StyleServices + TextOps + 'static,
{
    #[cfg(target_arch = "wasm32")]
    {
        registry.defer::<CodeBlockPrim>();
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        register(registry);
    }
}

/// Install this SDK's payload handler from inside a lazy chunk — the
/// chunk half of lazy registration. Requires [`defer`] at boot.
///
/// Generic over the host because this crate takes no backend dependency;
/// the caller pins `H` to its concrete backend, e.g.
/// `register_from_chunk::<backend_web::WebBackend>()`. A no-op on
/// non-web targets, where [`defer`] already registered eagerly.
pub fn register_from_chunk<H>()
where
    H: Host + StyleServices + TextOps + 'static,
{
    #[cfg(target_arch = "wasm32")]
    {
        runtime_scene::defer_registration::<H, _>(|registry| {
            registry.register_deferred::<CodeBlockPrim, _>(mount_code_block::<H>);
        });
    }
}

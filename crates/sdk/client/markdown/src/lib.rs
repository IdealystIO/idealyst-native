//! `markdown` — a CommonMark/GFM document primitive rendered as
//! semantic DOM through one caps-generic scene handler.
//!
//! ## Why a resolved document, not a primitive tree
//!
//! A markdown document is a deep tree: blocks (headings, paragraphs,
//! lists, quotes, code) containing inline runs (bold, italic, code,
//! links). Lowering that tree to framework primitives would emit one
//! styled `text`/`view` node *per inline run* — the exact per-token
//! explosion the `codeblock` SDK was carved out to avoid (a measured
//! 100–300× more backend ops per render). Instead the SDK parses and
//! resolves the document author-side and hands ONE payload to the scene
//! registry, whose handler builds the host DOM directly.
//!
//! ## What each host renders
//!
//! [`register`] installs ONE caps-generic handler (`StyleServices +
//! TextOps + ScrollOps`), so **every caps-complete host mounts the
//! identical semantic DOM** (`<h1>`, `<p>`, `<pre>`, `<blockquote>`,
//! `<hr>`, list rows, a table's grid of cells) with per-run inline
//! styling — web and SSR alike.
//! A code block's `<pre>` sits in a horizontal `scroll_view`, so a long
//! line scrolls inside the block rather than widening it past its
//! parent.
//!
//! There is no dedicated native single-node renderer (an iOS `UILabel` +
//! `NSAttributedString`, an Android `TextView` +
//! `SpannableStringBuilder`). Native hosts realize the same semantic
//! element tree through their own caps impls; a single-node native
//! handler would be a separate `Registry<IosBackend>` /
//! `Registry<AndroidBackend>` registration, and is not implemented.
//!
//! ## Styling + theming
//!
//! Parsing and theme *resolution* happen author-side, inside the
//! [`Markdown`] tag's reactive region, producing a fully-resolved,
//! serializable [`MarkdownDoc`] (blocks + a concrete [`MdTheme`]). The
//! [`MdTheme`] is the SDK's complete styling surface — a color/size per
//! element type. Because the props are [`Reactive`], a theme toggle
//! re-resolves the doc → the node is rebuilt with the new colors. See
//! the `markdown-demo` example for a light/dark toggle.
//!
//! ## Usage
//!
//! ```ignore
//! use markdown::{Markdown, MdTheme};
//!
//! // At app bootstrap: the boot entry's `register` argument IS the
//! // registration seam.
//! backend_web::newcore::start_in("#app", markdown::register, app);
//!
//! // In a component tree:
//! ui! { Markdown(source = "# Hello\n\nWorld **bold**".to_string()) }
//!
//! // Or the low-level builder (matches `code_block`):
//! markdown::markdown("# Hi", MdTheme::dark()).with_style(my_panel_style())
//! ```
//!
//! An UNREGISTERED payload panics at realize (the scene contract), so a
//! missed `register` fails loud.
#![deny(missing_docs)]

mod ir;
mod parse;

// The resolved IR + parser are pure data (serde, no core types).
pub use ir::{MarkdownDoc, MdAlign, MdBlock, MdListItem, MdRun, MdTheme};

use std::any::Any;
use std::cell::RefCell;
use std::rc::Rc;

use runtime_shared::accessibility::{AccessibilityProps, Role};
use runtime_shared::{
    AlignItems, AlignSelf, Color, DisplayKind, FlexDirection, FontFamily, FontStyle, FontWeight, Length, Ref,
    RunUnderline, ScrollAxis, StyleRules, TextAlign, TextRun, TextRunStyle, Tokenized, TrackSize,
};
use runtime_shared::styled_text::{has_links, LinkHandler};
pub use runtime_shared::LinkAction;
use runtime_scene::{item, Element, Host, MountCx, Registry};
use runtime_vocabulary::caps::{IntrospectionOps, ScrollOps, TextOps};
use runtime_vocabulary::glue::{switch, BuildElement, IntoElement, Reactive};
use runtime_vocabulary::robot_ext::ExtensionElement;
use runtime_vocabulary::style_attach::{attach_style, IntoStyleProp, StyleProp, StyleServices};


// ============================================================================
// Public API surface
// ============================================================================

/// Typed handle to a mounted markdown node. Minimal by design: no
/// consumer needs more than the type-erased native node (kept reachable
/// for bespoke imperative plumbing).
#[derive(Clone)]
pub struct MarkdownHandle {
    node: Rc<dyn Any>,
}

/// Pointer identity on the NODE — a `MarkdownHandle` names one mounted
/// markdown node, so clones of it are equal and handles onto two different
/// nodes never are. Same shape and reasoning as `form::FormHandle`: the
/// node is `Rc<dyn Any>`, so the address is both the only comparable thing
/// and the right question ("same node?"). Required for the handle to be
/// held in a `Signal`, whose `T: PartialEq` bound applies at creation and
/// `get`, not just on the guarded `set`.
impl PartialEq for MarkdownHandle {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.node, &other.node)
    }
}

impl Eq for MarkdownHandle {}

impl MarkdownHandle {
    /// The type-erased native node the handler mounted (the outer
    /// semantic-DOM `<div>` on caps-generic hosts). Downcast to the
    /// host's concrete node type for bespoke plumbing.
    pub fn node(&self) -> Rc<dyn Any> {
        self.node.clone()
    }
}

/// Props for the [`Markdown`] component.
///
/// Both props are [`Reactive`], so passing a live `Signal`/`rx!` (for
/// either the source text or the theme) makes the rendered document
/// update — the node is rebuilt on change.
pub struct MarkdownProps {
    /// The CommonMark/GFM source to render. Static or reactive.
    pub source: Reactive<String>,
    /// Per-element-type resolved styling. Default is [`MdTheme::light`];
    /// pass a reactive theme to follow an app theme toggle.
    pub theme: Reactive<MdTheme>,
    /// Handle a link (`[x](url)`, an autolink) yourself: called with the
    /// link's target when the reader activates it. Return
    /// [`LinkAction::Handled`] to stop there, or [`LinkAction::Open`] to
    /// let the platform open it (a new tab on web, the system's URL
    /// handler on native). `None`, the default, opens every link.
    pub on_link: Option<LinkHandler>,
}

impl Default for MarkdownProps {
    fn default() -> Self {
        Self {
            source: Reactive::Static(String::new()),
            theme: Reactive::Static(MdTheme::light()),
            on_link: None,
        }
    }
}

/// The `ui!` tag for the markdown component — struct-literal dispatch
/// (`Markdown(source = …)`) resolves through this alias to
/// [`MarkdownProps`]'s [`BuildElement`] impl, the same contract
/// `#[component]` generates.
pub type Markdown = MarkdownProps;

impl BuildElement for MarkdownProps {
    /// A reactive region keyed on the `(source, theme)` tuple. `switch`
    /// re-runs the branch only when the tuple's `PartialEq` value
    /// actually differs (dedupe-on-equal-scrutinee), so static props
    /// build exactly once.
    fn build(self) -> Element {
        let source = self.source;
        let theme = self.theme;
        let on_link = self.on_link;
        // idealyst-lint-disable-next-line prefer-ui-control-flow -- keyed rebuild of one shape: the rendered document per (source, theme)
        switch(
            move || (source.get(), theme.get()),
            move |key| {
                let (src, th) = key;
                let md = markdown(src.clone(), th.clone());
                match &on_link {
                    Some(handler) => md.on_link(handler.clone()).into_element(),
                    None => md.into_element(),
                }
            },
        )
    }
}

// ============================================================================
// Payload + builder — the `.with_style(…)` / `.bind(…)` chain then
// element coercion.
// ============================================================================

/// Scene payload for the markdown item. Single-take slots (the
/// vocabulary `PrimCell` discipline, inlined): the scene hands the
/// handler a shared `&Rc<Self>`, but the style/ref-fill must move at
/// mount.
struct MarkdownPrim {
    doc: MarkdownDoc,
    on_link: Option<LinkHandler>,
    style: RefCell<Option<StyleProp>>,
    ref_fill: RefCell<Option<Box<dyn FnOnce(Rc<dyn Any>)>>>,
}

/// Author-side builder returned by [`markdown`].
pub struct MarkdownBound {
    doc: MarkdownDoc,
    on_link: Option<LinkHandler>,
    style: Option<StyleProp>,
    ref_fill: Option<Box<dyn FnOnce(Rc<dyn Any>)>>,
}

/// Low-level builder: construct a markdown scene item from a source
/// string + resolved theme. Mirrors `codeblock::code_block` —
/// `.with_style(...)` lands on the outer node (the semantic-DOM
/// container `<div>`).
///
/// Prefer the [`Markdown`] tag for reactive source/theme; this is the
/// escape hatch for one-shot rendering or custom plumbing.
pub fn markdown(source: impl Into<String>, theme: MdTheme) -> MarkdownBound {
    let doc = crate::parse::parse(&source.into(), theme);
    MarkdownBound {
        doc,
        on_link: None,
        style: None,
        ref_fill: None,
    }
}

impl MarkdownBound {
    /// Attach the author style — lands on the outer node.
    pub fn with_style(mut self, style: impl IntoStyleProp) -> Self {
        self.style = Some(style.into_style_prop());
        self
    }

    /// Handle the document's links yourself — see
    /// [`MarkdownProps::on_link`].
    pub fn on_link(mut self, on_link: LinkHandler) -> Self {
        self.on_link = Some(on_link);
        self
    }

    /// Bind a `Ref<MarkdownHandle>` for imperative access. At mount
    /// time the handler wraps the native node in a [`MarkdownHandle`]
    /// and fills the ref.
    pub fn bind(mut self, r: Ref<MarkdownHandle>) -> Self {
        self.ref_fill = Some(Box::new(move |node_any| {
            runtime_vocabulary::glue::fill_ref_while_mounted(r, MarkdownHandle { node: node_any });
        }));
        self
    }
}

impl IntoElement for MarkdownBound {
    fn into_element(self) -> Element {
        item(
            MarkdownPrim {
                doc: self.doc,
                on_link: self.on_link,
                style: RefCell::new(self.style),
                ref_fill: RefCell::new(self.ref_fill),
            },
            Vec::new(),
        )
    }
}

/// Element coercion for the fn-call form.
impl From<MarkdownBound> for Element {
    fn from(b: MarkdownBound) -> Element {
        b.into_element()
    }
}

// ============================================================================
// Handler + registration seam — the semantic-DOM builder, over the caps
// traits.
// ============================================================================

/// Vertical gap between blocks (px).
const BLOCK_GAP: f32 = 12.0;
/// Indent per list nesting level (px).
const LIST_INDENT: f32 = 20.0;
/// A code block's text size, relative to the theme's base size.
const CODE_SCALE: f32 = 0.9;
/// The space between a list marker and its item, relative to the base size.
const MARKER_GAP: f32 = 0.5;
/// A table cell's padding: above and below its text, and beside it (px).
const CELL_PAD_Y: f32 = 6.0;
const CELL_PAD_X: f32 = 10.0;

/// Register the markdown payload handler on a scene registry. Pass this
/// as the boot registration seam (the `register` argument of
/// `backend_web::newcore::start_in` / `backend_ssr::newcore::
/// render_path_with`) — ONE generic registration for every
/// caps-complete host, because the ported handler needs nothing beyond
/// the caps traits (semantic DOM, no `web_sys`).
pub fn register<H>(registry: &mut Registry<H>)
where
    H: StyleServices + TextOps + ScrollOps + IntrospectionOps + 'static,
{
    registry.register::<MarkdownPrim, _>(mount_markdown::<H>);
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
    H: Host + StyleServices + TextOps + ScrollOps + IntrospectionOps + 'static,
{
    #[cfg(target_arch = "wasm32")]
    {
        registry.defer::<MarkdownPrim>();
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
    H: Host + StyleServices + TextOps + ScrollOps + IntrospectionOps + 'static,
{
    #[cfg(target_arch = "wasm32")]
    {
        runtime_scene::defer_registration::<H, _>(|registry| {
            registry.register_deferred::<MarkdownPrim, _>(mount_markdown::<H>);
        });
    }
}

/// Mount handler: outer `<div>` column with the theme's base
/// color/size, one semantic element per block, per-run styled text
/// children, then the author style attached to the outer node (style
/// AFTER the DOM builds) and the ref filled. No `release_external`
/// teardown — the root comes from `create_element`, not
/// `create_external`, so teardown is the ordinary node removal (the
/// codeblock posture for the caps-generic class).
fn mount_markdown<H>(
    cx: &mut MountCx<'_, H>,
    prim: &Rc<MarkdownPrim>,
    _children: Vec<Element>,
) -> H::Node
where
    H: StyleServices + TextOps + ScrollOps + IntrospectionOps,
{
    let backend = cx.backend().clone();
    let a11y = AccessibilityProps::default();
    let doc = &prim.doc;
    let theme = &doc.theme;

    let root = backend.borrow_mut().create_element("div");
    // Robot registration: the document, each block by its role, each text
    // node by its words and each link, so `find_element` reaches them and
    // `click` opens a link. Every guard below drops innermost first.
    let _robot = ExtensionElement::view().register(&backend, &root);
    let mut rs = StyleRules::default();
    rs.flex_direction = Some(FlexDirection::Column);
    rs.gap = Some(Tokenized::Literal(Length::Px(BLOCK_GAP)));
    rs.color = Some(Tokenized::Literal(Color(theme.text.clone())));
    rs.font_size = Some(Tokenized::Literal(Length::Px(theme.base_size)));
    // NB: `line_height` here is absolute px in this framework, not a
    // unitless multiplier — leave it unset so each element gets the
    // browser's proportional `normal` line height (a fixed px value
    // would collapse multi-size text: too tight for headings).
    backend.borrow_mut().apply_style(&root, &Rc::new(rs));

    let mut root = root;
    for block in &doc.blocks {
        let node = build_block(&backend, block, theme, &a11y, &prim.on_link);
        backend.borrow_mut().insert(&mut root, node);
    }

    if let Some(style) = prim.style.borrow_mut().take() {
        attach_style(&backend, &root, style);
    }
    if let Some(fill) = prim.ref_fill.borrow_mut().take() {
        let any_node: Rc<dyn Any> = Rc::new(root.clone());
        fill(any_node);
    }
    root
}

fn build_block<H>(
    backend: &Rc<RefCell<H>>,
    block: &MdBlock,
    theme: &MdTheme,
    a11y: &AccessibilityProps,
    on_link: &Option<LinkHandler>,
) -> H::Node
where
    H: StyleServices + TextOps + ScrollOps + IntrospectionOps,
{
    match block {
        MdBlock::Heading { level, runs } => {
            let tag = format!("h{}", level.clamp(&1, &6));
            let node = backend.borrow_mut().create_element(&tag);
            let _robot = ExtensionElement::view().role(Role::Header).register(backend, &node);
            let mut rs = StyleRules::default();
            rs.color = Some(Tokenized::Literal(Color(theme.heading.clone())));
            rs.font_size = Some(Tokenized::Literal(Length::Px(theme.heading_size(*level))));
            rs.font_weight = Some(FontWeight::Bold);
            // Zero the UA heading margins; the column `gap` owns spacing.
            zero_margins(&mut rs);
            backend.borrow_mut().apply_style(&node, &Rc::new(rs));
            let look = TextLook {
                bold: true,
                ..TextLook::new(&theme.heading, theme.heading_size(*level))
            };
            append_runs(backend, &node, runs, theme, &look, a11y, on_link);
            node
        }
        MdBlock::Paragraph { runs } => {
            let node = backend.borrow_mut().create_element("p");
            let _robot = ExtensionElement::view().role(Role::Text).register(backend, &node);
            let mut rs = StyleRules::default();
            zero_margins(&mut rs);
            backend.borrow_mut().apply_style(&node, &Rc::new(rs));
            append_runs(backend, &node, runs, theme, &TextLook::new(&theme.text, theme.base_size), a11y, on_link);
            node
        }
        MdBlock::CodeBlock { text } => {
            // A horizontal `scroll_view` holding the `<pre>`, so a long
            // line scrolls inside the block instead of widening it past
            // its parent. `Overflow` has no scroll value: scrolling is
            // the `scroll_view` primitive's job, and every backend gives
            // its X-scrolling content `width: max-content` (web
            // `HSCROLL_CONTENT_RESET`, native `runtime_layout`) while the
            // scroller itself has no min-content width, so it keeps to
            // its parent on every host.
            //
            // The scroller carries the panel (background, radius, which
            // its own clipping rounds); the `<pre>` carries the padding,
            // so the padding scrolls WITH the text and a scrolled line
            // reaches the panel's edge, like the `codeblock` SDK.
            let scroller =
                backend
                    .borrow_mut()
                    .create_scroll_view(ScrollAxis::Horizontal, None, a11y);
            let _robot = ExtensionElement::view().role(Role::Group).register(backend, &scroller);
            let mut panel = StyleRules::default();
            panel.background = Some(Tokenized::Literal(Color(theme.code_bg.clone())));
            panel.border_top_left_radius = Some(Tokenized::Literal(Length::Px(6.0)));
            panel.border_top_right_radius = Some(Tokenized::Literal(Length::Px(6.0)));
            panel.border_bottom_left_radius = Some(Tokenized::Literal(Length::Px(6.0)));
            panel.border_bottom_right_radius = Some(Tokenized::Literal(Length::Px(6.0)));
            backend.borrow_mut().apply_style(&scroller, &Rc::new(panel));

            let pre = backend.borrow_mut().create_element("pre");
            let mut rs = StyleRules::default();
            rs.color = Some(Tokenized::Literal(Color(theme.code_fg.clone())));
            rs.font_family = Some(mono_family(theme));
            rs.font_size = Some(Tokenized::Literal(Length::Px(theme.base_size * CODE_SCALE)));
            pad_all(&mut rs, 12.0);
            // Short code still fills the panel's width.
            rs.min_width = Some(Tokenized::Literal(Length::Percent(100.0)));
            zero_margins(&mut rs);
            backend.borrow_mut().apply_style(&pre, &Rc::new(rs));
            let mut pre = pre;
            let txt = backend.borrow_mut().create_text(text, a11y);
            drop(ExtensionElement::text(text.clone()).register(backend, &txt));
            let look = TextLook {
                family: Some(mono_family(theme)),
                ..TextLook::new(&theme.code_fg, theme.base_size * CODE_SCALE)
            };
            backend.borrow_mut().apply_style(&txt, &Rc::new(look.rules()));
            backend.borrow_mut().insert(&mut pre, txt);
            let mut scroller = scroller;
            backend.borrow_mut().insert(&mut scroller, pre);
            scroller
        }
        MdBlock::Quote { runs } => {
            let node = backend.borrow_mut().create_element("blockquote");
            let _robot = ExtensionElement::view().role(Role::Group).register(backend, &node);
            let mut rs = StyleRules::default();
            rs.color = Some(Tokenized::Literal(Color(theme.quote_fg.clone())));
            rs.font_style = Some(FontStyle::Italic);
            rs.border_left_width = Some(Tokenized::Literal(3.0));
            rs.border_left_color = Some(Tokenized::Literal(Color(theme.muted.clone())));
            rs.padding_left = Some(Tokenized::Literal(Length::Px(12.0)));
            zero_margins(&mut rs);
            backend.borrow_mut().apply_style(&node, &Rc::new(rs));
            let look = TextLook {
                italic: true,
                ..TextLook::new(&theme.quote_fg, theme.base_size)
            };
            append_runs(backend, &node, runs, theme, &look, a11y, on_link);
            node
        }
        MdBlock::List { ordered: _, items } => {
            let root = backend.borrow_mut().create_element("div");
            let _robot = ExtensionElement::view().role(Role::List).register(backend, &root);
            let mut rs = StyleRules::default();
            rs.flex_direction = Some(FlexDirection::Column);
            rs.gap = Some(Tokenized::Literal(Length::Px(2.0)));
            backend.borrow_mut().apply_style(&root, &Rc::new(rs));
            let mut root = root;
            for item in items {
                let row = backend.borrow_mut().create_element("div");
                let _robot_row = ExtensionElement::view().role(Role::ListItem).register(backend, &row);
                let mut row_rs = StyleRules::default();
                row_rs.flex_direction = Some(FlexDirection::Row);
                row_rs.gap = Some(Tokenized::Literal(Length::Px(theme.base_size * MARKER_GAP)));
                row_rs.margin_left =
                    Some(Tokenized::Literal(Length::Px(item.depth as f32 * LIST_INDENT)));
                backend.borrow_mut().apply_style(&row, &Rc::new(row_rs));
                let mut row = row;

                // The gap is the row's, not trailing spaces in the marker:
                // HTML collapses those, and the marker touched its text.
                let marker = backend.borrow_mut().create_text(&item.marker, a11y);
                drop(ExtensionElement::text(item.marker.clone()).register(backend, &marker));
                let m_rs = TextLook::new(&theme.muted, theme.base_size).rules();
                backend.borrow_mut().apply_style(&marker, &Rc::new(m_rs));
                backend.borrow_mut().insert(&mut row, marker);

                let content = backend.borrow_mut().create_element("div");
                let look = TextLook::new(&theme.text, theme.base_size);
                append_runs(backend, &content, &item.runs, theme, &look, a11y, on_link);
                backend.borrow_mut().insert(&mut row, content);

                backend.borrow_mut().insert(&mut root, row);
            }
            root
        }
        MdBlock::Table { align, head, rows } => {
            // One grid, one item per cell in row-major order: the grid
            // gives every row the same column widths on every host (the
            // `table` SDK's path), and each cell is its own text node, so
            // cells never run together. `Auto` tracks size to content and
            // wrap a cell's text once the table meets its parent's width.
            let grid = backend.borrow_mut().create_element("div");
            let _robot = ExtensionElement::view().role(Role::Table).register(backend, &grid);
            let mut rs = StyleRules::default();
            rs.display = Some(DisplayKind::Grid);
            rs.grid_template_columns = Some(vec![TrackSize::Auto; align.len()]);
            // As wide as its content, up to the column's width.
            rs.align_self = Some(AlignSelf::FlexStart);
            rs.max_width = Some(Tokenized::Literal(Length::Percent(100.0)));
            backend.borrow_mut().apply_style(&grid, &Rc::new(rs));
            let mut grid = grid;
            let rows = std::iter::once((true, head)).chain(rows.iter().map(|r| (false, r)));
            for (is_head, row) in rows {
                for (cell_runs, col_align) in row.iter().zip(align) {
                    // `div`, not `th`/`td`: a browser's own `th` centering
                    // and bolding would make web differ from native.
                    let cell = backend.borrow_mut().create_element("div");
                    let role = if is_head { Role::ColumnHeader } else { Role::Cell };
                    let _robot_cell = ExtensionElement::view().role(role).register(backend, &cell);
                    let mut cell_rs = StyleRules::default();
                    cell_rs.padding_top = Some(Tokenized::Literal(Length::Px(CELL_PAD_Y)));
                    cell_rs.padding_bottom = Some(Tokenized::Literal(Length::Px(CELL_PAD_Y)));
                    cell_rs.padding_left = Some(Tokenized::Literal(Length::Px(CELL_PAD_X)));
                    cell_rs.padding_right = Some(Tokenized::Literal(Length::Px(CELL_PAD_X)));
                    cell_rs.border_bottom_width = Some(Tokenized::Literal(1.0));
                    cell_rs.border_bottom_color =
                        Some(Tokenized::Literal(Color(theme.muted.clone())));
                    // The text node is as wide as its words, so the cell
                    // places it (the column's alignment) and `text_align`
                    // aligns its wrapped lines.
                    cell_rs.align_items = cell_align(*col_align);
                    backend.borrow_mut().apply_style(&cell, &Rc::new(cell_rs));
                    let look = TextLook {
                        bold: is_head,
                        align: text_align(*col_align),
                        ..TextLook::new(&theme.text, theme.base_size)
                    };
                    append_runs(backend, &cell, cell_runs, theme, &look, a11y, on_link);
                    backend.borrow_mut().insert(&mut grid, cell);
                }
            }
            grid
        }
        MdBlock::Rule => {
            let node = backend.borrow_mut().create_element("hr");
            drop(ExtensionElement::view().role(Role::Separator).register(backend, &node));
            let mut rs = StyleRules::default();
            rs.border_top_width = Some(Tokenized::Literal(1.0));
            rs.border_top_color = Some(Tokenized::Literal(Color(theme.muted.clone())));
            zero_margins(&mut rs);
            // A browser's `hr` has `auto` side margins, which centre it at
            // zero width in a flex column: a dot, not a rule.
            rs.margin_left = Some(Tokenized::Literal(Length::Px(0.0)));
            rs.margin_right = Some(Tokenized::Literal(Length::Px(0.0)));
            backend.borrow_mut().apply_style(&node, &Rc::new(rs));
            node
        }
    }
}

/// The complete text style of one text node: its block's color, size,
/// weight, slant and face.
///
/// Every text node carries all of it, because a native node does not
/// inherit text style from its parent: only CSS cascades. A block element
/// (`<p>`, `<h1>`, the root `<div>`) styled with a size leaves the text
/// inside it at the platform default (~17pt on iOS) everywhere but web and
/// SSR. The block nodes keep their own size as well, so a browser's line
/// box (its strut) matches the text.
struct TextLook<'a> {
    color: &'a str,
    size: f32,
    bold: bool,
    italic: bool,
    family: Option<FontFamily>,
    align: Option<TextAlign>,
}

impl<'a> TextLook<'a> {
    fn new(color: &'a str, size: f32) -> Self {
        Self { color, size, bold: false, italic: false, family: None, align: None }
    }

    fn rules(&self) -> StyleRules {
        let mut rs = StyleRules::default();
        rs.color = Some(Tokenized::Literal(Color(self.color.to_string())));
        rs.font_size = Some(Tokenized::Literal(Length::Px(self.size)));
        if self.bold {
            rs.font_weight = Some(FontWeight::Bold);
        }
        if self.italic {
            rs.font_style = Some(FontStyle::Italic);
        }
        rs.font_family = self.family.clone();
        rs.text_align = self.align;
        rs
    }
}

/// Where a table cell places its text node: a column's alignment as the
/// cell's cross-axis alignment; `None` keeps the leading edge.
fn cell_align(align: MdAlign) -> Option<AlignItems> {
    match align {
        MdAlign::Center => Some(AlignItems::Center),
        MdAlign::Right => Some(AlignItems::FlexEnd),
        _ => Some(AlignItems::FlexStart),
    }
}

/// A table column's alignment as a text alignment; `None` keeps the
/// host's natural alignment.
fn text_align(align: MdAlign) -> Option<TextAlign> {
    match align {
        MdAlign::Left => Some(TextAlign::Left),
        MdAlign::Center => Some(TextAlign::Center),
        MdAlign::Right => Some(TextAlign::Right),
        _ => None,
    }
}

/// Append a block's inline runs as ONE styled-text child.
///
/// One node per block, not one per run: a paragraph wraps as a single
/// unit only inside one text engine (the DOM's inline flow, Core Text,
/// a `SpannableString`, cosmic-text). Sibling text nodes are separate
/// layout boxes, which a flex column stacks one per line on every host
/// without an inline formatting context, the GPU and native ones. The
/// runs carry the inline deltas (code face and chip, link color and
/// underline, bold, italic, strike) and each link's target, which the
/// host renders as a real link that opens through the document's
/// `on_link`; the node itself takes the block's whole [`TextLook`].
fn append_runs<H>(
    backend: &Rc<RefCell<H>>,
    parent: &H::Node,
    runs: &[MdRun],
    theme: &MdTheme,
    look: &TextLook<'_>,
    a11y: &AccessibilityProps,
    on_link: &Option<LinkHandler>,
) where
    H: StyleServices + TextOps + IntrospectionOps,
{
    let text_runs: Vec<TextRun> = runs.iter().map(|run| text_run(run, theme)).collect();
    let node = backend.borrow_mut().create_styled_text(&text_runs, a11y);
    let plain: String = runs.iter().map(|run| run.text.as_str()).collect();
    let _robot = ExtensionElement::text(plain).register(backend, &node);
    if has_links(&text_runs) {
        // The app's handler first, then the platform default unless it
        // handled the link — the same callback the `text` handler gives
        // a styled node.
        let on_link = on_link.clone();
        let activate: Rc<dyn Fn(&str)> = Rc::new(move |target: &str| {
            runtime_shared::styled_text::activate_link(target, on_link.as_ref())
        });
        // Each link is a robot `Link` inside its text node, read by its
        // words; a robot press activates it exactly as a reader's does.
        // It has no host node of its own (it is a run), so it shares the
        // text node's frame.
        for (label, target) in link_spans(runs) {
            let activate = activate.clone();
            let press: Rc<dyn Fn()> = Rc::new(move || activate(&target));
            drop(ExtensionElement::link(label, press).role(Role::Link).register(backend, &node));
        }
        backend.borrow_mut().set_text_link_handler(&node, activate);
    }
    backend.borrow_mut().apply_style(&node, &Rc::new(look.rules()));
    let mut parent = parent.clone();
    backend.borrow_mut().insert(&mut parent, node);
}

/// A block's links in reading order, each as its words and its target:
/// consecutive runs with the same target are one link
/// (`[**bold** words](url)` is two runs and one link).
fn link_spans(runs: &[MdRun]) -> Vec<(String, String)> {
    let mut spans: Vec<(String, String)> = Vec::new();
    let mut prev_linked = false;
    for run in runs {
        match &run.link {
            Some(target) => match spans.last_mut() {
                Some((label, t)) if prev_linked && t == target => label.push_str(&run.text),
                _ => spans.push((run.text.clone(), target.clone())),
            },
            None => {}
        }
        prev_linked = run.link.is_some();
    }
    spans
}

/// One markdown run as a styled-text run: `None` style for plain text,
/// so it takes its text node's own color, size and weight.
fn text_run(run: &MdRun, theme: &MdTheme) -> TextRun {
    let mut style = TextRunStyle::default();
    if run.link.is_some() {
        style.color = Some(Tokenized::Literal(Color(theme.link.clone())));
        style.underline = Some(RunUnderline::solid());
    } else if run.code {
        style.color = Some(Tokenized::Literal(Color(theme.code_fg.clone())));
    }
    if run.code {
        style.font_family = Some(mono_family(theme));
        style.background = Some(Tokenized::Literal(Color(theme.code_bg.clone())));
    }
    if run.bold {
        style.font_weight = Some(FontWeight::Bold);
    }
    if run.italic {
        style.font_style = Some(FontStyle::Italic);
    }
    if run.strike {
        style.strikethrough = Some(true);
    }
    let text_run = if style.is_empty() {
        TextRun::plain(run.text.clone())
    } else {
        TextRun::styled(run.text.clone(), style)
    };
    match &run.link {
        Some(target) => text_run.with_link(target.clone()),
        None => text_run,
    }
}

fn mono_family(theme: &MdTheme) -> FontFamily {
    FontFamily::System(
        theme
            .mono_family
            .clone()
            .unwrap_or_else(|| "ui-monospace, SFMono-Regular, Menlo, monospace".to_string()),
    )
}

fn zero_margins(rs: &mut StyleRules) {
    rs.margin_top = Some(Tokenized::Literal(Length::Px(0.0)));
    rs.margin_bottom = Some(Tokenized::Literal(Length::Px(0.0)));
}

fn pad_all(rs: &mut StyleRules, px: f32) {
    rs.padding_top = Some(Tokenized::Literal(Length::Px(px)));
    rs.padding_right = Some(Tokenized::Literal(Length::Px(px)));
    rs.padding_bottom = Some(Tokenized::Literal(Length::Px(px)));
    rs.padding_left = Some(Tokenized::Literal(Length::Px(px)));
}

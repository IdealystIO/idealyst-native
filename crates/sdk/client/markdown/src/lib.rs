//! `markdown` — a CommonMark/GFM document primitive rendered as
//! semantic DOM through one caps-generic scene handler.
//!
//! ## Why a parsed document, not a primitive tree
//!
//! A markdown document is a deep tree: blocks (headings, paragraphs,
//! lists, quotes, code) containing inline runs (bold, italic, code,
//! links). Lowering that tree to framework primitives would emit one
//! styled `text`/`view` node *per inline run* — the exact per-token
//! explosion the `codeblock` SDK was carved out to avoid (a measured
//! 100–300× more backend ops per render). Instead the SDK parses the
//! document author-side and hands ONE payload to the scene registry,
//! whose handler builds the host DOM directly.
//!
//! ## What each host renders
//!
//! [`register`] installs ONE caps-generic handler (`StyleServices +
//! TextOps + ScrollOps + IntrospectionOps`), so **every caps-complete host
//! mounts the identical semantic DOM** (`<h1>`, `<p>`, `<pre>`,
//! `<blockquote>`, `<hr>`, list rows, a table's grid of cells) with
//! per-run inline styling — web, SSR, native and GPU alike.
//! A code block's `<pre>` sits in a horizontal `scroll_view`, so a long
//! line scrolls inside the block rather than widening it past its
//! parent.
//!
//! ## Styling
//!
//! Every element is a slot of [`MarkdownStyles`], declared with
//! `component_styles!` in the idea theme's tokens, so markdown follows the
//! app's theme (and its light/dark switch) with no code. Restyle a slot for
//! the whole app at boot with `MarkdownStyles::restyle(|s| …)`, or for one
//! instance with [`MarkdownProps::styles`]. [`MarkdownProps::line_height`]
//! sets the line height as a multiple of each element's font size. The
//! `styles` module says how a slot reaches block and text nodes.
//!
//! ## Usage
//!
//! ```ignore
//! use markdown::{Markdown, MarkdownSlotStyles};
//!
//! // At app bootstrap: the boot entry's `register` argument IS the
//! // registration seam.
//! backend_web::newcore::start_in("#app", markdown::register, app);
//!
//! // In a component tree:
//! ui! { Markdown(source = "# Hello\n\nWorld **bold**".to_string(), line_height = Some(1.5)) }
//!
//! // Or the low-level builder:
//! markdown::markdown("# Hi").styles(MarkdownSlotStyles::default().root(my_root_rules()))
//! ```
//!
//! Bare web addresses (`https://…`, `www.…`) are links, by GFM's autolink
//! literal rules; [`MarkdownProps::autolinks`] turns that off.
//!
//! [`MarkdownProps::code_block`] renders each code block yourself, as the
//! block it would draw plus anything around it (a copy button on hover).
//!
//! An UNREGISTERED payload panics at realize (the scene contract), so a
//! missed `register` fails loud.
#![deny(missing_docs)]

mod autolink;
mod ir;
mod parse;
mod styles;

// The parsed IR is pure data (serde, no core types).
pub use ir::{MarkdownDoc, MdAlign, MdBlock, MdListItem, MdRun};
pub use styles::{MarkdownLevel, MarkdownRestyle, MarkdownSlotStyles, MarkdownStyles};

use std::any::Any;
use std::cell::RefCell;
use std::rc::Rc;

use runtime_shared::accessibility::{AccessibilityProps, Role};
use runtime_shared::styled_text::{has_links, LinkHandler};
pub use runtime_shared::LinkAction;
use runtime_shared::{
    AlignItems, AlignSelf, DisplayKind, FlexDirection, Length, Ref, ScrollAxis, StyleRules, TextAlign, TextRun,
    TextRunStyle, Tokenized, TrackSize,
};
use runtime_scene::{item, Element, Host, MountCx, Registry};
use runtime_vocabulary::caps::{IntrospectionOps, ScrollOps, TextOps};
use runtime_vocabulary::glue::{effect, switch, BuildElement, IntoElement, Reactive};
use runtime_vocabulary::robot_ext::ExtensionElement;
use runtime_vocabulary::style_attach::{themed_text_rules, StyleServices};

use styles::{overlay, track_rule_tokens, track_run_tokens, InlineLooks, Look, Part, SharedStyles, Slot};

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
pub struct MarkdownProps {
    /// The CommonMark/GFM source to render. Static or reactive: a live
    /// `Signal`/`rx!` rebuilds the document when it changes.
    pub source: Reactive<String>,
    /// This instance's per-slot overrides, layered over the
    /// [`MarkdownStyles`] slots (any field set wins). The root is
    /// `styles.root`.
    pub styles: MarkdownSlotStyles,
    /// Line height as a multiple of each element's font size (`1.5`).
    /// `StyleRules::line_height` is absolute px, so markdown multiplies
    /// per element: a heading and a paragraph each get their own. A slot
    /// that sets its own `line_height` keeps it. `None`, the default,
    /// leaves the host's normal line height.
    pub line_height: Option<f32>,
    /// Turn bare web addresses in the text (`https://…`, `http://…`,
    /// `www.…`) into links, by GFM's autolink literal rules for where an
    /// address ends. A `www.` link goes to `http://www.…`. Text in code
    /// spans, code blocks and `[x](url)` links is left as it is. `true`,
    /// the default.
    pub autolinks: bool,
    /// Handle a link (`[x](url)`, `<url>` or a bare address) yourself: called with the
    /// link's target when the reader activates it. Return
    /// [`LinkAction::Handled`] to stop there, or [`LinkAction::Open`] to
    /// let the platform open it (a new tab on web, the system's URL
    /// handler on native). `None`, the default, opens every link the
    /// platform may open by default: `http(s)`, `mailto:`, `tel:`, `sms:`
    /// and relative ones
    /// ([`link_opens_by_default`](runtime_shared::primitives::link::link_opens_by_default)).
    /// A document from a person or a model can link `javascript:` or a
    /// `file:` program, and those open nothing, whatever this returns; to
    /// open another scheme, call `open_url` here and return `Handled`.
    pub on_link: Option<LinkHandler>,
    /// Render each code block yourself: called with the block's code and
    /// language and the block markdown would draw, it returns what goes in
    /// the block's place, such as that block in a `view` with a copy
    /// button over its corner. It runs while the document builds, like
    /// any child, so the element it returns can hold its own state (a
    /// hover flag). `None`, the default, draws every code block as is.
    pub code_block: Option<CodeBlockRender>,
}

/// A code block, as a [`MarkdownProps::code_block`] override receives it.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct CodeBlockInfo {
    /// The block's code, verbatim, without the fence lines.
    pub code: String,
    /// The fence's language: the first word of its info string
    /// (```` ```rust ```` is `rust`). `None` for an indented block or a
    /// fence without one.
    pub lang: Option<String>,
}

/// A [`MarkdownProps::code_block`] override: the block's code and the
/// block markdown would draw, to what goes in its place.
pub type CodeBlockRender = Rc<dyn Fn(CodeBlockInfo, Element) -> Element>;

impl Default for MarkdownProps {
    fn default() -> Self {
        Self {
            source: Reactive::Static(String::new()),
            styles: MarkdownSlotStyles::default(),
            line_height: None,
            autolinks: true,
            on_link: None,
            code_block: None,
        }
    }
}

/// The `ui!` tag for the markdown component — struct-literal dispatch
/// (`Markdown(source = …)`) resolves through this alias to
/// [`MarkdownProps`]'s [`BuildElement`] impl, the same contract
/// `#[component]` generates.
pub type Markdown = MarkdownProps;

impl BuildElement for MarkdownProps {
    /// A reactive region keyed on the source. `switch` re-runs the branch
    /// only when the source actually differs (dedupe-on-equal-scrutinee),
    /// so a static source builds exactly once. Styles need no rebuild: a
    /// theme switch re-applies them in place.
    fn build(self) -> Element {
        let MarkdownProps { source, styles, line_height, autolinks, on_link, code_block } = self;
        // idealyst-lint-disable-next-line prefer-ui-control-flow -- keyed rebuild of one shape: the rendered document per source
        switch(
            move || source.get(),
            move |src| {
                let mut md = markdown(src.clone()).styles(styles.clone()).autolinks(autolinks);
                if let Some(multiple) = line_height {
                    md = md.line_height(multiple);
                }
                if let Some(handler) = &on_link {
                    md = md.on_link(handler.clone());
                }
                if let Some(render) = &code_block {
                    md = md.code_block(render.clone());
                }
                md.into_element()
            },
        )
    }
}

// ============================================================================
// Payload + builder
// ============================================================================

/// Scene payload for the markdown item. The ref-fill is a single-take
/// slot (the vocabulary `PrimCell` discipline, inlined): the scene hands
/// the handler a shared `&Rc<Self>`, but the fill must move at mount.
struct MarkdownPrim {
    doc: MarkdownDoc,
    styles: SharedStyles,
    line_height: Option<f32>,
    on_link: Option<LinkHandler>,
    /// Whether the item's children are the code blocks' overrides, one
    /// per `MdBlock::CodeBlock` in document order.
    code_blocks_overridden: bool,
    ref_fill: RefCell<Option<Box<dyn FnOnce(Rc<dyn Any>)>>>,
}

/// Scene payload for one code block drawn on its own: the block a
/// [`MarkdownProps::code_block`] override receives, styled from its
/// document's slots.
struct CodeBlockPrim {
    text: String,
    styles: SharedStyles,
    line_height: Option<f32>,
}

/// Author-side builder returned by [`markdown`].
pub struct MarkdownBound {
    /// Parsed in `into_element`, once the options that change the parse
    /// are known.
    source: String,
    autolinks: bool,
    styles: MarkdownSlotStyles,
    line_height: Option<f32>,
    on_link: Option<LinkHandler>,
    code_block: Option<CodeBlockRender>,
    ref_fill: Option<Box<dyn FnOnce(Rc<dyn Any>)>>,
}

/// Low-level builder: a markdown scene item from a source string.
///
/// Prefer the [`Markdown`] tag for a reactive source; this is the escape
/// hatch for one-shot rendering or custom plumbing.
pub fn markdown(source: impl Into<String>) -> MarkdownBound {
    MarkdownBound {
        source: source.into(),
        autolinks: true,
        styles: MarkdownSlotStyles::default(),
        line_height: None,
        on_link: None,
        code_block: None,
        ref_fill: None,
    }
}

impl MarkdownBound {
    /// This instance's slot overrides — see [`MarkdownProps::styles`].
    pub fn styles(mut self, styles: MarkdownSlotStyles) -> Self {
        self.styles = styles;
        self
    }

    /// Line height as a multiple of each element's font size — see
    /// [`MarkdownProps::line_height`].
    pub fn line_height(mut self, multiple: f32) -> Self {
        self.line_height = Some(multiple);
        self
    }

    /// Whether bare web addresses become links — see
    /// [`MarkdownProps::autolinks`].
    pub fn autolinks(mut self, autolinks: bool) -> Self {
        self.autolinks = autolinks;
        self
    }

    /// Handle the document's links yourself — see
    /// [`MarkdownProps::on_link`].
    pub fn on_link(mut self, on_link: LinkHandler) -> Self {
        self.on_link = Some(on_link);
        self
    }

    /// Render each code block yourself — see [`MarkdownProps::code_block`].
    pub fn code_block(mut self, render: CodeBlockRender) -> Self {
        self.code_block = Some(render);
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
    /// With a [`MarkdownBound::code_block`] override, the override runs
    /// here, at build time, once per code block: its elements become the
    /// item's children, which the mount realizes in the blocks' places.
    fn into_element(self) -> Element {
        let styles: SharedStyles = Rc::new(self.styles);
        let line_height = self.line_height;
        let (doc, code_langs) = crate::parse::parse_with_langs(&self.source, self.autolinks);
        let code_blocks: Vec<Element> = match &self.code_block {
            None => Vec::new(),
            Some(render) => {
                let texts = doc.blocks.iter().filter_map(|block| match block {
                    MdBlock::CodeBlock { text } => Some(text),
                    _ => None,
                });
                texts
                    .zip(code_langs.iter().cloned().chain(std::iter::repeat(None)))
                    .map(|(text, lang)| {
                        let block =
                            item(CodeBlockPrim { text: text.clone(), styles: styles.clone(), line_height }, Vec::new());
                        render(CodeBlockInfo { code: text.clone(), lang }, block)
                    })
                    .collect()
            }
        };
        item(
            MarkdownPrim {
                doc,
                styles,
                line_height,
                on_link: self.on_link,
                code_blocks_overridden: self.code_block.is_some(),
                ref_fill: RefCell::new(self.ref_fill),
            },
            code_blocks,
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
// Handler + registration seam
// ============================================================================

/// Register the markdown payload handler on a scene registry. Pass this
/// as the boot registration seam (the `register` argument of
/// `backend_web::newcore::start_in` / `backend_ssr::newcore::
/// render_path_with`) — ONE generic registration for every
/// caps-complete host, because the handler needs nothing beyond the caps
/// traits (semantic DOM, no `web_sys`).
pub fn register<H>(registry: &mut Registry<H>)
where
    H: StyleServices + TextOps + ScrollOps + IntrospectionOps + 'static,
{
    registry.register::<MarkdownPrim, _>(mount_markdown::<H>);
    registry.register::<CodeBlockPrim, _>(mount_code_block::<H>);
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
    H: Host + StyleServices + TextOps + ScrollOps + IntrospectionOps + 'static,
{
    #[cfg(target_arch = "wasm32")]
    {
        runtime_scene::defer_registration::<H, _>(|registry| {
            registry.register_deferred::<MarkdownPrim, _>(mount_markdown::<H>);
            registry.register_deferred::<CodeBlockPrim, _>(mount_code_block::<H>);
        });
    }
}

/// What the build pass collects for the document's style effect.
struct Build<'a, H: Host> {
    backend: &'a Rc<RefCell<H>>,
    a11y: AccessibilityProps,
    on_link: &'a Option<LinkHandler>,
    inline: InlineLooks,
    /// Every styled node and its look, in creation order.
    looks: Vec<(H::Node, Look)>,
    /// Every styled-text node with styled runs, re-realized on a theme
    /// switch.
    texts: Vec<(H::Node, Vec<TextRun>)>,
}

/// Mount handler: the outer `<div>` column, one semantic element per
/// block with ONE styled-text child per text, then one effect that styles
/// every node from its slot, then the ref filled. No `release_external`
/// teardown — the root comes from `create_element`, so teardown is the
/// ordinary node removal (the codeblock posture for the caps-generic
/// class).
fn mount_markdown<H>(cx: &mut MountCx<'_, H>, prim: &Rc<MarkdownPrim>, children: Vec<Element>) -> H::Node
where
    H: StyleServices + TextOps + ScrollOps + IntrospectionOps + 'static,
{
    let backend = cx.backend().clone();
    let mut b = Build {
        backend: &backend,
        a11y: AccessibilityProps::default(),
        on_link: &prim.on_link,
        inline: InlineLooks::resolve(&prim.styles),
        looks: Vec::new(),
        texts: Vec::new(),
    };

    let root = backend.borrow_mut().create_element("div");
    // Robot registration: the document, each block by its role, each text
    // node by its words and each link, so `find_element` reaches them and
    // `click` opens a link. Every guard below drops innermost first.
    let _robot = ExtensionElement::view().register(&backend, &root);
    let column = StyleRules { flex_direction: Some(FlexDirection::Column), ..StyleRules::default() };
    b.looks.push((root.clone(), Look::new(column, vec![(Slot::Root, Part::Whole)])));

    let mut root = root;
    // A code block's override, realized where the block would be.
    let mut overrides = children.into_iter();
    for block in &prim.doc.blocks {
        if prim.code_blocks_overridden && matches!(block, MdBlock::CodeBlock { .. }) {
            if let Some(element) = overrides.next() {
                cx.realize_children_into(&mut root, vec![element]);
            }
            continue;
        }
        let node = build_block(&mut b, block);
        backend.borrow_mut().insert(&mut root, node);
    }

    let Build { looks, texts, .. } = b;
    apply_styles(&backend, prim.styles.clone(), prim.line_height, looks, texts);

    if let Some(fill) = prim.ref_fill.borrow_mut().take() {
        let any_node: Rc<dyn Any> = Rc::new(root.clone());
        fill(any_node);
    }
    root
}

/// Mount handler for a code block drawn on its own (the block a
/// `code_block` override receives): the same nodes and looks as a code
/// block inside a document, styled by its own effect.
fn mount_code_block<H>(cx: &mut MountCx<'_, H>, prim: &Rc<CodeBlockPrim>, _children: Vec<Element>) -> H::Node
where
    H: StyleServices + TextOps + ScrollOps + IntrospectionOps + 'static,
{
    let backend = cx.backend().clone();
    let on_link = None;
    let mut b = Build {
        backend: &backend,
        a11y: AccessibilityProps::default(),
        on_link: &on_link,
        inline: InlineLooks::resolve(&prim.styles),
        looks: Vec::new(),
        texts: Vec::new(),
    };
    let node = build_code_block(&mut b, &prim.text);
    let Build { looks, texts, .. } = b;
    apply_styles(&backend, prim.styles.clone(), prim.line_height, looks, texts);
    node
}

/// Style every node from its look, from ONE effect for the document. Its
/// first run is the mount's styling. It reads the tokens it applies (a
/// token read inside a world effect subscribes it to the theme's
/// version), so a theme switch re-runs it: every look is re-applied and
/// every styled run re-realized, and the backend resolves the new token
/// values on every host. One effect, not one per node: a chat holds many
/// documents of many nodes.
fn apply_styles<H>(
    backend: &Rc<RefCell<H>>,
    styles: SharedStyles,
    line_height: Option<f32>,
    looks: Vec<(H::Node, Look)>,
    texts: Vec<(H::Node, Vec<TextRun>)>,
) where
    H: StyleServices + TextOps + 'static,
{
    // A native text node takes the theme's colour and font where its slots
    // name none, as a `text` element does.
    let themed = themed_text_rules(backend);
    let backend = backend.clone();
    let mut first = true;
    let _styling = effect(move || {
        for (node, look) in &looks {
            let mut rules = Rc::new(look.rules(&styles, line_height));
            track_rule_tokens(&rules);
            if look.draws_text {
                rules = themed(rules);
            }
            backend.borrow_mut().apply_style(node, &rules);
        }
        for (node, runs) in &texts {
            for run in runs {
                if let Some(style) = &run.style {
                    track_run_tokens(style);
                }
            }
            // The runs were realized at create; only a later run changes them.
            if !first {
                backend.borrow_mut().update_styled_text(node, runs);
            }
        }
        first = false;
    });
}

fn build_block<H>(b: &mut Build<'_, H>, block: &MdBlock) -> H::Node
where
    H: StyleServices + TextOps + ScrollOps + IntrospectionOps,
{
    let backend = b.backend;
    match block {
        MdBlock::Heading { level, runs } => {
            let level = (*level).clamp(1, 6);
            let node = backend.borrow_mut().create_element(&format!("h{level}"));
            let _robot = ExtensionElement::view().role(Role::Header).register(backend, &node);
            b.looks.push((node.clone(), Look::new(no_margins(), vec![(Slot::Heading(level), Part::Whole)])));
            append_runs(b, &node, runs, &[Slot::Root, Slot::Heading(level)], StyleRules::default());
            node
        }
        MdBlock::Paragraph { runs } => {
            let node = backend.borrow_mut().create_element("p");
            let _robot = ExtensionElement::view().role(Role::Text).register(backend, &node);
            b.looks.push((node.clone(), Look::new(no_margins(), vec![(Slot::Paragraph, Part::Whole)])));
            append_runs(b, &node, runs, &[Slot::Root, Slot::Paragraph], StyleRules::default());
            node
        }
        MdBlock::CodeBlock { text } => build_code_block(b, text),
        MdBlock::Quote { runs } => {
            let node = backend.borrow_mut().create_element("blockquote");
            let _robot = ExtensionElement::view().role(Role::Group).register(backend, &node);
            b.looks.push((node.clone(), Look::new(no_margins(), vec![(Slot::Quote, Part::Whole)])));
            append_runs(b, &node, runs, &[Slot::Root, Slot::Quote], StyleRules::default());
            node
        }
        MdBlock::List { ordered: _, items } => {
            let mut list = backend.borrow_mut().create_element("div");
            let _robot = ExtensionElement::view().role(Role::List).register(backend, &list);
            let column = StyleRules { flex_direction: Some(FlexDirection::Column), ..StyleRules::default() };
            b.looks.push((list.clone(), Look::new(column, vec![(Slot::List, Part::Whole)])));
            for item in items {
                let mut row = backend.borrow_mut().create_element("div");
                let _robot_row = ExtensionElement::view().role(Role::ListItem).register(backend, &row);
                let flex_row = StyleRules { flex_direction: Some(FlexDirection::Row), ..StyleRules::default() };
                let mut look = Look::new(flex_row, vec![(Slot::ListItem, Part::Whole)]);
                look.indent_depth = Some(item.depth);
                b.looks.push((row.clone(), look));

                // The gap is the row's, not trailing spaces in the marker:
                // HTML collapses those, and the marker touched its text.
                let marker = backend.borrow_mut().create_text(&item.marker, &b.a11y);
                drop(ExtensionElement::text(item.marker.clone()).register(backend, &marker));
                b.looks.push((marker.clone(), Look::text([Slot::Root, Slot::ListItem, Slot::ListMarker])));
                backend.borrow_mut().insert(&mut row, marker);

                let content = backend.borrow_mut().create_element("div");
                append_runs(b, &content, &item.runs, &[Slot::Root, Slot::ListItem], StyleRules::default());
                backend.borrow_mut().insert(&mut row, content);

                backend.borrow_mut().insert(&mut list, row);
            }
            list
        }
        MdBlock::Table { align, head, rows } => {
            // One grid, one item per cell in row-major order: the grid
            // gives every row the same column widths on every host (the
            // `table` SDK's path), and each cell is its own text node, so
            // cells never run together. `Auto` tracks size to content and
            // wrap a cell's text once the table meets its parent's width.
            let mut grid = backend.borrow_mut().create_element("div");
            let _robot = ExtensionElement::view().role(Role::Table).register(backend, &grid);
            let grid_rules = StyleRules {
                display: Some(DisplayKind::Grid),
                grid_template_columns: Some(vec![TrackSize::Auto; align.len()]),
                // As wide as its content, up to the column's width.
                align_self: Some(AlignSelf::FlexStart),
                max_width: Some(Tokenized::Literal(Length::Percent(100.0))),
                ..StyleRules::default()
            };
            b.looks.push((grid.clone(), Look::new(grid_rules, vec![(Slot::Table, Part::Whole)])));
            let rows = std::iter::once((true, head)).chain(rows.iter().map(|r| (false, r)));
            for (is_head, row) in rows {
                for (cell_runs, col_align) in row.iter().zip(align) {
                    // `div`, not `th`/`td`: a browser's own `th` centering
                    // and bolding would make web differ from native.
                    let cell = backend.borrow_mut().create_element("div");
                    let (role, slot) =
                        if is_head { (Role::ColumnHeader, Slot::TableHeaderCell) } else { (Role::Cell, Slot::TableCell) };
                    let _robot_cell = ExtensionElement::view().role(role).register(backend, &cell);
                    // The text node is as wide as its words, so the cell
                    // places it (the column's alignment) and `text_align`
                    // aligns its wrapped lines. The column's alignment is
                    // the document's, so it goes over the slot.
                    let mut look = Look::new(StyleRules::default(), vec![(slot, Part::Whole)]);
                    look.over.align_items = cell_align(*col_align);
                    b.looks.push((cell.clone(), look));
                    let over = StyleRules { text_align: text_align(*col_align), ..StyleRules::default() };
                    append_runs(b, &cell, cell_runs, &[Slot::Root, slot], over);
                    backend.borrow_mut().insert(&mut grid, cell);
                }
            }
            grid
        }
        MdBlock::Rule => {
            let node = backend.borrow_mut().create_element("hr");
            drop(ExtensionElement::view().role(Role::Separator).register(backend, &node));
            // A browser's `hr` has `auto` side margins, which centre it at
            // zero width in a flex column: a dot, not a rule.
            let rules = StyleRules {
                margin_left: Some(Tokenized::Literal(Length::Px(0.0))),
                margin_right: Some(Tokenized::Literal(Length::Px(0.0))),
                ..no_margins()
            };
            b.looks.push((node.clone(), Look::new(rules, vec![(Slot::Rule, Part::Whole)])));
            node
        }
    }
}

/// A code block: a horizontal `scroll_view` holding a `<pre>` with the
/// code's text.
fn build_code_block<H>(b: &mut Build<'_, H>, text: &str) -> H::Node
where
    H: StyleServices + TextOps + ScrollOps + IntrospectionOps,
{
    let backend = b.backend;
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
    let scroller = backend.borrow_mut().create_scroll_view(ScrollAxis::Horizontal, None, &b.a11y);
    let _robot = ExtensionElement::view().role(Role::Group).register(backend, &scroller);
    b.looks.push((scroller.clone(), Look::new(StyleRules::default(), vec![(Slot::CodeBlock, Part::NoPadding)])));

    let mut pre = backend.borrow_mut().create_element("pre");
    // Short code still fills the panel's width.
    let pre_rules = StyleRules { min_width: Some(Tokenized::Literal(Length::Percent(100.0))), ..no_margins() };
    b.looks.push((
        pre.clone(),
        Look::new(pre_rules, vec![(Slot::Root, Part::Text), (Slot::CodeBlock, Part::PaddingAndText)]),
    ));
    let txt = backend.borrow_mut().create_text(text, &b.a11y);
    drop(ExtensionElement::text(text.to_string()).register(backend, &txt));
    b.looks.push((txt.clone(), Look::text([Slot::Root, Slot::CodeBlock])));
    backend.borrow_mut().insert(&mut pre, txt);
    let mut scroller = scroller;
    backend.borrow_mut().insert(&mut scroller, pre);
    scroller
}

/// Where a table cell places its text node: a column's alignment as the
/// cell's cross-axis alignment; the leading edge otherwise.
fn cell_align(align: MdAlign) -> Option<AlignItems> {
    match align {
        MdAlign::Center => Some(AlignItems::Center),
        MdAlign::Right => Some(AlignItems::FlexEnd),
        _ => Some(AlignItems::FlexStart),
    }
}

/// A table column's alignment as a text alignment; `None` keeps the
/// slot's (or the host's natural) alignment.
fn text_align(align: MdAlign) -> Option<TextAlign> {
    match align {
        MdAlign::Left => Some(TextAlign::Left),
        MdAlign::Center => Some(TextAlign::Center),
        MdAlign::Right => Some(TextAlign::Right),
        _ => None,
    }
}

/// Append a block's inline runs as ONE styled-text child, styled from the
/// text fields of `slots` (in order) with `over` on top.
///
/// One node per block, not one per run: a paragraph wraps as a single
/// unit only inside one text engine (the DOM's inline flow, Core Text,
/// a `SpannableString`, cosmic-text). Sibling text nodes are separate
/// layout boxes, which a flex column stacks one per line on every host
/// without an inline formatting context, the GPU and native ones. The
/// runs carry the inline slots (code, link, strong, emphasis,
/// strikethrough) and each link's target, which the host renders as a
/// real link that opens through the document's `on_link`.
fn append_runs<H>(b: &mut Build<'_, H>, parent: &H::Node, runs: &[MdRun], slots: &[Slot], over: StyleRules)
where
    H: StyleServices + TextOps + IntrospectionOps,
{
    let backend = b.backend;
    let text_runs: Vec<TextRun> = runs.iter().map(|run| text_run(run, &b.inline)).collect();
    let node = backend.borrow_mut().create_styled_text(&text_runs, &b.a11y);
    let plain: String = runs.iter().map(|run| run.text.as_str()).collect();
    let _robot = ExtensionElement::text(plain).register(backend, &node);
    if has_links(&text_runs) {
        // The app's handler first, then the platform default unless it
        // handled the link — the same callback the `text` handler gives
        // a styled node.
        let on_link = b.on_link.clone();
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
    let mut look = Look::text(slots.iter().copied());
    look.over = over;
    b.looks.push((node.clone(), look));
    if text_runs.iter().any(|r| r.style.is_some()) {
        b.texts.push((node.clone(), text_runs));
    }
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
        if let Some(target) = &run.link {
            match spans.last_mut() {
                Some((label, t)) if prev_linked && t == target => label.push_str(&run.text),
                _ => spans.push((run.text.clone(), target.clone())),
            }
        }
        prev_linked = run.link.is_some();
    }
    spans
}

/// One markdown run as a styled-text run: its inline slots layered (code,
/// then link, strong, emphasis, strikethrough), or a plain run, which
/// takes its text node's own look.
fn text_run(run: &MdRun, inline: &InlineLooks) -> TextRun {
    let mut style = TextRunStyle::default();
    if run.code {
        overlay(&mut style, &inline.code);
    }
    if run.link.is_some() {
        overlay(&mut style, &inline.link);
    }
    if run.bold {
        overlay(&mut style, &inline.strong);
    }
    if run.italic {
        overlay(&mut style, &inline.emphasis);
    }
    if run.strike {
        overlay(&mut style, &inline.strikethrough);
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

/// Zeroed block margins: a browser's own `h1`/`p`/`pre`/`blockquote`
/// margins would otherwise add to the column's gap on web alone. A
/// slot's own margins go over this.
fn no_margins() -> StyleRules {
    StyleRules {
        margin_top: Some(Tokenized::Literal(Length::Px(0.0))),
        margin_bottom: Some(Tokenized::Literal(Length::Px(0.0))),
        ..StyleRules::default()
    }
}

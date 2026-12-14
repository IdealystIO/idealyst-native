//! The parsed, render-ready markdown intermediate representation.
//!
//! Parsing (`parse.rs`) lowers a CommonMark source string into a flat
//! list of [`MdBlock`]s, each carrying a sequence of styled inline
//! [`MdRun`]s. The document carries no colors or sizes: how each element
//! looks is the `MarkdownStyles` slots, resolved by the mount handler, so
//! a restyle or a theme switch never re-parses.
//!
//! Everything here is `Clone + PartialEq + Serialize + Deserialize` so
//! that (a) the `Markdown` component can key a reactive `switch` on
//! its source and rebuild on change, and (b) the doc crosses the
//! runtime-server wire as JSON.

use serde::{Deserialize, Serialize};

/// One inline run of text with its (boolean) inline styles. How it looks
/// comes at render time from its flags (the `strong`, `emphasis`,
/// `strikethrough`, `code_inline` and `link` slots) and its block's slot —
/// not stored per run.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MdRun {
    /// The literal text of this run (already entity-decoded by the parser).
    pub text: String,
    /// Rendered bold (`**x**` / `__x__`), or part of a heading.
    pub bold: bool,
    /// Rendered italic (`*x*` / `_x_`).
    pub italic: bool,
    /// Inline code span (`` `x` ``): the `code_inline` slot.
    pub code: bool,
    /// Struck through (GFM `~~x~~`).
    pub strike: bool,
    /// Part of a link (`[x](url)`): the destination. Rendered with the
    /// `link` slot, as a real link every host can open (see
    /// `MarkdownProps::on_link`).
    pub link: Option<String>,
}

impl MdRun {
    /// A plain run inheriting only the ambient block style.
    pub fn plain(text: impl Into<String>) -> Self {
        MdRun {
            text: text.into(),
            bold: false,
            italic: false,
            code: false,
            strike: false,
            link: None,
        }
    }
}

/// A single document-level block. The renderer emits exactly one logical
/// "paragraph" of native text per block (separated by blank lines on the
/// single-node native backends; a semantic element on web).
///
/// Non-exhaustive: a `match` on it needs a `_` arm, so a new block kind
/// is not a breaking change.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum MdBlock {
    /// `# ..` through `###### ..`.
    Heading {
        /// Heading level, 1–6.
        level: u8,
        /// Inline content.
        runs: Vec<MdRun>,
    },
    /// A normal paragraph.
    Paragraph {
        /// Inline content.
        runs: Vec<MdRun>,
    },
    /// A fenced or indented code block. Stored as raw text (no syntax
    /// highlighting in v1 — see README); rendered monospace with the
    /// code background.
    CodeBlock {
        /// The verbatim code body (fence info string is discarded).
        text: String,
    },
    /// A block quote, flattened to inline runs (one logical line; nested
    /// paragraphs are joined with newlines).
    Quote {
        /// Inline content of the quote.
        runs: Vec<MdRun>,
    },
    /// A list. `ordered` selects bullet vs. number; each item is a single
    /// flattened line of runs plus its nesting `depth` (0 = top level).
    List {
        /// `true` for `1.`-style ordered lists, `false` for bullets.
        ordered: bool,
        /// The flattened items (nested levels included, with `depth`).
        items: Vec<MdListItem>,
    },
    /// A thematic break (`---`).
    Rule,
    /// A GFM pipe table. Every row (the header included) has exactly
    /// `align.len()` cells: the parser pads a short row with empty cells
    /// and drops the extra cells of a long one, so the columns line up.
    Table {
        /// Each column's alignment, from the delimiter row.
        align: Vec<MdAlign>,
        /// The header row: one cell's runs per column.
        head: Vec<Vec<MdRun>>,
        /// The body rows, each one cell's runs per column.
        rows: Vec<Vec<Vec<MdRun>>>,
    },
}

/// A table column's alignment, from its delimiter cell: `---` is
/// `None`, `:--` is `Left`, `:-:` is `Center`, `--:` is `Right`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum MdAlign {
    /// No alignment given: the host's natural (leading) alignment.
    None,
    /// `:--`
    Left,
    /// `:-:`
    Center,
    /// `--:`
    Right,
}

/// One list item: a flattened line of runs, its nesting depth, and the
/// resolved marker glyph (`•` or `1.`). Nested lists are expanded into
/// sibling items with a larger `depth` at parse time.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MdListItem {
    /// The item's flattened inline content.
    pub runs: Vec<MdRun>,
    /// Nesting depth (0 = top level); drives indentation.
    pub depth: u8,
    /// The resolved leading marker glyph (`•` or `1.`). Empty on the row
    /// that carries an item's text after a nested block split it.
    pub marker: String,
}

/// A parsed, render-ready document: its blocks, in order. This is the
/// scene payload the mount handler dispatches on.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MarkdownDoc {
    /// The document's blocks, in order.
    pub blocks: Vec<MdBlock>,
}

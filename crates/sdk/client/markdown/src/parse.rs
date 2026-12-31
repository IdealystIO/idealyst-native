//! CommonMark/GFM source → [`MarkdownDoc`] block list.
//!
//! A small state machine over `pulldown-cmark`'s event stream. It
//! flattens the document into the renderer's one-node-per-block shape:
//! inline emphasis/strong/code/link/strike become per-run flags;
//! nested lists expand into sibling [`MdListItem`]s with a larger
//! `depth`; block quotes and list items flatten their inner paragraphs
//! into a single line of runs.
//!
//! A block the IR can't hold inside a list item or a quote (a code block,
//! a table, a rule) splits its container: the items or quote text before
//! it are emitted first, then the block, then a new `List` (numbering and
//! depth carried on) or `Quote` for what follows. So blocks always come
//! out in source order.
//!
//! GFM tables become an [`MdBlock::Table`], one run list per cell.
//!
//! Bare web addresses become links (`autolink.rs`) unless turned off.
//!
//! Deliberately out of scope for v1 (documented in the README): images,
//! task-list checkboxes, footnotes, and syntax highlighting of
//! code-block bodies. These either parse to nothing or degrade to plain
//! text rather than panicking.

use pulldown_cmark::{
    Alignment, CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd,
};

use crate::autolink::{self, Autolink};
use crate::ir::{MarkdownDoc, MdAlign, MdBlock, MdListItem, MdRun};

/// Parse `source`, and with it each code block's language, in the order
/// the code blocks appear in the document's blocks: a fence's info string,
/// first word (```` ```rust ```` is `rust`), `None` for an indented block
/// or a bare fence. Kept beside the IR, not in `MdBlock::CodeBlock`, whose
/// fields are public.
///
/// `autolinks` links bare web addresses ([`autolink`]).
pub(crate) fn parse_with_langs(source: &str, autolinks: bool) -> (MarkdownDoc, Vec<Option<String>>) {
    let mut opts = Options::empty();
    opts.insert(Options::ENABLE_STRIKETHROUGH);
    opts.insert(Options::ENABLE_TABLES);
    opts.insert(Options::ENABLE_TASKLISTS);

    let mut st = Builder::default();
    let protected = if autolinks { autolink::protect(source, opts) } else { None };
    let source = match protected {
        Some((protected, links)) => {
            st.autolinks = links;
            std::borrow::Cow::Owned(protected)
        }
        None => std::borrow::Cow::Borrowed(source),
    };
    for ev in Parser::new_ext(&source, opts) {
        st.event(ev);
    }
    st.finish();
    (MarkdownDoc { blocks: st.blocks }, st.code_langs)
}

/// One open list level: whether it's ordered and the next number to emit.
struct ListFrame {
    ordered: bool,
    next_no: u64,
    depth: u8,
}

#[derive(Default)]
struct Builder {
    blocks: Vec<MdBlock>,

    // Inline style nesting counters / current link target.
    bold: u32,
    italic: u32,
    strike: u32,
    link: Option<String>,

    // The runs accumulator for whatever block is currently open.
    runs: Vec<MdRun>,

    // Block context.
    heading_level: Option<u8>,
    in_paragraph: bool,
    in_quote: bool,

    // List context: a stack of open levels + the flat item list of the
    // OUTERMOST list (nested levels append here with a larger depth).
    lists: Vec<ListFrame>,
    list_items: Vec<MdListItem>,
    list_ordered_root: bool,
    // `item_open` is the current item-being-built flag. A nested list
    // flushes the parent item before descending (CommonMark keeps the
    // parent `Item` open across the child `List`), so `End(Item)` only
    // pushes when the item wasn't already flushed.
    item_open: bool,
    item_runs: Vec<MdRun>,
    item_depth: u8,
    item_marker: String,
    // Set when a nested block split the open item: its text after the
    // block resumes as a row with no marker at the same depth.
    item_resume: bool,

    // Code block accumulation.
    in_code: bool,
    code_text: String,
    // Each code block's language, in document order.
    code_langs: Vec<Option<String>>,

    // The table being built, while one is open.
    table: Option<TableState>,

    // The addresses `source`'s placeholders stand for.
    autolinks: Vec<Autolink>,
}

/// An open GFM table: its alignments, the rows finished so far, and the
/// cells of the row being built. A cell's runs accumulate in
/// `Builder::runs` and move here at `End(TableCell)`.
struct TableState {
    align: Vec<MdAlign>,
    head: Vec<Vec<MdRun>>,
    rows: Vec<Vec<Vec<MdRun>>>,
    row: Vec<Vec<MdRun>>,
}

impl Builder {
    fn event(&mut self, ev: Event) {
        match ev {
            Event::Start(tag) => self.start(tag),
            Event::End(end) => self.end(end),
            Event::Text(t) => self.text(&t),
            Event::Code(t) => self.inline_code(&t),
            Event::SoftBreak => self.text(" "),
            Event::HardBreak => self.text("\n"),
            Event::Rule => {
                self.split_container();
                self.blocks.push(MdBlock::Rule);
            }
            // HTML, math, footnotes, task markers: ignored in v1.
            _ => {}
        }
    }

    fn start(&mut self, tag: Tag) {
        match tag {
            Tag::Paragraph => self.in_paragraph = true,
            Tag::Heading { level, .. } => {
                self.heading_level = Some(heading_num(level));
                self.runs.clear();
            }
            Tag::BlockQuote(_) => {
                self.in_quote = true;
                self.runs.clear();
            }
            Tag::CodeBlock(kind) => {
                self.split_container();
                self.in_code = true;
                self.code_text.clear();
                let lang = match kind {
                    CodeBlockKind::Fenced(info) => info.split_whitespace().next().map(str::to_string),
                    CodeBlockKind::Indented => None,
                };
                self.code_langs.push(lang);
            }
            Tag::List(first) => {
                let ordered = first.is_some();
                let depth = self.lists.len() as u8;
                if self.lists.is_empty() {
                    self.list_items.clear();
                    self.list_ordered_root = ordered;
                } else if self.item_open {
                    // Nested list inside an open item: emit the parent's
                    // line now, then descend. The parent's `End(Item)`
                    // (which fires after this child list closes) won't
                    // re-push it.
                    self.flush_item();
                }
                self.item_resume = false;
                self.lists.push(ListFrame {
                    ordered,
                    next_no: first.unwrap_or(1),
                    depth,
                });
            }
            Tag::Item => {
                self.item_open = true;
                self.item_resume = false;
                self.item_runs.clear();
                let frame = self.lists.last_mut();
                if let Some(f) = frame {
                    self.item_depth = f.depth;
                    self.item_marker = if f.ordered {
                        let m = format!("{}.", f.next_no);
                        f.next_no += 1;
                        m
                    } else {
                        "•".to_string()
                    };
                }
            }
            Tag::Emphasis => self.italic += 1,
            Tag::Strong => self.bold += 1,
            Tag::Strikethrough => self.strike += 1,
            Tag::Link { dest_url, .. } => self.link = Some(self.restore(&dest_url)),
            Tag::Table(aligns) => {
                // Anything still in the run buffer belongs to the text
                // before the table, never to its first cell.
                self.split_container();
                self.flush_paragraph();
                self.table = Some(TableState {
                    align: aligns.iter().map(md_align).collect(),
                    head: Vec::new(),
                    rows: Vec::new(),
                    row: Vec::new(),
                });
            }
            Tag::TableCell => self.runs.clear(),
            // Image / others: no inline contribution in v1.
            _ => {}
        }
    }

    fn end(&mut self, end: TagEnd) {
        match end {
            TagEnd::Paragraph => {
                self.in_paragraph = false;
                if self.item_open || self.in_quote {
                    // Inside a list item / quote: keep accumulating; a
                    // following paragraph is separated by a newline.
                    self.push_run(MdRun::plain("\n"));
                } else {
                    self.flush_paragraph();
                }
            }
            TagEnd::Heading(_) => {
                if let Some(level) = self.heading_level.take() {
                    let runs = std::mem::take(&mut self.runs);
                    self.blocks.push(MdBlock::Heading {
                        level,
                        runs: trim_runs(runs),
                    });
                }
            }
            TagEnd::BlockQuote(_) => {
                self.in_quote = false;
                let runs = trim_runs(std::mem::take(&mut self.runs));
                // Empty when a nested block split the quote at its end.
                if !runs.is_empty() {
                    self.blocks.push(MdBlock::Quote { runs });
                }
            }
            TagEnd::CodeBlock => {
                self.in_code = false;
                let text = std::mem::take(&mut self.code_text);
                let text = text.strip_suffix('\n').map(str::to_string).unwrap_or(text);
                self.blocks.push(MdBlock::CodeBlock { text });
            }
            TagEnd::Item => {
                self.item_resume = false;
                // Only push if this item wasn't already flushed by a
                // nested list starting inside it.
                if self.item_open {
                    self.flush_item();
                }
            }
            TagEnd::List(_) => {
                self.lists.pop();
                if self.lists.is_empty() {
                    self.flush_list();
                }
            }
            TagEnd::Emphasis => self.italic = self.italic.saturating_sub(1),
            TagEnd::Strong => self.bold = self.bold.saturating_sub(1),
            TagEnd::Strikethrough => self.strike = self.strike.saturating_sub(1),
            TagEnd::Link => self.link = None,
            TagEnd::TableCell => {
                let runs = trim_runs(std::mem::take(&mut self.runs));
                if let Some(t) = self.table.as_mut() {
                    t.row.push(runs);
                }
            }
            TagEnd::TableHead => {
                if let Some(t) = self.table.as_mut() {
                    t.head = std::mem::take(&mut t.row);
                }
            }
            TagEnd::TableRow => {
                if let Some(t) = self.table.as_mut() {
                    let row = std::mem::take(&mut t.row);
                    t.rows.push(row);
                }
            }
            TagEnd::Table => {
                if let Some(t) = self.table.take() {
                    let cols = t.align.len();
                    let fit = |mut row: Vec<Vec<MdRun>>| {
                        row.resize_with(cols, Vec::new);
                        row
                    };
                    self.blocks.push(MdBlock::Table {
                        align: t.align,
                        head: fit(t.head),
                        rows: t.rows.into_iter().map(fit).collect(),
                    });
                }
            }
            _ => {}
        }
    }

    fn text(&mut self, t: &str) {
        if self.in_code {
            self.code_text.push_str(&self.restore(t));
            return;
        }
        // Each placeholder becomes its address as a link run of its own.
        let mut plain = 0;
        for (at, c) in t.char_indices() {
            let Some(link) = autolink::placeholder(c, &self.autolinks) else { continue };
            let mut run = self.styled(link.text.clone(), false);
            // Inside a `[link](url)`, the address is just its words.
            run.link.get_or_insert_with(|| link.href.clone());
            if at > plain {
                self.push_run(self.styled(t[plain..at].to_string(), false));
            }
            self.push_run(run);
            plain = at + c.len_utf8();
        }
        if plain == 0 || plain < t.len() {
            self.push_run(self.styled(t[plain..].to_string(), false));
        }
    }

    /// `t` with each placeholder written back out as its address, for text
    /// that can't hold a link. Holding an address as one character can
    /// change how what follows pairs up (a backtick inside one), so a
    /// placeholder can turn up in code.
    fn restore(&self, t: &str) -> String {
        let mut out = String::with_capacity(t.len());
        for c in t.chars() {
            match autolink::placeholder(c, &self.autolinks) {
                Some(link) => out.push_str(&link.text),
                None => out.push(c),
            }
        }
        out
    }

    fn inline_code(&mut self, t: &str) {
        self.push_run(self.styled(self.restore(t), true));
    }

    /// Build a run carrying the current ambient inline styles.
    fn styled(&self, text: String, code: bool) -> MdRun {
        MdRun {
            text,
            bold: self.bold > 0,
            italic: self.italic > 0,
            code,
            strike: self.strike > 0,
            link: self.link.clone(),
        }
    }

    /// Route a run to whichever block is currently open.
    fn push_run(&mut self, run: MdRun) {
        if self.item_resume && self.table.is_none() {
            self.item_resume = false;
            self.item_open = true;
            self.item_runs.clear();
            self.item_marker.clear();
        }
        if self.item_open && self.table.is_none() {
            self.item_runs.push(run);
        } else {
            self.runs.push(run);
        }
    }

    /// Before a block that can't live inside a list item or a quote is
    /// pushed, emit what the open list or quote holds so far, so the block
    /// lands after it rather than ahead of it. The list frames stay open:
    /// items after the block start a new `List` with the numbering and
    /// depth carried on (the split item's own text after the block is a
    /// row with an empty marker), and quote text after it a new `Quote`.
    fn split_container(&mut self) {
        if !self.lists.is_empty() {
            if self.item_open {
                self.flush_item();
                self.item_resume = true;
            }
            self.flush_list();
        } else if self.in_quote {
            let runs = trim_runs(std::mem::take(&mut self.runs));
            if !runs.is_empty() {
                self.blocks.push(MdBlock::Quote { runs });
            }
        }
    }

    /// Emit the items gathered so far as one `List` block, if any.
    fn flush_list(&mut self) {
        let items = std::mem::take(&mut self.list_items);
        if !items.is_empty() {
            self.blocks.push(MdBlock::List {
                ordered: self.list_ordered_root,
                items,
            });
        }
    }

    /// Emit the in-progress list item and mark it closed.
    fn flush_item(&mut self) {
        self.item_open = false;
        let runs = std::mem::take(&mut self.item_runs);
        self.list_items.push(MdListItem {
            runs: trim_runs(runs),
            depth: self.item_depth,
            marker: std::mem::take(&mut self.item_marker),
        });
    }

    fn flush_paragraph(&mut self) {
        if self.heading_level.is_some() || self.in_quote {
            return;
        }
        let runs = std::mem::take(&mut self.runs);
        let runs = trim_runs(runs);
        if !runs.is_empty() {
            self.blocks.push(MdBlock::Paragraph { runs });
        }
    }

    fn finish(&mut self) {
        // Flush any dangling paragraph (a trailing line with no closing
        // event in malformed input).
        if !self.runs.is_empty() && self.heading_level.is_none() && !self.in_quote {
            let runs = std::mem::take(&mut self.runs);
            let runs = trim_runs(runs);
            if !runs.is_empty() {
                self.blocks.push(MdBlock::Paragraph { runs });
            }
        }
    }
}

fn md_align(a: &Alignment) -> MdAlign {
    match a {
        Alignment::None => MdAlign::None,
        Alignment::Left => MdAlign::Left,
        Alignment::Center => MdAlign::Center,
        Alignment::Right => MdAlign::Right,
    }
}

fn heading_num(level: HeadingLevel) -> u8 {
    match level {
        HeadingLevel::H1 => 1,
        HeadingLevel::H2 => 2,
        HeadingLevel::H3 => 3,
        HeadingLevel::H4 => 4,
        HeadingLevel::H5 => 5,
        HeadingLevel::H6 => 6,
    }
}

/// Drop leading/trailing whitespace-only runs and trim the outer edges so
/// a block doesn't render with stray newlines from paragraph-join logic.
fn trim_runs(mut runs: Vec<MdRun>) -> Vec<MdRun> {
    while runs.first().map(|r| r.text.trim().is_empty()).unwrap_or(false) {
        runs.remove(0);
    }
    while runs.last().map(|r| r.text.trim().is_empty()).unwrap_or(false) {
        runs.pop();
    }
    if let Some(first) = runs.first_mut() {
        first.text = first.text.trim_start().to_string();
    }
    if let Some(last) = runs.last_mut() {
        last.text = last.text.trim_end().to_string();
    }
    runs
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(src: &str) -> Vec<MdBlock> {
        parse_with_langs(src, true).0.blocks
    }

    #[test]
    fn heading_and_paragraph() {
        let b = doc("# Title\n\nHello world");
        assert_eq!(b.len(), 2);
        assert!(matches!(b[0], MdBlock::Heading { level: 1, .. }));
        assert!(matches!(b[1], MdBlock::Paragraph { .. }));
    }

    #[test]
    fn inline_styles() {
        let b = doc("a **bold** *it* `code` ~~no~~");
        let MdBlock::Paragraph { runs } = &b[0] else { panic!("not paragraph") };
        assert!(runs.iter().any(|r| r.bold && r.text == "bold"));
        assert!(runs.iter().any(|r| r.italic && r.text == "it"));
        assert!(runs.iter().any(|r| r.code && r.text == "code"));
        assert!(runs.iter().any(|r| r.strike && r.text == "no"));
    }

    #[test]
    fn link_carries_dest() {
        let b = doc("see [docs](https://x.dev)");
        let MdBlock::Paragraph { runs } = &b[0] else { panic!() };
        let link = runs.iter().find(|r| r.text == "docs").unwrap();
        assert_eq!(link.link.as_deref(), Some("https://x.dev"));
    }

    #[test]
    fn unordered_list_items() {
        let b = doc("- one\n- two\n- three");
        let MdBlock::List { ordered, items } = &b[0] else { panic!("not list") };
        assert!(!ordered);
        assert_eq!(items.len(), 3);
        assert_eq!(items[0].marker, "•");
        assert_eq!(items[1].runs[0].text, "two");
    }

    #[test]
    fn ordered_list_numbers() {
        let b = doc("1. a\n2. b");
        let MdBlock::List { ordered, items } = &b[0] else { panic!() };
        assert!(ordered);
        assert_eq!(items[0].marker, "1.");
        assert_eq!(items[1].marker, "2.");
    }

    #[test]
    fn nested_list_depth() {
        let b = doc("- top\n  - child");
        let MdBlock::List { items, .. } = &b[0] else { panic!() };
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].depth, 0);
        assert_eq!(items[1].depth, 1);
    }

    #[test]
    fn code_block_text() {
        let b = doc("```\nfn main() {}\n```");
        let MdBlock::CodeBlock { text } = &b[0] else { panic!("not code") };
        assert_eq!(text, "fn main() {}");
    }

    #[test]
    fn code_block_languages_follow_the_code_blocks() {
        let (doc, langs) = super::parse_with_langs(
            "```rust title=x\nfn main() {}\n```\n\ntext\n\n    indented\n\n```\nbare\n```",
            true,
        );
        let code = doc.blocks.iter().filter(|b| matches!(b, MdBlock::CodeBlock { .. })).count();
        assert_eq!(code, 3);
        assert_eq!(langs, [Some("rust".to_string()), None, None]);
    }

    #[test]
    fn blockquote_flattens() {
        let b = doc("> quoted line");
        assert!(matches!(b[0], MdBlock::Quote { .. }));
    }

    #[test]
    fn thematic_break() {
        let b = doc("a\n\n---\n\nb");
        assert!(b.iter().any(|x| matches!(x, MdBlock::Rule)));
    }

    /// The table from ade's chat (#2905), straight after a heading, with
    /// inline code, bold and quotes in its cells.
    pub(crate) const ADE_TABLE: &str = "### 1. Where a question comes from (five kinds)\n\
\n\
| Kind | Opened by | Example |\n\
|---|---|---|\n\
| `ask` | The agent calls ade's `ask` tool, with optional preset answers | \"Restart now?\" with **Yes** / **Not yet** |\n\
| `said` | ade reads it itself when a turn ends | \"Shall I commit?\" |\n\
\n\
After the table.";

    fn cell_text(runs: &[MdRun]) -> String {
        runs.iter().map(|r| r.text.as_str()).collect()
    }

    /// REGRESSION (#2905): the parser ignored GFM table events, so every
    /// cell's text landed in one run buffer with no separator and came
    /// out as one paragraph: "KindOpened byExampleaskThe agent calls…",
    /// joined to the paragraph after the table.
    #[test]
    fn regression_table_cells_and_rows_stay_separate() {
        let b = doc(ADE_TABLE);
        assert_eq!(b.len(), 3, "heading, table, paragraph: {b:#?}");
        assert!(matches!(b[0], MdBlock::Heading { level: 3, .. }));
        let MdBlock::Table { align, head, rows } = &b[1] else { panic!("not a table: {:#?}", b[1]) };
        assert_eq!(align, &[MdAlign::None; 3]);
        let head: Vec<String> = head.iter().map(|c| cell_text(c)).collect();
        assert_eq!(head, ["Kind", "Opened by", "Example"]);
        assert_eq!(rows.len(), 2);
        let row0: Vec<String> = rows[0].iter().map(|c| cell_text(c)).collect();
        assert_eq!(
            row0,
            [
                "ask",
                "The agent calls ade's ask tool, with optional preset answers",
                "\"Restart now?\" with Yes / Not yet",
            ]
        );
        // Inline styling survives inside a cell.
        assert!(rows[0][0][0].code);
        assert!(rows[0][1].iter().any(|r| r.code && r.text == "ask"));
        assert!(rows[0][2].iter().any(|r| r.bold && r.text == "Yes"));
        let MdBlock::Paragraph { runs } = &b[2] else { panic!("not a paragraph") };
        assert_eq!(cell_text(runs), "After the table.", "the text after the table is its own paragraph");
    }

    /// A message still arriving: a table cut mid-row keeps its finished
    /// rows, pads the cut row, and never leaks into a paragraph.
    #[test]
    fn half_streamed_table_keeps_its_shape() {
        let b = doc("| a | b | c |\n|:--|:-:|--:|\n| 1 | 2 | 3 |\n| 4 | 5");
        assert_eq!(b.len(), 1, "{b:#?}");
        let MdBlock::Table { align, head, rows } = &b[0] else { panic!("not a table") };
        assert_eq!(align, &[MdAlign::Left, MdAlign::Center, MdAlign::Right]);
        assert_eq!(head.len(), 3);
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().all(|r| r.len() == 3), "every row has every column: {rows:#?}");
        assert_eq!(cell_text(&rows[1][1]), "5");
        assert!(rows[1][2].is_empty());
    }

    /// A long row's extra cells are dropped, so it can't shift the grid.
    #[test]
    fn long_table_row_is_cut_to_the_columns() {
        let b = doc("| a | b |\n|---|---|\n| 1 | 2 | 3 |");
        let MdBlock::Table { rows, .. } = &b[0] else { panic!("not a table") };
        assert_eq!(rows[0].len(), 2);
    }

    /// A table inside a list item keeps its cells out of the item's text.
    #[test]
    fn table_in_a_list_item_keeps_cells_out_of_the_item() {
        let b = doc("- item\n\n  | a | b |\n  |---|---|\n  | 1 | 2 |\n");
        let table = b.iter().find(|x| matches!(x, MdBlock::Table { .. })).expect("a table");
        let MdBlock::Table { rows, .. } = table else { unreachable!() };
        assert_eq!(cell_text(&rows[0][1]), "2");
        let MdBlock::List { items, .. } = b.iter().find(|x| matches!(x, MdBlock::List { .. })).unwrap() else {
            unreachable!()
        };
        assert_eq!(cell_text(&items[0].runs), "item");
        let list = b.iter().position(|x| matches!(x, MdBlock::List { .. })).unwrap();
        let table = b.iter().position(|x| matches!(x, MdBlock::Table { .. })).unwrap();
        assert!(list < table, "the item comes before its table: {b:#?}");
    }

    /// REGRESSION (#3263): a code block nested in a list item was pushed
    /// at its own end, while the list was pushed only when the whole list
    /// closed, so the block was drawn above the item that holds it.
    #[test]
    fn regression_code_block_in_a_list_item_follows_the_item() {
        let b = doc("- step one\n\n  ```\n  nested\n  ```\n");
        assert_eq!(b.len(), 2, "{b:#?}");
        let MdBlock::List { items, .. } = &b[0] else { panic!("list first: {b:#?}") };
        assert_eq!(items.len(), 1);
        assert_eq!(cell_text(&items[0].runs), "step one");
        let MdBlock::CodeBlock { text } = &b[1] else { panic!("code second: {b:#?}") };
        assert_eq!(text, "nested");
    }

    /// The list split around a nested block keeps its numbering, depth and
    /// the item's own text after the block.
    #[test]
    fn list_split_by_a_code_block_carries_on() {
        let b = doc("1. one\n\n   ```\n   x\n   ```\n\n   still one\n2. two\n   - child\n");
        assert_eq!(b.len(), 3, "{b:#?}");
        let MdBlock::List { ordered: true, items } = &b[0] else { panic!("{b:#?}") };
        assert_eq!(items.len(), 1);
        assert_eq!((items[0].marker.as_str(), cell_text(&items[0].runs).as_str()), ("1.", "one"));
        assert!(matches!(&b[1], MdBlock::CodeBlock { text } if text == "x"));
        let MdBlock::List { ordered: true, items } = &b[2] else { panic!("{b:#?}") };
        let rows: Vec<(&str, String, u8)> =
            items.iter().map(|i| (i.marker.as_str(), cell_text(&i.runs), i.depth)).collect();
        assert_eq!(
            rows,
            [("", "still one".to_string(), 0), ("2.", "two".to_string(), 0), ("•", "child".to_string(), 1)]
        );
    }

    /// A code block as an item's first content still draws the item's
    /// marker first, and leaves no empty list behind it.
    #[test]
    fn code_block_opening_a_list_item() {
        let b = doc("- ```\n  x\n  ```\n");
        assert_eq!(b.len(), 2, "{b:#?}");
        let MdBlock::List { items, .. } = &b[0] else { panic!("{b:#?}") };
        assert_eq!(items[0].marker, "•");
        assert!(matches!(&b[1], MdBlock::CodeBlock { .. }));
    }

    /// The quote form of #3263: a quote holding a code block drew the block
    /// above the quote's text.
    #[test]
    fn regression_code_block_in_a_quote_stays_in_order() {
        let b = doc("> before\n>\n> ```\n> x\n> ```\n>\n> after\n");
        assert_eq!(b.len(), 3, "{b:#?}");
        let MdBlock::Quote { runs } = &b[0] else { panic!("{b:#?}") };
        assert_eq!(cell_text(runs), "before");
        assert!(matches!(&b[1], MdBlock::CodeBlock { text } if text == "x"));
        let MdBlock::Quote { runs } = &b[2] else { panic!("{b:#?}") };
        assert_eq!(cell_text(runs), "after");
    }
}

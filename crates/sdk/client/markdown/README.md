# `markdown`

Render a CommonMark/GFM document from a **parsed document payload** —
parsed author-side, then mounted by ONE scene handler and styled from
theme-token slots. Same third-party-primitive mechanism as
[`codeblock`](../codeblock), and for the same reason: performance.

```rust
use markdown::{Markdown, MarkdownSlotStyles};

// At app bootstrap — the boot entry's `register` argument IS the
// registration seam:
backend_web::newcore::start_in("#app", markdown::register, app);

// In a component tree:
ui! { Markdown(source = "# Hello\n\nWorld **bold**".to_string(), line_height = Some(1.5)) }

// Or the low-level builder:
markdown::markdown("# Hi").styles(MarkdownSlotStyles::default().root(my_root_rules()))
```

An UNREGISTERED payload panics at realize (the scene contract), so a
missed `register` fails loud rather than rendering a silent placeholder.

## One handler, every host

`markdown::register` is **caps-generic** (`StyleServices + TextOps +
ScrollOps + IntrospectionOps`):
one registration covers every caps-complete host, and web, SSR and
native all mount the identical semantic element tree. The IR (`ir.rs`)
and parser (`parse.rs`) are pure data — no core types.

There is **no dedicated native single-node renderer**. An iOS `UILabel`
+ `NSAttributedString` / Android `TextView` + `SpannableStringBuilder`
handler would be a separate `Registry<IosBackend>` /
`Registry<AndroidBackend>` registration that lowers the same
`MarkdownDoc` into attribute spans; it is not implemented. Native hosts
realize the semantic element tree through their own caps impls instead.

## Why a resolved document — the performance contract

A markdown document is a deep tree: blocks (headings, paragraphs, lists,
quotes, code) containing inline runs (bold, italic, code, links). The
naive lowering emits **one framework `Element` per inline run** — the
exact per-token explosion `codeblock` was carved out to avoid (a
measured 100–300× more backend ops per render). A paragraph with twenty
emphasis spans would be twenty-plus framework nodes, each with its own
reactive scope and layout entry.

Instead the whole document is parsed to a serializable `MarkdownDoc`
author-side and handed to the registry as ONE payload. The handler
builds raw host nodes directly — real elements, but **not** framework
reactive `Element`s, so there is no per-node reactive overhead.

| Element | Host node |
| --- | --- |
| Heading | `<h1>`…`<h6>`, UA margins zeroed (the column `gap` owns spacing; the `heading` slot's margins add to it) |
| Paragraph | `<p>` |
| Code block | a horizontal `scroll_view` (the `code_block` slot's panel: background, radius) holding a `<pre>` (its padding and text). A long line scrolls sideways inside the block instead of widening it past its parent |
| Quote | `<blockquote>` (the `quote` slot: a left rule, muted italic) |
| List | a column `<div>` of row `<div>`s: marker text + content, indented per nesting depth |
| Table | one grid `<div>`, a `<div>` per cell |
| Rule | `<hr>` with the `rule` slot's top border |
| Inline runs | ONE styled text node per block, its runs carrying the inline slots (strong, emphasis, strikethrough, link, code), so a paragraph wraps as one unit on every host |

A code block keeps to its parent's width when that parent has one: a
fixed or stretched width, or a `max_width`. It is a scroller, so a
parent that shrinks to fit its content with no cap grows to the longest
line, as any scrolling box does; give such a parent (a chat bubble, say)
a `max_width`.

## Styling + theming

Markdown is styled like any idealyst component. Each element is a slot
of `MarkdownStyles`, declared with `component_styles!` in the idea
theme's tokens (`t.color.text()`, `t.typography.h1_size()`,
`t.spacing.md()` …). With no styling given it follows the app's idea
theme, and a theme switch (light/dark included) re-tints it in place: no
prop, no rebuild.

| Slot | Styles |
| --- | --- |
| `root` | the document: `gap` between blocks, and the text look every text starts from |
| `paragraph` | a paragraph |
| `heading` | a heading; its `level` axis is `h1` … `h6` (`MarkdownLevel`) |
| `list` | a list: `gap` between items |
| `list_item` | a row: `gap` between marker and text, `margin_left` the indent per nesting level |
| `list_marker` | a bullet or number |
| `code_block` | the panel (background, border, radius) and, inside the scroller, its padding and code text |
| `quote` | a block quote |
| `table`, `table_header_cell`, `table_cell` | a table's grid and cells |
| `rule` | a thematic break |
| `strong`, `emphasis`, `strikethrough`, `code_inline`, `link` | inline runs: their text fields and `background` |

Restyle for the whole app once at boot:

```rust
MarkdownStyles::restyle(|s| {
    s.heading().base(|_| StyleRules {
        margin_top: Some(Tokenized::Literal(Length::Px(14.0))),
        margin_bottom: Some(Tokenized::Literal(Length::Px(4.0))),
        font_weight: Some(FontWeight::SemiBold),
        ..Default::default()
    });
    s.list().base(|_| StyleRules { gap: Some(Tokenized::Literal(Length::Px(4.0))), ..Default::default() });
});
```

or for one instance, layered last:

```rust
ui! {
    Markdown(
        source = text,
        styles = MarkdownSlotStyles::default().root(StyleRules { gap: Some(Tokenized::Literal(Length::Px(10.0))), ..Default::default() }),
        line_height = Some(1.55),
    )
}
```

**Spacing.** Blocks sit in a flex column, so the root's `gap` is the space
between blocks and a list's `gap` the space between its items. A block's
own `margin_top` / `margin_bottom` adds to the gap around it: more room
above a heading than below, or a list that hugs the paragraph before it.

**Line height.** `line_height` on `Markdown` is a multiple of each
element's own font size (`StyleRules::line_height` is absolute px), so a
heading and a paragraph each get theirs. A slot that sets its own px
`line_height` keeps it.

**How a slot reaches the nodes.** A block node takes its slot whole. The
text node inside it takes the text fields of `root` and then of its own
slot, because only CSS cascades text style: a native text node takes none
from its parent. Inline slots become the runs' styles. Token values stay
tokens down to the backend, and ONE effect per document applies every
node's style and reads its tokens, so a theme switch re-runs it and
every host resolves the new values.

## Supported syntax (v1)

**Blocks:** headings (h1–h6), paragraphs, unordered + ordered lists
(including nesting via indentation), block quotes, fenced/indented code
blocks, thematic breaks.

A code block, table or rule inside a list item or a block quote is drawn
where it sits in the source: the list (or quote) is split around it, and
the item's text after the block continues as an unmarked row at the
item's depth. Numbering carries on across the split.

**Inline:** bold, italic, bold+italic, inline code, links (link color +
underline, and openable — see below), bare web addresses as links (see
below), strikethrough (GFM), soft/hard breaks.

## Links

A link is a real link on every host: an `<a href target=_blank
rel=noopener>` on web (middle-click and "copy link address" work), a
pressable range with a pointer cursor and the accessibility link role on
native and GPU hosts. Activating one opens it with the platform default
(`open_url`: a new tab on web, the system's URL handler elsewhere), unless
the app handles it:

```rust
use markdown::{LinkAction, Markdown};

ui! {
    Markdown(
        source = text,
        on_link = Some(handle(move |url: String| {
            if url.starts_with("session:") {
                open_session(&url);
                LinkAction::Handled
            } else {
                LinkAction::Open
            }
        })),
    )
}
```

The low-level builder takes it too: `markdown(src).on_link(handler)`.

### Bare web addresses

`https://…`, `http://…` and `www.…` written as plain text are links too, by
GFM's [autolink literal](https://github.github.com/gfm/#autolinks-extension-)
rules. A `www.` link goes to `http://www.…`, and that is what `on_link`
gets.

- An address starts a line or follows whitespace, `*`, `_`, `~` or `(`.
- A `www.` address needs a name after it. After `http(s)://` any host does,
  `http://localhost:3000` included. Neither may have `_` in the last two
  segments of its domain.
- It runs to whitespace or `<`. Then trailing `?` `!` `.` `,` `:` `*` `_`
  `~` `'` `"` `;`, a `)` with no `(` of its own and a trailing `&name;` are
  left out.
- Where the GFM spec's text and GitHub differ (`localhost`, the quotes, the
  lone `;`), markdown does what GitHub does.
- Text in code spans, code blocks, written links and images is left as it is.
- The email and `ftp://` forms in the same GFM section are not recognised.

Turn it off with `Markdown(source = text, autolinks = false)` or
`markdown(src).autolinks(false)`. `[x](url)` and `<url>` links are
unaffected.

The parser does this (`autolink.rs`): each address is held as one private-use
character while `pulldown-cmark` reads the source, so `…/__init__.py` is not
split into bold text.

## Code block actions

`code_block` renders each code block yourself: it gets the block's code
and language (`CodeBlockInfo`) and the block markdown draws, and returns
what goes in the block's place. A copy button on hover, shown always on a
touch screen:

```rust
use markdown::{CodeBlockInfo, Markdown};

ui! {
    Markdown(
        source = text,
        code_block = Some(Rc::new(|info: CodeBlockInfo, block: Element| ui! {
            CodeWithCopy(code = info.code, block = block)
        })),
    )
}

#[component]
fn CodeWithCopy(code: String, #[prop(required)] block: Element) -> Element {
    let hovered = signal(false);
    let pointer = primary_pointer();
    ui! {
        // `corner_host` is `position: relative`; `corner` places the
        // button over the block's top-right corner, absolutely.
        view(style = corner_host(), on_hover = move |h| hovered.set(h)) {
            block
            if pointer.get() == PointerKind::Coarse || hovered.get() {
                view(style = corner()) {
                    IconButton(icon = copy_icon(), label = copy_label(), on_click = {
                        let code = code.clone();
                        handle(move || {
                            let code = code.clone();
                            spawn_detached(async move {
                                let _ = clipboard::set_text(&code).await;
                            });
                        })
                    })
                }
            }
        }
    }
}
```

The override runs while the document builds, in the component's scope
like any child, so the element it returns keeps its own state. Every
code block gets it, a block inside a list or quote too, and the document
stays one: reference links resolve across it and a selection runs across
the blocks. `info.lang` is the fence's language (` ```rust ` is `rust`),
`None` for an indented block. Markdown draws no button and no words of
its own here.

## The Robot sees the document

The handler registers what it builds with the Robot
(`robot_ext::ExtensionElement`), the same on every host, so an E2E test
finds markdown's words and presses its links:

- each block by its role: `Header` (h1–h6), `Text` (a paragraph),
  `List` with a `ListItem` per row, `Table` with `ColumnHeader` and `Cell`
  per cell, `Separator` (a rule), `Group` (a quote, a code block);
- each block's text node as a `Text` element labelled with its words;
- each link as a `Link` element inside its text node, labelled with the
  link's words. `click` on it activates the link through `on_link` (or
  opens it), as a reader's press does. A link is a run, not a node, so its
  frame is its text node's.

`find_element({ "label": "the docs" })` is the link; `{ "label": "Title",
"within": { "role": "Header" } }` the heading's words.

## Non-trivial decisions & limitations (v1)

These were the judgment calls; they're logged here so the next person hits
the constraint, not the workaround.

- **One payload, raw host nodes.** The alternative — lowering blocks and
  runs to framework `Element`s — reintroduces the per-token explosion
  this SDK exists to avoid.
- **Links ride the styled-text run, not a `link` element.** A link inside a
  paragraph has to wrap with the words around it, so it is a run of the
  block's one styled-text node (`TextRun::link`), which each host renders
  and hit-tests itself. On a host without styled text (Windows) a link
  renders as its plain words and can't be opened.
- **No syntax highlighting** of code-block bodies — they render monospace in
  one color. Compose with the `codeblock` SDK if you need highlighting.
- **Tables are one grid.** A GFM table becomes `MdBlock::Table` and mounts
  as one `display: Grid` node with an `Auto` track per column and one
  styled-text node per cell (header bold, `:-:` / `--:` aligning the
  column's text). The grid gives every row the same column widths on every
  host, and a long cell wraps once the table meets its parent's width. A
  short row is padded with empty cells and a long one cut to the columns,
  so a half-streamed table keeps its shape.
- **Not yet supported:** images, task-list checkboxes, footnotes. These
  parse to nothing rather than panicking.
- **`line_height` is absolute px** in this framework's `StyleRules`, not a
  unitless multiplier, so `Markdown`'s `line_height` multiplies each
  element's resolved font size itself. Unset, every element keeps the
  host's proportional `normal` line height.
- **No hover on a link.** Styled-text runs have no hover state on any host.

## Testing checklist

**Automated**
- [ ] `cargo test -p markdown` — parser unit tests (`src/parse.rs`) plus
  the `tests/markdown.rs` op-log fence over the mounted DOM shape,
  `tests/styles.rs` (slot overrides, restyles, line height, list indent,
  theme switch) and `tests/robot.rs` (Robot finds blocks by role and
  clicks a link)
- [ ] `cargo check -p markdown --target wasm32-unknown-unknown` — web target

**Rendering / behavior**

Use the `markdown-demo` example. A CommonMark/GFM doc should render headings
(h1–h6), paragraphs, ordered/unordered/nested lists, block quotes, code blocks,
thematic rules, and every inline style (bold/italic/both/code/strikethrough/link),
plus a live light↔dark theme toggle re-painting text + background.

- [ ] **Web** — semantic DOM (`<h1>`/`<p>`/`<pre>`/`<blockquote>`/`<hr>`/list rows);
  inspect the DOM to confirm real elements with per-run inline styling; theme toggle
  re-paints.
- [ ] **SSR** — the same semantic DOM in the rendered HTML.
- [ ] **iOS / Android / macOS / gpu** — the same element tree realized through
  each host's caps impls; confirm block spacing, list indents and inline
  styling read correctly and the theme toggle re-paints.

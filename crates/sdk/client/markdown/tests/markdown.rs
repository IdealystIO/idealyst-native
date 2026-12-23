//! `Markdown(source = …)` (struct-literal `BuildElement` dispatch) and
//! `markdown(src).styles(…).bind(r)` mounted through the scene registry
//! on the shared `host-mock` recording substrate.
//!
//! The op-log assertion pins the semantic-DOM shape: outer `<div>`, per
//! block a semantic element filled with ONE styled-text node holding its
//! runs, block inserted into the root AFTER its text, then every node
//! styled from its `MarkdownStyles` slot. This is the regression fence —
//! if the handler's emission order or per-node styling drifts, this fails
//! before any live parity diff does.

use host_mock::Harness;
use markdown::{markdown, Markdown, MarkdownHandle, MarkdownSlotStyles};
use runtime_shared::{Color, FontStyle, FontWeight, Length, Ref, StyleRules, Tokenized};
use runtime_scene::Realized;
use runtime_vocabulary::glue::{self, BuildElement, IntoElement, Reactive};

fn harness() -> Harness {
    // The SDK's boot registration seam — the same fn an app passes to
    // `backend_web::newcore::start_in` / `backend_ssr::newcore::
    // render_path_with`.
    let h = Harness::with_registry(|r| markdown::register(r));
    // Mirror the historical Mini's recorded op set (codeblock idiom):
    // update_text / on_node_unstyled / mark_container were no-ops
    // there, so exact-log expectations predate those families.
    h.mute(&["update_text", "on_node_unstyled", "mark_container"]);
    // Digest the style facets the markdown handler actually drives
    // (color / font-size / weight / style; a token as `@name`) so the log
    // stays byte-stable while still pinning the per-node styling.
    h.set_style_line(|n, s| {
        let mut line = format!("style n{n}");
        if let Some(c) = &s.color {
            line.push_str(&format!(" color={}", color(c)));
        }
        if let Some(size) = &s.font_size {
            line.push_str(&format!(" size={}", length(size)));
        }
        if matches!(s.font_weight, Some(FontWeight::Bold)) {
            line.push_str(" bold");
        }
        if matches!(s.font_style, Some(FontStyle::Italic)) {
            line.push_str(" italic");
        }
        line
    });
    h
}

/// A color as the digest prints it: a literal's value, a token's `@name`.
fn color(c: &Tokenized<Color>) -> String {
    match c {
        Tokenized::Literal(c) => c.0.clone(),
        Tokenized::Token { name, .. } => format!("@{name}"),
    }
}

/// A length as the digest prints it.
fn length(l: &Tokenized<Length>) -> String {
    match l {
        Tokenized::Literal(Length::Px(px)) => format!("{px}"),
        Tokenized::Literal(other) => format!("{other:?}"),
        Tokenized::Token { name, .. } => format!("@{name}"),
    }
}

/// The op-log fence: exact op-log for a small doc, in the handler's call
/// sequence (create root div → per block: create element, create one
/// styled text holding the block's runs + insert, then insert the block
/// into the root → the style effect styles every node in creation order).
/// The default slots are theme tokens: the root's text color and body
/// size, the heading's h1 size and bold. Each text node carries its
/// block's whole text look, not only its block element: native nodes
/// don't inherit text style.
#[test]
fn mounts_the_old_web_handler_dom_shape() {
    let h = harness();
    let element = markdown("# Hello\n\nWorld **bold**").into_element();
    let _realized: Realized<u32> = h.mount(element);

    let log = h.ops().join("\n");
    assert_eq!(
        log,
        "create n0 element \"div\"\n\
         create n1 element \"h1\"\n\
         create n2 styled_text [\"Hello\"]\n\
         insert n1 <- n2\n\
         insert n0 <- n1\n\
         create n3 element \"p\"\n\
         create n4 styled_text [\"World \", \"bold\"]\n\
         insert n3 <- n4\n\
         insert n0 <- n3\n\
         style n0 color=@color-text size=@typography-body-size\n\
         style n1 color=@color-text size=@typography-h1-size bold\n\
         style n2 color=@color-text size=@typography-h1-size bold\n\
         style n3\n\
         style n4 color=@color-text size=@typography-body-size",
        "markdown semantic-DOM shape drifted"
    );
}

/// An instance's `styles.root` override lands on the OUTER node over the
/// root slot, and its text fields reach the text inside (native text
/// inherits nothing).
#[test]
fn instance_root_override_styles_the_outer_div_and_its_text() {
    let h = harness();
    let root = StyleRules { color: Some(Tokenized::Literal(Color("#123456".into()))), ..StyleRules::default() };
    let element = markdown("Hi").styles(MarkdownSlotStyles::default().root(root)).into_element();
    let _realized: Realized<u32> = h.mount(element);

    let log = h.ops();
    assert!(log.contains(&"style n0 color=#123456 size=@typography-body-size".to_string()), "{log:?}");
    assert!(log.contains(&"style n2 color=#123456 size=@typography-body-size".to_string()), "{log:?}");
}

/// `.bind` fills the `Ref<MarkdownHandle>` at mount with the outer node.
#[test]
fn bind_fills_the_ref_at_mount() {
    let h = harness();
    let r: Ref<MarkdownHandle> = Ref::new();
    let element = markdown("# Hi")
        .bind(r.clone())
        .into_element();
    let _realized: Realized<u32> = h.mount(element);

    let node = r
        .with(|handle| {
            *handle
                .node()
                .downcast_ref::<u32>()
                .expect("host-mock node is u32")
        })
        .expect("ref filled at mount");
    assert_eq!(node, 0, "the handle wraps the outer root node");
}

/// The `Markdown` tag (struct-literal `BuildElement` dispatch through
/// the `pub type Markdown = MarkdownProps` alias) mounts through the
/// `switch` path and REBUILDS when the reactive source changes — the
/// contract a `#[component]` body would give, reproduced manually.
#[test]
fn markdown_tag_switch_rebuilds_on_source_change() {
    let h = harness();
    let src = h.world.enter(|| glue::signal("# One".to_string()));
    // Props hold `Reactive` handles: build them in the world, as an app does.
    let element = h.world.enter(|| {
        Markdown {
            source: Reactive::derive(move || src.get()),
            ..Markdown::defaults()
        }
        .build()
    });
    let _realized: Realized<u32> = h.mount(element);

    let log = h.take_log().join("\n");
    assert!(log.contains("styled_text [\"One\"]"), "initial doc mounted: {log}");

    h.world.enter(|| src.set("# Two".to_string()));
    h.flush();
    let log = h.take_log().join("\n");
    assert!(
        log.contains("styled_text [\"Two\"]"),
        "source change must rebuild the doc: {log}"
    );

    // Dedupe-on-equal-scrutinee (the `switch` contract): an
    // equal re-set must not remount (guarded Signal::set + PartialEq
    // keying both hold the mounted arm).
    h.world.enter(|| src.set("# Two".to_string()));
    h.flush();
    let log = h.take_log().join("\n");
    assert!(
        !log.contains("create"),
        "equal source must not rebuild the doc: {log}"
    );
}

/// `MarkdownHandle: PartialEq` compares the mounted node, so a handle equals its own
/// clones and never equals a handle onto a different mounted `Markdown`.
/// Required for the handle to sit in a `Signal` at all (`Signal<T>` bounds
/// `T: PartialEq` at creation and `get`), and only this crate can supply
/// the impl — the orphan rule blocks an app crate.
///
/// The unequal half is the load-bearing one: every handle on a target
/// shares the same `&'static` ops vtable, so an impl that compared `ops`
/// would collapse two distinct nodes into one and swallow a re-target.
#[test]
fn markdown_handles_compare_by_mounted_node_identity() {
    let h = harness();

    let ra: Ref<MarkdownHandle> = Ref::new();
    let rb: Ref<MarkdownHandle> = Ref::new();
    let _a: Realized<u32> = h.mount(markdown("# Hi").bind(ra.clone()).into_element());
    let _b: Realized<u32> = h.mount(markdown("# Hi").bind(rb.clone()).into_element());

    let ha = ra.with(|handle| handle.clone()).expect("a mounted");
    let hb = rb.with(|handle| handle.clone()).expect("b mounted");

    assert!(ha == ha.clone(), "clones of one handle must compare equal");
    assert!(ha != hb, "handles onto two different mounted nodes must compare unequal");
}

// ===========================================================================
// 1.1.0 registration seams
// ===========================================================================

/// `defer` must be safe to call on a NON-WEB target.
///
/// Web is the only target that code-splits, so off-web `defer` installs
/// the handler eagerly instead of declaring the kind late-bound. Without
/// that arm a host or native app calling `defer` would park every
/// markdown node behind a layout-transparent placeholder forever — no
/// panic, no log, just missing content, because no chunk is coming to
/// drain it.
///
/// Regression test for that arm: rendering through `defer` must produce
/// the same mounted node `register` produces. A `defer` that only
/// declared (the wasm behavior) would park the item and realize nothing.
#[test]
fn defer_registers_eagerly_off_web() {
    let h = Harness::with_registry(|r| markdown::defer(r));
    let _realized: Realized<_> = h.mount(markdown("# Heading\n\nBody **bold**").into_element());
    let log = h.ops().join("\n");
    assert!(
        log.contains("element \"div\""),
        "`defer` installed the handler off-web, so the item mounted: {log}"
    );
    assert!(
        log.contains("element \"p\""),
        "the handler built real block DOM, so the item was not parked: {log}"
    );
}

/// The `register_from_chunk` stub must be inert off-web.
///
/// A `#[component(lazy)]` body calls it unconditionally, so it has to
/// compile everywhere. Off-web it must queue nothing: `defer` already
/// registered, and a late registration for a kind never declared
/// deferred panics inside `Registry::register_deferred` on the next
/// realize.
#[test]
fn register_from_chunk_is_inert_off_web() {
    markdown::register_from_chunk::<host_mock::HostMock>();

    let h = Harness::with_registry(|r| markdown::register(r));
    let _realized: Realized<_> =
        h.mount(markdown("plain").into_element());
    assert!(
        h.ops().join("\n").contains("element \"div\""),
        "realize after the inert stub is unaffected: {}",
        h.ops().join("\n")
    );
}

// ===========================================================================
// Code blocks keep to their parent's width
// ===========================================================================

/// Regression for LumiTask #764: a code block was a bare `<pre>` with
/// nothing bounding its width, so a long line widened the block (and a
/// fit-content parent such as a right-aligned chat bubble) past its
/// parent instead of scrolling.
///
/// The block must be a HORIZONTAL `scroll_view` holding the `<pre>`: the
/// scroller has no min-content width, and every backend sizes its
/// X-scrolling content to `max-content` (web `HSCROLL_CONTENT_RESET`,
/// native `runtime_layout`), so the line scrolls inside a block that
/// keeps to its parent. host-mock has no layout engine; what it can pin
/// is that shape, which those per-backend layout tests then cover. The
/// panel styling (background, radius) belongs on the scroller, which
/// clips; the padding on the `<pre>`, so it scrolls with the text.
#[test]
fn regression_code_block_long_line_scrolls_not_overflows() {
    let h = harness();
    h.set_style_line(|n, s| {
        let mut line = format!("style n{n}");
        if s.background.is_some() {
            line.push_str(" bg");
        }
        if s.border_top_left_radius.is_some() {
            line.push_str(" radius");
        }
        if s.padding_left.is_some() {
            line.push_str(" pad");
        }
        line
    });
    let long_line = "x".repeat(400);
    let source = format!("```\n{long_line}\n```");
    let _realized: Realized<u32> = h.mount(markdown(&source).into_element());

    let root = 0;
    let blocks = h.children_of(root);
    assert_eq!(blocks.len(), 1, "one block: {}", h.tree(root));
    let block = blocks[0];
    assert_eq!(
        h.kind_of(block).as_deref(),
        Some("scroll_view"),
        "a code block must be a scroller, or a long line widens it past its parent: {}",
        h.tree(root)
    );
    assert_eq!(
        h.shared.scroll_axes.borrow().get(&block).copied(),
        Some(runtime_shared::ScrollAxis::Horizontal),
        "the code block scrolls sideways"
    );

    let inner = h.children_of(block);
    assert_eq!(inner.len(), 1, "the scroller holds the <pre>: {}", h.tree(root));
    let pre = inner[0];
    assert_eq!(h.kind_of(pre).as_deref(), Some("element \"pre\""));
    let text = h.children_of(pre);
    assert_eq!(
        h.kind_of(text[0]),
        Some(format!("text {long_line:?}")),
        "the line is kept whole, not cut"
    );

    let log = h.ops();
    assert!(
        log.contains(&format!("style n{block} bg radius")),
        "the scroller carries the panel: {log:?}"
    );
    assert!(
        log.contains(&format!("style n{pre} pad")),
        "the <pre> carries the padding and no panel of its own: {log:?}"
    );
}

/// Bug (#930): every inline run was its own text node, so on hosts
/// without an inline formatting context (the GPU and native ones) a
/// paragraph with inline code or a link stacked into a column, one run
/// per line. A paragraph is now one styled-text node, and its runs carry
/// the inline styling: code face and chip, link color and underline,
/// bold, italic, strike.
#[test]
fn regression_inline_code_and_links_stay_in_one_paragraph_node() {
    use runtime_shared::{FontFamily, RunUnderline};
    let h = harness();
    let element = markdown("In `mod.rs`: a [link](https://x.dev), **b**, *i*, ~~s~~ end").into_element();
    let _realized: Realized<u32> = h.mount(element);

    let log = h.ops();
    let texts: Vec<&String> = log.iter().filter(|l| l.contains(" text ") || l.contains("styled_text")).collect();
    assert_eq!(texts.len(), 1, "one text node for the whole paragraph: {log:?}");

    let runs = h.shared.live_runs.borrow();
    let (_, runs) = runs.iter().next().expect("the paragraph's runs");
    let text: Vec<&str> = runs.iter().map(|r| r.text.as_str()).collect();
    assert_eq!(
        text,
        ["In ", "mod.rs", ": a ", "link", ", ", "b", ", ", "i", ", ", "s", " end"]
    );
    assert!(runs[0].style.is_none(), "plain text takes the block's style");
    let code = runs[1].style.as_ref().expect("code is styled");
    assert!(matches!(code.font_family, Some(FontFamily::System(_))));
    assert_eq!(code.background.as_ref().and_then(|c| c.name()), Some("color-surface-alt"));
    let link = runs[3].style.as_ref().expect("link is styled");
    assert_eq!(link.color.as_ref().and_then(|c| c.name()), Some("intent-primary-solid-bg"));
    assert_eq!(link.underline, Some(RunUnderline::solid()));
    assert_eq!(runs[5].style.as_ref().and_then(|s| s.font_weight), Some(FontWeight::Bold));
    assert_eq!(runs[7].style.as_ref().and_then(|s| s.font_style), Some(FontStyle::Italic));
    assert!(runs[9].style.as_ref().is_some_and(|s| s.strikes()));
}

/// REGRESSION (#2833, ade's chat on iOS): body text ignored the
/// document's base size on iOS and Android. The size sat only on the root
/// `<div>` and the headings, and native nodes don't inherit text style
/// from their parents (only CSS cascades), so paragraph, list, quote and
/// code text fell back to the platform default (~17pt on iOS) under a
/// 13pt theme.
///
/// Every text node the handler creates must carry its own size, color
/// and, for code, its face: a parent's style reaches nothing on native.
/// The root's size here is an instance override; code keeps the code
/// block slot's own (token) size.
#[test]
fn regression_every_text_node_carries_the_theme_size_natively() {
    let h = harness();
    // Record the facets per node: size, color, family, italic.
    h.set_style_line(|n, s| {
        let mut line = format!("style n{n}");
        if let Some(size) = &s.font_size {
            line.push_str(&format!(" size={}", length(size)));
        }
        if let Some(c) = &s.color {
            line.push_str(&format!(" color={}", color(c)));
        }
        if s.font_family.is_some() {
            line.push_str(" mono");
        }
        if matches!(s.font_style, Some(FontStyle::Italic)) {
            line.push_str(" italic");
        }
        line
    });
    let root = StyleRules { font_size: Some(Tokenized::Literal(Length::Px(13.0))), ..StyleRules::default() };
    let source = "Body text.\n\n1. first\n2. second\n\n- bullet\n\n> quoted\n\n```\nlet x = 1;\n```\n";
    let element = markdown(source).styles(MarkdownSlotStyles::default().root(root)).into_element();
    let _realized: Realized<u32> = h.mount(element);
    let ops = h.ops();

    // Every text node (`text` or `styled_text`) and the styles applied to it.
    let text_nodes: Vec<(String, String)> = ops
        .iter()
        .filter_map(|op| {
            let rest = op.strip_prefix("create n")?;
            let (n, kind) = rest.split_once(' ')?;
            (kind.starts_with("text ") || kind.starts_with("styled_text ")).then(|| (n.to_string(), kind.to_string()))
        })
        .collect();
    // Paragraph, two ordered items (marker + content each), one bullet
    // (marker + content), the quote, the code.
    assert_eq!(text_nodes.len(), 9, "text nodes:\n{}", ops.join("\n"));
    let style_of = |n: &str| -> String {
        let prefix = format!("style n{n}");
        ops.iter()
            .filter(|op| op.starts_with(&format!("{prefix} ")) || **op == prefix)
            .last()
            .cloned()
            .unwrap_or_else(|| panic!("n{n} was never styled:\n{}", ops.join("\n")))
    };
    for (n, kind) in &text_nodes {
        let style = style_of(n);
        let code = kind.contains("let x = 1;");
        let want = if code { "size=@typography-body-sm-size " } else { "size=13 " };
        assert!(
            format!("{style} ").contains(want),
            "{kind} must carry its own size ({want}), got `{style}`:\n{}",
            ops.join("\n")
        );
        assert!(style.contains(" color="), "{kind} must carry its own color, got `{style}`");
        if code {
            assert!(style.contains(" mono"), "code text must carry the mono face, got `{style}`");
        }
        if kind.contains("quoted") {
            assert!(style.contains(" italic"), "quote text must carry its slant, got `{style}`");
        }
    }
}

/// The styled-text node of a block that has a link, and the runs it
/// renders.
fn link_node(h: &Harness) -> u32 {
    let runs = h.shared.live_runs.borrow();
    *runs
        .iter()
        .find(|(_, runs)| runs.iter().any(|r| r.link.is_some()))
        .map(|(n, _)| n)
        .expect("a block renders a link run")
}

/// A markdown link is a link run carrying its destination (not only the
/// link colour and underline), and activating it opens the destination
/// with the platform default when the app installs no `on_link`.
/// Regression for #2883: `text_run` dropped `MdRun.link`, so no host could
/// open a markdown link.
#[test]
fn regression_markdown_link_carries_its_target_and_opens_by_default() {
    let h = harness();
    let element = markdown("see [the docs](https://example.com/docs) now").into_element();
    let _realized: Realized<u32> = h.mount(element);

    let node = link_node(&h);
    let runs = h.shared.live_runs.borrow().get(&node).cloned().unwrap();
    let link = runs.iter().find(|r| r.link.is_some()).unwrap();
    assert_eq!(link.text, "the docs");
    assert_eq!(link.link.as_deref(), Some("https://example.com/docs"));
    assert!(
        link.style.as_ref().is_some_and(|s| s.underline.is_some() && s.color.is_some()),
        "a link keeps the theme's link colour and underline"
    );

    runtime_shared::host::capture_url_opens(true);
    h.activate_text_link(node, "https://example.com/docs");
    assert_eq!(runtime_shared::host::captured_url_opens(), vec!["https://example.com/docs".to_string()]);
    runtime_shared::host::capture_url_opens(false);
}

/// `on_link` sees every activated link first: `Handled` stops there,
/// `Open` lets the default open it.
#[test]
fn markdown_on_link_handles_or_passes_on() {
    use markdown::LinkAction;
    let h = harness();
    let seen: std::rc::Rc<std::cell::RefCell<Vec<String>>> = Default::default();
    let s = seen.clone();
    // Props hold `Reactive` handles: build them in the world, as an app does.
    let element = h.world.enter(|| {
        Markdown {
            source: Reactive::Static("[session](app://session/7) and [site](https://example.com)".to_string()),
            on_link: Some(std::rc::Rc::new(move |url: String| {
                s.borrow_mut().push(url.clone());
                if url.starts_with("app:") {
                    LinkAction::Handled
                } else {
                    LinkAction::Open
                }
            })),
            ..Markdown::defaults()
        }
        .build()
    });
    let _realized: Realized<u32> = h.mount(element);

    let node = link_node(&h);
    runtime_shared::host::capture_url_opens(true);
    h.activate_text_link(node, "app://session/7");
    h.activate_text_link(node, "https://example.com");
    assert_eq!(*seen.borrow(), vec!["app://session/7".to_string(), "https://example.com".to_string()]);
    assert_eq!(
        runtime_shared::host::captured_url_opens(),
        vec!["https://example.com".to_string()],
        "only the link the app passed on opens"
    );
    runtime_shared::host::capture_url_opens(false);
}

/// A block without links gets no link handler — nothing for a host to
/// wire, and the op log of a link-free document doesn't change.
#[test]
fn markdown_block_without_links_gets_no_link_handler() {
    let h = harness();
    let _realized: Realized<u32> = h.mount(markdown("plain **words**").into_element());
    assert!(h.shared.text_link_handlers.borrow().is_empty());
}

/// REGRESSION (#2905): a table mounts as one grid with one text node per
/// cell, header cells bold, so cells never share a text node and every
/// host lays them out in columns.
#[test]
fn regression_table_mounts_one_grid_with_a_text_node_per_cell() {
    use runtime_shared::{DisplayKind, TrackSize};
    let h = Harness::with_registry(|r| markdown::register(r));
    let styles: std::rc::Rc<std::cell::RefCell<Vec<(u32, StyleRules)>>> = Default::default();
    {
        let styles = styles.clone();
        h.set_style_line(move |n, rules| {
            styles.borrow_mut().push((n, rules.clone()));
            format!("style n{n}")
        });
    }
    let source = "| Kind | Opened by |\n|---|--:|\n| `ask` | The agent calls **ade** |\n| said | ade |";
    let _realized: Realized<u32> = h.mount(markdown(source).into_element());

    let roots = h.live_roots();
    let grid = h.children_of(roots[0])[0];
    let styles = styles.borrow();
    let style_of = |n: u32| styles.iter().rev().find(|(m, _)| *m == n).map(|(_, s)| s.clone()).unwrap_or_default();
    let grid_style = style_of(grid);
    assert_eq!(grid_style.display, Some(DisplayKind::Grid));
    assert_eq!(grid_style.grid_template_columns, Some(vec![TrackSize::Auto; 2]));

    let cells = h.children_of(grid);
    assert_eq!(cells.len(), 6, "header + 2 rows, 2 columns, row-major");
    let texts: Vec<String> = cells
        .iter()
        .map(|c| {
            let kids = h.children_of(*c);
            assert_eq!(kids.len(), 1, "one text node per cell");
            h.kind_of(kids[0]).unwrap_or_default()
        })
        .collect();
    assert_eq!(
        texts,
        [
            "styled_text [\"Kind\"]",
            "styled_text [\"Opened by\"]",
            "styled_text [\"ask\"]",
            "styled_text [\"The agent calls \", \"ade\"]",
            "styled_text [\"said\"]",
            "styled_text [\"ade\"]",
        ]
    );
    let text_style = |cell: u32| style_of(h.children_of(cell)[0]);
    assert_eq!(text_style(cells[0]).font_weight, Some(FontWeight::Bold), "header is bold");
    assert_eq!(text_style(cells[2]).font_weight, None, "body is not");
    assert_eq!(text_style(cells[3]).text_align, Some(runtime_shared::TextAlign::Right), "`--:` aligns right");
    assert_eq!(text_style(cells[2]).text_align, None);
    // The text node is only as wide as its words: the cell places it.
    assert_eq!(style_of(cells[3]).align_items, Some(runtime_shared::AlignItems::FlexEnd));
    assert_eq!(style_of(cells[2]).align_items, Some(runtime_shared::AlignItems::FlexStart));
}

/// REGRESSION (#2905, "words start touching"): a list marker was its glyph
/// plus two trailing spaces, which HTML collapses, so on web the bullet
/// touched its item ("•First bullet"). The space is now the row's gap,
/// which every host lays out the same.
#[test]
fn regression_list_marker_is_spaced_by_the_row_gap() {
    let h = Harness::with_registry(|r| markdown::register(r));
    let styles: std::rc::Rc<std::cell::RefCell<Vec<(u32, StyleRules)>>> = Default::default();
    {
        let styles = styles.clone();
        h.set_style_line(move |n, rules| {
            styles.borrow_mut().push((n, rules.clone()));
            format!("style n{n}")
        });
    }
    let _realized: Realized<u32> = h.mount(markdown("- one").into_element());
    let list = h.children_of(h.live_roots()[0])[0];
    let row = h.children_of(list)[0];
    let marker = h.children_of(row)[0];
    assert_eq!(h.kind_of(marker), Some("text \"•\"".to_string()), "no trailing spaces in the marker");
    let row_gap = styles.borrow().iter().rev().find(|(n, _)| *n == row).and_then(|(_, s)| s.gap.clone());
    assert_eq!(
        row_gap.as_ref().and_then(|g| g.name()),
        Some("spacing-sm"),
        "the list_item slot's gap spaces the marker"
    );
}

/// REGRESSION: a thematic break drew as a dot on web. A browser's `hr` has
/// `auto` side margins, which centre it at zero width in the document's
/// flex column; the handler set only the top and bottom margins.
#[test]
fn regression_rule_has_no_auto_side_margins() {
    let h = Harness::with_registry(|r| markdown::register(r));
    let styles: std::rc::Rc<std::cell::RefCell<Vec<(u32, StyleRules)>>> = Default::default();
    {
        let styles = styles.clone();
        h.set_style_line(move |n, rules| {
            styles.borrow_mut().push((n, rules.clone()));
            format!("style n{n}")
        });
    }
    let _realized: Realized<u32> = h.mount(markdown("a\n\n---").into_element());
    let rule = h.children_of(h.live_roots()[0])[1];
    assert_eq!(h.kind_of(rule), Some("element \"hr\"".to_string()));
    let styles = styles.borrow();
    let rs = &styles.iter().rev().find(|(n, _)| *n == rule).expect("hr styled").1;
    let zero = Some(Tokenized::Literal(Length::Px(0.0)));
    assert_eq!(rs.margin_left, zero);
    assert_eq!(rs.margin_right, zero);
}

/// #3182: a code block had no seam for the app (a copy button on hover
/// meant re-parsing the source and splitting the document). A
/// `code_block` override gets each block's code and language and the
/// block markdown draws, and what it returns is mounted in the block's
/// place, between the blocks around it.
#[test]
fn regression_3182_a_code_block_override_takes_the_blocks_place() {
    use markdown::{CodeBlockInfo, CodeBlockRender};
    use std::cell::RefCell;
    use std::rc::Rc;

    let h = harness();
    let seen: Rc<RefCell<Vec<CodeBlockInfo>>> = Rc::default();
    let s = seen.clone();
    let render: CodeBlockRender = Rc::new(move |info, block| {
        s.borrow_mut().push(info);
        runtime_vocabulary::view().child(block).build()
    });
    let source = "before\n\n```rust\nlet x = 1;\n```\n\nafter\n\n    indented";
    let _realized: Realized<u32> = h.mount(markdown(source).code_block(render).into_element());

    let seen: Vec<(String, Option<String>)> = seen.borrow().iter().map(|i| (i.code.clone(), i.lang.clone())).collect();
    assert_eq!(
        seen,
        [("let x = 1;".to_string(), Some("rust".to_string())), ("indented".to_string(), None)],
        "called once per code block, in order"
    );

    let root = 0;
    let blocks = h.children_of(root);
    let kinds: Vec<String> = blocks.iter().map(|n| h.kind_of(*n).unwrap_or_default()).collect();
    assert_eq!(kinds.len(), 4, "{}", h.tree(root));
    assert_eq!(kinds[0], "element \"p\"", "{}", h.tree(root));
    assert_eq!(kinds[2], "element \"p\"", "the override sits between the paragraphs: {}", h.tree(root));
    for wrapper in [blocks[1], blocks[3]] {
        assert_ne!(h.kind_of(wrapper).as_deref(), Some("scroll_view"), "the override's view, not the bare block");
        let inner = h.children_of(wrapper);
        assert_eq!(inner.len(), 1, "{}", h.tree(root));
        assert_eq!(h.kind_of(inner[0]).as_deref(), Some("scroll_view"), "the default block inside it: {}", h.tree(root));
    }
    let pre = h.children_of(h.children_of(blocks[1])[0])[0];
    assert_eq!(h.kind_of(h.children_of(pre)[0]), Some("text \"let x = 1;\"".to_string()));
    assert!(
        h.ops().iter().any(|op| op.starts_with(&format!("style n{pre}"))),
        "the default block is styled from the document's slots"
    );
}

/// The `Markdown` tag hands its `code_block` override to the document,
/// and without one a code block is drawn as before.
#[test]
fn markdown_tag_passes_its_code_block_override() {
    use std::cell::Cell;
    use std::rc::Rc;

    let h = harness();
    let calls = Rc::new(Cell::new(0));
    let c = calls.clone();
    // Props hold `Reactive` handles: build them in the world, as an app does.
    let element = h.world.enter(|| {
        Markdown {
            source: Reactive::Static("```\ncode\n```".to_string()),
            code_block: Some(Rc::new(move |_, block| {
                c.set(c.get() + 1);
                block
            })),
            ..Markdown::defaults()
        }
        .build()
    });
    let _realized: Realized<u32> = h.mount(element);
    assert_eq!(calls.get(), 1);
    assert!(h.ops().iter().any(|op| op.contains("text \"code\"")), "{:?}", h.ops());
}

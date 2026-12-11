//! Markdown's tree laid out as the native backends lay it out: a list
//! item's text wraps inside the box the document is given (#2831), and a
//! table's cells sit in rows and aligned columns (#2905).
//!
//! ade put markdown in a padded chat bubble; on iOS the items of a numbered
//! list ran past the bubble's right edge by about the marker's width, while
//! paragraphs wrapped. This test pins markdown's side of that: the tree the
//! handler builds (a row of marker + content per item), laid out with
//! `runtime_layout::LayoutTree` as the native backends lay it out, keeps
//! every text node inside the box.
//!
//! The text measure here answers min-content with the longest word, as CSS
//! and Android do. The iOS overflow came from the backend's label measure
//! answering min-content with the whole unwrapped line (UIKit's
//! `sizeThatFits:` treats a width of 0 as unbounded), which floors the
//! row's content column at the row's full width. That is a backend measure
//! contract, tested in the iOS backend; with that measure this layout
//! overflows by the marker's width, exactly as reported.

use std::collections::HashMap;
use std::rc::Rc;

use host_mock::Harness;
use markdown::{markdown, MarkdownSlotStyles};
use runtime_layout::{AvailableSpace, Frame, LayoutNode, LayoutTree, Size};
use runtime_scene::Realized;
use runtime_shared::{Length, StyleRules, Tokenized};
use runtime_vocabulary::glue::IntoElement;

const CHAR_ADVANCE: f32 = 7.0;
const LINE_HEIGHT: f32 = 16.0;

/// Greedy word wrap at a fixed advance: the widest line and the line count
/// at `width`, with no word ever split.
fn wrap(text: &str, width: f32) -> (f32, usize) {
    let words: Vec<f32> = text.split_whitespace().map(|w| w.chars().count() as f32 * CHAR_ADVANCE).collect();
    let space = CHAR_ADVANCE;
    let (mut widest, mut line, mut lines) = (0.0_f32, 0.0_f32, 1usize);
    for w in words {
        if line == 0.0 {
            line = w;
        } else if line + space + w <= width {
            line += space + w;
        } else {
            widest = widest.max(line);
            line = w;
            lines += 1;
        }
    }
    (widest.max(line), lines)
}

/// A wrapping text measure: min-content is the longest word, max-content
/// the unwrapped line, a definite width wraps.
fn text_measure(text: String) -> runtime_layout::MeasureFn {
    Rc::new(move |known: Size<Option<f32>>, avail: Size<AvailableSpace>| {
        let at = match (known.width, avail.width) {
            (Some(w), _) | (None, AvailableSpace::Definite(w)) => w,
            (None, AvailableSpace::MinContent) => 0.0,
            (None, AvailableSpace::MaxContent) => f32::INFINITY,
        };
        let (width, lines) = wrap(&text, at);
        Size {
            width: known.width.unwrap_or(width),
            height: known.height.unwrap_or(lines as f32 * LINE_HEIGHT),
        }
    })
}

/// The text a host-mock text node was created with.
fn text_of(kind: &str) -> Option<String> {
    let rest = kind.strip_prefix("styled_text ").or_else(|| kind.strip_prefix("text "))?;
    Some(rest.replace("\", \"", "").trim_matches(|c| c == '[' || c == ']' || c == '"').to_string())
}

/// Mount `source` inside a `width`-wide box with `pad` padding on every
/// side, lay it out, and return each text node's text with its absolute
/// frame, plus the box's content edge.
fn lay_out(source: &str, width: f32, pad: f32) -> (Vec<(String, Frame)>, f32) {
    let h = Harness::with_registry(|r| markdown::register(r));
    let styles: Rc<std::cell::RefCell<HashMap<u32, StyleRules>>> = Rc::default();
    {
        let styles = styles.clone();
        h.set_style_line(move |n, rules| {
            styles.borrow_mut().insert(n, rules.clone());
            format!("style n{n}")
        });
    }
    let root = StyleRules { font_size: Some(Tokenized::Literal(Length::Px(13.0))), ..StyleRules::default() };
    let _realized: Realized<u32> =
        h.mount(markdown(source).styles(MarkdownSlotStyles::default().root(root)).into_element());
    let roots = h.live_roots();
    assert_eq!(roots.len(), 1, "one mounted root");

    let mut layout = LayoutTree::new();
    let px = |v: f32| Some(Tokenized::Literal(Length::Px(v)));
    // The padded bubble the document sits in.
    let bubble = layout.new_node();
    layout.set_style(
        bubble,
        &StyleRules {
            width: px(width),
            padding_left: px(pad),
            padding_right: px(pad),
            padding_top: px(pad),
            padding_bottom: px(pad),
            ..Default::default()
        },
    );

    let mut ids: HashMap<u32, LayoutNode> = HashMap::new();
    let mut parent: HashMap<u32, u32> = HashMap::new();
    fn mirror(
        h: &Harness,
        styles: &HashMap<u32, StyleRules>,
        layout: &mut LayoutTree,
        ids: &mut HashMap<u32, LayoutNode>,
        parent: &mut HashMap<u32, u32>,
        node: u32,
    ) -> LayoutNode {
        let kind = h.kind_of(node).unwrap_or_default();
        let ln = layout.new_node();
        layout.set_style(ln, &styles.get(&node).cloned().unwrap_or_default());
        if let Some(axis) = h.shared.scroll_axes.borrow().get(&node) {
            layout.set_overflow_scroll_axis(ln, *axis);
        }
        if let Some(text) = text_of(&kind) {
            layout.set_measure_fn(ln, text_measure(text));
        }
        ids.insert(node, ln);
        for child in h.children_of(node) {
            parent.insert(child, node);
            let c = mirror(h, styles, layout, ids, parent, child);
            layout.add_child(ln, c);
        }
        ln
    }
    let root = roots[0];
    // The root's frame is relative to the bubble, so summing frames up to
    // the root gives coordinates in the bubble's box.
    let doc = mirror(&h, &styles.borrow(), &mut layout, &mut ids, &mut parent, root);
    layout.add_child(bubble, doc);
    layout.compute(bubble, width, 2000.0);

    let local: HashMap<u32, Frame> = ids.iter().map(|(n, ln)| (*n, layout.frame_of(*ln))).collect();
    let mut texts = Vec::new();
    for (n, f) in &local {
        let Some(text) = text_of(&h.kind_of(*n).unwrap_or_default()) else { continue };
        let mut abs = *f;
        let mut cur = *n;
        while let Some(p) = parent.get(&cur) {
            abs.x += local[p].x;
            abs.y += local[p].y;
            cur = *p;
        }
        texts.push((text, abs));
    }
    (texts, width - pad)
}

#[test]
fn ordered_list_item_text_wraps_inside_a_padded_box() {
    let source = "A paragraph that is long enough to wrap inside the bubble.\n\n\
                  1. The first item is long enough to wrap across several lines here\n\
                  2. The second item is also much too long for a single line\n\
                  3. Short\n";
    let (texts, content_edge) = lay_out(source, 240.0, 12.0);
    assert!(texts.len() >= 7, "paragraph + 3 markers + 3 items: {texts:?}");
    for (text, f) in &texts {
        assert!(
            f.x + f.width <= content_edge + 0.5,
            "`{text}` ends at {} past the box's content edge {content_edge}: {f:?}",
            f.x + f.width
        );
    }
    // The long items actually wrapped rather than fitting by luck.
    let first = texts.iter().find(|(t, _)| t.starts_with("The first item")).expect("first item");
    assert!(first.1.height > LINE_HEIGHT, "the first item wraps: {:?}", first.1);
}

/// REGRESSION (#2905): a table's cells ran together into one paragraph
/// ("KindOpened byExampleaskThe agent calls…"). Laid out, every cell is
/// its own box: a header row's cells side by side left to right, each
/// body row below the one before, and every row's cells starting at the
/// header's column edges. The table stays inside the box, wrapping its
/// long cell instead.
#[test]
fn regression_table_lays_out_in_rows_and_aligned_columns() {
    let source = "### Where a question comes from\n\n\
                  | Kind | Opened by | Example |\n\
                  |---|---|---|\n\
                  | `ask` | The agent calls ade's `ask` tool, with optional preset answers | \"Restart now?\" with **Yes** / **Not yet** |\n\
                  | `said` | ade reads it itself when a turn ends | \"Shall I commit?\" |\n";
    let (texts, content_edge) = lay_out(source, 420.0, 12.0);
    let frame = |start: &str| {
        texts
            .iter()
            .find(|(t, _)| t.trim_start_matches(['\\', '"']).starts_with(start))
            .unwrap_or_else(|| panic!("no text node starting {start:?}: {texts:?}"))
            .1
    };
    let rows = [
        [frame("Kind"), frame("Opened by"), frame("Example")],
        [frame("ask"), frame("The agent calls"), frame("Restart now?")],
        [frame("said"), frame("ade reads it"), frame("Shall I commit?")],
    ];
    for row in &rows {
        assert!(row[0].x + row[0].width <= row[1].x && row[1].x + row[1].width <= row[2].x, "a row's cells sit side by side: {row:?}");
    }
    for pair in rows.windows(2) {
        let above = pair[0].iter().map(|f| f.y + f.height).fold(0.0, f32::max);
        assert!(pair[1].iter().all(|f| f.y >= above), "each row sits below the one before: {pair:?}");
    }
    for col in 0..3 {
        let x = rows[0][col].x;
        assert!(rows.iter().all(|r| (r[col].x - x).abs() < 0.5), "column {col} starts at one x in every row: {rows:?}");
    }
    for (text, f) in &texts {
        assert!(f.x + f.width <= content_edge + 0.5, "`{text}` ends past the box: {f:?}");
    }
    assert!(rows[1][1].height > LINE_HEIGHT, "the long cell wraps: {:?}", rows[1][1]);
}

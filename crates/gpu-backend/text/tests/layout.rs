//! Shaping and line layout against real faces: the bundled Inter, and the
//! macOS system font where the machine has it.

use render_text::{fontdb, Align, Attrs, Buffer, Family, FontSystem, Metrics, Wrap};

const INTER: &[u8] = include_bytes!("../../engine/assets/fonts/Inter-Regular.ttf");

fn inter() -> FontSystem {
    let mut db = fontdb::Database::new();
    db.load_font_data(INTER.to_vec());
    db.set_sans_serif_family("Inter");
    FontSystem::new_with_db(db)
}

fn buffer(fs: &mut FontSystem, text: &str, size: f32) -> Buffer {
    let mut b = Buffer::new(fs, Metrics::new(size, size * 1.25));
    b.set_text(fs, text, &Attrs::new());
    b
}

fn line_widths(b: &Buffer) -> Vec<f32> {
    b.layout_runs().map(|r| r.line_w).collect()
}

#[test]
fn one_line_unbounded_and_wraps_at_a_width() {
    let mut fs = inter();
    let mut b = buffer(&mut fs, "Hello wide world", 16.0);
    let w = line_widths(&b);
    assert_eq!(w.len(), 1);
    assert!(w[0] > 50.0, "16px text has width: {w:?}");
    b.set_size(&mut fs, Some(w[0] * 0.75), None);
    assert_eq!(b.layout_runs().count(), 2, "wraps into two lines");
    for lw in line_widths(&b) {
        assert!(lw <= w[0] * 0.75 + 0.01, "each line fits: {lw}");
    }
    b.set_wrap(&mut fs, Wrap::None);
    assert_eq!(b.layout_runs().count(), 1, "no wrap keeps one line");
}

/// A width measured from the text fits the text: laying it out again at
/// its own (rounded up) width must not wrap.
#[test]
fn measured_width_does_not_wrap() {
    let mut fs = inter();
    let mut b = buffer(&mut fs, "Browse components", 14.0);
    let w = line_widths(&b)[0].ceil();
    b.set_size(&mut fs, Some(w), None);
    assert_eq!(b.layout_runs().count(), 1);
}

#[test]
fn a_long_word_breaks_by_glyph_only_when_allowed() {
    let mut fs = inter();
    let mut b = buffer(&mut fs, "Supercalifragilistic", 16.0);
    b.set_size(&mut fs, Some(40.0), None);
    assert!(b.layout_runs().count() > 1, "WordOrGlyph splits the word");
    b.set_wrap(&mut fs, Wrap::Word);
    assert_eq!(b.layout_runs().count(), 1, "Word lets it overflow");
}

#[test]
fn empty_text_is_one_line_tall() {
    let mut fs = inter();
    let b = buffer(&mut fs, "", 20.0);
    let runs: Vec<_> = b.layout_runs().collect();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].line_height, 25.0);
    assert!(runs[0].line_y > 0.0 && runs[0].line_y < 25.0);
}

#[test]
fn newlines_make_paragraphs() {
    let mut fs = inter();
    let b = buffer(&mut fs, "one\ntwo\r\nthree", 12.0);
    let texts: Vec<&str> = b.layout_runs().map(|r| r.text).collect();
    assert_eq!(texts, ["one", "two", "three"]);
    let tops: Vec<f32> = b.layout_runs().map(|r| r.line_top).collect();
    assert_eq!(tops, [0.0, 15.0, 30.0]);
}

#[test]
fn alignment_moves_glyphs_within_the_width() {
    let mut fs = inter();
    let mut b = buffer(&mut fs, "Hi", 16.0);
    let w = line_widths(&b)[0];
    b.set_size(&mut fs, Some(100.0), None);
    let first_x = |b: &Buffer| b.layout_runs().next().unwrap().glyphs[0].x;
    assert_eq!(first_x(&b), 0.0);
    b.set_align(&mut fs, Some(Align::Right));
    assert!((first_x(&b) - (100.0 - w)).abs() < 0.01);
    b.set_align(&mut fs, Some(Align::Center));
    assert!((first_x(&b) - (100.0 - w) / 2.0).abs() < 0.01);
}

#[test]
fn letter_spacing_adds_per_glyph() {
    let mut fs = inter();
    let plain = line_widths(&buffer(&mut fs, "LABELS", 12.0))[0];
    let mut b = Buffer::new(&mut fs, Metrics::new(12.0, 15.0));
    b.set_text(&mut fs, "LABELS", &Attrs::new().letter_spacing(1.5 / 12.0));
    let spaced = line_widths(&b)[0];
    assert!((spaced - plain - 9.0).abs() < 0.01, "{plain} -> {spaced}");
}

#[test]
fn rich_spans_carry_metadata_to_glyphs() {
    let mut fs = inter();
    let mut b = Buffer::new(&mut fs, Metrics::new(14.0, 18.0));
    b.set_rich_text(
        &mut fs,
        [
            ("the ", Attrs::new().metadata(0)),
            ("ui!", Attrs::new().metadata(1)),
            (" macro", Attrs::new().metadata(2)),
        ],
        &Attrs::new(),
    );
    let metas: Vec<usize> = b
        .layout_runs()
        .flat_map(|r| r.glyphs.iter().map(|g| g.metadata))
        .collect();
    assert_eq!(metas, [0, 0, 0, 0, 1, 1, 1, 2, 2, 2, 2, 2, 2]);
}

/// The macOS system font has an optical-size axis. Text sizes draw wider
/// per em than display sizes, as Safari and Chrome draw them; with `opsz`
/// left at its default the GPU drew body text narrower than web.
#[test]
fn regression_optical_size_follows_font_size() {
    let mut fs = FontSystem::new();
    let Some(id) = fs.query(
        &Family::Name("System Font"),
        fontdb::Weight::NORMAL,
        fontdb::Style::Normal,
    ) else {
        eprintln!("skipped: no macOS system font on this machine");
        return;
    };
    let face = fs
        .db()
        .face(id)
        .map(|f| f.families[0].0.clone())
        .unwrap_or_default();
    let per_em = |fs: &mut FontSystem, size: f32| {
        let mut b = Buffer::new(fs, Metrics::new(size, size * 1.2));
        b.set_text(
            fs,
            "Hamburgefonstiv",
            &Attrs::new().family(Family::Name(&face)),
        );
        let run = b.layout_runs().next().unwrap();
        (run.line_w / size, run.glyphs[0].font)
    };
    let (small, small_key) = per_em(&mut fs, 12.0);
    let (large, large_key) = per_em(&mut fs, 48.0);
    assert_ne!(
        small_key.opsz_bits, large_key.opsz_bits,
        "each size is its own instance"
    );
    assert!(
        small > large * 1.02,
        "12px text is wider per em than 48px: {small} vs {large}"
    );
}

/// A line wider than the buffer stays at its start, whatever the
/// alignment, and overflows the far side (CSS). Right-aligning it moved
/// it left of the box, cutting off its first words.
#[test]
fn regression_overflowing_line_stays_at_its_start() {
    let mut fs = inter();
    let mut b = buffer(&mut fs, "far too long for the box", 16.0);
    b.set_wrap(&mut fs, Wrap::None);
    b.set_size(&mut fs, Some(40.0), None);
    for align in [Align::Right, Align::Center, Align::End] {
        b.set_align(&mut fs, Some(align));
        assert_eq!(
            b.layout_runs().next().unwrap().glyphs[0].x,
            0.0,
            "{align:?}"
        );
    }
}

// Caret and selection geometry: what text editing places its caret and
// highlight with.

#[test]
fn caret_walks_left_to_right_and_hit_finds_it_again() {
    let mut fs = inter();
    let b = buffer(&mut fs, "Hello world", 16.0);
    let xs: Vec<f32> = (0..=11).map(|i| b.caret_at(i).x).collect();
    assert_eq!(xs[0], 0.0, "the start sits at the line's left edge");
    assert!(xs.windows(2).all(|w| w[1] > w[0]), "each character moves the caret right: {xs:?}");
    let w = b.layout_runs().next().unwrap().line_w;
    assert!((xs[11] - w).abs() < 0.01, "the end sits at the line's width");
    for (i, x) in xs.iter().enumerate() {
        assert_eq!(b.hit(*x + 0.2, 5.0), i, "a point just past caret {i} hits it back");
    }
    assert_eq!(b.hit(-50.0, 5.0), 0, "left of the line is its start");
    assert_eq!(b.hit(w + 50.0, 5.0), 11, "right of the line is its end");
}

#[test]
fn caret_lines_follow_line_breaks() {
    let mut fs = inter();
    let b = buffer(&mut fs, "ab\n\ncd", 16.0);
    assert_eq!(b.line_count(), 3);
    assert_eq!(b.line_range(0), 0..2);
    assert_eq!(b.line_range(1), 3..3, "the empty middle paragraph");
    assert_eq!(b.line_range(2), 4..6);
    assert_eq!(b.caret_at(2).line, 0, "before the break is the first line's end");
    assert_eq!(b.caret_at(3).line, 1);
    assert_eq!(b.caret_at(3).x, 0.0, "an empty line's caret sits at its start");
    let third = b.caret_at(4);
    assert_eq!(third.line, 2);
    assert!(third.top > b.caret_at(3).top, "each line sits below the one before");
    assert_eq!(b.hit(0.0, third.top + 1.0), 4, "a point on the third line lands on it");
    assert_eq!(b.hit(0.0, 10_000.0), 4, "below the text is the last line");
}

#[test]
fn a_soft_wrap_puts_the_shared_index_on_the_next_line() {
    let mut fs = inter();
    let mut b = buffer(&mut fs, "Hello wide world", 16.0);
    let w = b.layout_runs().next().unwrap().line_w;
    b.set_size(&mut fs, Some(w * 0.75), None);
    assert_eq!(b.line_count(), 2);
    let second = b.line_range(1);
    assert_eq!(b.line_range(0).end, second.start, "wrapped lines tile their paragraph");
    assert_eq!(b.caret_at(second.start).line, 1);
    assert_eq!(b.caret_at(second.start).x, 0.0);
    // Clicking past the first line's end stays on it, before the space
    // it broke after.
    let end = b.hit_line(0, 10_000.0);
    assert!(end < second.start, "{end} stays on line 0");
    assert_eq!(b.caret_at(end).line, 0);
}

#[test]
fn selection_rects_cover_the_selected_glyphs_per_line() {
    let mut fs = inter();
    let b = buffer(&mut fs, "Hello\nworld", 16.0);
    let one = b.selection_rects(1..4);
    assert_eq!(one.len(), 1);
    let [x, top, w, h] = one[0];
    assert!((x - b.caret_at(1).x).abs() < 0.01 && (x + w - b.caret_at(4).x).abs() < 0.01);
    assert_eq!((top, h), (0.0, b.caret_at(1).height));
    let both = b.selection_rects(3..8);
    assert_eq!(both.len(), 3, "the tail of line 1, its line break, the head of line 2: {both:?}");
    assert!(both[2][1] > both[0][1], "the last rect is on the second line");
    assert!(b.selection_rects(2..2).is_empty(), "a caret selects nothing");
}

#[test]
fn a_selected_empty_line_still_shows() {
    let mut fs = inter();
    let b = buffer(&mut fs, "a\n\nb", 16.0);
    let rects = b.selection_rects(0..4);
    assert!(
        rects.iter().any(|r| r[1] == b.caret_at(2).top && r[2] > 0.0),
        "the empty line's break draws: {rects:?}"
    );
}

/// The ellipsis a line limit adds: a glyph standing for no text, so its
/// cluster is empty.
fn ends_in_ellipsis(b: &Buffer) -> bool {
    b.layout_runs().last().and_then(|r| r.glyphs.last()).is_some_and(|g| g.start == g.end)
}

/// Bug (#2926): the GPU host ignored `max_lines`, so a one-line title
/// wrapped onto several lines instead of ending in "…".
#[test]
fn regression_max_lines_cuts_the_last_line_with_an_ellipsis() {
    let mut fs = inter();
    let text = "A session title far too long to fit on one line of the sidebar";
    let mut b = buffer(&mut fs, text, 14.0);
    b.set_size(&mut fs, Some(120.0), None);
    assert!(b.layout_runs().count() > 2, "it wraps without a limit");
    let one_line = b.metrics().line_height;

    b.set_max_lines(&mut fs, Some(1));
    assert_eq!(b.layout_runs().count(), 1, "one line shown");
    let run = b.layout_runs().next().unwrap();
    assert!(run.line_w <= 120.0 + 0.01, "the cut line fits the width: {}", run.line_w);
    assert!(run.line_w > 80.0, "and uses most of it, not one word: {}", run.line_w);
    assert!(ends_in_ellipsis(&b), "it ends in an ellipsis");
    assert!(b.line_range(0).end < text.len(), "the rest is hidden");
    assert_eq!(run.line_top + run.line_height, one_line, "the text is one line tall");

    b.set_max_lines(&mut fs, Some(2));
    assert_eq!(b.layout_runs().count(), 2);
    assert!(ends_in_ellipsis(&b));

    b.set_max_lines(&mut fs, None);
    assert!(b.layout_runs().count() > 2, "lifting the limit lays every line out again");
    assert!(!ends_in_ellipsis(&b));
}

#[test]
fn max_lines_leaves_text_that_fits_whole() {
    let mut fs = inter();
    let mut b = buffer(&mut fs, "Short", 14.0);
    b.set_size(&mut fs, Some(200.0), None);
    b.set_max_lines(&mut fs, Some(1));
    assert_eq!(b.layout_runs().count(), 1);
    assert!(!ends_in_ellipsis(&b), "nothing was cut");
    assert_eq!(b.line_range(0), 0..5);
}

/// A limit that hides whole lines after a hard break still marks the cut,
/// as AppKit's `truncatesLastVisibleLine` does.
#[test]
fn max_lines_marks_hidden_paragraphs() {
    let mut fs = inter();
    let mut b = buffer(&mut fs, "First\nSecond", 14.0);
    b.set_size(&mut fs, Some(200.0), None);
    b.set_max_lines(&mut fs, Some(1));
    assert_eq!(b.layout_runs().count(), 1);
    assert!(ends_in_ellipsis(&b));
}

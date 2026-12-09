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

//! The authored surface — `code_block(spans).with_style(…)` — mounted
//! through the scene registry on the shared `host-mock` recording
//! substrate (crates/dev/host-mock).
//!
//! The op-log assertions pin the portable handler's DOM shape
//! (`create_element("pre")` → per-run `create_text` + literal-color
//! `apply_style` + `insert`, author style on the `<pre>`): this is the
//! regression fence for the website's SSG output — if the handler's
//! emission order or per-span styling drifts, these fail before the SSG
//! diff does.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use codeblock::{code_block, code_editor, Decoration, DecorationStyle, Underline};
use host_mock::Harness;
use runtime_scene::Realized;
use runtime_shared::text_scale::{self as ts, TextScaler};
use runtime_shared::{Color, FontFamily, Length, StyleRules, Tokenized};
use runtime_vocabulary::glue::IntoElement;
use runtime_vocabulary::theme::set_default_text_font;
use runtime_world::{signal, Signal};

fn harness() -> Harness {
    // The SDK's boot registration seam — the same fn an app passes to
    // `backend_web::newcore::start_in` / `backend_ssr::newcore::
    // render_path_with`.
    let h = Harness::with_registry(|r| codeblock::register(r));
    // Mirror the historical Mini's recorded op set: update_text /
    // on_node_unstyled / mark_container were no-ops there, so the
    // exact-log expectations predate those families.
    h.mute(&["update_text", "on_node_unstyled", "mark_container"]);
    // The Mini logged apply_style as a color digest, not the canonical
    // width line — keep the byte-stable expectations.
    h.set_style_line(|n, style| {
        let color = match &style.color {
            Some(Tokenized::Literal(c)) => c.0.clone(),
            Some(_) => "<token>".into(),
            None => "<none>".into(),
        };
        format!("style n{n} color={color}")
    });
    h
}

fn spans() -> Vec<(String, Color)> {
    vec![
        ("fn ".into(), Color("#888".into())),
        ("hello".into(), Color("#0a0".into())),
    ]
}

#[test]
fn mounts_one_pre_with_one_colored_text_per_run() {
    let h = harness();
    let element = code_block(spans()).into_element();
    let _realized: Realized<u32> = h.mount(element);

    // Exact op-log: one outer `<pre>`, then per run create_text →
    // literal-color apply_style → insert, in span order.
    let log = h.ops().join("\n");
    assert_eq!(
        log,
        "create n0 element \"pre\"\n\
         create n1 text \"fn \"\n\
         style n1 color=#888\n\
         insert n0 <- n1\n\
         create n2 text \"hello\"\n\
         style n2 color=#0a0\n\
         insert n0 <- n2",
        "codeblock <pre>/span DOM shape drifted"
    );
}

#[test]
fn author_style_lands_on_the_pre() {
    let h = harness();
    let mut author = StyleRules::default();
    author.color = Some(Tokenized::Literal(Color("#123456".into())));
    let element = code_block(spans()).with_style(author).into_element();
    let _realized: Realized<u32> = h.mount(element);

    // The author style is the LAST style op and targets the outer node
    // (n0, the `<pre>`).
    let log = h.ops();
    assert_eq!(
        log.last().map(String::as_str),
        Some("style n0 color=#123456"),
        "author style must attach to the outer <pre>: {log:?}"
    );
}

// ============================================================================
// code_editor — the editable, decorated sibling.
// ============================================================================

/// A harness that records the ops the editor's shape depends on. Unlike
/// the `code_block` harness above it does NOT mute `update_styled_text`:
/// the whole point of the editor is that a keystroke re-decorates in
/// place rather than rebuilding nodes.
fn editor_harness() -> Harness {
    let h = Harness::with_registry(|r| codeblock::register(r));
    h.record_all();
    h
}

/// A tokenizer stand-in: colors the leading `fn` keyword, nothing else.
/// It exists to prove the primitive never looks at the text itself —
/// every range here comes from the caller.
fn keyword_decorations(text: &str) -> Vec<Decoration> {
    match text.find("fn") {
        Some(at) => vec![Decoration::color(at..at + 2, "#a626a4")],
        None => Vec::new(),
    }
}

/// Mount a decorate-by-fn editor over a fresh buffer signal. Signals
/// are created inside the harness world (`signal()` outside
/// `World::enter` panics by design), and the `Realized` comes back with
/// the signal because dropping it disposes the subtree — including the
/// re-decorate effect the edit tests are about to exercise.
fn mount_editor(h: &Harness, initial: &str) -> (Signal<String>, Realized<u32>) {
    let src = h.world.enter(|| signal(String::from(initial)));
    let element = code_editor(src, move |next| src.set(next))
        .decorate(keyword_decorations)
        .into_element();
    let realized = h.mount(element);
    (src, realized)
}

#[test]
fn mounts_one_decorated_layer_and_one_real_text_area() {
    let h = editor_harness();
    let _mounted = mount_editor(&h, "fn main");

    let log = h.ops().join("\n");
    // The decorated layer is ONE styled_text node carrying the run
    // split, inside a `<pre>` (whitespace preservation on web).
    assert!(
        log.contains(r#"styled_text ["fn", " main"]"#),
        "decorated layer must be one styled_text node split at the decoration: {log}"
    );
    assert!(log.contains(r#"element "pre""#), "decorated layer needs its <pre>: {log}");
    // And the editing layer is a real text_area, not a reimplementation.
    assert!(log.contains("text_area"), "editing layer must be a text_area: {log}");
}

/// The decorated layer must be created BEFORE the editing layer, so the
/// editor paints on top and takes the pointer and keyboard. Reversed,
/// the highlight sits over the caret and swallows clicks.
#[test]
fn decorated_layer_mounts_beneath_the_editing_layer() {
    let h = editor_harness();
    let _mounted = mount_editor(&h, "fn main");

    let log = h.ops().join("\n");
    let decorated = log.find("styled_text").expect("decorated layer mounted");
    let editor = log.find("text_area").expect("editing layer mounted");
    assert!(decorated < editor, "decorated layer must mount first: {log}");
}

/// An edit re-decorates the SAME node — one `update_styled_text`, no
/// node churn. This is what makes a per-keystroke re-tokenize
/// affordable, and it's the property that regresses if the handler ever
/// starts rebuilding the layer instead of updating it.
#[test]
fn an_edit_updates_the_decorated_layer_in_place() {
    let h = editor_harness();
    let (src, _mounted) = mount_editor(&h, "fn main");
    h.clear_ops();

    h.world.enter(|| src.set(String::from("fn other")));
    h.flush();

    let log = h.ops().join("\n");
    assert!(
        log.contains("update_styled_text") && log.contains(r#"["fn", " other"]"#),
        "the edit must re-decorate in place: {log}"
    );
    assert!(
        !log.contains("create "),
        "re-decorating must not create nodes: {log}"
    );
}

/// Decorations arriving from a signal (async diagnostics) must reach the
/// decorated layer on their own, with the buffer untouched.
#[test]
fn decorations_from_a_signal_refresh_the_layer_on_their_own() {
    let h = editor_harness();
    let (src, diagnostics) = h.world.enter(|| {
        (signal(String::from("let x")), signal(Vec::<Decoration>::new()))
    });
    let _realized: Realized<u32> = h.mount(
        code_editor(src, move |next| src.set(next))
            .decorations(diagnostics.read_only())
            .into_element(),
    );
    h.clear_ops();

    h.world.enter(|| {
        diagnostics.set(vec![Decoration::underline(
            0..3,
            Underline::dotted().colored("#c00"),
        )])
    });
    h.flush();

    let log = h.ops().join("\n");
    assert!(
        log.contains("update_styled_text") && log.contains(r#"["let", " x"]"#),
        "late-arriving decorations must re-split the layer: {log}"
    );
}

/// Diagnostics that describe a buffer the user has already shortened
/// must clamp, not panic — an async producer is always a frame behind.
#[test]
fn regression_stale_decorations_against_a_shortened_buffer_do_not_panic() {
    let h = editor_harness();
    let (src, diagnostics) = h.world.enter(|| {
        (
            signal(String::from("fn main() {}")),
            signal(vec![Decoration::new(
                0..999,
                DecorationStyle::default().with_color("#f00"),
            )]),
        )
    });
    let _realized: Realized<u32> = h.mount(
        code_editor(src, move |next| src.set(next))
            .decorations(diagnostics.read_only())
            .into_element(),
    );
    h.clear_ops();

    h.world.enter(|| src.set(String::from("fn")));
    h.flush();

    let log = h.ops().join("\n");
    assert!(
        log.contains(r#"["fn"]"#),
        "the stale range must clamp to the live buffer: {log}"
    );
}

#[test]
fn author_style_lands_on_the_editors_outer_box() {
    let h = editor_harness();
    let src = h.world.enter(|| signal(String::new()));
    let mut author = StyleRules::default();
    author.background = Some(Tokenized::Literal(Color("#101010".into())));
    let _realized: Realized<u32> = h.mount(
        code_editor(src, move |next| src.set(next))
            .with_style(author)
            .into_element(),
    );

    // The outer box is node 0 — created before the stack, the <pre>,
    // the decorated layer and the editing layer.
    let log = h.ops();
    assert!(
        log.iter().any(|l| l.starts_with("apply_style n0 ")),
        "author style must reach the outer node: {log:?}"
    );
}

/// Code mode is the default: the editing layer is a non-wrapping
/// text_area and the `<pre>` is told nothing about wrapping (it keeps
/// `white-space: pre`).
#[test]
fn code_mode_is_the_default_and_nothing_wraps() {
    let h = editor_harness();
    let _mounted = mount_editor(&h, "fn main");
    let log = h.ops().join("\n");
    assert!(log.contains("text_area wrap=false"), "{log}");
    assert!(!log.contains("white-space"), "code mode must not re-wrap the <pre>: {log}");
}

/// Soft wrap must reach BOTH layers. The editing layer alone wrapping
/// (a wrapping textarea over a `white-space: pre` <pre>) paints every
/// glyph after the first break a row away from its caret — the drift
/// this primitive exists to prevent. The <pre> must carry the same three
/// declarations the web textarea's soft-wrap shape uses.
#[test]
fn soft_wrap_wraps_both_layers_with_the_same_rules() {
    let h = editor_harness();
    let src = h.world.enter(|| signal(String::from("IF {qty} > 100 THEN 1 ELSE 2 END")));
    let _realized: Realized<u32> = h.mount(
        code_editor(src, move |next| src.set(next))
            .soft_wrap(true)
            .into_element(),
    );
    let log = h.ops().join("\n");
    assert!(log.contains("text_area wrap=true"), "editing layer must wrap: {log}");
    let pre = log
        .lines()
        .find(|l| l.contains(r#"element "pre""#))
        .and_then(|l| l.split_whitespace().find(|w| w.starts_with('n')))
        .expect("a <pre> node")
        .to_string();
    for decl in [
        "white-space=pre-wrap",
        "overflow-wrap=break-word",
        "word-break=break-word",
    ] {
        assert!(
            log.contains(&format!("attach_html_style {pre} {decl}")),
            "the decorated <pre> ({pre}) must carry `{decl}`: {log}"
        );
    }
}

/// The editing layer states a zero border. In the soft-wrap shape the web
/// `<textarea>` is the prose one, which keeps its UA 1px frame unless
/// style says otherwise — and that frame shifts the editing layer's text
/// (and narrows its wrap width) against a borderless decorated layer.
#[test]
fn regression_soft_wrap_editing_layer_has_no_border_to_offset_its_text() {
    use std::cell::RefCell;
    use std::rc::Rc;
    let h = editor_harness();
    // Capture every style the handler applies or mints.
    let seen: Rc<RefCell<Vec<StyleRules>>> = Rc::default();
    {
        let seen = seen.clone();
        h.set_style_line(move |n, style| {
            seen.borrow_mut().push(style.clone());
            format!("apply_style n{n}")
        });
    }
    {
        let seen = seen.clone();
        h.set_mint_class(move |style| {
            seen.borrow_mut().push(style.clone());
            None
        });
    }
    let src = h.world.enter(|| signal(String::from("x")));
    let _realized: Realized<u32> = h.mount(
        code_editor(src, move |next| src.set(next))
            .soft_wrap(true)
            .into_element(),
    );
    let styles = seen.borrow();
    let editing = styles
        .iter()
        .find(|s| s.color == Some(Tokenized::Literal(Color("transparent".into()))))
        .expect("the editing layer's style (transparent glyphs)");
    for (side, w) in [
        ("top", &editing.border_top_width),
        ("right", &editing.border_right_width),
        ("bottom", &editing.border_bottom_width),
        ("left", &editing.border_left_width),
    ] {
        assert_eq!(w, &Some(Tokenized::Literal(0.0)), "border-{side} must be 0");
    }
}

/// Regression: the decorated layer's text carried no font of its own —
/// the metrics sat on its `<pre>`, which CSS passes down on web but a
/// native label never inherits. On iOS the drawn text fell back to the
/// system 17 pt face while the editing layer used the editor's, so the
/// caret drifted off the glyphs (LumiTask's add-task title, 2026-11-27).
#[test]
fn regression_the_decorated_text_carries_the_editor_font() {
    let h = editor_harness();
    h.set_style_line(|n, style| {
        let size = match &style.font_size {
            Some(Tokenized::Literal(runtime_shared::Length::Px(px))) => format!("{px}"),
            _ => "-".into(),
        };
        let family = match &style.font_family {
            Some(runtime_shared::FontFamily::System(f)) => f.clone(),
            _ => "-".into(),
        };
        format!("style n{n} size={size} family={family}")
    });
    let src = h.world.enter(|| signal(String::from("fn main")));
    let element = code_editor(src, move |next| src.set(next))
        .font("Menlo", 15.0)
        .into_element();
    let _mounted = h.mount(element);
    let log = h.ops().join("\n");
    let line = log.lines().find(|l| l.contains("styled_text")).expect("decorated layer mounted");
    let id = line.split_whitespace().find(|w| w.starts_with('n') && w[1..].parse::<u32>().is_ok()).expect(line);
    assert!(
        log.contains(&format!("style {id} size=15 family=Menlo")),
        "the decorated text node itself must carry the editor's font: {log}"
    );
}

/// The editing layer's node, from the create line in the op log.
fn text_area_node(h: &Harness) -> u32 {
    let log = h.ops();
    let line = log.iter().find(|l| l.contains("text_area wrap=")).expect("an editing layer");
    line.split_whitespace()
        .find_map(|w| w.strip_prefix('n').and_then(|n| n.parse().ok()))
        .expect("a node id")
}

/// The typeahead the selection API exists for, through `code_editor`:
/// the selection reports reach the author as byte ranges into the buffer,
/// and `replace_range` on the bound handle swaps the partly typed
/// reference for the picked one, through `on_change`, so the buffer
/// signal (and the decorated layer that reads it) follows.
#[test]
fn a_typeahead_replaces_the_partial_reference_through_the_bound_handle() {
    use runtime_shared::primitives::text_area::TextAreaHandle;
    use std::cell::RefCell;
    use std::ops::Range;
    use std::rc::Rc;

    let h = editor_harness();
    let src = h.world.enter(|| signal(String::from("é * ")));
    let handle: Rc<RefCell<Option<TextAreaHandle>>> = Rc::default();
    let seen: Rc<RefCell<Vec<Range<usize>>>> = Rc::default();
    let (fill, s) = (handle.clone(), seen.clone());
    let element = code_editor(src, move |next| src.set(next))
        .on_selection_change(move |r| s.borrow_mut().push(r))
        .on_handle(move |hd| *fill.borrow_mut() = Some(hd))
        .into_element();
    let _mounted = h.mount(element);
    let node = text_area_node(&h);

    host_mock::type_into_text_area(node, "{dens");
    h.flush();
    assert_eq!(h.world.enter(|| src.get()), "é * {dens");
    let caret = "é * {dens".len();
    assert_eq!(seen.borrow().last(), Some(&(caret..caret)), "a byte range, past the 2-byte é");

    let handle = handle.borrow().clone().expect("bound");
    let open = handle.value()[..caret].rfind('{').unwrap();
    handle.replace_range(open..caret, "{project.rock_density}");
    h.flush();
    let done = "é * {project.rock_density}";
    assert_eq!(h.world.enter(|| src.get()), done);
    assert_eq!(handle.selection(), Some(done.len()..done.len()));
    assert!(handle.caret_anchor().rect().is_some(), "the caret is measurable");
}

// ---------------------------------------------------------------------------
// A native host's text takes the theme's colour and font
// ---------------------------------------------------------------------------

/// A harness that answers as iOS and Android do (no defaults of its own) and
/// records each node's last applied colour and font.
fn native_harness() -> (Harness, Rc<RefCell<BTreeMap<u32, String>>>) {
    let h = Harness::with_registry(|r| codeblock::register(r));
    h.theme_unstyled_text();
    let applied: Rc<RefCell<BTreeMap<u32, String>>> = Rc::default();
    let sink = applied.clone();
    h.set_style_line(move |n, rules| {
        let color = match &rules.color {
            Some(Tokenized::Token { name, .. }) => name.to_string(),
            Some(Tokenized::Literal(c)) => c.0.clone(),
            None => "-".into(),
        };
        let font = match &rules.font_family {
            Some(FontFamily::System(name)) => name.to_string(),
            Some(_) => "typeface".into(),
            None => "-".into(),
        };
        sink.borrow_mut().insert(n, format!("color={color} font={font}"));
        format!("style n{n}")
    });
    (h, applied)
}

fn set_font(h: &Harness, name: &'static str) {
    h.world.enter(|| set_default_text_font(Some(FontFamily::System(name.into()))));
    h.flush();
}

/// #4291: the SDK styled its text on the backend, past the vocabulary's
/// theme fill, so a native code block's spans kept the toolkit's font.
#[test]
fn regression_codeblock_native_text_skips_theme_color_and_font() {
    let (h, applied) = native_harness();
    set_font(&h, "Brand");
    let _r = h.mount(code_block(spans()).into_element());
    let texts = |applied: &BTreeMap<u32, String>| applied.values().cloned().collect::<Vec<_>>();
    assert_eq!(texts(&applied.borrow()), ["color=#888 font=Brand", "color=#0a0 font=Brand"]);

    set_font(&h, "Other");
    assert_eq!(texts(&applied.borrow()), ["color=#888 font=Other", "color=#0a0 font=Other"], "a theme swap");
}

/// #4291, the editor's drawn layer: it names its own colour and font (the
/// editor's metrics), which are kept, and it follows the OS text size as the
/// editing layer over it does.
#[test]
fn regression_code_editor_native_decorated_text_skips_the_text_size() {
    ts::reset_text_scale_for_tests();
    let (h, _) = native_harness();
    let sizes: Rc<RefCell<BTreeMap<u32, f32>>> = Rc::default();
    let sink = sizes.clone();
    h.set_style_line(move |n, rules| {
        if let Some(Tokenized::Literal(Length::Px(size))) = &rules.font_size {
            sink.borrow_mut().insert(n, *size);
        }
        format!("style n{n}")
    });
    let value: Signal<String> = h.world.enter(|| signal("let x".to_string()));
    let _r = h.mount(code_editor(value, move |next| value.set(next)).into_element());
    h.flush();
    ts::report_text_scale(TextScaler::linear(2.0));
    h.flush();
    // The `<pre>` box draws no text; the drawn text node and the text area
    // over it must be at one size.
    let drawn: Vec<f32> = sizes.borrow().values().copied().filter(|s| *s > 13.0).collect();
    assert_eq!(drawn.len(), 2, "{:?}", sizes.borrow());
    assert_eq!(drawn[0], drawn[1]);
    ts::reset_text_scale_for_tests();
}

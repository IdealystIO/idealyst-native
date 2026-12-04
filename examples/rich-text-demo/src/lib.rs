//! A formula editor whose variable references are chips.
//!
//! The formula is stored with stable slugs (`{heading.drift_width}`); every
//! reference the editor knows shows as a chip reading its label, and an
//! unknown one as a red chip. Typing `{` opens a picker at the caret,
//! filtered by what follows; Enter or a click puts the whole reference in.
//! Pressing a chip names the reference it stands for. Cmd/Ctrl+Z and the
//! Undo and Redo buttons step through the editor's own history.
//!
//! Below it, a notes editor in Markdown mode with a toolbar of its own:
//! the stored text is Markdown, shown as its formatting.

use std::ops::Range;

use rich_text::{rich_text_editor, Block, ChipStyle, Formatting, History, InlineObject, Mark, TextAreaHandle};
use runtime_core::{
    signal, stylesheet, ui, AnchorTarget, Color, FlexDirection, BackdropMode, ElementAlign, ElementSide, Element, KeyEvent, KeyOutcome,
    Ref, Signal,
};

const VARIABLES: [(&str, &str); 5] = [
    ("adv", "Advance"),
    ("qty", "Quantity"),
    ("heading.drift_width", "Heading › Drift width"),
    ("project.rock_density", "Project › Rock density"),
    ("invoice.consignee.email", "Invoice › Consignee › Email"),
];

stylesheet! {
    pub Screen<()> {
        base(_t) {
            flex_grow: 1.0,
            padding: 24.0,
            gap: 12.0,
        }
    }
}

stylesheet! {
    pub Editor<()> {
        base(_t) {
            padding: 10.0,
            border_width: 1.0,
            border_color: Color("#c7c7cc".into()),
            border_radius: 8.0,
            font_size: 15.0,
        }
    }
}

stylesheet! {
    pub Picker<()> {
        base(_t) {
            background: Color("#ffffff".into()),
            border_width: 1.0,
            border_color: Color("#d1d1d6".into()),
            border_radius: 8.0,
            padding: 4.0,
            min_width: 220.0,
        }
    }
}


stylesheet! {
    pub Buttons<()> {
        base(_t) {
            flex_direction: FlexDirection::Row,
            // The notes toolbar is wider than a phone: it wraps rather than
            // squeezing its buttons.
            flex_wrap: runtime_core::FlexWrap::Wrap,
            gap: 8.0,
        }
    }
}

/// A toolbar button that runs `f` on the notes editor's formatting and
/// reads as pressed while `on` holds for the selection.
fn tool(label: &'static str, fmt: Ref<Formatting>, on: fn(&rich_text::Format) -> bool, f: fn(&Formatting)) -> Element {
    ui! {
        button(
            label = move || if fmt.get().is_some_and(|x| on(&x.format())) { format!("[{label}]") } else { label.to_owned() },
            on_click = move || { if let Some(x) = fmt.get() { f(&x) } },
        )
    }
}

/// The Markdown notes editor and its toolbar.
fn notes() -> Element {
    let notes = signal(String::from(
        "# Site visit\n\nThe **north heading** needs _another_ look before Friday.\n\n- [x] Check the rock bolts\n- [ ] Measure the ~~old~~ new drift\n  - width\n  - height\n\n> Bring the [survey notes](https://example.com/survey).\n\n1. Load\n2. Haul",
    ));
    let fmt: Ref<Formatting> = Ref::new();
    let editor = rich_text_editor(notes, move |v| notes.set(v))
        .markdown()
        .bind_formatting(fmt)
        .on_link_request(move |current| {
            // A real app opens its link dialog here.
            let url = if current.is_some() { None } else { Some("https://example.com") };
            if let Some(f) = fmt.get() {
                f.link(url);
            }
        })
        .placeholder("Notes")
        .min_rows(6)
        .max_rows(20)
        .with_style(Editor());
    let editor: Element = editor.into();
    ui! {
        view(style = Screen()) {
            text { "Notes, stored as Markdown. Cmd/Ctrl+B, I, Shift+X, E format; Cmd/Ctrl+K links; Enter continues a list; Tab indents; a box ticks when pressed." }
            view(style = Buttons()) {
                tool("B", fmt, |f| f.bold, |x| x.toggle(Mark::Bold))
                tool("I", fmt, |f| f.italic, |x| x.toggle(Mark::Italic))
                tool("S", fmt, |f| f.strike, |x| x.toggle(Mark::Strike))
                tool("Code", fmt, |f| f.code, |x| x.toggle(Mark::Code))
                tool("H1", fmt, |f| f.block == Block::Heading(1), |x| x.set_block(Block::Heading(1)))
                tool("H2", fmt, |f| f.block == Block::Heading(2), |x| x.set_block(Block::Heading(2)))
                tool("List", fmt, |f| f.block == Block::Bullet, |x| x.set_block(Block::Bullet))
                tool("1.", fmt, |f| f.block == Block::Numbered, |x| x.set_block(Block::Numbered))
                tool("Task", fmt, |f| matches!(f.block, Block::Task { .. }), |x| x.set_block(Block::Task { checked: false }))
                tool("Quote", fmt, |f| f.quoted, |x| x.toggle_quote())
                tool("Block", fmt, |f| f.block == Block::Code, |x| x.set_block(Block::Code))
                tool("Link", fmt, |f| f.link.is_some(), |x| x.link(if x.format().link.is_some() { None } else { Some("https://example.com") }))
                tool("Indent", fmt, |_| false, |x| x.indent())
                tool("Outdent", fmt, |_| false, |x| x.outdent())
            }
            editor
            text { move || format!("Stored:\n{}", notes.get()) }
        }
    }
}

/// Every `{…}` is a reference: a known slug is a blue chip with its label,
/// anything else a red one.
fn references(text: &str) -> Vec<InlineObject> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(open) = text[from..].find('{') {
        let open = from + open;
        let Some(close) = text[open..].find('}') else { break };
        let close = open + close + 1;
        let slug = &text[open + 1..close - 1];
        let object = match VARIABLES.iter().find(|(s, _)| *s == slug) {
            Some((_, label)) => {
                InlineObject::new(open..close, *label).style(ChipStyle::default().background("#dbeafe").color("#1e40af"))
            }
            None => InlineObject::new(open..close, format!("Unknown: {slug}"))
                .style(ChipStyle::default().background("#fee2e2").color("#991b1b")),
        };
        out.push(object);
        from = close;
    }
    out
}

/// The unclosed `{` before the caret and what follows it, if the caret is
/// in the middle of typing a reference.
fn partial_reference(text: &str, caret: usize) -> Option<(usize, String)> {
    let before = text.get(..caret)?;
    let open = before.rfind('{')?;
    let typed = &before[open + 1..];
    (!typed.contains('}') && !typed.contains(char::is_whitespace)).then(|| (open, typed.to_owned()))
}

fn row_text(label: &str, slug: &str) -> String {
    format!("{label}  ·  {{{slug}}}")
}

fn matches(typed: &str) -> Vec<(&'static str, &'static str)> {
    VARIABLES.iter().copied().filter(|(slug, label)| slug.contains(typed) || label.to_lowercase().contains(&typed.to_lowercase())).collect()
}

/// Replace the partial reference `open..caret` with `{slug}`.
fn pick(editor: Ref<TextAreaHandle>, query: Signal<Option<(usize, String)>>, slug: &str) {
    let Some(h) = editor.get() else { return };
    let Some((open, _)) = query.get() else { return };
    let caret = h.selection().map_or(open, |r| r.end);
    h.replace_range(open..caret, &format!("{{{slug}}}"));
    query.set(None);
}

fn formula_editor() -> Element {
    let formula = signal(String::from("ROUND({adv} * {heading.drift_width}, 2)"));
    let query: Signal<Option<(usize, String)>> = signal(None);
    let pressed: Signal<Option<Range<usize>>> = signal(None);
    let editor: Ref<TextAreaHandle> = Ref::new();
    let history: Ref<History> = Ref::new();

    let on_selection = move |caret: Range<usize>| {
        let next = if caret.start == caret.end { formula.with(|f| partial_reference(f, caret.end)) } else { None };
        if query.get() != next {
            query.set(next);
        }
    };
    let on_key = move |ev: &KeyEvent| {
        if query.get().is_none() {
            return KeyOutcome::Default;
        }
        match ev.key.as_str() {
            "Enter" | "Tab" => {
                let typed = query.get().map(|q| q.1).unwrap_or_default();
                if let Some((slug, _)) = matches(&typed).first() {
                    pick(editor, query, slug);
                }
                KeyOutcome::PreventDefault
            }
            "Escape" => {
                query.set(None);
                KeyOutcome::PreventDefault
            }
            _ => KeyOutcome::Default,
        }
    };
    let editor_element = rich_text_editor(formula, move |v| formula.set(v))
        .objects(references)
        .on_selection_change(on_selection)
        .on_key_down(on_key)
        .on_object_press(move |r| pressed.set(Some(r)))
        .placeholder("Type a formula; { starts a reference")
        .min_rows(3)
        .with_style(Editor())
        .bind(editor)
        .bind_history(history);
    let editor_element: Element = editor_element.into();
    let caret = AnchorTarget::from_fn(move || editor.get().and_then(|h| h.caret_rect()));

    ui! {
        view(style = Screen()) {
            text { "Type { to insert a reference. Each reference is one chip: arrow keys step over it, Backspace removes it whole, and a copy keeps the slugs." }
            editor_element
            view(style = Buttons()) {
                button(
                    label = "Undo",
                    on_click = move || { history.get().map(|h| h.undo()); },
                    disabled = move || !history.get().is_some_and(|h| h.can_undo()),
                )
                button(
                    label = "Redo",
                    on_click = move || { history.get().map(|h| h.redo()); },
                    disabled = move || !history.get().is_some_and(|h| h.can_redo()),
                )
            }
            text { move || format!("Stored: {}", formula.get()) }
            text {
                move || match pressed.get() {
                    Some(r) => format!("Pressed: {}", formula.with(|f| f.get(r).unwrap_or("").to_owned())),
                    None => "Press a chip to see what it stands for.".to_owned(),
                }
            }
            if let Some((_, typed)) = query.get() {
                anchored_overlay(
                    target = caret.clone(),
                    side = ElementSide::Below,
                    align = ElementAlign::Start,
                    offset = 4.0,
                    backdrop = BackdropMode::None,
                ) {
                    view(style = Picker()) {
                        for (slug, label) in matches(&typed) {
                            button(label = row_text(label, slug), on_click = move || pick(editor, query, slug))
                        }
                    }
                }
            }
        }
    }
}

/// The Android wrapper's entry (see `examples/README.md`).
pub fn scene_app() -> Element {
    app()
}

/// Both editors, one above the other.
pub fn app() -> Element {
    let formula = formula_editor();
    let notes = notes();
    ui! {
        scroll_view {
            formula
            notes
        }
    }
}

/// Registers the rich text editor's handler.
pub fn register_scene_extensions<H>(registry: &mut runtime_scene::Registry<H>)
where
    H: runtime_vocabulary::caps::TextInputOps + runtime_vocabulary::style_attach::StyleServices + 'static,
{
    rich_text::register(registry);
}

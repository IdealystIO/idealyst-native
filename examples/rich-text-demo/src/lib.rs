//! A formula editor whose variable references are chips.
//!
//! The formula is stored with stable slugs (`{heading.drift_width}`); every
//! reference the editor knows shows as a chip reading its label, and an
//! unknown one as a red chip. Typing `{` opens a picker at the caret,
//! filtered by what follows; Enter or a click puts the whole reference in.
//! Pressing a chip names the reference it stands for. Cmd/Ctrl+Z and the
//! Undo and Redo buttons step through the editor's own history.

use std::ops::Range;

use rich_text::{rich_text_editor, ChipStyle, History, InlineObject, TextAreaHandle};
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
            gap: 8.0,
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

pub fn app() -> Element {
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

/// Registers the rich text editor's handler.
pub fn register_scene_extensions<H>(registry: &mut runtime_scene::Registry<H>)
where
    H: runtime_vocabulary::caps::TextInputOps + runtime_vocabulary::style_attach::StyleServices + 'static,
{
    rich_text::register(registry);
}

//! Highlighted Rust for the site's code samples, drawn by the `codeblock`
//! SDK (one `<pre>` with colored runs on the web, one native text node
//! elsewhere).

use icons_lucide::{CHECK, COPY};
use idealyst::{
    after_ms_scoped, component, icon, on_defer, pressable, signal, spawn_then, ui, Color, Element,
    IntoElement, IntoStyleProp, Memo,
};

use crate::styles::{
    CodeFrame, CodeLine, CodeText, Command, CopyButton as CopyButtonStyle, CopyGlyph, CopyInline,
    ACCENT, CODE_INK,
};

/// Colors for each kind of token, tuned for the dark code panel.
mod palette {
    pub const INK: &str = "#D8D9D3";
    pub const KEYWORD: &str = "#EFDD74";
    pub const STRING: &str = "#A8D8A0";
    pub const MACRO: &str = "#8DB8F2";
    pub const TYPE: &str = "#F2B37A";
    pub const NUMBER: &str = "#F2B37A";
    pub const ATTRIBUTE: &str = "#9A9B95";
    pub const COMMENT: &str = "#7D7E78";
    pub const ELEMENT: &str = "#F2879B";
}

const KEYWORDS: &[&str] = &[
    "as", "async", "await", "const", "crate", "else", "enum", "false", "fn", "for", "if", "impl",
    "in", "let", "loop", "match", "mod", "move", "mut", "pub", "ref", "return", "self", "Self",
    "static", "struct", "super", "trait", "true", "type", "use", "where", "while",
];

/// The `ui!` primitives. A name from this list followed by `(` or `{` is an
/// element and gets its own color.
const ELEMENTS: &[&str] = &[
    "view", "text", "button", "image", "icon", "text_input", "scroll_view", "slider", "toggle",
    "link", "overlay", "anchored_overlay", "presence", "activity_indicator", "flat_list", "when",
    "graphics", "pressable",
];

/// Split Rust source into `(text, color)` runs. A lexer, not a parser:
/// it knows comments, attributes, strings, numbers, keywords, macro
/// calls (`name!`), `ui!` elements and types (a capitalised name), and leaves the rest
/// in the default ink. Enough for short samples to read well.
pub fn highlight(src: &str) -> Vec<(String, Color)> {
    let chars: Vec<char> = src.chars().collect();
    let mut runs: Vec<(String, &'static str)> = Vec::new();
    let mut push = |text: String, color: &'static str| match runs.last_mut() {
        Some((last, c)) if *c == color => last.push_str(&text),
        _ => runs.push((text, color)),
    };
    let take = |from: usize, to: usize| chars[from..to].iter().collect::<String>();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let start = i;
        if c == '/' && chars.get(i + 1) == Some(&'/') {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            push(take(start, i), palette::COMMENT);
        } else if c == '#' && chars.get(i + 1) == Some(&'[') {
            while i < chars.len() && chars[i] != ']' {
                i += 1;
            }
            i = (i + 1).min(chars.len());
            push(take(start, i), palette::ATTRIBUTE);
        } else if c == '"' {
            i += 1;
            while i < chars.len() && chars[i] != '"' {
                i += if chars[i] == '\\' { 2 } else { 1 };
            }
            i = (i + 1).min(chars.len());
            push(take(start, i), palette::STRING);
        } else if c.is_ascii_digit() {
            while i < chars.len() && (chars[i].is_ascii_alphanumeric() || chars[i] == '_' || chars[i] == '.') {
                i += 1;
            }
            push(take(start, i), palette::NUMBER);
        } else if c.is_alphabetic() || c == '_' {
            while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
            let word = take(start, i);
            let color = if chars.get(i) == Some(&'!') {
                i += 1;
                palette::MACRO
            } else if KEYWORDS.contains(&word.as_str()) {
                palette::KEYWORD
            } else if ELEMENTS.contains(&word.as_str()) && opens_element(&chars[i..]) {
                palette::ELEMENT
            } else if word.starts_with(|ch: char| ch.is_uppercase()) {
                palette::TYPE
            } else {
                palette::INK
            };
            push(take(start, i), color);
        } else {
            i += 1;
            push(c.to_string(), palette::INK);
        }
    }
    runs.into_iter().map(|(text, color)| (text, Color(color.into()))).collect()
}

/// Whether the text after a name opens an element: `(` or `{`, past spaces.
fn opens_element(rest: &[char]) -> bool {
    matches!(rest.iter().find(|ch| **ch != ' '), Some('(') | Some('{'))
}

/// The language a sample is highlighted as.
#[derive(Clone, Copy, Default, PartialEq)]
pub enum Lang {
    #[default]
    Rust,
    /// Shell commands: `#` comments, the command word, `-` flags.
    Shell,
}

/// Split shell commands into `(text, color)` runs: a line starting with
/// `#` is a comment, a line's first word is the command, and words
/// starting with `-` are flags.
pub fn highlight_shell(src: &str) -> Vec<(String, Color)> {
    let mut runs: Vec<(String, &'static str)> = Vec::new();
    let mut push = |text: &str, color: &'static str| match runs.last_mut() {
        Some((last, c)) if *c == color => last.push_str(text),
        _ => runs.push((text.to_string(), color)),
    };
    for (n, line) in src.split('\n').enumerate() {
        if n > 0 {
            push("\n", palette::INK);
        }
        if line.trim_start().starts_with('#') {
            push(line, palette::COMMENT);
            continue;
        }
        let mut first = true;
        for (i, word) in line.split(' ').enumerate() {
            if i > 0 {
                push(" ", palette::INK);
            }
            let color = if word.is_empty() {
                palette::INK
            } else if first {
                first = false;
                palette::KEYWORD
            } else if word.starts_with('-') {
                palette::TYPE
            } else {
                palette::INK
            };
            push(word, color);
        }
    }
    runs.into_iter().map(|(text, color)| (text, Color(color.into()))).collect()
}

/// A highlighted, read-only code sample on a dark panel. Long lines
/// scroll sideways. With `copyable`, a button at the bottom right copies
/// the whole sample.
#[component]
pub fn CodeSample(
    #[prop(static)] source: &'static str,
    #[prop(static)] lang: Lang,
    #[prop(static)] copyable: bool,
) -> Element {
    let runs = match lang {
        Lang::Rust => highlight(source),
        Lang::Shell => highlight_shell(source),
    };
    let block: Element = codeblock::code_block(runs).with_style(CodeText()).into_element();
    // The web code block is a plain `<pre>` that does not scroll by itself
    // (the native code blocks do), so the sample sits in a horizontal
    // scroll view. Tracked as an SDK fix in LumiTask #2869.
    ui! {
        view(style = CodeFrame()) {
            scroll_view(horizontal = true) {
                { block }
            }
            if copyable {
                CopyButton(source = source)
            }
        }
    }
}

/// A bare, outlined icon button floating at the sample's bottom right.
#[component]
fn CopyButton(#[prop(static)] source: &'static str) -> Element {
    copy_button(move || source.to_string(), CopyButtonStyle())
}

/// A one-line command in a code panel. With `copyable`, a copy button
/// sits at the end of the line.
#[component]
pub fn CommandLine(#[prop(static)] cmd: &'static str, #[prop(static)] copyable: bool) -> Element {
    ui! {
        view(style = Command()) {
            text(style = CodeLine()) { cmd }
            if copyable {
                { copy_button(move || cmd.to_string(), CopyInline()) }
            }
        }
    }
}

/// A one-line command that changes with the page's state, such as the
/// web delivery mode picked. The copy button copies the current one.
#[component]
pub fn LiveCommandLine(#[prop(required)] cmd: Memo<&'static str>) -> Element {
    ui! {
        view(style = Command()) {
            text(style = CodeLine()) { move || cmd.get().to_string() }
            { copy_button(move || cmd.get().to_string(), CopyInline()) }
        }
    }
}

/// An outlined icon button that copies `source()` to the clipboard and
/// shows a check for a moment. Built inside a component, whose scope owns
/// the reset timer.
fn copy_button(source: impl Fn() -> String + 'static, style: impl IntoStyleProp) -> Element {
    let copied = signal(false);
    // The reset timer starts from this effect, in the component's scope:
    // one started inside the clipboard task's callback would have no
    // scope to belong to and never fire.
    on_defer(copied, move |now: &bool, _| {
        if *now {
            after_ms_scoped(COPIED_MS, move || copied.set(false));
        }
    });
    let glyph = ui! {
        if copied.get() {
            { icon(CHECK).color(|| Color(ACCENT.into())).with_style(CopyGlyph()) }
        } else {
            { icon(COPY).color(|| Color(CODE_INK.into())).with_style(CopyGlyph()) }
        }
    };
    let button: Element = pressable(vec![glyph], move || {
        let text = source();
        spawn_then(async move { clipboard::set_text(&text).await }, move |result| {
            if result.is_ok() {
                copied.set(true);
            }
        });
    })
    .a11y_label("Copy")
    .with_style(style)
    .into_element();
    button
}

/// How long the button says "Copied".
const COPIED_MS: i32 = 1600;

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(src: &str) -> Vec<(String, String)> {
        highlight(src).into_iter().map(|(t, c)| (t, c.0.to_string())).collect()
    }

    #[test]
    fn colors_each_kind_of_token() {
        let runs = kinds("#[component]\nlet x = ui! { Foo(\"hi\", 1) } // done");
        let color_of = |needle: &str| {
            runs.iter()
                .find(|(t, _)| t.contains(needle))
                .map(|(_, c)| c.clone())
                .unwrap_or_else(|| panic!("{needle} in {runs:?}"))
        };
        assert_eq!(color_of("#[component]"), palette::ATTRIBUTE);
        assert_eq!(color_of("let"), palette::KEYWORD);
        assert_eq!(color_of("ui!"), palette::MACRO);
        assert_eq!(color_of("Foo"), palette::TYPE);
        assert_eq!(color_of("\"hi\""), palette::STRING);
        assert_eq!(color_of("1"), palette::NUMBER);
        assert_eq!(color_of("// done"), palette::COMMENT);
    }

    #[test]
    fn colors_ui_elements_but_not_plain_names() {
        let runs = kinds("ui! { view(style = S()) { text { \"view\" } } }\nlet text = 1;");
        let elements: Vec<&str> = runs
            .iter()
            .filter(|(_, c)| c == palette::ELEMENT)
            .map(|(t, _)| t.as_str())
            .collect();
        // The `view` and `text` elements; not the "view" string, nor the
        // variable in `let text = 1`.
        assert_eq!(elements, ["view", "text"]);
    }

    #[test]
    fn shell_colors_comments_commands_and_flags() {
        let src = "# Install\ncargo install idealyst-cli --locked\n\nidealyst dev --web";
        let runs: Vec<(String, String)> =
            highlight_shell(src).into_iter().map(|(t, c)| (t, c.0.to_string())).collect();
        let color_of = |needle: &str| {
            runs.iter()
                .find(|(t, _)| t == needle)
                .map(|(_, c)| c.clone())
                .unwrap_or_else(|| panic!("{needle} in {runs:?}"))
        };
        assert_eq!(color_of("# Install"), palette::COMMENT);
        assert_eq!(color_of("cargo"), palette::KEYWORD);
        assert_eq!(color_of("idealyst"), palette::KEYWORD);
        assert_eq!(color_of("--locked"), palette::TYPE);
        assert_eq!(color_of("--web"), palette::TYPE);
        let joined: String = highlight_shell(src).into_iter().map(|(t, _)| t).collect();
        assert_eq!(joined, src);
    }

    #[test]
    fn keeps_every_character() {
        let src = "fn a() {\n    \"x\\\"y\" // é\n}";
        let joined: String = highlight(src).into_iter().map(|(t, _)| t).collect();
        assert_eq!(joined, src);
    }
}

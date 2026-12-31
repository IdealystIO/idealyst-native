//! What both panels draw with: a coloured line, its spacing kept, and the
//! layout pieces around it. [`crate::view`] and [`crate::panel`] re-export
//! the public ones.

use crate::panel::RowLayout;
use crate::brand;
use runtime_core::{component, stylesheet, ui, Element, FlexDirection, Length, ReadSignal};

/// How a line is coloured.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Tone {
    /// Secondary text: idle rows, times, section titles, the footer.
    Muted,
    /// Plain text.
    Normal,
    /// Something is in progress.
    Busy,
    /// Something landed.
    Ok,
    /// Something failed.
    Error,
}

impl Default for Tone {
    fn default() -> Self {
        Tone::Normal
    }
}

/// One line and its colour.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct Line {
    pub text: String,
    pub tone: Tone,
    /// Unique within its block, and changes whenever the line does: the
    /// panel's keyed lists rebuild exactly the lines that changed.
    pub key: String,
}

impl Line {
    pub(crate) fn new(text: impl Into<String>, tone: Tone) -> Self {
        Self { text: text.into(), tone, key: String::new() }
    }
}

/// Number each line's key by position and content.
pub(crate) fn keyed(lines: Vec<Line>) -> Vec<Line> {
    lines
        .into_iter()
        .enumerate()
        .map(|(i, mut l)| {
            l.key = format!("{i}\u{1f}{:?}\u{1f}{}", l.tone, l.text);
            l
        })
        .collect()
}

/// Braille spinner: one glyph per frame, no motion beyond that.
pub(crate) const SPINNER: [char; 10] = ['⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧', '⠇', '⠏'];

pub(crate) fn pad(s: &str, w: usize) -> String {
    let n = s.chars().count();
    if n >= w { s.to_string() } else { format!("{s}{}", " ".repeat(w - n)) }
}

/// At most `w` characters, the last one an ellipsis when cut.
pub fn truncate(s: &str, w: usize) -> String {
    let n = s.chars().count();
    if n <= w {
        return s.to_string();
    }
    if w == 0 {
        return String::new();
    }
    let mut out: String = s.chars().take(w - 1).collect();
    out.push('…');
    out
}

stylesheet! {
    pub Frame<()> {
        base(_t) {
            flex_direction: FlexDirection::Column,
            width: Length::pct(100.0),
            height: Length::pct(100.0),
        }
    }
}

// Takes the height the blocks leave, so the footer sits on the last row.
stylesheet! {
    pub Fill<()> {
        base(_t) {
            flex_grow: 1.0,
        }
    }
}

// A word, in its colour, `margin_left` cells after the previous one.
stylesheet! {
    pub Ink<()> {
        base(_t) {}
        variant tone {
            #[default]
            normal(_t) {}
            muted(_t) {
                color: brand::muted(),
            }
            busy(_t) {
                color: brand::busy(),
            }
            ok(_t) {
                color: brand::ok(),
            }
            error(_t) {
                color: brand::error(),
            }
        }
        override margin_left: f32
    }
}

pub(crate) fn ink(tone: Tone) -> InkTone {
    match tone {
        Tone::Normal => InkTone::Normal,
        Tone::Muted => InkTone::Muted,
        Tone::Busy => InkTone::Busy,
        Tone::Ok => InkTone::Ok,
        Tone::Error => InkTone::Error,
    }
}

/// Split a line into its words, each with the number of spaces before it.
///
/// The terminal's `text` primitive wraps on whitespace and collapses runs
/// of it (as a browser does), so a line whose spacing means something —
/// columns, indentation, the caret under a rustc error — cannot carry its
/// spaces as characters. It carries them as layout instead: one text per
/// word, `margin_left` cells after the last. The grid then has every
/// character exactly where the string had it.
pub fn words(line: &str) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    let mut gap = 0;
    let mut word = String::new();
    for c in line.chars() {
        if c == ' ' {
            if !word.is_empty() {
                out.push((gap, std::mem::take(&mut word)));
                gap = 0;
            }
            gap += 1;
        } else {
            word.push(c);
        }
    }
    if !word.is_empty() {
        out.push((gap, word));
    }
    out
}

/// A block of lines, each kept while it says the same thing.
#[component]
pub fn Lines(lines: ReadSignal<Vec<Line>>) -> Element {
    ui! {
        for line in lines, key = line.key.clone() {
            Words(line = line.clone())
        }
    }
}

/// One line in its colour, its spacing kept (see [`words`]). A blank line
/// still takes its row.
#[component]
pub fn Words(line: Line) -> Element {
    let line = line.get();
    let tone = ink(line.tone);
    let words = words(&line.text);
    if words.is_empty() {
        return ui! { text { " " } };
    }
    ui! {
        view(style = RowLayout()) {
            for (gap, word) in words {
                text(style = Ink().tone(tone).margin_left(gap as f32)) { word }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{truncate, words};

    #[test]
    fn truncation_keeps_the_width_and_marks_the_cut() {
        assert_eq!(truncate("abcdef", 4), "abc…");
        assert_eq!(truncate("abc", 4), "abc");
        assert_eq!(truncate("⠋ building", 3), "⠋ …");
    }

    #[test]
    fn words_keep_every_gap() {
        assert_eq!(
            words("  a  bc d"),
            vec![(2, "a".to_string()), (2, "bc".to_string()), (1, "d".to_string())]
        );
        assert_eq!(words("   |      ^^^"), vec![(3, "|".to_string()), (6, "^^^".to_string())]);
        assert!(words("   ").is_empty());
    }
}

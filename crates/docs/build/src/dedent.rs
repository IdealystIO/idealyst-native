//! Prose is written indented, like the page around it. This takes that
//! indentation off, so the markdown means the same at any depth. Shared by the
//! kit, which draws the prose, and `docs-build`, which checks it.

/// `text` without the indentation all its lines share. The first line is left
/// out of the count: it follows the opening quote. Every line stays a line, so
/// a line number in the result is one in the source.
pub fn dedent(text: &str) -> String {
    let indent = text
        .lines()
        .skip(1)
        .filter(|l| !l.trim().is_empty())
        .map(|l| l.len() - l.trim_start().len())
        .min()
        .unwrap_or(0);
    let lines = text.lines().enumerate();
    lines.map(|(i, l)| if i == 0 { l.trim_start() } else { l.get(indent..).unwrap_or("") }).collect::<Vec<_>>().join("\n")
}

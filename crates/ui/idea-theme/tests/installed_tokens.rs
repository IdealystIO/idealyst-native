//! Every token the stock themes install keeps its name and its value.
//!
//! `installed_tokens/{light,dark}.txt` list each token
//! `IdeaThemeRef::tokens()` gives for the stock light and dark themes, one
//! `name value` line each, with the value exactly as installed. The test
//! fails when a listed token disappears or its value changes, so a change
//! that only ADDS tokens (the palette aliases of the intents, registered
//! tones' group tokens) is proven to leave every existing colour alone:
//! idea-theme is used by every idea-ui app, and none of them may change
//! look as a side effect.
//!
//! A deliberate retint updates the lists: run with
//! `IDEA_THEME_BLESS_TOKENS=1` and review the diff.

use idea_theme::{dark_theme, light_theme, IdeaThemeDefaults, IdeaThemeRef, ThemeTokens, TokenValue};

fn render(value: &TokenValue) -> String {
    match value {
        TokenValue::Color(c) => format!("color {}", c.0),
        TokenValue::Length(l) => format!("length {l:?}"),
        TokenValue::Number(n) => format!("number {n}"),
    }
}

fn lines(theme: IdeaThemeDefaults) -> Vec<(String, String)> {
    IdeaThemeRef::new(theme).tokens().iter().map(|e| (e.name.to_string(), render(&e.value))).collect()
}

fn check(mode: &str, theme: IdeaThemeDefaults) {
    let path = format!("{}/tests/installed_tokens/{mode}.txt", env!("CARGO_MANIFEST_DIR"));
    let now = lines(theme);
    if std::env::var_os("IDEA_THEME_BLESS_TOKENS").is_some() {
        let mut text: String = now.iter().map(|(n, v)| format!("{n} {v}\n")).collect();
        if text.is_empty() {
            text.push('\n');
        }
        std::fs::write(&path, text).expect("write the token list");
        return;
    }
    let pinned = std::fs::read_to_string(&path).expect("the pinned token list");
    let mut failures = Vec::new();
    for line in pinned.lines().filter(|l| !l.is_empty()) {
        let (name, value) = line.split_once(' ').expect("`name value`");
        match now.iter().find(|(n, _)| n == name) {
            None => failures.push(format!("{name}: no longer installed")),
            Some((_, v)) if v != value => failures.push(format!("{name}: {value} → {v}")),
            Some(_) => {}
        }
    }
    assert!(failures.is_empty(), "{mode}: installed tokens changed:\n{}", failures.join("\n"));
}

#[test]
fn every_light_token_keeps_its_value() {
    check("light", light_theme());
}

#[test]
fn every_dark_token_keeps_its_value() {
    check("dark", dark_theme());
}

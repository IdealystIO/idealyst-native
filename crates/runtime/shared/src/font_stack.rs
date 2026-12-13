//! One parser for CSS-style font-family stacks, shared by every backend.
//!
//! A `font_family` of `"ui-monospace, \"SF Mono\", Menlo, monospace"` is a
//! list: each backend walks it in order, maps the generic keywords to its
//! toolkit's own faces, and looks the named entries up. Which spellings
//! count as which generic is decided here once, so a stack resolves to the
//! same kind of face everywhere (a `ui-monospace` stack is fixed-pitch on
//! Android's plain `text` exactly as on macOS).

/// One entry of a font stack, classified.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StackEntry<'a> {
    /// `monospace`, `ui-monospace`: the platform's fixed-pitch face.
    Monospace,
    /// `sans-serif`, `system-ui`, `ui-sans-serif`, `-apple-system`,
    /// `BlinkMacSystemFont`: the platform UI face.
    SansSerif,
    /// `serif`, `ui-serif`.
    Serif,
    /// Any other entry: a family name to look up, trimmed of whitespace
    /// and quotes.
    Named(&'a str),
}

/// Split a stack into its entries, in order. Empty entries are dropped.
pub fn parse(stack: &str) -> Vec<StackEntry<'_>> {
    stack
        .split(',')
        .map(|s| s.trim().trim_matches('"').trim_matches('\'').trim())
        .filter(|s| !s.is_empty())
        .map(classify)
        .collect()
}

/// Classify one already-trimmed entry.
pub fn classify(entry: &str) -> StackEntry<'_> {
    match entry.to_ascii_lowercase().as_str() {
        "monospace" | "ui-monospace" => StackEntry::Monospace,
        "sans-serif" | "system-ui" | "ui-sans-serif" | "-apple-system" | "blinkmacsystemfont" => {
            StackEntry::SansSerif
        }
        "serif" | "ui-serif" => StackEntry::Serif,
        _ => StackEntry::Named(entry),
    }
}

/// The first generic keyword in `stack`, if any entry is one. Backends
/// whose font lookup takes one name (Android's `Typeface.create`) use it
/// to pick the generic alias when the named entries before it are not
/// known to the platform.
pub fn first_generic(stack: &str) -> Option<StackEntry<'static>> {
    parse(stack).into_iter().find_map(|e| match e {
        StackEntry::Monospace => Some(StackEntry::Monospace),
        StackEntry::SansSerif => Some(StackEntry::SansSerif),
        StackEntry::Serif => Some(StackEntry::Serif),
        StackEntry::Named(_) => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_classifies_generics_and_names() {
        let entries = parse("ui-monospace, \"SF Mono\", Menlo, monospace");
        assert_eq!(
            entries,
            vec![
                StackEntry::Monospace,
                StackEntry::Named("SF Mono"),
                StackEntry::Named("Menlo"),
                StackEntry::Monospace,
            ]
        );
    }

    #[test]
    fn parse_knows_every_sans_and_serif_spelling() {
        for s in ["sans-serif", "system-ui", "ui-sans-serif", "-apple-system", "BlinkMacSystemFont"] {
            assert_eq!(parse(s), vec![StackEntry::SansSerif], "{s}");
        }
        for s in ["serif", "UI-Serif"] {
            assert_eq!(parse(s), vec![StackEntry::Serif], "{s}");
        }
    }

    #[test]
    fn parse_trims_quotes_and_drops_empty_entries() {
        assert_eq!(parse(" 'Fira Code' ,, "), vec![StackEntry::Named("Fira Code")]);
        assert!(parse("").is_empty());
    }

    /// ade's exact stack: no platform knows the named entries' combined
    /// string, so a single-name lookup must fall to the generic.
    #[test]
    fn first_generic_finds_monospace_in_ades_stack() {
        assert_eq!(
            first_generic("ui-monospace, SFMono-Regular, Menlo, Consolas, monospace"),
            Some(StackEntry::Monospace)
        );
        assert_eq!(first_generic("Inter, Helvetica"), None);
    }
}

//! `prefer-list-states` — a list's loading, empty, error or no-results
//! states drawn by hand inside a `ui!` / `jsx!` body.
//!
//! ```ignore
//! // FLAGGED — the states of a list, built one by one
//! ui! {
//!     match phase {
//!         Loading => { Spinner() }
//!         Failed => { StateMessage(title = "Couldn't load", action = Some(retry)) }
//!         Empty => { StateMessage(title = "No one here yet") }
//!         Ready => { List { … } }
//!     }
//! }
//!
//! // RIGHT — the kit draws all four, in the screen's words
//! ui! { ListStates(phase = …, is_empty = …, narrowed = …, blank = …, no_match = …, rows = …) }
//! ```
//!
//! idea-ui-layout's rules say a screen supplies a list's words and never
//! draws its states; `ListStates` draws them. In the #2785 challenge runs
//! every agent read `ListStates` and then wrote exactly the shape above: a
//! `Spinner` and two or three `StateMessage`s in one tree.
//!
//! Detection: tokenize every visible `ui!` / `jsx!` body (`syn` never
//! descends into macro tokens) and count `StateMessage( … )` and
//! `Spinner( … )` calls in it. Two or more `StateMessage`s, or one beside a
//! `Spinner`, is a hand-built set of list states, unless the same body
//! already uses `ListStates`. One `StateMessage` alone is the block's other
//! use (a board of cards with nothing on it) and is left alone.

use proc_macro2::{Delimiter, Span, TokenStream, TokenTree};

use crate::diagnostic::RawDiag;

pub(crate) const RULE: &str = "prefer-list-states";

const HELP: &str = "use `idea_ui_layout::ListStates`: `phase` (`ListPhase::of(r.loading(), r.error())` \
for a `resource`), `is_empty`, `narrowed`, and the screen's words in `blank`, `no_match`, \
`no_match_action`, `failed_title`, `on_retry` and `retry_label` (see the `layouts` guide)";

#[derive(Default)]
struct Counts {
    state_messages: usize,
    spinners: usize,
    list_states: bool,
    first: Option<Span>,
}

pub(crate) fn check_ui_macro(node: &syn::Macro, out: &mut Vec<RawDiag>) {
    let Some(seg) = node.path.segments.last() else { return };
    let name = seg.ident.to_string();
    if name != "ui" && name != "jsx" {
        return;
    }
    let mut counts = Counts::default();
    count(node.tokens.clone(), &mut counts);
    let hand_built = counts.state_messages >= 2 || (counts.state_messages >= 1 && counts.spinners >= 1);
    if hand_built && !counts.list_states {
        if let Some(span) = counts.first {
            out.push(
                RawDiag::new(
                    RULE,
                    "a list's loading / empty / error states drawn by hand — \
                     `ListStates` draws them in the screen's own words",
                    span,
                )
                .with_help(HELP),
            );
        }
    }
}

/// Count component calls (`Name` followed by a parenthesized group) in
/// `stream`, recursing into every group so nested trees and nested
/// `ui! { … }` bodies count too.
fn count(stream: TokenStream, c: &mut Counts) {
    let tokens: Vec<TokenTree> = stream.into_iter().collect();
    for (i, t) in tokens.iter().enumerate() {
        match t {
            TokenTree::Group(g) => count(g.stream(), c),
            TokenTree::Ident(id) => {
                let called = matches!(tokens.get(i + 1), Some(TokenTree::Group(g)) if g.delimiter() == Delimiter::Parenthesis);
                match id.to_string().as_str() {
                    "ListStates" => c.list_states = true,
                    "StateMessage" if called => {
                        c.state_messages += 1;
                        c.first.get_or_insert(id.span());
                    }
                    "Spinner" if called => c.spinners += 1,
                    _ => {}
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{lint_source, Config};
    use std::path::Path;

    fn hits(src: &str) -> usize {
        lint_source(src, Path::new("src/members.rs"), &Config::default())
            .unwrap()
            .into_iter()
            .filter(|d| d.rule == super::RULE)
            .count()
    }

    /// The shape every #2785 challenge run wrote for its member list.
    #[test]
    fn regression_hand_built_list_states_are_flagged() {
        let src = r#"
fn Members() -> Element {
    ui! {
        match members.network_state() {
            NetworkState::Loading => { view { Spinner() } }
            NetworkState::Error(_) => {
                StateMessage(title = format!("Couldn't load the {} team.", t), action = Some(ui! { Button(label = "Try again") }))
            }
            _ => {
                if rows.is_empty() {
                    StateMessage(title = format!("No one in {} yet.", t))
                } else {
                    List { for m in rows, key = m.id { ListItem(label = m.name) } }
                }
            }
        }
    }
}
"#;
        assert_eq!(hits(src), 1);
    }

    #[test]
    fn a_spinner_beside_one_state_message_is_flagged() {
        let src = r#"fn A() -> Element { ui! { if loading { Spinner() } else { StateMessage(title = "Nothing yet") } } }"#;
        assert_eq!(hits(src), 1);
    }

    #[test]
    fn list_states_one_state_message_or_a_lone_spinner_pass() {
        let kit = r#"fn A() -> Element { ui! { ListStates(phase = p, blank = Blank::new("x"), rows = || ui! { view {} }) } }"#;
        let board = r#"fn A() -> Element { ui! { StateMessage(title = "No widgets yet") } }"#;
        let busy = r#"fn A() -> Element { ui! { Button(label = "Save") Spinner() } }"#;
        // A body that already uses ListStates may keep a StateMessage of its
        // own elsewhere (a side panel's nothing-selected line).
        let both = r#"fn A() -> Element { ui! { ListStates(rows = || ui! { view {} }) StateMessage(title = "Pick one") Spinner() } }"#;
        for src in [kit, board, busy, both] {
            assert_eq!(hits(src), 0, "{src}");
        }
    }
}

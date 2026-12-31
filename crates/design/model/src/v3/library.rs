//! The tokens a library's own definitions read (§9.6, D-84).
//!
//! A definition read from Rust names the tokens of the theme it was written
//! against, which the design's token set may not have. Its compiler checked
//! those names, so they are never refused. Each one's value is, in order:
//! 1. the design theme's, when it has a token of that name and kind;
//! 2. the library's own, at its theme's starting mode, in every mode of the
//!    design's ([`LibraryTokens::of_theme`]);
//! 3. the zero of its kind.
//!
//! [`TokenUses`] is what definitions read; [`LibraryTokens::pick`] gives
//! those tokens their library values; [`ResolvedTheme::with_library`] adds
//! what the design's theme lacks. Only a scope for library definitions reads
//! the result: the project's own definitions keep the project's token set.
//!
//! When the design has a token of the same name and another kind, the two
//! can't share it. [`settle_tokens`] renames the library's in the library's
//! definition.

use std::collections::{BTreeMap, BTreeSet};

use design_manifest::Manifest;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value as Json};

use super::check::{check, token_uses_of, Scope, ToneGroup};
use super::def::Definition;
use super::derive::tone_token;
use super::theme::{DefaultMode, ResolvedMode, ResolvedTheme, Values};
use crate::Diagnostic;

/// The tokens some definitions read, each with the kind its place needs.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TokenUses {
    /// Token → kind, `None` where only its name is known (a token passed to
    /// a Rust component).
    pub tokens: BTreeMap<String, Option<String>>,
    /// Tone group → what is read of it.
    pub tones: BTreeMap<String, ToneUse>,
}

/// What definitions read of a tone group.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ToneUse {
    /// Tone token (`solid-bg`) → kind.
    pub tokens: BTreeMap<String, String>,
    /// The tones named: prop defaults.
    pub members: BTreeSet<String>,
}

impl TokenUses {
    /// What `def` reads. `scope` finds the components it places, whose prop
    /// types say what kind a token passed to them is.
    pub fn of(def: &Definition, manifest: &Manifest, scope: &dyn Scope) -> TokenUses {
        token_uses_of(def, manifest, scope)
    }

    pub fn is_empty(&self) -> bool {
        self.tokens.is_empty() && self.tones.is_empty()
    }

    pub fn extend(&mut self, other: TokenUses) {
        for (name, kind) in other.tokens {
            self.token(&name, kind.as_deref());
        }
        for (group, used) in other.tones {
            let held = self.tones.entry(group).or_default();
            held.tokens.extend(used.tokens);
            held.members.extend(used.members);
        }
    }

    pub(super) fn token(&mut self, name: &str, kind: Option<&str>) {
        let held = self.tokens.entry(name.to_owned()).or_default();
        if held.is_none() {
            *held = kind.map(str::to_owned);
        }
    }
}

/// Tokens with their library values: a whole library theme's, or the ones a
/// design reads ([`LibraryTokens::pick`]).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LibraryTokens {
    /// Token → kind.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub kinds: BTreeMap<String, String>,
    /// Token → value. A token of `kinds` missing here has no value that
    /// could be read, and draws as the zero of its kind.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub values: Values,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub groups: BTreeMap<String, LibraryTones>,
}

/// A library's tone group.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LibraryTones {
    /// Tone token → kind.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub tokens: BTreeMap<String, String>,
    /// Tone → tone token → value.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub members: BTreeMap<String, Values>,
}

/// The tokens a design's theme lacks, for the check's warnings.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Lacking {
    /// Those that draw with the library's value (`library-token`).
    pub library: Vec<String>,
    /// Those with no value to draw with (`unread-token`).
    pub unread: Vec<String>,
}

const COLOR: &str = "color";

/// What a token of `kind` draws as when nothing gives it a value.
pub fn zero(kind: &str) -> Json {
    match kind {
        COLOR => json!({"color": "#00000000"}),
        "number" => json!({"number": 0}),
        _ => json!({"px": 0}),
    }
}

impl LibraryTokens {
    pub fn is_empty(&self) -> bool {
        self.kinds.is_empty() && self.groups.is_empty()
    }

    /// Every token of a library's theme, at its starting mode: the light one
    /// for a theme that follows the system.
    pub fn of_theme(theme: &ResolvedTheme) -> LibraryTokens {
        let start = match &theme.default_mode {
            DefaultMode::Mode(name) => theme.mode(name),
            DefaultMode::System => theme.modes.iter().find(|m| m.scheme.as_deref() == Some("light")),
        };
        let none = Values::new();
        let values = start.or(theme.modes.first()).map_or(&none, |m| &m.values);
        let mut out = LibraryTokens { kinds: theme.kinds.clone(), values: values.clone(), groups: BTreeMap::new() };
        for (name, group) in &theme.groups {
            let tones = out.groups.entry(name.clone()).or_default();
            for member in &group.members {
                let held = tones.members.entry(member.clone()).or_default();
                for token in &group.tokens {
                    let runtime = tone_token(name, member, token);
                    // A tone token is the group's; the group holds it once.
                    if let Some(kind) = out.kinds.remove(&runtime) {
                        tones.tokens.insert(token.clone(), kind);
                    }
                    if let Some(value) = out.values.remove(&runtime) {
                        held.insert(token.clone(), value);
                    }
                }
            }
        }
        out
    }

    /// Add what `other` has and this lacks: another library's theme.
    pub fn extend(&mut self, other: LibraryTokens) {
        for (name, kind) in other.kinds {
            if !self.kinds.contains_key(&name) {
                if let Some(value) = other.values.get(&name) {
                    self.values.insert(name.clone(), value.clone());
                }
                self.kinds.insert(name, kind);
            }
        }
        for (name, group) in other.groups {
            let held = self.groups.entry(name).or_default();
            for (token, kind) in group.tokens {
                held.tokens.entry(token).or_insert(kind);
            }
            for (member, values) in group.members {
                let to = held.members.entry(member).or_default();
                for (token, value) in values {
                    to.entry(token).or_insert(value);
                }
            }
        }
    }

    /// The kind and value of `name`: a token, or one tone's token named in
    /// full (`intent-primary-fg`).
    fn token(&self, name: &str) -> (Option<&String>, Option<&Json>) {
        let name = unsettled(name);
        if let Some(kind) = self.kinds.get(name) {
            return (Some(kind), self.values.get(name));
        }
        for (group, tones) in &self.groups {
            for (member, values) in &tones.members {
                if let Some((token, kind)) = tones.tokens.iter().find(|(token, _)| tone_token(group, member, token) == name) {
                    return (Some(kind), values.get(token));
                }
            }
        }
        (None, None)
    }

    /// The tokens of `uses`, with the values this has for them.
    pub fn pick(&self, uses: &TokenUses) -> LibraryTokens {
        let mut out = LibraryTokens::default();
        for (name, kind) in &uses.tokens {
            let (own, value) = self.token(name);
            let kind = kind.as_ref().or(own).cloned().unwrap_or_else(|| COLOR.to_owned());
            if own == Some(&kind) {
                if let Some(value) = value {
                    out.values.insert(name.clone(), value.clone());
                }
            }
            out.kinds.insert(name.clone(), kind);
        }
        for (name, used) in &uses.tones {
            let own = self.groups.get(name);
            let mut group = LibraryTones { tokens: used.tokens.clone(), members: BTreeMap::new() };
            for (member, values) in own.into_iter().flat_map(|g| &g.members) {
                let read = used
                    .tokens
                    .iter()
                    .filter(|(token, kind)| own.and_then(|g| g.tokens.get(unsettled(token))) == Some(*kind))
                    .filter_map(|(token, _)| Some((token.clone(), values.get(unsettled(token))?.clone())))
                    .collect();
                group.members.insert(member.clone(), read);
            }
            for member in &used.members {
                group.members.entry(member.clone()).or_default();
            }
            out.groups.insert(name.clone(), group);
        }
        out
    }

    /// Which of these tokens `theme` (none without a theme) has no value
    /// for. A tone group's are named once: `intent-*-solid-bg`.
    pub fn lacking(&self, theme: Option<&ResolvedTheme>) -> Lacking {
        let mut out = Lacking::default();
        let mut add = |name: String, valued: bool| if valued { out.library.push(name) } else { out.unread.push(name) };
        for name in self.kinds.keys() {
            if !theme.is_some_and(|t| t.kinds.contains_key(name)) {
                add(name.clone(), self.values.contains_key(name));
            }
        }
        for (name, group) in &self.groups {
            let has = theme.and_then(|t| t.groups.get(name));
            for token in group.tokens.keys() {
                if !has.is_some_and(|g| g.tokens.contains(token)) {
                    add(tone_token(name, "*", token), group.members.values().any(|v| v.contains_key(token)));
                }
            }
        }
        out
    }
}

impl ResolvedTheme {
    /// The theme of a design that has none: one mode and no tokens. What a
    /// library's definitions draw with there, through
    /// [`ResolvedTheme::with_library`].
    pub fn bare() -> ResolvedTheme {
        const ONLY: &str = "light";
        ResolvedTheme {
            name: String::new(),
            kinds: BTreeMap::new(),
            groups: BTreeMap::new(),
            modes: vec![ResolvedMode { name: ONLY.into(), scheme: None, values: Values::new(), formulas: BTreeMap::new() }],
            default_mode: DefaultMode::Mode(ONLY.into()),
        }
    }

    /// This theme with the tokens of `library` it lacks, each at the same
    /// value in every mode. What this theme has is untouched.
    pub fn with_library(&self, library: &LibraryTokens) -> ResolvedTheme {
        let mut out = self.clone();
        let mut add = |kinds: &mut BTreeMap<String, String>, name: String, kind: &str, value: Option<&Json>| {
            if kinds.contains_key(&name) {
                return;
            }
            let value = value.cloned().unwrap_or_else(|| zero(kind));
            for mode in &mut out.modes {
                mode.values.insert(name.clone(), value.clone());
            }
            kinds.insert(name, kind.to_owned());
        };
        for (name, kind) in &library.kinds {
            add(&mut out.kinds, name.clone(), kind, library.values.get(name));
        }
        for (name, group) in &library.groups {
            let held = out.groups.entry(name.clone()).or_insert_with(|| ToneGroup { members: Vec::new(), tokens: Vec::new() });
            for member in group.members.keys().filter(|m| !held.members.contains(m)).cloned().collect::<Vec<_>>() {
                held.members.push(member);
            }
            for token in group.tokens.keys().filter(|t| !held.tokens.contains(t)).cloned().collect::<Vec<_>>() {
                held.tokens.push(token);
            }
            // A tone only one side has still needs every token of the group.
            for token in &held.tokens {
                let own = held.members.iter().find_map(|m| out.kinds.get(&tone_token(name, m, token)).cloned());
                let Some(kind) = own.or_else(|| group.tokens.get(token).cloned()) else { continue };
                for member in &held.members {
                    let value = group.members.get(member).and_then(|v| v.get(token));
                    add(&mut out.kinds, tone_token(name, member, token), &kind, value);
                }
            }
        }
        out
    }
}

/// The check of a definition read from Rust. What only a design file may not
/// say isn't an error there: a component's own `test_id` names it for its
/// app's tests, and a drawn one gets its node's id in place of it.
pub fn check_rust(def: &Definition, manifest: &Manifest, scope: &dyn Scope) -> Vec<Diagnostic> {
    check(def, manifest, scope).into_iter().filter(|d| d.code != "generated-prop").collect()
}

/// What joins a library token's name and its kind where [`settle_tokens`]
/// renamed it. No token's own name has it.
const SETTLED: &str = "--";

/// The name the library gives a token [`settle_tokens`] may have renamed.
fn unsettled(name: &str) -> &str {
    name.split_once(SETTLED).map_or(name, |(own, _)| own)
}

/// Rename in `def` each token the design has under another kind, and give
/// what `def` reads now. `design` is the design's token names.
pub fn settle_tokens(def: &mut Definition, uses: &TokenUses, design: &dyn Scope) -> TokenUses {
    let mut out = uses.clone();
    let mut renames: BTreeMap<String, String> = BTreeMap::new();
    let other = |name: &str, kind: &str| design.token_kind(name).is_some_and(|k| k != kind);
    for (name, kind) in &uses.tokens {
        if let Some(kind) = kind.as_deref().filter(|k| other(name, k)) {
            let own = format!("{name}{SETTLED}{kind}");
            let held = out.tokens.remove(name).flatten();
            out.tokens.insert(own.clone(), held);
            renames.insert(name.clone(), own);
        }
    }
    let mut tones: BTreeMap<(String, String), String> = BTreeMap::new();
    for (group, used) in &uses.tones {
        let Some(tone) = design.tone_group(group).and_then(|g| g.members.first().cloned()) else { continue };
        for (token, kind) in &used.tokens {
            if other(&tone_token(group, &tone, token), kind) {
                let own = format!("{token}{SETTLED}{kind}");
                let held = out.tones.get_mut(group).expect("cloned from `uses`");
                held.tokens.remove(token);
                held.tokens.insert(own.clone(), kind.clone());
                tones.insert((group.clone(), token.clone()), own);
            }
        }
    }
    if renames.is_empty() && tones.is_empty() {
        return out;
    }
    let rename = |name: &str| -> Option<String> {
        if let Some(own) = renames.get(name) {
            return Some(own.clone());
        }
        let (open, close) = (name.find('{')?, name.find('}')?);
        let (group, token) = (name[..open].strip_suffix('-')?, name.get(close + 1..)?.strip_prefix('-')?);
        let own = tones.get(&(group.to_owned(), token.to_owned()))?;
        Some(format!("{}{own}", &name[..name.len() - token.len()]))
    };
    let mut json = serde_json::to_value(&*def).expect("a definition serializes");
    rename_in(&mut json, &rename);
    *def = serde_json::from_value(json).expect("only token names changed");
    out
}

fn rename_in(value: &mut Json, rename: &dyn Fn(&str) -> Option<String>) {
    match value {
        Json::Array(items) => items.iter_mut().for_each(|v| rename_in(v, rename)),
        Json::Object(fields) => {
            if fields.len() == 1 {
                if let Some(Json::String(name)) = fields.get_mut("token") {
                    if let Some(own) = rename(name) {
                        *name = own;
                    }
                    return;
                }
            }
            fields.values_mut().for_each(|v| rename_in(v, rename));
        }
        _ => {}
    }
}

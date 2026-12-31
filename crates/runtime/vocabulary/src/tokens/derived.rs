//! Tokens whose value comes from other tokens: a `derived!` formula, a
//! `computed(name: Color = "…")` token and a namespace that is a tone group.
//!
//! None of them has a value until the whole theme is known, so an app that
//! recolours `border` moves the shade mixed from it. [`settle`] computes
//! them, once every other entry of the theme is in place.

use runtime_shared::{Color, TokenEntry, TokenValue};

pub use runtime_shared::srgb8::{Percent, Srgb8};

use super::{intern, join, shape_leaves, TokenLeaf, TokenNode};

/// A colour computed from a theme's other colours. `derived!` writes one;
/// nothing else does.
#[doc(hidden)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Formula {
    Mix(&'static Formula, &'static Formula, Percent),
    Alpha(&'static Formula, Percent),
    Lighten(&'static Formula, Percent),
    Darken(&'static Formula, Percent),
    Over(&'static Formula, &'static Formula),
    Color(Srgb8),
    /// A token by its name, without the theme's prefix (`color-border`).
    Token(&'static str),
    /// A token of the set the formula is in (`soft-bg`).
    Own(&'static str),
}

/// A colour field that may hold a formula in place of a value of its own.
///
/// ```ignore
/// #[derive(Tokens, Clone)]
/// pub struct AppColors {
///     pub border: Color,
///     pub border_strong: Derived<Color>,
/// }
///
/// AppColors {
///     border: "#DADDE3".into(),
///     border_strong: derived!(mix(color.border, black, 10%)),
/// }
/// ```
///
/// The formula is computed when the theme installs, after every override,
/// so a theme that recolours `border` moves `border_strong` with it. A value
/// set directly wins (`t.border_strong = "#A3A3A0".into()`). The accessor is
/// a colour token's like any other.
#[derive(Clone, Debug, PartialEq)]
pub enum Derived<T = Color> {
    Value(T),
    #[doc(hidden)]
    Formula(&'static Formula),
}

impl<T> From<T> for Derived<T> {
    fn from(value: T) -> Self {
        Derived::Value(value)
    }
}

impl From<&str> for Derived<Color> {
    fn from(value: &str) -> Self {
        Derived::Value(value.into())
    }
}

impl From<String> for Derived<Color> {
    fn from(value: String) -> Self {
        Derived::Value(Color(value.into()))
    }
}

impl<T: TokenLeaf<Value = Color>> TokenLeaf for Derived<T> {
    type Value = Color;

    /// The value set directly. A formula has none until the theme is whole;
    /// it installs what the formula gives.
    fn token_value(&self) -> Color {
        match self {
            Derived::Value(v) => v.token_value(),
            Derived::Formula(_) => unsettled_color(),
        }
    }

    fn formula(&self) -> Option<&'static Formula> {
        match self {
            Derived::Value(_) => None,
            Derived::Formula(f) => Some(f),
        }
    }
}

/// What holds a formula's place in a theme's values until [`settle`].
fn unsettled_color() -> Color {
    Color("transparent".into())
}

/// The value a computed token's formula holds its place with.
#[doc(hidden)]
pub fn __unsettled() -> TokenValue {
    TokenValue::Color(unsettled_color())
}

/// `seg` below `parent` in a token's name.
#[doc(hidden)]
pub fn __join(parent: &str, seg: &str) -> String {
    join(parent, seg, '-')
}

/// A namespace that is a tone group (`#[tokens(tones)]` on the struct): what
/// the group has beside its fields' own tokens.
#[doc(hidden)]
pub struct ToneSet {
    /// `<prefix-><path to the namespace>`, kebab (`intent`).
    pub name: String,
    /// Its fields, kebab: the group's own members.
    pub members: &'static [&'static str],
    /// What every member holds.
    pub shape: &'static [TokenNode],
    /// The tokens every member has beyond its fields', each a formula.
    pub computed: &'static [(&'static str, &'static Formula)],
    /// The group whose members this one has too.
    pub also: Option<&'static str>,
}

/// An entry whose value waits for the others.
pub(super) struct Pending {
    /// Its index among the theme's entries.
    pub entry: usize,
    /// The set `self.` names: what its token names start with.
    pub scope: String,
    pub from: Source,
}

pub(super) enum Source {
    Formula(&'static Formula),
    /// The same as another entry.
    Entry(usize),
}

/// Append the tokens `sets` have beyond their fields'. `groups` are the
/// theme's other tone groups with their members.
pub(super) fn tone_set_entries(
    theme: &str,
    prefix: &str,
    sets: &[ToneSet],
    groups: &[(String, Vec<String>)],
    entries: &mut Vec<TokenEntry>,
    pending: &mut Vec<Pending>,
) {
    let mut add = |entries: &mut Vec<TokenEntry>, name: String, scope: &str, from: Source| {
        pending.push(Pending { entry: entries.len(), scope: scope.to_string(), from });
        entries.push(TokenEntry { name: intern(name), value: __unsettled() });
    };
    for set in sets {
        for member in set.members {
            let scope = join(&set.name, member, '-');
            for (token, formula) in set.computed {
                add(entries, join(&scope, token, '-'), &scope, Source::Formula(formula));
            }
        }
    }
    for (set, also) in sets.iter().filter_map(|s| Some((s, s.also?))) {
        let other = join(prefix, also, '-');
        let members: Vec<String> = match (sets.iter().find(|s| s.name == other), groups.iter().find(|(name, _)| *name == other)) {
            (Some(s), _) => s.members.iter().map(|m| m.to_string()).collect(),
            (None, Some((_, members))) => members.clone(),
            (None, None) => panic!("`{theme}`: `also = \"{also}\"` names no tone group of the theme"),
        };
        let mut leaves = Vec::new();
        shape_leaves(set.shape, "", "", &mut leaves);
        for member in members.iter().filter(|m| !set.members.contains(&m.as_str())) {
            let (scope, theirs) = (join(&set.name, member, '-'), join(&other, member, '-'));
            for (token, _) in &leaves {
                let source = join(&theirs, token, '-');
                let from = entries.iter().position(|e| e.name == source);
                let from = from.unwrap_or_else(|| panic!("`{theme}`: `also = \"{also}\"` needs a token `{source}`, which the theme lacks"));
                add(entries, join(&scope, token, '-'), &scope, Source::Entry(from));
            }
            for (token, formula) in set.computed {
                add(entries, join(&scope, token, '-'), &scope, Source::Formula(formula));
            }
        }
    }
}

/// Give every pending entry its value.
///
/// # Panics
///
/// When a formula names a token the theme doesn't have, one that isn't a
/// colour token, or, through others, its own.
pub(super) fn settle(theme: &str, prefix: &str, entries: &mut [TokenEntry], pending: Vec<Pending>) {
    let mut s = Settle { theme, prefix, entries, pending: pending.into_iter().map(Some).collect(), open: Vec::new() };
    for i in 0..s.pending.len() {
        if let Some(entry) = s.pending[i].as_ref().map(|p| p.entry) {
            s.value(entry);
        }
    }
}

struct Settle<'a> {
    theme: &'a str,
    prefix: &'a str,
    entries: &'a mut [TokenEntry],
    /// `None` once settled.
    pending: Vec<Option<Pending>>,
    /// The entries being computed, outermost first.
    open: Vec<usize>,
}

impl Settle<'_> {
    /// Entry `at`'s value, computed first when it is pending.
    fn value(&mut self, at: usize) -> TokenValue {
        if self.open.contains(&at) {
            let names: Vec<&str> = self.open.iter().chain([&at]).map(|&i| self.entries[i].name).collect();
            panic!("`{}`: a derived colour depends on itself: {}", self.theme, names.join(" → "));
        }
        let waiting = self.pending.iter_mut().find(|p| p.as_ref().is_some_and(|p| p.entry == at)).and_then(Option::take);
        if let Some(p) = waiting {
            self.open.push(at);
            let value = match p.from {
                Source::Entry(other) => self.value(other),
                // A token alone is that token's value, as written.
                Source::Formula(Formula::Token(name)) => self.named(join(self.prefix, name, '-')),
                Source::Formula(Formula::Own(name)) => self.named(join(&p.scope, name, '-')),
                Source::Formula(f) => TokenValue::Color(Color(self.color(f, &p.scope).to_hex().into())),
            };
            self.open.pop();
            self.entries[at].value = value;
        }
        self.entries[at].value.clone()
    }

    fn named(&mut self, name: String) -> TokenValue {
        match self.entries.iter().position(|e| e.name == name) {
            Some(i) => self.value(i),
            None => {
                let of = self.open.last().map_or("", |&i| self.entries[i].name);
                panic!("`{}`: the formula of `{of}` names `{name}`, which the theme lacks", self.theme)
            }
        }
    }

    fn color(&mut self, f: &Formula, scope: &str) -> Srgb8 {
        match f {
            Formula::Mix(a, b, p) => self.color(a, scope).mix(self.color(b, scope), *p),
            Formula::Alpha(a, p) => self.color(a, scope).alpha(*p),
            Formula::Lighten(a, p) => self.color(a, scope).lighten(*p),
            Formula::Darken(a, p) => self.color(a, scope).darken(*p),
            Formula::Over(a, b) => self.color(a, scope).over(self.color(b, scope)),
            Formula::Color(c) => *c,
            Formula::Token(name) => self.parsed(join(self.prefix, name, '-')),
            Formula::Own(name) => self.parsed(join(scope, name, '-')),
        }
    }

    fn parsed(&mut self, name: String) -> Srgb8 {
        match self.named(name.clone()) {
            TokenValue::Color(c) => match runtime_shared::color::parse(&c.0) {
                Ok(rgba) => rgba.into(),
                // What a backend does with it too: the app draws without it.
                Err(e) => {
                    runtime_shared::log_warn!(
                        "`{}`: a derived colour reads `{name}`, whose value `{}` isn't a colour ({e}); it counts as transparent",
                        self.theme,
                        c.0
                    );
                    Srgb8::from(runtime_shared::color::Rgba::TRANSPARENT)
                }
            },
            _ => panic!("`{}`: a formula reads `{name}`, which isn't a colour", self.theme),
        }
    }
}

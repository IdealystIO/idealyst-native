//! Format-3 tokens, themes and modes at run time
//! (docs/specs/3868-design-primitives.md §4.2, §4.3).
//!
//! `design_model::v3::resolve` walks a theme's `extends` chain and
//! computes its `derive` formulas per mode; this module installs the
//! result through core's own token calls, the same ones a
//! `#[derive(Tokens)]` theme's `follow_system` makes, so a theme drawn
//! from data and the Rust that codegen writes for it behave alike:
//!
//! 1. [`LiveTheme::new`] turns each resolved mode (shared values, the
//!    mode's overrides, tone tokens and derived values, all plain by now)
//!    into `TokenEntry`s, one `ThemePalette` per mode. Core never sees a
//!    formula.
//! 2. [`install`] installs the starting mode with `install_tokens`: the
//!    mode whose scheme `system_color_scheme()` reports when the theme's
//!    default is `system`, else the named mode. Then it declares every
//!    mode with `install_theme_palettes`, so a static render writes a
//!    `prefers-color-scheme` block for the light and dark modes (and a
//!    `[data-theme]` block for every mode) and a published page follows
//!    the reader's OS with no script.
//! 3. Under `system` the handle follows the scheme signal; a
//!    [`ThemeHandle::select`] of a named mode stops that, and selecting
//!    `System` again resumes it. [`ThemeHandle::set_theme`] swaps to
//!    another theme (the studio's theme picker). The scheme watcher is
//!    made once, by `install` inside the app's world, and acts only while
//!    the choice is `System`: a switch usually runs from an event
//!    handler, where no reactive state may be created.
//!
//! Every switch is `update_tokens` with only the tokens whose value
//! differs from what is installed, so a light/dark switch writes the
//! colours that change and nothing else. Nothing rebuilds: styles name
//! tokens, so mounted nodes re-tint in place and keep their state and
//! scroll position.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashSet};
use std::rc::{Rc, Weak};

use design_manifest::{Manifest, Shape};
use design_model::v3::{DefaultMode, ResolvedTheme};
use runtime_shared::{Color, ColorScheme, Length, ThemePalette, TokenEntry, TokenValue};
use runtime_vocabulary::glue;
use serde_json::Value as Json;

/// One mode, ready to install.
#[derive(Clone, Debug)]
pub struct LiveMode {
    pub name: &'static str,
    /// The OS preference it serves, or `None` for a mode only an explicit
    /// selection reaches.
    pub scheme: Option<ColorScheme>,
    /// Every token the mode gives a value, by runtime name, sorted.
    pub entries: Vec<TokenEntry>,
}

/// A resolved theme as runtime token values.
#[derive(Clone, Debug)]
pub struct LiveTheme {
    pub name: String,
    /// In the theme's mode order.
    pub modes: Vec<LiveMode>,
    pub default_mode: DefaultMode,
}

impl LiveTheme {
    /// Convert `resolved` (from `design_model::v3::resolve`, with no error
    /// findings) to runtime values, reading each token's kind from the
    /// theme. Lengths convert by the manifest's `Length` shape, the same
    /// conversion sheet values take.
    pub fn new(resolved: &ResolvedTheme, m: &Manifest) -> Result<LiveTheme, String> {
        if resolved.modes.is_empty() {
            return Err(format!("theme `{}` has no modes", resolved.name));
        }
        let modes = resolved
            .modes
            .iter()
            .map(|mode| {
                let scheme = match mode.scheme.as_deref() {
                    None => None,
                    Some("light") => Some(ColorScheme::Light),
                    Some("dark") => Some(ColorScheme::Dark),
                    Some(other) => return Err(format!("mode `{}`: `{other}` is not a scheme (light, dark)", mode.name)),
                };
                let entries = mode
                    .values
                    .iter()
                    .map(|(name, v)| {
                        let kind = resolved.kinds.get(name).ok_or_else(|| format!("`{name}` has no kind in theme `{}`", resolved.name))?;
                        let value = token_value(kind, v, m).map_err(|e| format!("mode `{}`, `{name}`: {e}", mode.name))?;
                        Ok(TokenEntry { name: intern(name), value })
                    })
                    .collect::<Result<Vec<_>, String>>()?;
                Ok(LiveMode { name: intern(&mode.name), scheme, entries })
            })
            .collect::<Result<Vec<_>, String>>()?;
        if let DefaultMode::Mode(name) = &resolved.default_mode {
            if !modes.iter().any(|m| m.name == name) {
                return Err(format!("theme `{}` starts in `{name}`, which it doesn't have", resolved.name));
            }
        }
        Ok(LiveTheme { name: resolved.name.clone(), modes, default_mode: resolved.default_mode.clone() })
    }

    pub fn mode(&self, name: &str) -> Option<&LiveMode> {
        self.modes.iter().find(|m| m.name == name)
    }

    /// The mode that serves `scheme`, as `follow_system` picks it: dark
    /// for `Dark`, light otherwise (`Auto` is an OS that didn't say).
    /// Falls back to the light mode, then the first.
    pub fn mode_for_scheme(&self, scheme: ColorScheme) -> &LiveMode {
        let want = if scheme == ColorScheme::Dark { ColorScheme::Dark } else { ColorScheme::Light };
        self.modes
            .iter()
            .find(|m| m.scheme == Some(want))
            .or_else(|| self.modes.iter().find(|m| m.scheme == Some(ColorScheme::Light)))
            .unwrap_or(&self.modes[0])
    }

    /// Every mode as a palette, for a static render.
    pub fn palettes(&self) -> Vec<ThemePalette> {
        self.modes.iter().map(|m| ThemePalette { name: m.name, scheme: m.scheme, tokens: m.entries.clone() }).collect()
    }

    /// The mode `choice` starts in, `scheme` being the OS's.
    fn pick(&self, choice: &DefaultMode, scheme: ColorScheme) -> Option<&LiveMode> {
        match choice {
            DefaultMode::System => Some(self.mode_for_scheme(scheme)),
            DefaultMode::Mode(name) => self.mode(name),
        }
    }
}

/// One token's value (`{"color": …}`, `{"px": 4}`, `{"number": 1.45}`)
/// as the runtime value its kind takes.
fn token_value(kind: &str, v: &Json, m: &Manifest) -> Result<TokenValue, String> {
    let shape = match kind {
        "color" => Shape::Color,
        "length" => Shape::Named { name: "Length".into() },
        "number" => Shape::Number { integer: false },
        other => return Err(format!("`{other}` is not a token kind")),
    };
    let serde = crate::sheet::literal(v, &shape, m)?;
    Ok(match kind {
        "color" => TokenValue::Color(Color(serde.as_str().expect("a colour converts to its string").to_string())),
        "length" => TokenValue::Length(serde_json::from_value::<Length>(serde).map_err(|e| format!("not a length: {e}"))?),
        _ => TokenValue::Number(serde.as_f64().expect("a number converts to a number") as f32),
    })
}

/// Token and mode names are `&'static str` in core. One leak per distinct
/// name, process-wide: a set bounded by the project's token vocabulary,
/// as runtime-shared's own token-name interning is.
fn intern(name: &str) -> &'static str {
    use std::sync::{Mutex, OnceLock};
    static NAMES: OnceLock<Mutex<HashSet<&'static str>>> = OnceLock::new();
    let mut names = NAMES.get_or_init(Default::default).lock().unwrap_or_else(|p| p.into_inner());
    if let Some(n) = names.get(name) {
        return n;
    }
    let leaked: &'static str = Box::leak(name.to_string().into_boxed_str());
    names.insert(leaked);
    leaked
}

/// The entries of `to` whose value differs from `from`'s (or that `from`
/// lacks): what a switch writes.
pub fn changed(from: &[TokenEntry], to: &[TokenEntry]) -> Vec<TokenEntry> {
    let before: BTreeMap<&str, &TokenValue> = from.iter().map(|e| (e.name, &e.value)).collect();
    to.iter().filter(|e| before.get(e.name) != Some(&&e.value)).cloned().collect()
}

/// An installed theme. Clones share it. Dropping every clone stops
/// following the OS scheme; the installed tokens stay.
#[derive(Clone)]
pub struct ThemeHandle(Rc<Inner>);

struct Inner {
    theme: RefCell<LiveTheme>,
    choice: RefCell<DefaultMode>,
    /// The entries last written: what the next switch diffs against.
    active: RefCell<LiveMode>,
    /// Watches the OS scheme for the handle's lifetime; acts only while
    /// `choice` is `System`.
    follow: RefCell<Option<glue::Subscription>>,
}

/// Install `theme` in its default mode and declare every mode as a
/// palette. Call inside the app's world (in `app()`, before anything
/// renders), once; switch with the handle afterwards.
pub fn install(theme: LiveTheme) -> ThemeHandle {
    let choice = theme.default_mode.clone();
    let start = theme.pick(&choice, os_scheme()).expect("LiveTheme::new checked the default mode").clone();
    glue::install_tokens(&start.entries);
    // After the active set, as `follow_system` does: palettes are
    // serialized relative to it.
    glue::install_theme_palettes(&theme.palettes());
    let handle = ThemeHandle(Rc::new(Inner {
        theme: RefCell::new(theme),
        choice: RefCell::new(choice),
        active: RefCell::new(start),
        follow: RefCell::new(None),
    }));
    handle.watch_scheme();
    handle
}

impl ThemeHandle {
    /// The installed theme's name.
    pub fn theme(&self) -> String {
        self.0.theme.borrow().name.clone()
    }

    /// The mode showing now.
    pub fn mode(&self) -> &'static str {
        self.0.active.borrow().name
    }

    /// What was selected: `System` while following the OS.
    pub fn choice(&self) -> DefaultMode {
        self.0.choice.borrow().clone()
    }

    /// Show a named mode (and stop following the OS), or follow the OS
    /// again with `System`. Returns the names of the tokens written.
    pub fn select(&self, choice: DefaultMode) -> Result<Vec<&'static str>, String> {
        let next = self.0.theme.borrow().pick(&choice, os_scheme()).cloned();
        let next = next.ok_or_else(|| format!("theme `{}` has no mode `{choice:?}`", self.theme()))?;
        *self.0.choice.borrow_mut() = choice;
        Ok(self.show(next))
    }

    /// Swap to another theme, keeping the selected mode when the new
    /// theme has it (else its own default), and declare its palettes.
    /// Returns the names of the tokens written.
    pub fn set_theme(&self, theme: LiveTheme) -> Result<Vec<&'static str>, String> {
        let kept = self.choice();
        let choice = match &kept {
            DefaultMode::Mode(name) if theme.mode(name).is_none() => theme.default_mode.clone(),
            _ => kept,
        };
        let next = theme.pick(&choice, os_scheme()).cloned().ok_or_else(|| format!("theme `{}` has no mode `{choice:?}`", theme.name))?;
        glue::install_theme_palettes(&theme.palettes());
        *self.0.theme.borrow_mut() = theme;
        *self.0.choice.borrow_mut() = choice;
        Ok(self.show(next))
    }

    /// Write what differs between the active mode and `next`.
    fn show(&self, next: LiveMode) -> Vec<&'static str> {
        let delta = changed(&self.0.active.borrow().entries, &next.entries);
        if !delta.is_empty() {
            glue::update_tokens(&delta);
        }
        *self.0.active.borrow_mut() = next;
        delta.iter().map(|e| e.name).collect()
    }

    /// Show the OS's mode whenever the scheme changes and the choice is
    /// `System`. Weak, so the subscription the handle owns doesn't keep
    /// the handle alive.
    fn watch_scheme(&self) {
        let weak: Weak<Inner> = Rc::downgrade(&self.0);
        let sub = glue::watch(move || {
            let scheme = glue::system_color_scheme().get();
            // Only the scheme is a dependency: the switch touches token
            // signals that must not re-run this.
            runtime_world::untrack(|| {
                let Some(inner) = weak.upgrade() else { return };
                if *inner.choice.borrow() != DefaultMode::System {
                    return;
                }
                let next = inner.theme.borrow().mode_for_scheme(scheme).clone();
                ThemeHandle(inner).show(next);
            });
        });
        *self.0.follow.borrow_mut() = Some(sub);
    }
}

/// The OS scheme now, read without subscribing.
fn os_scheme() -> ColorScheme {
    runtime_world::untrack(|| glue::system_color_scheme().get())
}

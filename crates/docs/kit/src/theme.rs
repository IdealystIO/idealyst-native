//! The docs' look: idea's theme with black for its accent, and one colour of
//! its own.
//!
//! [`Mark`] is yellow and means "lit": the page that is open, the section being
//! read, the result Enter opens, the step of a figure that just ran. It is
//! 1.3:1 against the page, so it is only ever a fill, and whatever it marks
//! also changes weight or text colour.

use codeblock::rust::Palette;
use idea_theme::theme::{IdeaThemeDefaults, IntentColors};
use idea_theme::{app_theme, tone};
use idealyst::{
    face, inject, memo, provide, set_scrollbar_theme, signal, system_color_scheme, typeface, Color, ColorScheme,
    FontFamily, FontStyle, FontWeight, ReadSignal, Signal, SystemFallback, Tokenized, Typeface,
};

static INTER: Typeface = typeface! {
    name: "Inter",
    faces: [
        face!(weight: FontWeight::Normal, style: FontStyle::Normal, src: "../fonts/Inter-Regular.ttf"),
        face!(weight: FontWeight::Medium, style: FontStyle::Normal, src: "../fonts/Inter-Medium.ttf"),
        face!(weight: FontWeight::SemiBold, style: FontStyle::Normal, src: "../fonts/Inter-SemiBold.ttf"),
        face!(weight: FontWeight::Bold, style: FontStyle::Normal, src: "../fonts/Inter-Bold.ttf"),
    ],
    fallback: SystemFallback::SansSerif,
};

/// The face code is set in.
pub(crate) fn mono() -> FontFamily {
    FontFamily::System("ui-monospace, SFMono-Regular, Menlo, monospace".into())
}

/// The gaps that set a page's rhythm, larger than the theme's spacing steps.
/// Inside a control or a box, those steps apply.
pub(crate) mod space {
    use idealyst::{Length, Tokenized};

    /// Between a page's larger parts.
    pub fn section() -> Tokenized<Length> {
        Tokenized::token("docs-space-section", Length::Px(48.0))
    }

    /// Around a page that has the window to itself.
    pub fn page() -> Tokenized<Length> {
        Tokenized::token("docs-space-page", Length::Px(56.0))
    }
}

const YELLOW: &str = "#EFDD74";
const INK: &str = "#1a1a19";
const PAPER: &str = "#f2f2f0";

/// The fill behind whatever is lit.
pub fn mark() -> Tokenized<Color> {
    Tokenized::token("docs-mark", Color(YELLOW.into()))
}

/// Text on [`mark`].
pub fn on_mark() -> Tokenized<Color> {
    Tokenized::token("docs-on-mark", Color(INK.into()))
}

tone! {
    /// The docs' yellow, as a tone idea-ui components can take.
    pub Mark using self, _theme {
        key = "docs_mark",
        fill_bg = mark(),
        fill_fg = on_mark(),
        soft_bg = mark(),
        soft_fg = on_mark(),
        stroke_color = mark(),
        stroke_fg = on_mark(),
        ghost_fg = on_mark(),
        disabled = _theme.colors().text_muted.clone(),
        focus_ring = _theme.colors().focus_ring.clone(),
        tokens = [
            "docs-mark" => "#EFDD74",
            "docs-on-mark" => "#1a1a19",
        ],
    }
}

app_theme! {
    pub DocsTheme {
        idea: IdeaThemeDefaults,
        tones: [Mark],
    }
}

fn docs_theme(mut idea: IdeaThemeDefaults, accent: &str, on_accent: &str) -> DocsTheme {
    let color = |value: &str| Tokenized::Literal(Color(value.to_string().into()));
    // The neutral's own quiet shades, so nothing is left of the stock accent.
    let quiet = idea.intents.neutral.clone();
    idea.intents.primary = IntentColors {
        solid_bg: color(accent),
        solid_text: color(on_accent),
        fg: color(accent),
        soft_bg: quiet.soft_bg,
        soft_text: quiet.soft_text,
        border: quiet.border,
    };
    idea.colors.focus_ring = color(accent);
    idea.font = FontFamily::from(&INTER);
    DocsTheme { idea }
}

/// The light theme.
pub fn light() -> DocsTheme {
    docs_theme(idea_theme::light_theme(), INK, "#ffffff")
}

/// The dark theme.
pub fn dark() -> DocsTheme {
    docs_theme(idea_theme::dark_theme(), PAPER, "#0e0e0e")
}

/// The colours sources are drawn in.
pub(crate) fn palette(dark: bool) -> Palette {
    if dark {
        return Palette::DARK;
    }
    let mut light = Palette::LIGHT;
    // The stock comment grey is 2.8:1 on `surface_alt`.
    light.comment = "#656d76";
    light
}

/// Where the reader's choice is kept. `websites/docs-site/index.html` reads
/// the same key before the first paint.
const STORE: &str = "idealyst-docs";
const SCHEME_KEY: &str = "scheme";

/// Which of the two themes is showing.
#[derive(Clone, Copy)]
pub(crate) struct Scheme {
    /// `Auto` until the reader picks one.
    choice: Signal<ColorScheme>,
    dark: ReadSignal<bool>,
}

impl Scheme {
    pub fn dark(self) -> ReadSignal<bool> {
        self.dark
    }

    /// Shows the other theme and remembers it.
    pub fn toggle(self) {
        let (next, name) =
            if self.dark.peek() { (ColorScheme::Light, "light") } else { (ColorScheme::Dark, "dark") };
        self.choice.set(next);
        idea_ui::set_idea_color_scheme(next);
        // A browser can refuse storage (private windows, full quota). The
        // theme still changes; it is only forgotten on the next visit.
        let _ = storage::platform_storage(STORE).set_now(SCHEME_KEY, name);
    }
}

/// Installs the theme, in the scheme the reader last picked or the system's.
pub(crate) fn install() -> Scheme {
    idea_ui::install_idea_theme_schemes(light(), dark());
    let saved = storage::platform_storage(STORE).get_now(SCHEME_KEY).ok().flatten();
    let choice = match saved.as_deref() {
        Some("light") => ColorScheme::Light,
        Some("dark") => ColorScheme::Dark,
        _ => ColorScheme::Auto,
    };
    if choice != ColorScheme::Auto {
        idea_ui::set_idea_color_scheme(choice);
    }
    set_scrollbar_theme(
        idea_ui::tokens().color.border_strong(),
        Tokenized::Literal(Color("transparent".into())),
    );
    let choice = signal(choice);
    let dark = memo(move || {
        let shown = match choice.get() {
            ColorScheme::Auto => system_color_scheme().get(),
            chosen => chosen,
        };
        shown == ColorScheme::Dark
    });
    let scheme = Scheme { choice, dark: dark.read_only() };
    provide(scheme);
    scheme
}

/// The scheme [`install`] made.
pub(crate) fn scheme() -> Scheme {
    inject::<Scheme>().expect("docs_kit::site installs the theme before it builds anything")
}

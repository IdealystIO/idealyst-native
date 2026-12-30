//! Actions — Button, IconButton, Link, Avatar.
//!
//! Each `pub fn` returns the page **body only** — a column of demo
//! `Section`s. The central page frame renders the title, lead, group
//! overline, status badge, and the `Usage` panel, so these bodies never
//! render their own title/lead/scroll wrapper.

use std::rc::Rc;

use runtime_core::{ui, Element, Length, StyleRules, Tokenized};
use icons_lucide::{DOWNLOAD, HEART, PENCIL, PLUS, SEARCH, SETTINGS, STAR, TRASH_2, X};
use idea_ui::{
    Avatar, AvatarSize, Button, ButtonSlotStyles, IconButton, IconButtonSize, Link, Stack, StackAlign,
    StackAxis, StackGap, tone, variant, size,
};

use crate::restyles::{DocsButtonVariants, DocsIconButtonVariants};
use idea_ui::{ButtonVariant, IconButtonVariant};

use crate::pages::body;
use crate::shell::{Callout, CodePanel, DemoSurface, Prop, PropsTable, Section, H3, P};

// =============================================================================
// Button
// =============================================================================

pub fn button() -> Element {
    body(vec![
        ui! {
            Section(title = "Variants × tones".to_string()) {
                P(content = "Four surface treatments — Filled, Soft, Outlined, Ghost — each \
                    pairing with any of the seven tones. Here are the variants on the \
                    Primary tone:".to_string())
                DemoSurface { button_variant_row() }
                P(content = "And a row of all seven tones, Filled:".to_string())
                DemoSurface { button_tone_row() }
            }
        },
        ui! {
            Section(title = "Gradient · glow".to_string()) {
                P(content = "`variant::Gradient` fills the button with the theme's accent \
                    gradient (`effect-gradient-*`), and a Filled or Gradient button casts its \
                    tone's glow (`effect-glow-*`) while hovered or pressed. Light and Dark \
                    leave the glows transparent; switch the header to Cyber to light them.".to_string())
                DemoSurface { button_gradient_row() }
                P(content = "Gradient is opt-in — every built-in variant multiplies each \
                    Button's appearance arms — so an app registers it at boot:".to_string())
                CodePanel(src = GRADIENT_OPT_IN.to_string())
            }
        },
        ui! {
            Section(title = "Sizes".to_string()) {
                P(content = "Sm / Md / Lg drive padding and font scale together.".to_string())
                DemoSurface { button_size_row() }
                P(content = "Every size keeps its natural size at every width. On a phone (below the \
                    `Md` breakpoint) the button takes presses in an area of at least 44 x 44 pt \
                    (`min_hit_size` of `idea_ui::touch::MIN_TOUCH_TARGET_PX`): nothing moves and nothing \
                    is drawn. It ships as build-time CSS (`@media` on web) like every other arm. Opt one \
                    button out with the root slot override, or every Button with a restyle:".to_string())
                CodePanel(src = TOUCH_OPT_OUT.to_string())
            }
        },
        ui! {
            Section(title = "Accessible name".to_string()) {
                P(content = "A glyph label says nothing to a screen reader. `accessibility_label` \
                    names the button — what VoiceOver / TalkBack announce and what a robot \
                    `label = …` query finds — without changing what's drawn.".to_string())
                DemoSurface { button_named_row() }
                CodePanel(src = r##"Button(
    label = "⌫",
    accessibility_label = Some("Backspace".into()),
    variant = variant::Ghost,
    on_click = backspace,
)"##.to_string())
            }
        },
        ui! {
            Section(title = "Your own variant".to_string()) {
                P(content = "Button's variant axis is open. `axis_values!` names a new value — \
                    `ButtonVariant::Raised`, its key derived from the name — and one restyle at boot gives it a look — here a tone-aware recipe, \
                    rendered over every tone the way the built-ins are, so `tone = …` still picks \
                    the fill. The restyle composes into Button's sheets, so the new arms premint \
                    like the built-in ones.".to_string())
                DemoSurface { button_custom_row() }
                CodePanel(src = CUSTOM_VARIANT.to_string())
            }
        },
        ui! {
            Section(title = "Restyling".to_string()) {
                P(content = "Button's styled sections are slots of `ButtonStyles`: `root` (the box), \
                    `label` and `icon`. A restyle at boot changes a slot for every Button in the \
                    app; the `styles` prop overrides a slot on one Button.".to_string())
                DemoSurface { button_restyled_row() }
                CodePanel(src = RESTYLE.to_string())
            }
        },
        ui! {
            Section(title = "With icon · loading · disabled".to_string()) {
                P(content = "A leading or trailing icon sits inline with the label; \
                    `disabled` dims the surface and blocks the press.".to_string())
                DemoSurface { button_state_row() }
            }
        },
        ui! {
            Section(title = "Props".to_string()) {
                PropsTable(rows = vec![
                    Prop { name: "label",         ty: "Reactive<String>",      desc: "Button text. Static or reactive." },
                    Prop { name: "on_click",      ty: "Rc<dyn Fn()>",          desc: "Callback fired on press." },
                    Prop { name: "tone",          ty: "ToneRef",               desc: "Semantic palette. Default: Primary." },
                    Prop { name: "variant",       ty: "ButtonVariant",         desc: "Filled / Soft / Outlined / Ghost (a `variant::*` marker converts), Gradient once opted in, or an app value. Default: Filled." },
                    Prop { name: "size",          ty: "ButtonSize",            desc: "Sm / Md / Lg (a `size::*` marker converts). Default: Md." },
                    Prop { name: "shape",         ty: "ButtonShape",           desc: "Sm / Md / Lg / Pill (a `shape::*` marker converts). Default: Md." },
                    Prop { name: "styles",        ty: "ButtonSlotStyles",      desc: "Per-instance overrides of the root / label / icon slots." },
                    Prop { name: "disabled",      ty: "bool",                  desc: "Blocks the press and dims the surface. Default: false." },
                    Prop { name: "loading",       ty: "bool",                  desc: "Swaps the leading slot for a spinner and blocks the press (reads as busy, not off). Default: false." },
                    Prop { name: "leading_icon",  ty: "Option<IconData>",      desc: "Vector icon rendered before the label. Inherits the label color." },
                    Prop { name: "trailing_icon", ty: "Option<IconData>",      desc: "Vector icon rendered after the label." },
                    Prop { name: "block",         ty: "bool",                  desc: "Stretch to fill the container width (full-bleed CTA). Default: false." },
                    Prop { name: "bind_to",       ty: "Option<Ref<PressableHandle>>", desc: "When Some, fills the given Ref on mount — anchor an overlay/popover to this button." },
                    Prop { name: "test_id", ty: "Option<&'static str>", desc: "Robot / E2E id on the pressable, in every state (a live loading/disabled rebuild re-registers it on the new pressable)." },
                    Prop { name: "accessibility_label", ty: "Option<String>", desc: "Accessible name for screen readers and robot `label` queries, overriding the visible label without changing what's drawn. Default: None." },
                ])
            }
        },
        ui! {
            Section(title = "Recipes".to_string()) {
                H3(content = "Primary action".to_string())
                CodePanel(src = r##"Button(
    label = "Save".into(),
    on_click = save,
    tone = tone::Primary,
    variant = variant::Filled,
)"##.to_string())
                H3(content = "Destructive action".to_string())
                CodePanel(src = r##"Button(
    label = "Delete".into(),
    on_click = confirm_delete,
    tone = tone::Danger,
    variant = variant::Filled,
    leading_icon = Some(icons_lucide::TRASH_2),
)"##.to_string())
            }
        },
        ui! {
            Callout(label = "Static styles, no flicker".to_string()) {
                P(content = "Every (tone, variant, size, shape) tuple is pre-generated as a \
                    className lookup against Button's composed slot sheets — there's no per-button \
                    apply-style closure. Theme swaps update CSS variables in bulk, and 1000 \
                    buttons sharing a tuple share one class.".to_string())
            }
        },
    ])
}

fn button_variant_row() -> Element {
    let on_click: Rc<dyn Fn()> = Rc::new(|| {});
    ui! {
        Stack(axis = StackAxis::Row, wrap = true, gap = StackGap::Md) {
            Button(label = "Filled".to_string(),   on_click = on_click.clone(), tone = tone::Primary, variant = variant::Filled)
            Button(label = "Soft".to_string(),     on_click = on_click.clone(), tone = tone::Primary, variant = variant::Soft)
            Button(label = "Outlined".to_string(), on_click = on_click.clone(), tone = tone::Primary, variant = variant::Outlined)
            Button(label = "Ghost".to_string(),    on_click = on_click,         tone = tone::Primary, variant = variant::Ghost)
        }
    }
}

const GRADIENT_OPT_IN: &str = "ButtonStyles::restyle(|s| {
    s.tone_variant(ButtonVariant::Gradient, &variant::Gradient)
});";

const CUSTOM_VARIANT: &str = r##"// A new value, named like the built-ins (key: "raised"). From the app crate
// it arrives as a trait on idea-ui's type: import the trait to use it.
axis_values! { pub trait AppButtonVariants for ButtonVariant { Raised } }

/// The tone's fill and foreground, lifted by a shadow.
pub struct Raised;
impl Variant for Raised {
    fn key(&self) -> &'static str { ButtonVariant::Raised.key() }
    fn render(&self, ctx: &ResolutionCtx) -> StyleRules {
        let mut s = no_border();
        s.background = Some(ctx.tone.fill_bg(ctx.theme));
        s.color = Some(ctx.tone.fill_fg(ctx.theme));
        s.shadow = Some(Shadow { x: 0.0, y: 3.0, blur: 10.0, color: ctx.theme.effects().shadow.clone() });
        s
    }
}

// At boot, before the first render:
ButtonStyles::restyle(|s| s.tone_variant(ButtonVariant::Raised, &Raised));

// Anywhere:
Button(label = "Raised".into(), on_click = go, tone = tone::Success, variant = ButtonVariant::Raised)"##;

const RESTYLE: &str = r##"// Every Button in the app, once at boot:
ButtonStyles::restyle(|s| {
    s.root().base(|t| StyleRules { border_top_left_radius: Some(t.radius.pill()), ..Default::default() });
});

// One Button:
Button(
    label = "Square".into(),
    on_click = go,
    styles = ButtonSlotStyles::default().root(StyleRules {
        border_top_left_radius: Some(Length::Px(0.0).into()),
        // …the other three corners…
        ..Default::default()
    }),
)"##;

fn button_custom_row() -> Element {
    let on_click: Rc<dyn Fn()> = Rc::new(|| {});
    ui! {
        Stack(axis = StackAxis::Row, wrap = true, gap = StackGap::Md) {
            Button(label = "Raised".to_string(),  on_click = on_click.clone(), tone = tone::Primary, variant = ButtonVariant::Raised)
            Button(label = "Success".to_string(), on_click = on_click.clone(), tone = tone::Success, variant = ButtonVariant::Raised)
            Button(label = "Danger".to_string(),  on_click = on_click,         tone = tone::Danger,  variant = ButtonVariant::Raised)
        }
    }
}

fn button_restyled_row() -> Element {
    let on_click: Rc<dyn Fn()> = Rc::new(|| {});
    let square = Some(Tokenized::Literal(Length::Px(0.0)));
    let square_corners = ButtonSlotStyles::default().root(StyleRules {
        border_top_left_radius: square.clone(),
        border_top_right_radius: square.clone(),
        border_bottom_left_radius: square.clone(),
        border_bottom_right_radius: square,
        ..Default::default()
    });
    ui! {
        Stack(axis = StackAxis::Row, wrap = true, gap = StackGap::Md) {
            Button(label = "Theme corners".to_string(), on_click = on_click.clone(), tone = tone::Primary, variant = variant::Soft)
            Button(label = "Square".to_string(), on_click = on_click, tone = tone::Primary, variant = variant::Soft, styles = square_corners)
        }
    }
}

fn button_gradient_row() -> Element {
    let on_click: Rc<dyn Fn()> = Rc::new(|| {});
    ui! {
        Stack(axis = StackAxis::Row, wrap = true, gap = StackGap::Md) {
            Button(label = "Gradient".to_string(), on_click = on_click.clone(), tone = tone::Primary, variant = variant::Gradient)
            Button(label = "Glow".to_string(),     on_click = on_click.clone(), tone = tone::Primary, variant = variant::Filled)
            Button(label = "Info".to_string(),     on_click = on_click.clone(), tone = tone::Info,    variant = variant::Filled)
            Button(label = "Success".to_string(),  on_click = on_click,         tone = tone::Success, variant = variant::Filled)
        }
    }
}

fn button_tone_row() -> Element {
    let on_click: Rc<dyn Fn()> = Rc::new(|| {});
    ui! {
        Stack(axis = StackAxis::Row, wrap = true, gap = StackGap::Sm) {
            Button(label = "Primary".to_string(),   on_click = on_click.clone(), tone = tone::Primary)
            Button(label = "Secondary".to_string(), on_click = on_click.clone(), tone = tone::Secondary)
            Button(label = "Neutral".to_string(),   on_click = on_click.clone(), tone = tone::Neutral)
            Button(label = "Success".to_string(),   on_click = on_click.clone(), tone = tone::Success)
            Button(label = "Danger".to_string(),    on_click = on_click.clone(), tone = tone::Danger)
            Button(label = "Warning".to_string(),   on_click = on_click.clone(), tone = tone::Warning)
            Button(label = "Info".to_string(),      on_click = on_click,         tone = tone::Info)
        }
    }
}

fn button_size_row() -> Element {
    let on_click: Rc<dyn Fn()> = Rc::new(|| {});
    ui! {
        Stack(axis = StackAxis::Row, wrap = true, gap = StackGap::Md) {
            Button(label = "Small".to_string(),  on_click = on_click.clone(), size = size::Sm)
            Button(label = "Medium".to_string(), on_click = on_click.clone(), size = size::Md)
            Button(label = "Large".to_string(),  on_click = on_click,         size = size::Lg)
        }
    }
}

const TOUCH_OPT_OUT: &str = r##"use idea_ui::touch::no_tap_area;

// One Button:
Button(label = "Compact".into(), on_click = go, styles = ButtonSlotStyles::default().root(no_tap_area()))

// Every Button, once at boot:
ButtonStyles::restyle(|s| { s.root().base(|_| no_tap_area()); });"##;

fn button_named_row() -> Element {
    let on_click: Rc<dyn Fn()> = Rc::new(|| {});
    ui! {
        Stack(axis = StackAxis::Row, wrap = true, gap = StackGap::Md) {
            Button(label = "⌫".to_string(), accessibility_label = Some("Backspace".to_string()), on_click = on_click.clone(), variant = variant::Ghost)
            Button(label = "✓".to_string(), accessibility_label = Some("Confirm".to_string()), on_click = on_click, variant = variant::Soft)
        }
    }
}

fn button_state_row() -> Element {
    let on_click: Rc<dyn Fn()> = Rc::new(|| {});
    ui! {
        Stack(axis = StackAxis::Row, wrap = true, gap = StackGap::Md) {
            Button(label = "Download".to_string(), on_click = on_click.clone(), leading_icon = Some(DOWNLOAD))
            Button(label = "Saving".to_string(),   on_click = on_click.clone(), loading = true)
            Button(label = "Disabled".to_string(), on_click = on_click,         disabled = true)
        }
    }
}

// =============================================================================
// IconButton
// =============================================================================

pub fn icon_button() -> Element {
    body(vec![
        ui! {
            Section(title = "Variants".to_string()) {
                P(content = "Square sibling of Button — same four surface treatments, sized \
                    to a glyph or vector icon instead of a label.".to_string())
                DemoSurface { icon_button_variant_row() }
            }
        },
        ui! {
            Section(title = "Sizes".to_string()) {
                P(content = "Sm / Md / Lg map to 24 / 32 / 48 px squares — a closed enum \
                    because the size controls the square footprint. On a phone every size takes \
                    presses in an area of at least 44 x 44 pt, as on Button: below the `Md` breakpoint the square \
                    carries a `min_hit_size` of `idea_ui::touch::MIN_TOUCH_TARGET_PX`, and its box stays \
                    its size. Opt one out with `styles = IconButtonSlotStyles::default().root(no_tap_area())`.".to_string())
                DemoSurface { icon_button_size_row() }
            }
        },
        ui! {
            Section(title = "Tones".to_string()) {
                P(content = "The same seven-tone palette as Button, here Filled.".to_string())
                DemoSurface { icon_button_tone_row() }
            }
        },
        ui! {
            Section(title = "Your own variant".to_string()) {
                P(content = "`IconButtonStyles::restyle(|s| s.tone_variant(VALUE, &Recipe))` gives an \
                    app variant a recipe's look over every tone, with the hover / press feedback, \
                    the glyph's foreground and the `selected` accent — the same helper as Button's, \
                    so one recipe styles both. Here the Raised recipe from Button:".to_string())
                DemoSurface { icon_button_custom_row() }
                CodePanel(src = ICON_CUSTOM_VARIANT.to_string())
            }
        },
        ui! {
            Section(title = "Props".to_string()) {
                PropsTable(rows = vec![
                    Prop { name: "glyph",    ty: "String",          desc: "Single-character glyph rendered centered. Used when `icon` is None." },
                    Prop { name: "icon",     ty: "Option<IconData>", desc: "Vector (Lucide) icon. Wins over `glyph` when Some." },
                    Prop { name: "on_click", ty: "Rc<dyn Fn()>",    desc: "Callback fired on press." },
                    Prop { name: "tone",     ty: "ToneRef",         desc: "Semantic palette. Default: Neutral." },
                    Prop { name: "variant",  ty: "IconButtonVariant",      desc: "Filled / Soft / Outlined / Ghost. Default: Filled." },
                    Prop { name: "size",     ty: "IconButtonSize",  desc: "Sm / Md / Lg — closed enum (square footprint)." },
                    Prop { name: "selected", ty: "bool",            desc: "Paints the tone's accent fill (the active-toggle / selected-tool look). Default: false." },
                    Prop { name: "disabled", ty: "bool",            desc: "Blocks the press and dims the button. Default: false." },
                    Prop { name: "test_id", ty: "Option<&'static str>", desc: "Robot / E2E id on the pressable (not the tooltip wrapper)." },
                ])
            }
        },
    ])
}

const ICON_CUSTOM_VARIANT: &str = r##"axis_values! { pub trait AppIconButtonVariants for IconButtonVariant { Raised } }

// At boot — `Raised` is the recipe from Button's "Your own variant":
IconButtonStyles::restyle(|s| s.tone_variant(IconButtonVariant::Raised, &Raised));

// Anywhere:
IconButton(icon = Some(PLUS), on_click = add, tone = tone::Success, variant = IconButtonVariant::Raised)"##;

fn icon_button_custom_row() -> Element {
    let on_click: Rc<dyn Fn()> = Rc::new(|| {});
    ui! {
        Stack(axis = StackAxis::Row, wrap = true, gap = StackGap::Md) {
            IconButton(icon = Some(PLUS),    on_click = on_click.clone(), tone = tone::Primary, variant = IconButtonVariant::Raised)
            IconButton(icon = Some(HEART),   on_click = on_click.clone(), tone = tone::Success, variant = IconButtonVariant::Raised)
            IconButton(icon = Some(TRASH_2), on_click = on_click.clone(), tone = tone::Danger,  variant = IconButtonVariant::Raised)
            IconButton(icon = Some(STAR),    on_click = on_click,         tone = tone::Primary, variant = IconButtonVariant::Raised, selected = true)
        }
    }
}

fn icon_button_variant_row() -> Element {
    let on_click: Rc<dyn Fn()> = Rc::new(|| {});
    ui! {
        Stack(axis = StackAxis::Row, wrap = true, gap = StackGap::Md) {
            IconButton(icon = Some(HEART),    on_click = on_click.clone(), tone = tone::Primary, variant = variant::Filled)
            IconButton(icon = Some(STAR),     on_click = on_click.clone(), tone = tone::Primary, variant = variant::Soft)
            IconButton(icon = Some(PENCIL),   on_click = on_click.clone(), tone = tone::Primary, variant = variant::Outlined)
            IconButton(icon = Some(SETTINGS), on_click = on_click,         tone = tone::Primary, variant = variant::Ghost)
        }
    }
}

fn icon_button_size_row() -> Element {
    let on_click: Rc<dyn Fn()> = Rc::new(|| {});
    ui! {
        Stack(axis = StackAxis::Row, wrap = true, gap = StackGap::Md) {
            IconButton(icon = Some(SEARCH), on_click = on_click.clone(), size = IconButtonSize::Sm)
            IconButton(icon = Some(SEARCH), on_click = on_click.clone(), size = IconButtonSize::Md)
            IconButton(icon = Some(SEARCH), on_click = on_click,         size = IconButtonSize::Lg)
        }
    }
}

fn icon_button_tone_row() -> Element {
    let on_click: Rc<dyn Fn()> = Rc::new(|| {});
    ui! {
        Stack(axis = StackAxis::Row, wrap = true, gap = StackGap::Sm) {
            IconButton(icon = Some(PLUS),    on_click = on_click.clone(), tone = tone::Primary)
            IconButton(icon = Some(STAR),    on_click = on_click.clone(), tone = tone::Secondary)
            IconButton(icon = Some(PENCIL),  on_click = on_click.clone(), tone = tone::Neutral)
            IconButton(icon = Some(HEART),   on_click = on_click.clone(), tone = tone::Success)
            IconButton(icon = Some(TRASH_2), on_click = on_click.clone(), tone = tone::Danger)
            IconButton(icon = Some(X),       on_click = on_click,         tone = tone::Warning)
        }
    }
}

// =============================================================================
// Link
// =============================================================================

pub fn link() -> Element {
    body(vec![
        ui! {
            Section(title = "Standalone".to_string()) {
                P(content = "A styled link to a URL. On web it renders a real \
                    `<a href target=\"_blank\" rel=\"noopener\">`; on native it hands the \
                    URL to the platform opener.".to_string())
                DemoSurface {
                    Stack(gap = StackGap::Sm) {
                        Link(label = "Read the docs".to_string(),    url = "https://example.com/docs".to_string())
                        Link(label = "lucide.dev/icons".to_string(), url = "https://lucide.dev/icons".to_string())
                        Link(label = "Email support".to_string(),    url = "mailto:support@example.com".to_string())
                    }
                }
            }
        },
        ui! {
            Section(title = "Inline".to_string()) {
                P(content = "Drop a Link inside a row of text to weave it into a sentence.".to_string())
                DemoSurface {
                    // Baseline-align so the Link sits on the prose's text
                    // baseline instead of being centered/top-aligned in the row.
                    Stack(axis = StackAxis::Row, wrap = true, gap = StackGap::Xs, align = StackAlign::Baseline) {
                        P(content = "By continuing you agree to the".to_string())
                        Link(label = "terms of service".to_string(), url = "https://example.com/terms".to_string())
                        P(content = ".".to_string())
                    }
                }
            }
        },
        ui! {
            Section(title = "In-app action".to_string()) {
                P(content = "`on_press` makes the link run an action instead of opening a URL — \
                    \"Show 1 archived\", \"Undo\", \"Edit\". It is drawn as underlined text in \
                    the body color, and it is a button to assistive tech (an action is not \
                    navigation): Tab reaches it and Enter or Space presses it.".to_string())
                DemoSurface { link_action_demo() }
                CodePanel(src = LINK_ACTION.to_string())
            }
        },
        ui! {
            Section(title = "Props".to_string()) {
                PropsTable(rows = vec![
                    Prop { name: "label",    ty: "Reactive<String>",     desc: "Link text. Static or reactive." },
                    Prop { name: "url",      ty: "String",               desc: "Destination URL (https:, mailto:, tel:, …). Ignored when `on_press` is set." },
                    Prop { name: "on_press", ty: "Option<Rc<dyn Fn()>>", desc: "Run this on press instead of opening a URL. Renders as a button to assistive tech." },
                    Prop { name: "test_id",  ty: "Option<&'static str>", desc: "Robot / E2E id on the interactive node (the <a>, or the action's pressable)." },
                ])
            }
        },
        ui! {
            Callout(label = "In-app route navigation".to_string()) {
                P(content = "`Link` opens a URL or runs an action. For in-app route navigation \
                    use the framework's lowercase `link(&route, params, children)` primitive \
                    directly — it needs a typed Route, which is app-specific.".to_string())
            }
        },
    ])
}

const LINK_ACTION: &str = r##"let archived = signal(1);
let shown = signal(false);
Link(
    label = rx!(if shown.get() { "Hide archived".to_string() } else { format!("Show {} archived", archived.get()) }),
    on_press = Some(Rc::new(move || shown.set(!shown.get())) as Rc<dyn Fn()>),
)"##;

fn link_action_demo() -> Element {
    let shown = runtime_core::signal(false);
    let toggle: Rc<dyn Fn()> = Rc::new(move || shown.set(!shown.get()));
    ui! {
        Stack(gap = StackGap::Sm) {
            Link(
                label = runtime_core::rx!(if shown.get() { "Hide archived".to_string() } else { "Show 1 archived".to_string() }),
                on_press = Some(toggle),
                test_id = Some("link-action-demo"),
            )
            if shown.get() {
                P(content = "Archived: Night shift crew (2025)".to_string())
            }
        }
    }
}

// =============================================================================
// Avatar
// =============================================================================

pub fn avatar() -> Element {
    body(vec![
        ui! {
            Section(title = "Sizes".to_string()) {
                P(content = "Xs / Sm / Md / Lg / Xl map to 24 / 32 / 40 / 56 / 80 px \
                    diameters.".to_string())
                DemoSurface { avatar_size_row() }
            }
        },
        ui! {
            Section(title = "Content".to_string()) {
                P(content = "Renders the `src` image when set, otherwise the `initials` on a \
                    `tone`-tinted disc.".to_string())
                DemoSurface { avatar_content_row() }
            }
        },
        ui! {
            Section(title = "Palette".to_string()) {
                P(content = "`tone` takes any tone. For an avatar the usual pick is one of the \
                    twelve palette hues — plain colors with no semantic meaning, so a red avatar \
                    doesn't read as an error. `variant` picks the treatment: Soft (the default — \
                    a tinted disc with hue-colored initials) or Filled (a solid disc with \
                    contrasting initials). Every hue's initials are legible on its own \
                    background, in both themes.".to_string())
                DemoSurface { avatar_palette_rows() }
                CodePanel(src = r##"Avatar(initials = "AL", tone = tone::Violet)
Avatar(initials = "AL", tone = tone::Violet, variant = variant::Filled)"##.to_string())
            }
        },
        ui! {
            Section(title = "A stable color per user".to_string()) {
                P(content = "`tone::palette_from_seed` hashes any string — a user id, an email — \
                    to one of the twelve hues. The same seed always gives the same hue, on every \
                    platform and build, so each person keeps their color.".to_string())
                DemoSurface { avatar_seeded_row() }
                CodePanel(src = r##"Avatar(initials = user.initials(), tone = tone::palette_from_seed(&user.id))"##.to_string())
            }
        },
        ui! {
            Section(title = "Group".to_string()) {
                P(content = "Place avatars in a row to form a stacked group — e.g. \
                    collaborators on a document.".to_string())
                DemoSurface { avatar_group_row() }
            }
        },
        ui! {
            Section(title = "Props".to_string()) {
                PropsTable(rows = vec![
                    Prop { name: "src",      ty: "Option<ImageSource>", desc: "Optional image (URL or bundled asset). When Some, an Image renders and initials are hidden." },
                    Prop { name: "initials", ty: "Reactive<String>",    desc: "Fallback text rendered when src is None." },
                    Prop { name: "tone",     ty: "ToneRef",             desc: "Disc color: a palette hue (tone::Blue, tone::palette_from_seed(..)) or a semantic tone. Default Neutral." },
                    Prop { name: "variant",  ty: "AvatarVariant",          desc: "Soft (default), Filled, Outlined or Ghost." },
                    Prop { name: "size",     ty: "AvatarSize",          desc: "Xs / Sm / Md / Lg / Xl." },
                ])
            }
        },
        ui! {
            Callout(label = "Palette hues vs. semantic tones".to_string()) {
                P(content = "Semantic tones (Primary, Danger, …) mean something, and a theme \
                    may retint them. Palette hues are just colors: they come from the theme's \
                    separate `palette` block, so retinting `danger` never recolors your red \
                    avatars. Tag and Chip take the hues too.".to_string())
            }
        },
    ])
}

fn avatar_size_row() -> Element {
    ui! {
        Stack(axis = StackAxis::Row, wrap = true, gap = StackGap::Md) {
            Avatar(initials = "XS".to_string(), tone = tone::Indigo, size = AvatarSize::Xs)
            Avatar(initials = "SM".to_string(), tone = tone::Indigo, size = AvatarSize::Sm)
            Avatar(initials = "MD".to_string(), tone = tone::Indigo, size = AvatarSize::Md)
            Avatar(initials = "LG".to_string(), tone = tone::Indigo, size = AvatarSize::Lg)
            Avatar(initials = "XL".to_string(), tone = tone::Indigo, size = AvatarSize::Xl)
        }
    }
}

fn avatar_content_row() -> Element {
    ui! {
        Stack(axis = StackAxis::Row, wrap = true, gap = StackGap::Md) {
            Avatar(initials = "AB".to_string(), tone = tone::Blue, size = AvatarSize::Lg)
            Avatar(initials = "CD".to_string(), tone = tone::Green, variant = variant::Filled, size = AvatarSize::Lg)
            Avatar(
                src = Some("https://i.pravatar.cc/120?img=12".into()),
                size = AvatarSize::Lg,
            )
        }
    }
}

fn avatar_group_row() -> Element {
    ui! {
        Stack(axis = StackAxis::Row, wrap = true, gap = StackGap::Xs) {
            Avatar(initials = "AL".to_string(), tone = tone::Indigo, size = AvatarSize::Md)
            Avatar(initials = "BR".to_string(), tone = tone::Pink,   size = AvatarSize::Md)
            Avatar(initials = "CJ".to_string(), tone = tone::Teal,   size = AvatarSize::Md)
            Avatar(initials = "DM".to_string(), tone = tone::Amber,  size = AvatarSize::Md)
        }
    }
}

fn avatar_palette_rows() -> Element {
    ui! {
        Stack(gap = StackGap::Md) {
            Stack(axis = StackAxis::Row, wrap = true, gap = StackGap::Xs) {
                for (key, hue) in tone::palette_hues() {
                    Avatar(initials = key[..2].to_string(), tone = hue, size = AvatarSize::Md)
                }
            }
            Stack(axis = StackAxis::Row, wrap = true, gap = StackGap::Xs) {
                for (key, hue) in tone::palette_hues() {
                    Avatar(initials = key[..2].to_string(), tone = hue, variant = variant::Filled, size = AvatarSize::Md)
                }
            }
        }
    }
}

fn avatar_seeded_row() -> Element {
    ui! {
        Stack(axis = StackAxis::Row, wrap = true, gap = StackGap::Xs) {
            for (initials, seed) in [
                ("AL", "ada@idealyst.dev"),
                ("GH", "grace@idealyst.dev"),
                ("AT", "alan@idealyst.dev"),
                ("KJ", "katherine@idealyst.dev"),
                ("ML", "margaret@idealyst.dev"),
                ("DR", "dennis@idealyst.dev"),
            ] {
                Avatar(initials = initials.to_string(), tone = tone::palette_from_seed(seed), size = AvatarSize::Md)
            }
        }
    }
}

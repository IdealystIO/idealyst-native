//! CrewForge #3638: at a 390-wide web viewport a default-size Button was
//! reported 34 pt tall, under the 44 pt touch floor. CrewForge moves the
//! release to `Sm` at boot (`set_touch_target_release(Breakpoint::Sm)`)
//! and restyles Button (a `size: sm` compound, a lighter label), and its
//! dialog footers pass a live `block` (`dialog_block()`, an `rx!`).
//!
//! This renders that configuration through SSR, which lowers styles to CSS
//! through the same path as the web backend (`apply_styled_variants`:
//! a base class plus `@media (min-width: …)` overlays, `css::class_rule_group`),
//! and pins what a browser gets for every Button shape there: the floor on
//! the box's base class and its release at the `Sm` threshold (640), for
//! a static Button and for each live structural prop.
//!
//! The Button half of the report does not reproduce here or in a browser
//! (the docs site's Buttons measure 44 at 390); the IconButton half did,
//! and is `icon_button::regression_3638_icon_button_meets_the_touch_floor_on_phones_only`.

use idea_ui::{install_idea_theme, light_theme, Button, ButtonStyles};
use runtime_core::{rx, signal, ui, view, IntoElement, StyleRules};

/// The `class` of the pressable box whose label is `label`.
fn box_class<'a>(html: &'a str, label: &str) -> &'a str {
    let at = html.find(&format!(">{label}</span>")).unwrap_or_else(|| panic!("no {label} button:\n{html}"));
    let open = html[..at].rfind("<div role=\"button\"").expect("the label sits in a pressable box");
    let tag = &html[open..at];
    let start = tag.find("class=\"").expect("the box is classed") + "class=\"".len();
    let class = &tag[start..];
    &class[..class.find('"').unwrap()]
}

#[test]
fn buttons_carry_the_floor_in_css_with_an_sm_release() {
    let page = backend_ssr::newcore::render_path("/", || {
        install_idea_theme(light_theme());
        ButtonStyles::restyle(|s| {
            s.root().raw_compound(
                &[("size", "sm")],
                StyleRules {
                    min_height: Some(runtime_core::Tokenized::Literal(runtime_core::Length::Px(32.0))),
                    ..Default::default()
                },
            );
            s.label().base(|_| StyleRules { font_weight: Some(runtime_core::FontWeight::Medium), ..Default::default() });
        });
        idea_ui::touch::set_touch_target_release(runtime_core::Breakpoint::Sm);
        let busy = signal(false);
        let wide = signal(true);
        view(vec![
            ui! { Button(label = "static") },
            ui! { Button(label = "loading-live", loading = busy) },
            ui! { Button(label = "block-live", block = rx!(wide.get())) },
            ui! { Button(label = "disabled-live", disabled = busy) },
        ])
        .into_element()
    });
    let sm = runtime_core::breakpoints().sm_min;
    for label in ["static", "loading-live", "block-live", "disabled-live"] {
        let class = box_class(&page.html, label);
        let base = page
            .head_css
            .split('}')
            .find(|rule| rule.trim_start().starts_with(&format!(".{class}{{")))
            .unwrap_or_else(|| panic!("{label}: no base rule for .{class}"));
        assert!(
            base.contains("min-width: 44px") && base.contains("min-height: 44px"),
            "{label}: the base class floors the box: {base}"
        );
        let release = format!("@media (min-width: {sm}px) {{ .{class} {{ min-width: auto; min-height: auto }} }}");
        assert!(page.head_css.contains(&release), "{label}: released at Sm, `{release}`");
    }
}

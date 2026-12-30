//! #4276: the form a phone `PageHeader` draws its primary in —
//! `PhonePrimary`, set for the app with `install_layout_defaults` and for
//! one header with `phone_primary`. Each form is held against the
//! `IconButton` it says it is, node by node and style by style.
//!
//! Each test installs what it needs: the installed defaults are per thread,
//! and the harness may run tests on one.

mod common;

use std::rc::Rc;

use common::{lay_out, Laid};
use idea_ui::{tone, variant, IconButton, IconButtonSize, IconButtonVariant, ToneRef};
use idea_ui_layout::{install_layout_defaults, Action, LayoutDefaults, PageHeader, PhonePrimary};
use runtime_core::{ui, Element};

const PHONE: f32 = 390.0;
const DESKTOP: f32 = 1440.0;
const ADD: &str = "Add project";

fn noop() -> Rc<dyn Fn()> {
    Rc::new(|| {})
}

fn add() -> Action {
    Action::new(ADD, noop()).icon(icons_lucide::PLUS).primary()
}

fn install(phone_primary: PhonePrimary) {
    install_layout_defaults(LayoutDefaults { phone_primary });
}

fn header(action: Action, form: Option<PhonePrimary>) -> Element {
    ui! { PageHeader(title = "Projects".to_string(), actions = vec![action.clone()], phone_primary = form) }
}

/// What `node` draws: its size, then every node in it with its style.
fn drawn(laid: &Laid, node: u32) -> String {
    fn walk(laid: &Laid, node: u32, depth: usize, out: &mut String) {
        out.push_str(&format!(
            "{depth} {} {:?}\n",
            laid.h.kind_of(node).unwrap_or_default(),
            laid.styles.get(&node)
        ));
        for child in laid.h.children_of(node) {
            walk(laid, child, depth + 1, out);
        }
    }
    let frame = laid.frames[&node];
    let mut out = format!("{} x {}\n", frame.width, frame.height);
    walk(laid, node, 0, &mut out);
    out
}

/// What the control named `label` draws.
fn look(laid: &Laid, label: &str) -> String {
    let node = laid
        .h
        .shared
        .a11y
        .borrow()
        .iter()
        .find(|(_, (props, _))| props.label.as_deref() == Some(label))
        .map(|(n, _)| *n)
        .unwrap_or_else(|| panic!("no control named {label:?}:\n{}", laid.h.tree(laid.root)));
    drawn(laid, node)
}

/// The `IconButton` a phone form is documented to be.
fn icon_button(form: IconButtonVariant, tone: ToneRef) -> String {
    let laid = lay_out(PHONE, 800.0, move || {
        ui! {
            view {
                IconButton(
                    icon = Some(icons_lucide::PLUS),
                    label = Some(ADD.to_string()),
                    on_click = noop(),
                    variant = form.clone(),
                    tone = tone.clone(),
                    size = IconButtonSize::Md,
                )
            }
        }
    });
    look(&laid, ADD)
}

/// The primary of a phone header built with `installed` as the app's choice.
fn phone_primary(installed: PhonePrimary, action: Action, form: Option<PhonePrimary>) -> String {
    let laid = lay_out(PHONE, 800.0, move || {
        install(installed);
        header(action, form)
    });
    look(&laid, ADD)
}

fn filled() -> String {
    icon_button(variant::Filled.into(), tone::Primary.into())
}

fn bare() -> String {
    icon_button(variant::Ghost.into(), tone::Primary.into())
}

#[test]
fn a_phone_primary_is_filled_until_the_app_says_otherwise() {
    assert_ne!(filled(), bare(), "the two forms can be told apart here");
    let laid = lay_out(PHONE, 800.0, || header(add(), None));
    assert_eq!(look(&laid, ADD), filled());
    assert_eq!(LayoutDefaults::default().phone_primary, PhonePrimary::Filled);
}

#[test]
fn the_app_wide_bare_form_is_a_ghost_button_in_the_primary_tone_and_the_same_size() {
    let drawn = phone_primary(PhonePrimary::Bare, add(), None);
    assert_eq!(drawn, bare());
    assert_ne!(drawn, icon_button(variant::Ghost.into(), tone::Neutral.into()), "not the neutral kept glyphs' look");
    assert_eq!(drawn.lines().next(), filled().lines().next(), "the same tap area");
}

#[test]
fn a_bare_primary_keeps_the_tone_its_action_sets() {
    let drawn = phone_primary(PhonePrimary::Bare, add().tone(tone::Danger), None);
    assert_eq!(drawn, icon_button(variant::Ghost.into(), tone::Danger.into()));
}

#[test]
fn a_headers_own_form_wins_over_the_apps() {
    assert_eq!(phone_primary(PhonePrimary::Bare, add(), Some(PhonePrimary::Filled)), filled());
    assert_eq!(phone_primary(PhonePrimary::Filled, add(), Some(PhonePrimary::Bare)), bare());
}

/// From 640 the primary is the labelled button whichever form is chosen:
/// the whole header draws the same.
#[test]
fn the_wide_header_is_the_same_under_either_form() {
    let wide = |installed: PhonePrimary, form: Option<PhonePrimary>| {
        let laid = lay_out(DESKTOP, 800.0, move || {
            install(installed);
            header(add(), form)
        });
        assert!(laid.find(&format!("text \"{ADD}")).is_some(), "labelled:\n{}", laid.h.tree(laid.root));
        drawn(&laid, laid.root)
    };
    let default = wide(PhonePrimary::Filled, None);
    assert_eq!(wide(PhonePrimary::Bare, None), default);
    assert_eq!(wide(PhonePrimary::Filled, Some(PhonePrimary::Bare)), default);
}

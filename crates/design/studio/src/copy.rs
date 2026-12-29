//! **Copy for your agent** (spec 3868 UI-14): one button, everywhere the
//! studio hands text to the agent. It says "Copied" for two seconds; when
//! the clipboard refuses, a toast shows the text to select by hand.

use std::rc::Rc;

use icons_lucide::{CHECK, COPY};
use idea_ui::{push_toast_node, variant, Button, ButtonSize, Field, Stack, StackGap, Typography, TypographyKind};
use runtime_core::{component, effect, rx, signal, ui, Element, IconData, Reactive};

use crate::labels::DesignLabels;

/// How long the button says it copied.
const COPIED_MS: i32 = 2000;

/// Put `text` on the clipboard and run `done`; a refusal shows the text in
/// a toast. A caller torn down meanwhile says nothing.
pub(crate) fn copy_then(text: String, refused: String, done: impl FnOnce() + 'static) {
    let write = text.clone();
    runtime_core::spawn_then(async move { clipboard::set_text(&write).await.is_ok() }, move |put| {
        if put {
            done();
        } else {
            push_toast_node(move |_| {
                ui! { RefusedCopy(title = refused.clone(), text = text.clone()) }
            });
        }
    });
}

/// The text to select by hand.
#[component]
fn RefusedCopy(#[prop(static)] title: String, #[prop(static)] text: String) -> Element {
    let value = signal(text);
    ui! {
        Stack(gap = StackGap::Xs) {
            Typography(content = title.clone(), kind = TypographyKind::BodySm)
            Field(value = value, disabled = true, accessibility_label = Some(title.clone()))
        }
    }
}

/// The button. `text` is read at each press, so it is what the page shows
/// then.
#[component]
pub(crate) fn CopyForAgent(
    #[prop(required, static)] text: Rc<dyn Fn() -> String>,
    #[prop(static)] labels: DesignLabels,
    test_id: Option<&'static str>,
) -> Element {
    let copied = signal(false);
    effect!({
        if copied.get() {
            runtime_core::after_ms_scoped(COPIED_MS, move || copied.set(false));
        }
    });
    let label = {
        let (idle, done) = (labels.copy.clone(), labels.copied.clone());
        rx!(if copied.get() { done.clone() } else { idle.clone() })
    };
    let icon: Reactive<Option<IconData>> = rx!(Some(if copied.get() { CHECK } else { COPY })).into();
    let refused = labels.copy_failed.clone();
    let press: Rc<dyn Fn()> = Rc::new(move || copy_then(text(), refused.clone(), move || copied.set(true)));
    ui! {
        Button(label = label, on_click = press, variant = variant::Outlined, size = ButtonSize::Sm, leading_icon = icon, test_id = test_id)
    }
}

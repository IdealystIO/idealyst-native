//! One write to a signal, from the handler to whatever reads it.

use docs_kit::theme::{mark, on_mark};
use docs_kit::{figure_caption, figure_playing};
use icons_lucide::ARROW_RIGHT;
use idea_theme::IdeaThemeRef;
use idealyst::{
    after_ms_scoped, component, component_styles, effect, memo, signal, ui, view, AlignItems, Element, FlexDirection,
    FontWeight, IntoElement, JustifyContent, TextAlign, Transform,
};

const CAPTIONS: [&str; 3] = [
    "The handler writes to count.",
    "idealyst looks up what has read count.",
    "The text and the effect that read count run again.",
];
const HANDLER: usize = 0;
const SIGNAL: usize = 1;
const READERS: usize = 2;
const STEP_MS: i32 = 1500;

/// A handler writes to `count`. Its two readers run again, and a reader of
/// `name` doesn't.
#[component]
pub fn SignalWrite() -> Element {
    let playing = figure_playing();
    let caption = figure_caption(CAPTIONS[READERS]);
    // The last step first: a figure that never moves shows how it ends.
    let step = signal(READERS);
    effect!({
        let now = step.get();
        caption(CAPTIONS[now]);
        if playing.get() {
            after_ms_scoped(STEP_MS, move || step.set((now + 1) % CAPTIONS.len()));
        }
    });

    let handler_ran = memo(move || step.get() == HANDLER);
    let signal_ran = memo(move || step.get() == SIGNAL);
    let readers_ran = memo(move || step.get() == READERS);
    let drawing = ui! {
        view(style = SignalWriteStyles::rows()) {
            view(style = SignalWriteStyles::chain()) {
                view(style = SignalWriteStyles::column()) {
                    Part(name = "Handler", code = "count.set(1)", lit = handler_ran)
                }
                Arrow()
                view(style = SignalWriteStyles::column()) {
                    Part(name = "Signal", code = "count", lit = signal_ran)
                }
                Arrow()
                view(style = SignalWriteStyles::column()) {
                    Part(name = "Text", code = "Pressed {count} times", lit = readers_ran)
                    Part(name = "Effect", code = "count.get()", lit = readers_ran)
                }
            }
            view(style = SignalWriteStyles::chain()) {
                // Empty, so that this row's boxes stand under the first row's.
                view(style = SignalWriteStyles::column())
                view(style = SignalWriteStyles::under_arrow())
                view(style = SignalWriteStyles::column()) {
                    Part(name = "Signal", code = "name")
                }
                Arrow()
                view(style = SignalWriteStyles::column()) {
                    Part(name = "Text", code = "Hello, {name}")
                }
            }
        }
    };
    // Its own width decides which way the arrows run.
    // idealyst-lint-disable-next-line prefer-ui-macro -- `ui!` has no `container`
    view(vec![drawing]).container().into_element()
}

component_styles! {
    pub SignalWrite<IdeaThemeRef> {
        slot rows { base(t) { flex_direction: FlexDirection::Column, gap: t.spacing.xl() } }
        slot chain {
            base(t) { flex_direction: FlexDirection::Column, align_items: AlignItems::Stretch, gap: t.spacing.sm() }
            container (min_width: 560px)(t) {
                flex_direction: FlexDirection::Row,
                align_items: AlignItems::Center,
                gap: t.spacing.md(),
            }
        }
        slot column {
            base(t) { flex_direction: FlexDirection::Column, gap: t.spacing.sm(), min_width: 0.0 }
            container (min_width: 560px)(_t) { flex_grow: 1.0, flex_basis: 0.0 }
        }
        slot under_arrow {
            base(_t) { min_width: 0.0 }
            container (min_width: 560px)(_t) { width: 20.0 }
        }
    }
}

#[component]
fn Arrow() -> Element {
    ui! {
        view(style = ArrowStyles::root()) {
            icon(data = ARROW_RIGHT, size = 20.0, color = || idea_ui::tokens().color.text_muted().resolve())
        }
    }
}

component_styles! {
    Arrow<IdeaThemeRef> {
        slot root {
            base(_t) {
                width: 20.0,
                flex_shrink: 0.0,
                align_self: idealyst::AlignSelf::Center,
                transform: vec![Transform::Rotate(90.0)],
            }
            container (min_width: 560px)(_t) { transform: vec![Transform::Rotate(0.0)] }
        }
    }
}

/// One box: what it is, and its code.
#[component]
fn Part(name: String, code: String, lit: bool) -> Element {
    ui! {
        view(style = PartStyles::root().lit(lit)) {
            text(style = PartStyles::name().lit(lit)) { name }
            text(style = PartStyles::code().lit(lit)) { code }
        }
    }
}

component_styles! {
    Part<IdeaThemeRef> {
        slot root {
            base(t) {
                flex_direction: FlexDirection::Column,
                justify_content: JustifyContent::Center,
                gap: t.spacing.xs(),
                min_width: 0.0,
                min_height: 64.0,
                padding_vertical: t.spacing.sm(),
                padding_horizontal: t.spacing.md(),
                border_width: 1.0,
                border_color: t.color.border_hover(),
                border_radius: t.radius.md(),
                background: t.color.control(),
            }
            variant lit {
                #[default]
                off(_t) {}
                on(_t) { background: mark() }
            }
            transitions { background: 250ms EaseOut }
        }
        slot name {
            base(t) { font_size: t.typography.caption_size(), text_align: TextAlign::Center, color: t.color.text_muted() }
            variant lit { #[default] off(_t) {} on(_t) { color: on_mark() } }
            transitions { color: 250ms EaseOut }
        }
        slot code {
            base(t) {
                font_size: t.typography.body_sm_size(),
                font_weight: FontWeight::Medium,
                text_align: TextAlign::Center,
                color: t.color.text(),
            }
            variant lit { #[default] off(_t) {} on(_t) { color: on_mark() } }
            transitions { color: 250ms EaseOut }
        }
    }
}

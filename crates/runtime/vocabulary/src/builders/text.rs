//! Text-family builders: `text()`, `button()`.

use runtime_shared::IntoAction;
use runtime_shared::primitives::icon::IconData;
use runtime_shared::styled_text::TextRun;
use runtime_shared::{ButtonHandle, TextHandle};
use runtime_scene::{item, Element};
use runtime_world::{IntoValue, Value};

use crate::prims::{ButtonPrim, PrimCell, TextPrim, TextSourceProp};
use crate::style_attach::IntoStyleProp;

use super::TextContent;

/// Styled-run coercion for [`TextBuilder::runs`]: a `Vec<TextRun>` is a
/// static run list, a `Fn() -> Vec<TextRun>` closure is a reactive one
/// (the binding effect re-runs it when the signals it reads change), and
/// a `Value<Vec<TextRun>>` passes through.
pub trait IntoTextRuns {
    fn into_runs(self) -> Value<Vec<TextRun>>;
}

impl IntoTextRuns for Vec<TextRun> {
    fn into_runs(self) -> Value<Vec<TextRun>> {
        Value::Const(self)
    }
}

impl IntoTextRuns for Value<Vec<TextRun>> {
    fn into_runs(self) -> Value<Vec<TextRun>> {
        self
    }
}

impl<F> IntoTextRuns for F
where
    F: Fn() -> Vec<TextRun> + 'static,
{
    fn into_runs(self) -> Value<Vec<TextRun>> {
        Value::Dyn(Box::new(self))
    }
}

/// Start a `text` — a text leaf. Content via [`content`](TextBuilder::content)
/// (or [`child`](TextBuilder::child), the spelling the macro uses), styled
/// runs via [`runs`](TextBuilder::runs).
pub fn text() -> TextBuilder {
    TextBuilder {
        prim: TextPrim {
            test_id: None,
            content: TextSourceProp::Value(Value::Const(String::new())),
            style: None,
            a11y: Default::default(),
            ref_fill: None,
            selectable: Value::Const(false),
            on_link: None,
        },
    }
}

pub struct TextBuilder {
    prim: TextPrim,
}

impl TextBuilder {
    /// Set the content — anything printable, static or reactive
    /// ([`TextContent`] coercion). An f-string assembly
    /// (`glue::AssembledText`) routes its pre-decomposed `JsBinding`
    /// through here too.
    pub fn content(mut self, content: impl TextContent) -> Self {
        self.prim.content = content.into_content_prop();
        self
    }

    /// Alias of [`content`](Self::content): the macro puts a text tag's
    /// brace block here.
    pub fn child(self, content: impl TextContent) -> Self {
        self.content(content)
    }

    /// Inline-styled runs: ONE text node whose ranges carry their own
    /// style deltas (`create_styled_text`). A `Vec<TextRun>` is static; a
    /// closure returning one is reactive — re-realized in place
    /// (`update_styled_text`) when the signals it reads change. See
    /// [`IntoTextRuns`].
    pub fn runs(mut self, runs: impl IntoTextRuns) -> Self {
        self.prim.content = TextSourceProp::Runs(runs.into_runs());
        self
    }

    pub fn style(mut self, style: impl IntoStyleProp) -> Self {
        self.prim.style = Some(style.into_style_prop());
        self
    }

    pub fn a11y(mut self, a11y: impl Into<crate::a11y_prop::A11yProp>) -> Self {
        self.prim.a11y = a11y.into();
        self
    }

    /// Robot/automation anchor (`test_id = …`): the mount handler
    /// registers this node under `id` in the vocabulary robot registry
    /// (`robot` feature; the slot is inert otherwise).
    pub fn test_id(mut self, id: impl Into<std::borrow::Cow<'static, str>>) -> Self {
        self.prim.test_id = crate::automation_id(id);
        self
    }

    pub fn on_handle(mut self, fill: impl FnOnce(TextHandle) + 'static) -> Self {
        self.prim.ref_fill = Some(Box::new(fill));
        self
    }

    /// Let the reader select and copy the text, with the platform's own
    /// selection (`create_selectable_text`). Live.
    pub fn selectable(mut self, selectable: impl IntoValue<bool>) -> Self {
        self.prim.selectable = selectable.into_value();
        self
    }

    /// Handle this text's link runs ([`TextRun::link`]) yourself: the
    /// handler gets the activated run's target and returns
    /// [`LinkAction::Handled`](runtime_shared::LinkAction::Handled) to stop
    /// there, or [`LinkAction::Open`](runtime_shared::LinkAction::Open) to
    /// let the platform default open it. Without one, every link opens.
    pub fn on_link(mut self, on_link: runtime_shared::styled_text::LinkHandler) -> Self {
        self.prim.on_link = Some(on_link);
        self
    }

    pub fn build(self) -> Element {
        item(PrimCell::new(self.prim), Vec::new())
    }
}

/// Start a `button` — label + press action.
pub fn button() -> ButtonBuilder {
    ButtonBuilder {
        prim: ButtonPrim {
            test_id: None,
            label: Value::Const(String::new()),
            on_press: IntoAction::into_action(|| {}),
            leading_icon: None,
            trailing_icon: None,
            disabled: None,
            style: None,
            a11y: Default::default(),
            ref_fill: None,
        },
    }
}

pub struct ButtonBuilder {
    prim: ButtonPrim,
}

impl ButtonBuilder {
    pub fn label(mut self, label: impl TextContent) -> Self {
        self.prim.label = label.into_content();
        self
    }

    /// The press action. Accepts a plain closure or a full
    /// [`Action`](runtime_shared::Action) (server-fn metadata preserved).
    pub fn on_press(mut self, action: impl IntoAction) -> Self {
        self.prim.on_press = action.into_action();
        self
    }

    /// The icon before the label. Live.
    pub fn leading_icon(mut self, icon: impl IntoValue<IconData>) -> Self {
        self.prim.leading_icon = Some(icon.into_value());
        self
    }

    /// The icon after the label. Live.
    pub fn trailing_icon(mut self, icon: impl IntoValue<IconData>) -> Self {
        self.prim.trailing_icon = Some(icon.into_value());
        self
    }

    pub fn disabled(mut self, disabled: impl IntoValue<bool>) -> Self {
        self.prim.disabled = Some(disabled.into_value());
        self
    }

    pub fn style(mut self, style: impl IntoStyleProp) -> Self {
        self.prim.style = Some(style.into_style_prop());
        self
    }

    pub fn a11y(mut self, a11y: impl Into<crate::a11y_prop::A11yProp>) -> Self {
        self.prim.a11y = a11y.into();
        self
    }

    /// Robot/automation anchor (`test_id = …`): the mount handler
    /// registers this node under `id` in the vocabulary robot registry
    /// (`robot` feature; the slot is inert otherwise).
    pub fn test_id(mut self, id: impl Into<std::borrow::Cow<'static, str>>) -> Self {
        self.prim.test_id = crate::automation_id(id);
        self
    }

    pub fn on_handle(mut self, fill: impl FnOnce(ButtonHandle) + 'static) -> Self {
        self.prim.ref_fill = Some(Box::new(fill));
        self
    }

    pub fn build(self) -> Element {
        item(PrimCell::new(self.prim), Vec::new())
    }
}

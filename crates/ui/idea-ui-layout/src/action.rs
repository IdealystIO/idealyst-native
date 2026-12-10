//! [`Action`] — one verb, in the one shape every layout takes it.

use std::rc::Rc;

use idea_ui::ToneRef;
use runtime_core::{untrack, IconData, Reactive};

/// A verb a person can press: its label, what it does, and how it looks
/// where there is room for less than a labelled button.
///
/// The same value serves a [`PageHeader`](crate::PageHeader)'s actions,
/// an [`ActionBar`](crate::ActionBar) and an
/// [`ActionMenu`](crate::ActionMenu), so a verb that moves between them
/// as the window narrows keeps its label, glyph and handler.
///
/// ```ignore
/// Action::new("Add heading", on_add).icon(PLUS).primary()
/// Action::new("Delete", on_delete).tone(tone::Danger).disabled(rx!(locked.get()))
/// ```
#[derive(Clone)]
pub struct Action {
    pub(crate) label: String,
    pub(crate) icon: Option<IconData>,
    pub(crate) on_press: Rc<dyn Fn()>,
    pub(crate) primary: bool,
    pub(crate) keep_on_phone: bool,
    pub(crate) glyph: bool,
    pub(crate) selected: Option<Reactive<bool>>,
    pub(crate) tone: Option<ToneRef>,
    pub(crate) busy: Option<Reactive<bool>>,
    pub(crate) disabled: Option<Reactive<bool>>,
    pub(crate) test_id: Option<&'static str>,
    /// The verbs a menu verb opens ([`Action::menu`]); empty for a verb
    /// that runs its handler.
    pub(crate) items: Vec<Action>,
}

impl Action {
    /// A verb and its handler.
    pub fn new(label: impl Into<String>, on_press: Rc<dyn Fn()>) -> Self {
        Self {
            label: label.into(),
            icon: None,
            on_press,
            primary: false,
            keep_on_phone: false,
            glyph: false,
            selected: None,
            tone: None,
            busy: None,
            disabled: None,
            test_id: None,
            items: Vec::new(),
        }
    }

    /// A verb that opens a menu of other verbs instead of running one
    /// handler: `Action::menu("Add", vec![Action::new("Unit", add_unit),
    /// Action::new("Type", add_type)]).icon(PLUS).primary()`. Wherever it
    /// is drawn as a button — a header's verb or primary, an action bar —
    /// pressing it opens `items` anchored under it (a phone's action sheet
    /// below `Sm`), on press-down with a mouse, trackpad or pen, so a drag
    /// onto an entry and a release picks it. Folded into a menu itself (a
    /// phone header's ⋮, an [`ActionMenu`](crate::ActionMenu)), its items
    /// stand in its place.
    pub fn menu(label: impl Into<String>, items: Vec<Action>) -> Self {
        debug_assert!(!items.is_empty(), "Action::menu with no items opens an empty menu");
        Self { items, ..Self::new(label, Rc::new(|| {})) }
    }

    /// The verb's glyph: drawn before the label, and ALONE where a
    /// header collapses its primary on a phone.
    pub fn icon(mut self, icon: IconData) -> Self {
        self.icon = Some(icon);
        self
    }

    /// The screen's one filled verb (rule `header-actions`).
    pub fn primary(mut self) -> Self {
        self.primary = true;
        self
    }

    /// On a phone, keep this verb in a [`PageHeader`](crate::PageHeader)'s
    /// row as its glyph alone, before the primary, instead of folding it
    /// into the ⋮ (Search beside +). It needs an [`icon`](Self::icon):
    /// without one it folds as any other verb does. The row holds at most
    /// [`HEADER_MAX_PHONE_GLYPHS`](crate::HEADER_MAX_PHONE_GLYPHS), the
    /// primary's and any [`glyph`](Self::glyph) verb's first, so the title
    /// keeps room; the rest fold. Wide layouts draw it as a labelled
    /// button like the others.
    pub fn keep_on_phone(mut self) -> Self {
        self.keep_on_phone = true;
        self
    }

    /// Draw the verb as its glyph alone at every width: a ghost icon
    /// button named by its label, for a control the screen uses all the
    /// time (a panel's toggle). It needs an [`icon`](Self::icon). A
    /// [`PageHeader`](crate::PageHeader) draws its glyph verbs before its
    /// labelled ones, and on a phone keeps them in the row ahead of any
    /// [`keep_on_phone`](Self::keep_on_phone) verb, as far as
    /// [`HEADER_MAX_PHONE_GLYPHS`](crate::HEADER_MAX_PHONE_GLYPHS) allows;
    /// past that it folds into the ⋮ with its label.
    pub fn glyph(mut self) -> Self {
        debug_assert!(self.icon.is_some(), "Action::glyph needs an icon: call .icon(…) first");
        self.glyph = true;
        self
    }

    /// The verb is ON: a toggle (a panel shown, a filter applied). Its
    /// glyph takes the icon button's selected fill; in a menu or a phone's
    /// sheet its row shows a check. A labelled button does not draw it, so
    /// pair it with [`glyph`](Self::glyph).
    pub fn selected(mut self, selected: impl Into<Reactive<bool>>) -> Self {
        self.selected = Some(selected.into());
        self
    }

    /// The verb's tone: `tone::Danger` for a verb that destroys. A button
    /// takes it, and an action menu's row draws its label and icon in the
    /// tone's ink, anchored or as a phone's sheet.
    pub fn tone(mut self, tone: impl Into<ToneRef>) -> Self {
        self.tone = Some(tone.into());
        self
    }

    /// In flight: the button spins and refuses a second press.
    pub fn busy(mut self, busy: impl Into<Reactive<bool>>) -> Self {
        self.busy = Some(busy.into());
        self
    }

    /// Not available yet (the form is incomplete).
    pub fn disabled(mut self, disabled: impl Into<Reactive<bool>>) -> Self {
        self.disabled = Some(disabled.into());
        self
    }

    /// The robot/E2E id of the control the verb is drawn as.
    pub fn test_id(mut self, id: &'static str) -> Self {
        self.test_id = Some(id);
        self
    }

    /// The verb's label.
    pub fn label(&self) -> &str {
        &self.label
    }

    /// The verbs a [`menu`](Self::menu) verb opens; empty for any other.
    pub fn items(&self) -> &[Action] {
        &self.items
    }

    pub(crate) fn is_menu(&self) -> bool {
        !self.items.is_empty()
    }

    /// `actions` as a menu lists them: each menu verb replaced, in place,
    /// by the verbs it opens.
    pub(crate) fn flatten(actions: &[Action]) -> Vec<Action> {
        let mut out = Vec::with_capacity(actions.len());
        for a in actions {
            if a.is_menu() {
                out.extend(Action::flatten(&a.items));
            } else {
                out.push(a.clone());
            }
        }
        out
    }

    pub(crate) fn busy_now(&self) -> Reactive<bool> {
        self.busy.clone().unwrap_or(Reactive::Static(false))
    }

    pub(crate) fn selected_now(&self) -> Reactive<bool> {
        self.selected.clone().unwrap_or(Reactive::Static(false))
    }

    pub(crate) fn disabled_now(&self) -> Reactive<bool> {
        self.disabled.clone().unwrap_or(Reactive::Static(false))
    }

    /// The handler as a menu or sheet row runs it: a row has no disabled
    /// or spinning state of its own, so a press while the verb is
    /// unavailable does nothing.
    pub(crate) fn guarded_press(&self) -> Rc<dyn Fn()> {
        let run = self.on_press.clone();
        let busy = self.busy.clone();
        let disabled = self.disabled.clone();
        Rc::new(move || {
            let blocked = untrack(|| {
                busy.as_ref().is_some_and(|b| b.get()) || disabled.as_ref().is_some_and(|d| d.get())
            });
            if !blocked {
                run();
            }
        })
    }
}

impl Default for Action {
    /// An unlabelled verb that does nothing: only the placeholder a
    /// props struct's `Default` needs.
    fn default() -> Self {
        Self::new(String::new(), Rc::new(|| {}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flatten_puts_a_menu_verbs_items_in_its_place() {
        let noop: Rc<dyn Fn()> = Rc::new(|| {});
        let actions = vec![
            Action::new("A", noop.clone()),
            Action::menu("Add", vec![Action::new("Unit", noop.clone()), Action::new("Type", noop.clone())]),
            Action::new("Z", noop.clone()),
        ];
        let labels: Vec<String> = Action::flatten(&actions).iter().map(|a| a.label().to_string()).collect();
        assert_eq!(labels, ["A", "Unit", "Type", "Z"]);
        assert_eq!(actions[1].items().len(), 2);
        assert!(!actions[0].is_menu() && actions[1].is_menu());
    }
}

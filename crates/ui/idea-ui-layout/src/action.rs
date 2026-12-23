//! [`Action`] — one verb, in the one shape every layout takes it.

use std::rc::Rc;

use idea_ui::ToneRef;
use runtime_core::{untrack, IconData, LiveValue, Reactive};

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
///
/// A list of verbs can be grouped for a menu: [`Action::separator`] draws
/// a rule between groups and [`Action::section`] a labelled group. Where
/// the verbs are drawn as buttons (a wide header's actions, an
/// [`ActionBar`](crate::ActionBar)) a separator is skipped and a
/// section's verbs stand in its place.
#[derive(Clone)]
pub struct Action {
    pub(crate) label: String,
    pub(crate) icon: Option<IconData>,
    pub(crate) on_press: Rc<dyn Fn()>,
    pub(crate) primary: bool,
    pub(crate) keep_on_phone: bool,
    pub(crate) glyph: bool,
    pub(crate) selected: Option<LiveValue<bool>>,
    pub(crate) tone: Option<ToneRef>,
    pub(crate) busy: Option<LiveValue<bool>>,
    pub(crate) disabled: Option<LiveValue<bool>>,
    pub(crate) test_id: Option<&'static str>,
    /// The verbs a menu verb opens ([`Action::menu`]) or a section groups
    /// ([`Action::section`]); empty for a verb that runs its handler.
    pub(crate) items: Vec<Action>,
    /// A verb, or a menu's grouping.
    pub(crate) kind: ActionKind,
}

/// What an [`Action`] in a list is. Behind constructors, so a later kind
/// is not a breaking change.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum ActionKind {
    /// A verb (or a menu verb, with `items`).
    Verb,
    /// A rule between groups ([`Action::separator`]).
    Separator,
    /// A labelled group of `items` ([`Action::section`]). The label is
    /// the action's own.
    Section,
}

/// One row of a menu built from an [`Action`] list.
#[derive(Clone)]
pub(crate) enum MenuRow {
    Entry(Action),
    Separator,
    Label(String),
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
            kind: ActionKind::Verb,
        }
    }

    /// A rule between two groups of verbs in a menu: an
    /// [`ActionMenu`](crate::ActionMenu), a [`PageHeader`](crate::PageHeader)'s
    /// ⋮, a phone's action sheet. One at the start or end of the list, or
    /// beside another, draws nothing. Skipped where verbs are buttons.
    ///
    /// ```ignore
    /// vec![Action::new("Rename", rename), Action::separator(), Action::new("Delete", delete)]
    /// ```
    pub fn separator() -> Self {
        Self { kind: ActionKind::Separator, ..Self::new(String::new(), Rc::new(|| {})) }
    }

    /// A labelled group of verbs in a menu: the label as a heading row,
    /// then `items`, with a rule above it unless it opens the menu. Where
    /// verbs are buttons, `items` stand in its place.
    ///
    /// ```ignore
    /// Action::section("Session", vec![Action::new("Stop its turn", stop).disabled(idle), Action::new("End", end)])
    /// ```
    pub fn section(label: impl Into<String>, items: Vec<Action>) -> Self {
        Self { kind: ActionKind::Section, items, ..Self::new(label, Rc::new(|| {})) }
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
    pub fn selected(mut self, selected: impl Into<LiveValue<bool>>) -> Self {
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
    pub fn busy(mut self, busy: impl Into<LiveValue<bool>>) -> Self {
        self.busy = Some(busy.into());
        self
    }

    /// Not available yet (the form is incomplete).
    pub fn disabled(mut self, disabled: impl Into<LiveValue<bool>>) -> Self {
        self.disabled = Some(disabled.into());
        self
    }

    /// The robot/E2E id of the control the verb is drawn as.
    pub fn test_id(mut self, id: &'static str) -> Self {
        self.test_id = Some(id);
        self
    }

    /// The verb's label; a section's heading; empty for a separator.
    pub fn label(&self) -> &str {
        &self.label
    }

    /// The verbs a [`menu`](Self::menu) verb opens or a
    /// [`section`](Self::section) groups; empty for any other.
    pub fn items(&self) -> &[Action] {
        &self.items
    }

    pub(crate) fn is_menu(&self) -> bool {
        self.kind == ActionKind::Verb && !self.items.is_empty()
    }

    /// `actions` as buttons draw them: separators dropped, each section
    /// replaced, in place, by its verbs.
    pub(crate) fn buttons(actions: &[Action]) -> Vec<Action> {
        let mut out = Vec::with_capacity(actions.len());
        for a in actions {
            match a.kind {
                ActionKind::Verb => out.push(a.clone()),
                ActionKind::Separator => {}
                ActionKind::Section => out.extend(Action::buttons(&a.items)),
            }
        }
        out
    }

    /// `actions` as a menu lists them: each menu verb replaced, in place,
    /// by the verbs it opens; a section as its heading and its verbs, with
    /// a rule above unless it opens the menu; a separator as a rule. No
    /// rule opens or closes the list, and none follows another.
    pub(crate) fn menu_rows(actions: &[Action]) -> Vec<MenuRow> {
        fn walk(actions: &[Action], out: &mut Vec<MenuRow>) {
            for a in actions {
                match a.kind {
                    ActionKind::Verb if a.is_menu() => walk(&a.items, out),
                    ActionKind::Verb => out.push(MenuRow::Entry(a.clone())),
                    ActionKind::Separator => out.push(MenuRow::Separator),
                    ActionKind::Section => {
                        out.push(MenuRow::Separator);
                        out.push(MenuRow::Label(a.label.clone()));
                        walk(&a.items, out);
                        out.push(MenuRow::Separator);
                    }
                }
            }
        }
        let mut raw = Vec::with_capacity(actions.len());
        walk(actions, &mut raw);
        let mut rows: Vec<MenuRow> = Vec::with_capacity(raw.len());
        for row in raw {
            let rule = matches!(row, MenuRow::Separator);
            if rule && matches!(rows.last(), None | Some(MenuRow::Separator)) {
                continue;
            }
            rows.push(row);
        }
        if matches!(rows.last(), Some(MenuRow::Separator)) {
            rows.pop();
        }
        rows
    }

    pub(crate) fn busy_now(&self) -> Reactive<bool> {
        self.busy.clone().unwrap_or(LiveValue::Static(false)).into()
    }

    pub(crate) fn selected_now(&self) -> Reactive<bool> {
        self.selected.clone().unwrap_or(LiveValue::Static(false)).into()
    }

    pub(crate) fn disabled_now(&self) -> Reactive<bool> {
        self.disabled.clone().unwrap_or(LiveValue::Static(false)).into()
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

    /// A row list as text: an entry's label, `---` for a rule, `#label`
    /// for a heading.
    fn shape(rows: &[MenuRow]) -> Vec<String> {
        rows.iter()
            .map(|r| match r {
                MenuRow::Entry(a) => a.label().to_string(),
                MenuRow::Separator => "---".to_string(),
                MenuRow::Label(l) => format!("#{l}"),
            })
            .collect()
    }

    #[test]
    fn menu_rows_put_a_menu_verbs_items_in_its_place() {
        let noop: Rc<dyn Fn()> = Rc::new(|| {});
        let actions = vec![
            Action::new("A", noop.clone()),
            Action::menu("Add", vec![Action::new("Unit", noop.clone()), Action::new("Type", noop.clone())]),
            Action::new("Z", noop.clone()),
        ];
        assert_eq!(shape(&Action::menu_rows(&actions)), ["A", "Unit", "Type", "Z"]);
        assert_eq!(actions[1].items().len(), 2);
        assert!(!actions[0].is_menu() && actions[1].is_menu());
    }

    /// LumiTask #2880: an Action list could not be grouped, so ade's
    /// session menu could not put Stop and End in their own section.
    #[test]
    fn menu_rows_draw_separators_and_sections_without_stray_rules() {
        let noop: Rc<dyn Fn()> = Rc::new(|| {});
        let v = |l: &str| Action::new(l, noop.clone());
        let actions = vec![
            Action::separator(),
            v("Rename"),
            Action::separator(),
            Action::separator(),
            v("Copy"),
            Action::section("Session", vec![v("Stop"), v("End")]),
            Action::separator(),
        ];
        assert_eq!(
            shape(&Action::menu_rows(&actions)),
            ["Rename", "---", "Copy", "---", "#Session", "Stop", "End"],
        );
        let first = vec![Action::section("Session", vec![v("Stop")]), v("After")];
        assert_eq!(shape(&Action::menu_rows(&first)), ["#Session", "Stop", "---", "After"]);
        assert!(!Action::section("S", vec![v("x")]).is_menu(), "a section is not a menu verb");
    }

    #[test]
    fn buttons_skip_separators_and_open_sections() {
        let noop: Rc<dyn Fn()> = Rc::new(|| {});
        let v = |l: &str| Action::new(l, noop.clone());
        let actions = vec![v("A"), Action::separator(), Action::section("S", vec![v("B"), v("C")])];
        let labels: Vec<String> = Action::buttons(&actions).iter().map(|a| a.label().to_string()).collect();
        assert_eq!(labels, ["A", "B", "C"]);
    }
}

/// A design model and `idealyst docs` edit an action in a list (a header's
/// actions, an action bar) as a record of its label, icon, emphasis, tone
/// and handler (`on_press`: the model's handler in a live design, a no-op
/// in a preview).
/// The code is the builder chain. Compiled only in a previews build
/// (`#[prop_control]`).
#[runtime_core::prop_control]
impl runtime_core::previews::PropControl for Action {
    fn control() -> runtime_core::previews::Control {
        use runtime_core::previews::{Control, PropControl};
        Control::Group(vec![
            ("label".to_string(), Control::Text),
            ("icon".to_string(), <Option<IconData> as PropControl>::control()),
            ("primary".to_string(), Control::Bool),
            ("keep_on_phone".to_string(), Control::Bool),
            ("glyph".to_string(), Control::Bool),
            ("tone".to_string(), <Option<ToneRef> as PropControl>::control()),
            ("on_press".to_string(), Control::Handler),
        ])
    }
    fn to_value(&self) -> runtime_core::previews::ControlValue {
        use runtime_core::previews::ControlValue;
        ControlValue::Group(vec![
            ControlValue::Text(self.label.clone()),
            self.icon.to_value(),
            ControlValue::Bool(self.primary),
            ControlValue::Bool(self.keep_on_phone),
            ControlValue::Bool(self.glyph),
            self.tone.to_value(),
            ControlValue::Handler,
        ])
    }
    fn from_value(value: &runtime_core::previews::ControlValue) -> Option<Self> {
        use runtime_core::previews::{ControlValue, PropControl};
        let ControlValue::Group(parts) = value else { return None };
        let [ControlValue::Text(label), icon, ControlValue::Bool(primary), ControlValue::Bool(keep), ControlValue::Bool(glyph), tone, on_press] =
            parts.as_slice()
        else {
            return None;
        };
        let mut action = Action::new(label.clone(), <Rc<dyn Fn()> as PropControl>::from_value(on_press)?);
        action.icon = <Option<IconData> as PropControl>::from_value(icon)?;
        action.primary = *primary;
        action.keep_on_phone = *keep;
        action.glyph = *glyph;
        action.tone = <Option<ToneRef> as PropControl>::from_value(tone)?;
        Some(action)
    }
    fn code(&self) -> Option<String> {
        let mut code = format!("Action::new({:?}, Rc::new(|| {{}}))", self.label);
        if let Some(icon) = &self.icon {
            code += &format!(".icon({})", icon.code()?);
        }
        for (on, call) in [(self.primary, ".primary()"), (self.keep_on_phone, ".keep_on_phone()"), (self.glyph, ".glyph()")] {
            if on {
                code += call;
            }
        }
        if let Some(tone) = &self.tone {
            code += &format!(".tone({})", tone.code()?);
        }
        Some(code)
    }
    fn imports(value: &runtime_core::previews::ControlValue) -> Vec<String> {
        use runtime_core::previews::{ControlValue, PropControl};
        let mut paths = vec!["idea_ui_layout::Action".to_string(), "std::rc::Rc".to_string()];
        if let ControlValue::Group(parts) = value {
            if let Some(icon) = parts.get(1) {
                paths.extend(<Option<IconData> as PropControl>::imports(icon));
            }
            if let Some(tone) = parts.get(5) {
                paths.extend(<Option<ToneRef> as PropControl>::imports(tone));
            }
        }
        paths
    }
}

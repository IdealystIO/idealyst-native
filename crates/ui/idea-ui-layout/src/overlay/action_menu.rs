//! [`ActionMenu`] — a set of verbs behind one trigger: an anchored menu
//! with a pointer, an action sheet on a phone.

use std::rc::Rc;

use icons_lucide::{CHECK, ELLIPSIS_VERTICAL};
use idea_ui::{
    variant, Icon, IconButton, IconButtonSize, IdeaThemeRef, Menu, MenuItem, MenuLabel, MenuSeparator,
    MenuSlotStyles, Stack, StackAxis, StackGap, StackJustify, ToneRef,
};
use runtime_core::primitives::activity_indicator::{activity_indicator, ActivityIndicatorSize};
use runtime_core::{
    component, rx, signal, ui, AnchorTarget, Element, IconData, IdealystSchema, PointerKind,
    PressActivation, PressableHandle, Reactive, Ref, ScopeAlive, Signal,
};

use crate::action::MenuRow;
use crate::Action;

/// A menu row's leading glyph, in px.
const MENU_ICON_PX: f32 = 16.0;

#[runtime_core::props]
#[derive(IdealystSchema)]
pub struct ActionMenuProps {
    /// A label row above the entries: what the actions apply to
    /// ("3 people selected"). `None` draws none.
    pub heading: Option<String>,
    /// The entries, in order, grouped by [`Action::separator`] and
    /// [`Action::section`]. A list with no verb in it draws nothing,
    /// trigger included.
    #[prop(static)]
    pub actions: Vec<Action>,
    /// The trigger's glyph. `None`: ⋮.
    #[prop(static)]
    pub icon: Option<IconData>,
    /// The trigger's accessible name.
    #[prop(static)]
    pub label: String,
    /// The trigger's size.
    #[prop(static)]
    pub size: IconButtonSize,
    /// The trigger's robot/E2E id.
    #[prop(static)]
    pub test_id: Option<&'static str>,
    /// When a press on the trigger opens the menu. `None` (the default)
    /// opens it as the pointer goes down where the primary pointer is a
    /// mouse, trackpad or pen — the menu is up while the button is held,
    /// so a drag onto an entry and a release picks it — and on release
    /// where it is a finger, so a scroll that starts on the ⋮ does not
    /// open it. `Some(…)` uses that activation everywhere.
    #[prop(static)]
    pub activation: Option<PressActivation>,
}

impl Default for ActionMenuProps {
    fn default() -> Self {
        Self {
            heading: Reactive::Static(None),
            actions: Vec::new(),
            icon: None,
            label: crate::layout_labels().more_actions.clone(),
            size: IconButtonSize::Sm,
            test_id: None,
            activation: None,
        }
    }
}

/// A ⋮ trigger and the verbs behind it (rule `overlays`): an anchored
/// menu on a tablet or desktop, an action sheet on a phone, the same
/// entries in the same order. Self-contained: each instance owns its
/// open state, so a rebuilt table row mounts a fresh, closed menu.
///
/// ```ignore
/// ActionMenu(actions = vec![
///     Action::new("Rename", rename).icon(PENCIL),
///     Action::new("Delete", delete).icon(TRASH),
/// ])
/// ```
#[component]
pub fn ActionMenu(props: &ActionMenuProps) -> Element {
    let actions = props.actions.clone();
    let has_actions = Action::menu_rows(&actions).iter().any(|r| matches!(r, MenuRow::Entry(_)));
    let heading = props.heading.clone();
    let glyph = props.icon.unwrap_or(ELLIPSIS_VERTICAL);
    let label = props.label.clone();
    let size = props.size;
    let test_id = props.test_id;
    let open = signal(false);
    let trigger: Ref<PressableHandle> = Ref::new();
    let on_open: Rc<dyn Fn()> = Rc::new(move || open.set(true));
    let activation = trigger_activation(props.activation, runtime_core::primary_pointer().with_untracked(|p| *p));
    ui! {
        // No gap: the open surface is a second child of this row. Its
        // content is a portal, but the node holding it is a zero-size
        // flex item, and a gap beside it would shift the trigger as the
        // menu opens.
        Stack(axis = StackAxis::Row, justify = StackJustify::Center, gap = StackGap::None) {
            if has_actions {
                IconButton(
                    icon = Some(glyph),
                    variant = variant::Ghost,
                    size = size,
                    on_click = on_open.clone(),
                    activation = activation,
                    bind_to = Some(trigger),
                    label = Some(label.clone()),
                    test_id = test_id,
                )
            }
            ActionMenuSurface(
                test_id = idea_ui::testing::part(test_id, "menu"),
                open = open,
                target = Some(AnchorTarget::from(trigger)),
                heading = heading.clone(),
                actions = actions.clone(),
            )
        }
    }
}

#[runtime_core::props]
#[derive(IdealystSchema)]
pub struct ActionMenuSurfaceProps {
    /// Robot id for the surface and its work. Parts use the same id with a suffix.
    #[prop(static)]
    pub test_id: Option<&'static str>,
    /// The open state. The surface closes itself through it: on a
    /// dismissal, and before an entry's handler runs.
    pub open: Signal<bool>,
    /// What the anchored menu opens beside. The phone sheet ignores it;
    /// the anchored menu panics without one.
    #[prop(static)]
    pub target: Option<AnchorTarget>,
    /// A label row above the entries.
    pub heading: Option<String>,
    /// The entries, in order, grouped by [`Action::separator`] and
    /// [`Action::section`].
    #[prop(static)]
    pub actions: Vec<Action>,
}

impl Default for ActionMenuSurfaceProps {
    fn default() -> Self {
        Self {
            test_id: None,
            open: signal(false),
            target: None,
            heading: Reactive::Static(None),
            actions: Vec::new(),
        }
    }
}

/// The surface of an [`ActionMenu`] without its trigger, for a menu a
/// screen opens from something of its own: a right-click, a long press,
/// a row's visible button.
///
/// Mount it once, ungated, and drive `open`. It is an idea-ui `Menu`
/// with `sheet_on_phone`, so it opens as a bottom sheet below `Sm` and
/// plays its own exit.
///
/// ```ignore
/// ActionMenuSurface(open = open, target = Some(AnchorTarget::from(row_ref)), actions = actions.clone())
/// ```
#[component]
pub fn ActionMenuSurface(props: &ActionMenuSurfaceProps) -> Element {
    let test_id = props.test_id;
    let open = props.open;
    let target = props.target.clone();
    let heading = props.heading.clone();
    // Entries run inside THIS component's scope, not the pressed row's:
    // closing the surface tears down the subtree that mounted the row,
    // and work an entry spawns there would die before its callback ran.
    let anchor = ScopeAlive::current();
    // A menu verb among the entries lists the verbs it opens in its place;
    // separators and sections become rules and headings.
    let rows: Vec<(usize, MenuRow)> = Action::menu_rows(&props.actions)
        .into_iter()
        .map(|row| match row {
            MenuRow::Entry(a) => {
                let run = a.guarded_press();
                let anchor = anchor.clone();
                let mut a = a.clone();
                a.on_press = Rc::new(move || {
                    open.set(false);
                    anchor.run_within(|| run());
                });
                MenuRow::Entry(a)
            }
            other => other,
        })
        .enumerate()
        .collect();
    let on_dismiss: Rc<dyn Fn()> = Rc::new(move || open.set(false));
    ui! {
        if open.get() {
            Menu(test_id = test_id, target = target.clone(), on_dismiss = Some(on_dismiss.clone()), sheet_on_phone = true) {
                MenuHeading(source = heading.clone())
                // A static list: keyed by position for identity only (two
                // rules have no label to tell them apart).
                for row in rows.iter(), key = row.0 {
                    ActionMenuRow(row = row.1.clone())
                }
            }
        }
    }
}

/// How a verb's button presses: what `on_click` does, the handle a menu
/// anchors to, and when a press fires — see [`VerbTrigger`].
#[derive(Clone)]
pub(crate) struct VerbPress {
    pub on_click: Rc<dyn Fn()>,
    pub bind_to: Option<Ref<PressableHandle>>,
    pub activation: PressActivation,
}

#[runtime_core::props]
#[derive(IdealystSchema)]
pub(crate) struct VerbTriggerProps {
    /// The verb.
    #[prop(static)]
    pub action: Action,
    /// Builds the verb's button from how it presses.
    #[prop(static)]
    pub trigger: Rc<dyn Fn(VerbPress) -> Element>,
}

impl Default for VerbTriggerProps {
    fn default() -> Self {
        Self { action: Action::default(), trigger: Rc::new(|_| ui! { view {} }) }
    }
}

/// A verb drawn as a button: the caller's button, pressing as the verb
/// does. A plain verb's button runs its handler. A [`menu`](Action::menu)
/// verb's button opens its items anchored under it (an action sheet on a
/// phone) — on press-down where the pointer is fine, like `ActionMenu`'s
/// ⋮ — and sits beside the menu's surface with no gap, so the seat's
/// spacing does not shift.
///
/// ```ignore
/// VerbTrigger(action = a.clone(), trigger = Rc::new(move |p: VerbPress| ui! {
///     Button(label = label.clone(), on_click = p.on_click, bind_to = p.bind_to, activation = p.activation)
/// }))
/// ```
#[component]
pub(crate) fn VerbTrigger(props: &VerbTriggerProps) -> Element {
    let a = props.action.clone();
    if !a.is_menu() {
        return (props.trigger)(VerbPress {
            on_click: a.on_press.clone(),
            bind_to: None,
            activation: PressActivation::Release,
        });
    }
    let open = signal(false);
    let target: Ref<PressableHandle> = Ref::new();
    let button = (props.trigger)(VerbPress {
        on_click: Rc::new(move || open.set(true)),
        bind_to: Some(target),
        activation: trigger_activation(None, runtime_core::primary_pointer().with_untracked(|p| *p)),
    });
    let items = a.items.clone();
    ui! {
        Stack(axis = StackAxis::Row, justify = StackJustify::Center, gap = StackGap::None) {
            button
            ActionMenuSurface(open = open, target = Some(AnchorTarget::from(target)), actions = items.clone())
        }
    }
}

/// The trigger's press activation — see [`ActionMenuProps::activation`].
/// The pointer kind is read once, when the trigger builds.
pub(crate) fn trigger_activation(asked: Option<PressActivation>, pointer: PointerKind) -> PressActivation {
    asked.unwrap_or(match pointer {
        PointerKind::Coarse => PressActivation::Release,
        PointerKind::Fine | PointerKind::None => PressActivation::Down,
    })
}

#[runtime_core::props]
#[derive(IdealystSchema)]
struct MenuHeadingProps {
    /// The live heading; nothing is drawn while it reads `None`.
    pub source: Option<String>,
}

impl Default for MenuHeadingProps {
    fn default() -> Self {
        Self { source: Reactive::Static(None) }
    }
}

/// The label row over the entries, drawn only while there is one.
///
/// ```ignore
/// MenuHeading(source = heading.clone())
/// ```
#[component]
fn MenuHeading(props: &MenuHeadingProps) -> Element {
    let gate = props.source.clone();
    let text = props.source.clone();
    ui! {
        if gate.get().is_some() {
            LiveMenuLabel(source = text.clone())
        }
    }
}

#[runtime_core::props]
#[derive(IdealystSchema)]
struct LiveMenuLabelProps {
    /// The live label text; `None` reads as empty.
    pub source: Option<String>,
}

impl Default for LiveMenuLabelProps {
    fn default() -> Self {
        Self { source: Reactive::Static(None) }
    }
}

/// The label row itself, its text following the live heading.
///
/// ```ignore
/// LiveMenuLabel(source = text.clone())
/// ```
#[component]
fn LiveMenuLabel(props: &LiveMenuLabelProps) -> Element {
    let source = props.source.clone();
    ui! {
        MenuLabel(text = rx!(source.get().unwrap_or_default()))
    }
}

#[runtime_core::props]
#[derive(IdealystSchema)]
struct ActionMenuRowProps {
    /// The row: an entry, a rule or a section's heading.
    #[prop(static)]
    pub row: MenuRow,
}

impl Default for ActionMenuRowProps {
    fn default() -> Self {
        Self { row: MenuRow::Separator }
    }
}

/// One row of an action menu, anchored or in the phone sheet.
///
/// ```ignore
/// ActionMenuRow(row = row.clone())
/// ```
#[component]
fn ActionMenuRow(props: &ActionMenuRowProps) -> Element {
    match props.row.clone() {
        MenuRow::Entry(a) => ui! { MenuEntry(action = a) },
        MenuRow::Separator => ui! { MenuSeparator() },
        MenuRow::Label(text) => ui! { MenuLabel(text = text) },
    }
}

#[runtime_core::props]
#[derive(IdealystSchema, Default)]
struct MenuEntryProps {
    /// The entry this row presses.
    #[prop(static)]
    pub action: Action,
}

/// One entry as a menu row. A [`disabled`](Action::disabled) or
/// [`busy`](Action::busy) verb's row is disabled; a busy one spins at its
/// end, and a toggle verb ([`Action::selected`]) carries a check there
/// while it is on.
///
/// ```ignore
/// MenuEntry(action = a.clone())
/// ```
#[component]
fn MenuEntry(props: &MenuEntryProps) -> Element {
    let action = props.action.clone();
    let tone = action.tone.clone();
    let leading = action.icon.map(|d| ui! { Icon(data = d, size = MENU_ICON_PX, tone = tone.clone()) });
    let marked = action.selected.is_some() || action.busy.is_some();
    let (on, busy) = (action.selected_now(), action.busy_now());
    let trailing = marked.then(|| ui! { EntryMark(on = on.clone(), busy = busy.clone()) });
    let (off, spinning) = (action.disabled_now(), action.busy_now());
    let loading = spinning.clone();
    idea_ui::testing::loading(move || loading.get());
    ui! {
        MenuItem(
            label = action.label.clone(),
            on_select = action.on_press.clone(),
            leading = leading,
            trailing = trailing,
            disabled = rx!(off.get() || spinning.get()),
            test_id = action.test_id,
            styles = toned_item(action.tone.as_ref()),
        )
    }
}

/// The mark at an entry's end: a spinner while the verb is busy, else a
/// toggle verb's check while it is on. The spinner is named by idea-ui's
/// installed `loading` label.
///
/// ```ignore
/// EntryMark(on = rx!(details_open.get()), busy = rx!(saving.get()))
/// ```
#[component]
fn EntryMark(on: bool, busy: bool) -> Element {
    let spinning = busy.clone();
    let checked = rx!(on.get() && !busy.get());
    ui! {
        if spinning.get() {
            { activity_indicator().size(ActivityIndicatorSize::Small).a11y_label(idea_ui::ui_labels().loading.clone()) }
        }
        if checked.get() {
            Icon(data = CHECK, size = MENU_ICON_PX)
        }
    }
}

/// A menu row's label in its action's tone: the tone's ink, as a toned
/// `Typography` draws it (a token, so it follows a theme swap). No tone,
/// no override.
fn toned_item(tone: Option<&ToneRef>) -> MenuSlotStyles {
    let ink = tone.and_then(|tone| {
        let theme = idea_ui::active_theme_untracked();
        theme.downcast_ref::<IdeaThemeRef>().map(|th| tone.stroke_fg(th))
    });
    match ink {
        Some(color) => MenuSlotStyles::default().item_label(runtime_core::StyleRules {
            color: Some(color),
            ..Default::default()
        }),
        None => MenuSlotStyles::default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// LumiTask #65: a ⋮ opened its menu on release, so a person could not
    /// press, drag to an entry and release on it. With a mouse, trackpad or
    /// pen it opens on press-down; with a finger it keeps release, so a
    /// scroll that starts on the ⋮ does not open it; an app can choose.
    #[test]
    fn regression_action_menu_opens_on_press_down_with_a_fine_pointer() {
        assert_eq!(trigger_activation(None, PointerKind::Fine), PressActivation::Down);
        assert_eq!(trigger_activation(None, PointerKind::None), PressActivation::Down);
        assert_eq!(trigger_activation(None, PointerKind::Coarse), PressActivation::Release);
        assert_eq!(trigger_activation(Some(PressActivation::Down), PointerKind::Coarse), PressActivation::Down);
        assert_eq!(trigger_activation(Some(PressActivation::Release), PointerKind::Fine), PressActivation::Release);
    }
}

/// The declarative migration's look check for the private heading row
/// (`tests/declarative_snapshots.rs` says what the files hold).
#[cfg(test)]
mod declarative_snapshots {
    use super::*;
    use crate::declarative_snapshot_support::{check, render, renumber, write_live};

    #[test]
    fn menu_heading() {
        let mut out = String::new();
        out.push_str(&render("no heading", || ui! { MenuHeading() }));
        out.push_str(&render("a heading", || ui! { MenuHeading(source = Some("3 people".to_string())) }));
        out.push_str(&render("the live label, a heading", || ui! { LiveMenuLabel(source = Some("3 people".to_string())) }));
        out.push_str(&render("the live label, none", || ui! { LiveMenuLabel() }));
        check("menu_heading.txt", &out);
    }

    /// The row comes and goes with the heading, and a changed heading is
    /// written into the same text.
    #[test]
    fn menu_heading_live() {
        let h = host_mock::Harness::new();
        let (source, tree) = h.world.enter(|| {
            idea_ui::install_idea_theme(idea_ui::light_theme());
            let source = signal(None::<String>);
            let live = rx!(source.get());
            (source, ui! { view { MenuHeading(source = live) } })
        });
        let _mounted = h.mount(tree);
        h.flush();
        let mut out = String::new();
        for heading in [None, Some("One"), Some("Two"), None, Some("Three")] {
            h.world.enter(|| source.set(heading.map(str::to_string)));
            h.flush();
            out.push_str(&format!("== {heading:?}\n"));
            for root in h.live_roots() {
                write_live(&h, root, 0, &mut out);
            }
        }
        check("menu_heading_live.txt", &renumber(&out));
    }
}

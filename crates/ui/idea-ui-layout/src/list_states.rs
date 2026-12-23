//! [`ListStates`] — the four things a list shows when it has no rows to
//! show (rules `blank-state`, `empty-state`, `loading-state`,
//! `failed-state`).

use std::rc::Rc;

use icons_lucide::{INBOX, SEARCH_X, TRIANGLE_ALERT};
use idea_ui::{variant, Button, Spinner, SpinnerSize};
use runtime_core::{
    component, memo, stylesheet, ui, AlignItems, Element, FlexDirection, IconData, IdealystSchema, JustifyContent,
    Length, LiveValue, Reactive,
};

use crate::blocks::StateMessage;
use crate::overlay::{VerbPress, VerbTrigger};
use crate::{Action, OptionalSlot, Slot};

/// Where a list's load stands.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum ListPhase {
    /// The first load has not come back.
    #[default]
    Loading,
    /// The load failed, with the reason in the reader's words.
    Failed(String),
    /// The rows are in.
    Ready,
}

impl ListPhase {
    /// The phase of a load from its two facts, in a load's precedence: in
    /// flight is `Loading` (a refetch after the screen's filter changed
    /// too), else an error is `Failed` with its text, else `Ready`. Fits a
    /// `resource` as it is:
    ///
    /// ```ignore
    /// let members = resource(team, |team, _| api::list_members(team));
    /// ListStates(phase = rx!(ListPhase::of(members.loading(), members.error())), …)
    /// ```
    pub fn of<E: std::fmt::Display>(loading: bool, error: Option<E>) -> Self {
        match (loading, error) {
            (true, _) => Self::Loading,
            (false, Some(e)) => Self::Failed(e.to_string()),
            (false, None) => Self::Ready,
        }
    }
}

/// What a list shows while its first load is out (rule `loading-state`).
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, IdealystSchema, runtime_core::Remote, runtime_core::PropControl)]
pub enum ListLoading {
    /// The `loading` slot's placeholder; a spinner centred in the list's
    /// seat when no slot is given.
    #[default]
    Placeholder,
    /// The rows as they stand with no data — a table draws its header row
    /// and no body rows — and one large spinner just under them, near the
    /// top of the seat however tall it is. `rows` is built during the
    /// load, so it must draw with no data (an empty `Vec`, `None`). The
    /// `loading` slot is not used.
    Spinner,
}

/// What a list says when no records exist at all: a glyph over a
/// message, with the one action that adds the first.
///
/// ```ignore
/// Blank::new("No materials yet").body("Add what your bids are priced with.").action(Action::new("Add a material", on_add))
/// Blank::new(rx!(format!("No one in {} yet.", team.get())))
/// ```
#[derive(Clone)]
pub struct Blank {
    title: LiveValue<String>,
    body: Option<String>,
    icon: Option<IconData>,
    action: Option<Action>,
}

impl Blank {
    /// The message: what is not here yet. A signal or `rx!` keeps it
    /// live, so it can name what the screen is showing.
    pub fn new(title: impl Into<LiveValue<String>>) -> Self {
        Self { title: title.into(), body: None, icon: None, action: None }
    }

    /// The muted line under the title: what goes here.
    pub fn body(mut self, body: impl Into<String>) -> Self {
        self.body = Some(body.into());
        self
    }

    /// The glyph over the message, where the list has one of its own.
    /// Without it: the empty tray.
    pub fn icon(mut self, icon: IconData) -> Self {
        self.icon = Some(icon);
        self
    }

    /// The one action: the screen's own verb that creates the first
    /// record. Leave it off for a reader who may not add.
    pub fn action(mut self, action: Action) -> Self {
        self.action = Some(action);
        self
    }
}

impl Default for Blank {
    fn default() -> Self {
        Self::new(crate::layout_labels().nothing_here_yet.clone())
    }
}

/// Which of the five things the list's room holds.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Shown {
    Loading,
    Failed(String),
    Blank,
    NoMatch,
    Rows,
}

fn shown(phase: &ListPhase, is_empty: bool, narrowed: bool) -> Shown {
    match phase {
        ListPhase::Loading => Shown::Loading,
        ListPhase::Failed(reason) => Shown::Failed(reason.clone()),
        ListPhase::Ready if !is_empty => Shown::Rows,
        ListPhase::Ready if narrowed => Shown::NoMatch,
        ListPhase::Ready => Shown::Blank,
    }
}

#[runtime_core::props]
#[derive(IdealystSchema)]
pub struct ListStatesProps {
    /// Robot id for the surface and its work. Parts use the same id with a suffix.
    #[prop(static)]
    pub test_id: Option<&'static str>,
    /// Where the load stands.
    pub phase: Reactive<ListPhase>,
    /// The loaded list has no rows.
    pub is_empty: Reactive<bool>,
    /// A search or a filter is on, so an empty list is the narrowing's
    /// doing (the EMPTY state) rather than the absence of any record
    /// (the BLANK state).
    pub narrowed: Reactive<bool>,
    /// The blank state's words, glyph and action.
    #[prop(static)]
    pub blank: Blank,
    /// The empty (no results) state's line. A signal or `rx!` keeps it
    /// live: `rx!(format!("No members match “{}”.", search.get()))`.
    pub no_match: Reactive<String>,
    /// The empty state's one action, which undoes the narrowing
    /// ("Clear search", "Clear filters"). Never one that creates a
    /// record: that belongs to the blank state. `None` leaves the
    /// toolbar above as the way back.
    #[prop(static)]
    pub no_match_action: Option<Action>,
    /// The failed state's title, in the screen's words ("Couldn't load
    /// the materials"). The reason from [`ListPhase::Failed`] goes under
    /// it; an empty reason draws the title alone. A signal or `rx!`
    /// keeps it live, so it can name what failed.
    pub failed_title: Reactive<String>,
    /// The failed state's retry: the button shows only when this is set.
    #[prop(static)]
    pub on_retry: Option<Rc<dyn Fn()>>,
    /// The retry button's words. Default: the installed labels' `retry`
    /// ("Retry" in English).
    #[prop(static)]
    pub retry_label: String,
    /// How the first load shows: [`ListLoading::Placeholder`] (the
    /// `loading` slot, the default) or [`ListLoading::Spinner`] (the rows'
    /// header with one spinner under it).
    pub loading_mode: ListLoading,
    /// Builds the loading state under [`ListLoading::Placeholder`]:
    /// placeholder rows in the table's own shape (the same columns, row
    /// height and phone form as the rows that will replace them). `None`
    /// draws a spinner centred in the seat.
    #[prop(static)]
    pub loading: OptionalSlot,
    /// Builds the rows. Called when the list goes from having none to
    /// having some, never per row: one row changing must not rebuild the
    /// list.
    #[prop(static)]
    pub rows: Slot,
}

impl Default for ListStatesProps {
    fn default() -> Self {
        Self {
            test_id: None,
            phase: Reactive::Static(ListPhase::Loading),
            is_empty: Reactive::Static(true),
            narrowed: Reactive::Static(false),
            blank: Blank::default(),
            no_match: Reactive::Static(crate::layout_labels().no_rows_match.clone()),
            no_match_action: None,
            failed_title: Reactive::Static(crate::layout_labels().failed_to_load.clone()),
            on_retry: None,
            retry_label: crate::layout_labels().retry.clone(),
            loading_mode: Reactive::Static(ListLoading::Placeholder),
            loading: OptionalSlot::default(),
            rows: Slot::default(),
        }
    }
}

/// The room a list's rows stand in, holding the rows or the one state
/// that explains their absence: the loading state, the error state with
/// a retry button, the empty state of a list with no records yet, and
/// the no-results state of a search or filter that matched nothing. Use
/// it around any list, `Table`, `flat_list` or `for` loop of rows that
/// loads or can be searched, instead of hand-built spinners and
/// "nothing here" messages. The same four states on every list, at
/// every width; a screen supplies the words and never draws a state.
///
/// - **Loading**: the `loading` placeholder, a spinner by default; or,
///   with `loading_mode = ListLoading::Spinner`, the table's header row
///   with one spinner under it.
/// - **Failed** (error): the title, the reason, and the retry button
///   (`on_retry`, worded by `retry_label`).
/// - **Blank** (empty, first run): no records exist. The glyph, the
///   message, and the one action that adds the first.
/// - **Empty** (no results, no matches): the search or filters removed
///   every record. The search-✕ glyph, the line, and at most an action
///   that clears the narrowing (`no_match_action`, "Clear search").
///
/// The toolbar is not this component's and stays in every state: a
/// screen never hides its search or filters because the list is blank.
///
/// ```ignore
/// ListStates(
///     phase = rx!(load.get()),
///     is_empty = rx!(rows.get().is_empty()),
///     narrowed = rx!(!search.get().is_empty()),
///     blank = Blank::new("No materials yet").action(Action::new("Add a material", on_add)),
///     no_match = rx!(format!("No materials match “{}”.", search.get())),
///     no_match_action = Some(Action::new("Clear search", clear_search)),
///     failed_title = "Couldn't load the materials".to_string(),
///     on_retry = Some(reload),
///     retry_label = "Try again".to_string(),
///     rows = move || ui! { Table(…) },
/// )
/// ```
#[component]
pub fn ListStates(props: &ListStatesProps) -> Element {
    let phase = props.phase.clone();
    let is_empty = props.is_empty.clone();
    let narrowed = props.narrowed.clone();
    // A memo, so the branch below re-runs only when the STATE changes,
    // not on every write to the rows behind `is_empty`.
    let state = memo(move || shown(&phase.get(), is_empty.get(), narrowed.get()));
    idea_ui::testing::loading(move || state.get() == Shown::Loading);
    let blank = props.blank.clone();
    let no_match = props.no_match.clone();
    let no_match_action = props.no_match_action.clone();
    let failed_title = props.failed_title.clone();
    let on_retry = props.on_retry.clone();
    let retry_label = props.retry_label.clone();
    let loading = props.loading.clone();
    let loading_mode = props.loading_mode.clone();
    let rows = props.rows.clone();
    let test_id = props.test_id;
    ui! {
        match state.get() {
            Shown::Rows => { idea_ui::testing::tag(rows.build(), test_id) }
            Shown::Loading => {
                {
                    let mode = loading_mode.get();
                    match mode {
                        // The rows sit in a box that does not grow, so a
                        // table that fills its parent (`scroll_y`) stays
                        // header-high and the spinner sits right under it
                        // instead of below the free height.
                        ListLoading::Spinner => {
                            let header = rows.build();
                            ui! {
                                view(style = ListSpinnerColumn(), test_id = test_id.unwrap_or("list-loading")) {
                                    view(style = ListSpinnerRows()) { header }
                                    view(style = ListSpinnerSeat()) { Spinner(size = SpinnerSize::Large) }
                                }
                            }
                        }
                        _ => match loading.build() {
                            Some(placeholder) => idea_ui::testing::tag(placeholder, test_id),
                            None => ui! { view(style = ListLoadingSeat(), test_id = test_id.unwrap_or("list-loading")) { Spinner() } },
                        },
                    }
                }
            }
            Shown::Failed(reason) => {
                {
                    let retry = on_retry.clone().map(|run| ui! {
                        Button(label = retry_label.clone(), variant = variant::Outlined, on_click = run, test_id = Some("list-retry"))
                    });
                    let body = (!reason.is_empty()).then(|| reason.clone());
                    ui! {
                        // idealyst-lint-disable-next-line prefer-list-states -- this is ListStates drawing its own failed state
                        StateMessage(
                            icon = Some(TRIANGLE_ALERT),
                            title = failed_title.clone(),
                            body = body,
                            action = retry,
                            test_id = test_id.unwrap_or("list-failed"),
                        )
                    }
                }
            }
            Shown::Blank => {
                {
                    let action = blank.action.clone().map(verb_button);
                    ui! {
                        StateMessage(
                            icon = Some(blank.icon.unwrap_or(INBOX)),
                            title = blank.title.clone(),
                            body = blank.body.clone(),
                            action = action,
                            test_id = test_id.unwrap_or("list-blank"),
                        )
                    }
                }
            }
            Shown::NoMatch => {
                StateMessage(
                    icon = Some(SEARCH_X),
                    title = no_match.clone(),
                    action = no_match_action.clone().map(verb_button),
                    test_id = test_id.unwrap_or("list-no-match"),
                )
            }
        }
    }
}

/// A state's one action as a filled button, through the action's own
/// trigger so a confirm or a menu on it behaves as it does in a header.
fn verb_button(action: Action) -> Element {
    let verb = action.clone();
    let trigger: Rc<dyn Fn(VerbPress) -> Element> = Rc::new(move |p: VerbPress| {
        let a = verb.clone();
        ui! {
            Button(
                label = a.label.clone(),
                on_click = p.on_click.clone(),
                activation = p.activation,
                bind_to = p.bind_to,
                leading_icon = a.icon,
                test_id = a.test_id,
            )
        }
    });
    ui! { VerbTrigger(action = action, trigger = trigger) }
}

/// The spinner's least room, so the list's seat does not collapse while
/// its first page loads.
const LOADING_MIN_HEIGHT: f32 = 240.0;

stylesheet! {
    ListLoadingSeat<idea_ui::IdeaThemeRef> {
        base(_t) {
            flex_direction: FlexDirection::Column,
            align_items: AlignItems::Center,
            justify_content: JustifyContent::Center,
            flex_grow: 1.0,
            min_height: Length::Px(LOADING_MIN_HEIGHT),
        }
    }
}

stylesheet! {
    /// [`ListLoading::Spinner`]'s seat: fills the list's room as the rows
    /// would.
    ListSpinnerColumn<idea_ui::IdeaThemeRef> {
        base(_t) {
            flex_direction: FlexDirection::Column,
            align_items: AlignItems::Stretch,
            flex_grow: 1.0,
        }
    }
}

stylesheet! {
    /// The rows during a [`ListLoading::Spinner`] load: as tall as their
    /// header, never growing into the seat.
    ListSpinnerRows<idea_ui::IdeaThemeRef> {
        base(_t) {
            flex_direction: FlexDirection::Column,
            align_items: AlignItems::Stretch,
            flex_grow: 0.0,
            flex_shrink: 0.0,
        }
    }
}

stylesheet! {
    /// The spinner under the header, near the top of the seat.
    ListSpinnerSeat<idea_ui::IdeaThemeRef> {
        base(t) {
            flex_direction: FlexDirection::Column,
            align_items: AlignItems::Center,
            padding_vertical: t.spacing.xl(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_load_in_flight_is_loading_even_over_an_old_error() {
        assert_eq!(ListPhase::of(true, Some("offline")), ListPhase::Loading);
        assert_eq!(ListPhase::of(false, Some("offline")), ListPhase::Failed("offline".into()));
        assert_eq!(ListPhase::of(false, None::<String>), ListPhase::Ready);
    }

    #[test]
    fn no_rows_and_no_narrowing_is_blank() {
        assert_eq!(shown(&ListPhase::Ready, true, false), Shown::Blank);
    }

    #[test]
    fn no_rows_under_a_filter_is_empty_not_blank() {
        assert_eq!(shown(&ListPhase::Ready, true, true), Shown::NoMatch);
    }

    #[test]
    fn rows_show_whatever_the_narrowing() {
        assert_eq!(shown(&ListPhase::Ready, false, false), Shown::Rows);
        assert_eq!(shown(&ListPhase::Ready, false, true), Shown::Rows);
    }

    #[test]
    fn the_load_decides_before_the_rows_do() {
        assert_eq!(shown(&ListPhase::Loading, true, false), Shown::Loading);
        assert_eq!(shown(&ListPhase::Loading, false, true), Shown::Loading);
        assert_eq!(
            shown(&ListPhase::Failed("offline".into()), true, false),
            Shown::Failed("offline".into()),
        );
    }
}

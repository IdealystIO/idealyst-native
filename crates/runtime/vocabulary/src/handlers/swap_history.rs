//! The back history a swap navigator keeps when it opts in
//! (`swap_navigator(..).back_history(true)`).
//!
//! A swap navigator shows one screen at a time and has no stack: by
//! default nothing remembers where it was, which is right for tabs (Back
//! should not walk through every tab tapped). With `back_history` on it
//! records the screens it left, and Back returns to them:
//!
//! - a `Select` to a different screen records the screen being left;
//! - a `Select` of the screen already shown (a query change, a re-tap)
//!   records nothing;
//! - a `Replace` records nothing (it swaps the current entry);
//! - going back takes the newest entry and shows it, recording nothing;
//! - a `Select` the platform made by walking its own history (web
//!   `popstate`, through URL sync) onto the newest entry is that same
//!   step back, so it takes the entry instead of recording a new one.
//!
//! This module is the bookkeeping only, kept free of the handler so the
//! policy is tested on its own; `mount_swap_navigator` feeds it every
//! command it dispatches.

use runtime_shared::primitives::navigator::QueryParams;

/// One screen the navigator showed: its route, its full path (with the
/// navigator's base) and its query.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SwapVisit {
    pub(crate) route: &'static str,
    pub(crate) path: String,
    pub(crate) query: QueryParams,
}

/// What a dispatched command was, for the history.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SwapStep {
    /// A forward selection by the app (a tab, a link, `NavHandle`).
    Select,
    /// A selection the platform made walking its own history (web
    /// `popstate`): forward or back, the history decides.
    PlatformSelect,
    /// A replace of the current entry.
    Replace,
    /// The navigator going back to the entry [`SwapHistory::take_back`]
    /// returned.
    Back,
}

/// The screens left behind, oldest first, and the one shown now.
#[derive(Debug)]
pub(crate) struct SwapHistory {
    entries: Vec<SwapVisit>,
    current: SwapVisit,
}

impl SwapHistory {
    pub(crate) fn new(current: SwapVisit) -> Self {
        Self { entries: Vec::new(), current }
    }

    /// Whether Back has somewhere to go.
    pub(crate) fn can_go_back(&self) -> bool {
        !self.entries.is_empty()
    }

    /// The visits, oldest first, then the current one.
    pub(crate) fn visits(&self) -> impl Iterator<Item = &SwapVisit> {
        self.entries.iter().chain(std::iter::once(&self.current))
    }

    /// The entry Back returns to, taken off the history; `None` when there
    /// is none. The caller then shows it and reports it as
    /// [`SwapStep::Back`].
    pub(crate) fn take_back(&mut self) -> Option<SwapVisit> {
        self.entries.pop()
    }

    /// Record that the navigator now shows `to`, arrived at by `step`.
    pub(crate) fn note(&mut self, to: SwapVisit, step: SwapStep) {
        match step {
            SwapStep::Back | SwapStep::Replace => {}
            _ if to.path == self.current.path => {}
            SwapStep::PlatformSelect if self.entries.last().is_some_and(|e| e.path == to.path) => {
                self.entries.pop();
            }
            SwapStep::Select | SwapStep::PlatformSelect => {
                let left = std::mem::replace(&mut self.current, to.clone());
                self.entries.push(left);
            }
        }
        self.current = to;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn visit(route: &'static str) -> SwapVisit {
        SwapVisit { route, path: format!("/{route}"), query: QueryParams::default() }
    }

    fn routes(h: &SwapHistory) -> Vec<&'static str> {
        h.visits().map(|v| v.route).collect()
    }

    #[test]
    fn a_selection_records_the_screen_it_leaves_and_back_returns_to_it() {
        let mut h = SwapHistory::new(visit("home"));
        assert!(!h.can_go_back(), "nothing behind the first screen");
        h.note(visit("search"), SwapStep::Select);
        h.note(visit("task"), SwapStep::Select);
        assert_eq!(routes(&h), ["home", "search", "task"]);
        let back = h.take_back().expect("an entry");
        assert_eq!(back.route, "search");
        h.note(back, SwapStep::Back);
        assert_eq!(routes(&h), ["home", "search"]);
        let back = h.take_back().unwrap();
        h.note(back, SwapStep::Back);
        assert_eq!(routes(&h), ["home"]);
        assert!(h.take_back().is_none(), "Back at the first screen has nowhere to go");
    }

    #[test]
    fn reselecting_the_shown_screen_and_replacing_record_nothing() {
        let mut h = SwapHistory::new(visit("home"));
        let mut same = visit("home");
        same.query.set("filter", "open");
        h.note(same.clone(), SwapStep::Select);
        assert!(!h.can_go_back(), "a query change on the same screen is not a step");
        assert_eq!(h.current, same, "its query is current");
        h.note(visit("login"), SwapStep::Replace);
        assert_eq!(routes(&h), ["login"], "a replace swaps the current entry");
    }

    /// Web: browser Back pops the URL and URL sync selects the previous
    /// screen; that is the same step back, so the history agrees with the
    /// browser's instead of growing.
    #[test]
    fn a_platform_selection_onto_the_newest_entry_is_a_step_back() {
        let mut h = SwapHistory::new(visit("home"));
        h.note(visit("search"), SwapStep::Select);
        h.note(visit("home"), SwapStep::PlatformSelect);
        assert_eq!(routes(&h), ["home"]);
        assert!(!h.can_go_back());
        // Browser Forward: onto a screen that is not behind, a step forward.
        h.note(visit("search"), SwapStep::PlatformSelect);
        assert_eq!(routes(&h), ["home", "search"]);
    }

    /// The app selecting the screen it came from is a new step, as in a
    /// browser: Back then returns to where it just was.
    #[test]
    fn an_app_selection_of_the_previous_screen_is_a_new_step() {
        let mut h = SwapHistory::new(visit("home"));
        h.note(visit("search"), SwapStep::Select);
        h.note(visit("home"), SwapStep::Select);
        assert_eq!(routes(&h), ["home", "search", "home"]);
        assert_eq!(h.visits().count(), 3, "two screens behind the current one");
    }
}

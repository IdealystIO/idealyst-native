//! The history a swap navigator keeps: the screens it left, the screens
//! a step back left ahead of it, and the scroll offset each was left at.
//!
//! Every swap navigator keeps it. Whether Back may walk it is the opt-in
//! (`swap_navigator(..).back_history(true)`): without that, a swap has
//! tab semantics (Back does not walk through every tab tapped), and the
//! record serves only the platform's own history walks (web Back and
//! Forward), so each entry it returns to gets its own scroll offset back.
//! That record is capped ([`SwapHistory::capped`]); a back history isn't.
//!
//! Steps:
//!
//! - a `Select` to a different screen records the screen being left and
//!   drops everything ahead (a browser push does the same);
//! - a `Select` of the screen already shown (a query change, a re-tap)
//!   records nothing;
//! - a `Replace` swaps the current entry for a new one and keeps what is
//!   ahead (a browser replace does the same);
//! - going back takes the newest entry behind and shows it; the screen
//!   left goes ahead;
//! - a `Select` the platform made walking its own history (web
//!   `popstate`, through URL sync) lands on a recorded entry when there
//!   is one: behind for a walk back, ahead for a walk forward. When the
//!   platform can't say which way it walked, the newest entry behind
//!   with that path wins, then the nearest one ahead. A landing on no
//!   recorded entry is a new step.
//!
//! Each entry has an id. The navigator stages a command with the id of
//! the entry it lands on and, when it commits, records the offset the
//! screen it leaves was at on the entry that screen was showing
//! ([`SwapHistory::set_scroll`]). Ids, not positions: several commands can
//! be staged before one commits, and an entry's position moves as
//! entries go behind and ahead.
//!
//! This module is the bookkeeping only, kept free of the handler so the
//! policy is tested on its own; `mount_swap_navigator` feeds it every
//! command it dispatches.

use runtime_shared::primitives::navigator::QueryParams;

use super::navigator::url_sync::HistoryWalk;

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
    /// `popstate`), in the direction it reported.
    PlatformSelect(HistoryWalk),
    /// A replace of the current entry.
    Replace,
    /// The navigator going back to the entry [`SwapHistory::back_target`]
    /// returned.
    Back,
}

/// One history entry: the visit, its id, and the offset the screen was
/// left at (`None` until it has been left).
#[derive(Debug)]
struct Entry {
    visit: SwapVisit,
    id: u64,
    scroll: Option<(f32, f32)>,
}

/// Where a step landed: the entry's id, and whether it was already in the
/// record (a step back or forward) rather than new.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Landing {
    pub(crate) entry: u64,
    pub(crate) recorded: bool,
}

/// The entries behind (oldest first), the one shown, and the entries
/// ahead (the nearest LAST).
#[derive(Debug)]
pub(crate) struct SwapHistory {
    behind: Vec<Entry>,
    current: Entry,
    ahead: Vec<Entry>,
    next_id: u64,
    /// The most entries kept behind; the oldest go first. `None` keeps
    /// them all.
    limit: Option<usize>,
}

/// The entries a record kept only for scroll restoration holds behind the
/// current one. A browser keeps 50 entries of session history per tab
/// (Chrome's `kMaxSessionHistoryEntries`), so a web walk never reaches
/// further back than this, and a long-lived app switching tabs all day
/// holds a bounded record.
pub(crate) const SCROLL_RECORD_LIMIT: usize = 50;

impl SwapHistory {
    /// A back history: every entry is kept, as Back may walk to any of
    /// them.
    pub(crate) fn new(current: SwapVisit) -> Self {
        Self { behind: Vec::new(), current: Entry { visit: current, id: 1, scroll: None }, ahead: Vec::new(), next_id: 2, limit: None }
    }

    /// A record kept for scroll restoration only: at most
    /// [`SCROLL_RECORD_LIMIT`] entries behind.
    pub(crate) fn capped(current: SwapVisit) -> Self {
        Self { limit: Some(SCROLL_RECORD_LIMIT), ..Self::new(current) }
    }

    /// Whether Back has somewhere to go.
    pub(crate) fn can_go_back(&self) -> bool {
        !self.behind.is_empty()
    }

    /// The visits behind, oldest first, then the current one.
    #[cfg(any(test, feature = "robot"))]
    pub(crate) fn visits(&self) -> impl Iterator<Item = &SwapVisit> {
        self.behind.iter().chain(std::iter::once(&self.current)).map(|e| &e.visit)
    }

    /// The id of the entry shown now.
    pub(crate) fn current_entry(&self) -> u64 {
        self.current.id
    }

    /// The entry Back returns to; `None` when there is none. The caller
    /// then dispatches it and reports it as [`SwapStep::Back`], which
    /// moves it.
    pub(crate) fn back_target(&self) -> Option<SwapVisit> {
        self.behind.last().map(|e| e.visit.clone())
    }

    /// Record the offset the screen showing entry `id` was left at. An
    /// entry no longer in the record (dropped by a later step) is
    /// ignored.
    pub(crate) fn set_scroll(&mut self, id: u64, at: (f32, f32)) {
        if let Some(e) = self.entry_mut(id) {
            e.scroll = Some(at);
        }
    }

    /// The offset entry `id` was left at, if it is in the record and has
    /// been left.
    pub(crate) fn scroll_of(&self, id: u64) -> Option<(f32, f32)> {
        self.entries().find(|e| e.id == id).and_then(|e| e.scroll)
    }

    fn entries(&self) -> impl Iterator<Item = &Entry> {
        self.behind.iter().chain(std::iter::once(&self.current)).chain(self.ahead.iter())
    }

    fn entry_mut(&mut self, id: u64) -> Option<&mut Entry> {
        self.behind.iter_mut().chain(std::iter::once(&mut self.current)).chain(self.ahead.iter_mut()).find(|e| e.id == id)
    }

    fn fresh(&mut self, visit: SwapVisit) -> Entry {
        let id = self.next_id;
        self.next_id += 1;
        Entry { visit, id, scroll: None }
    }

    /// Record that the navigator now shows `to`, arrived at by `step`,
    /// and say which entry that is.
    pub(crate) fn note(&mut self, to: SwapVisit, step: SwapStep) -> Landing {
        let landing = match step {
            SwapStep::Back => match self.behind.len().checked_sub(1) {
                Some(at) => self.walk_back_to(at, to),
                None => self.replace(to),
            },
            SwapStep::Replace => self.replace(to),
            _ if to.path == self.current.visit.path => {
                self.current.visit = to;
                Landing { entry: self.current.id, recorded: true }
            }
            SwapStep::Select => self.push(to),
            SwapStep::PlatformSelect(walk) => {
                let behind = || self.behind.iter().rposition(|e| e.visit.path == to.path);
                let ahead = || self.ahead.iter().rposition(|e| e.visit.path == to.path);
                match walk {
                    HistoryWalk::Back => behind().map(|at| self.walk_back_to(at, to.clone())),
                    HistoryWalk::Forward => ahead().map(|at| self.walk_forward_to(at, to.clone())),
                    HistoryWalk::Unknown => {
                        let newest_behind = self.behind.last().is_some_and(|e| e.visit.path == to.path);
                        let nearest_ahead = self.ahead.last().is_some_and(|e| e.visit.path == to.path);
                        if newest_behind {
                            Some(self.walk_back_to(self.behind.len() - 1, to.clone()))
                        } else if nearest_ahead {
                            Some(self.walk_forward_to(self.ahead.len() - 1, to.clone()))
                        } else {
                            None
                        }
                    }
                }
                .unwrap_or_else(|| self.push(to))
            }
        };
        if let Some(limit) = self.limit {
            let over = self.behind.len().saturating_sub(limit);
            self.behind.drain(..over);
        }
        landing
    }

    /// A new entry on top: the current one goes behind, everything ahead
    /// is dropped.
    fn push(&mut self, to: SwapVisit) -> Landing {
        let new = self.fresh(to);
        let left = std::mem::replace(&mut self.current, new);
        self.behind.push(left);
        self.ahead.clear();
        Landing { entry: self.current.id, recorded: false }
    }

    /// A new entry in the current one's place; what is ahead stays.
    fn replace(&mut self, to: SwapVisit) -> Landing {
        self.current = self.fresh(to);
        Landing { entry: self.current.id, recorded: false }
    }

    /// Show `behind[at]`: it and everything after it come off the record
    /// behind, and every entry passed over goes ahead, the nearest last.
    fn walk_back_to(&mut self, at: usize, to: SwapVisit) -> Landing {
        let mut passed: Vec<Entry> = self.behind.drain(at..).collect();
        let mut landed = passed.remove(0);
        landed.visit = to;
        let left = std::mem::replace(&mut self.current, landed);
        self.ahead.push(left);
        self.ahead.extend(passed.into_iter().rev());
        Landing { entry: self.current.id, recorded: true }
    }

    /// Show `ahead[at]`: the mirror of [`Self::walk_back_to`].
    fn walk_forward_to(&mut self, at: usize, to: SwapVisit) -> Landing {
        let mut passed: Vec<Entry> = self.ahead.drain(at..).collect();
        let mut landed = passed.remove(0);
        landed.visit = to;
        let left = std::mem::replace(&mut self.current, landed);
        self.behind.push(left);
        self.behind.extend(passed.into_iter().rev());
        Landing { entry: self.current.id, recorded: true }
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

    fn ahead(h: &SwapHistory) -> Vec<&'static str> {
        h.ahead.iter().rev().map(|e| e.visit.route).collect()
    }

    fn back(h: &mut SwapHistory) -> Landing {
        let to = h.back_target().expect("an entry behind");
        h.note(to, SwapStep::Back)
    }

    #[test]
    fn a_selection_records_the_screen_it_leaves_and_back_returns_to_it() {
        let mut h = SwapHistory::new(visit("home"));
        assert!(!h.can_go_back(), "nothing behind the first screen");
        h.note(visit("search"), SwapStep::Select);
        h.note(visit("task"), SwapStep::Select);
        assert_eq!(routes(&h), ["home", "search", "task"]);
        assert_eq!(h.back_target().expect("an entry").route, "search");
        back(&mut h);
        assert_eq!(routes(&h), ["home", "search"]);
        back(&mut h);
        assert_eq!(routes(&h), ["home"]);
        assert!(h.back_target().is_none(), "Back at the first screen has nowhere to go");
        assert_eq!(ahead(&h), ["search", "task"], "the screens stepped back from are ahead, nearest first");
    }

    #[test]
    fn reselecting_the_shown_screen_and_replacing_record_nothing() {
        let mut h = SwapHistory::new(visit("home"));
        let mut same = visit("home");
        same.query.set("filter", "open");
        let at = h.current_entry();
        let landing = h.note(same.clone(), SwapStep::Select);
        assert_eq!(landing.entry, at, "the same entry");
        assert!(!h.can_go_back(), "a query change on the same screen is not a step");
        assert_eq!(h.current.visit, same, "its query is current");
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
        h.note(visit("home"), SwapStep::PlatformSelect(HistoryWalk::Unknown));
        assert_eq!(routes(&h), ["home"]);
        assert!(!h.can_go_back());
        // Browser Forward: onto the screen just stepped back from.
        let landing = h.note(visit("search"), SwapStep::PlatformSelect(HistoryWalk::Unknown));
        assert!(landing.recorded, "a step forward onto a recorded entry");
        assert_eq!(routes(&h), ["home", "search"]);
    }

    /// The app selecting the screen it came from is a new step, as in a
    /// browser: Back then returns to where it just was.
    #[test]
    fn an_app_selection_of_the_previous_screen_is_a_new_step() {
        let mut h = SwapHistory::new(visit("home"));
        h.note(visit("search"), SwapStep::Select);
        let landing = h.note(visit("home"), SwapStep::Select);
        assert!(!landing.recorded);
        assert_eq!(routes(&h), ["home", "search", "home"]);
        assert_eq!(h.visits().count(), 3, "two screens behind the current one");
    }

    /// The per-entry part of #3923: two entries for the same path keep
    /// their own offsets, and a walk lands on the one it reached.
    #[test]
    fn each_entry_keeps_its_own_offset() {
        let mut h = SwapHistory::new(visit("list"));
        let first = h.current_entry();
        h.note(visit("detail"), SwapStep::Select);
        h.set_scroll(first, (0.0, 500.0));
        let detail = h.current_entry();
        let second = h.note(visit("list"), SwapStep::Select).entry;
        h.set_scroll(detail, (0.0, 40.0));
        assert_ne!(first, second, "the same path twice is two entries");
        h.note(visit("detail"), SwapStep::Select);
        h.set_scroll(second, (0.0, 100.0));

        let to_list = back(&mut h);
        assert_eq!((to_list.entry, h.scroll_of(to_list.entry)), (second, Some((0.0, 100.0))));
        let to_detail = back(&mut h);
        assert_eq!((to_detail.entry, h.scroll_of(to_detail.entry)), (detail, Some((0.0, 40.0))));
        let to_first = back(&mut h);
        assert_eq!((to_first.entry, h.scroll_of(to_first.entry)), (first, Some((0.0, 500.0))));
    }

    /// Browser Forward lands on the entry ahead, even when the same path
    /// is also the newest entry behind (A, B, A, then Back: A is on both
    /// sides of B). Only the platform's direction tells them apart.
    #[test]
    fn a_walk_forward_lands_ahead_when_the_path_is_also_behind() {
        let mut h = SwapHistory::new(visit("a"));
        let a1 = h.current_entry();
        h.note(visit("b"), SwapStep::Select);
        let a2 = h.note(visit("a"), SwapStep::Select).entry;
        h.note(visit("b"), SwapStep::PlatformSelect(HistoryWalk::Back));
        assert_eq!(ahead(&h), ["a"]);
        let forward = h.note(visit("a"), SwapStep::PlatformSelect(HistoryWalk::Forward));
        assert_eq!(forward, Landing { entry: a2, recorded: true });
        h.note(visit("b"), SwapStep::PlatformSelect(HistoryWalk::Back));
        let back = h.note(visit("a"), SwapStep::PlatformSelect(HistoryWalk::Back));
        assert_eq!(back, Landing { entry: a1, recorded: true });
    }

    /// A jump several entries back (the Back button's long-press menu)
    /// passes entries over; they go ahead in order.
    #[test]
    fn a_jump_back_moves_every_passed_entry_ahead() {
        let mut h = SwapHistory::new(visit("a"));
        h.note(visit("b"), SwapStep::Select);
        h.note(visit("c"), SwapStep::Select);
        h.note(visit("d"), SwapStep::Select);
        let landing = h.note(visit("a"), SwapStep::PlatformSelect(HistoryWalk::Back));
        assert!(landing.recorded);
        assert_eq!(routes(&h), ["a"]);
        assert_eq!(ahead(&h), ["b", "c", "d"]);
        let landing = h.note(visit("c"), SwapStep::PlatformSelect(HistoryWalk::Forward));
        assert!(landing.recorded);
        assert_eq!(routes(&h), ["a", "b", "c"]);
        assert_eq!(ahead(&h), ["d"]);
    }

    #[test]
    fn an_app_selection_drops_what_is_ahead_and_a_replace_keeps_it() {
        let mut h = SwapHistory::new(visit("a"));
        h.note(visit("b"), SwapStep::Select);
        back(&mut h);
        h.note(visit("login"), SwapStep::Replace);
        assert_eq!(ahead(&h), ["b"], "a replace keeps what is ahead");
        h.note(visit("c"), SwapStep::Select);
        assert!(ahead(&h).is_empty(), "a new step drops it");
        let landing = h.note(visit("b"), SwapStep::PlatformSelect(HistoryWalk::Forward));
        assert!(!landing.recorded, "nothing ahead to land on: a new entry");
    }

    #[test]
    fn a_capped_record_keeps_the_newest_entries_behind() {
        let mut h = SwapHistory::capped(visit("start"));
        for _ in 0..SCROLL_RECORD_LIMIT {
            h.note(visit("x"), SwapStep::Select);
            h.note(visit("y"), SwapStep::Select);
        }
        assert_eq!(h.behind.len(), SCROLL_RECORD_LIMIT);
        assert!(h.visits().all(|v| v.route != "start"), "the oldest went first");
        let mut unbounded = SwapHistory::new(visit("start"));
        for _ in 0..SCROLL_RECORD_LIMIT {
            unbounded.note(visit("x"), SwapStep::Select);
            unbounded.note(visit("y"), SwapStep::Select);
        }
        assert_eq!(unbounded.behind.len(), 2 * SCROLL_RECORD_LIMIT, "a back history keeps everything");
    }
}

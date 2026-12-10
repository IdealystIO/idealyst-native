//! Which badge the platform should show: the portable half, with no platform
//! call in it.

use crate::Badge;

/// The badge set with [`crate::set_badge`], and the ones held by mounted
/// [`crate::use_badge`] calls. The last mounted hold wins; with none, the set
/// badge shows.
#[derive(Default)]
pub(crate) struct Policy {
    set: Option<Badge>,
    /// `(id, badge)`, in mount order.
    holds: Vec<(u64, Option<Badge>)>,
    next_id: u64,
    /// What the platform was last told. `None`: never told.
    told: Option<Option<Badge>>,
}

impl Policy {
    pub(crate) fn set(&mut self, badge: Option<Badge>) {
        self.set = badge;
    }

    pub(crate) fn hold(&mut self, badge: Option<Badge>) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        self.holds.push((id, badge));
        id
    }

    pub(crate) fn update(&mut self, id: u64, badge: Option<Badge>) {
        if let Some(hold) = self.holds.iter_mut().find(|(i, _)| *i == id) {
            hold.1 = badge;
        }
    }

    pub(crate) fn release(&mut self, id: u64) {
        self.holds.retain(|(i, _)| *i != id);
    }

    /// The badge that shows now. A count of zero shows nothing, as `None`.
    pub(crate) fn shown(&self) -> Option<Badge> {
        let badge = match self.holds.last() {
            Some((_, badge)) => *badge,
            None => self.set,
        };
        badge.filter(|b| *b != Badge::Count(0))
    }

    /// What to tell the platform now, if it changed.
    pub(crate) fn take_call(&mut self) -> Option<Option<Badge>> {
        let shown = self.shown();
        (self.told != Some(shown)).then(|| {
            self.told = Some(shown);
            shown
        })
    }

    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(crate) fn holds(&self) -> usize {
        self.holds.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_mounted_hold_wins_and_the_set_badge_returns_after() {
        let mut p = Policy::default();
        p.set(Some(Badge::Count(2)));
        assert_eq!(p.take_call(), Some(Some(Badge::Count(2))));
        let a = p.hold(Some(Badge::Dot));
        let b = p.hold(Some(Badge::Count(7)));
        assert_eq!(p.take_call(), Some(Some(Badge::Count(7))));
        p.update(a, None);
        assert_eq!(p.take_call(), None, "an earlier hold changing shows nothing new");
        p.release(b);
        assert_eq!(p.take_call(), Some(None), "the earlier hold, now empty, shows");
        p.release(a);
        assert_eq!(p.take_call(), Some(Some(Badge::Count(2))));
    }

    #[test]
    fn a_count_of_zero_is_no_badge() {
        let mut p = Policy::default();
        p.set(Some(Badge::Count(0)));
        assert_eq!(p.take_call(), Some(None), "the first call always tells");
        p.set(None);
        assert_eq!(p.take_call(), None, "zero and none are the same badge");
    }
}

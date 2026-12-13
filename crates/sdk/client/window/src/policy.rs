//! Which value the platform should show for a stackable setting (the title,
//! the edited dot): the portable half, with no platform call in it.

/// The value set with a `set_*` call, and the ones held by mounted `use_*`
/// calls. The last mounted hold wins; with none, the set value shows.
pub(crate) struct Stack<T> {
    set: Option<T>,
    /// `(id, value)`, in mount order.
    holds: Vec<(u64, T)>,
    next_id: u64,
    /// What the platform was last told. `None`: never told.
    told: Option<T>,
}

impl<T: Clone + PartialEq> Stack<T> {
    /// A stack with nothing set: nothing is told until something is.
    pub(crate) fn new() -> Self {
        Self { set: None, holds: Vec::new(), next_id: 0, told: None }
    }

    /// A stack whose resting value is `base`, already on show (the window
    /// starts with it), so the first call is a change from it.
    pub(crate) fn with_base(base: T) -> Self {
        Self { set: Some(base.clone()), holds: Vec::new(), next_id: 0, told: Some(base) }
    }

    pub(crate) fn set(&mut self, value: T) {
        self.set = Some(value);
    }

    pub(crate) fn hold(&mut self, value: T) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        self.holds.push((id, value));
        id
    }

    pub(crate) fn update(&mut self, id: u64, value: T) {
        if let Some(hold) = self.holds.iter_mut().find(|(i, _)| *i == id) {
            hold.1 = value;
        }
    }

    pub(crate) fn release(&mut self, id: u64) {
        self.holds.retain(|(i, _)| *i != id);
    }

    /// The value that shows now, `None` when nothing was ever set or held.
    pub(crate) fn shown(&self) -> Option<T> {
        match self.holds.last() {
            Some((_, v)) => Some(v.clone()),
            None => self.set.clone(),
        }
    }

    /// What to tell the platform now, if it changed. Nothing to show (all
    /// holds gone, nothing set) leaves the platform as it is.
    pub(crate) fn take_call(&mut self) -> Option<T> {
        let shown = self.shown()?;
        (self.told.as_ref() != Some(&shown)).then(|| {
            self.told = Some(shown.clone());
            shown
        })
    }

    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(crate) fn holds(&self) -> usize {
        self.holds.len()
    }
}

/// A content size limit, held so a limit is applied only once per change.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Limits {
    pub min: Option<crate::Size>,
    pub max: Option<crate::Size>,
}

impl Limits {
    /// `size` brought inside the limits (a max smaller than the min gives
    /// way to the min). For the legs that resize a window into new limits.
    #[cfg_attr(not(any(test, target_os = "macos", target_os = "windows")), allow(dead_code))]
    pub(crate) fn clamp(&self, size: crate::Size) -> crate::Size {
        let mut w = size.width;
        let mut h = size.height;
        if let Some(max) = self.max {
            w = w.min(max.width);
            h = h.min(max.height);
        }
        if let Some(min) = self.min {
            w = w.max(min.width);
            h = h.max(min.height);
        }
        crate::Size::new(w, h)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Size;

    #[test]
    fn the_last_mounted_hold_wins_and_the_set_value_returns_after() {
        let mut s = Stack::new();
        assert_eq!(s.take_call(), None, "nothing set: nothing told");
        s.set("Doc".to_string());
        assert_eq!(s.take_call(), Some("Doc".to_string()));
        let a = s.hold("A".to_string());
        let b = s.hold("B".to_string());
        assert_eq!(s.take_call(), Some("B".to_string()));
        s.update(a, "A2".to_string());
        assert_eq!(s.take_call(), None, "an earlier hold changing shows nothing new");
        s.release(b);
        assert_eq!(s.take_call(), Some("A2".to_string()));
        s.release(a);
        assert_eq!(s.take_call(), Some("Doc".to_string()));
    }

    #[test]
    fn with_nothing_set_the_last_value_stays_when_the_holds_go() {
        let mut s = Stack::new();
        let a = s.hold("A".to_string());
        assert_eq!(s.take_call(), Some("A".to_string()));
        s.release(a);
        assert_eq!(s.take_call(), None);
    }

    #[test]
    fn a_based_stack_tells_only_changes_from_its_base() {
        let mut s = Stack::with_base(false);
        assert_eq!(s.take_call(), None, "the window already shows the base");
        let a = s.hold(true);
        assert_eq!(s.take_call(), Some(true));
        s.release(a);
        assert_eq!(s.take_call(), Some(false), "back to the base");
    }

    #[test]
    fn limits_clamp_a_size_and_the_minimum_wins_a_conflict() {
        let l = Limits { min: Some(Size::new(400.0, 300.0)), max: Some(Size::new(800.0, 600.0)) };
        assert_eq!(l.clamp(Size::new(100.0, 1000.0)), Size::new(400.0, 600.0));
        assert_eq!(l.clamp(Size::new(500.0, 500.0)), Size::new(500.0, 500.0));
        let conflict = Limits { min: Some(Size::new(900.0, 100.0)), max: Some(Size::new(800.0, 600.0)) };
        assert_eq!(conflict.clamp(Size::new(850.0, 200.0)).width, 900.0);
        assert_eq!(Limits::default().clamp(Size::new(3.0, 4.0)), Size::new(3.0, 4.0));
    }
}

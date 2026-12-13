//! Keeping the platform's edit menu (iOS `UIEditMenuInteraction`,
//! Android's floating `ActionMode`) in step with the one the engine asks
//! for (`render_wgpu::Host::edit_menu`, polled after every frame).
//!
//! The shell shows the menu when the engine starts asking for one, shows
//! it again when what it asks for changes (Select All grew the selection,
//! so the rect and the commands differ), and hides it when the engine
//! stops. Two things close the menu from the platform's side, and they
//! mean different things:
//!
//! - **The user picked a command.** Both platforms close the menu after
//!   running an item. The engine already decided what follows (Select All
//!   keeps a menu open over the larger selection), so the engine is not
//!   told; the next sync shows its menu again if it still wants one.
//! - **The user closed it** (Android's Back, a tap outside the menu): the
//!   engine is told (`Host::edit_menu_dismissed`), so it stops asking.
//!
//! Generic over the menu so it is tested here without the engine.

/// What the shell does to the platform's menu after a sync.
#[derive(Clone, Debug, PartialEq)]
pub enum MenuAction<M> {
    /// Nothing changed.
    None,
    /// Show this menu, replacing any one showing.
    Show(M),
    /// Hide the menu showing.
    Hide,
}

/// The menu the platform is showing, and whether a command just closed
/// it.
#[derive(Debug)]
pub struct EditMenuSync<M> {
    shown: Option<M>,
    command_chosen: bool,
}

impl<M> Default for EditMenuSync<M> {
    fn default() -> Self {
        EditMenuSync { shown: None, command_chosen: false }
    }
}

impl<M: Clone + PartialEq> EditMenuSync<M> {
    /// The menu the platform is showing, as far as the shell knows.
    pub fn shown(&self) -> Option<&M> {
        self.shown.as_ref()
    }

    /// Reconcile with the menu the engine wants now.
    pub fn sync(&mut self, wanted: Option<M>) -> MenuAction<M> {
        if wanted == self.shown {
            return MenuAction::None;
        }
        self.shown = wanted.clone();
        match wanted {
            Some(menu) => MenuAction::Show(menu),
            None => MenuAction::Hide,
        }
    }

    /// The user picked a command from the menu; the shell runs it on the
    /// engine (`Host::run_edit_command`) next.
    pub fn command_chosen(&mut self) {
        self.command_chosen = true;
    }

    /// The platform closed its menu itself. Whether the engine should be
    /// told the user dismissed it: not when a command closed it, nor when
    /// the shell hid it (nothing was showing by then).
    pub fn platform_closed(&mut self) -> bool {
        let by_user = self.shown.is_some() && !self.command_chosen;
        self.shown = None;
        self.command_chosen = false;
        by_user
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shows_once_reshows_on_change_and_hides() {
        let mut s = EditMenuSync::default();
        assert_eq!(s.sync(None), MenuAction::None);
        assert_eq!(s.sync(Some(1)), MenuAction::Show(1));
        assert_eq!(s.sync(Some(1)), MenuAction::None, "the same menu is left showing");
        assert_eq!(s.sync(Some(2)), MenuAction::Show(2), "a changed menu is shown again");
        assert_eq!(s.sync(None), MenuAction::Hide);
        assert_eq!(s.sync(None), MenuAction::None);
    }

    #[test]
    fn a_user_dismissal_is_reported_and_a_command_or_the_shell_closing_is_not() {
        let mut s = EditMenuSync::default();
        s.sync(Some(1));
        assert!(s.platform_closed(), "Back or a tap outside: the engine is told");

        s.sync(Some(1));
        s.command_chosen();
        assert!(!s.platform_closed(), "a command closed it: the engine already knows");
        assert_eq!(s.sync(Some(1)), MenuAction::Show(1), "Select All's menu shows again");

        s.sync(None);
        assert!(!s.platform_closed(), "the shell hid it");
    }
}

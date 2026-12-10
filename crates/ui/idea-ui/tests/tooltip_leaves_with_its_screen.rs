//! A Tooltip whose trigger leaves the screen while its bubble is up
//! (LumiTask #907: hover a "Back" icon button, click it, and the "Back"
//! bubble stays floating over the next screen).
//!
//! A pointer leave never reports this: the trigger is gone, or hidden on a
//! screen the navigator keeps behind the new one. These tests pin down
//! what must happen instead, mounted on the recording host inside a real
//! navigator.
//!
//! Timers run through host-mock's pumped scheduler; `elapse` fires the
//! queued `after_ms` timers with their delays collapsed.

use std::cell::RefCell;
use std::rc::Rc;

use host_mock::Harness;
use idea_ui::{install_idea_theme, light_theme, Tooltip};
use runtime_core::ui;
use runtime_scene::realize;
use runtime_shared::primitives::navigator::Route;
use runtime_vocabulary::builders::{stack_navigator, swap_navigator, text};
use runtime_vocabulary::prims::NavHandle;

const HOME: Route = Route::new("home", "/home");
const SETTINGS: Route = Route::new("settings", "/settings");

fn settings_screen() -> runtime_scene::Element {
    ui! {
        view {
            Tooltip(text = "Back") { text { "‹" } }
        }
    }
}

struct Nav {
    h: Harness,
    /// Bubble portals mounted and not released: node → hidden.
    portals: RefCell<Vec<(String, bool)>>,
    handle: NavHandle,
    _realized: runtime_scene::Realized<u32>,
}

impl Nav {
    fn mount(stack: bool) -> Nav {
        host_mock::pump::install_scheduler();
        let h = Harness::new();
        let slot: Rc<RefCell<Option<NavHandle>>> = Rc::default();
        let realized = h.world.enter(|| {
            install_idea_theme(light_theme());
            let s = slot.clone();
            let element = if stack {
                stack_navigator(&HOME)
                    .screen(HOME, |_| text().content("home").build())
                    .screen(SETTINGS, |_| settings_screen())
                    .on_handle(move |handle| *s.borrow_mut() = Some(handle))
                    .build()
            } else {
                swap_navigator(&HOME)
                    .screen(HOME, |_| text().content("home").build())
                    .screen(SETTINGS, |_| settings_screen())
                    .on_handle(move |handle| *s.borrow_mut() = Some(handle))
                    .build()
            };
            realize(&h.backend, &h.registry, element)
        });
        h.flush();
        let handle = slot.borrow_mut().take().expect("handle at mount");
        Nav { h, portals: RefCell::default(), handle, _realized: realized }
    }

    fn go(&self, f: impl FnOnce(&NavHandle)) {
        self.h.world.enter(|| f(&self.handle));
        self.h.flush();
        self.elapse();
    }

    fn hover_last(&self, entering: bool) {
        let handler = self.h.shared.hover_handlers.borrow().last().expect("a trigger").1.clone();
        self.h.world.enter(|| handler(entering));
        self.h.flush();
    }

    fn elapse(&self) {
        host_mock::pump::pump_timers();
        self.h.flush();
    }

    /// Bubble portals on screen: mounted, not released, not hidden.
    fn visible_bubbles(&self) -> usize {
        let mut live = self.portals.borrow_mut();
        for op in self.h.take_log() {
            let mut words = op.split_whitespace();
            match (words.next(), words.next(), words.next()) {
                (Some("create"), Some(n), Some("portal")) => live.push((n.to_string(), false)),
                (Some("release_portal"), Some(n), _) => live.retain(|(p, _)| p != n),
                (Some("set_portal_hidden"), Some(n), Some(hidden)) => {
                    for (p, h) in live.iter_mut() {
                        if p == n {
                            *h = hidden == "true";
                        }
                    }
                }
                _ => {}
            }
        }
        live.iter().filter(|(_, hidden)| !hidden).count()
    }
}

/// The stack pops the screen holding a shown tooltip: the bubble goes with
/// it. Held already before the #907 fix; kept as the other half of the
/// report's "the trigger unmounts".
#[test]
fn tooltip_bubble_leaves_with_a_popped_screen() {
    let nav = Nav::mount(true);
    nav.go(|n| n.push(&SETTINGS, ()));
    nav.h.record_all();
    nav.hover_last(true);
    nav.elapse();
    assert_eq!(nav.visible_bubbles(), 1, "the bubble shows on hover");
    nav.go(|n| {
        n.pop();
    });
    assert_eq!(nav.visible_bubbles(), 0, "the popped screen's bubble must not stay on screen");
}

/// A swap navigator keeps the screen it leaves. The bubble hides with it,
/// and the tooltip is closed when the screen comes back: no pointer is on
/// the trigger then, so nothing would ever take the bubble down. Before the
/// #907 fix the bubble came back with the screen and stayed.
#[test]
fn regression_tooltip_closes_when_its_screen_goes_behind() {
    let nav = Nav::mount(false);
    nav.go(|n| n.select(&SETTINGS, ()));
    nav.h.record_all();
    nav.hover_last(true);
    nav.elapse();
    assert_eq!(nav.visible_bubbles(), 1, "the bubble shows on hover");
    nav.go(|n| n.select(&HOME, ()));
    assert_eq!(nav.visible_bubbles(), 0, "the bubble hides with its screen");
    nav.go(|n| n.select(&SETTINGS, ()));
    assert_eq!(nav.visible_bubbles(), 0, "the bubble must not come back with its screen");
}

//! Keyboard-focus channel for containers — `view` / `pressable` `on_focus` —
//! and the app-wide record of which text entry holds focus
//! ([`text_entry_focused`] and [`dismiss_keyboard`], fed through
//! [`TextEntryFocus`]).
//!
//! A focus handler fires `true` when **keyboard focus** lands on the node
//! or on anything inside it, and `false` when it leaves that subtree (or
//! stops being keyboard focus). It is focus-*within*: a `view` wrapping a
//! button hears the button's focus, which is what a wrapping component
//! (`HoverCard`, a toolbar group) needs — the wrapper itself is never a
//! tab stop.
//!
//! "Keyboard focus" is the focus a focus ring shows: the framework's
//! `StateBits::FOCUSED` rule, CSS `:focus-visible`. Tab / arrow
//! traversal and programmatic focus count; a mouse click that happens to
//! make a button first responder does not (it would otherwise open
//! focus-driven UI on every click). A text field counts on any focus, as
//! `:focus-visible` does — the ring marks where typing goes.
//!
//! The vocabulary forwards only *changes* (a backend that reports `false`
//! twice, or `false` before any `true`, is deduplicated), so a handler can
//! treat every call as a transition.
//!
//! Where a platform has no keyboard focus for an element the handler never
//! fires: touch-only devices without a hardware keyboard, and backends
//! with no focus model (see each backend's `InputOps::install_focus_handler`).

use std::rc::Rc;

/// Installed via the builder's `on_focus`. The `bool` argument is the new
/// state: `true` when keyboard focus enters the node's subtree, `false`
/// when it leaves. Born batched (one reactive cycle per call) like the
/// hover handler.
pub type FocusWithinHandler = Rc<dyn Fn(bool)>;

// ---------------------------------------------------------------------------
// Text entry focus
// ---------------------------------------------------------------------------

use std::cell::{Cell, RefCell};

/// What takes focus off one text entry.
type Blur = Rc<dyn Fn()>;

runtime_tls::thread_local! {
    /// The text entries that say they hold focus, by id, latest last. One
    /// at most in practice (a toolkit focuses one thing); a list rather
    /// than a slot so a late blur from one field can't clear another's
    /// focus when the two transitions arrive out of order (blur of the old
    /// after focus of the new, as GTK and AppKit can deliver them).
    static TEXT_ENTRIES_FOCUSED: RefCell<Vec<(u64, Option<Blur>)>> = const { RefCell::new(Vec::new()) };
    static NEXT_TEXT_ENTRY: Cell<u64> = const { Cell::new(0) };
}

/// Whether a field that takes typing — a `text_input` or `text_area`, or
/// an extension's own editor reporting through [`TextEntryFocus`] — holds
/// keyboard focus right now.
///
/// What app-wide shortcuts check: an `on_key` listener sees every key,
/// including the ones typed into a field, so a bare `T` shortcut must
/// stand down while this is `true`:
///
/// ```ignore
/// on_key(move |e| {
///     if !e.is_press() || text_entry_focused() { return KeyOutcome::Default }
///     if e.key == "t" { new_task(); return KeyOutcome::PreventDefault }
///     KeyOutcome::Default
/// });
/// ```
///
/// The vocabulary tracks every editable `text_input` and `text_area` on
/// every backend that reports their focus, so no field has to opt in. A
/// backend with no keyboard-focus model reports nothing and this stays
/// `false`. Not reactive: read it where the key arrives.
pub fn text_entry_focused() -> bool {
    TEXT_ENTRIES_FOCUSED.with(|f| !f.borrow().is_empty())
}

/// Take focus off whichever text entry holds it, and with it put the soft
/// keyboard away. Does nothing when none does.
///
/// For what covers the page or moves the user on from typing without
/// knowing which field they were in: a drawer that opens, a wizard's next
/// step. For a field you hold a handle to, use its `blur()`; this is that
/// same `blur()`, so the field's `on_blur` can still refuse with
/// `BlurOutcome::Keep` and its `on_focus(false)` runs as usual.
///
/// Only text entry is affected. Keyboard focus on a button or a link stays
/// where it is, so opening something with Enter doesn't lose the user's
/// place. With no soft keyboard (a desktop) the field still loses focus.
///
/// It reaches every `text_input`, `text_area`, `focusable` view with
/// `on_text`, and any editor that gave [`TextEntryFocus::with_blur`] a way
/// to blur it. Call it from an event handler or an effect, after mount.
pub fn dismiss_keyboard() {
    // Out of the borrow first: the blur reports back through `set(false)`.
    let blur = TEXT_ENTRIES_FOCUSED.with(|f| f.borrow().last().and_then(|(_, blur)| blur.clone()));
    if let Some(blur) = blur {
        blur();
    }
}

/// One text entry's share of [`text_entry_focused`]: `set(true)` while it
/// holds focus, `set(false)` when it loses it. Repeats are ignored, and
/// dropping it releases any focus it still claimed — a field unmounted
/// while focused may never deliver its blur, and must not leave the app
/// believing something is still being typed into.
///
/// The vocabulary keeps one per editable `text_input` / `text_area`. An
/// extension whose editor is not built on those (a canvas-drawn editor, a
/// web view) holds its own and feeds it its focus changes, made
/// [`with_blur`](Self::with_blur) so [`dismiss_keyboard`] reaches it.
pub struct TextEntryFocus {
    id: u64,
    held: Cell<bool>,
    blur: RefCell<Option<Blur>>,
}

impl Default for TextEntryFocus {
    fn default() -> Self {
        let id = NEXT_TEXT_ENTRY.with(|n| n.replace(n.get() + 1));
        Self { id, held: Cell::new(false), blur: RefCell::new(None) }
    }
}

impl std::fmt::Debug for TextEntryFocus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TextEntryFocus").field("id", &self.id).field("held", &self.held).finish_non_exhaustive()
    }
}

impl TextEntryFocus {
    /// An entry [`dismiss_keyboard`] can't blur. Prefer
    /// [`with_blur`](Self::with_blur).
    pub fn new() -> Self {
        Self::default()
    }

    /// An entry [`dismiss_keyboard`] takes focus off by calling `blur`:
    /// the editor's own blur, which reports the loss through
    /// [`set`](Self::set) like any other. A `blur` that holds the editor's
    /// native node keeps it alive until [`release`](Self::release).
    pub fn with_blur(blur: Rc<dyn Fn()>) -> Self {
        let entry = Self::default();
        *entry.blur.borrow_mut() = Some(blur);
        entry
    }

    /// This entry gained (`true`) or lost (`false`) keyboard focus.
    pub fn set(&self, focused: bool) {
        if self.held.replace(focused) == focused {
            return;
        }
        // Dropped after the borrow: a `blur` can own the last reference to
        // things whose drop reaches back here.
        let _gone = TEXT_ENTRIES_FOCUSED.with(|f| {
            let mut f = f.borrow_mut();
            if focused {
                f.push((self.id, self.blur.borrow().clone()));
                None
            } else {
                f.iter().position(|(id, _)| *id == self.id).map(|i| f.remove(i))
            }
        });
    }

    /// The editor is gone: give up any focus it still claimed and drop its
    /// `blur`. Call it when the editor unmounts, if the focus handler
    /// holding this entry can outlive it.
    pub fn release(&self) {
        self.set(false);
        let _gone = self.blur.borrow_mut().take();
    }

    /// Whether this entry holds focus, as last reported.
    pub fn is_focused(&self) -> bool {
        self.held.get()
    }
}

impl Drop for TextEntryFocus {
    fn drop(&mut self) {
        self.set(false);
    }
}

#[cfg(test)]
mod text_entry_tests {
    use super::*;

    #[test]
    fn an_entry_counts_while_it_holds_focus() {
        let field = TextEntryFocus::new();
        assert!(!text_entry_focused());
        field.set(true);
        field.set(true);
        assert!(text_entry_focused());
        field.set(false);
        assert!(!text_entry_focused());
        // A blur with no focus before it changes nothing.
        field.set(false);
        assert!(!text_entry_focused());
    }

    #[test]
    fn regression_a_late_blur_does_not_clear_the_next_fields_focus() {
        let (a, b) = (TextEntryFocus::new(), TextEntryFocus::new());
        a.set(true);
        // Focus moves to `b`; the toolkit tells `b` first, then blurs `a`.
        b.set(true);
        a.set(false);
        assert!(text_entry_focused(), "b still holds focus");
        b.set(false);
        assert!(!text_entry_focused());
    }

    #[test]
    fn regression_an_entry_dropped_while_focused_releases_it() {
        let field = TextEntryFocus::new();
        field.set(true);
        drop(field);
        assert!(!text_entry_focused(), "an unmounted field must not keep shortcuts off");
    }

    /// An entry whose blur logs `name` and reports the loss, as a field's
    /// native blur does.
    fn logged(name: &'static str, log: &Rc<RefCell<Vec<&'static str>>>) -> Rc<TextEntryFocus> {
        let log = log.clone();
        Rc::new_cyclic(|me: &std::rc::Weak<TextEntryFocus>| {
            let me = me.clone();
            TextEntryFocus::with_blur(Rc::new(move || {
                log.borrow_mut().push(name);
                if let Some(me) = me.upgrade() {
                    me.set(false);
                }
            }))
        })
    }

    #[test]
    fn dismiss_keyboard_blurs_the_entry_that_holds_focus() {
        let log = Rc::default();
        let (a, b) = (logged("a", &log), logged("b", &log));
        dismiss_keyboard();
        assert!(log.borrow().is_empty(), "nothing is being typed into");
        a.set(true);
        // Focus moves to `b`, whose gain arrives before `a`'s loss.
        b.set(true);
        a.set(false);
        dismiss_keyboard();
        assert_eq!(*log.borrow(), ["b"]);
        assert!(!text_entry_focused());
        dismiss_keyboard();
        assert_eq!(*log.borrow(), ["b"], "a second call finds nothing");
    }

    #[test]
    fn a_released_entry_is_not_blurred_and_drops_its_blur() {
        let held = Rc::new(());
        let weak = Rc::downgrade(&held);
        let field = TextEntryFocus::with_blur(Rc::new(move || {
            let _ = &held;
            panic!("a gone editor is not blurred");
        }));
        field.set(true);
        field.release();
        dismiss_keyboard();
        assert!(!text_entry_focused());
        assert!(weak.upgrade().is_none(), "what the blur held is freed with the editor");
    }
}

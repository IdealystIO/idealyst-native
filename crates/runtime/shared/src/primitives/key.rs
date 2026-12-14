//! Keyboard event surface shared between text-input primitives.
//!
//! `on_key_down` lets a parent intercept key presses on a `TextInput` or
//! `TextArea` *before* the platform's default handling runs. Typical
//! uses: insert literal Tab as 4 spaces in a code editor, treat Cmd-S
//! as "save" without losing focus, build vim-style keymaps on top of a
//! `TextArea`.
//!
//! ## Cross-platform contract
//!
//! Every backend fires `on_key_down` for every key press the user
//! makes while the input has focus, with the [`KeyEvent`] shape below:
//!
//! - **Web**: maps to a DOM `keydown` listener on the `<textarea>` /
//!   `<input>`. `KeyEvent::key` is the browser's `KeyboardEvent.key`
//!   value — that string vocabulary is the source of truth all
//!   backends conform to.
//! - **iOS**: a hardware keyboard's press is reported from the field's
//!   `pressesBegan:`, with its real modifiers, before UIKit types it
//!   (`PreventDefault` keeps it from the field). Everything else (the
//!   soft keyboard, dictation) is reported from
//!   `UITextViewDelegate.shouldChangeTextInRange:` (or
//!   `UITextFieldDelegate.shouldChangeCharactersInRange:`), one event per
//!   edit with no modifiers and [`KeySource::SoftKeyboard`]. The backend
//!   normalises both sides to the same `KeyEvent::key` string vocabulary
//!   as web.
//! - **macOS**: an `NSEvent` local key-down monitor that hands the event
//!   to the field whose editor is the window's first responder, before
//!   the field editor types it (`PreventDefault` swallows the event).
//! - **Android**: maps to `View.OnKeyListener` with the action filter
//!   `KeyEvent.ACTION_DOWN`, plus the soft keyboard's action key (an
//!   editor action) reported as Enter. Android `KeyEvent` keycodes are
//!   normalised to the web string vocabulary in
//!   `crates/backend/android/.../RustKeyListener.kt`.
//!
//! Every backend also fills [`KeyEvent::composing`] (an input method's
//! composition is open) and [`KeyEvent::source`] (a physical keyboard or a
//! soft one) — see each field for how.
//!
//! ## What goes in `key`
//!
//! Match the [Web `KeyboardEvent.key` spec][mdn]. Examples:
//!
//! - Single printable key → the literal character: `"a"`, `"A"`,
//!   `"1"`, `" "` (space).
//! - Named non-printable key → the canonical name: `"Tab"`, `"Enter"`,
//!   `"Escape"`, `"Backspace"`, `"Delete"`, `"ArrowUp"`, `"ArrowDown"`,
//!   `"ArrowLeft"`, `"ArrowRight"`, `"Home"`, `"End"`, `"PageUp"`,
//!   `"PageDown"`.
//! - Modifier-only press → `"Shift"`, `"Control"`, `"Alt"`, `"Meta"`.
//!
//! Authors who need byte-for-byte spec compliance should consult MDN;
//! the backends cover the keys above and pass others through as
//! best-effort.
//!
//! [mdn]: https://developer.mozilla.org/en-US/docs/Web/API/UI_Events/Keyboard_event_key_values

/// Where a [`KeyEvent`] came from.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "remote-serde", derive(serde::Serialize, serde::Deserialize))]
#[non_exhaustive]
pub enum KeySource {
    /// A physical keyboard: a desktop's, or one attached to a phone or
    /// tablet. Also every key on web, where a browser can't tell a soft
    /// keyboard's keys apart.
    #[default]
    Keyboard,
    /// An on-screen keyboard (iOS, Android): what it typed, including its
    /// return key.
    SoftKeyboard,
}

/// One keyboard event delivered to a text-input primitive's
/// `on_key_down` handler.
///
/// Selection offsets are in **UTF-16 code units**, matching what each
/// platform's native API natively reports (`textarea.selectionStart`
/// on web, `UITextRange` on iOS, `EditText.getSelectionStart` on
/// Android). For ASCII text the code-unit count equals the byte count;
/// for non-BMP characters (emoji) one code point may occupy two code
/// units. Documented here so handlers that index into UTF-8 Rust
/// strings know to convert.
///
/// Build one with [`KeyEvent::new`] and struct update
/// (`KeyEvent { shift: true, ..KeyEvent::new("Enter") }`), so a field added
/// later doesn't break the construction.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "remote-serde", derive(serde::Serialize, serde::Deserialize))]
pub struct KeyEvent {
    /// Spec-compliant key name. See module docs for the vocabulary.
    pub key: String,
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub meta: bool,
    /// Cursor anchor (UTF-16 code units). Equals `selection_end` when
    /// nothing is selected.
    pub selection_start: usize,
    /// Cursor end (UTF-16 code units). When the user has a range
    /// selected, `selection_end > selection_start`.
    pub selection_end: usize,
    /// An input method's composition is open (marked text: a Japanese or
    /// Chinese conversion, a dead key): the key belongs to the IME, and
    /// Enter confirms the conversion rather than ending a line or
    /// submitting. A handler acting on Enter should leave it alone while
    /// this is `true`. Web: `isComposing`, or `keyCode` 229; macOS: the
    /// field editor's `hasMarkedText`; iOS: `markedTextRange`; Android: a
    /// composing span on the text; GTK: an open preedit; Windows:
    /// `VK_PROCESSKEY`; GPU host: an open composition from the shell's input
    /// method (winit's preedit).
    pub composing: bool,
    /// Where the key came from: a physical keyboard or a soft one. A
    /// chat box sends on a physical Enter and lets the soft keyboard's
    /// return key start a line.
    pub source: KeySource,
}

impl KeyEvent {
    /// A press of `key` with no modifiers, no selection, not composing,
    /// from a physical keyboard. The base for struct update.
    pub fn new(key: impl Into<String>) -> Self {
        KeyEvent { key: key.into(), ..Default::default() }
    }
}

/// What the backend should do after the handler returns.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "remote-serde", derive(serde::Serialize, serde::Deserialize))]
pub enum KeyOutcome {
    /// Let the platform's default behaviour run (typing the character,
    /// moving focus on Tab, submitting on Enter, …).
    Default,
    /// Suppress the default. Use this after mutating the input
    /// imperatively via the primitive's handle — e.g. calling
    /// `TextAreaHandle::insert_text("    ")` for a Tab override.
    PreventDefault,
}

/// Shared handler type carried into the backend `create_text_*`
/// methods. Aliased so the Backend trait signature stays readable.
pub type KeyDownHandler = std::rc::Rc<dyn Fn(&KeyEvent) -> KeyOutcome>;

/// A focusable `view`'s `on_key_up`: the release of a key while the view
/// holds focus. `selection_start`/`selection_end` are `0`, as on its key
/// down. `PreventDefault` matters on platforms that act on a release (none
/// of the builtin backends do today); it is there so a down and an up
/// handler have the same shape.
pub type KeyUpHandler = std::rc::Rc<dyn Fn(&KeyEvent) -> KeyOutcome>;

// ---------------------------------------------------------------------------
// Text put into a focused view (`view(on_text = …)`).
// ---------------------------------------------------------------------------

/// How a [`TextEvent`]'s text was put in.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "remote-serde", derive(serde::Serialize, serde::Deserialize))]
#[non_exhaustive]
pub enum TextEventSource {
    /// A key whose `on_key_down` did not prevent it, and which makes a
    /// character: a letter, a digit, a space, a soft keyboard's key.
    #[default]
    Typed,
    /// An input method's commit: a Japanese or Chinese conversion, a dead
    /// key's accented letter, an emoji picker.
    Ime,
    /// A paste (the platform's paste shortcut or Edit menu).
    Paste,
    /// Dictation.
    Dictation,
}

/// Text the user put into a focused `view` that has `on_text`: a typed
/// character whose key down was not prevented, an input method's commit,
/// dictation, or a paste. The view holds no text of its own; each event is
/// the new text only, and nothing is left behind in any native field.
///
/// Build one with [`TextEvent::new`], so a field added later doesn't break
/// the construction.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "remote-serde", derive(serde::Serialize, serde::Deserialize))]
#[non_exhaustive]
pub struct TextEvent {
    /// The text, never empty.
    pub text: String,
    /// How it was put in.
    pub source: TextEventSource,
}

impl TextEvent {
    pub fn new(text: impl Into<String>, source: TextEventSource) -> Self {
        TextEvent { text: text.into(), source }
    }
}

/// A focusable `view`'s `on_text`. Setting one makes the view a text
/// client: the platform's input method, soft keyboard and paste are routed
/// to it while it holds focus.
pub type TextHandler = std::rc::Rc<dyn Fn(&TextEvent)>;

// ---------------------------------------------------------------------------
// App-level keyboard input (key down AND key up, regardless of focus).
// ---------------------------------------------------------------------------

/// Whether an [`AppKeyEvent`] is a press or a release.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "remote-serde", derive(serde::Serialize, serde::Deserialize))]
pub enum KeyPhase {
    /// The key went down (or auto-repeated while held — see
    /// [`AppKeyEvent::repeat`]).
    Down,
    /// The key came back up. Also synthesized for every held key when the
    /// app loses keyboard focus, so a game never sees a key stuck down.
    Up,
}

/// One app-level keyboard event — what [`crate::key_input`] listeners
/// receive. Unlike [`KeyEvent`] (a focused text input's key-down), this
/// fires for presses AND releases anywhere in the app.
///
/// ## `key` vs `code`
///
/// - [`key`](Self::key) is the *meaning* of the key under the user's layout
///   and modifiers — Web `KeyboardEvent.key` (`"a"`, `"A"`, `"ArrowUp"`,
///   `" "`). Use it for shortcuts and text-ish handling.
/// - [`code`](Self::code) is the *physical* key, independent of layout and
///   modifiers — Web `KeyboardEvent.code` (`"KeyW"`, `"Digit1"`,
///   `"ArrowUp"`, `"Space"`, `"ShiftLeft"`). Use it for game controls:
///   WASD stays where it is on AZERTY, and a key pressed with Shift and
///   released without it still has the same `code` (its `key` changed from
///   `"W"` to `"w"`). Empty when the platform can't identify the key.
///
/// [mdn-code]: https://developer.mozilla.org/en-US/docs/Web/API/UI_Events/Keyboard_event_code_values
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "remote-serde", derive(serde::Serialize, serde::Deserialize))]
pub struct AppKeyEvent {
    /// Press or release.
    pub phase: KeyPhase,
    /// Web `KeyboardEvent.key` — see the type docs.
    pub key: String,
    /// Web `KeyboardEvent.code` — the physical key. See the type docs.
    pub code: String,
    /// `true` for an auto-repeat key-down while the key is held. Always
    /// `false` on [`KeyPhase::Up`]. Normalized by the dispatcher: a down
    /// for a key that is already down is a repeat on every backend, even
    /// where the platform doesn't flag repeats itself.
    pub repeat: bool,
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub meta: bool,
}

impl AppKeyEvent {
    /// A key-down with no modifiers. Convenience for backends and tests.
    pub fn down(key: impl Into<String>, code: impl Into<String>) -> Self {
        AppKeyEvent {
            phase: KeyPhase::Down,
            key: key.into(),
            code: code.into(),
            repeat: false,
            shift: false,
            ctrl: false,
            alt: false,
            meta: false,
        }
    }

    /// A key-up with no modifiers. Convenience for backends and tests.
    pub fn up(key: impl Into<String>, code: impl Into<String>) -> Self {
        AppKeyEvent { phase: KeyPhase::Up, ..AppKeyEvent::down(key, code) }
    }

    /// `true` for a fresh press (down, not an auto-repeat).
    pub fn is_press(&self) -> bool {
        self.phase == KeyPhase::Down && !self.repeat
    }

    /// The text-input-shaped [`KeyEvent`] view of this event (no selection).
    /// Bridges the single-slot `set_app_key_handler` API, which predates
    /// key-up delivery.
    pub fn to_key_event(&self) -> KeyEvent {
        KeyEvent {
            shift: self.shift,
            ctrl: self.ctrl,
            alt: self.alt,
            meta: self.meta,
            ..KeyEvent::new(self.key.clone())
        }
    }
}

/// What a backend's app-level key source delivers into. Installed by
/// `AppEnvOps::set_keyboard_sink` while at least one app-level key listener
/// is live; removed (`None`) when the last one goes.
///
/// A backend calls [`key`](Self::key) for every key down/up it observes
/// app-wide and honors the returned [`KeyOutcome`] where the platform lets
/// it (`PreventDefault` → swallow the native event: no beep on macOS, no
/// page scroll on web for arrow/space). It calls
/// [`focus_lost`](Self::focus_lost) when the app/window stops receiving
/// keys (window blur, app deactivation): the platform will NOT deliver the
/// key-ups for keys still held at that moment, so the dispatcher
/// synthesizes them.
#[derive(Clone)]
pub struct KeyboardSink {
    key: std::rc::Rc<dyn Fn(&AppKeyEvent) -> KeyOutcome>,
    focus_lost: std::rc::Rc<dyn Fn()>,
}

impl KeyboardSink {
    /// Build a sink from its two entry points. The framework builds the
    /// real one ([`crate::key_input`]); backends only call it. Public so
    /// backend tests can build a recording sink.
    pub fn new(
        key: impl Fn(&AppKeyEvent) -> KeyOutcome + 'static,
        focus_lost: impl Fn() + 'static,
    ) -> Self {
        KeyboardSink { key: std::rc::Rc::new(key), focus_lost: std::rc::Rc::new(focus_lost) }
    }

    /// Deliver one key event.
    pub fn key(&self, event: &AppKeyEvent) -> KeyOutcome {
        (self.key)(event)
    }

    /// The app stopped receiving keys; release everything held.
    pub fn focus_lost(&self) {
        (self.focus_lost)()
    }
}

impl std::fmt::Debug for KeyboardSink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("KeyboardSink")
    }
}

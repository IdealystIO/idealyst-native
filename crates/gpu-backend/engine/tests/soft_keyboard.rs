//! What a phone GPU shell reads from the engine to drive the platform's own
//! keyboard and screen-share protection, driven through the vocabulary as an
//! app sets it:
//!
//! - `Host::focused_soft_keyboard`: the focused field's keyboard kind,
//!   return key, mask and whether it is a text area, which the iOS shell
//!   answers UIKit's `UITextInputTraits` with and the Android shell turns
//!   into its view's `EditorInfo`.
//! - `Host::soft_key`: an edit the on-screen keyboard made reaches the
//!   field as `KeySource::SoftKeyboard`.
//! - `Host::shows_sensitive_text`: whether a field a screen share must not
//!   show is on screen, which the Android shell marks its view with.
//! - `IntrospectionOps::keyboard_kind`: the Robot's `native_keyboard`.
//!
//! The shells' platform halves (UIKit asking the view, `onCreateInputConnection`,
//! `setContentSensitivity`) need a device; the tables they map through are
//! pinned in `backend-apple-core` (`keyboard_traits`) and
//! `backend-android-mobile` (`editor_info_policy`), and the restart rule in
//! `host-phone-policy` (`keyboard_traits_policy`).

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;

use render_wgpu::api::{Key, KeyEvent, KeyModifiers};
use render_wgpu::newcore::{self, NewCoreApp};
use render_wgpu::{Host, NativeSkin, NodeKind, SoftKeyboard, WgpuNode};
use runtime_shared::primitives::key::{KeyOutcome, KeySource};
use runtime_shared::primitives::portal::{PortalTarget, ViewportPlacement};
use runtime_shared::primitives::text_area::TextAreaHandle;
use runtime_shared::primitives::text_input::{ContentSensitivity, KeyboardKind, ReturnKey, TextInputHandle};
use runtime_shared::scheduling::{install_scheduler, ScheduleHandle, Scheduler};
use runtime_shared::{ColorScheme, Length, Platform, StyleRules, Tokenized};
use runtime_vocabulary::builders::{text_area, text_input};
use runtime_vocabulary::caps::IntrospectionOps;
use runtime_vocabulary::glue::{view, IntoElement};
use runtime_vocabulary::portal;
use runtime_world::{signal, Signal};

thread_local! {
    static MICROTASKS: RefCell<VecDeque<Box<dyn FnOnce() + 'static>>> =
        RefCell::new(VecDeque::new());
}

struct TestScheduler;
struct InertHandle;
impl ScheduleHandle for InertHandle {
    fn cancel(&mut self) {}
}
// SAFETY: zero-sized; all state is thread-local.
unsafe impl Send for TestScheduler {}
unsafe impl Sync for TestScheduler {}

impl Scheduler for TestScheduler {
    fn schedule_microtask(&self, f: Box<dyn FnOnce() + 'static>) {
        MICROTASKS.with(|q| q.borrow_mut().push_back(f));
    }
    fn after_animation_frame(&self, _f: Box<dyn FnOnce() + 'static>) -> Box<dyn ScheduleHandle> {
        Box::new(InertHandle)
    }
    fn after_ms(&self, _ms: i32, _f: Box<dyn FnOnce() + 'static>) -> Box<dyn ScheduleHandle> {
        Box::new(InertHandle)
    }
    fn raf_loop(&self, _f: Box<dyn FnMut() + 'static>) -> Box<dyn ScheduleHandle> {
        Box::new(InertHandle)
    }
    fn drain_buffered_microtasks(&self) {
        while let Some(f) = MICROTASKS.with(|q| q.borrow_mut().pop_front()) {
            f();
        }
    }
}

fn drain() {
    runtime_shared::scheduling::drain_buffered_microtasks();
}

fn px(v: f32) -> Option<Tokenized<Length>> {
    Some(Tokenized::Literal(Length::Px(v)))
}

fn field_style() -> StyleRules {
    StyleRules { width: px(100.0), height: px(20.0), ..Default::default() }
}

const VIEWPORT: [f32; 2] = [200.0, 300.0];

type Slot<T> = Rc<RefCell<Option<T>>>;

/// The fields a test focuses, and the keys their `on_key_down` heard.
struct Fixture {
    app: Option<NewCoreApp>,
    host: Host,
    email: Slot<TextInputHandle>,
    pin: Slot<TextInputHandle>,
    live: Slot<TextInputHandle>,
    area: Slot<TextAreaHandle>,
    /// `live`'s keyboard kind, a live source.
    kind: Rc<Cell<Option<Signal<KeyboardKind>>>>,
    heard: Rc<RefCell<Vec<(String, KeySource)>>>,
}

impl Fixture {
    /// A phone page: an email field that moves on, a masked number field
    /// (a PIN), a field with a live keyboard kind, and a text area that
    /// sends.
    fn mount(platform: Platform) -> Self {
        install_scheduler(Box::new(TestScheduler));
        let host = Host::new(Rc::new(NativeSkin::new(platform)), ColorScheme::Light);
        let backend = host.backend().clone();
        let (email, pin, live, area): (Slot<_>, Slot<_>, Slot<_>, Slot<_>) =
            (Rc::default(), Rc::default(), Rc::default(), Rc::default());
        let kind: Rc<Cell<Option<Signal<KeyboardKind>>>> = Rc::default();
        let heard: Rc<RefCell<Vec<(String, KeySource)>>> = Rc::default();
        let app = {
            let (email, pin, live, area, kind, heard) =
                (email.clone(), pin.clone(), live.clone(), area.clone(), kind.clone(), heard.clone());
            newcore::start(backend.clone(), |_| {}, move || {
                let live_kind = signal(KeyboardKind::Default);
                kind.set(Some(live_kind));
                let slot = |s: &Slot<TextInputHandle>| {
                    let s = s.clone();
                    move |h| *s.borrow_mut() = Some(h)
                };
                let email = text_input()
                    .keyboard(KeyboardKind::Email)
                    .return_key(ReturnKey::Next)
                    .on_handle(slot(&email))
                    .style(field_style())
                    .build();
                let pin = text_input()
                    .keyboard(KeyboardKind::Number)
                    .return_key(ReturnKey::Done)
                    .secure(true)
                    .on_handle(slot(&pin))
                    .style(field_style())
                    .build();
                let live = text_input()
                    .keyboard_dyn(move || live_kind.get())
                    .on_handle(slot(&live))
                    .style(field_style())
                    .build();
                let area = {
                    let (area, heard) = (area.clone(), heard.clone());
                    text_area()
                        .return_key(ReturnKey::Send)
                        .on_key_down(move |e| {
                            heard.borrow_mut().push((e.key.clone(), e.source));
                            KeyOutcome::Default
                        })
                        .on_handle(move |h| *area.borrow_mut() = Some(h))
                        .style(field_style())
                        .build()
                };
                view(vec![email, pin, live, area]).into_element()
            })
        };
        drain();
        render_wgpu::lay_out(&backend, VIEWPORT);
        drain();
        Fixture { app: Some(app), host, email, pin, live, area, kind, heard }
    }

    /// The page's text inputs, in order: email, PIN, live.
    fn inputs(&self) -> Vec<WgpuNode> {
        fn walk(n: &WgpuNode, out: &mut Vec<WgpuNode>) {
            if matches!(n.borrow().kind, NodeKind::TextInput { .. }) {
                out.push(n.clone());
            }
            for c in n.borrow().children.clone() {
                walk(&c, out);
            }
        }
        let mut out = Vec::new();
        walk(&self.host.backend().borrow().root().expect("mounted"), &mut out);
        out
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if let Some(app) = self.app.take() {
            app.stop();
        }
        drain();
    }
}

fn enter() -> KeyEvent {
    KeyEvent {
        key: Key::Enter,
        text: None,
        modifiers: KeyModifiers::default(),
        pressed: true,
        code: "Enter".into(),
        repeat: false,
    }
}

/// The phone shells raised the default keyboard for every field: the engine
/// stored no kind or return key. The focused field's own now reach the
/// shell, a text area's as multi-line, and nothing is asked for with no
/// field focused.
#[test]
fn the_shell_reads_the_focused_fields_keyboard() {
    let f = Fixture::mount(Platform::Ios);
    assert_eq!(f.host.focused_soft_keyboard(), None, "nothing focused");

    f.email.borrow().as_ref().unwrap().focus();
    drain();
    assert_eq!(
        f.host.focused_soft_keyboard(),
        Some(SoftKeyboard { kind: KeyboardKind::Email, return_key: ReturnKey::Next, secure: false, multiline: false })
    );

    f.pin.borrow().as_ref().unwrap().focus();
    drain();
    assert_eq!(
        f.host.focused_soft_keyboard(),
        Some(SoftKeyboard { kind: KeyboardKind::Number, return_key: ReturnKey::Done, secure: true, multiline: false }),
        "a masked number field keeps its digit pad"
    );

    f.area.borrow().as_ref().unwrap().focus();
    drain();
    assert_eq!(
        f.host.focused_soft_keyboard(),
        Some(SoftKeyboard { kind: KeyboardKind::Default, return_key: ReturnKey::Send, secure: false, multiline: true })
    );

    f.area.borrow().as_ref().unwrap().blur();
    drain();
    assert_eq!(f.host.focused_soft_keyboard(), None, "blurred");
}

/// A live kind changes in place on the focused field, so the shell, which
/// compares every frame, restarts the keyboard that is up with it.
#[test]
fn a_live_keyboard_kind_reaches_the_shell_mid_edit() {
    let f = Fixture::mount(Platform::Android);
    f.live.borrow().as_ref().unwrap().focus();
    drain();
    assert_eq!(f.host.focused_soft_keyboard().map(|k| k.kind), Some(KeyboardKind::Default));
    f.kind.get().expect("built").set(KeyboardKind::Decimal);
    newcore::flush_sync();
    drain();
    assert_eq!(f.host.focused_soft_keyboard().map(|k| k.kind), Some(KeyboardKind::Decimal));
}

/// The GPU engine reported every key as a physical keyboard's
/// (`KeySource::Keyboard`), so idea-ui's `Textarea`, which submits on a soft
/// return only when the return key is labelled, submitted on the soft
/// keyboard's newline key on the phone GPU shells. An edit the shell makes
/// for the on-screen keyboard (`Host::soft_key`) now reports
/// `SoftKeyboard`, and a hardware key still reports `Keyboard`.
#[test]
fn regression_gpu_soft_keyboard_return_reported_as_a_hardware_key() {
    let mut f = Fixture::mount(Platform::Ios);
    f.area.borrow().as_ref().unwrap().focus();
    drain();
    f.host.soft_key(&enter());
    f.host.key(&enter());
    assert_eq!(
        *f.heard.borrow(),
        vec![("Enter".to_string(), KeySource::SoftKeyboard), ("Enter".to_string(), KeySource::Keyboard)]
    );
}

/// The Robot's `native_keyboard` reads the kind the shell raises under a
/// phone skin, and nothing under a desktop one, where no shell raises a
/// typed keyboard (the desktop backends answer `None` too).
#[test]
fn keyboard_kind_reads_the_held_kind_under_a_phone_skin() {
    let f = Fixture::mount(Platform::Android);
    let backend = f.host.backend().clone();
    let kinds: Vec<_> = f.inputs().iter().map(|n| backend.borrow().keyboard_kind(n)).collect();
    assert_eq!(kinds, [Some(KeyboardKind::Email), Some(KeyboardKind::Number), Some(KeyboardKind::Default)]);
    drop(f);

    let f = Fixture::mount(Platform::MacOs);
    let backend = f.host.backend().clone();
    assert_eq!(backend.borrow().keyboard_kind(&f.inputs()[0]), None);
}

/// A page with one field, `secure` and `sensitivity` as given, inside a
/// viewport portal (so a test can hide it as a screen going behind does).
/// The returned cell holds the field's live `secure` source.
fn sensitive_page(secure: bool, sensitivity: ContentSensitivity) -> (NewCoreApp, Host, Rc<Cell<Option<Signal<bool>>>>) {
    install_scheduler(Box::new(TestScheduler));
    let host = Host::new(Rc::new(NativeSkin::new(Platform::Android)), ColorScheme::Light);
    let backend = host.backend().clone();
    let masked: Rc<Cell<Option<Signal<bool>>>> = Rc::default();
    let app = {
        let masked = masked.clone();
        newcore::start(backend.clone(), |_| {}, move || {
            let live = signal(secure);
            masked.set(Some(live));
            let field = text_input().secure(live).content_sensitivity(sensitivity).style(field_style()).build();
            view(vec![portal(PortalTarget::Viewport(ViewportPlacement::Center)).child(field).build()]).into_element()
        })
    };
    drain();
    render_wgpu::lay_out(&backend, VIEWPORT);
    drain();
    (app, host, masked)
}

fn hide_portals(host: &Host, hidden: bool) {
    fn walk(n: &WgpuNode, hidden: bool) {
        if let NodeKind::Portal { hidden: h, .. } = &n.borrow().kind {
            h.set(hidden);
        }
        for c in n.borrow().children.clone() {
            walk(&c, hidden);
        }
    }
    let root = host.backend().borrow().root().expect("mounted");
    walk(&root, hidden);
}

/// Android's own rule, which the Android GPU shell can't get from the
/// platform (it sees one view, not a password field): a masked field is
/// sensitive unless the field or the app says otherwise; a field marked
/// `Sensitive` is, whatever the app says; a plain field is not.
#[test]
fn a_shown_field_is_sensitive_by_its_own_setting_else_the_apps() {
    use ContentSensitivity::{Auto, NotSensitive, Sensitive};
    let cases = [
        // (secure, field, app, sensitive)
        (true, Auto, Auto, true),
        (true, Auto, NotSensitive, false),
        (true, NotSensitive, Auto, false),
        (false, Sensitive, NotSensitive, true),
        (false, Auto, Auto, false),
        (false, NotSensitive, Auto, false),
    ];
    for (secure, field, app, sensitive) in cases {
        let (page, host, _) = sensitive_page(secure, field);
        assert_eq!(host.shows_sensitive_text(app), sensitive, "secure={secure} field={field:?} app={app:?}");
        page.stop();
        drain();
    }
}

/// A field on a screen that went behind (its portal hidden) is not on
/// screen, so the view is unmarked; it is marked again as the screen
/// returns.
#[test]
fn a_field_counts_only_while_it_is_on_screen() {
    let (page, host, _) = sensitive_page(true, ContentSensitivity::Auto);
    assert!(host.shows_sensitive_text(ContentSensitivity::Auto));
    hide_portals(&host, true);
    assert!(!host.shows_sensitive_text(ContentSensitivity::Auto), "behind another screen");
    hide_portals(&host, false);
    assert!(host.shows_sensitive_text(ContentSensitivity::Auto), "back on screen");
    page.stop();
    drain();
}

/// A live mask toggled on a plain field makes it count, and toggled off
/// stops it (a "show password" eye).
#[test]
fn a_live_mask_marks_and_unmarks() {
    let (page, host, masked) = sensitive_page(false, ContentSensitivity::Auto);
    let masked = masked.get().expect("built");
    assert!(!host.shows_sensitive_text(ContentSensitivity::Auto), "plain");
    masked.set(true);
    newcore::flush_sync();
    drain();
    assert!(host.shows_sensitive_text(ContentSensitivity::Auto), "masked");
    masked.set(false);
    newcore::flush_sync();
    drain();
    assert!(!host.shows_sensitive_text(ContentSensitivity::Auto), "shown again");
    page.stop();
    drain();
}

//! On-device regression app for a focusable `view` on Android (#3034);
//! `run.sh` drives it.
//!
//! - "Term" is `view(focusable = true)` with `on_key_down`, `on_key_up`,
//!   `on_text` and `on_focus_change`. Its `on_key_down` records each key and
//!   prevents `x` and Escape; `on_text` appends to the status line's
//!   `text: […]`.
//! - "Keys" is a keys-only focusable view (no `on_text`).
//! - An app-level `on_key` listener counts the downs it hears (`app:`), so
//!   `run.sh` can check it still hears a key the view prevented.
//! - "Focus" / "Blur" call `ViewHandle::focus` / `blur` on "Term".
//! - "Copy" puts `pasted` on the clipboard for the Ctrl+V check.
//! - "Ime" calls `FocusViewProbe.run` (`kotlin/…`), which drives the focused
//!   view's input connection the way a soft keyboard does (a commit, a
//!   composition then its finish, a delete, the Paste action, a return) and
//!   logs `[focus-view]` lines.
//!
//! Bug it guards: a focusable view that a press didn't focus, whose keys or
//! text never arrived, whose prevented key still reached the app's default or
//! became text, or that raised no input connection for `on_text`.

use runtime_core::{signal, ui, Element, Ref, ViewHandle};
use runtime_shared::primitives::key::{KeyEvent, KeyOutcome};
use runtime_shared::{TextEvent, TextEventSource};

fn log(msg: String) {
    runtime_core::logging::log(runtime_core::logging::LogLevel::Info, &format!("[focus-view] {msg}"));
}

/// `FocusViewProbe.run` with the Activity `ndk_context` publishes; the
/// number of failed steps.
fn run_ime_probe() -> i32 {
    let ctx = ndk_context::android_context();
    let vm = unsafe { jni::JavaVM::from_raw(ctx.vm().cast()) }.expect("JavaVM");
    let mut env = vm.attach_current_thread().expect("attach");
    let activity = unsafe { jni::objects::JObject::from_raw(ctx.context().cast()) };
    let class = env.find_class("io/idealyst/focusview/FocusViewProbe").expect("FocusViewProbe");
    let failed = env
        .call_static_method(&class, "run", "(Landroid/content/Context;)I", &[(&activity).into()])
        .and_then(|v| v.i());
    log(format!("run: {failed:?}"));
    failed.unwrap_or(-1)
}

fn source_tag(source: TextEventSource) -> &'static str {
    match source {
        TextEventSource::Typed => "t",
        TextEventSource::Ime => "i",
        TextEventSource::Paste => "p",
        _ => "?",
    }
}

pub fn app() -> Element {
    let focused = signal(false);
    let text = signal(String::new());
    let sources = signal(String::new());
    let keys = signal(String::new());
    let ups = signal(0u32);
    let app_downs = signal(0u32);
    let keys_only = signal(String::new());
    let ime = signal(-1i32);
    let term: Ref<ViewHandle> = Ref::new();

    runtime_vocabulary::key_input::on_key(move |ev| {
        if ev.phase == runtime_shared::primitives::key::KeyPhase::Down {
            app_downs.update(|n| n + 1);
        }
        KeyOutcome::Default
    });

    let on_down = move |e: &KeyEvent| {
        log(format!("down {}", e.key));
        keys.update(|k| format!("{k}{} ", e.key));
        if e.key == "x" || e.key == "Escape" {
            KeyOutcome::PreventDefault
        } else {
            KeyOutcome::Default
        }
    };
    let on_text = move |t: &TextEvent| {
        log(format!("text {:?} {:?}", t.text, t.source));
        text.update(|s| format!("{s}{}", t.text));
        sources.update(|s| format!("{s}{}", source_tag(t.source)));
    };

    ui! {
        scroll_view {
            text { "focused: {focused}, text: [{text}], sources: [{sources}], ups: {ups}, app: {app_downs}, ime: {ime}" }
            text { "keys: [{keys}]" }
            text { "keys-only: [{keys_only}]" }
            button(label = "Focus".to_string(), on_click = move || {
                term.with(|h| h.focus());
            })
            button(label = "Blur".to_string(), on_click = move || {
                term.with(|h| h.blur());
            })
            button(label = "Copy".to_string(), on_click = move || {
                runtime_shared::driver::spawn_detached(async {
                    let _ = clipboard::set_text("pasted").await;
                });
            })
            button(label = "Ime".to_string(), on_click = move || ime.set(run_ime_probe()))
            view(
                focusable = true,
                on_key_down = on_down,
                on_key_up = move |_e: &KeyEvent| {
                    ups.update(|n| n + 1);
                    KeyOutcome::Default
                },
                on_text = on_text,
                on_focus_change = move |f| focused.set(f),
                bind = term,
            ) {
                text { "Term" }
            }
            view(
                focusable = true,
                on_key_down = move |e: &KeyEvent| {
                    keys_only.update(|k| format!("{k}{} ", e.key));
                    KeyOutcome::Default
                },
            ) {
                text { "Keys" }
            }
        }
    }
}

pub fn register_scene_extensions<H: runtime_scene::Host>(_registry: &mut runtime_scene::Registry<H>) {}

pub fn scene_app() -> Element {
    app()
}

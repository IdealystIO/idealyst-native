//! Link runs in styled text (`TextRun::link`): the text handler gives a
//! styled node the callback its link runs activate, and that callback
//! applies the app's `on_link`, then the open-by-default rule.

use std::cell::RefCell;
use std::rc::Rc;

use host_mock::Harness;
use runtime_scene::realize;
use runtime_shared::{LinkAction, TextRun};
use runtime_vocabulary::builders::text;
use runtime_world::signal;

fn runs_with_link(target: &str) -> Vec<TextRun> {
    vec![TextRun::plain("see "), TextRun::new("docs").with_link(target), TextRun::plain(" now")]
}

/// With no `on_link`, activating a link run opens its target
/// (`open_url`). Regression for #2883: a styled text had no link notion,
/// so nothing could open.
#[test]
fn regression_text_link_opens_by_default() {
    let h = Harness::new();
    let element = text().runs(runs_with_link("https://example.com/docs")).build();
    let _r = h.world.enter(|| realize(&h.backend, &h.registry, element));
    runtime_shared::host::capture_url_opens(true);
    h.activate_text_link(0, "https://example.com/docs");
    assert_eq!(runtime_shared::host::captured_url_opens(), vec!["https://example.com/docs".to_string()]);
    runtime_shared::host::capture_url_opens(false);
}

/// `on_link` sees the target first; `Handled` stops there and `Open`
/// lets the default run. (A target the default refuses, such as `app://x`,
/// opens nothing even on `Open`: `tests/link_url_policy.rs`.)
#[test]
fn text_on_link_handles_or_passes_on() {
    for (action, opens) in [(LinkAction::Handled, false), (LinkAction::Open, true)] {
        let h = Harness::new();
        let seen: Rc<RefCell<Vec<String>>> = Rc::default();
        let s = seen.clone();
        let element = text()
            .runs(runs_with_link("https://example.com/x"))
            .on_link(Rc::new(move |t: String| {
                s.borrow_mut().push(t);
                action
            }))
            .build();
        let _r = h.world.enter(|| realize(&h.backend, &h.registry, element));
        runtime_shared::host::capture_url_opens(true);
        h.activate_text_link(0, "https://example.com/x");
        assert_eq!(*seen.borrow(), vec!["https://example.com/x".to_string()]);
        assert_eq!(runtime_shared::host::captured_url_opens().len(), usize::from(opens), "{action:?}");
        runtime_shared::host::capture_url_opens(false);
    }
}

/// A static run list without links never gets a handler: nothing for the
/// host to wire on ordinary styled text.
#[test]
fn static_runs_without_links_get_no_link_handler() {
    let h = Harness::new();
    let element = text().runs(vec![TextRun::plain("plain")]).build();
    let _r = h.world.enter(|| realize(&h.backend, &h.registry, element));
    assert!(h.shared.text_link_handlers.borrow().is_empty());
}

/// A live run list gets the handler up front, so a link a later change
/// adds is activatable without remounting.
#[test]
fn live_runs_gain_a_link_after_mount() {
    let h = Harness::new();
    let has_link = h.world.enter(|| signal(false));
    let element = text()
        .runs(move || {
            if has_link.get() {
                runs_with_link("https://example.com/late")
            } else {
                vec![TextRun::plain("no link yet")]
            }
        })
        .build();
    let _r = h.world.enter(|| realize(&h.backend, &h.registry, element));
    h.world.enter(|| has_link.set(true));
    h.flush();
    runtime_shared::host::capture_url_opens(true);
    h.activate_text_link(0, "https://example.com/late");
    assert_eq!(runtime_shared::host::captured_url_opens(), vec!["https://example.com/late".to_string()]);
    runtime_shared::host::capture_url_opens(false);
}

/// Inside a sandboxed tree (`runtime_vocabulary::sandbox`), a link run
/// opens only a URL the policy allows: the open-by-default rule never
/// reaches `open_url` with one it refused, and `on_link` still runs first.
#[test]
fn sandboxed_text_link_opens_only_what_the_policy_allows() {
    use runtime_vocabulary::sandbox::{provide, PrimPolicy};
    for (allow, url, opens) in [(false, "https://example.com/docs", false), (true, "https://ok.example/docs", true), (true, "https://no.example/docs", false)] {
        let h = Harness::new();
        let seen: Rc<RefCell<Vec<String>>> = Rc::default();
        let s = seen.clone();
        let element = text()
            .runs(runs_with_link(url))
            .on_link(Rc::new(move |t: String| {
                s.borrow_mut().push(t);
                LinkAction::Open
            }))
            .build();
        let policy = PrimPolicy {
            open_url: allow.then(|| Rc::new(|u: &str| u.starts_with("https://ok.")) as Rc<dyn Fn(&str) -> bool>),
            ..PrimPolicy::default()
        };
        let _r = h.world.enter(|| {
            provide(Rc::new(policy));
            realize(&h.backend, &h.registry, element)
        });
        runtime_shared::host::capture_url_opens(true);
        h.activate_text_link(0, url);
        assert_eq!(*seen.borrow(), vec![url.to_string()], "on_link runs first");
        assert_eq!(runtime_shared::host::captured_url_opens().len(), usize::from(opens), "{url} allow={allow}");
        runtime_shared::host::capture_url_opens(false);
    }
}

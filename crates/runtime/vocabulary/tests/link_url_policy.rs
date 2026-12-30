//! #4250: what a link opens when the app leaves it to the framework
//! (`runtime_shared::primitives::link::link_opens_by_default`): only an
//! `http(s)`, `mailto:`, `tel:`, `sms:` or relative URL. A link's target is
//! often text from people or a model, and any other scheme can run
//! something (`javascript:` in the page, a `file:` program, an OS handler).

use std::cell::RefCell;
use std::rc::Rc;

use host_mock::Harness;
use runtime_scene::realize;
use runtime_shared::{LinkAction, TextRun};
use runtime_vocabulary::builders::{link, text};

/// An external `link` opened its URL whatever the scheme. A refused one is
/// mounted in place, and activating it opens nothing.
#[test]
fn regression_an_external_link_to_a_script_or_file_opens_nothing() {
    for (url, opens) in [
        ("https://example.com/", true),
        ("mailto:a@b.co", true),
        ("javascript:alert(1)", false),
        ("file:///C:/Windows/System32/cmd.exe", false),
        ("ms-msdt:/id PCWDiagnostic", false),
    ] {
        let h = Harness::new();
        let element = link().url(url).external(true).children(vec![]).build();
        let _r = h.world.enter(|| realize(&h.backend, &h.registry, element));
        runtime_shared::host::capture_url_opens(true);
        (h.link_activation(0))();
        assert_eq!(runtime_shared::host::captured_url_opens().len(), usize::from(opens), "{url}");
        runtime_shared::host::capture_url_opens(false);
    }
}

/// A link run's `on_link` still gets every target, so an app can handle a
/// scheme of its own (a mention, a hashtag); returning `Open` opens only a
/// URL a link opens by default.
#[test]
fn regression_a_text_link_to_a_script_opens_nothing_but_on_link_sees_it() {
    for target in ["javascript:alert(1)", "file:///etc/passwd", "user:42"] {
        let h = Harness::new();
        let seen: Rc<RefCell<Vec<String>>> = Rc::default();
        let s = seen.clone();
        let element = text()
            .runs(vec![TextRun::plain("see "), TextRun::new("it").with_link(target)])
            .on_link(Rc::new(move |t: String| {
                s.borrow_mut().push(t);
                LinkAction::Open
            }))
            .build();
        let _r = h.world.enter(|| realize(&h.backend, &h.registry, element));
        runtime_shared::host::capture_url_opens(true);
        h.activate_text_link(0, target);
        assert_eq!(*seen.borrow(), vec![target.to_string()], "on_link sees it");
        assert!(runtime_shared::host::captured_url_opens().is_empty(), "{target} opened");
        runtime_shared::host::capture_url_opens(false);
    }
}

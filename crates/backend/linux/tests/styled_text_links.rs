//! Styled text on GTK: one `GtkLabel` whose runs are Pango attribute ranges
//! over the node's paint, and whose link runs are `<a href>`s that report
//! an activation to the text's `on_link` (and open by default). GTK drew
//! every run as plain text before: no bold, no code face, no links.
//!
//! One test on purpose: GTK must be driven from the thread that ran `gtk::init`.

#![cfg(target_os = "linux")]

use std::cell::RefCell;
use std::rc::Rc;

use backend_linux::{gtk4, newcore, LinuxBackend};
use gtk4::glib::translate::IntoGlib;
use gtk4::prelude::*;
use runtime_shared::{FontWeight, LinkAction, TextRun, TextRunStyle};
use runtime_vocabulary::builders::{text, view};

fn labels(root: &gtk4::Widget, out: &mut Vec<gtk4::Label>) {
    if let Ok(l) = root.clone().downcast::<gtk4::Label>() {
        out.push(l);
    }
    let mut child = root.first_child();
    while let Some(c) = child {
        labels(&c, out);
        child = c.next_sibling();
    }
}

#[test]
fn styled_text_runs_and_links_on_gtk() {
    if gtk4::init().is_err() {
        eprintln!("SKIP: no display / GTK init failed");
        return;
    }
    let window = gtk4::Window::new();
    let backend = Rc::new(RefCell::new(LinuxBackend::new(window.clone())));
    backend.borrow_mut().set_self_ref(Rc::downgrade(&backend));

    let seen: Rc<RefCell<Vec<String>>> = Rc::default();
    let s = seen.clone();
    let _app = newcore::start(backend.clone(), |_r| {}, move || {
        let s = s.clone();
        view()
            .child(
                text()
                    .runs(vec![
                        TextRun::styled("bold", TextRunStyle { font_weight: Some(FontWeight::Bold), ..Default::default() }),
                        TextRun::plain(" & "),
                        TextRun::new("app link").with_link("app://session/1"),
                        TextRun::plain(" "),
                        TextRun::new("web link").with_link("https://example.com/?a=1&b=2"),
                    ])
                    .on_link(Rc::new(move |target: String| {
                        s.borrow_mut().push(target.clone());
                        if target.starts_with("app:") {
                            LinkAction::Handled
                        } else {
                            LinkAction::Open
                        }
                    }))
                    .build(),
            )
            .build()
    });
    window.present();
    newcore::flush_sync();

    let mut found = Vec::new();
    labels(&window.clone().upcast(), &mut found);
    let label = found
        .into_iter()
        .find(|l| l.text().as_str() == "bold & app link web link")
        .expect("the styled text is one label showing every run's words, markup stripped");
    assert!(label.uses_markup(), "link runs ride the label's markup");

    // The bold run is a weight range over "bold" (bytes 0..4); the link runs
    // carry an explicit no-underline so GTK's theme link styling doesn't show.
    let attrs = label.attributes().expect("the label has attributes").attributes();
    let bold = attrs.iter().any(|a| {
        a.start_index() == 0
            && a.end_index() == 4
            && a.downcast_ref::<gtk4::pango::AttrFontDesc>()
                .is_some_and(|fd| fd.desc().weight() == gtk4::pango::Weight::Bold)
    });
    assert!(bold, "the bold run's weight range is missing: {attrs:?}");
    let link_start = "bold & ".len() as u32;
    let no_underline = attrs.iter().any(|a| {
        a.start_index() == link_start
            && a.downcast_ref::<gtk4::pango::AttrInt>()
                .is_some_and(|i| i.value() == gtk4::pango::Underline::None.into_glib())
    });
    assert!(no_underline, "a link run's look must be its own style: {attrs:?}");

    // Activation: the app's handler sees the target; Handled stops there,
    // Open goes on to the platform default (captured, so nothing opens).
    runtime_shared::host::capture_url_opens(true);
    label.emit_by_name::<bool>("activate-link", &[&"app://session/1"]);
    label.emit_by_name::<bool>("activate-link", &[&"https://example.com/?a=1&b=2"]);
    assert_eq!(*seen.borrow(), vec!["app://session/1".to_string(), "https://example.com/?a=1&b=2".to_string()]);
    assert_eq!(runtime_shared::host::captured_url_opens(), vec!["https://example.com/?a=1&b=2".to_string()]);
    runtime_shared::host::capture_url_opens(false);
}

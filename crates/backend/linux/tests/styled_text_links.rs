//! Styled text on GTK: one `GtkLabel` whose runs are Pango attribute ranges
//! over the node's paint. GTK drew every run as plain text before: no bold,
//! no code face.
//!
//! One test on purpose: GTK must be driven from the thread that ran `gtk::init`.

#![cfg(target_os = "linux")]

use std::cell::RefCell;
use std::rc::Rc;

use backend_linux::{gtk4, newcore, LinuxBackend};
use gtk4::prelude::*;
use runtime_shared::{FontWeight, TextRun, TextRunStyle};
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
fn regression_gtk_styled_text_drew_every_run_plain() {
    if gtk4::init().is_err() {
        eprintln!("SKIP: no display / GTK init failed");
        return;
    }
    let window = gtk4::Window::new();
    let backend = Rc::new(RefCell::new(LinuxBackend::new(window.clone())));
    backend.borrow_mut().set_self_ref(Rc::downgrade(&backend));

    let _app = newcore::start(backend.clone(), |_r| {}, move || {
        view()
            .child(
                text()
                    .runs(vec![
                        TextRun::styled("bold", TextRunStyle { font_weight: Some(FontWeight::Bold), ..Default::default() }),
                        TextRun::plain(" & plain"),
                    ])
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
        .find(|l| l.text().as_str() == "bold & plain")
        .expect("the styled text is one label showing every run's words");

    // The bold run is a weight range over "bold" (bytes 0..4).
    let attrs = label.attributes().expect("the label has attributes").attributes();
    let bold = attrs.iter().any(|a| {
        a.start_index() == 0
            && a.end_index() == 4
            && a.downcast_ref::<gtk4::pango::AttrFontDesc>()
                .is_some_and(|fd| fd.desc().weight() == gtk4::pango::Weight::Bold)
    });
    assert!(bold, "the bold run's weight range is missing: {attrs:?}");
}

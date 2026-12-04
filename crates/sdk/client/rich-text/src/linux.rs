//! Linux (GTK4): the `text_area`'s `GtkTextView`, with each U+FFFC replaced
//! by a child anchor holding a label styled as the chip. A child anchor is
//! itself a U+FFFC in the buffer, one character to the text view, so the
//! caret steps over it and Delete removes it. Copy and cut of a selection
//! with chips put the source on the clipboard; a click on a chip reports
//! it.

use std::rc::Weak;

use backend_linux::LinuxBackend;
use gtk4::prelude::*;

use crate::doc::{ChipStyle, Doc};
use crate::engine::Engine;
use crate::Chips;

pub(crate) struct LinuxChips;

fn text_view(node: &backend_linux::LinuxNode) -> Option<gtk4::TextView> {
    node.widget().downcast_ref::<gtk4::ScrolledWindow>()?.child()?.downcast::<gtk4::TextView>().ok()
}

fn chip_css(style: &ChipStyle) -> String {
    let mut css = format!(
        "label {{ padding: 0 {}px; border-radius: {}px; }}",
        style.padding_x, style.radius
    );
    if let Some(bg) = &style.background {
        css.push_str(&format!(" label {{ background-color: {}; }}", bg.0));
    }
    if let Some(fg) = &style.color {
        css.push_str(&format!(" label {{ color: {}; }}", fg.0));
    }
    css
}

/// The UTF-16 offset of buffer character `chars` in `text`.
fn chars_to_utf16(text: &str, chars: usize) -> usize {
    text.chars().take(chars).map(char::len_utf16).sum()
}

impl Chips<LinuxBackend> for LinuxChips {
    fn watch_focus(_backend: &std::rc::Rc<std::cell::RefCell<LinuxBackend>>, node: &backend_linux::LinuxNode, on_focus: std::rc::Rc<dyn Fn(bool)>) {
        let Some(view) = text_view(node) else { return };
        let focus = gtk4::EventControllerFocus::new();
        let enter = on_focus.clone();
        focus.connect_enter(move |_| {
            enter(true);
            backend_linux::newcore::schedule_flush();
        });
        focus.connect_leave(move |_| {
            on_focus(false);
            backend_linux::newcore::schedule_flush();
        });
        view.add_controller(focus);
    }

    #[allow(deprecated)] // `StyleContext::add_provider`: the per-widget CSS hook GTK 4 still has.
    fn draw(_backend: &LinuxBackend, node: &backend_linux::LinuxNode, doc: &Doc) {
        let Some(view) = text_view(node) else { return };
        let buffer = view.buffer();
        let text = {
            let (a, b) = buffer.bounds();
            buffer.slice(&a, &b, true).to_string()
        };
        // Character offsets of the chips, from the end so earlier offsets
        // stay put as each U+FFFC is swapped for an anchor.
        let units: Vec<(usize, crate::doc::ChipView)> = doc.chips().collect();
        for (unit, object) in units.into_iter().rev() {
            let chars = crate::doc::utf16_to_chars(&text, unit);
            let mut at = buffer.iter_at_offset(chars as i32);
            if at.char() != crate::OBJECT_CHAR || at.child_anchor().is_some() {
                // Already an anchor (an unchanged chip): only its look may differ.
                if let Some(anchor) = at.child_anchor() {
                    for w in anchor.widgets() {
                        if let Ok(label) = w.downcast::<gtk4::Label>() {
                            label.set_text(&object.label);
                        }
                    }
                }
                continue;
            }
            let mut end = at;
            end.forward_char();
            buffer.delete(&mut at, &mut end);
            let anchor = buffer.create_child_anchor(&mut at);
            let label = gtk4::Label::new(Some(&object.label));
            let provider = gtk4::CssProvider::new();
            provider.load_from_string(&chip_css(&object.style));
            label.style_context().add_provider(&provider, gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION);
            label.set_valign(gtk4::Align::Baseline);
            view.add_child_at_anchor(&label, &anchor);
        }
    }

    fn install(_backend: &LinuxBackend, node: &backend_linux::LinuxNode, engine: Weak<Engine>) {
        let Some(view) = text_view(node) else { return };
        // Undo is the editor's (see `crate::editor_keys`); the buffer's
        // would record the editor's own redraws as steps.
        view.buffer().set_enable_undo(false);
        // Copy and cut: the source the selection stands for.
        for cut in [false, true] {
            let e = engine.clone();
            let handler = move |v: &gtk4::TextView| {
                let Some(e) = e.upgrade() else { return };
                let buffer = v.buffer();
                let Some((a, b)) = buffer.selection_bounds() else { return };
                let text = {
                    let (s, z) = buffer.bounds();
                    buffer.slice(&s, &z, true).to_string()
                };
                let range = chars_to_utf16(&text, a.offset() as usize)..chars_to_utf16(&text, b.offset() as usize);
                v.clipboard().set_text(&e.copy_text(range));
                if cut {
                    buffer.delete_selection(true, v.is_editable());
                }
                v.stop_signal_emission_by_name(if cut { "cut-clipboard" } else { "copy-clipboard" });
            };
            if cut {
                view.connect_cut_clipboard(handler);
            } else {
                view.connect_copy_clipboard(handler);
            }
        }
        // A click on a chip's label: the anchor's place in the buffer.
        let click = gtk4::GestureClick::new();
        click.set_propagation_phase(gtk4::PropagationPhase::Capture);
        let v = view.clone();
        click.connect_released(move |gesture, _, x, y| {
            let Some(e) = engine.upgrade() else { return };
            let Some(picked) = v.pick(x, y, gtk4::PickFlags::DEFAULT) else { return };
            let Some(label) = picked.downcast_ref::<gtk4::Label>().cloned().or_else(|| picked.ancestor(gtk4::Label::static_type()).and_then(|w| w.downcast::<gtk4::Label>().ok())) else {
                return;
            };
            let buffer = v.buffer();
            let (mut it, end) = buffer.bounds();
            let text = buffer.slice(&it, &end, true).to_string();
            loop {
                if let Some(anchor) = it.child_anchor() {
                    if anchor.widgets().iter().any(|w| w == label.upcast_ref::<gtk4::Widget>()) {
                        e.object_pressed(chars_to_utf16(&text, it.offset() as usize));
                        backend_linux::newcore::schedule_flush();
                        gesture.set_state(gtk4::EventSequenceState::None);
                        return;
                    }
                }
                if !it.forward_char() {
                    return;
                }
            }
        });
        view.add_controller(click);
    }
}

/// The one GTK test in this crate's lib tests (GTK runs on one thread):
/// the mount's text view gets a child anchor per chip, the buffer still
/// reads as the display text, an edit next to a chip maps back to the
/// source, and a copy of a selection over a chip yields its source.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::{Callbacks, Engine};
    use crate::{InlineObject, TextAreaNative};
    use runtime_shared::accessibility::AccessibilityProps;
    use runtime_vocabulary::caps::{TextInputOps, ViewOps};
    use std::cell::RefCell;
    use std::rc::Rc;

    #[test]
    fn gtk_chips_are_child_anchors() {
        if gtk4::init().is_err() {
            eprintln!("SKIP: no display / GTK init failed");
            return;
        }
        let window = gtk4::Window::new();
        let backend = Rc::new(RefCell::new(LinuxBackend::new(window.clone())));
        backend.borrow_mut().set_self_ref(Rc::downgrade(&backend));
        let changes: Rc<RefCell<Vec<String>>> = Rc::default();
        let c = changes.clone();
        let objects = |t: &str| -> Vec<InlineObject> {
            t.match_indices("{x}").map(|(i, _)| InlineObject::new(i..i + 3, "Ex")).collect()
        };
        let source = "a {x} b";
        let engine = Engine::new(
            source.into(),
            objects(source),
            Callbacks { on_change: Rc::new(move |v| c.borrow_mut().push(v)), on_selection_change: None, on_object_press: None },
        );
        let e = Rc::downgrade(&engine);
        let node = backend.borrow_mut().create_text_area(
            &engine.display(),
            None,
            true,
            None,
            None,
            Rc::new(move |d: String| {
                if let Some(e) = e.upgrade() {
                    e.native_changed(&d);
                }
            }),
            None,
            &AccessibilityProps::default(),
        );
        let _ = ViewOps::create_view(&mut *backend.borrow_mut(), &AccessibilityProps::default());
        LinuxChips::draw(&backend.borrow(), &node, &engine.doc());
        LinuxChips::install(&backend.borrow(), &node, Rc::downgrade(&engine));
        let handle = backend.borrow().make_text_area_handle(&node);
        engine.attach(Rc::new(TextAreaNative::<LinuxBackend, LinuxChips> {
            backend: backend.clone(),
            node: node.clone(),
            handle,
            chips: std::marker::PhantomData,
        }));

        let view = text_view(&node).expect("a text view");
        let buffer = view.buffer();
        let it = buffer.iter_at_offset(2);
        assert!(it.child_anchor().is_some(), "the chip is a child anchor");
        let (s, z) = buffer.bounds();
        assert_eq!(buffer.slice(&s, &z, true).as_str(), "a \u{FFFC} b", "the buffer reads as the display text");

        // Type after the chip: the source gets the text after `{x}`.
        let mut at = buffer.iter_at_offset(3);
        buffer.insert(&mut at, "!");
        assert_eq!(changes.borrow().last().map(String::as_str), Some("a {x}! b"));

        // Copy a selection over the chip.
        let (a, b) = (buffer.iter_at_offset(0), buffer.iter_at_offset(4));
        buffer.select_range(&a, &b);
        view.emit_by_name::<()>("copy-clipboard", &[]);
        let copied = Rc::new(RefCell::new(None));
        let got = copied.clone();
        view.clipboard().read_text_async(None::<&gtk4::gio::Cancellable>, move |r| {
            *got.borrow_mut() = r.ok().flatten().map(|s| s.to_string());
        });
        let ctx = gtk4::glib::MainContext::default();
        for _ in 0..1000 {
            if copied.borrow().is_some() {
                break;
            }
            ctx.iteration(false);
        }
        assert_eq!(copied.borrow().as_deref(), Some("a {x}!"), "the copy holds the source");

        // Undo is the editor's: the buffer keeps no history of its own, and
        // the editor's step restores the text with its chip as an anchor.
        assert!(!buffer.enables_undo(), "the buffer's own undo is off");
        let mut at = buffer.iter_at_offset(0);
        let mut end = buffer.iter_at_offset(4);
        buffer.select_range(&at, &end);
        buffer.delete(&mut at, &mut end);
        assert_eq!(changes.borrow().last().map(String::as_str), Some(" b"));
        assert!(engine.undo());
        let (s2, z2) = buffer.bounds();
        assert_eq!(buffer.slice(&s2, &z2, true).as_str(), "a \u{FFFC}! b");
        assert!(buffer.iter_at_offset(2).child_anchor().is_some(), "the chip is an anchor again");
        assert_eq!(changes.borrow().last().map(String::as_str), Some("a {x}! b"));
        eprintln!("RAN: gtk_chips_are_child_anchors");
    }
}

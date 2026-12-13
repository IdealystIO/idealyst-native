//! An empty `text_area` on a real `NSTextView` is tall enough for its
//! placeholder.
//!
//! REGRESSION (#3035): the measure read only the text's laid-out lines, so an
//! empty text area measured one line and a placeholder that wraps was cut
//! off below it. The placeholder now counts while the value is empty
//! (`text_area_content_height`), and stops counting once there is text.
//!
//! `harness = false`: AppKit builds windows only on the main thread. The
//! window is never ordered on screen.
//!
//! ```sh
//! cargo test -p backend-macos --test text_area_placeholder_height
//! ```

#[cfg(not(target_os = "macos"))]
fn main() {}

#[cfg(target_os = "macos")]
fn main() {
    imp::run();
}

#[cfg(target_os = "macos")]
mod imp {
    use std::rc::Rc;

    use backend_macos::{MacosBackend, MacosNode};
    use objc2::msg_send_id;
    use objc2::rc::Retained;
    use objc2_app_kit::{NSBackingStoreType, NSView, NSWindow, NSWindowStyleMask};
    use objc2_foundation::{CGPoint, CGRect, CGSize, MainThreadMarker};
    use runtime_scene::Host;
    use runtime_shared::accessibility::AccessibilityProps;
    use runtime_shared::{Length, StyleRules, Tokenized};
    use runtime_vocabulary::caps::{IntrospectionOps, LifecycleOps, StyleOps, TextInputOps, ViewOps};

    const LONG: &str = "Reply here: Enter sends the message and Shift+Enter starts a new line";

    fn text_area(backend: &mut MacosBackend, placeholder: Option<&str>) -> MacosNode {
        let node = backend.create_text_area(
            "",
            placeholder,
            true,
            None,
            None,
            Rc::new(|_| {}),
            None,
            &AccessibilityProps::default(),
        );
        // Narrow enough that the placeholder wraps to several lines.
        backend.apply_style(
            &node,
            &Rc::new(StyleRules { width: Some(Tokenized::Literal(Length::Px(140.0))), ..Default::default() }),
        );
        node
    }

    pub fn run() {
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        let rect = CGRect { origin: CGPoint { x: 0.0, y: 0.0 }, size: CGSize { width: 400.0, height: 600.0 } };
        let window: Retained<NSWindow> = unsafe {
            NSWindow::initWithContentRect_styleMask_backing_defer(
                mtm.alloc::<NSWindow>(),
                rect,
                NSWindowStyleMask::Titled,
                NSBackingStoreType::NSBackingStoreBuffered,
                false,
            )
        };
        unsafe { window.setReleasedWhenClosed(false) };
        let content: Retained<NSView> = unsafe { msg_send_id![mtm.alloc::<NSView>(), initWithFrame: rect] };
        window.setContentView(Some(&content));

        let mut backend = MacosBackend::new(mtm);
        backend.set_host_root(content.clone());
        let a11y = AccessibilityProps::default();
        let mut root = backend.create_view(&a11y);
        let bare = text_area(&mut backend, None);
        let hinted = text_area(&mut backend, Some(LONG));
        backend.insert(&mut root, bare.clone());
        backend.insert(&mut root, hinted.clone());
        backend.finish(root);
        backend.run_layout_pass_now();
        let height = |b: &MacosBackend, n: &MacosNode| b.frame(n).expect("laid out").height;

        let one_line = height(&backend, &bare);
        let empty = height(&backend, &hinted);
        assert!(one_line > 0.0, "an empty text area is one line tall: {one_line}");
        assert!(
            empty > one_line * 1.8,
            "the wrapping placeholder's lines fit: {empty} against one line's {one_line}"
        );
        println!("test regression_empty_text_area_fits_its_wrapping_placeholder ... ok");

        backend.update_text_area_value(&hinted, "x");
        backend.run_layout_pass_now();
        assert_eq!(height(&backend, &hinted), one_line, "with text, only the text counts");

        backend.update_text_area_value(&hinted, "");
        backend.run_layout_pass_now();
        assert_eq!(height(&backend, &hinted), empty, "emptied, the placeholder counts again");
        println!("test typed_text_replaces_the_placeholder_height ... ok");
        window.close();
    }
}

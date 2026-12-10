//! A word wider than its label's box, against real AppKit: it stays one
//! whole line and overflows the box at the end edge, as on web, where an
//! `NSTextField` would split it between characters.
//!
//! Ink is read from a rendered bitmap: a frame that widened but drew the old
//! way would still pass a frame check.
//!
//! `harness = false` for the same reason as `focus_attach`: AppKit views are
//! main-thread only, and libtest runs cases on worker threads. No window is
//! opened.
//!
//! ```sh
//! cargo test -p backend-macos --test word_overflow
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
    use objc2::rc::Retained;
    use objc2::{msg_send, msg_send_id};
    use objc2_app_kit::NSView;
    use objc2_foundation::{CGFloat, CGPoint, CGRect, CGSize, MainThreadMarker, NSObject};
    use runtime_shared::accessibility::AccessibilityProps;
    use runtime_shared::{Color, StyleRules, Tokenized};
    use runtime_vocabulary::caps::{StyleOps, TextOps};

    /// Narrower than "NOTIFICATIONS" at the default size.
    const BOX: f64 = 40.0;
    const HEIGHT: f64 = 60.0;

    fn view_of(node: &MacosNode) -> Retained<NSView> {
        match node {
            MacosNode::View(v) => v.clone(),
            MacosNode::Label(l) => Retained::into_super(Retained::into_super(l.clone())),
        }
    }

    fn black(max_lines: Option<u32>) -> Rc<StyleRules> {
        Rc::new(StyleRules {
            color: Some(Tokenized::Literal(Color("#000000".into()))),
            max_lines,
            ..Default::default()
        })
    }

    fn place(view: &NSView, width: f64) -> CGRect {
        let rect = CGRect { origin: CGPoint { x: 0.0, y: 0.0 }, size: CGSize { width, height: HEIGHT } };
        let _: () = unsafe { msg_send![view, setFrame: rect] };
        unsafe { msg_send![view, frame] }
    }

    /// The rightmost dark column and the dark rows' extent (top, bottom) of
    /// `view` drawn at its frame.
    fn ink(view: &NSView) -> (f64, f64, f64) {
        let bounds: CGRect = unsafe { msg_send![view, bounds] };
        let rep: Retained<NSObject> = unsafe { msg_send_id![view, bitmapImageRepForCachingDisplayInRect: bounds] };
        let _: () = unsafe { msg_send![view, cacheDisplayInRect: bounds, toBitmapImageRep: &*rep] };
        let w: isize = unsafe { msg_send![&rep, pixelsWide] };
        let h: isize = unsafe { msg_send![&rep, pixelsHigh] };
        let (mut right, mut top, mut bottom) = (None, None, None);
        for x in 0..w {
            for y in 0..h {
                let c: Option<Retained<NSObject>> = unsafe { msg_send_id![&rep, colorAtX: x, y: y] };
                let Some(c) = c else { continue };
                let (r, a): (CGFloat, CGFloat) = unsafe { (msg_send![&c, redComponent], msg_send![&c, alphaComponent]) };
                if a > 0.5 && r < 0.5 {
                    right = Some(x);
                    top = Some(top.map_or(y, |t: isize| t.min(y)));
                    bottom = Some(bottom.map_or(y, |b: isize| b.max(y)));
                }
            }
        }
        let scale = w as f64 / bounds.size.width;
        let px = |v: Option<isize>| v.expect("the label drew no text") as f64 / scale;
        (px(right), px(top), px(bottom))
    }

    /// Bug (#994): a label narrower than its word split it between
    /// characters ("ACTIV" / "E" in a narrow table header) where web keeps
    /// the word whole and lets it overflow. The label is framed wider than
    /// its box, at the end edge, and draws the word on one line past it.
    fn regression_macos_label_broke_a_long_word_mid_word(backend: &mut MacosBackend) {
        let node = backend.create_text("NOTIFICATIONS", &AccessibilityProps::default());
        backend.apply_style(&node, &black(None));
        let view = view_of(&node);
        let one_line = {
            let wide = place(&view, 400.0);
            assert_eq!(wide.size.width, 400.0, "a box wider than the word is kept");
            let (_, top, bottom) = ink(&view);
            bottom - top
        };

        let frame = place(&view, BOX);
        assert_eq!(frame.origin.x, 0.0, "the box keeps its start edge");
        assert!(frame.size.width > BOX, "the label widens past its box, got {}", frame.size.width);
        let (right, top, bottom) = ink(&view);
        assert!(right > BOX, "the word draws past the box, ink ends at {right}");
        assert!((bottom - top) <= one_line + 1.0, "on one line: ink {} tall, one line {one_line}", bottom - top);
    }

    /// A label with a line limit truncates in its box, as web clips it.
    fn a_label_with_a_line_limit_keeps_its_box(backend: &mut MacosBackend) {
        let node = backend.create_text("NOTIFICATIONS", &AccessibilityProps::default());
        backend.apply_style(&node, &black(Some(1)));
        let view = view_of(&node);
        assert_eq!(place(&view, BOX).size.width, BOX);
    }

    /// The text changing to a shorter word gives the box back.
    fn a_shorter_text_gives_the_box_back(backend: &mut MacosBackend) {
        let node = backend.create_text("NOTIFICATIONS", &AccessibilityProps::default());
        backend.apply_style(&node, &black(None));
        let view = view_of(&node);
        assert!(place(&view, BOX).size.width > BOX);
        backend.update_text(&node, "OK");
        let frame: CGRect = unsafe { msg_send![&view, frame] };
        assert_eq!(frame.size.width, BOX, "the label is back in its box");
    }

    pub fn run() {
        extern "C" {
            fn pthread_main_np() -> std::os::raw::c_int;
        }
        assert!(unsafe { pthread_main_np() } != 0, "word_overflow must run on the main thread (harness = false)");
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        backend_macos::install_scheduler();
        let _app = objc2_app_kit::NSApplication::sharedApplication(mtm);
        let mut backend = MacosBackend::new(mtm);

        let mut failed = 0;
        let mut check = |name: &str, case: &mut dyn FnMut()| match std::panic::catch_unwind(std::panic::AssertUnwindSafe(case)) {
            Ok(()) => println!("test {name} ... ok"),
            Err(_) => {
                println!("test {name} ... FAILED");
                failed += 1;
            }
        };
        check("regression_macos_label_broke_a_long_word_mid_word", &mut || regression_macos_label_broke_a_long_word_mid_word(&mut backend));
        check("a_label_with_a_line_limit_keeps_its_box", &mut || a_label_with_a_line_limit_keeps_its_box(&mut backend));
        check("a_shorter_text_gives_the_box_back", &mut || a_shorter_text_gives_the_box_back(&mut backend));
        if failed > 0 {
            panic!("{failed} word_overflow case(s) failed");
        }
        println!("\ntest result: ok. 3 passed");
    }
}

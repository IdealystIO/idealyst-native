//! `object_position` against real Core Animation pixels, with no window.
//!
//! The image is a 4×4 PNG in four colour quadrants (red top-left, green
//! top-right, blue bottom-left, yellow bottom-right). Scaled up, Core
//! Animation filters linearly, so colours blend past the centre of each
//! source pixel; samples stay clear of those bands. Each case renders the
//! image view's own layer tree with `-[CALayer renderInContext:]` into a
//! bitmap and samples it.
//!
//! The centred render is the baseline: it is the existing `contentsGravity`
//! path, which the off-centre path (a content sublayer framed to
//! `runtime_shared::object_fit_rect`) must agree with. The baseline also
//! says which bitmap row is the view's top, so no case depends on the
//! bitmap's y direction.
//!
//! `harness = false`: AppKit views are main-thread only. The test opens no
//! window and touches no `NSApp` UI.
//!
//! ```sh
//! cargo test -p backend-macos --test object_position
//! ```

#[cfg(not(target_os = "macos"))]
fn main() {}

#[cfg(target_os = "macos")]
fn main() {
    imp::run();
}

#[cfg(target_os = "macos")]
mod imp {
    use std::ffi::c_void;
    use std::rc::Rc;

    use backend_macos::{MacosBackend, MacosNode};
    use objc2::rc::Retained;
    use objc2::runtime::NSObject;
    use objc2::{msg_send, msg_send_id, Encode, Encoding, RefEncode};
    use objc2_app_kit::NSView;
    use objc2_foundation::{CGPoint, CGRect, CGSize, MainThreadMarker};
    use runtime_shared::accessibility::AccessibilityProps;
    use runtime_shared::{ObjectFit, ObjectPosition, StyleRules};
    use runtime_vocabulary::caps::{ImageOps, StyleOps};

    /// Red | green over blue | yellow, 4×4.
    const QUADRANTS_PNG: &str = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAQAAAAECAIAAAAmkwkpAAAAGklEQVR4nGP4z8AARAz/kRCMAtP//wMxKgcAyncT7VDvvoMAAAAASUVORK5CYII=";

    #[repr(transparent)]
    #[derive(Clone, Copy)]
    struct CGContextRef(*mut c_void);
    unsafe impl Encode for CGContextRef {
        const ENCODING: Encoding = Encoding::Pointer(&Encoding::Struct("CGContext", &[]));
    }
    unsafe impl RefEncode for CGContextRef {
        const ENCODING_REF: Encoding = Encoding::Pointer(&<Self as Encode>::ENCODING);
    }

    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        fn CGColorSpaceCreateDeviceRGB() -> *mut c_void;
        fn CGColorSpaceRelease(cs: *mut c_void);
        fn CGBitmapContextCreate(
            data: *mut c_void,
            width: usize,
            height: usize,
            bits_per_component: usize,
            bytes_per_row: usize,
            space: *mut c_void,
            bitmap_info: u32,
        ) -> CGContextRef;
        fn CGBitmapContextGetData(ctx: CGContextRef) -> *mut u8;
        fn CGContextRelease(ctx: CGContextRef);
    }

    /// `kCGImageAlphaPremultipliedLast`: an RGBA8 buffer that indexes directly.
    const ALPHA_PREMULTIPLIED_LAST: u32 = 1;

    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Px {
        Red,
        Green,
        Blue,
        Yellow,
        Empty,
        Other([u8; 4]),
    }

    fn classify(p: [u8; 4]) -> Px {
        let hi = |v: u8| v > 200;
        let lo = |v: u8| v < 60;
        match p {
            [_, _, _, a] if a < 10 => Px::Empty,
            [r, g, b, _] if hi(r) && lo(g) && lo(b) => Px::Red,
            [r, g, b, _] if lo(r) && hi(g) && lo(b) => Px::Green,
            [r, g, b, _] if lo(r) && lo(g) && hi(b) => Px::Blue,
            [r, g, b, _] if hi(r) && hi(g) && lo(b) => Px::Yellow,
            other => Px::Other(other),
        }
    }

    struct Shot {
        buf: Vec<u8>,
        w: usize,
        h: usize,
        /// Bitmap row 0 is the view's top (decided by the baseline).
        top_first: bool,
    }

    impl Shot {
        /// The pixel at (`x`, `y`) in the view's top-down coordinates.
        fn at(&self, x: usize, y: usize) -> Px {
            let row = if self.top_first { y } else { self.h - 1 - y };
            let i = (row * self.w + x) * 4;
            classify([self.buf[i], self.buf[i + 1], self.buf[i + 2], self.buf[i + 3]])
        }
    }

    fn render(view: &NSView, w: usize, h: usize) -> Vec<u8> {
        let layer: Retained<NSObject> = unsafe { msg_send_id![view, layer] };
        unsafe {
            let cs = CGColorSpaceCreateDeviceRGB();
            let ctx = CGBitmapContextCreate(std::ptr::null_mut(), w, h, 8, w * 4, cs, ALPHA_PREMULTIPLIED_LAST);
            assert!(!ctx.0.is_null(), "no bitmap context");
            let _: () = msg_send![&layer, renderInContext: ctx];
            let out = std::slice::from_raw_parts(CGBitmapContextGetData(ctx), w * h * 4).to_vec();
            CGContextRelease(ctx);
            CGColorSpaceRelease(cs);
            out
        }
    }

    fn view_of(node: &MacosNode) -> Retained<NSView> {
        match node {
            MacosNode::View(v) => v.clone(),
            MacosNode::Label(l) => Retained::into_super(Retained::into_super(l.clone())),
        }
    }

    fn style(fit: ObjectFit, position: Option<ObjectPosition>) -> Rc<StyleRules> {
        Rc::new(StyleRules { object_fit: Some(fit), object_position: position, ..Default::default() })
    }

    /// A fresh image view `w`×`h` with `fit` / `position`, rendered.
    fn shoot(
        backend: &mut MacosBackend,
        w: usize,
        h: usize,
        fit: ObjectFit,
        position: Option<ObjectPosition>,
        top_first: bool,
    ) -> Shot {
        let node = backend.create_image(QUADRANTS_PNG, None, &AccessibilityProps::default());
        backend.apply_style(&node, &style(fit, position));
        let view = view_of(&node);
        let frame = CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(w as f64, h as f64));
        let _: () = unsafe { msg_send![&view, setFrame: frame] };
        Shot { buf: render(&view, w, h), w, h, top_first }
    }

    /// The centred cover render of a wide box shows red/green over
    /// blue/yellow; which bitmap row holds red is the view's top.
    fn baseline_top_first(backend: &mut MacosBackend) -> bool {
        let s = shoot(backend, 200, 100, ObjectFit::Cover, None, true);
        let (first, last) = (s.at(50, 5), s.at(50, 94));
        match (first, last) {
            (Px::Red, Px::Blue) => true,
            (Px::Blue, Px::Red) => false,
            other => panic!("centred baseline didn't draw the quadrants: {other:?}"),
        }
    }

    fn cover_top_keeps_the_top_edge(backend: &mut MacosBackend, top_first: bool) {
        // A square image in a 2:1 box overflows vertically; Top shows its
        // top half only, edge to edge.
        let s = shoot(backend, 200, 100, ObjectFit::Cover, Some(ObjectPosition::Top), top_first);
        for y in [5, 40, 70] {
            assert_eq!(s.at(50, y), Px::Red, "cover+top, left column, y {y}");
            assert_eq!(s.at(150, y), Px::Green, "cover+top, right column, y {y}");
        }
        let s = shoot(backend, 200, 100, ObjectFit::Cover, Some(ObjectPosition::Bottom), top_first);
        for y in [30, 60, 94] {
            assert_eq!(s.at(50, y), Px::Blue, "cover+bottom, left column, y {y}");
            assert_eq!(s.at(150, y), Px::Yellow, "cover+bottom, right column, y {y}");
        }
        eprintln!("ok cover_top_keeps_the_top_edge");
    }

    fn cover_left_and_right_in_a_tall_box(backend: &mut MacosBackend, top_first: bool) {
        let s = shoot(backend, 100, 200, ObjectFit::Cover, Some(ObjectPosition::Left), top_first);
        for x in [5, 40, 70] {
            assert_eq!(s.at(x, 50), Px::Red, "cover+left, top row, x {x}");
            assert_eq!(s.at(x, 150), Px::Blue, "cover+left, bottom row, x {x}");
        }
        let s = shoot(backend, 100, 200, ObjectFit::Cover, Some(ObjectPosition::Right), top_first);
        for x in [30, 60, 94] {
            assert_eq!(s.at(x, 50), Px::Green, "cover+right, top row, x {x}");
            assert_eq!(s.at(x, 150), Px::Yellow, "cover+right, bottom row, x {x}");
        }
        eprintln!("ok cover_left_and_right_in_a_tall_box");
    }

    fn contain_moves_the_letterbox(backend: &mut MacosBackend, top_first: bool) {
        // Contain + Top in a 1:2 box: the image fills the top square, the
        // bottom half stays empty.
        let s = shoot(backend, 100, 200, ObjectFit::Contain, Some(ObjectPosition::Top), top_first);
        assert_eq!(s.at(25, 25), Px::Red);
        assert_eq!(s.at(75, 25), Px::Green);
        assert_eq!(s.at(25, 75), Px::Blue);
        assert_eq!(s.at(75, 75), Px::Yellow);
        assert_eq!(s.at(50, 150), Px::Empty, "contain+top leaves the bottom empty");
        // Contain + BottomRight in a 2:1 box: the image fills the right square.
        let s = shoot(backend, 200, 100, ObjectFit::Contain, Some(ObjectPosition::BottomRight), top_first);
        assert_eq!(s.at(50, 50), Px::Empty, "contain+bottom-right leaves the left empty");
        assert_eq!(s.at(125, 25), Px::Red);
        assert_eq!(s.at(175, 75), Px::Yellow);
        eprintln!("ok contain_moves_the_letterbox");
    }

    fn back_to_centre_restores_the_centred_path(backend: &mut MacosBackend, top_first: bool) {
        // Off centre, then centred again on the SAME view: the drawing goes
        // back to the centred render (the bitmap returns to the view's layer).
        let node = backend.create_image(QUADRANTS_PNG, None, &AccessibilityProps::default());
        let view = view_of(&node);
        let frame = CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(200.0, 100.0));
        let _: () = unsafe { msg_send![&view, setFrame: frame] };
        backend.apply_style(&node, &style(ObjectFit::Cover, Some(ObjectPosition::Top)));
        let s = Shot { buf: render(&view, 200, 100), w: 200, h: 100, top_first };
        assert_eq!(s.at(50, 70), Px::Red, "off centre first");
        backend.apply_style(&node, &style(ObjectFit::Cover, None));
        let s = Shot { buf: render(&view, 200, 100), w: 200, h: 100, top_first };
        assert_eq!(s.at(50, 5), Px::Red, "centred again: top shows red");
        assert_eq!(s.at(50, 94), Px::Blue, "centred again: bottom shows blue");
        let sublayers: Option<Retained<NSObject>> = {
            let layer: Retained<NSObject> = unsafe { msg_send_id![&view, layer] };
            unsafe { msg_send_id![&layer, sublayers] }
        };
        let count: usize = sublayers.map(|a| unsafe { msg_send![&a, count] }).unwrap_or(0);
        assert_eq!(count, 0, "the centred path has no content sublayer");
        eprintln!("ok back_to_centre_restores_the_centred_path");
    }

    pub fn run() {
        // `harness = false`: `main` runs this on the main thread.
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        let mut backend = MacosBackend::new(mtm);
        let top_first = baseline_top_first(&mut backend);
        cover_top_keeps_the_top_edge(&mut backend, top_first);
        cover_left_and_right_in_a_tall_box(&mut backend, top_first);
        contain_moves_the_letterbox(&mut backend, top_first);
        back_to_centre_restores_the_centred_path(&mut backend, top_first);
        eprintln!("object_position: all cases passed");
    }
}

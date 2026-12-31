//! The `CAMediaTimingFunction` for a stylesheet [`Easing`], shared by every
//! explicit `CABasicAnimation` the Apple backends attach (the macOS
//! transform transition, the box-shadow transition, the iOS icon stroke).

use runtime_shared::Easing;

/// `easing` as a `CAMediaTimingFunction`, built from its control points
/// ([`Easing::control_points`]). Core Animation's named functions are these
/// same points, so one path plays every easing as CSS would.
///
/// Sent as a plain message because `msg_send!` has no syntax for
/// `functionWithControlPoints::::`, whose arguments are unnamed.
#[cfg(any(target_os = "ios", target_os = "tvos", target_os = "macos"))]
pub fn timing_function(easing: Easing) -> Option<objc2::rc::Retained<objc2_foundation::NSObject>> {
    use objc2::runtime::MessageReceiver;
    let [x1, y1, x2, y2] = easing.control_points();
    // SAFETY: the method takes four `float`s and returns an autoreleased
    // object, which `retain` takes a count on.
    unsafe {
        let function: *mut objc2_foundation::NSObject = objc2::class!(CAMediaTimingFunction)
            .send_message(objc2::sel!(functionWithControlPoints::::), (x1, y1, x2, y2));
        objc2::rc::Retained::retain(function)
    }
}

/// The documented value behind the matching `kCAMediaTimingFunction*`
/// constant. A `CubicBezier` has no name and comes back as ease-in-ease-out.
#[deprecated(note = "use `timing_function`, which plays every easing exactly")]
pub fn ca_timing_name(easing: Easing) -> &'static str {
    match easing {
        Easing::Linear => "linear",
        Easing::EaseIn => "easeIn",
        Easing::EaseOut => "easeOut",
        Easing::EaseInOut | Easing::CubicBezier(..) => "easeInEaseOut",
        Easing::Ease => "default",
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;
    use objc2::encode::{Encode, Encoding};
    use objc2::msg_send;

    /// The method's `float[2]` parameter: a pointer, declared as an array.
    #[repr(transparent)]
    struct Pair(*mut f32);
    // SAFETY: an array parameter is passed as a pointer, and `[2f]` is how
    // the method spells it.
    unsafe impl Encode for Pair {
        const ENCODING: Encoding = Encoding::Array(2, &f32::ENCODING);
    }

    /// The function's own control points, read back from Core Animation.
    fn points(easing: Easing) -> [f32; 4] {
        let function = timing_function(easing).expect("a timing function");
        let mut out = [0.0_f32; 4];
        for (i, pair) in out.chunks_exact_mut(2).enumerate() {
            let pair = Pair(pair.as_mut_ptr());
            // SAFETY: writes two floats, the point at `i + 1` (0 and 3 are
            // the fixed ends).
            let _: () = unsafe { msg_send![&function, getControlPointAtIndex: i + 1, values: pair] };
        }
        out
    }

    /// Regression (LumiTask #4365): a `CubicBezier` played as ease-in-out.
    #[test]
    fn regression_a_cubic_bezier_keeps_its_control_points() {
        assert_eq!(points(Easing::CubicBezier(0.32, 0.72, 0.0, 1.0)), [0.32, 0.72, 0.0, 1.0]);
        for easing in [Easing::Linear, Easing::Ease, Easing::EaseIn, Easing::EaseOut, Easing::EaseInOut] {
            assert_eq!(points(easing), easing.control_points(), "{easing:?}");
        }
    }
}

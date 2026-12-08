//! The packed `TouchResponse` that `nativeInvokeTouch` hands
//! `RustTouchListener.kt`. Un-gated like `sticky_compute` so its test runs on
//! the host; the JNI export lives in `imp/jni_exports.rs`.

/// Pack a handler's [`TouchResponse`](runtime_shared::TouchResponse) for
/// `RustTouchListener` (Kotlin reads the same bits):
///
/// ```text
///   bit 0 = consumed
///   bit 1 = claim
///   bit 2 = observe — only when not consumed (`TouchResponse::observes`):
///           the listener registers the view with `RustTouchObservers`,
///           which routes it the rest of the pointer from the window callback
/// ```
pub(crate) fn pack_response(response: runtime_shared::TouchResponse) -> i32 {
    let mut packed = 0;
    if response.consumed {
        packed |= 0x1;
    }
    if response.claim {
        packed |= 0x2;
    }
    if response.observes() {
        packed |= 0x4;
    }
    packed
}

#[cfg(test)]
mod tests {
    use super::pack_response;
    use runtime_shared::TouchResponse;

    /// #683: an observing `Began` must reach Kotlin as the observe bit, or
    /// the view never hears the rest of the pointer (it is no touch target).
    #[test]
    fn regression_683_observe_is_packed_only_when_not_consumed() {
        assert_eq!(pack_response(TouchResponse::IGNORED), 0);
        assert_eq!(pack_response(TouchResponse::CONSUMED), 0x1);
        assert_eq!(pack_response(TouchResponse::OBSERVED), 0x4);
        let both = TouchResponse::CONSUMED.or(TouchResponse::OBSERVED);
        assert_eq!(pack_response(both), 0x1, "consuming and observing is owning");
        let claim = TouchResponse { claim: true, ..TouchResponse::OBSERVED };
        assert_eq!(pack_response(claim), 0x6);
    }
}

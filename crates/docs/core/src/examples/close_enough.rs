use idealyst::{memo_with, ReadSignal, Signal};

/// Follows `width`, and ignores changes of less than a pixel.
pub fn steady(width: Signal<f32>) -> ReadSignal<f32> {
    memo_with(|before: &f32, now: &f32| (before - now).abs() < 1.0, move || width.get())
}

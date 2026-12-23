//! The arithmetic between a `slider`'s float range and `SeekBar`'s integer
//! progress. Un-gated so the tests run on the host; the JNI half is
//! `imp/primitives/slider.rs`.

/// Integer steps of a continuous (stepless) slider: ~0.1% of the range.
const CONTINUOUS_RESOLUTION: i32 = 1000;

/// One slider's range and the `SeekBar.max` it maps onto.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct SliderRange {
    pub(crate) min: f32,
    pub(crate) max: f32,
    pub(crate) resolution: i32,
}

#[cfg_attr(not(target_os = "android"), allow(dead_code))]
impl SliderRange {
    /// A stepped slider gets one integer per step.
    pub(crate) fn new(min: f32, max: f32, step: Option<f32>) -> Self {
        let resolution = match step {
            Some(s) if s > 0.0 => ((max - min) / s).round().max(1.0) as i32,
            _ => CONTINUOUS_RESOLUTION,
        };
        Self { min, max, resolution }
    }

    /// The progress showing `value`, clamped to the range.
    pub(crate) fn progress(&self, value: f32) -> i32 {
        if self.max <= self.min {
            return 0;
        }
        let t = ((value - self.min) / (self.max - self.min)).clamp(0.0, 1.0);
        (t * self.resolution as f32).round() as i32
    }

    /// The value `progress` stands for.
    pub(crate) fn value(&self, progress: i32) -> f32 {
        let t = progress as f32 / self.resolution as f32;
        self.min + t * (self.max - self.min)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `update_slider_value` was a no-op on Android: without the range there
    /// was no progress to write. The range is now kept with the slider and a
    /// live range change re-maps values through it.
    #[test]
    fn regression_android_slider_ignored_values_from_code() {
        let unit = SliderRange::new(0.0, 1.0, None);
        assert_eq!(unit.progress(0.5), 500);
        let stepped = SliderRange::new(10.0, 20.0, Some(2.0));
        assert_eq!(stepped.resolution, 5);
        assert_eq!(stepped.progress(14.0), 2);
        assert_eq!(stepped.value(2), 14.0);
    }

    #[test]
    fn values_outside_the_range_clamp() {
        let r = SliderRange::new(0.0, 10.0, None);
        assert_eq!(r.progress(-1.0), 0);
        assert_eq!(r.progress(11.0), r.resolution);
        assert_eq!(SliderRange::new(5.0, 5.0, None).progress(5.0), 0);
    }
}

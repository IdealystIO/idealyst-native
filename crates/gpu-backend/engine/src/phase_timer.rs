//! RAII phase timer reporting into `runtime_shared::debug`'s phase
//! counters (`record_apply_phase`). With the `debug-stats` feature off it
//! is an empty struct the optimizer removes, so call sites need no `cfg`.
//!
//! ```ignore
//! let _t = crate::phase_timer::PhaseTimer::start("frame_layout");
//! ```

#[cfg(feature = "debug-stats")]
pub(crate) struct PhaseTimer {
    phase: &'static str,
    start_us: u64,
}

#[cfg(feature = "debug-stats")]
impl PhaseTimer {
    pub(crate) fn start(phase: &'static str) -> Self {
        Self { phase, start_us: runtime_shared::debug::now_micros() }
    }
}

#[cfg(feature = "debug-stats")]
impl Drop for PhaseTimer {
    fn drop(&mut self) {
        let dur = runtime_shared::debug::now_micros().saturating_sub(self.start_us);
        runtime_shared::debug::record_apply_phase(self.phase, dur);
    }
}

#[cfg(not(feature = "debug-stats"))]
pub(crate) struct PhaseTimer;

#[cfg(not(feature = "debug-stats"))]
impl PhaseTimer {
    #[inline(always)]
    pub(crate) fn start(_phase: &'static str) -> Self {
        Self
    }
}

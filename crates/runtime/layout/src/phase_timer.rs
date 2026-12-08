//! RAII phase timer for layout passes, reporting into runtime-shared's
//! `debug::record_apply_phase` counters. With the `debug-stats` feature
//! off the struct is empty and every call site compiles to nothing.
//!
//! Phase names are stable aggregation keys, all prefixed `layout_`, so a
//! backend's trace can print just this crate's share of a pass.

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

/// Count an event that has no duration worth timing (a cache hit).
#[inline(always)]
pub(crate) fn count(_phase: &'static str) {
    #[cfg(feature = "debug-stats")]
    runtime_shared::debug::record_apply_phase(_phase, 0);
}

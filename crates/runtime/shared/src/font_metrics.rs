//! Font metrics for authors: a face's advance and line height, as the
//! backend's own text primitive lays it out.
//!
//! [`font_metrics`] answers a [`FontSpec`] with a signal that is `None`
//! until the backend answers, then holds a [`FontMetrics`]. A grid of
//! fixed-width cells (a terminal, a hex view) divides its width by
//! `advance` and its height by `line_height`.
//!
//! It is a signal, not a plain return, because the answer can come late or
//! change: a web font may still be loading, a `Typeface` registers on
//! first use, and under `idealyst dev --runtime-server` the app runs in a
//! sidecar that can't ask the client a synchronous question. The backend
//! calls [`fonts_changed`] when its fonts change (web `document.fonts`
//! `loadingdone`, a typeface registered), which asks again for every live
//! spec, and a backend that answers asynchronously calls
//! [`report_font_metrics`] with the answer.
//!
//! The backend seam is `TextOps::font_metrics`, reached through the host
//! `runtime_vocabulary::backend::install_env_services` installs here
//! ([`install_font_metrics_host`]).

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use crate::style::{FontFamily, FontStyle, FontWeight};

/// The font to measure: a family, a size in logical px, a weight and a
/// style.
///
/// ```ignore
/// let m = font_metrics(FontSpec {
///     family: FontFamily::Monospace,
///     size: 12.5,
///     ..FontSpec::default()
/// });
/// ```
#[derive(Clone, Debug, PartialEq)]
pub struct FontSpec {
    pub family: FontFamily,
    /// Logical px, as `font_size` takes it.
    pub size: f32,
    pub weight: FontWeight,
    pub style: FontStyle,
}

impl Default for FontSpec {
    /// The platform UI face (`system-ui`) at 16 px, normal weight and
    /// style.
    fn default() -> Self {
        FontSpec {
            family: FontFamily::System("system-ui".into()),
            size: 16.0,
            weight: FontWeight::Normal,
            style: FontStyle::Normal,
        }
    }
}

/// What the backend reports for a [`FontSpec`], in logical px.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub struct FontMetrics {
    /// Advance of one `M` (for a monospace face, every cell's width).
    pub advance: f32,
    /// The height a `text` in this font lays one line out at: the same
    /// number the text primitive uses, so rows line up with real text.
    pub line_height: f32,
    /// Distance from the baseline up to the face's ascender.
    pub ascent: f32,
    /// Distance from the baseline down to the face's descender, positive.
    pub descent: f32,
    /// Whether the resolved face is fixed-pitch.
    pub monospace: bool,
    /// The family the backend resolved to (for diagnostics and tests).
    pub resolved_family: String,
}

impl FontMetrics {
    /// Build an answer. Backends call this; `FontMetrics` is
    /// `non_exhaustive` so fields can be added without a break.
    pub fn new(
        advance: f32,
        line_height: f32,
        ascent: f32,
        descent: f32,
        monospace: bool,
        resolved_family: impl Into<String>,
    ) -> Self {
        FontMetrics {
            advance,
            line_height,
            ascent,
            descent,
            monospace,
            resolved_family: resolved_family.into(),
        }
    }
}

/// The backend seam: measure a spec. `None` when the backend is busy
/// (borrowed), which retries on the next microtask; `Some(None)` when the
/// backend has no answer now (it calls [`report_font_metrics`] or
/// [`fonts_changed`] when it does).
pub type FontMetricsHost = Rc<dyn Fn(&FontSpec) -> Option<Option<FontMetrics>>>;

struct Entry {
    key: u64,
    spec: FontSpec,
    signal: runtime_world::Signal<Option<FontMetrics>>,
}

#[derive(Default)]
struct State {
    entries: Vec<Entry>,
    host: Option<FontMetricsHost>,
    retry_pending: bool,
    /// Retries in a row that found the backend still busy.
    busy_retries: u32,
}

/// How many retries in a row may find the backend busy before giving up
/// until the next [`fonts_changed`] or host install. Bounds the loop when
/// microtasks run synchronously (a native thread with no scheduler
/// installed runs them inline, while the caller still holds the borrow).
const MAX_BUSY_RETRIES: u32 = 8;

runtime_tls::thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
    static NEXT_KEY: Cell<u64> = const { Cell::new(1) };
}

/// The metrics of `spec` as the backend's text primitive lays it out:
/// `None` until the backend answers, then updated whenever its fonts
/// change. The signal belongs to the calling scope and stops updating
/// when that scope is dropped.
///
/// ```ignore
/// let m = font_metrics(FontSpec { family: FontFamily::Monospace, size: 12.5, ..FontSpec::default() });
/// let grid = memo(move || {
///     let m = m.get()?;
///     let (w, h) = area.get();
///     Some(((w / m.advance).floor() as usize, (h / m.line_height).floor() as usize))
/// });
/// ```
pub fn font_metrics(spec: FontSpec) -> runtime_world::ReadSignal<Option<FontMetrics>> {
    // Seeded with the answer the backend has now, so the caller's first
    // read already holds it: no write during the caller's build.
    let answer = query(&spec);
    let busy = answer.is_none();
    let signal = runtime_world::signal(answer.flatten());
    let key = NEXT_KEY.with(|n| {
        let k = n.get();
        n.set(k + 1);
        k
    });
    runtime_world::on_scope_drop(move || {
        STATE.with(|s| s.borrow_mut().entries.retain(|e| e.key != key));
    });
    STATE.with(|s| s.borrow_mut().entries.push(Entry { key, spec, signal }));
    // After the push, so the retry finds this entry.
    if busy {
        schedule_retry();
    }
    signal.read_only()
}

/// The backend's fonts changed (a web font finished loading, a typeface
/// was registered, the system font scale moved): ask again for every live
/// spec and update the signals whose answer changed.
///
/// Part of the **backend-author surface** — see [`crate::backend`].
pub fn fonts_changed() {
    requery_all();
}

/// An answer for `spec` that arrived after the backend first returned
/// `Some(None)` (runtime-server's reply from the client). Updates every
/// live signal for that spec.
///
/// Part of the **backend-author surface** — see [`crate::backend`].
pub fn report_font_metrics(spec: &FontSpec, metrics: Option<FontMetrics>) {
    let targets: Vec<_> = STATE.with(|s| {
        s.borrow().entries.iter().filter(|e| &e.spec == spec).map(|e| e.signal).collect()
    });
    let mut wrote = false;
    for signal in targets {
        wrote |= write(signal, metrics.clone());
    }
    if wrote {
        crate::host::request_flush();
    }
}

/// The specs of every live [`font_metrics`] signal, oldest first, without
/// duplicates. runtime-server re-asks the client for these after it
/// reconnects.
pub fn live_font_specs() -> Vec<FontSpec> {
    STATE.with(|s| {
        let mut out: Vec<FontSpec> = Vec::new();
        for e in &s.borrow().entries {
            if !out.contains(&e.spec) {
                out.push(e.spec.clone());
            }
        }
        out
    })
}

/// Wire the backend. Called once per boot by
/// `runtime_vocabulary::install_env_services`; `None` detaches. Specs
/// asked for before the host was installed are answered now.
#[doc(hidden)]
pub fn install_font_metrics_host(host: Option<FontMetricsHost>) {
    STATE.with(|s| s.borrow_mut().host = host);
    requery_all();
}

/// Ask the host for `spec`. `None` = busy; `Some(None)` also when no host
/// is installed (the install answers it later).
fn query(spec: &FontSpec) -> Option<Option<FontMetrics>> {
    let host = STATE.with(|s| s.borrow().host.clone());
    match host {
        Some(host) => host(spec),
        None => Some(None),
    }
}

fn requery_all() {
    let entries: Vec<(FontSpec, runtime_world::Signal<Option<FontMetrics>>)> =
        STATE.with(|s| s.borrow().entries.iter().map(|e| (e.spec.clone(), e.signal)).collect());
    let mut wrote = false;
    let mut busy = false;
    for (spec, signal) in entries {
        match query(&spec) {
            Some(Some(m)) => wrote |= write(signal, Some(m)),
            // No answer now: keep what the signal holds until the backend
            // reports one.
            Some(None) => {}
            None => busy = true,
        }
    }
    if may_retry(busy) {
        schedule_retry();
    }
    if wrote {
        crate::host::request_flush();
    }
}

/// Set `signal` if it is still alive and the value differs; `true` when
/// it wrote.
fn write(
    signal: runtime_world::Signal<Option<FontMetrics>>,
    value: Option<FontMetrics>,
) -> bool {
    // A signal whose scope is gone panics on write; its entry is removed
    // on scope drop, so this only guards a drop racing a requery.
    if !signal.is_alive() {
        return false;
    }
    if signal.peek() == value {
        return false;
    }
    signal.set(value);
    true
}

/// The backend was busy: ask again once the current stack unwinds. One
/// retry in flight at a time.
fn schedule_retry() {
    let first = STATE.with(|s| !std::mem::replace(&mut s.borrow_mut().retry_pending, true));
    if !first {
        return;
    }
    crate::scheduling::schedule_microtask(|| {
        STATE.with(|s| s.borrow_mut().retry_pending = false);
        requery_all();
    });
}

/// Count a retry that found the backend busy; `false` once the bound is
/// reached.
fn may_retry(still_busy: bool) -> bool {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        if !still_busy {
            s.busy_retries = 0;
            return false;
        }
        s.busy_retries += 1;
        s.busy_retries <= MAX_BUSY_RETRIES
    })
}

#[doc(hidden)]
pub fn reset_for_tests() {
    STATE.with(|s| *s.borrow_mut() = State::default());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mono(size: f32) -> FontSpec {
        FontSpec { family: FontFamily::Monospace, size, ..FontSpec::default() }
    }

    fn answer(advance: f32) -> FontMetrics {
        FontMetrics::new(advance, advance * 2.0, advance, advance / 4.0, true, "Mono")
    }

    /// A host answering `size * scale` as the advance, counting its calls.
    fn host(scale: Rc<Cell<f32>>, calls: Rc<Cell<u32>>) -> FontMetricsHost {
        Rc::new(move |spec: &FontSpec| {
            calls.set(calls.get() + 1);
            Some(Some(answer(spec.size * scale.get())))
        })
    }

    #[test]
    fn starts_none_and_fills_when_the_host_is_installed() {
        reset_for_tests();
        let world = runtime_world::World::new();
        world.enter(|| {
            let m = font_metrics(mono(10.0));
            assert_eq!(m.peek(), None, "no host yet");
            install_font_metrics_host(Some(host(Rc::new(Cell::new(0.6)), Rc::new(Cell::new(0)))));
            world.flush();
            assert_eq!(m.peek().map(|m| m.advance), Some(6.0));
        });
        install_font_metrics_host(None);
    }

    #[test]
    fn a_host_installed_first_seeds_the_signal() {
        reset_for_tests();
        install_font_metrics_host(Some(host(Rc::new(Cell::new(0.5)), Rc::new(Cell::new(0)))));
        let world = runtime_world::World::new();
        world.enter(|| {
            let m = font_metrics(mono(12.0));
            assert_eq!(m.peek().map(|m| m.advance), Some(6.0), "answered at once");
        });
        install_font_metrics_host(None);
    }

    #[test]
    fn fonts_changed_asks_again_and_updates() {
        reset_for_tests();
        let scale = Rc::new(Cell::new(0.5));
        let calls = Rc::new(Cell::new(0));
        install_font_metrics_host(Some(host(scale.clone(), calls.clone())));
        let world = runtime_world::World::new();
        world.enter(|| {
            let m = font_metrics(mono(10.0));
            assert_eq!(m.peek().map(|m| m.advance), Some(5.0));
            scale.set(0.6);
            fonts_changed();
            world.flush();
            assert_eq!(m.peek().map(|m| m.advance), Some(6.0));
        });
        install_font_metrics_host(None);
    }

    #[test]
    fn a_late_report_fills_only_its_spec() {
        reset_for_tests();
        install_font_metrics_host(Some(Rc::new(|_: &FontSpec| Some(None))));
        let world = runtime_world::World::new();
        world.enter(|| {
            let a = font_metrics(mono(10.0));
            let b = font_metrics(mono(20.0));
            assert_eq!(live_font_specs(), vec![mono(10.0), mono(20.0)]);
            report_font_metrics(&mono(20.0), Some(answer(12.0)));
            world.flush();
            assert_eq!(a.peek(), None);
            assert_eq!(b.peek().map(|m| m.advance), Some(12.0));
        });
        install_font_metrics_host(None);
    }

    /// A signal belongs to its scope: once the scope drops, its spec is no
    /// longer asked for, and a fonts change doesn't write to it (a write to
    /// a dead kernel signal panics).
    #[test]
    fn dropped_with_its_scope() {
        reset_for_tests();
        let scale = Rc::new(Cell::new(0.5));
        let calls = Rc::new(Cell::new(0));
        install_font_metrics_host(Some(host(scale.clone(), calls.clone())));
        let world = runtime_world::World::new();
        world.enter(|| {
            let (_m, owned) = runtime_world::component_scope(|| font_metrics(mono(10.0)));
            assert_eq!(live_font_specs().len(), 1);
            drop(owned);
            assert!(live_font_specs().is_empty(), "the scope took its entry");
            let before = calls.get();
            scale.set(0.7);
            fonts_changed();
            assert_eq!(calls.get(), before, "nothing left to ask for");
        });
        install_font_metrics_host(None);
    }
}

//! The kernel bridge over wasm, host side.
//!
//! A remote bundle built with `--cfg idealyst_stream_guest` runs
//! runtime-world's BRIDGED engine: every graph operation of its kernel is a
//! wasm import from module `idealyst_kernel`, and the bundle exports
//! `idealyst_kernel_*` hooks for the host's proxies to call back. This module
//! serves those imports with `runtime_world::remote::Host` — the app's own
//! native graph — so a bundle's signals, effects, memos, scopes and context
//! live in the app's arena (see `runtime-world/src/bridge/mod.rs`).
//!
//! # Ids are namespaced per bundle
//!
//! A bundle numbers its values, effect bodies, cleanups, context values and
//! context keys itself (`u32` range). Several bundles share one graph, so
//! every id is widened on the way in to `bundle << 32 | local` and split on
//! the way out, which is how a proxy's callback finds its bundle — and why
//! two bundles' context keys can never collide.
//!
//! # Re-entrancy
//!
//! The host calls back into a bundle while that bundle is mid-call
//! constantly: a bundle creating an effect calls `effect_create`, and the
//! kernel runs the new effect's body — a call back into the same bundle —
//! before the import returns. wasmi permits that only through the import's
//! own `Caller`. So each import publishes its `Caller` on [`ACTIVE`] for its
//! duration, and a hook bound for a bundle with an import in flight calls
//! through that `Caller`; otherwise it borrows the bundle's `Store` directly
//! (the host flushing from its own code, outside any bundle call).

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use runtime_world::remote::{EffectClass, GuestHooks, Handle, Host, HostOps, Id, StageMode, WorldId};
use rustc_hash::FxHashMap;
use runtime_vocabulary::remote::host_fn::{HostFnDef, HostFnKind, HOST_FN_MODULE};
use wasmi::{AsContextMut, Caller, Engine, ExternType, Linker, Memory, Module, Store, TypedFunc, Val, ValType};

use crate::{LoadError, StopReason};

/// The host side as the kernel imports see it.
type H = Host<WasmGuest>;

const MODULE: &str = "idealyst_kernel";

/// Per-store data: which bundle this is, and its memory (for out-buffers).
pub struct KState {
    bundle: u32,
    memory: Option<Memory>,
    /// Set when the bundle is poisoned — the same flag `Inner` holds, so
    /// every import checks it with one read (see `kernel`).
    stopped: Rc<std::cell::Cell<bool>>,
    /// A sandboxed bundle's limits and live counts; `None` for the app's own
    /// bundles, which have none.
    guard: Option<Rc<Guard>>,
    /// Its linear-memory cap, as wasmi's limiter reads it (`Store::limiter`).
    limits: wasmi::StoreLimits,
}

// ---------------------------------------------------------------------------
// Sandboxed bundles
// ---------------------------------------------------------------------------

/// What a sandboxed bundle runs under on the engine side, and what it holds
/// in the app right now. Built by [`KernelBundle::load_sandboxed`] from the
/// loader's `Sandbox`.
pub struct SandboxGuard {
    /// Fuel for one outermost call into the bundle: refilled at each call
    /// from the app's own code, shared by calls nested inside it.
    pub fuel: u64,
    /// The most linear memory it may grow to, in bytes.
    pub memory_bytes: usize,
    /// The most nested wasm calls ([`wasmi::Config::set_max_recursion_depth`]).
    pub recursion_depth: usize,
    /// The most signals, memos, effects and context provisions it may hold
    /// in the app's graph.
    pub max_slots: usize,
    /// The largest reply or buffer it may hand the app, in bytes.
    pub max_reply_bytes: usize,
    /// The most async host calls it may have in flight.
    pub max_async_calls: usize,
    /// The app contexts its `inject` may read, by type path.
    pub contexts: runtime_vocabulary::remote::sandbox::ComponentSet,
    /// What its trees may build (the decoder's side).
    pub tree: Rc<runtime_vocabulary::remote::sandbox::TreeSandbox>,
}

/// A [`SandboxGuard`] and the live counts checked against it.
struct Guard {
    limits: SandboxGuard,
    /// Signals, effects and provisions it created that the app hasn't freed.
    slots: Cell<usize>,
    /// Async host calls whose app-side future hasn't finished.
    in_flight: Cell<usize>,
    /// Those calls' cancel flags, aborted when the bundle stops.
    tasks: RefCell<Vec<Weak<Abort>>>,
}

/// A bundle trap carrying why it stopped: raised by an import that refuses
/// a sandboxed bundle's request (a quota, an oversized buffer), and read
/// back by [`stop_reason`].
#[derive(Debug)]
struct Halt(StopReason);

impl std::fmt::Display for Halt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl wasmi::errors::HostError for Halt {}

fn halt(reason: StopReason) -> wasmi::Error {
    wasmi::Error::host(Halt(reason))
}

/// Why a trap stopped a bundle. Limits first: a bundle out of fuel or
/// stack is not asked for its panic message (that would run more of it).
fn stop_reason(e: wasmi::Error, c: &mut dyn GuestCall, hooks: Hooks) -> StopReason {
    if let Some(Halt(reason)) = e.downcast_ref::<Halt>() {
        return reason.clone();
    }
    match e.as_trap_code() {
        Some(wasmi::TrapCode::OutOfFuel) => StopReason::OutOfFuel,
        Some(wasmi::TrapCode::StackOverflow) => StopReason::Stack,
        Some(wasmi::TrapCode::GrowthOperationLimited) => StopReason::Memory,
        Some(_) => StopReason::Panic(with_panic(e, c, hooks)),
        // Not a trap of the bundle's own code: an import refused it (an
        // invalid kernel request, a bad buffer).
        None => StopReason::Fault(with_panic(e, c, hooks)),
    }
}

/// Give a sandboxed bundle's store its fuel for one outermost call. Every
/// entry from the app's own code starts here (through its `Store`); a call
/// back into a bundle made while one of its imports is in flight goes
/// through that import's `Caller` and spends the outer call's fuel, so a
/// bundle can neither save fuel up nor get more by calling the app.
fn refill(store: &mut Store<KState>) {
    if let Some(fuel) = store.data().guard.as_ref().map(|g| g.limits.fuel) {
        store.set_fuel(fuel).expect("a sandboxed bundle's engine meters fuel");
    }
}

/// Check a buffer a bundle hands the app against its sandbox's size limit.
fn check_len(data: &KState, len: usize) -> Result<(), wasmi::Error> {
    match &data.guard {
        Some(g) if len > g.limits.max_reply_bytes => Err(halt(StopReason::Fault(format!(
            "it handed the app {len} bytes at once, over its sandbox's {}-byte limit",
            g.limits.max_reply_bytes
        )))),
        _ => Ok(()),
    }
}

/// One more signal, effect or context provision a sandboxed bundle holds in
/// the app's graph, refused (the bundle stops) over its quota. The app's
/// arena holds a bundle's reactive state, so its memory limit doesn't bound
/// it. (A collecting scope holds only these: an empty one takes no entry.)
fn hold_slot(data: &KState) -> Result<(), wasmi::Error> {
    if let Some(g) = &data.guard {
        if g.slots.get() >= g.limits.max_slots {
            return Err(halt(StopReason::Quota("signals")));
        }
        g.slots.set(g.slots.get() + 1);
    }
    Ok(())
}

/// Give back a [`hold_slot`] whose request the app refused (nothing was
/// created).
fn unhold_slot(data: &KState) {
    if let Some(g) = &data.guard {
        g.slots.set(g.slots.get().saturating_sub(1));
    }
}

/// The app freed one of bundle `bundle`'s signals, effects or provisions.
fn release_slot(bundle: u32) {
    let guard = BUNDLES.try_with(|b| b.borrow().get(&bundle).and_then(Weak::upgrade)).ok().flatten().and_then(|i| i.guard.clone());
    if let Some(g) = guard {
        g.slots.set(g.slots.get().saturating_sub(1));
    }
}

/// An async host call's cancel flag (see [`Abortable`]).
#[derive(Default)]
struct Abort {
    aborted: Cell<bool>,
    waker: RefCell<Option<std::task::Waker>>,
}

impl Abort {
    fn abort(&self) {
        self.aborted.set(true);
        if let Some(w) = self.waker.borrow_mut().take() {
            w.wake();
        }
    }
}

/// An async host call's app-side future, cancelled when its sandboxed
/// bundle stops: it finishes at once with `None`, dropping the inner future
/// (a request, a timer) instead of running it to an end nobody can use.
struct Abortable {
    inner: std::pin::Pin<Box<dyn std::future::Future<Output = Vec<u8>>>>,
    abort: Rc<Abort>,
}

impl std::future::Future for Abortable {
    type Output = Option<Vec<u8>>;
    fn poll(mut self: std::pin::Pin<&mut Self>, cx: &mut std::task::Context<'_>) -> std::task::Poll<Option<Vec<u8>>> {
        if self.abort.aborted.get() {
            return std::task::Poll::Ready(None);
        }
        let polled = self.inner.as_mut().poll(cx);
        // Kept only while pending: the waker holds the task that holds this
        // future, a cycle that must not outlive the call.
        *self.abort.waker.borrow_mut() = polled.is_pending().then(|| cx.waker().clone());
        polled.map(Some)
    }
}

/// Counts an async call in flight until its future is done or dropped.
struct InFlight(Rc<Guard>);

impl Drop for InFlight {
    fn drop(&mut self) {
        self.0.in_flight.set(self.0.in_flight.get().saturating_sub(1));
    }
}

/// The element codec's exports (`runtime_vocabulary::remote::wasm`); only a
/// bundle that renders UI has them.
#[derive(Clone, Copy)]
struct UiHooks {
    panic_message: Option<TypedFunc<(), i64>>,
    alloc: TypedFunc<u32, u32>,
    invoke: TypedFunc<(u32, u32), i64>,
    release: TypedFunc<u32, ()>,
}

#[derive(Clone, Copy)]
struct Hooks {
    commit: TypedFunc<(i64, u32), u32>,
    drop_value: TypedFunc<i64, ()>,
    run_effect: TypedFunc<i64, ()>,
    drop_effect: TypedFunc<i64, ()>,
    run_cleanup: TypedFunc<i64, ()>,
    drop_cleanup: TypedFunc<i64, ()>,
    drop_context: TypedFunc<i64, ()>,
    /// Promotion (`runtime_world::remote::receive_signal`): optional, so a
    /// bundle built before it still loads (its signals just never promote).
    promote: Option<TypedFunc<i64, i64>>,
    promote_finish: Option<TypedFunc<i64, ()>>,
    ui: Option<UiHooks>,
}

struct Inner {
    id: u32,
    store: RefCell<Store<KState>>,
    instance: wasmi::Instance,
    hooks: Hooks,
    /// Set by the bundle's first trap, with why: the bundle is POISONED and
    /// never called again (see [`poison`]).
    poisoned: RefCell<Option<StopReason>>,
    /// Mirrors `poisoned.is_some()` for the imports' hot check.
    stopped: Rc<std::cell::Cell<bool>>,
    /// Told once, when the bundle is poisoned (`KernelBundle::on_stop`).
    on_poison: RefCell<Vec<Rc<dyn Fn(&StopReason)>>>,
    /// The sandbox's limits and counts; `None` for an unsandboxed bundle.
    guard: Option<Rc<Guard>>,
}

/// A trap ends a bundle. A Rust panic in wasm is `panic = "abort"`: the
/// trap unwinds the interpreter, but no destructor in the bundle runs, so a
/// `RefCell` it had borrowed stays borrowed and a table it was updating
/// stays half-updated. Calling it again would trip over that state — at
/// best another trap, at worst wrong answers. So the first trap POISONS
/// it: every later call answers `None` without entering the bundle (each
/// hook's caller already treats `None` as "bundle gone"), and the
/// `on_poison` listeners (the remote loader) replace its components with
/// the panic message. The app keeps running.
///
/// The same abort leaves the kernel frames the bundle opened in the APP
/// (an entered world, `untrack`, a collecting scope) open, so every entry
/// into a bundle marks them first and a trap unwinds back to the mark
/// (`runtime_world::remote::unwind_bundle_frames`) before poisoning.
///
/// A sandboxed bundle's async host calls are cancelled here too: their
/// app-side futures are dropped rather than run to an end whose result
/// has nowhere to go.
fn poison(inner: &Inner, reason: StopReason) {
    if inner.poisoned.borrow().is_some() {
        return;
    }
    eprintln!("[remote] bundle {} was stopped: {reason}", inner.id);
    *inner.poisoned.borrow_mut() = Some(reason.clone());
    inner.stopped.set(true);
    if let Some(g) = &inner.guard {
        let tasks = std::mem::take(&mut *g.tasks.borrow_mut());
        for task in tasks.iter().filter_map(Weak::upgrade) {
            task.abort();
        }
    }
    // Listeners run outside the borrow: they may register more.
    let listeners = inner.on_poison.borrow().clone();
    for f in listeners {
        f(&reason);
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        let _ = BUNDLES.try_with(|b| b.borrow_mut().remove(&self.id));
    }
}

thread_local! {
    /// Live bundles by id — how a namespaced id's callback finds its bundle.
    static BUNDLES: RefCell<FxHashMap<u32, Weak<Inner>>> = RefCell::new(FxHashMap::default());
    static NEXT_BUNDLE: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    /// Imports in flight, innermost last: `(bundle, *mut Caller<KState>)`.
    /// The pointer is valid exactly while its import runs (it is pushed and
    /// popped around the import's body, see [`with_active`]).
    static ACTIVE: RefCell<Vec<(u32, *mut ())>> = const { RefCell::new(Vec::new()) };
}

fn ns(bundle: u32, local: i64) -> Id {
    assert!(
        (0..=u32::MAX as i64).contains(&local),
        "kernel bridge: bundle {bundle} sent id {local}, outside its u32 id space"
    );
    ((bundle as u64) << 32) | local as u64
}

fn split(id: Id) -> (u32, i64) {
    ((id >> 32) as u32, (id & 0xffff_ffff) as i64)
}

fn opt(v: Option<Id>) -> i64 {
    v.map_or(-1, |id| split(id).1)
}

/// Run an import's body with its `Caller` published for re-entrant hooks.
fn with_active<R>(caller: &mut Caller<'_, KState>, f: impl FnOnce() -> R) -> R {
    let bundle = caller.data().bundle;
    let ptr = caller as *mut Caller<'_, KState> as *mut ();
    ACTIVE.with(|a| a.borrow_mut().push((bundle, ptr)));
    struct Pop;
    impl Drop for Pop {
        fn drop(&mut self) {
            let _ = ACTIVE.try_with(|a| a.borrow_mut().pop());
        }
    }
    let _pop = Pop;
    f()
}

/// One call into a bundle, over either context. A trait object because
/// `TypedFunc::call` is generic over the context type and the two paths
/// (`Caller` / `Store`) are different types.
trait GuestCall {
    fn call_i64(&mut self, f: TypedFunc<i64, ()>, arg: i64) -> Result<(), wasmi::Error>;
    fn commit(&mut self, f: TypedFunc<(i64, u32), u32>, value: i64, forced: u32) -> Result<u32, wasmi::Error>;
    /// Call the bundle's promote export; its packed reply, copied out.
    fn promote(&mut self, f: TypedFunc<i64, i64>, value: i64) -> Result<Option<Vec<u8>>, wasmi::Error>;
    /// Run element callback `cb` on `args`; its reply.
    fn ui_invoke(&mut self, ui: UiHooks, cb: u32, args: &[u8]) -> Result<Vec<u8>, wasmi::Error>;
    fn ui_release(&mut self, ui: UiHooks, cb: u32) -> Result<(), wasmi::Error>;
    /// The bundle's last panic message (after a trap).
    fn last_panic(&mut self, ui: UiHooks) -> Option<String>;
    /// Run mount export `export` of `instance` on `args`; its reply.
    /// `Ok(None)` when the bundle has no such export.
    fn mount(&mut self, instance: wasmi::Instance, ui: UiHooks, export: &str, args: &[u8])
        -> Result<Option<Vec<u8>>, wasmi::Error>;
}

impl<C: AsContextMut<Data = KState>> GuestCall for C {
    fn call_i64(&mut self, f: TypedFunc<i64, ()>, arg: i64) -> Result<(), wasmi::Error> {
        f.call(&mut *self, arg)
    }
    fn commit(&mut self, f: TypedFunc<(i64, u32), u32>, value: i64, forced: u32) -> Result<u32, wasmi::Error> {
        f.call(&mut *self, (value, forced))
    }
    fn promote(&mut self, f: TypedFunc<i64, i64>, value: i64) -> Result<Option<Vec<u8>>, wasmi::Error> {
        let packed = f.call(&mut *self, value)?;
        if packed < 0 {
            return Ok(None);
        }
        let memory = self.as_context().data().memory.expect("kernel bridge: bundle exports no memory");
        Ok(Some(read_packed(&*self, memory, packed)?))
    }
    fn ui_invoke(&mut self, ui: UiHooks, cb: u32, args: &[u8]) -> Result<Vec<u8>, wasmi::Error> {
        let memory = self.as_context().data().memory.expect("kernel bridge: bundle exports no memory");
        let ptr = ui.alloc.call(&mut *self, args.len() as u32)?;
        memory
            .write(&mut *self, ptr as usize, args)
            .map_err(|_| wasmi::Error::new(format!("remote codec: argument buffer {ptr} out of bounds")))?;
        let packed = ui.invoke.call(&mut *self, (cb, args.len() as u32))?;
        read_packed(&*self, memory, packed)
    }
    fn mount(&mut self, instance: wasmi::Instance, ui: UiHooks, export: &str, args: &[u8])
        -> Result<Option<Vec<u8>>, wasmi::Error>
    {
        let Ok(mount) = instance.get_typed_func::<(u32, u32), i64>(&*self, export) else { return Ok(None) };
        let memory = self.as_context().data().memory.expect("kernel bridge: bundle exports no memory");
        let ptr = ui.alloc.call(&mut *self, args.len() as u32)?;
        memory
            .write(&mut *self, ptr as usize, args)
            .map_err(|_| wasmi::Error::new(format!("remote component: argument buffer {ptr} out of bounds")))?;
        let packed = mount.call(&mut *self, (ptr, args.len() as u32))?;
        read_packed(&*self, memory, packed).map(Some)
    }
    fn ui_release(&mut self, ui: UiHooks, cb: u32) -> Result<(), wasmi::Error> {
        ui.release.call(&mut *self, cb)
    }
    fn last_panic(&mut self, ui: UiHooks) -> Option<String> {
        panic_message(self, ui)
    }
}

/// Copy a `ptr << 32 | len` result out of the bundle's memory.
/// `Err` (the bundle is stopped) when the bundle's pointer is out of bounds.
fn read_packed(ctx: impl wasmi::AsContext<Data = KState>, memory: Memory, packed: i64) -> Result<Vec<u8>, wasmi::Error> {
    let (ptr, len) = ((packed >> 32) as u32 as usize, packed as u32 as usize);
    check_len(ctx.as_context().data(), len)?;
    let mut out = vec![0u8; len];
    memory
        .read(&ctx, ptr, &mut out)
        .map_err(|_| wasmi::Error::new(format!("remote codec: reply buffer {ptr}+{len} out of bounds")))?;
    Ok(out)
}

/// Route one hook to bundle `bundle`: through its in-flight import's
/// `Caller` if it has one, else through its `Store`. `None` when the bundle
/// is gone (its proxies outlived it), the thread is tearing down, or the
/// bundle is POISONED — by an earlier trap, or by trapping in this very
/// call (see [`poison`]).
fn route<R>(bundle: u32, f: impl FnOnce(&mut dyn GuestCall, Hooks) -> Result<R, wasmi::Error>) -> Option<R> {
    let inner = BUNDLES.try_with(|b| b.borrow().get(&bundle).and_then(Weak::upgrade)).ok().flatten()?;
    if inner.poisoned.borrow().is_some() {
        return None;
    }
    let active = ACTIVE.try_with(|a| a.borrow().iter().rev().find(|(b, _)| *b == bundle).map(|(_, p)| *p)).ok().flatten();
    // A trap skips the bundle's end calls for every kernel frame it opened
    // during this call; they are closed from here (see `poison`).
    let mark = runtime_world::remote::bundle_frames_mark();
    let result = match active {
        Some(ptr) => {
            // SAFETY: `ptr` was published by `with_active` from a live
            // `&mut Caller` whose import is still on the stack (it is popped
            // when that import's body returns), and that import is suspended
            // inside the host call that led here, so nothing else is using
            // the `Caller` for the duration of this call.
            let caller = unsafe { &mut *(ptr as *mut Caller<'static, KState>) };
            f(caller, inner.hooks).map_err(|e| stop_reason(e, caller, inner.hooks))
        }
        None => {
            let mut store = inner.store.try_borrow_mut().unwrap_or_else(|_| {
                panic!(
                    "kernel bridge: bundle {bundle}'s store is busy with no import in flight — a \
                     host→bundle call re-entered the bundle without going through an import"
                )
            });
            // An outermost entry: a sandboxed bundle gets its fuel for it.
            refill(&mut store);
            f(&mut *store, inner.hooks).map_err(|e| stop_reason(e, &mut *store, inner.hooks))
        }
    };
    match result {
        Ok(r) => Some(r),
        Err(reason) => {
            runtime_world::remote::unwind_bundle_frames(mark);
            poison(&inner, reason);
            None
        }
    }
}

/// A trap, described with the bundle's own panic message when it kept one.
fn with_panic(e: wasmi::Error, c: &mut dyn GuestCall, hooks: Hooks) -> String {
    match hooks.ui.and_then(|ui| c.last_panic(ui)) {
        Some(msg) => format!("{msg} [{e}]"),
        None => e.to_string(),
    }
}

/// The hooks, as `runtime_world::remote::GuestHooks` sees them.
pub struct WasmGuest;

impl GuestHooks for WasmGuest {
    fn commit(value: Id, forced: bool) -> bool {
        let (bundle, local) = split(value);
        route(bundle, |c, h| c.commit(h.commit, local, forced as u32)).is_some_and(|r| r != 0)
    }
    fn drop_value(value: Id) {
        let (bundle, local) = split(value);
        release_slot(bundle);
        route(bundle, |c, h| c.call_i64(h.drop_value, local));
    }
    fn run_effect(effect: Id) {
        let (bundle, local) = split(effect);
        route(bundle, |c, h| c.call_i64(h.run_effect, local));
    }
    fn drop_effect(effect: Id) {
        let (bundle, local) = split(effect);
        release_slot(bundle);
        route(bundle, |c, h| c.call_i64(h.drop_effect, local));
    }
    fn run_cleanup(cleanup: Id) {
        let (bundle, local) = split(cleanup);
        route(bundle, |c, h| c.call_i64(h.run_cleanup, local));
    }
    fn drop_cleanup(cleanup: Id) {
        let (bundle, local) = split(cleanup);
        route(bundle, |c, h| c.call_i64(h.drop_cleanup, local));
    }
    fn drop_context(ctx: Id) {
        let (bundle, local) = split(ctx);
        release_slot(bundle);
        route(bundle, |c, h| c.call_i64(h.drop_context, local));
    }
    fn promote(value: Id, committed: &mut Vec<u8>, staged: &mut Vec<u8>) -> Option<bool> {
        let (bundle, local) = split(value);
        let reply = route(bundle, |c, h| match h.promote {
            Some(f) => c.promote(f, local),
            None => Ok(None),
        })??;
        let Some((flag, c, s)) = parse_promotion(&reply) else {
            stop(bundle, StopReason::Fault(format!("kernel bridge: a malformed promotion reply ({} bytes)", reply.len())));
            return None;
        };
        committed.extend_from_slice(c);
        staged.extend_from_slice(s);
        Some(flag != 0)
    }
    fn promote_finish(value: Id) {
        let (bundle, local) = split(value);
        route(bundle, |c, h| match h.promote_finish {
            Some(f) => c.call_i64(f, local),
            None => Ok(()),
        });
    }
}

/// A promotion reply, `[has_staged: u8][committed_len: u32 le][committed]
/// [staged]`: `None` when it is malformed (the bundle is then stopped).
fn parse_promotion(reply: &[u8]) -> Option<(u8, &[u8], &[u8])> {
    let (&flag, rest) = reply.split_first()?;
    let len = u32::from_le_bytes(rest.get(..4)?.try_into().ok()?) as usize;
    let body = rest.get(4..)?;
    Some((flag, body.get(..len)?, body.get(len..)?))
}

// ---------------------------------------------------------------------------
// The imports
// ---------------------------------------------------------------------------

/// An import's outcome: `Err` traps the bundle that called it (see
/// [`poison`]) — for a request the app refused (`runtime_world::remote::
/// take_fault`) or bytes it could not read.
type Imported<T> = Result<T, wasmi::Error>;

fn refused(msg: impl Into<String>) -> wasmi::Error {
    wasmi::Error::new(msg.into())
}

fn memory(caller: &Caller<'_, KState>) -> Imported<Memory> {
    caller.data().memory.ok_or_else(|| refused("kernel bridge: bundle exports no memory"))
}

fn write_u32s(caller: &mut Caller<'_, KState>, ptr: u32, vals: &[u32]) -> Imported<()> {
    let bytes: Vec<u8> = vals.iter().flat_map(|v| v.to_le_bytes()).collect();
    write_bytes(caller, ptr, &bytes)
}

fn read_bytes(caller: &Caller<'_, KState>, ptr: u32, len: u32) -> Imported<Vec<u8>> {
    check_len(caller.data(), len as usize)?;
    let mut buf = vec![0u8; len as usize];
    memory(caller)?
        .read(caller, ptr as usize, &mut buf)
        .map_err(|_| refused(format!("kernel bridge: bundle buffer {ptr}+{len} is out of bounds")))?;
    Ok(buf)
}

fn write_bytes(caller: &mut Caller<'_, KState>, ptr: u32, bytes: &[u8]) -> Imported<()> {
    memory(caller)?
        .write(&mut *caller, ptr as usize, bytes)
        .map_err(|_| refused(format!("kernel bridge: bundle out-buffer {ptr}+{} is out of bounds", bytes.len())))
}

fn opt_world(world: i64) -> Option<WorldId> {
    (world >= 0).then_some(world as WorldId)
}

/// One of the bundle's ids, namespaced by bundle.
fn ns_checked(bundle: u32, local: i64) -> Imported<Id> {
    if !(0..=u32::MAX as i64).contains(&local) {
        return Err(refused(format!("kernel bridge: bundle {bundle} sent id {local}, outside its u32 id space")));
    }
    Ok(ns(bundle, local))
}

/// The trap for an import made by, or ending in, a stopped bundle.
fn stopped_trap(bundle: u32) -> wasmi::Error {
    refused(format!("kernel bridge: bundle {bundle} was stopped"))
}

/// Run an import's body as [`with_active`] does; a fault it raised in the
/// app's kernel (an invalid request) traps the bundle instead of being
/// answered.
///
/// A STOPPED bundle's imports are refused, and an import during which the
/// bundle was stopped (a call back into it, made from this import, trapped)
/// traps on return: the bundle's outer frame would otherwise resume and keep
/// driving the app's graph after its panic.
fn kernel<R>(caller: &mut Caller<'_, KState>, f: impl FnOnce() -> R) -> Imported<R> {
    let (bundle, stopped) = (caller.data().bundle, caller.data().stopped.clone());
    if stopped.get() {
        return Err(stopped_trap(bundle));
    }
    let r = with_active(caller, f);
    if let Some(msg) = runtime_world::remote::take_fault() {
        return Err(refused(msg));
    }
    if stopped.get() {
        return Err(stopped_trap(bundle));
    }
    Ok(r)
}

macro_rules! import {
    ($linker:ident, $name:literal, |$caller:ident $(, $arg:ident : $ty:ty)*| -> $ret:ty $body:block) => {
        $linker
            .func_wrap(MODULE, $name, |mut $caller: Caller<'_, KState> $(, $arg: $ty)*| -> Imported<$ret> {
                kernel(&mut $caller, || $body)
            })
            .unwrap_or_else(|e| panic!("define {}: {e}", $name));
    };
    ($linker:ident, $name:literal, |$caller:ident $(, $arg:ident : $ty:ty)*| $body:block) => {
        import!($linker, $name, |$caller $(, $arg: $ty)*| -> () $body);
    };
}

/// Define every `idealyst_kernel` import on `linker`.
pub fn define_imports(linker: &mut Linker<KState>) {
    import!(linker, "world_new", |c| -> u32 { H::world_new() });
    import!(linker, "world_drop", |c, w: u32| { H::world_drop(w) });
    import!(linker, "world_flush", |c, w: u32| { H::world_flush(w) });
    import!(linker, "world_is_flushing", |c, w: u32| -> u32 { H::world_is_flushing(w) as u32 });
    linker
        .func_wrap(MODULE, "world_provide", |mut c: Caller<'_, KState>, w: u32, key: i64, ctx: i64| -> Imported<()> {
            let b = c.data().bundle;
            let (key, ctx) = (ns_checked(b, key)?, ns_checked(b, ctx)?);
            hold_slot(c.data())?;
            kernel(&mut c, || H::world_provide(w, key, ctx)).inspect_err(|_| unhold_slot(c.data()))
        })
        .expect("define world_provide");
    linker
        .func_wrap(MODULE, "world_inject", |mut c: Caller<'_, KState>, w: u32, key: i64| -> Imported<i64> {
            let key = ns_checked(c.data().bundle, key)?;
            kernel(&mut c, || opt(H::world_inject(w, key)))
        })
        .expect("define world_inject");
    import!(linker, "enter_push", |c, w: u32| { H::enter_push(w) });
    import!(linker, "enter_pop", |c| { H::enter_pop() });

    import!(linker, "is_flushing", |c| -> u32 { H::is_flushing() as u32 });
    import!(linker, "is_entered", |c| -> u32 { H::is_entered() as u32 });
    import!(linker, "in_effect", |c| -> u32 { H::in_effect() as u32 });
    import!(linker, "effect_depth", |c| -> u32 { H::effect_depth() });
    linker
        .func_wrap(MODULE, "current_effect", |mut c: Caller<'_, KState>, out: u32| -> Imported<u32> {
            match kernel(&mut c, H::current_effect)? {
                Some((w, s, g)) => {
                    write_u32s(&mut c, out, &[w, s, g])?;
                    Ok(1)
                }
                None => Ok(0),
            }
        })
        .expect("define current_effect");
    import!(linker, "in_collector", |c| -> u32 { H::in_collector() as u32 });

    // A bundle calling a method on a handle the app holds for it (a `ref`;
    // see runtime_vocabulary::remote::handles). The reply goes into the
    // bundle's argument buffer, like a sync host function's.
    linker
        .func_wrap("idealyst_ui", "handle_call", |mut c: Caller<'_, KState>, id: u32, ptr: u32, len: u32| -> Imported<i64> {
            let args = read_bytes(&c, ptr, len)?;
            let caller = c.data().bundle as u64;
            let reply =
                kernel(&mut c, || runtime_vocabulary::remote::handles::handle_call(caller, id, &args))?.map_err(refused)?;
            let alloc = c
                .get_export("idealyst_ui_alloc")
                .and_then(|e| e.into_func())
                .ok_or_else(|| refused("handle_call: the bundle exports no idealyst_ui_alloc"))?
                .typed::<u32, u32>(&c)?;
            let out = alloc.call(&mut c, reply.len() as u32)?;
            write_bytes(&mut c, out, &reply)?;
            Ok(reply.len() as i64)
        })
        .expect("define handle_call");

    linker
        .func_wrap(MODULE, "signal_create", |mut c: Caller<'_, KState>, world: i64, value: i64, out: u32| -> Imported<()> {
            let value = ns_checked(c.data().bundle, value)?;
            hold_slot(c.data())?;
            let ((w, s, g), collected) =
                kernel(&mut c, || H::signal_create(opt_world(world), value)).inspect_err(|_| unhold_slot(c.data()))?;
            write_u32s(&mut c, out, &[w, s, g, collected as u32])
        })
        .expect("define signal_create");
    import!(linker, "signal_check", |c, w: u32, s: u32, g: u32| -> u32 { H::signal_check((w, s, g)) as u32 });
    import!(linker, "signal_read_check", |c, w: u32, s: u32, g: u32, track: u32| -> i32 {
        match H::signal_read_check((w, s, g), track != 0) {
            None => -1,
            Some(sub) => sub as i32,
        }
    });
    import!(linker, "signal_enqueue", |c, w: u32, s: u32, g: u32, force: u32| { H::signal_enqueue((w, s, g), force != 0) });
    import!(linker, "signal_touch", |c, w: u32, s: u32, g: u32| { H::signal_touch((w, s, g)) });
    import!(linker, "signal_is_alive", |c, w: u32, s: u32, g: u32| -> u32 { H::signal_is_alive((w, s, g)) as u32 });
    import!(linker, "signal_subscriber_count", |c, w: u32, s: u32, g: u32| -> u32 {
        H::signal_subscriber_count((w, s, g))
    });

    linker
        .func_wrap(MODULE, "effect_create", |mut c: Caller<'_, KState>, world: i64, class: u32, effect: i64, out: u32| -> Imported<()> {
            let effect = ns_checked(c.data().bundle, effect)?;
            let class = if class == 0 { EffectClass::Derivation } else { EffectClass::Reaction };
            hold_slot(c.data())?;
            let (w, s, g): Handle =
                kernel(&mut c, || H::effect_create(opt_world(world), class, effect)).inspect_err(|_| unhold_slot(c.data()))?;
            write_u32s(&mut c, out, &[w, s, g])
        })
        .expect("define effect_create");
    import!(linker, "effect_is_alive", |c, w: u32, s: u32, g: u32| -> u32 { H::effect_is_alive((w, s, g)) as u32 });
    linker
        .func_wrap(MODULE, "on_cleanup", |mut c: Caller<'_, KState>, cleanup: i64| -> Imported<()> {
            let cleanup = ns_checked(c.data().bundle, cleanup)?;
            kernel(&mut c, || H::on_cleanup(cleanup))
        })
        .expect("define on_cleanup");

    import!(linker, "untrack_push", |c| { H::untrack_push() });
    import!(linker, "untrack_pop", |c| { H::untrack_pop() });
    import!(linker, "unscoped_begin", |c| { H::unscoped_begin() });
    import!(linker, "unscoped_end", |c| { H::unscoped_end() });
    import!(linker, "unanchored_begin", |c| { H::unanchored_begin() });
    import!(linker, "unanchored_end", |c| { H::unanchored_end() });

    import!(linker, "collect_begin", |c| { H::collect_begin() });
    import!(linker, "collect_end", |c| -> u32 { H::collect_end() });
    import!(linker, "collect_abort", |c| { H::collect_abort() });
    import!(linker, "scope_merge", |c, into: u32, other: u32| { H::scope_merge(into, other) });
    import!(linker, "scope_len", |c, scope: u32| -> u32 { H::scope_len(scope) });
    import!(linker, "scope_drop", |c, scope: u32| { H::scope_drop(scope) });

    linker
        .func_wrap(MODULE, "ctx_provide", |mut c: Caller<'_, KState>, key: i64, ctx: i64| -> Imported<()> {
            let b = c.data().bundle;
            let (key, ctx) = (ns_checked(b, key)?, ns_checked(b, ctx)?);
            hold_slot(c.data())?;
            kernel(&mut c, || H::ctx_provide(key, ctx)).inspect_err(|_| unhold_slot(c.data()))
        })
        .expect("define ctx_provide");
    linker
        .func_wrap(MODULE, "ctx_inject", |mut c: Caller<'_, KState>, key: i64| -> Imported<i64> {
            let key = ns_checked(c.data().bundle, key)?;
            kernel(&mut c, || opt(H::ctx_inject(key)))
        })
        .expect("define ctx_inject");
    import!(linker, "ctx_frame_save", |c, tree: u32| -> u32 { H::ctx_frame_save(tree != 0) });
    import!(linker, "ctx_frame_restore", |c, id: u32| { H::ctx_frame_restore(id) });
    import!(linker, "ctx_frame_release", |c, id: u32| { H::ctx_frame_release(id) });

    // Host-owned values: a fetch writes into the bundle's buffer when it
    // fits and always returns the full length (the bundle grows and asks
    // again); `-1` = nothing.
    linker
        .func_wrap(
            MODULE,
            "value_fetch",
            |mut c: Caller<'_, KState>, w: u32, s: u32, g: u32, staged: u32, out: u32, cap: u32| -> Imported<i64> {
                let mut buf = Vec::new();
                if !kernel(&mut c, || H::value_fetch((w, s, g), staged != 0, &mut buf))? {
                    return Ok(-1);
                }
                if buf.len() <= cap as usize {
                    write_bytes(&mut c, out, &buf)?;
                }
                Ok(buf.len() as i64)
            },
        )
        .expect("define value_fetch");
    linker
        .func_wrap(
            MODULE,
            "value_stage",
            |mut c: Caller<'_, KState>, w: u32, s: u32, g: u32, ptr: u32, len: u32, mode: u32| -> Imported<()> {
                let bytes = read_bytes(&c, ptr, len)?;
                let mode = match mode {
                    0 => StageMode::Set,
                    1 => StageMode::SetAlways,
                    _ => StageMode::Untracked,
                };
                kernel(&mut c, || H::value_stage((w, s, g), &bytes, mode))
            },
        )
        .expect("define value_stage");
    linker
        .func_wrap(
            MODULE,
            "ctx_fetch",
            |mut c: Caller<'_, KState>, name: u32, name_len: u32, out: u32, cap: u32| -> Imported<i64> {
                let name = String::from_utf8(read_bytes(&c, name, name_len)?)
                    .map_err(|_| refused("kernel bridge: a bundle's context name is not UTF-8"))?;
                // A sandboxed bundle reads only the contexts its sandbox
                // lists; any other `inject` finds nothing, as for context
                // the app never offered.
                if c.data().guard.as_ref().is_some_and(|g| !g.limits.contexts.contains(&name)) {
                    return Ok(-1);
                }
                let mut buf = Vec::new();
                if !kernel(&mut c, || H::ctx_fetch(&name, &mut buf))? {
                    return Ok(-1);
                }
                if buf.len() <= cap as usize {
                    write_bytes(&mut c, out, &buf)?;
                }
                Ok(buf.len() as i64)
            },
        )
        .expect("define ctx_fetch");
}

// ---------------------------------------------------------------------------
// A loaded bundle
// ---------------------------------------------------------------------------

/// Implementations of one point under one name, after the first (`point
/// \`name\``): which one a mount by that name meant can't be told, so a
/// bundle with any is refused.
fn duplicate_implementations(points: &[PointExport]) -> Vec<String> {
    let mut seen = std::collections::BTreeSet::new();
    points
        .iter()
        .filter(|p| !seen.insert((p.point.as_str(), p.name.as_str())))
        .map(|p| format!("{} `{}`", p.point, p.name))
        .collect()
}

/// What a remote component's mount export is named after:
/// `__idealyst_remote_<module_path>::<Name>`.
pub const REMOTE_EXPORT_PREFIX: &str = "__idealyst_remote_";

use runtime_vocabulary::remote::point::{POINT_INFO_PREFIX, POINT_MOUNT_PREFIX};

/// A bundle whose kernel runs on this app's graph.
pub struct KernelBundle {
    inner: Rc<Inner>,
    /// The remote components it exports (`module_path::Name`).
    components: Vec<String>,
    /// The plugin-point implementations it exports, as each described
    /// itself at load.
    points: Vec<PointExport>,
}

/// One plugin-point implementation a bundle exports
/// (`#[implements]`): what its description export answered at load, and
/// its mount export.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PointExport {
    /// The point's path (`module_path::Name`).
    pub point: String,
    /// The implementation's name, the bundle's own.
    pub name: String,
    /// `(name, shape)` per parameter, in order, as the bundle was compiled
    /// against the point.
    pub params: Vec<(String, String)>,
    /// Its mount export's full name.
    pub export: String,
}

impl KernelBundle {
    /// Instantiate `wasm`, which must import only `idealyst_kernel` and
    /// export the `idealyst_kernel_*` hooks. A bundle that calls any
    /// `#[host_fn]` needs [`load_with`](Self::load_with).
    pub fn load(engine: &Engine, wasm: &[u8]) -> Result<KernelBundle, LoadError> {
        Self::load_with(engine, wasm, &[])
    }

    /// [`load`](Self::load), letting the bundle call `host_fns` — the app's
    /// allowlist (`my_sdk::take_photo::export()`, …). Checked before the
    /// bundle runs: a bundle that calls a host function not in the list is
    /// refused with [`LoadError::MissingHostFunctions`], one whose
    /// signature changed since the app was built with
    /// [`LoadError::IncompatibleHostFunctions`].
    pub fn load_with(engine: &Engine, wasm: &[u8], host_fns: &[HostFnDef]) -> Result<KernelBundle, LoadError> {
        Self::load_inner(engine, wasm, host_fns, None)
    }

    /// [`load_with`](Self::load_with), sandboxed: on an engine of its own
    /// that meters fuel and caps recursion, with its linear memory capped,
    /// and every call into it, reply from it and request it makes held to
    /// `guard`. Over a limit it is stopped with the matching [`StopReason`].
    ///
    /// The metered engine is its own, never shared with unsandboxed
    /// bundles: wasmi turns fuel on per `Engine`, and metering slows every
    /// instruction, so the app's own bundles keep an engine without it.
    pub fn load_sandboxed(wasm: &[u8], host_fns: &[HostFnDef], guard: SandboxGuard) -> Result<KernelBundle, LoadError> {
        let mut config = wasmi::Config::default();
        config
            .compilation_mode(wasmi::CompilationMode::LazyTranslation)
            .consume_fuel(true)
            .set_max_recursion_depth(guard.recursion_depth);
        let engine = Engine::new(&config);
        let guard = Rc::new(Guard { limits: guard, slots: Cell::new(0), in_flight: Cell::new(0), tasks: RefCell::new(Vec::new()) });
        Self::load_inner(&engine, wasm, host_fns, Some(guard))
    }

    fn load_inner(engine: &Engine, wasm: &[u8], host_fns: &[HostFnDef], guard: Option<Rc<Guard>>) -> Result<KernelBundle, LoadError> {
        // From here on a bundle's invalid kernel request stops that bundle
        // instead of panicking the app (`kernel`).
        runtime_world::remote::trap_faults();
        let module = Module::new(engine, wasm)?;
        let components = module
            .exports()
            .filter_map(|e| e.name().strip_prefix(REMOTE_EXPORT_PREFIX).map(str::to_string))
            .collect();
        let bundle = NEXT_BUNDLE.with(|n| {
            let id = n.get().checked_add(1).expect("kernel bridge: bundle ids exhausted");
            n.set(id);
            id
        });
        let stopped = Rc::new(std::cell::Cell::new(false));
        // A grow past the cap traps (`GrowthOperationLimited`, read as
        // `StopReason::Memory`) rather than answering -1: a Rust bundle
        // answers a failed grow by aborting, which would read as a panic.
        let limits = match &guard {
            Some(g) => wasmi::StoreLimitsBuilder::new().memory_size(g.limits.memory_bytes).trap_on_grow_failure(true).build(),
            None => wasmi::StoreLimits::default(),
        };
        let mut store = Store::new(engine, KState { bundle, memory: None, stopped: stopped.clone(), guard: guard.clone(), limits });
        if guard.is_some() {
            store.limiter(|k| &mut k.limits);
        }
        let mut linker = Linker::new(engine);
        define_imports(&mut linker);
        link_host_fns(&module, host_fns, &mut linker)?;
        // A start function is bundle code too: it runs on the first fuel.
        refill(&mut store);
        let instance = linker.instantiate_and_start(&mut store, &module)?;
        // Required here, so every later `memory.expect` is an invariant,
        // not a bundle-controlled panic.
        let memory = instance
            .get_memory(&store, "memory")
            .ok_or_else(|| LoadError::Wasm(wasmi::Error::new("the bundle exports no memory")))?;
        store.data_mut().memory = Some(memory);
        let hooks = Hooks {
            commit: instance.get_typed_func(&store, "idealyst_kernel_commit")?,
            drop_value: instance.get_typed_func(&store, "idealyst_kernel_drop_value")?,
            run_effect: instance.get_typed_func(&store, "idealyst_kernel_run_effect")?,
            drop_effect: instance.get_typed_func(&store, "idealyst_kernel_drop_effect")?,
            run_cleanup: instance.get_typed_func(&store, "idealyst_kernel_run_cleanup")?,
            drop_cleanup: instance.get_typed_func(&store, "idealyst_kernel_drop_cleanup")?,
            drop_context: instance.get_typed_func(&store, "idealyst_kernel_drop_context")?,
            promote: instance.get_typed_func(&store, "idealyst_kernel_promote").ok(),
            promote_finish: instance.get_typed_func(&store, "idealyst_kernel_promote_finish").ok(),
            ui: match (
                instance.get_typed_func(&store, "idealyst_ui_alloc"),
                instance.get_typed_func(&store, "idealyst_ui_invoke"),
                instance.get_typed_func(&store, "idealyst_ui_release"),
            ) {
                (Ok(alloc), Ok(invoke), Ok(release)) => Some(UiHooks {
                    panic_message: instance.get_typed_func(&store, "idealyst_ui_panic_message").ok(),
                    alloc,
                    invoke,
                    release,
                }),
                _ => None,
            },
        };
        // A bundle that crosses values must encode them as this app
        // decodes them: checked before anything is registered or mounted.
        if hooks.ui.is_some() {
            let reported = match instance.get_typed_func::<(), u32>(&store, "idealyst_ui_codec_version") {
                Ok(f) => Some(f.call(&mut store, ())?),
                Err(_) => None,
            };
            check_codec(reported)?;
        }
        // Register the bundle's context decoders (`#[derive(Remote)]`): one
        // export per type (a wasm bundle has no link-time registry).
        let ctx_exports: Vec<String> = module
            .exports()
            .map(|e| e.name().to_string())
            .filter(|n| n.starts_with(runtime_vocabulary::remote::CONTEXT_EXPORT_PREFIX))
            .collect();
        // Its plugin-point implementations describe themselves
        // (`#[implements]`): one description export per implementation,
        // beside its mount export of the same suffix.
        let info_exports: Vec<String> = module
            .exports()
            .map(|e| e.name().to_string())
            .filter(|n| n.starts_with(POINT_INFO_PREFIX))
            .collect();
        // A trap here refuses the bundle; close any kernel frames it left
        // open first (see `route`).
        let mark = runtime_world::remote::bundle_frames_mark();
        refill(&mut store);
        let started = (|| -> Result<Vec<PointExport>, wasmi::Error> {
            if let Ok(init) = instance.get_typed_func::<(), ()>(&store, "idealyst_ui_init") {
                init.call(&mut store, ())?;
            }
            for name in ctx_exports {
                instance.get_typed_func::<(), ()>(&store, &name)?.call(&mut store, ())?;
            }
            let mut points = Vec::new();
            for name in info_exports {
                let packed = instance.get_typed_func::<(), i64>(&store, &name)?.call(&mut store, ())?;
                let bytes = read_packed(&store, memory, packed)?;
                let info: runtime_vocabulary::remote::point::PointInfo = runtime_vocabulary::remote::from_bytes(&bytes)
                    .map_err(|e| wasmi::Error::new(format!("plugin point `{name}`: its description doesn't decode ({e})")))?;
                let export = format!("{POINT_MOUNT_PREFIX}{}", &name[POINT_INFO_PREFIX.len()..]);
                points.push(PointExport { point: info.point, name: info.name, params: info.params, export });
            }
            Ok(points)
        })();
        let points = match started {
            Ok(points) => points,
            Err(e) => {
                runtime_world::remote::unwind_bundle_frames(mark);
                return Err(e.into());
            }
        };
        let duplicates = duplicate_implementations(&points);
        if !duplicates.is_empty() {
            return Err(LoadError::DuplicateImplementations(duplicates));
        }
        let inner = Rc::new(Inner {
            id: bundle,
            store: RefCell::new(store),
            instance,
            hooks,
            poisoned: RefCell::new(None),
            stopped,
            on_poison: RefCell::new(Vec::new()),
            guard,
        });
        BUNDLES.with(|b| b.borrow_mut().insert(bundle, Rc::downgrade(&inner)));
        Ok(KernelBundle { inner, components, points })
    }

    /// Call a bundle export of shape `(params) -> results` from host code
    /// (outside any import) — a TEST AND BENCHMARK helper, not app API.
    /// It panics where app paths degrade: on a bundle already stopped, and
    /// on a trap — after stopping the bundle as any trap does (its kernel
    /// frames closed, [`poison`]), so what the test does next sees the
    /// state an app would.
    #[doc(hidden)]
    pub fn call<P: wasmi::WasmParams, R: wasmi::WasmResults>(&self, export: &str, params: P) -> R {
        if let Some(msg) = self.poisoned() {
            panic!("kernel bridge: `{export}` called on a stopped bundle ({msg})");
        }
        let f: TypedFunc<P, R> = {
            let store = self.inner.store.borrow();
            self.inner
                .instance
                .get_typed_func(&*store, export)
                .unwrap_or_else(|e| panic!("kernel bridge: no export `{export}` of that shape: {e}"))
        };
        let mark = runtime_world::remote::bundle_frames_mark();
        let called = {
            let mut store = self.inner.store.try_borrow_mut().unwrap_or_else(|_| {
                panic!("kernel bridge: KernelBundle::call(`{export}`) re-entered a bundle that is already running")
            });
            refill(&mut store);
            f.call(&mut *store, params).map_err(|e| stop_reason(e, &mut *store, self.inner.hooks))
        };
        called.unwrap_or_else(|reason| {
            runtime_world::remote::unwind_bundle_frames(mark);
            poison(&self.inner, reason.clone());
            panic!("kernel bridge: `{export}` trapped: {reason}")
        })
    }
}

// ---------------------------------------------------------------------------
// Handing host state to bundles
// ---------------------------------------------------------------------------

pub use runtime_world::remote::ExportGuard;
use remote_abi::Wire;

fn wire_encode<T: Wire>(v: &T, out: &mut Vec<u8>) {
    v.encode(out)
}

fn wire_decode<T: Wire>(b: &[u8]) -> Option<T> {
    T::from_bytes(b)
}

fn wire_codec<T: Wire>() -> runtime_world::remote::Codec<T> {
    runtime_world::remote::Codec { encode: wire_encode::<T>, decode: wire_decode::<T> }
}

/// Hand `sig` to bundles as a two-way prop. The handle goes into the mount's
/// props; the guard withdraws the export (keep it as long as the mount).
pub fn export_signal<T: Wire + PartialEq + 'static>(sig: runtime_world::Signal<T>) -> (Handle, ExportGuard) {
    runtime_world::remote::export_signal(sig, wire_codec::<T>())
}

/// Hand `sig` to bundles as a read-only prop.
pub fn export_read_signal<T: Wire + PartialEq + 'static>(sig: runtime_world::ReadSignal<T>) -> (Handle, ExportGuard) {
    runtime_world::remote::export_read_signal(sig, wire_codec::<T>())
}

/// Declare host context of type `T` to bundles under `name`: a bundle that
/// registered the same name gets the value the host has provided at the
/// moment it injects, encoded by `encode`.
pub fn export_context<T: Clone + 'static>(name: &str, encode: impl Fn(&T, &mut Vec<u8>) + 'static) -> ExportGuard {
    runtime_world::remote::export_context(name, move |out| match runtime_world::inject::<T>() {
        Some(v) => {
            encode(&v, out);
            true
        }
        None => false,
    })
}

impl KernelBundle {
    /// Copy `len` bytes out of the bundle's memory (test and glue helper).
    pub fn read_memory(&self, ptr: u32, len: u32) -> Vec<u8> {
        let store = self.inner.store.borrow();
        let memory = store.data().memory.expect("bundle exports no memory");
        let mut buf = vec![0u8; len as usize];
        memory.read(&*store, ptr as usize, &mut buf).expect("in bounds");
        buf
    }

    /// The size of the bundle's linear memory, in bytes: what it holds
    /// beside the app (its own heap, stack and data). Wasm memory only
    /// grows, so this is the high-water mark.
    pub fn memory_bytes(&self) -> usize {
        let store = self.inner.store.borrow();
        store.data().memory.map_or(0, |m| m.data_size(&*store))
    }

    /// This bundle's interpreter, weakly (see [`crate::remote::engine`]).
    #[doc(hidden)]
    pub fn __engine(&self) -> wasmi::EngineWeak {
        self.inner.store.borrow().engine().weak()
    }
}

// ---------------------------------------------------------------------------
// Remote components: the element codec's link to a bundle
// ---------------------------------------------------------------------------

use runtime_scene::Element;
use runtime_vocabulary::remote::host::{decode, DecodeError, Link};

/// The element codec's [`Link`] to one bundle: decoded closures call the
/// bundle's callback table through it. Routed like the kernel hooks — a call
/// made while the bundle has an import in flight goes through that import's
/// `Caller` — so a host effect can run a bundle getter at any depth.
struct UiLink {
    bundle: u32,
    /// What a sandboxed bundle's trees may build; `None` when unsandboxed.
    tree: Option<Rc<runtime_vocabulary::remote::sandbox::TreeSandbox>>,
}

impl Link for UiLink {
    fn call(&self, cb: u32, args: &[u8]) -> Option<Vec<u8>> {
        let bundle = self.bundle;
        route(bundle, |c, h| c.ui_invoke(ui_hooks(bundle, h), cb, args))
    }
    fn release(&self, cb: u32) {
        // A bundle already gone took its table with it: nothing to release.
        let bundle = self.bundle;
        route(bundle, |c, h| c.ui_release(ui_hooks(bundle, h), cb));
    }
    fn fail(&self, msg: String) {
        stop(self.bundle, StopReason::Fault(msg));
    }
    fn bundle(&self) -> u64 {
        self.bundle as u64
    }
    fn sandbox(&self) -> Option<Rc<runtime_vocabulary::remote::sandbox::TreeSandbox>> {
        self.tree.clone()
    }
    fn quota(&self, what: &'static str) {
        stop(self.bundle, StopReason::Quota(what));
    }
}

/// Stop bundle `bundle` for sending the app something it can't use: the
/// same end as a panic in it ([`poison`]).
fn stop(bundle: u32, reason: StopReason) {
    if let Some(inner) = BUNDLES.try_with(|b| b.borrow().get(&bundle).and_then(Weak::upgrade)).ok().flatten() {
        poison(&inner, reason);
    }
}

/// Why a remote component did not mount.
#[derive(Debug)]
pub enum MountError {
    /// The bundle was stopped (it panicked building its tree, or earlier, or
    /// ran past a sandbox limit): why.
    Panicked(String),
    /// The tree it built does not decode here (e.g. it uses an app
    /// component this app does not export).
    Decode(DecodeError),
    /// The bundle has no mount export of that name: a bundle built from
    /// sources that no longer (or do not yet) define the component.
    NoSuchComponent(String),
}

impl std::fmt::Display for MountError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            MountError::Panicked(m) => write!(f, "the remote component's bundle was stopped: {m}"),
            MountError::Decode(e) => write!(f, "{e}"),
            MountError::NoSuchComponent(export) => write!(f, "the bundle has no `{export}`"),
        }
    }
}

impl std::error::Error for MountError {}

/// The bundle's last panic message, if it kept one (`idealyst_ui_init`
/// installed its hook).
fn panic_message(ctx: &mut impl AsContextMut<Data = KState>, ui: UiHooks) -> Option<String> {
    let memory = ctx.as_context().data().memory?;
    let packed = ui.panic_message?.call(&mut *ctx, ()).ok()?;
    let msg = String::from_utf8(read_packed(&*ctx, memory, packed).ok()?).ok()?;
    (!msg.is_empty()).then_some(msg)
}

fn ui_hooks(bundle: u32, h: Hooks) -> UiHooks {
    h.ui.unwrap_or_else(|| panic!("remote component: bundle {bundle} exports no element codec (`idealyst_ui_*`)"))
}

impl KernelBundle {
    /// Mount a remote component: call the bundle's mount `export` — shape
    /// `(args_ptr, args_len) -> packed reply` — with `args` (the component's
    /// props, encoded as the export expects), and decode the tree it
    /// returns. Call inside the world the component should live in; realize
    /// the result with the app's own registry.
    ///
    /// A panic in the bundle — while it builds the tree, or at any point
    /// before (a handler, an effect) — is an `Err` carrying the bundle's
    /// panic message, never a host panic: a bundle is code the app did not
    /// compile, and the app shows its failure instead of dying with it. A
    /// panicked bundle is poisoned and every later mount fails the same way.
    /// The panic message that poisoned this bundle, if it has panicked.
    pub fn poisoned(&self) -> Option<String> {
        self.inner.poisoned.borrow().as_ref().map(StopReason::to_string)
    }

    /// Why this bundle was stopped, if it was.
    pub fn stop_reason(&self) -> Option<StopReason> {
        self.inner.poisoned.borrow().clone()
    }

    /// Run `f` with the message when this bundle is stopped (once): its
    /// [`StopReason`], as text. The remote loader uses [`on_stop`](Self::on_stop).
    pub fn on_poison(&self, f: impl Fn(&str) + 'static) {
        self.on_stop(move |reason| f(&reason.to_string()));
    }

    /// Run `f` with why when this bundle is stopped (once).
    pub fn on_stop(&self, f: impl Fn(&StopReason) + 'static) {
        self.inner.on_poison.borrow_mut().push(Rc::new(f));
    }

    /// Whether this bundle runs on a fuel-metered engine (only a sandboxed
    /// one does).
    pub fn fuel_metered(&self) -> bool {
        self.inner.store.borrow().get_fuel().is_ok()
    }

    /// The signals, effects and context provisions this sandboxed bundle
    /// holds in the app's graph right now (`0` for an unsandboxed bundle: it isn't counted).
    pub fn live_slots(&self) -> usize {
        self.inner.guard.as_ref().map_or(0, |g| g.slots.get())
    }

    /// Its async host calls whose app-side future hasn't finished (`0` for
    /// an unsandboxed bundle: they aren't counted).
    pub fn async_in_flight(&self) -> usize {
        self.inner.guard.as_ref().map_or(0, |g| g.in_flight.get())
    }

    /// The remote components this bundle exports (`module_path::Name`).
    pub fn components(&self) -> &[String] {
        &self.components
    }

    /// The plugin-point implementations this bundle exports, in export
    /// order.
    pub fn points(&self) -> &[PointExport] {
        &self.points
    }

    pub fn mount_remote(&self, export: &str, args: &[u8]) -> Result<Element, MountError> {
        if let Some(msg) = self.poisoned() {
            return Err(MountError::Panicked(msg));
        }
        let (bundle, instance) = (self.inner.id, self.inner.instance);
        // A bundle without the element codec has no components to mount.
        let Some(ui) = self.inner.hooks.ui else { return Err(MountError::NoSuchComponent(export.to_string())) };
        // Through `route`, like every other call into a bundle: a mount can
        // arrive while this bundle is mid-call (an app component the bundle
        // imported, built inside one of its callbacks, renders a remote
        // component), and must then go through that call's `Caller` — the
        // store is busy. `route` also closes the kernel frames a trap
        // leaves open and poisons the bundle.
        let reply = route(bundle, |c, _| c.mount(instance, ui, export, args));
        let bytes = match reply {
            Some(Some(bytes)) => bytes,
            Some(None) => return Err(MountError::NoSuchComponent(export.to_string())),
            None => {
                let msg = self.poisoned().unwrap_or_else(|| "the bundle is gone".to_string());
                return Err(MountError::Panicked(msg));
            }
        };
        let tree = self.inner.guard.as_ref().map(|g| g.limits.tree.clone());
        decode(Rc::new(UiLink { bundle, tree }), &bytes).map_err(MountError::Decode)
    }
}


/// A bundle's codec version against this app's
/// ([`runtime_vocabulary::remote::CODEC_VERSION`]). `reported` is `None`
/// for a bundle built before bundles reported one.
fn check_codec(reported: Option<u32>) -> Result<(), LoadError> {
    let app = runtime_vocabulary::remote::CODEC_VERSION;
    if reported == Some(app) {
        Ok(())
    } else {
        Err(LoadError::IncompatibleCodec { app, bundle: reported })
    }
}

// ---------------------------------------------------------------------------
// `#[host_fn]`s a bridged bundle calls
// ---------------------------------------------------------------------------

/// Check every host-function import of `module` against the app's
/// allowlist, and define the ones that pass. Runs before instantiation, so
/// a refused bundle never executes. The import shapes, as the framework's
/// `#[host_fn]` stubs declare them (`runtime_core::host_fn`):
///
/// - sync `(args_ptr, args_len) -> reply_len`: the reply goes into the
///   bundle's argument buffer (`idealyst_ui_alloc`), where its stub reads it;
/// - async `(args_ptr, args_len, then)`: the app's future runs on the app's
///   executor (`runtime_shared::driver::spawn_detached`), and its encoded
///   result is delivered by calling the bundle's one-shot callback `then`,
///   which is then released. A bundle that was stopped (it panicked) in the
///   meantime is not called — `route` answers `None`.
/// The instantiation a call runs, and its arguments: the record's own, or
/// for a generic function over an app type (`HostFnKind::Listed`) the
/// instance named at the front of the call. A name the app didn't list is
/// an `Err` naming the instance (which stops the bundle).
fn instance(kind: HostFnKind, path: &str, args: Vec<u8>) -> Result<(HostFnKind, Vec<u8>), String> {
    match kind {
        HostFnKind::Listed { lookup, .. } => {
            let (name, rest) = runtime_vocabulary::remote::host_fn::take_instance_name(&args).map_err(|e| format!("host_fn {path}: {e}"))?;
            let found = lookup(&name)
                .ok_or_else(|| format!("host_fn {path}::<{name}>: this app doesn't list that instance (`host_fn_instances!`)"))?;
            Ok((found, rest.to_vec()))
        }
        other => Ok((other, args)),
    }
}

fn link_host_fns(module: &Module, host_fns: &[HostFnDef], linker: &mut Linker<KState>) -> Result<(), LoadError> {
    let mut missing = Vec::new();
    let mut mismatched = Vec::new();
    for import in module.imports() {
        if import.module() != HOST_FN_MODULE {
            continue;
        }
        let name = import.name();
        let Some((path, bundle_schema)) = runtime_vocabulary::remote::host_fn::parse_import_name(name) else {
            missing.push(name.to_string());
            continue;
        };
        let Some(def) = host_fns.iter().find(|d| d.path == path) else {
            missing.push(path.to_string());
            continue;
        };
        let ExternType::Func(ty) = import.ty() else {
            missing.push(path.to_string());
            continue;
        };
        let asynchronous = match def.kind {
            HostFnKind::Sync(_) => false,
            HostFnKind::Async(_) => true,
            HostFnKind::Listed { asynchronous, .. } => asynchronous,
        };
        let shape_ok = if asynchronous {
            ty.params() == [ValType::I32, ValType::I32, ValType::I32] && ty.results().is_empty()
        } else {
            ty.params() == [ValType::I32, ValType::I32] && ty.results() == [ValType::I64]
        };
        if def.schema != bundle_schema || !shape_ok {
            mismatched.push(crate::HostFnMismatch { path: path.to_string(), app_schema: def.schema, bundle_schema });
            continue;
        }
        let path: &'static str = def.path;
        let kind = def.kind;
        let defined = if !asynchronous {
            linker.func_new(HOST_FN_MODULE, name, ty.clone(), move |mut caller, params, results| {
                let (f, args) = match instance(kind, path, read_args(&caller, params)?).map_err(wasmi::Error::new)? {
                    (HostFnKind::Sync(f), args) => (f, args),
                    _ => return Err(wasmi::Error::new(format!("host_fn {path}: an instance of another shape"))),
                };
                // App code: it may touch the graph, which may call back into
                // this bundle — through this import's `Caller`. A stopped
                // bundle doesn't get to call it, and one stopped during it
                // traps on return (see `kernel`).
                let reply = kernel(&mut caller, || f(&args))?.map_err(wasmi::Error::new)?;
                let alloc = caller
                    .get_export("idealyst_ui_alloc")
                    .and_then(|e| e.into_func())
                    .ok_or_else(|| wasmi::Error::new(format!("host_fn {path}: the bundle exports no idealyst_ui_alloc")))?
                    .typed::<u32, u32>(&caller)?;
                let ptr = alloc.call(&mut caller, reply.len() as u32)?;
                let memory = caller.data().memory.expect("kernel bridge: bundle exports no memory");
                memory
                    .write(&mut caller, ptr as usize, &reply)
                    .map_err(|_| wasmi::Error::new(format!("host_fn {path}: reply buffer out of bounds")))?;
                results[0] = Val::I64(reply.len() as i64);
                Ok(())
            })
        } else {
            linker.func_new(HOST_FN_MODULE, name, ty.clone(), move |mut caller, params, _| {
                let (f, args) = match instance(kind, path, read_args(&caller, params)?).map_err(wasmi::Error::new)? {
                    (HostFnKind::Async(f), args) => (f, args),
                    _ => return Err(wasmi::Error::new(format!("host_fn {path}: an instance of another shape"))),
                };
                if caller.data().stopped.get() {
                    return Err(stopped_trap(caller.data().bundle));
                }
                let then = params[2].i32().unwrap_or(0) as u32;
                let bundle = caller.data().bundle;
                // A sandboxed bundle's calls are counted (over the quota it
                // is stopped) and cancelled when it stops.
                let guard = caller.data().guard.clone();
                let flight = match &guard {
                    Some(g) if g.in_flight.get() >= g.limits.max_async_calls => {
                        return Err(halt(StopReason::Quota("async calls")));
                    }
                    Some(g) => {
                        g.in_flight.set(g.in_flight.get() + 1);
                        Some(InFlight(g.clone()))
                    }
                    None => None,
                };
                let future = f(args).map_err(wasmi::Error::new)?;
                // An unsandboxed bundle's call runs to its end as it always
                // has (its result is dropped if the bundle stopped meanwhile).
                let future: std::pin::Pin<Box<dyn std::future::Future<Output = Option<Vec<u8>>>>> = match &guard {
                    Some(g) => {
                        let abort = Rc::new(Abort::default());
                        let mut tasks = g.tasks.borrow_mut();
                        tasks.retain(|t| t.strong_count() > 0);
                        tasks.push(Rc::downgrade(&abort));
                        Box::pin(Abortable { inner: future, abort })
                    }
                    None => Box::pin(async move { Some(future.await) }),
                };
                // An executor may finish the future inside `spawn_detached`
                // (pollster, or an already-ready future); the completion
                // then re-enters this bundle through this import's `Caller`.
                with_active(&mut caller, || {
                    runtime_shared::driver::spawn_detached(async move {
                        let _flight = flight;
                        let Some(reply) = future.await else { return };
                        route(bundle, |c, h| c.ui_invoke(ui_hooks(bundle, h), then, &reply));
                        route(bundle, |c, h| c.ui_release(ui_hooks(bundle, h), then));
                    })
                });
                Ok(())
            })
        };
        defined.expect("each host-function import name is unique within a module");
    }
    if !missing.is_empty() {
        return Err(LoadError::MissingHostFunctions(missing));
    }
    if !mismatched.is_empty() {
        return Err(LoadError::IncompatibleHostFunctions(mismatched));
    }
    Ok(())
}

fn read_args(caller: &Caller<'_, KState>, params: &[Val]) -> Result<Vec<u8>, wasmi::Error> {
    let (ptr, len) = (params[0].i32().unwrap_or(0) as u32, params[1].i32().unwrap_or(0) as u32);
    check_len(caller.data(), len as usize)?;
    let memory = caller.data().memory.expect("kernel bridge: bundle exports no memory");
    let mut buf = vec![0u8; len as usize];
    memory
        .read(caller, ptr as usize, &mut buf)
        .map_err(|_| wasmi::Error::new(format!("bundle pointer {ptr}+{len} is out of bounds")))?;
    Ok(buf)
}

#[cfg(test)]
mod tests {
    use super::{check_codec, duplicate_implementations, parse_promotion, PointExport, POINT_MOUNT_PREFIX};

    /// Only the app's own codec version loads: an older bundle (none
    /// reported) or a newer one would misread the app's bytes.
    #[test]
    fn a_bundle_with_another_codec_version_is_refused() {
        let app = runtime_vocabulary::remote::CODEC_VERSION;
        assert!(check_codec(Some(app)).is_ok());
        for other in [None, Some(app - 1), Some(app + 1)] {
            match check_codec(other) {
                Err(crate::LoadError::IncompatibleCodec { app: a, bundle }) => assert_eq!((a, bundle), (app, other)),
                _ => panic!("{other:?} loaded"),
            }
        }
    }

    /// Regression: a malformed promotion reply indexed out of bounds and
    /// panicked the app; now it parses to `None` (and the bundle is
    /// stopped).
    #[test]
    fn regression_a_malformed_promotion_reply_is_refused_not_a_panic() {
        let mut ok = vec![1u8];
        ok.extend_from_slice(&2u32.to_le_bytes());
        ok.extend_from_slice(&[7, 8, 9]);
        assert_eq!(parse_promotion(&ok), Some((1, &[7u8, 8][..], &[9u8][..])));
        for bad in [&[][..], &[1][..], &[1, 0, 0][..], &[1, 9, 0, 0, 0, 1][..]] {
            assert_eq!(parse_promotion(bad), None, "{bad:?}");
        }
    }

    /// A bundle implementing one point twice under one name is refused,
    /// naming each repeat; the same name under two points, or two names
    /// under one point, is fine.
    #[test]
    fn regression_duplicate_implementation_names_are_found() {
        let p = |point: &str, name: &str| PointExport {
            point: point.into(),
            name: name.into(),
            params: Vec::new(),
            export: format!("{POINT_MOUNT_PREFIX}x::{name}"),
        };
        assert!(duplicate_implementations(&[p("a::Tab", "pr"), p("a::Tab", "checks"), p("a::Row", "pr")]).is_empty());
        assert_eq!(
            duplicate_implementations(&[p("a::Tab", "pr"), p("a::Row", "pr"), p("a::Tab", "pr"), p("a::Tab", "pr")]),
            ["a::Tab `pr`", "a::Tab `pr`"]
        );
    }
}

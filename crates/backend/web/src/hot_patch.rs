//! Apply a wasm hot patch to the running page, and put the tree back on
//! screen against it.
//!
//! # The two halves
//!
//! [`load`] does the loading: it fetches the patch module, grows linear
//! memory and `__indirect_function_table`, instantiates the patch into
//! them — supplying every import from the plan the dev loop appended to
//! the module (`build_web::hotpatch_prepare`) — and commits the jump
//! table through `dev_hot`, so a `fn` pointer that named the base's
//! slot now names the patch's.
//!
//! Supplying every import here (not just the base's exports, as
//! `subsecond::apply_patch` does) means the dev machine never has to
//! rewrite the patch's other imports away — a walrus pass over the whole
//! patch that costs 0.7–1.0 s of every save on CrewForge. The dev loop
//! only reads them.
//!
//! That alone changes nothing on screen. The patched bodies are live but
//! nothing has called them: the DOM in front of the user was built by
//! the old ones. So the second half re-runs the app root — and the
//! interesting part is doing that without throwing away what the user
//! typed, scrolled to, or counted up to.
//!
//! # Carrying state across the rebuild
//!
//! `runtime_world::hot_state` is the mechanism, and the ORDER is not a
//! preference. Values are MOVED out of the dying world's arena, so:
//!
//! 1. `harvest()` — take every `signal()` value, keyed by component path
//!    and ordinal, while the arena is still alive;
//! 2. drop the old app, which unmounts the tree and drops the world;
//! 3. `seed()` — hand them back, so each `signal()` call in the rebuild
//!    finds its predecessor's value instead of its initial one.
//!
//! Harvest after the drop finds nothing. Seed before it seeds the world
//! about to die. This mirrors the native sidecar's `SessionMsg::Rerender`
//! exactly, which is the point: one hot-patch semantics, two backends.
//!
//! # Why a failure here reloads the page
//!
//! A patch that applied and a tree that did not rebuild leaves the page
//! showing output from code that no longer exists, with no sign of it.
//! Every failure path below logs what went wrong and lets the dev loop
//! fall back to the reload it would otherwise have done.

use std::cell::RefCell;
use std::rc::Rc;

use web_glue::{JsCast, JsValue};

use runtime_scene::Element;

thread_local! {
    /// The app root, kept so the tree can be built a second time.
    ///
    /// This is why the boot path takes `impl Fn() -> Element` rather
    /// than `FnOnce`: a hot patch is exactly the case where the root has
    /// to run again. Dev-only storage — a release bundle never compiles
    /// this module.
    static ROOT: RefCell<Option<Rc<dyn Fn() -> Element>>> = const { RefCell::new(None) };
    /// How many functions the last applied table redirected, for the ack
    /// the rebuild sends once the tree is back.
    static REDIRECTED: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
    /// The first mount, while it waits on the replay ([`before_first_mount`]).
    static FIRST_MOUNT: RefCell<Option<Box<dyn FnOnce()>>> = const { RefCell::new(None) };
    /// Replayed patches still loading before the first mount.
    static LOADING: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// The reload script said the replay is over.
    static REPLAYED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The page global the reload script sets ready-callbacks on
/// (`dev_http`'s `RELOAD_SCRIPT`).
const REPLAY_READY: &str = "__idealyst_replay_ready";
/// The page global that tells the reload script the bundle is booting:
/// only the hot-patch applier is up, so an overlay patch waits.
const BOOTING: &str = "__idealyst_booting";

/// Hold the first mount until the patches the dev session replays to a
/// fresh page are in place.
///
/// A page that loads after a hot patch runs the BASE bundle, and the
/// session replays the patch to it over the reload stream. Applied after
/// the mount, it rebuilds the tree 50-100 ms in, and the rebuild remounts
/// every input: text typed meanwhile is gone (`hot_state` only carries
/// signals from the first build walk, not a login form behind a
/// navigator). Applied before the mount, there is nothing to rebuild.
///
/// So: publish an applier that only loads and commits, ask the reload
/// script to say when the replay is over (it gives up after its own
/// wait), and run `mount` once that is said and every load has finished.
/// A page with no reload script (served some other way) mounts at once.
pub(crate) fn before_first_mount(mount: impl FnOnce() + 'static) {
    let ready = web_glue::dom::window().and_then(|w| {
        let f = web_glue::js::Reflect::get(&w, &JsValue::from_str(REPLAY_READY)).ok()?;
        f.dyn_into::<web_glue::js::Function>().ok().map(|f| (w, f))
    });
    let Some((window, ready)) = ready else {
        mount();
        return;
    };
    FIRST_MOUNT.with(|m| *m.borrow_mut() = Some(Box::new(mount)));
    let _ = web_glue::js::Reflect::set(&window, &JsValue::from_str(BOOTING), &JsValue::from_bool(true));
    publish_applier(&window);
    let on_ready = web_glue::Closure::new_with_args(|_| {
        REPLAYED.with(|r| r.set(true));
        mount_if_ready();
        JsValue::UNDEFINED
    });
    // The script may call back at once (the replay already ended); the
    // closure is owned by the script's waiter list from here on.
    if let Err(e) = ready.call1(&JsValue::NULL, &on_ready.into_js_value()) {
        web_glue::dom::console::error_2(&"[idealyst] hot patch: waiting on the replay failed".into(), &e);
        REPLAYED.with(|r| r.set(true));
        mount_if_ready();
    }
}

/// Is the first mount still waiting? Then a patch applied now is a
/// replayed one, and goes in without a rebuild.
fn before_mount() -> bool {
    FIRST_MOUNT.with(|m| m.borrow().is_some())
}

/// Run the held first mount once the replay is over and nothing is loading.
fn mount_if_ready() {
    if !REPLAYED.with(|r| r.get()) || LOADING.with(|l| l.get()) > 0 {
        return;
    }
    let Some(mount) = FIRST_MOUNT.with(|m| m.borrow_mut().take()) else { return };
    if let Err(why) = guarded(mount) {
        reached_the_page("the first mount after the replay threw", &why);
    }
    if let Some(window) = web_glue::dom::window() {
        let _ = web_glue::js::Reflect::set(&window, &JsValue::from_str(BOOTING), &JsValue::from_bool(false));
    }
}

/// Run `f`, catching a JavaScript exception thrown out of it.
///
/// Patched code can throw: a planned trap, an import the page supplied
/// wrongly, a `throw` in JS glue it calls. Uncaught, the exception
/// unwinds out of whatever called into the bundle — the replay's ready
/// callback, which the reload script catches and only prints to the
/// console, or a task on the async executor. Either way the page is
/// blank, nothing reaches the dev session, and the Robot shows a
/// connected app with empty logs.
/// Caught here, [`reached_the_page`] can say so. The Rust frames the
/// throw skipped did not unwind, so whatever they held stays held: the
/// app is not usable after this, only reportable.
fn guarded(f: impl FnOnce() + 'static) -> Result<(), String> {
    #[cfg(target_arch = "wasm32")]
    {
        let call = web_glue::Closure::once(move |_| f());
        unsafe { js_call_guarded(call.as_js().raw()) }.map_err(|e| e.message())
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        f();
        Ok(())
    }
}

/// A hot patch's code threw on this page: say so wherever someone driving
/// the page looks — the console, the Robot's `get_logs` (source
/// `hot-patch`), and the dev session, whose failed-patch ack takes the
/// patch out of what it replays to reloaded pages and rebuilds.
fn reached_the_page(what: &str, why: &str) {
    let line = format!("[idealyst] hot patch: {what}: {why}");
    web_glue::dom::console::error_1(&line.as_str().into());
    #[cfg(feature = "robot")]
    runtime_shared::robot::logs::push_nonblocking("hot-patch", &line);
    ack(&[
        ("kind", JsValue::from_str("failed")),
        ("what", JsValue::from_str("hot_patch")),
        ("error", JsValue::from_str(&line)),
    ]);
}

/// Publish `window.__idealyst_hot_patch`, the page's entry point. Before
/// the first mount it only loads and commits; [`install`] publishes it
/// again after the mount, when a commit rebuilds.
fn publish_applier(window: &web_glue::dom::Window) {
    // The livereload script is inline JS in the page that never imports
    // the module, so the entry point lives on `window` — the same reason
    // `__idealyst_overlay_patch` is published this way. `window` owns the
    // function (and so the closure) for the life of the page.
    let apply = web_glue::Closure::new_with_args(|args| {
        let url = args.first().and_then(JsValue::as_string).unwrap_or_default();
        let table = args.get(1).and_then(JsValue::as_string).unwrap_or_default();
        apply_patch(&url, &table);
        JsValue::UNDEFINED
    });
    let _ = web_glue::js::Reflect::set(
        window,
        &JsValue::from_str("__idealyst_hot_patch"),
        &apply.into_js_value(),
    );
}

/// Report an outcome to the dev session through the page's reload script
/// (`window.__idealyst_dev_ack`, published by `dev_http`'s script; see
/// `dev_http::ACK_URL`). Absent — a page served some other way — the
/// outcome stays in the console, as it always did.
fn ack(fields: &[(&str, JsValue)]) {
    let Some(window) = web_glue::dom::window() else { return };
    let Ok(f) = web_glue::js::Reflect::get(&window, &JsValue::from_str("__idealyst_dev_ack")) else {
        return;
    };
    let Some(f) = f.dyn_ref::<web_glue::js::Function>() else { return };
    let o = web_glue::js::Object::new();
    for (k, v) in fields {
        let _ = web_glue::js::Reflect::set(&o, &JsValue::from_str(k), v);
    }
    let _ = f.call1(&JsValue::NULL, &o);
}

/// Remember the app root and publish the page's entry point.
///
/// Called at the end of the mount, because the entry point patches a
/// mounted app.
pub(crate) fn install(root: Rc<dyn Fn() -> Element>) {
    ROOT.with(|slot| *slot.borrow_mut() = Some(root));

    // Re-render after every successful patch, including ones applied by
    // something other than our own entry point.
    dev_hot::register_handler(|| match guarded_remount() {
        Ok(carried) => {
            let mut fields = vec![
                ("kind", JsValue::from_str("hot_patch")),
                ("carried", JsValue::from_f64(carried as f64)),
            ];
            if let Some(n) = REDIRECTED.with(|r| r.take()) {
                fields.push(("redirected", JsValue::from_f64(n as f64)));
            }
            ack(&fields);
        }
        // Thrown, and already reported by `guarded_remount`.
        Err(e) if e.is_null() => {}
        Err(e) => {
            web_glue::dom::console::error_2(&"[idealyst] hot patch: rebuild failed".into(), &e);
            ack(&[
                ("kind", JsValue::from_str("failed")),
                ("what", JsValue::from_str("hot_patch")),
                ("error", e),
            ]);
        }
    });

    let Some(window) = web_glue::dom::window() else { return };
    publish_applier(&window);
}

/// The page's entry point: `window.__idealyst_hot_patch(url, tableJson)`.
///
/// `table_json` is a serialized `subsecond_types::JumpTable` — kept as
/// the wire type so the dev server and the page cannot disagree about the
/// shape. Its `map` and `ifunc_count` are what the loader uses; `url` is
/// where the patch is served, which only the page knows how to reach.
pub fn apply_patch(url: &str, table_json: &str) {
    let table: subsecond_types::JumpTable = match serde_json::from_str(table_json) {
        Ok(t) => t,
        Err(e) => {
            let msg = format!("[idealyst] hot patch: unreadable jump table: {e}");
            web_glue::dom::console::error_1(&msg.as_str().into());
            ack(&[
                ("kind", JsValue::from_str("failed")),
                ("what", JsValue::from_str("hot_patch")),
                ("error", JsValue::from_str(&msg)),
            ]);
            return;
        }
    };
    // A patch that redirects nothing changed no function the page runs:
    // an additive save whose new items nothing calls yet. The running
    // code already is the source's, so it is applied by doing nothing —
    // and acked as applied, so the session does not wait on it.
    if table.map.is_empty() {
        ack(&[
            ("kind", JsValue::from_str("hot_patch")),
            ("carried", JsValue::from_f64(0.0)),
            ("redirected", JsValue::from_f64(0.0)),
        ]);
        return;
    }
    let entries = table.map.len();
    // Before the first mount there is no tree to rebuild and no rebuild
    // handler registered yet: the commit alone puts the patch in place,
    // and the mount waits for it (`before_first_mount`).
    let premount = before_mount();
    if premount {
        LOADING.with(|l| l.set(l.get() + 1));
    } else {
        REDIRECTED.with(|r| r.set(Some(entries)));
    }
    let url = url.to_string();
    // The rebuild rides `dev_hot::register_handler`, which `dev_hot::commit`
    // fires once the patch is really in place. Loading is asynchronous —
    // it awaits the fetch, the compile and the instantiate — so
    // rebuilding here would rebuild against the OLD code and show nothing
    // changed.
    // The loader is wasm-only: it instantiates into the page's own memory
    // and table. A host build of this crate (workspace checks, clippy)
    // compiles the entry point and says so if it is ever called.
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = (url, table);
        ack(&[
            ("kind", JsValue::from_str("failed")),
            ("what", JsValue::from_str("hot_patch")),
            ("error", JsValue::from_str("[idealyst] hot patch: loading a wasm patch needs wasm32")),
        ]);
        if premount {
            loaded_before_mount();
        }
    }
    #[cfg(target_arch = "wasm32")]
    web_glue::spawn_local(async move {
        match load(&url, &table).await {
            Ok(map) => {
                let what = if premount { "before the first mount" } else { "rebuilding" };
                web_glue::dom::console::info_1(
                    &format!("[idealyst] hot patch: {entries} function(s) redirected, {what}").into(),
                );
                // SAFETY: the table pairs functions matched by identical
                // mangled name between the base and the patch, so their
                // signatures agree by construction (see
                // `build_web::hotpatch_wasm`), and `load` rebased every
                // value onto the slots the patch was instantiated into.
                unsafe { dev_hot::commit(map) };
                if premount {
                    ack(&[
                        ("kind", JsValue::from_str("hot_patch")),
                        ("carried", JsValue::from_f64(0.0)),
                        ("redirected", JsValue::from_f64(entries as f64)),
                    ]);
                    loaded_before_mount();
                }
            }
            Err(e) => {
                web_glue::dom::console::error_2(&"[idealyst] hot patch: apply failed:".into(), &e);
                let msg = e.as_string().unwrap_or_else(|| web_glue::JsError::from(e.clone()).message());
                ack(&[
                    ("kind", JsValue::from_str("failed")),
                    ("what", JsValue::from_str("hot_patch")),
                    ("error", JsValue::from_str(&format!("[idealyst] hot patch: apply failed: {msg}"))),
                ]);
                if premount {
                    loaded_before_mount();
                }
            }
        }
    });
}

/// A replayed patch finished loading (or failed to) before the first
/// mount: mount if it was the last thing waited on.
fn loaded_before_mount() {
    LOADING.with(|l| l.set(l.get().saturating_sub(1)));
    mount_if_ready();
}

// The hybrid glue module's hot-patch entry points (`wasm_carve::glue_js`,
// `globalThis.__idealystGlue`). Dev-only, like this whole module.
// The WebAssembly JS API the loader drives, plus the hybrid glue module's
// hot-patch entry points (`wasm_carve::glue_js`, `globalThis.__idealystGlue`).
// Dev-only, like this whole module.
#[cfg(target_arch = "wasm32")]
web_glue::import! {
    #[catch]
    fn js_compile_import(p: usize, l: usize) -> u32 =
        "(p, l) => G.add(globalThis.__idealystGlue.compileImport(G.str(p, l)))";
    #[catch]
    fn js_register_records(section: u32) = "(s) => { globalThis.__idealystGlue.registerRecords(G.get(s)); }";
    // → a promise of [module, byteLength].
    fn js_fetch_compile(p: usize, l: usize) -> u32 =
        "(p, l) => { const url = G.str(p, l); return G.add(fetch(url).then(async (r) => { \
           if (!r.ok) throw new Error(`fetching ${url}: HTTP ${r.status}`); \
           const b = await r.arrayBuffer(); return [await WebAssembly.compile(b), b.byteLength]; })); }";
    fn js_custom_sections(m: u32, p: usize, l: usize) -> u32 =
        "(m, p, l) => G.add(WebAssembly.Module.customSections(G.get(m), G.str(p, l)))";
    fn js_module_imports(m: u32) -> u32 = "(m) => G.add(WebAssembly.Module.imports(G.get(m)))";
    fn js_memory_grow(pages: u32) -> u32 = "(n) => G.exports().memory.grow(n) >>> 0";
    #[catch]
    fn js_table_grow(n: u32) -> u32 = "(n) => G.exports().__indirect_function_table.grow(n) >>> 0";
    fn js_table_get(slot: u32) -> u32 = "(s) => G.add(G.exports().__indirect_function_table.get(s))";
    #[catch]
    fn js_table_set(slot: u32, f: u32) = "(s, f) => { G.exports().__indirect_function_table.set(s, G.get(f)); }";
    #[catch]
    fn js_i32_global(v: i32, mutable: u32) -> u32 =
        "(v, m) => G.add(new WebAssembly.Global({ value: 'i32', mutable: m !== 0 }, v))";
    fn js_exports() -> u32 = "() => G.add(G.exports())";
    fn js_instantiate(m: u32, imports: u32) -> u32 =
        "(m, i) => G.add(WebAssembly.instantiate(G.get(m), G.get(i)))";
    fn js_thrower(p: usize, l: usize) -> u32 =
        "(p, l) => { const why = G.str(p, l); return G.add(function () { throw new Error(why); }); }";
    // `guarded`: call a Rust closure, the exception it throws caught.
    #[catch]
    fn js_call_guarded(f: u32) = "(f) => { G.get(f)(); }";
}

#[cfg(target_arch = "wasm32")]
fn glue_compile_import(name: &str) -> Result<JsValue, web_glue::JsError> {
    let (p, l) = web_glue::string::abi(name);
    unsafe { js_compile_import(p, l) }.map(|h| unsafe { JsValue::from_raw(h) })
}

#[cfg(target_arch = "wasm32")]
fn glue_register_records(section: &JsValue) -> Result<(), web_glue::JsError> {
    unsafe { js_register_records(section.raw()) }
}

#[cfg(target_arch = "wasm32")]
/// The custom section the dev loop writes the import plan into — see
/// `build_web::hotpatch_prepare`, which owns the format.
const PLAN_SECTION: &str = "idealyst.hotpatch";
#[cfg(target_arch = "wasm32")]
const PLAN_VERSION: u32 = 3;
/// The plan's version when it carries hot entries (the app root) the page
/// must put in table slots of their own.
#[cfg(target_arch = "wasm32")]
const PLAN_VERSION_ENTRIES: u32 = 4;
/// A jump-table value standing for "the slot made for this base slot's
/// hot entry" (`build_web::hotpatch_prepare::ENTRY_SLOT`).
#[cfg(target_arch = "wasm32")]
const ENTRY_SLOT: u64 = u32::MAX as u64;

#[cfg(target_arch = "wasm32")]
/// Where one import comes from (`build_web::hotpatch_prepare::ImportSource`).
enum ImportSource {
    /// The base's export of that name, or `__memory_base`/`__table_base`.
    Runtime,
    /// The base's function in this table slot, passed as itself.
    Slot(u32),
    /// An `i32` global with this value.
    Global { value: u32, mutable: bool },
    /// A function that throws this when called.
    Trap(String),
    /// A web-glue import: compiled from the JS in its own name.
    Glue,
    /// An immutable `i32` global holding this address minus the patch's
    /// `__memory_base`: a base static the patch's code addresses relative
    /// to its own memory (`build_web::hotpatch_statics`). Only the page
    /// knows where the patch's memory starts.
    MemoryRelative(u32),
}

#[cfg(target_arch = "wasm32")]
struct Plan {
    memory_size: Option<u32>,
    memory_align: u32,
    imports: Vec<ImportSource>,
    /// `(base slot, export name)`: functions the page calls through
    /// `dev_hot` that the patch has no slot for, exported instead.
    entries: Vec<(u32, String)>,
}

#[cfg(target_arch = "wasm32")]
/// Read the plan. The layout is `build_web::hotpatch_prepare::Plan::encode`'s;
/// a version this page does not know is refused rather than misread.
fn decode_plan(bytes: &[u8]) -> Result<Plan, String> {
    let mut at = 0usize;
    let u32le = |at: &mut usize| -> Result<u32, String> {
        let b = bytes.get(*at..*at + 4).ok_or("the import plan is truncated")?;
        *at += 4;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    };
    let version = u32le(&mut at)?;
    if version != PLAN_VERSION && version != PLAN_VERSION_ENTRIES {
        return Err(format!(
            "import plan version {version}, this page reads {PLAN_VERSION} and {PLAN_VERSION_ENTRIES} \
             — reload the page"
        ));
    }
    let has_size = u32le(&mut at)? != 0;
    let size = u32le(&mut at)?;
    let memory_align = u32le(&mut at)?;
    let count = u32le(&mut at)?;
    let mut imports = Vec::with_capacity(count as usize);
    for _ in 0..count {
        let tag = *bytes.get(at).ok_or("the import plan is truncated")?;
        at += 1;
        imports.push(match tag {
            0 => ImportSource::Runtime,
            1 => ImportSource::Slot(u32le(&mut at)?),
            2 | 3 => ImportSource::Global { value: u32le(&mut at)?, mutable: tag == 2 },
            5 => ImportSource::Glue,
            6 => ImportSource::MemoryRelative(u32le(&mut at)?),
            4 => {
                let len = u32le(&mut at)? as usize;
                let s = bytes.get(at..at + len).ok_or("the import plan is truncated")?;
                at += len;
                ImportSource::Trap(String::from_utf8_lossy(s).into_owned())
            }
            other => return Err(format!("unknown import plan tag {other}")),
        });
    }
    let mut entries = Vec::new();
    if version == PLAN_VERSION_ENTRIES {
        let n = u32le(&mut at)?;
        for _ in 0..n {
            let slot = u32le(&mut at)?;
            let len = u32le(&mut at)? as usize;
            let name = bytes.get(at..at + len).ok_or("the import plan is truncated")?;
            at += len;
            entries.push((slot, String::from_utf8_lossy(name).into_owned()));
        }
    }
    Ok(Plan { memory_size: has_size.then_some(size), memory_align, imports, entries })
}

#[cfg(target_arch = "wasm32")]
/// Fetch, instantiate and relocate the patch at `url`, returning its jump
/// table rebased onto the table slots it now occupies — ready for
/// `dev_hot::commit`.
///
/// Nothing the page runs is touched until the instantiate: growing
/// memory and the table only adds zeroed pages and null slots. A failure
/// before the commit leaves the page on the old code, and the caller
/// acks it so the dev loop rebuilds.
async fn load(
    url: &str,
    table: &subsecond_types::JumpTable,
) -> Result<std::collections::HashMap<u64, u64>, JsValue> {
    use web_glue::js::{Array, Object, Reflect, Uint8Array};
    use web_glue::{string, JsFuture};

    let (up, ul) = string::abi(url);
    let compiled: Array =
        JsFuture::new(&unsafe { JsValue::from_raw(js_fetch_compile(up, ul)) }).await?.unchecked_into();
    let module = compiled.get(0);
    let byte_length = compiled.get(1).as_f64().unwrap_or(0.0) as u32;

    let (sp, sl) = string::abi(PLAN_SECTION);
    let sections: Array = unsafe { JsValue::from_raw(js_custom_sections(module.raw(), sp, sl)) }.unchecked_into();
    if sections.length() != 1 {
        return Err(format!(
            "the patch carries {} `{PLAN_SECTION}` section(s), expected one — a dev loop older \
             than this page built it",
            sections.length()
        )
        .into());
    }
    let plan = decode_plan(&Uint8Array::new(&sections.get(0)).to_vec())?;
    // The glue records the patch links (the web-glue runtime, `js_module!`
    // sources): registered before any of its glue imports can run. The
    // hybrid glue module refuses one that CHANGES what this page has —
    // that edit needs a reload, and failing the apply is what gets one.
    let (gp, gl) = string::abi("__idealyst_glue");
    let glue_records: Array =
        unsafe { JsValue::from_raw(js_custom_sections(module.raw(), gp, gl)) }.unchecked_into();
    for section in glue_records.iter() {
        glue_register_records(&section)?;
    }
    let descriptors: Array = unsafe { JsValue::from_raw(js_module_imports(module.raw())) }.unchecked_into();
    if descriptors.length() as usize != plan.imports.len() {
        return Err(format!(
            "the patch has {} imports but its plan describes {}",
            descriptors.length(),
            plan.imports.len()
        )
        .into());
    }

    // Reserve the patch's memory and table slots. `grow` returns the
    // PRIOR size, which is atomic with respect to any other grow — two
    // loads in flight cannot land on one region.
    const PAGE: u32 = 64 * 1024;
    if plan.memory_align > 16 {
        return Err(format!("the patch wants 2^{} alignment, above a page", plan.memory_align).into());
    }
    // Without `dylink.0` mem-info, the module's own length is an upper
    // bound on its data — what subsecond always reserved.
    let data = plan.memory_size.unwrap_or(byte_length);
    let prior_pages = unsafe { js_memory_grow(data.div_ceil(PAGE) + 1) };
    // Page-aligned, so any alignment up to a page holds.
    let memory_base = (prior_pages + 1) * PAGE;
    let table_base = unsafe { js_table_grow(table.ifunc_count as u32) }?;

    // `env`: the base's exports, plus the two bases — what subsecond gave
    // every patch — and then whatever the plan adds.
    let env = Object::new();
    let exports: Object = unsafe { JsValue::from_raw(js_exports()) }.unchecked_into();
    for key in Object::keys(&exports).iter() {
        Reflect::set(&env, &key, &Reflect::get(&exports, &key)?)?;
    }
    let i32_global = |value: u32, mutable: bool| -> Result<JsValue, JsValue> {
        Ok(unsafe { js_i32_global(value as i32, mutable as u32) }.map(|h| unsafe { JsValue::from_raw(h) })?)
    };
    Reflect::set(&env, &"__memory_base".into(), &i32_global(memory_base, false)?)?;
    Reflect::set(&env, &"__table_base".into(), &i32_global(table_base, false)?)?;

    let imports = Object::new();
    Reflect::set(&imports, &"env".into(), &env)?;
    for (descriptor, source) in descriptors.iter().zip(&plan.imports) {
        let namespace = Reflect::get(&descriptor, &"module".into())?;
        let name = Reflect::get(&descriptor, &"name".into())?;
        let value: JsValue = match source {
            ImportSource::Runtime => {
                let ns = namespace.as_string().unwrap_or_default();
                if ns != "env" || !Reflect::has(&env, &name)? {
                    return Err(format!(
                        "{ns}.{}: the plan says the page supplies it, and the page has no such \
                         export",
                        name.as_string().unwrap_or_default()
                    )
                    .into());
                }
                continue;
            }
            ImportSource::Slot(slot) => {
                let f = unsafe { JsValue::from_raw(js_table_get(*slot)) };
                if f.is_null() {
                    return Err(format!(
                        "{}: the base's table slot {slot} is empty",
                        name.as_string().unwrap_or_default()
                    )
                    .into());
                }
                f
            }
            ImportSource::Global { value, mutable } => i32_global(*value, *mutable)?,
            ImportSource::MemoryRelative(address) => i32_global(address.wrapping_sub(memory_base), false)?,
            ImportSource::Glue => {
                let name = name.as_string().unwrap_or_default();
                glue_compile_import(&name).map_err(|e| {
                    JsValue::from_str(&format!("compiling glue import {name:?}: {}", e.message()))
                })?
            }
            ImportSource::Trap(why) => {
                let why = format!("[idealyst] hot patch: called {why}");
                let (p, l) = string::abi(&why);
                unsafe { JsValue::from_raw(js_thrower(p, l)) }
            }
        };
        let ns = match Reflect::get(&imports, &namespace)? {
            existing if existing.is_object() => existing,
            _ => {
                let fresh: JsValue = Object::new().into();
                Reflect::set(&imports, &namespace, &fresh)?;
                fresh
            }
        };
        Reflect::set(&ns, &name, &value)?;
    }

    // `WebAssembly.instantiate(module, imports)` with a Module resolves
    // to the Instance itself.
    let instance =
        JsFuture::new(&unsafe { JsValue::from_raw(js_instantiate(module.raw(), imports.as_js().raw())) }).await?;

    // The patch's relocation thunks and constructors, in wasm-ld's order:
    // data relocs (pointers in the patch's data, relative to the two
    // bases), then global relocs — exported only when the plan dropped a
    // start function that would otherwise have run them — then ctors.
    let instance_exports = Reflect::get(&instance, &"exports".into())?;
    for thunk in ["__wasm_apply_data_relocs", "__wasm_apply_global_relocs", "__wasm_call_ctors"] {
        if let Ok(f) = Reflect::get(&instance_exports, &thunk.into())?.dyn_into::<web_glue::js::Function>() {
            f.call0(&JsValue::UNDEFINED)?;
        }
    }

    // Each hot entry (the app root) into a slot of its own: nothing in the
    // patch took its address, so its element segment has no slot for it.
    let mut entry_slots: std::collections::HashMap<u64, u64> = std::collections::HashMap::new();
    for (base_slot, name) in &plan.entries {
        let f = Reflect::get(&instance_exports, &name.as_str().into())?;
        if !f.is_function() {
            return Err(format!("the patch does not export its hot entry `{name}`").into());
        }
        let slot = unsafe { js_table_grow(1) }?;
        unsafe { js_table_set(slot, f.raw()) }?;
        entry_slots.insert(*base_slot as u64, slot as u64);
    }

    // The table's values are indices within the patch's element segment,
    // which now starts at `table_base`; an entry's is the slot made above.
    table
        .map
        .iter()
        .map(|(k, v)| match *v {
            ENTRY_SLOT => entry_slots
                .get(k)
                .map(|slot| (*k, *slot))
                .ok_or_else(|| JsValue::from_str(&format!("no hot entry in the plan for base slot {k}"))),
            v => Ok((*k, v + table_base as u64)),
        })
        .collect()
}

/// [`remount`], with a throw out of the patched code reported
/// ([`reached_the_page`]) rather than left to unwind out of the executor.
/// A reported throw is `Err(JsValue::NULL)`: already acked.
fn guarded_remount() -> Result<usize, JsValue> {
    let out: Rc<RefCell<Option<Result<usize, JsValue>>>> = Rc::new(RefCell::new(None));
    let slot = out.clone();
    match guarded(move || *slot.borrow_mut() = Some(remount())) {
        Ok(()) => out.borrow_mut().take().unwrap_or(Ok(0)),
        Err(why) => {
            reached_the_page("rebuilding the tree threw", &why);
            Err(JsValue::NULL)
        }
    }
}

/// Rebuild the tree against the patched code, carrying signal values.
/// Returns how many values were carried.
fn remount() -> Result<usize, JsValue> {
    let root = ROOT
        .with(|slot| slot.borrow().clone())
        .ok_or_else(|| JsValue::from_str("no app root stored — was the app mounted?"))?;

    // Reuse the live backend and registry: the patch changed function
    // bodies, not the DOM host or the set of registered payload kinds,
    // and rebuilding the backend would detach the mount point.
    let Some((backend, registry)) = crate::newcore::live_host() else {
        return Err(JsValue::from_str("no mounted app to rebuild"));
    };

    // Harvest FIRST: the values move out of the tree's slots, and the
    // teardown below frees those slots. Only the tree's own signals are
    // taken — the world is kept (see `take_tree`), and what lives in it
    // outside the tree has to stay readable.
    let carried = runtime_world::hot_state::harvest_owned();
    let count = carried.len();
    let world = crate::newcore::take_tree();
    runtime_world::hot_state::seed(carried);
    // Overlay edits staged before this patch describe the OLD compiled
    // source; left in place, `tag` re-applies them to the rebuilt tree
    // and they override the patch. The dev loop rescans its archive
    // after a patch, so later literal saves diff against the new source.
    #[cfg(feature = "ui-overlay")]
    runtime_vocabulary::overlay::unstage_all();

    crate::newcore::mount_tree(&backend, &registry, &*root, world);
    web_glue::dom::console::info_1(
        &format!("[idealyst] hot patch: rebuilt, carrying {count} signal value(s)").into(),
    );
    Ok(count)
}

#[cfg(all(test, target_arch = "wasm32"))]
mod tests {
    //! The first-mount gate, in a real page. Run with the repo's browser
    //! runner: `cargo test --target wasm32-unknown-unknown --features
    //! hot-reload --lib hot_patch` from `crates/backend/web` (see
    //! `crate::tests` for the driver setup).

    use std::cell::Cell;
    use std::rc::Rc;

    use wasm_bindgen_test::*;
    use web_glue::js::Reflect;

    use super::*;

    fn window() -> web_glue::dom::Window {
        web_glue::dom::window().expect("a browser window")
    }

    fn get(name: &str) -> JsValue {
        Reflect::get(&window(), &JsValue::from_str(name)).unwrap_or(JsValue::UNDEFINED)
    }

    /// Stand in for the reload script: `__idealyst_replay_ready(cb)` parks
    /// `cb` on `window.__test_replay_cb` for the test to fire.
    fn fake_reload_script() {
        let ready = web_glue::Closure::new_with_args(|args| {
            let cb = args.first().cloned().unwrap_or(JsValue::UNDEFINED);
            let _ = Reflect::set(&window(), &JsValue::from_str("__test_replay_cb"), &cb);
            JsValue::UNDEFINED
        });
        let _ = Reflect::set(&window(), &JsValue::from_str(REPLAY_READY), &ready.into_js_value());
    }

    fn reset() {
        for name in [REPLAY_READY, BOOTING, "__test_replay_cb", "__idealyst_hot_patch"] {
            let _ = Reflect::delete_property(&window(), &JsValue::from_str(name));
        }
        FIRST_MOUNT.with(|m| m.borrow_mut().take());
        LOADING.with(|l| l.set(0));
        REPLAYED.with(|r| r.set(false));
    }

    fn fire_replayed() {
        let cb: web_glue::js::Function = get("__test_replay_cb").dyn_into().expect("the bundle asked to be told");
        cb.call0(&JsValue::NULL).expect("the callback runs");
    }

    #[wasm_bindgen_test]
    fn a_page_without_the_reload_script_mounts_at_once() {
        reset();
        let mounted = Rc::new(Cell::new(false));
        let m = mounted.clone();
        before_first_mount(move || m.set(true));
        assert!(mounted.get());
    }

    /// Regression (CrewForge): a fresh load mounted, then the replayed hot
    /// patch rebuilt the tree under the user's typing. The mount now waits
    /// for the replay, with the pre-mount applier up and the script told
    /// the bundle is booting, and the flag clears once it has mounted.
    #[wasm_bindgen_test]
    fn regression_the_first_mount_waits_for_the_replay() {
        reset();
        fake_reload_script();
        let mounted = Rc::new(Cell::new(false));
        let m = mounted.clone();
        before_first_mount(move || m.set(true));
        assert!(!mounted.get(), "held until the replay is over");
        assert_eq!(get(BOOTING).as_bool(), Some(true), "the script is told the bundle is booting");
        assert!(get("__idealyst_hot_patch").is_function(), "the pre-mount applier is up");

        fire_replayed();
        assert!(mounted.get(), "mounted once the replay is over");
        assert_eq!(get(BOOTING).as_bool(), Some(false));
        reset();
    }

    web_glue::import! {
        // NOT `#[catch]`: the throw unwinds out of the wasm frames that
        // called it, as a trap planned into a patch does.
        fn js_throw(p: usize, l: usize) = "(p, l) => { throw new Error(G.str(p, l)); }";
    }

    /// Regression (#564): patched code that threw during the first mount
    /// after a replay left a blank page, reported to nobody: the reload
    /// script's ready callback swallowed the throw into the console, and
    /// the Robot showed a connected app with empty logs. The mount's throw
    /// is caught, the page clears its booting flag, and the dev session is
    /// acked a failed hot patch naming the error — the ack that takes the
    /// patch out of the replay and rebuilds.
    #[wasm_bindgen_test]
    fn regression_564_a_throw_in_the_first_mount_after_a_replay_is_reported() {
        reset();
        fake_reload_script();
        let acks = web_glue::js::Array::new();
        let sink = acks.clone();
        let ack = web_glue::Closure::new_with_args(move |args| {
            sink.push(&args.first().cloned().unwrap_or(JsValue::UNDEFINED));
            JsValue::UNDEFINED
        });
        let _ = Reflect::set(&window(), &JsValue::from_str("__idealyst_dev_ack"), &ack.into_js_value());

        before_first_mount(|| {
            let (p, l) = web_glue::string::abi("called a trap");
            unsafe { js_throw(p, l) }
        });
        fire_replayed();

        assert_eq!(get(BOOTING).as_bool(), Some(false), "the booting flag clears");
        assert_eq!(acks.length(), 1, "one ack");
        let sent = acks.get(0);
        let field = |k: &str| Reflect::get(&sent, &JsValue::from_str(k)).ok().and_then(|v| v.as_string());
        assert_eq!(field("kind").as_deref(), Some("failed"));
        assert_eq!(field("what").as_deref(), Some("hot_patch"));
        let error = field("error").unwrap_or_default();
        assert!(error.contains("called a trap"), "{error}");
        #[cfg(feature = "robot")]
        assert!(
            runtime_shared::robot::logs::recent(50)
                .iter()
                .any(|e| e.source == "hot-patch" && e.text.contains("called a trap")),
            "the Robot's get_logs has it"
        );
        let _ = Reflect::delete_property(&window(), &JsValue::from_str("__idealyst_dev_ack"));
        reset();
    }

    /// A replayed patch still loading when the replay ends holds the mount
    /// until it is in place, or has failed: either way the page mounts.
    #[wasm_bindgen_test]
    async fn the_first_mount_waits_for_a_replayed_patch_to_load() {
        reset();
        fake_reload_script();
        let mounted = Rc::new(Cell::new(false));
        let m = mounted.clone();
        before_first_mount(move || m.set(true));
        // A patch that cannot load: the fetch fails.
        apply_patch("/__no_such_patch__.wasm", r#"{"lib":"p.wasm","map":{"1":2},"aslr_reference":0,"new_base_address":0,"ifunc_count":0}"#);
        assert_eq!(LOADING.with(|l| l.get()), 1);
        fire_replayed();
        assert!(!mounted.get(), "the replay is over, but a patch is still loading");
        for _ in 0..100 {
            if mounted.get() {
                break;
            }
            crate::tests::sleep_ms(20).await;
        }
        assert!(mounted.get(), "a failed load still releases the mount");
        reset();
    }
}

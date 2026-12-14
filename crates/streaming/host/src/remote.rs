//! The app side of `#[component(remote)]`: the loader the components mount
//! from.
//!
//! ```ignore
//! let remote = remote_host::remote::install(include_bytes!("bundle.wasm"))?;
//! // … later, a new build of the bundle:
//! remote.reload(&new_bytes)?;   // every mounted remote component remounts
//! ```
//!
//! A remote component's fn, in the app build, sends its props and asks the
//! installed loader to mount `__idealyst_remote_<module_path>::<Name>` from the current
//! bundle (`runtime_vocabulary::remote::host::__mount_remote`).
//!
//! # Bundles from someone else: sandboxes
//!
//! A bundle the app didn't build (a plugin) loads with
//! [`RemoteApp::set_sandboxed`] under a [`Sandbox`]: the host functions,
//! app components, contexts and primitives it may reach, the [`Trust`] it
//! is checked against, and [`Limits`] on what it may run and hold. Over a
//! limit it is stopped ([`StopReason`]) and [`RemoteApp::on_stopped`] hears
//! about it. A sandboxed bundle never serves the app's own
//! `#[component(remote)]`s: a plugin exporting one of their names doesn't
//! take it over.
//!
//! ```ignore
//! let plugins = install_empty(Options::default());
//! let sandbox = Sandbox::new()
//!     .host_fns(my_plugin_api::host_fns())
//!     .components(ComponentSet::crates(["idea_ui", "idea_ui_layout"]))
//!     .trust(Trust::default().key(PublicKey::from_hex(&key)?).require_signature());
//! plugins.set_sandboxed("acme.pulls", &wasm, sandbox)?;
//! plugins.on_stopped(|bundle, reason| eprintln!("{bundle} stopped: {reason}"));
//! ```
//!
//! # Plugin points
//!
//! A plugin's components are reached through **points**: signatures the app
//! declares with `#[plugin_point]` in a crate it shares with its plugins,
//! which a bundle implements under names of its own (`#[implements]`). The
//! app offers points per bundle ([`Sandbox::points`], [`Options::points`]),
//! lists what a loaded bundle implements ([`RemoteApp::implementations`]),
//! and mounts one by name ([`RemoteApp::mount`]):
//!
//! ```ignore
//! plugins.set_sandboxed("acme.pulls", &wasm, sandbox.points([PreviewTab::def()]))?;
//! for imp in plugins.implementations("acme.pulls") { /* imp.point, imp.name, imp.params */ }
//! let tab: Element = plugins
//!     .mount::<PreviewTab>("acme.pulls", "pr", PreviewTabProps { session, width })
//!     .fallback(|why| ui! { text() { f"Plugin unavailable: {why}" } });
//! ```

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use runtime_scene::Element;
use runtime_vocabulary::remote::host::{install_loader, Loader};
use runtime_world::Signal;

use crate::kernel::{KernelBundle, SandboxGuard};
use crate::LoadError;

pub use crate::StopReason;
pub use remote_bundle::manifest::Param;
pub use remote_bundle::{KeyId, Problem, Provides, PublicKey, Requires, Trust, TrustError};
pub use runtime_vocabulary::remote::point::{PluginPoint, PointDef};
pub use runtime_vocabulary::remote::sandbox::ComponentSet;

/// How a loader loads bundles: what they may call, and which it accepts.
#[derive(Default)]
pub struct Options {
    /// The `#[host_fn]`s a bundle may call — the app's allowlist,
    /// `vec![my_sdk::take_photo::export(), …]`. A bundle calling anything
    /// else is refused at load, naming it.
    pub host_fns: Vec<runtime_vocabulary::remote::HostFnDef>,
    /// Which bundles load, by signature. The default accepts any bundle;
    /// an app that downloads its bundles should trust its release key and
    /// require a signature:
    ///
    /// ```ignore
    /// trust: Trust::default().key(PublicKey::from_hex(RELEASE_KEY)?).require_signature(),
    /// ```
    ///
    /// Checked before the module is even parsed, at install and at every
    /// reload.
    pub trust: Trust,
    /// The plugin points these bundles may implement (`Point::def()`): what
    /// [`RemoteApp::implementations`] lists and [`RemoteApp::mount`]
    /// mounts. A release bundle implementing any other point is refused at
    /// load.
    pub points: Vec<PointDef>,
}

/// Check `wasm` against `trust` and, when its release build recorded what
/// it requires, against what this app [`provides`]; then load it.
fn load(wasm: &[u8], options: &Options) -> Result<KernelBundle, LoadError> {
    check_release(wasm, &options.trust, &options.host_fns, &options.points, None)?;
    KernelBundle::load_with(&engine(), wasm, &options.host_fns)
}

/// [`load`] under a sandbox: its own trust and host functions, and a
/// release bundle naming an app component outside its allowlist is
/// refused before any of its code runs.
fn load_sandboxed(wasm: &[u8], sandbox: &Sandbox) -> Result<KernelBundle, LoadError> {
    check_release(wasm, &sandbox.trust, &sandbox.host_fns, &sandbox.points, Some(&sandbox.components))?;
    let l = &sandbox.limits;
    let tree = runtime_vocabulary::remote::sandbox::TreeSandbox::new(
        sandbox.components.clone(),
        sandbox.prims.clone(),
        l.callbacks,
        l.tree_nodes,
    );
    let guard = SandboxGuard {
        fuel: l.fuel,
        memory_bytes: l.memory_bytes,
        recursion_depth: l.recursion_depth,
        max_slots: l.signals,
        max_reply_bytes: l.reply_bytes,
        max_async_calls: l.async_calls,
        contexts: sandbox.contexts.clone(),
        tree: Rc::new(tree),
    };
    KernelBundle::load_sandboxed(wasm, &sandbox.host_fns, guard)
}

/// The checks before a bundle is parsed: its signature against `trust`,
/// then (a release bundle) what it requires against what the app provides
/// with `host_fns` and `points`, and against `components` when it is
/// sandboxed.
fn check_release(
    wasm: &[u8],
    trust: &Trust,
    host_fns: &[runtime_vocabulary::remote::HostFnDef],
    points: &[PointDef],
    components: Option<&ComponentSet>,
) -> Result<(), LoadError> {
    trust.check(wasm).map_err(LoadError::Untrusted)?;
    let bad = |e: remote_bundle::FormatError| LoadError::Wasm(wasmi::Error::new(e.to_string()));
    if let Some(requires) = remote_bundle::requires(wasm).map_err(bad)? {
        if let Some(allowed) = components {
            let denied: Vec<String> = requires.components.keys().filter(|c| !allowed.contains(c)).cloned().collect();
            if !denied.is_empty() {
                return Err(LoadError::Denied(denied));
            }
        }
        let provides = provides_with(host_fns, points);
        let codec = remote_bundle::metadata(wasm).map_err(bad)?.map_or(provides.codec, |m| m.codec);
        let errors: Vec<_> = remote_bundle::check(&requires, codec, &provides).into_iter().filter(|p| p.is_error()).collect();
        if !errors.is_empty() {
            return Err(LoadError::Incompatible(errors));
        }
    }
    Ok(())
}

/// What a sandboxed bundle may run and hold. Over any of them the bundle is
/// stopped ([`StopReason`]), except [`tree_nodes`](Self::tree_nodes): a tree
/// over it shows an error in its place.
///
/// The defaults are sized to run the idea-ui showcase bundle with room to
/// spare (`tests/sandbox.rs` pins that), and to stop a runaway bundle in a
/// fraction of a second.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Limits {
    /// wasmi fuel for one outermost call into the bundle (a mount, an
    /// effect run, a handler, a getter, an async completion); calls nested
    /// inside it (bundle → app → bundle) share it. Fuel counts work, not
    /// time, so a limit behaves the same on every machine.
    pub fuel: u64,
    /// The largest its linear memory may grow, in bytes.
    pub memory_bytes: usize,
    /// The deepest its wasm calls may nest.
    pub recursion_depth: usize,
    /// The most signals, memos, effects and context provisions it may hold
    /// in the app's graph at once. They live in the app's arena, which its
    /// memory limit never sees.
    pub signals: usize,
    /// The most callbacks (handlers, getters, row builders) the app may
    /// hold for it at once.
    pub callbacks: usize,
    /// The most nodes one tree it builds may have.
    pub tree_nodes: usize,
    /// The largest reply or buffer it may hand the app at once, in bytes.
    pub reply_bytes: usize,
    /// The most async host calls it may have in flight.
    pub async_calls: usize,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            fuel: DEFAULT_FUEL,
            memory_bytes: 64 << 20,
            recursion_depth: 1_000,
            signals: 50_000,
            callbacks: 50_000,
            tree_nodes: 20_000,
            reply_bytes: 16 << 20,
            async_calls: 32,
        }
    }
}

impl Limits {
    pub fn fuel(mut self, fuel: u64) -> Limits {
        self.fuel = fuel;
        self
    }
    pub fn memory_bytes(mut self, bytes: usize) -> Limits {
        self.memory_bytes = bytes;
        self
    }
    pub fn recursion_depth(mut self, depth: usize) -> Limits {
        self.recursion_depth = depth;
        self
    }
    pub fn signals(mut self, n: usize) -> Limits {
        self.signals = n;
        self
    }
    pub fn callbacks(mut self, n: usize) -> Limits {
        self.callbacks = n;
        self
    }
    pub fn tree_nodes(mut self, n: usize) -> Limits {
        self.tree_nodes = n;
        self
    }
    pub fn reply_bytes(mut self, bytes: usize) -> Limits {
        self.reply_bytes = bytes;
        self
    }
    pub fn async_calls(mut self, n: usize) -> Limits {
        self.async_calls = n;
        self
    }
}

/// The default fuel for one call into a sandboxed bundle: about 200 ms of
/// interpretation on an Apple M3 Max core with wasmi optimized (200 million
/// fuel ran out after 331 ms uncontended, 2026-12-14). Re-measure with
/// stream-spike's ignored `measure_default_fuel` test.
pub const DEFAULT_FUEL: u64 = 120_000_000;

/// What a bundle the app doesn't trust may reach, and its [`Limits`]. The
/// default reaches nothing: no host functions, app components or contexts,
/// no links, image URLs or overlays. Each is opened one at a time.
#[derive(Clone, Default)]
pub struct Sandbox {
    host_fns: Vec<runtime_vocabulary::remote::HostFnDef>,
    points: Vec<PointDef>,
    components: ComponentSet,
    contexts: ComponentSet,
    trust: Trust,
    limits: Limits,
    prims: runtime_vocabulary::remote::sandbox::PrimPolicy,
}

impl Sandbox {
    /// A sandbox that reaches nothing, with the default [`Limits`]. The
    /// same as `Sandbox::default()`.
    pub fn new() -> Sandbox {
        Sandbox::default()
    }

    /// The `#[host_fn]`s it may call (none by default). A bundle calling any
    /// other is refused at load, naming it. Framework functions (idea-ui's
    /// toasts, the theme) only if listed.
    pub fn host_fns(mut self, host_fns: Vec<runtime_vocabulary::remote::HostFnDef>) -> Sandbox {
        self.host_fns = host_fns;
        self
    }

    /// The plugin points it may implement (none by default),
    /// `[PreviewTab::def(), …]`: what [`RemoteApp::implementations`] lists
    /// for it and [`RemoteApp::mount`] mounts from it. A release bundle
    /// implementing any other point is refused at load; a development
    /// bundle's other implementations are left out.
    pub fn points(mut self, points: impl IntoIterator<Item = PointDef>) -> Sandbox {
        self.points = points.into_iter().collect();
        self
    }

    /// The app components it may build (none by default). Building another
    /// shows an error in that tree's place; a release bundle naming one is
    /// refused at load.
    pub fn components(mut self, set: ComponentSet) -> Sandbox {
        self.components = set;
        self
    }

    /// The app contexts its `inject` may read, by type path (none by
    /// default). Any other finds nothing.
    pub fn contexts(mut self, set: ComponentSet) -> Sandbox {
        self.contexts = set;
        self
    }

    /// Which bundles it accepts, by signature (any, by default): pin the
    /// plugin author's key and require a signature.
    pub fn trust(mut self, trust: Trust) -> Sandbox {
        self.trust = trust;
        self
    }

    pub fn limits(mut self, limits: Limits) -> Sandbox {
        self.limits = limits;
        self
    }

    /// Let its links open URLs: `allow` is asked with each one when a link
    /// is activated (an app shows the address first). Without it no link
    /// opens. In-app route links never navigate from a sandboxed tree.
    pub fn open_url(mut self, allow: impl Fn(&str) -> bool + 'static) -> Sandbox {
        self.prims.open_url = Some(Rc::new(allow));
        self
    }

    /// The hosts its images may load from over `http(s)`. `asset:` and
    /// `data:` images always load; any other source loads as a failed
    /// image (`on_error` fires, nothing is fetched).
    pub fn image_hosts<S: Into<String>>(mut self, hosts: impl IntoIterator<Item = S>) -> Sandbox {
        self.prims.image_hosts = hosts.into_iter().map(Into::into).collect();
        self
    }

    /// Let it draw over the app: overlays, popovers, modals (no by
    /// default; a denied one shows nothing). A plugin's dialog over the app
    /// is how it would fake a sign-in prompt.
    pub fn overlays(mut self, allow: bool) -> Sandbox {
        self.prims.overlays = allow;
        self
    }
}

/// What this app offers bundles, with `host_fns` as its allowlist: every
/// app component it registered and each prop's shape, the host functions,
/// the remote components it mounts and the parameters it sends, and the
/// context types. What a bundle's requirements are checked against
/// ([`remote_bundle::check`]) — at load, or before downloading one.
pub fn provides(host_fns: &[runtime_vocabulary::remote::HostFnDef]) -> Provides {
    provides_with(host_fns, &[])
}

/// [`provides`], offering the plugin points `points` too: what a bundle
/// loaded under [`Options`] or a [`Sandbox`] listing them is checked
/// against.
pub fn provides_with(host_fns: &[runtime_vocabulary::remote::HostFnDef], points: &[PointDef]) -> Provides {
    use runtime_vocabulary::remote::{host, host_fn};
    let pairs = |list: Vec<(&'static str, String)>| list.into_iter().map(|(k, v)| (k.to_string(), v)).collect();
    Provides {
        codec: runtime_vocabulary::remote::CODEC_VERSION,
        components: host::APP_COMPONENTS.iter().map(|c| (c.name.to_string(), pairs((c.props)()))).collect(),
        host_fns: host_fns.iter().map(|f| (host_fn::import_name(f.path, f.schema), (f.shape)())).collect(),
        remote: host::REMOTE_MOUNTS
            .iter()
            .map(|m| {
                let params = (m.params)().into_iter().map(|(name, shape)| Param { name: name.to_string(), shape }).collect();
                (m.name.to_string(), params)
            })
            .collect(),
        contexts: runtime_vocabulary::remote::REMOTE_CONTEXTS.iter().map(|c| (c.name.to_string(), (c.shape)())).collect(),
        points: points.iter().map(|p| (p.path.to_string(), params_of(p))).collect(),
    }
}

/// A point's parameters as a manifest lists them.
fn params_of(point: &PointDef) -> Vec<Param> {
    (point.params)().into_iter().map(|(name, shape)| Param { name: name.to_string(), shape }).collect()
}

/// The bundle [`install`] and [`RemoteApp::reload`] manage. An app with
/// one bundle never names it; one with several uses [`RemoteApp::set`].
pub const DEFAULT_BUNDLE: &str = "";

/// One named bundle.
struct Slot {
    name: String,
    bundle: Rc<KernelBundle>,
    /// Loaded with [`RemoteApp::set_sandboxed`]: it never serves the app's
    /// own remote components.
    sandboxed: bool,
    /// The plugin points the app offers it (its sandbox's, or the loader's
    /// options').
    points: Vec<PointDef>,
    /// What its components' mounts follow; bumped when it is replaced,
    /// removed, or stops. Created on first read, inside the app's world.
    generation: Rc<Lazy>,
}

/// A remount counter created on first read (a loader may be installed
/// outside the app's world; reads happen inside it).
///
/// Its values come from the loader's one sequence (`BundleLoader::stamp`),
/// never from a counter of its own: a component's mount is keyed by the
/// value of whichever counter it follows, and it switches counters when it
/// goes from missing (`pending`) to served (its bundle's). Two counters
/// that both started at 0 gave that switch the same key, and the
/// placeholder never remounted.
#[derive(Default)]
struct Lazy(Cell<Option<Signal<u64>>>);

impl Lazy {
    fn signal(&self, stamp: &Cell<u64>) -> Signal<u64> {
        if let Some(g) = self.0.get() {
            return g;
        }
        // Owned by no component: it lives as long as the loader.
        let first = next(stamp);
        let g = runtime_world::unscoped(|| runtime_world::signal(first));
        self.0.set(Some(g));
        g
    }

    /// Move it on, if anything has read it (nothing to remount otherwise).
    fn bump(&self, stamp: &Cell<u64>) {
        if let Some(g) = self.0.get() {
            g.set(next(stamp));
        }
    }
}

fn next(stamp: &Cell<u64>) -> u64 {
    let n = stamp.get() + 1;
    stamp.set(n);
    n
}

struct BundleLoader {
    /// What every bundle this loader loads may call, and which it accepts.
    options: Options,
    /// In the order they were first set: a component two bundles provide
    /// mounts from the earlier one.
    bundles: RefCell<Vec<Slot>>,
    /// What components no bundle provides follow: bumped when a bundle is
    /// set, so they mount from it.
    pending: Lazy,
    /// Bumped on every change (`RemoteApp::__generation`).
    changes: Cell<u64>,
    /// The sequence every remount counter takes its values from ([`Lazy`]).
    stamp: Cell<u64>,
    /// Called with a component no bundle provides, when it mounts.
    on_missing: RefCell<Option<Rc<dyn Fn(&str)>>>,
    /// Told when one of its bundles is stopped.
    on_stopped: RefCell<Option<Rc<dyn Fn(&str, &StopReason)>>>,
}

impl BundleLoader {
    fn new(options: Options) -> Rc<BundleLoader> {
        Rc::new(BundleLoader {
            options,
            bundles: RefCell::new(Vec::new()),
            pending: Lazy::default(),
            changes: Cell::new(0),
            stamp: Cell::new(0),
            on_missing: RefCell::new(None),
            on_stopped: RefCell::new(None),
        })
    }

    /// The bundle serving the app's remote component `component`, and its
    /// generation. Never a sandboxed bundle: a plugin exporting the name of
    /// one of the app's remote components must not take it over.
    fn serving(&self, component: &str) -> Option<(Rc<KernelBundle>, Rc<Lazy>)> {
        self.bundles
            .borrow()
            .iter()
            .find(|s| !s.sandboxed && s.bundle.components().iter().any(|c| c == component))
            .map(|s| (s.bundle.clone(), s.generation.clone()))
    }

    fn set(self: &Rc<Self>, name: &str, wasm: &[u8]) -> Result<(), String> {
        let bundle = Rc::new(load(wasm, &self.options).map_err(|e| e.to_string())?);
        self.put(name, bundle, false, self.options.points.clone());
        Ok(())
    }

    fn set_sandboxed(self: &Rc<Self>, name: &str, wasm: &[u8], sandbox: &Sandbox) -> Result<(), String> {
        let bundle = Rc::new(load_sandboxed(wasm, sandbox).map_err(|e| e.to_string())?);
        self.put(name, bundle, true, sandbox.points.clone());
        Ok(())
    }

    /// Make `bundle` bundle `name`'s, and remount what it serves.
    fn put(self: &Rc<Self>, name: &str, bundle: Rc<KernelBundle>, sandboxed: bool, points: Vec<PointDef>) {
        let generation = {
            let mut bundles = self.bundles.borrow_mut();
            match bundles.iter_mut().find(|s| s.name == name) {
                Some(slot) => {
                    slot.bundle = bundle.clone();
                    slot.sandboxed = sandboxed;
                    slot.points = points;
                    Some(slot.generation.clone())
                }
                None => {
                    bundles.push(Slot {
                        name: name.to_string(),
                        bundle: bundle.clone(),
                        sandboxed,
                        points,
                        generation: Rc::default(),
                    });
                    None
                }
            }
        };
        self.watch(name, &bundle);
        self.changes.set(self.changes.get() + 1);
        // Outside the borrow: a bump runs effects, which mount.
        if let Some(g) = generation {
            g.bump(&self.stamp);
        }
        self.pending.bump(&self.stamp);
    }

    /// Bundle `name`'s generation: what a mount from it by name follows.
    /// Absent, the pending counter (a bundle set later remounts it).
    fn generation_of_slot(&self, name: &str) -> u64 {
        let slot = self.bundles.borrow().iter().find(|s| s.name == name).map(|s| s.generation.clone());
        match slot {
            Some(g) => g.signal(&self.stamp).get(),
            None => self.pending.signal(&self.stamp).get(),
        }
    }

    /// Mount export `export` (a full export name) of bundle `name`, sandboxed
    /// or not, with encoded `args`.
    fn mount_export(&self, name: &str, export: &str, args: &[u8]) -> Result<Element, String> {
        let bundle = self.bundles.borrow().iter().find(|s| s.name == name).map(|s| s.bundle.clone());
        let bundle = bundle.ok_or_else(|| format!("no bundle `{name}` is installed"))?;
        let element = bundle.mount_remote(export, args).map_err(|e| e.to_string())?;
        // As `Loader::mount`: the tree keeps its bundle alive.
        runtime_world::on_scope_drop(move || drop(bundle));
        Ok(element)
    }

    /// Mount implementation `implementation` of point `P` from bundle
    /// `name`, with encoded props `args`; why not, when it can't.
    fn mount_point<P: PluginPoint>(&self, name: &str, implementation: &str, args: &[u8]) -> Result<Element, Unavailable> {
        let found = self.bundles.borrow().iter().find(|s| s.name == name).map(|s| {
            let offered = s.points.iter().any(|p| p.path == P::PATH);
            let export = s.bundle.points().iter().find(|e| e.point == P::PATH && e.name == implementation).cloned();
            (s.bundle.clone(), offered, export)
        });
        let Some((bundle, offered, export)) = found else {
            return Err(Unavailable::NoBundle { bundle: name.to_string() });
        };
        if let Some(reason) = bundle.stop_reason() {
            return Err(Unavailable::Stopped(reason));
        }
        if !offered {
            return Err(Unavailable::NotOffered { point: P::PATH.to_string() });
        }
        let Some(export) = export else {
            return Err(Unavailable::NoImplementation { point: P::PATH.to_string(), name: implementation.to_string() });
        };
        let app = params_of(&PointDef::of::<P>());
        let theirs: Vec<Param> = export.params.iter().map(|(name, shape)| Param { name: name.clone(), shape: shape.clone() }).collect();
        if !remote_bundle::manifest::params_match(&theirs, &app) {
            return Err(Unavailable::Shape {
                bundle: remote_bundle::manifest::param_list(&theirs),
                app: remote_bundle::manifest::param_list(&app),
            });
        }
        let element = bundle.mount_remote(&export.export, args).map_err(|e| match bundle.stop_reason() {
            Some(reason) => Unavailable::Stopped(reason),
            None => Unavailable::Failed(e.to_string()),
        })?;
        // As `Loader::mount`: the tree keeps its bundle alive.
        runtime_world::on_scope_drop(move || drop(bundle));
        Ok(element)
    }

    fn remove(&self, name: &str) -> bool {
        let removed = {
            let mut bundles = self.bundles.borrow_mut();
            bundles.iter().position(|s| s.name == name).map(|i| bundles.remove(i))
        };
        let Some(slot) = removed else { return false };
        self.changes.set(self.changes.get() + 1);
        // Its components remount: from another bundle providing them, or
        // as missing.
        slot.generation.bump(&self.stamp);
        true
    }

    /// When `bundle` panics while it is still `name`'s bundle, remount its
    /// components: the stopped bundle refuses the mounts, so each shows the
    /// panic message in its place (`__mount_remote`'s error text), and its
    /// old tree, whose callbacks can no longer reach the bundle, is torn
    /// down. A bundle a reload replaced can still panic late (a tree of it
    /// tearing down, a handler something kept); remounting the current
    /// bundle's components for that would throw away their state for
    /// nothing. Weak, so the listener doesn't keep its own bundle alive.
    fn watch(self: &Rc<Self>, name: &str, bundle: &Rc<KernelBundle>) {
        let weak = Rc::downgrade(self);
        let me = Rc::downgrade(bundle);
        let name = name.to_string();
        bundle.on_stop(move |reason| {
            let Some(loader) = weak.upgrade() else { return };
            let generation = loader
                .bundles
                .borrow()
                .iter()
                .find(|s| s.name == name && Weak::ptr_eq(&me, &Rc::downgrade(&s.bundle)))
                .map(|s| s.generation.clone());
            if let Some(g) = generation {
                loader.changes.set(loader.changes.get() + 1);
                // Told before the remount, outside every borrow: the app
                // may record it, or remove the bundle.
                let hook = loader.on_stopped.borrow().clone();
                if let Some(hook) = hook {
                    hook(&name, reason);
                }
                g.bump(&loader.stamp);
            }
        });
    }
}

impl Loader for BundleLoader {
    fn generation(&self) -> u64 {
        self.pending.signal(&self.stamp).get()
    }

    fn generation_of(&self, component: &str) -> u64 {
        match self.serving(component) {
            Some((_, g)) => g.signal(&self.stamp).get(),
            None => self.pending.signal(&self.stamp).get(),
        }
    }

    fn mount(&self, component: &str, args: &[u8]) -> Result<Element, String> {
        let Some((bundle, _)) = self.serving(component) else {
            let hook = self.on_missing.borrow().clone();
            return match hook {
                // Someone is fetching it: hold its place until a bundle
                // that provides it is set (`pending`).
                Some(hook) => {
                    hook(component);
                    Ok(runtime_vocabulary::glue::empty_absolute_view())
                }
                None => Err(format!("no installed bundle provides `{component}`")),
            };
        };
        let element = bundle
            .mount_remote(&format!("{}{component}", crate::kernel::REMOTE_EXPORT_PREFIX), args)
            .map_err(|e| e.to_string())?;
        // The tree calls back into the bundle that built it; keep that
        // bundle alive exactly as long as the tree, so a reload can swap the
        // current one while old trees tear down against their own.
        runtime_world::on_scope_drop(move || drop(bundle));
        Ok(element)
    }
}

/// One plugin-point implementation a loaded bundle offers
/// ([`RemoteApp::implementations`]).
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Implementation {
    /// The point's path (`module_path::Name`): compare with
    /// [`PluginPoint::PATH`].
    pub point: String,
    /// Its name, the bundle's own: what [`RemoteApp::mount`] takes.
    pub name: String,
    /// The point's parameters as the bundle was compiled against them.
    pub params: Vec<Param>,
}

/// Why a plugin point's implementation didn't mount: what a
/// [`PointMount::fallback`] is given. Its `Display` is a sentence for the
/// place it would have been.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Unavailable {
    /// No bundle by that name is installed (it mounts once one is set).
    NoBundle { bundle: String },
    /// The app doesn't offer this point to that bundle
    /// ([`Sandbox::points`], [`Options::points`]).
    NotOffered { point: String },
    /// The bundle has no implementation of the point by that name.
    NoImplementation { point: String, name: String },
    /// The bundle was compiled against other parameters for the point: it
    /// takes `bundle`, the app sends `app`.
    Shape { bundle: String, app: String },
    /// The bundle was stopped: why.
    Stopped(StopReason),
    /// It failed to mount otherwise (its tree didn't decode).
    Failed(String),
}

impl std::fmt::Display for Unavailable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Unavailable::NoBundle { bundle } => write!(f, "no bundle `{bundle}` is installed"),
            Unavailable::NotOffered { point } => write!(f, "the app doesn't offer `{point}` to this bundle"),
            Unavailable::NoImplementation { point, name } => write!(f, "the bundle has no `{name}` for `{point}`"),
            Unavailable::Shape { bundle, app } => {
                write!(f, "the bundle was built for another version of the point: it takes `{bundle}`, the app sends `{app}`")
            }
            Unavailable::Stopped(reason) => write!(f, "the bundle was stopped: {reason}"),
            Unavailable::Failed(msg) => f.write_str(msg),
        }
    }
}

/// A plugin point's implementation, ready to place
/// ([`RemoteApp::mount`]): an `Element` once given a
/// [`fallback`](Self::fallback), or as it is (`IntoElement`, so a `ui!`
/// child) with the standard error line where it can't mount.
pub struct PointMount {
    select: Rc<dyn Fn() -> u64>,
    build: Rc<dyn Fn() -> Result<Element, Unavailable>>,
    label: String,
}

impl PointMount {
    /// The element, showing `fallback(why)` in its place whenever the
    /// implementation can't mount: missing, not offered, built for another
    /// version of the point, or its bundle stopped or removed.
    pub fn fallback(self, fallback: impl Fn(&Unavailable) -> Element + 'static) -> Element {
        let (select, build) = (self.select, self.build);
        runtime_scene::dyn_keyed(move || select(), move |_| build().unwrap_or_else(|why| fallback(&why)))
    }
}

impl runtime_vocabulary::glue::IntoElement for PointMount {
    fn into_element(self) -> Element {
        let label = self.label.clone();
        self.fallback(move |why| runtime_vocabulary::builders::text().content(format!("⚠ plugin {label}: {why}")).build())
    }
}

/// A `ui!` child as it is: [`IntoElement`](runtime_vocabulary::glue::IntoElement).
impl runtime_vocabulary::glue::ChildList for PointMount {
    fn append_to(self, out: &mut Vec<Element>) {
        out.push(runtime_vocabulary::glue::IntoElement::into_element(self));
    }
}

/// The installed loader: its bundles, by name.
pub struct RemoteApp {
    loader: Rc<BundleLoader>,
}

/// An interpreter configured for bundles.
///
/// One per loaded bundle, never shared across reloads: a wasmi `Engine`
/// never frees the code it compiled (its code map only grows) until the
/// engine itself drops. A bundle's store holds its engine, so the code goes
/// when the last tree built from that bundle does. A shared engine kept
/// every reloaded bundle's code: ~750 KB per reload of the showcase.
pub fn engine() -> wasmi::Engine {
    let mut config = wasmi::Config::default();
    config.compilation_mode(wasmi::CompilationMode::LazyTranslation);
    wasmi::Engine::new(&config)
}

/// Load `wasm` and make it where this thread's `#[component(remote)]`
/// components mount from. The bundle may call no `#[host_fn]`s; see
/// [`install_with`].
pub fn install(wasm: &[u8]) -> Result<RemoteApp, String> {
    install_with(wasm, Vec::new())
}

/// [`install`], letting this and every later (reloaded) bundle call
/// `host_fns` — the app's allowlist, `[my_sdk::take_photo::export(), …]`.
/// A bundle calling anything else is refused at load, naming it.
pub fn install_with(wasm: &[u8], host_fns: Vec<runtime_vocabulary::remote::HostFnDef>) -> Result<RemoteApp, String> {
    install_with_options(wasm, Options { host_fns, ..Options::default() })
}

/// [`install`] with [`Options`]: the host functions bundles may call, and
/// the [`Trust`] they must pass (signatures). Every later
/// [`reload`](RemoteApp::reload) is held to the same options.
pub fn install_with_options(wasm: &[u8], options: Options) -> Result<RemoteApp, String> {
    let loader = BundleLoader::new(options);
    loader.set(DEFAULT_BUNDLE, wasm)?;
    install_loader(loader.clone());
    Ok(RemoteApp { loader })
}

/// A loader with no bundle yet: add them by name with [`RemoteApp::set`].
/// Each remote component mounts from the bundle that exports it. Until
/// one does, it shows an error in its place — or, with
/// [`RemoteApp::on_missing`], an empty placeholder while the app fetches
/// it.
pub fn install_empty(options: Options) -> RemoteApp {
    let loader = BundleLoader::new(options);
    install_loader(loader.clone());
    RemoteApp { loader }
}

impl RemoteApp {
    /// The linear memory of every bundle, in bytes
    /// ([`KernelBundle::memory_bytes`]).
    pub fn memory_bytes(&self) -> usize {
        self.loader.bundles.borrow().iter().map(|s| s.bundle.memory_bytes()).sum()
    }

    /// The first bundle's interpreter, weakly (tests: a replaced bundle's
    /// engine must go once nothing uses it).
    #[doc(hidden)]
    pub fn __engine(&self) -> wasmi::EngineWeak {
        self.loader.bundles.borrow().first().expect("a bundle").bundle.__engine()
    }

    /// How many times the loader's bundles changed (set, removed, stopped).
    /// Tests.
    #[doc(hidden)]
    pub fn __generation(&self) -> u64 {
        self.loader.changes.get()
    }

    /// Replace the bundle; every remote component it serves remounts from
    /// the new one. On `Err` (it doesn't load) the current bundle stays.
    pub fn reload(&self, wasm: &[u8]) -> Result<(), String> {
        self.loader.set(DEFAULT_BUNDLE, wasm)
    }

    /// Add bundle `name`, or replace it. The remote components it served
    /// remount from it, and so do mounted components no bundle provided
    /// before. The others keep running, state and all. Held to the same
    /// [`Options`] as every bundle: on `Err` nothing changes.
    pub fn set(&self, name: &str, wasm: &[u8]) -> Result<(), String> {
        self.loader.set(name, wasm)
    }

    /// Add bundle `name`, or replace it, under `sandbox` instead of the
    /// loader's [`Options`]: its own host functions and [`Trust`], what it
    /// may build and read, and its [`Limits`] (see [`Sandbox`]). It never
    /// serves the app's `#[component(remote)]`s, whatever it exports. On
    /// `Err` (it doesn't load: untrusted, calls a host function the sandbox
    /// doesn't list, or a release bundle names an app component outside
    /// it) nothing changes.
    pub fn set_sandboxed(&self, name: &str, wasm: &[u8], sandbox: Sandbox) -> Result<(), String> {
        self.loader.set_sandboxed(name, wasm, &sandbox)
    }

    /// Call `f` with a bundle's name and why when one of this loader's
    /// bundles is stopped (a panic, a fault, or, sandboxed, a limit). Its
    /// components then show the reason in their place; the app runs on.
    /// Called once per stopped bundle; a bundle already replaced by a
    /// reload isn't reported.
    pub fn on_stopped(&self, f: impl Fn(&str, &StopReason) + 'static) {
        *self.loader.on_stopped.borrow_mut() = Some(Rc::new(f));
    }

    /// Why bundle `name` is stopped, if it is.
    pub fn stop_reason(&self, name: &str) -> Option<StopReason> {
        self.loader.bundles.borrow().iter().find(|s| s.name == name).and_then(|s| s.bundle.stop_reason())
    }

    /// Mount export `export` of bundle `name` (sandboxed or not) with
    /// encoded props `args`, following the bundle: replaced, it remounts;
    /// stopped or removed, it shows why in its place. The mount every
    /// sandboxed bundle is reached through; tests use it directly.
    #[doc(hidden)]
    pub fn __mount_export(&self, name: &str, export: &str, args: Vec<u8>) -> Element {
        let (select, loader, name) = (self.loader.clone(), self.loader.clone(), name.to_string());
        let (export, select_name) = (export.to_string(), name.clone());
        runtime_scene::dyn_keyed(
            move || select.generation_of_slot(&select_name),
            move |_| match loader.mount_export(&name, &export, &args) {
                Ok(element) => element,
                Err(msg) => runtime_vocabulary::builders::text().content(format!("⚠ bundle `{name}`: {msg}")).build(),
            },
        )
    }

    /// The plugin-point implementations bundle `name` offers this app: each
    /// one of a point the app offers it ([`Sandbox::points`],
    /// [`Options::points`]), with the parameters the bundle was compiled
    /// against. Empty when there is no such bundle.
    ///
    /// One whose parameters differ from the app's point (built against an
    /// older or newer version of it) is listed, and won't mount
    /// ([`Unavailable::Shape`]): compare [`Implementation::params`] with
    /// [`PluginPoint::params`] to leave it out of a menu.
    pub fn implementations(&self, name: &str) -> Vec<Implementation> {
        let bundles = self.loader.bundles.borrow();
        let Some(slot) = bundles.iter().find(|s| s.name == name) else { return Vec::new() };
        slot.bundle
            .points()
            .iter()
            .filter(|e| slot.points.iter().any(|p| p.path == e.point))
            .map(|e| Implementation {
                point: e.point.clone(),
                name: e.name.clone(),
                params: e.params.iter().map(|(name, shape)| Param { name: name.clone(), shape: shape.clone() }).collect(),
            })
            .collect()
    }

    /// Mount implementation `implementation` of point `P` from bundle
    /// `bundle`, with `props`. Call it where a tree is being built (inside
    /// the app's world): the props' signals are handed to the bundle for as
    /// long as that scope lives.
    ///
    /// The element follows the bundle: replaced, it remounts from the new
    /// one with the same props (the app's signals keep their values); not
    /// installed yet, it mounts when it is set; stopped or removed, it
    /// shows why. Where it can't mount ([`Unavailable`]) it shows the
    /// standard error line, or the [`fallback`](PointMount::fallback).
    pub fn mount<P: PluginPoint>(&self, bundle: &str, implementation: &str, props: P::Props) -> PointMount {
        let mut args = Vec::new();
        let mut keep = runtime_vocabulary::remote::host::Keep::new();
        P::send(&props, &mut args, &mut keep);
        // The exports live exactly as long as the scope mounting it.
        runtime_world::on_scope_drop(move || drop(keep));
        let label = format!("`{bundle}` `{implementation}`");
        let (loader, bundle, implementation) = (self.loader.clone(), bundle.to_string(), implementation.to_string());
        PointMount {
            select: {
                let (loader, bundle) = (loader.clone(), bundle.clone());
                Rc::new(move || loader.generation_of_slot(&bundle))
            },
            build: Rc::new(move || loader.mount_point::<P>(&bundle, &implementation, &args)),
            label,
        }
    }

    /// The bundle `name`, for tests that look inside it (its fuel, its
    /// counts).
    #[doc(hidden)]
    pub fn __bundle(&self, name: &str) -> Option<Rc<KernelBundle>> {
        self.loader.bundles.borrow().iter().find(|s| s.name == name).map(|s| s.bundle.clone())
    }

    /// Remove bundle `name`; its components remount from another bundle
    /// that provides them, or as missing. `false` when there is none.
    pub fn remove(&self, name: &str) -> bool {
        self.loader.remove(name)
    }

    /// The bundles' names, in the order they were added.
    pub fn bundles(&self) -> Vec<String> {
        self.loader.bundles.borrow().iter().map(|s| s.name.clone()).collect()
    }

    /// Whether a bundle provides remote component `component`
    /// (`module_path::Name`).
    pub fn provides(&self, component: &str) -> bool {
        self.loader.serving(component).is_some()
    }

    /// Call `f` with each remote component that mounts while no bundle
    /// provides it, and show an empty placeholder in its place instead of
    /// an error: an app that downloads bundles on demand fetches it, then
    /// [`set`](Self::set)s it, and the component mounts from it.
    pub fn on_missing(&self, f: impl Fn(&str) + 'static) {
        *self.loader.on_missing.borrow_mut() = Some(Rc::new(f));
    }
}

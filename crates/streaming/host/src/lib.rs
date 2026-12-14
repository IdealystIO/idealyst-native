//! Load remote components' bundles into the app.
//!
//! A remote bundle is the app's own Rust — `#[component(remote)]`
//! components, built for wasm32 with `--cfg idealyst_stream_guest` — run
//! under wasmi. Its reactive kernel is runtime-world's BRIDGED engine, so
//! every signal, effect, scope and context value it creates lives in the
//! app's ONE graph, and its trees cross through runtime-vocabulary's
//! element codec to be realized by the app's own registry and backend.
//!
//! - [`kernel`]: the host side of the kernel bridge over wasm
//!   ([`kernel::KernelBundle`]) — instantiation, the `idealyst_kernel`
//!   imports, `#[host_fn]` linking, mounting a remote component.
//! - [`remote`]: the loader `#[component(remote)]` mounts from
//!   ([`remote::install`], [`remote::install_with`], [`remote::RemoteApp`]).
//! - [`fetch`]: a minimal HTTP GET for pulling a bundle from `stream-serve`
//!   (native only; a web app fetches with its own client).
//!
//! The same loader runs on every target, web included: wasmi is compiled
//! into the app, so a bundle is interpreted the same way, under the same
//! limits, in a browser as on a phone or desktop.
//!
//! A bundle from someone else runs sandboxed
//! ([`remote::RemoteApp::set_sandboxed`], [`remote::Sandbox`]): its own host
//! functions, trust, components, context and primitives, and fuel, memory,
//! stack and app-side limits; over a limit it is stopped with a
//! [`StopReason`].
//!
//! See `crates/streaming/README.md` for the design and its measurements.

/// A plain `http://` GET for development servers. Native only: a web app
/// fetches a bundle's bytes with its own HTTP client.
#[cfg(not(target_arch = "wasm32"))]
pub mod fetch;
/// The kernel bridge over wasm (host side): a bundle's reactive kernel on
/// this app's graph.
pub mod kernel;
pub mod remote;

/// Why a bundle was refused at load. Every check runs before any bundle
/// code does.
#[derive(Debug)]
#[non_exhaustive]
pub enum LoadError {
    /// Not valid wasm, or instantiation failed (e.g. it imports a kernel
    /// function this app does not define, or lacks a required export).
    Wasm(wasmi::Error),
    /// The bundle calls host functions this app does not export (or does
    /// not allow bundles to call).
    MissingHostFunctions(Vec<String>),
    /// Both sides have the host function, with different signatures.
    IncompatibleHostFunctions(Vec<HostFnMismatch>),
    /// The bundle encodes values differently from this app: it was built
    /// against another version of the framework's codec (`None`: one from
    /// before bundles reported it).
    IncompatibleCodec { app: u32, bundle: Option<u32> },
    /// The app's [`Trust`](remote_bundle::Trust) refused the bundle: it
    /// isn't signed, is signed by a key the app doesn't trust, or was
    /// changed after signing.
    Untrusted(remote_bundle::TrustError),
    /// The bundle needs what this app doesn't have: a component, a prop, a
    /// host function, or one that crosses differently (its requires
    /// section, checked against [`remote::provides`]). Each problem named.
    Incompatible(Vec<remote_bundle::Problem>),
    /// The bundle is loaded under a sandbox, and its release build names app
    /// components the sandbox doesn't allow. Each one named.
    Denied(Vec<String>),
    /// The bundle implements one plugin point twice under the same name
    /// (`point \`name\``, each named): a mount by that name couldn't tell
    /// which.
    DuplicateImplementations(Vec<String>),
}

impl std::fmt::Display for LoadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LoadError::Wasm(e) => write!(f, "bundle failed to load: {e}"),
            LoadError::MissingHostFunctions(names) => {
                write!(f, "bundle calls host functions this app does not export: {}", names.join(", "))
            }
            LoadError::Untrusted(e) => write!(f, "bundle refused: {e}"),
            LoadError::Incompatible(problems) => {
                let list: Vec<String> = problems.iter().map(|p| p.to_string()).collect();
                write!(f, "bundle needs what this app doesn't have: {}", list.join("; "))
            }
            LoadError::Denied(components) => {
                write!(f, "bundle builds app components its sandbox doesn't allow: {}", components.join(", "))
            }
            LoadError::DuplicateImplementations(list) => {
                write!(f, "bundle implements a plugin point twice under one name: {}", list.join(", "))
            }
            LoadError::IncompatibleCodec { app, bundle } => {
                let bundle = bundle.map_or_else(|| "1 (unreported)".to_string(), |v| v.to_string());
                write!(f, "bundle was built with codec version {bundle}, this app reads version {app}: rebuild the bundle against this app's framework version")
            }
            LoadError::IncompatibleHostFunctions(list) => {
                write!(f, "bundle calls host functions whose signature changed: ")?;
                for (i, m) in list.iter().enumerate() {
                    if i > 0 {
                        write!(f, ", ")?;
                    }
                    write!(f, "{} (app {:016x}, bundle {:016x})", m.path, m.app_schema, m.bundle_schema)?;
                }
                Ok(())
            }
        }
    }
}

impl std::error::Error for LoadError {}

impl From<wasmi::Error> for LoadError {
    fn from(e: wasmi::Error) -> Self {
        LoadError::Wasm(e)
    }
}

/// Why a bundle was stopped. A stopped bundle is never called again: its
/// components show the reason in their place, its async host calls are
/// dropped (cancelled, for a sandboxed bundle), and the app runs on.
///
/// Only a sandboxed bundle (`remote::RemoteApp::set_sandboxed`) has limits
/// and quotas; any bundle can panic or send the app something it can't use.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum StopReason {
    /// It panicked (or trapped): the bundle's panic message when it kept one.
    Panic(String),
    /// One call into it ran past its sandbox's fuel: a loop that doesn't end,
    /// or work far bigger than the limit allows.
    OutOfFuel,
    /// It grew its linear memory past its sandbox's limit.
    Memory,
    /// It recursed past its sandbox's stack limit.
    Stack,
    /// It went over one of its sandbox's quotas on what it holds in the app:
    /// `"signals"` (signals, memos, effects and context provisions),
    /// `"callbacks"` (handlers,
    /// getters and builders the app holds for it) or `"async calls"`
    /// (host calls in flight).
    Quota(&'static str),
    /// It asked the app for something invalid, or sent what the app can't
    /// read: a malformed reply, a handle that isn't its, a reply over the
    /// sandbox's size limit.
    Fault(String),
}

impl std::fmt::Display for StopReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            StopReason::Panic(msg) | StopReason::Fault(msg) => f.write_str(msg),
            StopReason::OutOfFuel => f.write_str("it ran past its fuel limit (a loop that never ends?)"),
            StopReason::Memory => f.write_str("it grew past its memory limit"),
            StopReason::Stack => f.write_str("it recursed past its stack limit"),
            StopReason::Quota(what) => write!(f, "it went over its {what} quota"),
        }
    }
}

/// A host function both sides have, with different signature fingerprints.
#[derive(Debug, Clone, PartialEq)]
pub struct HostFnMismatch {
    pub path: String,
    pub app_schema: u64,
    pub bundle_schema: u64,
}

//! Ambient context that follows a reactive region into its later
//! realizations.
//!
//! A `Dyn` / `Keyed` region realizes its content twice over: once
//! synchronously at mount, inside whatever ambient state the enclosing
//! handlers set up, and again on every later driver-effect run — a branch
//! swap, a new keyed row — when that ambient state is long gone. Anything a
//! mount handler reads from a thread-local "where am I being mounted" stack
//! reads it EMPTY on those later runs.
//!
//! The robot registry's parent stack is that kind of ambient state:
//! without this seam every element a region re-realized registered as a
//! detached root, and `find_all` returned a form step's inputs in
//! recycled-slot order instead of screen order (pinned by the vocabulary's
//! `regression_find_all_is_document_order_across_branch_swaps` and this
//! crate's `regression_region_rerealize_reenters_mount_time_context`).
//!
//! The seam is generic so the scene takes no dependency on any consumer:
//! a provider installed with [`install_region_context`] is asked for a
//! [`RegionScope`] when a region is CREATED (mount time, ambient state
//! intact), and the region runs every realize of its content inside it.
//!
//! The kernel's context frame is captured the same way, built in: a
//! region rebuilt later `inject`s what was provided around it, not what
//! was provided most recently anywhere (see `runtime_world::provide`).

use std::cell::RefCell;
use std::rc::Rc;

/// Re-enter a captured ambient context around `f`. Must call `f` exactly
/// once.
pub type RegionScope = Rc<dyn Fn(&mut dyn FnMut())>;

type Provider = Rc<dyn Fn() -> RegionScope>;

runtime_tls::thread_local! {
    static PROVIDERS: RefCell<Vec<Provider>> = const { RefCell::new(Vec::new()) };
}

/// Install a capture provider for this thread. Called at region creation;
/// the scope it returns wraps each realize of that region's content.
/// Providers accumulate (each consumer installs its own once) and nest in
/// installation order.
pub fn install_region_context(provider: impl Fn() -> RegionScope + 'static) {
    PROVIDERS.with(|p| p.borrow_mut().push(Rc::new(provider)));
}

/// What one region captured: the context frame around it, and each
/// provider's scope, outermost first.
#[derive(Clone, Default)]
pub(crate) struct CapturedRegion {
    context: runtime_world::ContextFrame,
    scopes: Vec<RegionScope>,
}

/// Capture the context frame and every installed provider's context.
/// Cheap when no provider is installed (two thread-local reads, no
/// allocation).
pub(crate) fn capture() -> CapturedRegion {
    let providers = PROVIDERS.with(|p| p.borrow().clone());
    CapturedRegion {
        context: runtime_world::context_frame(),
        scopes: providers.iter().map(|p| p()).collect(),
    }
}

impl CapturedRegion {
    /// Run `f` inside the captured context frame and every captured scope.
    pub(crate) fn enter<R>(&self, f: impl FnOnce() -> R) -> R {
        self.context.enter(|| enter_from(&self.scopes, f))
    }
}

fn enter_from<R>(scopes: &[RegionScope], f: impl FnOnce() -> R) -> R {
    let Some((first, rest)) = scopes.split_first() else {
        return f();
    };
    let mut f = Some(f);
    let mut out = None;
    first(&mut || {
        if let Some(f) = f.take() {
            out = Some(enter_from(rest, f));
        }
    });
    out.expect("a RegionScope must invoke the closure it is given")
}

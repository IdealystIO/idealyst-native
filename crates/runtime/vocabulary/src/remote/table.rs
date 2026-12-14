//! The app's registrations bundles reach by name: the app components they
//! may build ([`AppComponent`]), the values they may name by key
//! ([`KeyedEntry`]), the context types they may `inject`
//! ([`ContextEntry`]), and the `#[component(remote)]`s the app mounts from
//! a bundle ([`RemoteMount`]).
//!
//! Each `#[component]`, keyed axis value and `#[derive(Remote)]` context
//! registers itself where it is declared, and every reader here sees the
//! whole set. How the set is gathered depends on the target:
//!
//! - **Natively** each registration is a `linkme` element, so the link
//!   builds the set ([`host::APP_COMPONENTS`], [`host::KEYED`],
//!   [`super::REMOTE_CONTEXTS`], [`host::REMOTE_MOUNTS`]).
//! - **On wasm32** `linkme` has no support, so each registration is an
//!   exported function instead, named [`TABLE_PREFIX`]`<kind>__…`, returning
//!   its entry. An exported function survives the link (dead-code removal,
//!   LTO and wasm-split keep exports), but nothing can list a module's
//!   exports from inside it, so the app's `main` installs a table naming
//!   them ([`install`]). `idealyst build/dev --web` writes that table from
//!   the exports of the module it just linked and `idealyst::entry!`
//!   includes it (`IDEALYST_REMOTE_TABLE`); a host booting without `entry!`
//!   (a test) calls [`install`] itself. Until a table is installed a
//!   bundle reaches no app component, keyed value or context, and says so
//!   where it asked.
//!
//! A web app never mounts its own `#[component(remote)]` from a bundle (it
//! compiles the body in), so [`remote_mounts`] is empty there.

use std::collections::HashMap;

use super::host::{AppComponent, KeyedEntry, RemoteMount};
use super::ContextEntry;

/// The prefix of every exported registration on wasm32. After it comes the
/// kind (`component`, `keyed`, `context`), `__`, a hash of the file it is
/// declared in, `__`, then the path it is registered under
/// (`module_path::Name`; `__remote_table_entry!`).
pub const TABLE_PREFIX: &str = "__idealyst_table_";

/// The kinds of registration, as they follow [`TABLE_PREFIX`].
pub const KIND_COMPONENT: &str = "component";
pub const KIND_KEYED: &str = "keyed";
pub const KIND_CONTEXT: &str = "context";

/// Every app component bundles may build.
pub fn app_components() -> Vec<&'static AppComponent> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        super::host::APP_COMPONENTS.iter().collect()
    }
    #[cfg(target_arch = "wasm32")]
    {
        web::with(|t| t.components.clone())
    }
}

/// Every keyed value bundles may name.
pub fn keyed() -> Vec<&'static KeyedEntry> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        super::host::KEYED.iter().collect()
    }
    #[cfg(target_arch = "wasm32")]
    {
        web::with(|t| t.keyed.clone())
    }
}

/// Every context type offered to bundles.
pub fn contexts() -> Vec<&'static ContextEntry> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        super::REMOTE_CONTEXTS.iter().collect()
    }
    #[cfg(target_arch = "wasm32")]
    {
        web::with(|t| t.contexts.clone())
    }
}

/// Every `#[component(remote)]` the app mounts from a bundle. Empty on
/// wasm32, where such a component compiles its body in.
pub fn remote_mounts() -> Vec<&'static RemoteMount> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        super::host::REMOTE_MOUNTS.iter().collect()
    }
    #[cfg(target_arch = "wasm32")]
    {
        Vec::new()
    }
}

/// The app component registered as `name` (`module_path::Name`).
pub(crate) fn app_component(name: &str) -> Option<&'static AppComponent> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        runtime_tls::thread_local! {
            static BY_NAME: HashMap<&'static str, &'static AppComponent> = index_components(super::host::APP_COMPONENTS.iter());
        }
        BY_NAME.with(|m| m.get(name).copied())
    }
    #[cfg(target_arch = "wasm32")]
    {
        web::with(|t| t.by_name.get(name).copied())
    }
}

/// The maker of the value registered as `T` under `key`.
pub(crate) fn keyed_make(ty: std::any::TypeId, key: &str) -> Option<fn() -> Box<dyn std::any::Any>> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        runtime_tls::thread_local! {
            static BY_KEY: HashMap<(std::any::TypeId, &'static str), Make> = index_keyed(super::host::KEYED.iter());
        }
        BY_KEY.with(|m| m.get(&(ty, key)).copied())
    }
    #[cfg(target_arch = "wasm32")]
    {
        web::with(|t| t.by_key.get(&(ty, key)).copied())
    }
}

type Make = fn() -> Box<dyn std::any::Any>;

fn index_components<'a>(all: impl Iterator<Item = &'a AppComponent>) -> HashMap<&'static str, &'a AppComponent> {
    all.map(|c| (c.name, c)).collect()
}

fn index_keyed<'a>(all: impl Iterator<Item = &'a KeyedEntry>) -> HashMap<(std::any::TypeId, &'static str), Make> {
    all.map(|e| (((e.ty)(), (e.key)()), e.make)).collect()
}

/// Install the app's registrations on wasm32 (see the module docs): what
/// each registration export returned. Replaces any table installed before,
/// so a test can install its own; if a loader already offered the app's
/// contexts to bundles, the new table's contexts replace them.
#[cfg(target_arch = "wasm32")]
pub fn install(
    components: &[&'static AppComponent],
    keyed: &[&'static KeyedEntry],
    contexts: &[&'static ContextEntry],
) {
    web::install(web::Table::new(components.to_vec(), keyed.to_vec(), contexts.to_vec()));
    super::host::reexport_contexts();
}

#[cfg(target_arch = "wasm32")]
mod web {
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::rc::Rc;

    use super::{AppComponent, ContextEntry, KeyedEntry, Make};

    pub(super) struct Table {
        pub(super) components: Vec<&'static AppComponent>,
        pub(super) keyed: Vec<&'static KeyedEntry>,
        pub(super) contexts: Vec<&'static ContextEntry>,
        pub(super) by_name: HashMap<&'static str, &'static AppComponent>,
        pub(super) by_key: HashMap<(std::any::TypeId, &'static str), Make>,
    }

    impl Table {
        pub(super) fn new(
            components: Vec<&'static AppComponent>,
            keyed: Vec<&'static KeyedEntry>,
            contexts: Vec<&'static ContextEntry>,
        ) -> Self {
            let by_name = super::index_components(components.iter().copied());
            let by_key = super::index_keyed(keyed.iter().copied());
            Table { components, keyed, contexts, by_name, by_key }
        }
    }

    runtime_tls::thread_local! {
        static TABLE: RefCell<Rc<Table>> = RefCell::new(Rc::new(Table::new(Vec::new(), Vec::new(), Vec::new())));
    }

    pub(super) fn install(table: Table) {
        TABLE.with(|t| *t.borrow_mut() = Rc::new(table));
    }

    /// Read the table. The `Rc` is cloned out first, so `f` may call back
    /// into anything here (an entry's `build` reaching another component)
    /// without holding the cell.
    pub(super) fn with<R>(f: impl FnOnce(&Table) -> R) -> R {
        let table = TABLE.with(|t| t.borrow().clone());
        f(&table)
    }
}

/// The table `idealyst build/dev --web` writes, and the function
/// `idealyst::entry!` calls from `main` to install it:
///
/// ```ignore
/// runtime_vocabulary::__remote_table! {
///     components: ["__idealyst_table_component__1a2b3c4d5e6f7a8b__app::Card"],
///     keyed: [],
///     contexts: [],
/// }
/// ```
///
/// declares each name as an `extern "Rust"` function (the registration
/// `__remote_table_entry!` exported under that name; a string, since the
/// name holds the item's path) and defines `fn __idealyst_remote_table()`
/// passing what they return to [`install`]. A name no linked crate exports
/// is a link error, which is why the build writes the table from the linked
/// module's own exports.
#[cfg(target_arch = "wasm32")]
#[macro_export]
#[doc(hidden)]
macro_rules! __remote_table {
    (components: [$($c:literal),* $(,)?], keyed: [$($k:literal),* $(,)?], contexts: [$($x:literal),* $(,)?] $(,)?) => {
        fn __idealyst_remote_table() {
            // SAFETY: each name is a registration export `#[component]`,
            // an axis value or `#[derive(Remote)]` defined with exactly this
            // signature (`__remote_table_entry!`); the build read the names
            // from the module it linked.
            unsafe {
                $crate::remote::table::install(
                    &[$( $crate::__remote_table!(@get $c, $crate::remote::host::AppComponent) ),*],
                    &[$( $crate::__remote_table!(@get $k, $crate::remote::host::KeyedEntry) ),*],
                    &[$( $crate::__remote_table!(@get $x, $crate::remote::ContextEntry) ),*],
                );
            }
        }
    };
    // One registration: its export, imported under a local name.
    (@get $name:literal, $ty:ty) => {{
        #[allow(improper_ctypes)]
        unsafe extern "Rust" {
            #[link_name = $name]
            fn __registration() -> &'static $ty;
        }
        __registration()
    }};
}

//! # runtime-vocabulary — capability traits and the built-in primitive
//! vocabulary
//!
//! - [`caps`] — one Ops trait per primitive family. Every backend
//!   implements [`runtime_scene::Host`] plus the Ops traits directly;
//!   `tests/caps_conformance.rs` drives the whole surface over `host-mock`.
//! - [`prims`] — one payload struct per primitive (props:
//!   `runtime_world::Value<T>` for reactive-capable props, `Rc<dyn Fn>`
//!   for callbacks, plain fields for inert config).
//! - [`builders`] — the `ui!` contract: `view() -> ViewBuilder`, props
//!   as methods, `.child(...)` with closure children as structural
//!   holes, `.build() -> runtime_scene::Element`.
//! - [`handlers`] — generic mount fns bounded on exactly the caps they
//!   use. [`handlers::register_builtins`] installs every builtin
//!   primitive; [`handlers::register_builtins_with`] takes a
//!   [`BuiltinSet`] to install a subset.
//! - [`style_attach`] — the shared style service
//!   ([`style_attach::StyleProp`]: static, cohort, dynamic, signal-class
//!   and preminted sheet paths, plus the [`style_attach::on_teardown`]
//!   probe); [`theme`] owns the per-world token/version/cohort model.
//!   Known style gaps are listed in `style_attach`'s module docs.
//! - [`glue`] — the emission surface `ui!` / `#[component]` /
//!   `stylesheet!` target: the macros emit absolute `::runtime_core::…`
//!   paths and rewrite their heads to `::runtime_vocabulary::glue::…`
//!   (`runtime-macros-expand/src/new_core.rs`).
//!
//! Backend call streams are pinned by `crates/dev/scene-parity`'s
//! full-op golden suite.
//!
//! ## Not supported by the macro lowering
//!
//! - The virtualizer `for i in count_method(sig)` sugar: it needs the
//!   structured generator-backend `Derived<usize>` count binding, which
//!   no current backend consumes. `ui!` fails with a compile error
//!   pointing at `flat_list(...)` / keyed `for`.
//! - Structured generator-backend bindings in general (`Derived`
//!   metadata, switch wire metadata): the same author shapes lower to the
//!   equivalent closure forms — same observable reactivity, no wire
//!   metadata.
//!
//! Other known gap: native container-query feedback has no
//! container-width signal (see `style_attach`).
//!
//! ## Node associated type
//!
//! Every Ops trait is a subtrait of [`runtime_scene::Host`], so
//! `Self::Node` is Host's associated node type — declared exactly once
//! and shared by every Ops trait. A generic handler bounds on what it
//! needs (`fn mount_text<B: TextOps + StyleOps>(…) -> B::Node`) and the
//! node types unify through the common supertrait. Host additionally
//! requires `Node: Clone + 'static` and `Self: 'static` — structural
//! regions retain node handles across effect fires.
//!
//! ## Cross-trait defaults
//!
//! A default that calls a method of *another* Ops trait is expressed as a
//! supertrait bound, so a backend that overrides nothing still gets it:
//!
//! - `caps::ExternalOps` is the supertrait of every `create_*` whose
//!   default renders the `missing_primitive_placeholder` (image, icon,
//!   text-input, toggle, slider, activity, virtualizer, grid, graphics,
//!   portal, navigator) — a primitive the backend didn't compile in
//!   degrades to a placeholder instead of failing.
//! - `caps::ViewOps` is the supertrait of defaults that lower to
//!   `create_view` (pressable, link, presence placeholder, document
//!   `create_element`).
//! - `caps::ButtonOps: TextOps` because `update_button_label`'s default
//!   lowers to `update_text`.
//! - Defaults that call methods *within the same trait*
//!   (`create_styled_text` → `create_text`, `apply_styled_variants` →
//!   `apply_styled_states` → `apply_style`, `note_virtualizer_binding` →
//!   `note_repeat_binding`, `execute_batch_with_attach` →
//!   `execute_batch` + `Host::insert_many`, `apply_scroll_view_safe_area_inset`
//!   → `apply_safe_area_padding`, `missing_primitive_placeholder` →
//!   `create_external`) need no extra bound.
//!
//! ## Where the caps signatures' types live
//!
//! The prop/data types the caps signatures reference (`StyleRules`,
//! `AccessibilityProps`, `TouchHandler`, the handler aliases, the
//! `primitives::*` payloads, the handle types, …) all live in
//! `runtime-shared`. This crate does not depend on the author-facing
//! `runtime-core` root; `runtime-core` re-exports this crate's `glue`.

// The primitives' accessibility props, live parts included.
pub mod a11y_prop;
// `resource()` / `mutation()` (feature `async-driver`).
#[cfg(feature = "async-driver")]
pub mod async_reactive;
// The trigger policies `mutation` / `async_reducer` share (`Concurrency`).
#[cfg(feature = "async-driver")]
pub mod async_runs;
// The generic active-theme stash (`install_theme` / `active_theme`).
pub mod active_theme;
pub mod backend;
pub mod builders;
pub mod callback_guard;
pub mod caps;
/// The choice-type marker `#[component(declarative)]` checks (always on).
pub mod declarative;
pub mod glue;
// `glue::primitives::lazy` lives in its own file (re-exported into the
// inline `glue::primitives` module — the canonical path) — the
// `#[component(lazy)]` emission surface.
#[doc(hidden)]
pub mod glue_lazy;
pub mod handle;
pub mod handlers;
/// Picking one file of an image's `srcset` for a backend that shows one
/// `src` (`mount_image`).
mod image_sources;
/// The bounds generic `#[host_fn]`s are written against (`Key`, `Opaque`,
/// `Numeric`). In every build: such a function compiles with or without
/// remote components.
pub mod host_types;
pub mod prims;
/// Component previews with prop controls: the builder path under
/// `design-live`, the docs' catalog parts under `previews` too (see the
/// module docs).
#[cfg(feature = "design-live")]
pub mod previews;
pub mod component_set;
pub use component_set::ComponentSet;
#[cfg(feature = "remote")]
pub mod remote;

// `#[plugin_point]` / `#[implements]` where there is no remote module
// (`remote` off): the props struct and the point's type stay, with nothing
// to cross. The real expansions are in `remote::point`.
#[cfg(not(feature = "remote"))]
#[macro_export]
#[doc(hidden)]
macro_rules! __plugin_point {
    ($($t:tt)*) => {};
}
#[cfg(not(feature = "remote"))]
#[macro_export]
#[doc(hidden)]
macro_rules! __point_check {
    ($($t:tt)*) => {};
}

/// `#[component]`'s emission for this build: a remote bundle build (the
/// vocabulary's `idealyst_stream_guest`), where an app component's body is
/// replaced by an import of the app's copy, or any other build. Chosen by
/// the VOCABULARY's flag, so a crate using `#[component]` declares no cfg
/// (an emitted `#[cfg(idealyst_stream_guest)]` warned in every such crate).
///
/// Two shapes. `bundle: { .. } app: { .. }` splices the chosen side's
/// contents, so it works in item position. `bundle: { .. } app_expr: { .. }`
/// is for expression position (a component's body): outside a bundle build
/// it hands the app brace group back whole, as a block expression.
/// Matching a group as ONE `tt` costs the same for a 10-token body as for a
/// 10 000-token one; the `$($a:tt)*` form walks every token it keeps or
/// skips, so each arm takes the side it drops as one `tt` too.
#[cfg(idealyst_stream_guest)]
#[macro_export]
#[doc(hidden)]
macro_rules! __remote_guest_split {
    (bundle: { $($b:tt)* } app_expr: $a:tt) => { $($b)* };
    (bundle: { $($b:tt)* } app: $a:tt) => { $($b)* };
}
#[cfg(not(idealyst_stream_guest))]
#[macro_export]
#[doc(hidden)]
macro_rules! __remote_guest_split {
    (bundle: $b:tt app_expr: $a:tt) => { $a };
    (bundle: $b:tt app: { $($a:tt)* }) => { $($a)* };
}

/// One `stylesheet!` rule field, `field: __rule(value)`: `Some(value.into())`,
/// spelled once here rather than at every rule of every sheet.
#[doc(hidden)]
#[inline(always)]
pub fn __rule<T, U: ::core::convert::Into<T>>(value: U) -> ::core::option::Option<T> {
    ::core::option::Option::Some(value.into())
}

/// `IntoStyleProp` for a `stylesheet!` with no axes and no overrides: its one
/// preminted class, or the live sheet. Inlined so `preminted`, a constant at the
/// call site, removes the sheet and all its rules from a preminted build.
#[doc(hidden)]
#[inline(always)]
pub fn __plain_sheet_prop(
    preminted: bool,
    class: &'static str,
    sheet: fn() -> ::std::rc::Rc<glue::StyleSheet>,
) -> glue::StyleProp {
    if preminted {
        glue::StyleProp::Preminted {
            inline: ::core::option::Option::None,
            class: ::std::borrow::Cow::Borrowed(class),
            overrides: ::core::option::Option::None,
        }
    } else {
        glue::StyleProp::Sheet(::std::boxed::Box::new(glue::StyleApplication::new(sheet())))
    }
}

/// The struct-update base of a `ui!` component call: `Props { .., ..__defaults() }`
/// is `<Props as BuildElement>::defaults()` with the type inferred from the literal.
#[doc(hidden)]
#[inline(always)]
pub fn __defaults<P: glue::BuildElement>() -> P {
    P::defaults()
}

/// A closure literal's prop field, by its type: `ui!` assigns a closure
/// literal written for a component prop as
/// `p.f = (&&__closure_slot(&p.f)).__closure_prop(closure)`, after the
/// struct literal, instead of `f: (closure).into()` inside it.
///
/// `.into()` gives a closure no expected signature, and no `From<closure>`
/// exists for a handler field's `Rc<dyn Fn(A) -> R>`, so `on_change =
/// move |id| …` failed (E0277), and a parameter the body calls a method
/// on failed first (E0282, "type annotations needed"). Naming the field
/// by reference pins its type before the closure is checked: a handler
/// field selects [`__ViaHandler`], whose `F: Fn(A) -> R` bound gives the
/// closure its parameter types, and every other field falls through
/// (one autoref step later) to [`__ViaInto`], the `.into()` it always
/// had (a `Reactive<T>` from `move || …`, a slot type's `From<F>`).
///
/// `N` is how the closure takes its arguments ([`__Args0`] and friends),
/// which picks how it fills an [`Event`](event::Event): `|x, y|` gets a
/// tuple payload field by field and `|p|` gets it whole. A callback field
/// (`Rc<dyn Fn…>`) has one signature, so it ignores `N`.
#[doc(hidden)]
pub struct __ClosureSlot<T, N = __ArgsAny>(::core::marker::PhantomData<fn() -> (T, N)>);

/// The slot macros released before `Event` emit.
#[doc(hidden)]
#[inline(always)]
pub fn __closure_slot<T>(_field: &T) -> __ClosureSlot<T> {
    __ClosureSlot(::core::marker::PhantomData)
}

/// The slot `ui!` / `jsx!` emit, with the closure's argument count
/// (`__closure_slot_of::<__Args2, _>(&p.on_moved)`).
#[doc(hidden)]
#[inline(always)]
pub fn __closure_slot_of<N, T>(_field: &T) -> __ClosureSlot<T, N> {
    __ClosureSlot(::core::marker::PhantomData)
}

/// A closure whose argument count wasn't looked at.
#[doc(hidden)]
pub struct __ArgsAny;
/// `move || …`
#[doc(hidden)]
pub struct __Args0;
/// `move |v| …`, `move |(x, y)| …`
#[doc(hidden)]
pub struct __Args1;
/// `move |x, y| …`
#[doc(hidden)]
pub struct __Args2;
/// `move |x, y, z| …`
#[doc(hidden)]
pub struct __Args3;

/// A closure literal into a handler field ([`__ClosureSlot`]).
#[doc(hidden)]
pub trait __ViaHandler<F> {
    type Field;
    fn __closure_prop(self, f: F) -> Self::Field;
}

/// A closure literal into any other field: `.into()` ([`__ClosureSlot`]).
#[doc(hidden)]
pub trait __ViaInto<F> {
    type Field;
    fn __closure_prop(self, f: F) -> Self::Field;
}

impl<F: Into<T>, T, N> __ViaInto<F> for &__ClosureSlot<T, N> {
    type Field = T;
    #[inline(always)]
    fn __closure_prop(self, f: F) -> T {
        f.into()
    }
}

/// `Rc<dyn Fn(args) -> R>` and `Option<…>` of it, for each arity up to
/// three, made with [`handle::handle`]: an inline closure prop is owned by
/// the component whose build wrote it, so state it creates when it runs
/// lives as long as that component (the handle module docs). A handler
/// taking a reference (`Rc<dyn Fn(&KeyEvent) -> …>`) is higher-ranked and
/// matches none of these: it keeps `.into()`, so its closure is still made
/// with `Rc::new`.
macro_rules! closure_handler_slots {
    ($($arg:ident),*) => {
        impl<F, N, R: 'static, $($arg: 'static),*> __ViaHandler<F> for &&__ClosureSlot<::std::rc::Rc<dyn Fn($($arg),*) -> R>, N>
        where
            F: Fn($($arg),*) -> R + 'static,
        {
            type Field = ::std::rc::Rc<dyn Fn($($arg),*) -> R>;
            #[inline(always)]
            fn __closure_prop(self, f: F) -> Self::Field {
                handle::handle::<($($arg,)*), F>(f)
            }
        }
        impl<F, N, R: 'static, $($arg: 'static),*> __ViaHandler<F> for &&__ClosureSlot<Option<::std::rc::Rc<dyn Fn($($arg),*) -> R>>, N>
        where
            F: Fn($($arg),*) -> R + 'static,
        {
            type Field = Option<::std::rc::Rc<dyn Fn($($arg),*) -> R>>;
            #[inline(always)]
            fn __closure_prop(self, f: F) -> Self::Field {
                Some(handle::handle::<($($arg,)*), F>(f))
            }
        }
    };
}
closure_handler_slots!();
closure_handler_slots!(A);
closure_handler_slots!(A, B);
closure_handler_slots!(A, B, C);

/// A closure literal into a slot prop (`header = move || ui! { … }`,
/// `row = move |contact| ui! { … }`): the slot builds with it. `Option` of
/// one is how a `#[prop(required)]` slot is stored.
macro_rules! closure_slot_slots {
    ($n:ident, ($($bound:tt)*), $f:ident => $make:expr) => {
        impl<F: $($bound)*, T: 'static> __ViaHandler<F> for &&__ClosureSlot<slot::Slot<T>, $n> {
            type Field = slot::Slot<T>;
            fn __closure_prop(self, $f: F) -> Self::Field {
                $make
            }
        }
        impl<F: $($bound)*, T: 'static> __ViaHandler<F> for &&__ClosureSlot<Option<slot::Slot<T>>, $n> {
            type Field = Option<slot::Slot<T>>;
            fn __closure_prop(self, $f: F) -> Self::Field {
                Some($make)
            }
        }
    };
}
closure_slot_slots!(__Args0, (Fn() -> glue::Element + 'static), f => slot::Slot::new(move |_| f()));
closure_slot_slots!(__Args1, (Fn(T) -> glue::Element + 'static), f => slot::Slot::new(f));

/// `move || …` for an event: the payload is ignored.
impl<F: Fn() + 'static, T: 'static> __ViaHandler<F> for &&__ClosureSlot<event::Event<T>, __Args0> {
    type Field = event::Event<T>;
    fn __closure_prop(self, f: F) -> Self::Field {
        handle::handle::<(T,), _>(move |_: T| f()).into()
    }
}

/// `move |v| …` for an event: the payload whole, a tuple included.
impl<F: Fn(T) + 'static, T: 'static> __ViaHandler<F> for &&__ClosureSlot<event::Event<T>, __Args1> {
    type Field = event::Event<T>;
    fn __closure_prop(self, f: F) -> Self::Field {
        handle::handle::<(T,), F>(f).into()
    }
}

/// `move |x, y| …` for an event carrying a tuple: its fields one by one.
macro_rules! closure_event_slots {
    ($n:ident: $($arg:ident),*) => {
        impl<F, $($arg: 'static),*> __ViaHandler<F> for &&__ClosureSlot<event::Event<($($arg),*)>, $n>
        where
            F: Fn($($arg),*) + 'static,
        {
            type Field = event::Event<($($arg),*)>;
            #[allow(non_snake_case)]
            fn __closure_prop(self, f: F) -> Self::Field {
                handle::handle::<(($($arg),*),), _>(move |($($arg),*): ($($arg),*)| f($($arg),*)).into()
            }
        }
    };
}
closure_event_slots!(__Args2: A, B);
closure_event_slots!(__Args3: A, B, C);

/// In a remote bundle build, the `BuildElement` overrides of an imported app
/// component: `build_set` sends only the fields its call site set, and
/// `__build_site` also leaves the record of which ones (`remote::site`).
/// Nothing in any other build. `$name` is the component's name; its import key
/// is `module_path::name`, spelled here so the call site stays one line.
#[cfg(idealyst_stream_guest)]
#[macro_export]
#[doc(hidden)]
macro_rules! __remote_build_set {
    ($name:literal, $props:ty) => {
        fn build_set(self, __set: &'static [&'static str]) -> $crate::glue::Element {
            $crate::__remote_import!(
                ::core::concat!(::core::module_path!(), "::", $name),
                $props,
                self,
                ::core::option::Option::Some(__set)
            )
        }
        fn __build_site<S: $crate::glue::PropSet>(self) -> $crate::glue::Element {
            $crate::__remote_component_site!(
                ::core::concat!(::core::module_path!(), "::", $name),
                $props,
                <S as $crate::glue::PropSet>::JOINED
            );
            $crate::__remote_import!(
                ::core::concat!(::core::module_path!(), "::", $name),
                $props,
                self,
                ::core::option::Option::Some(<S as $crate::glue::PropSet>::SET)
            )
        }
    };
}
#[cfg(not(idealyst_stream_guest))]
#[macro_export]
#[doc(hidden)]
macro_rules! __remote_build_set {
    ($($t:tt)*) => {};
}

/// The props set at a `ui!` call of a component, as the second argument
/// of [`glue::__site`]: `glue::__site(Props { .. }, __remote_site!([..]))`.
/// Outside a remote bundle build that is the names as a slice
/// (`BuildElement::build_set`). In a remote bundle build the set goes as a
/// type (`__build_site`), so an imported app component can leave a constant
/// record of the call site (`remote::site`) — which props of which app
/// component the bundle uses, kept only if the call site is reachable.
///
/// The props expression stays OUTSIDE the macro call: a call site's props
/// carry its whole child tree, and passing them through a `macro_rules!`
/// re-parses and re-copies every nested level once per depth.
///
/// The `($props:expr, [..])` arm is the whole call in one macro — what
/// `runtime-macros` 1.22 and older emit.
#[cfg(all(feature = "remote", idealyst_stream_guest))]
#[macro_export]
#[doc(hidden)]
macro_rules! __remote_site {
    ([$($s:literal),* $(,)?]) => {{
        struct __Set;
        impl $crate::glue::PropSet for __Set {
            const SET: &'static [&'static str] = &[$($s),*];
            const JOINED: &'static str = ::core::concat!($($s, "\n"),*);
        }
        __Set
    }};
    ($props:expr, [$($s:literal),* $(,)?]) => {
        $crate::glue::__site($props, $crate::__remote_site!([$($s),*]))
    };
}
#[cfg(not(all(feature = "remote", idealyst_stream_guest)))]
#[macro_export]
#[doc(hidden)]
macro_rules! __remote_site {
    ([$($s:literal),* $(,)?]) => {
        &[$($s),*]
    };
    ($props:expr, [$($s:literal),* $(,)?]) => {
        $crate::glue::BuildElement::build_set($props, &[$($s),*])
    };
}

/// `#[component(remote)]`'s emission for this build: where the body is
/// compiled (a remote bundle, or a web app, which is itself downloaded, so
/// it has no use for shipping its own component later) `body`, else
/// `native` (an app that mounts the component from a bundle). A web app
/// still loads bundles at runtime: plugins, through points.
/// The vocabulary's flags decide, so the component's crate declares no cfg.
#[cfg(any(idealyst_stream_guest, target_arch = "wasm32"))]
#[macro_export]
#[doc(hidden)]
macro_rules! __remote_component {
    (body: { $($b:tt)* } native: { $($n:tt)* }) => { $($b)* };
}
#[cfg(not(any(idealyst_stream_guest, target_arch = "wasm32")))]
#[macro_export]
#[doc(hidden)]
macro_rules! __remote_component {
    (body: { $($b:tt)* } native: { $($n:tt)* }) => { $($n)* };
}

/// A native app mounting a remote component needs the vocabulary's
/// `remote` feature (the real macro lives in `remote`): without it, say so.
#[cfg(not(feature = "remote"))]
#[macro_export]
#[doc(hidden)]
macro_rules! __remote_native_body {
    ($($t:tt)*) => {
        // Braced: valid in item and expression position alike.
        ::core::compile_error! {
            "#[component(remote)] in a native app needs runtime-vocabulary's `remote` feature: \
             the app mounts the component from a bundle"
        }
    };
}

/// `#[component]`'s registration bracket for the component registry (the
/// inspector's component tree and Props table, `robot_methods`). The call is
/// data, one entry per prop: `__inspect_component!("Name", [label: "String"])`
/// (`change => on_change: "Event<bool>"` for an event, probed by its parameter
/// and listed by the name the caller binds),
/// or `__inspect_component!("Name", (props))` for the explicit-props form,
/// which reads through the struct's `InspectProps`. In a robot build that
/// expands to `__inspect::__inspect_component(name, file, line, || probes)`.
/// In any other build it is dropped as one token tree, because the probes never
/// run there and each is a closure body and an autoref method lookup per prop
/// for the compiler to check, and the bracket is the identity. Chosen by the
/// VOCABULARY's `robot` feature, so the component's crate declares none.
///
/// The `($name, $file, $line, $props)` arm is what `runtime-macros` 2.0 and
/// older emit.
#[cfg(feature = "robot")]
#[macro_export]
#[doc(hidden)]
macro_rules! __inspect_component {
    ($name:literal, [$($p:ident $(=> $bound:ident)? : $t:literal),* $(,)?]) => {
        $crate::glue::__inspect::__inspect_component($name, ::core::file!(), ::core::line!(), || {
            #[allow(unused_imports)]
            use $crate::glue::__inspect::probe::*;
            ::std::vec![$(
                $crate::glue::__inspect::entry(
                    $crate::__inspect_prop_name!($p $(=> $bound)?),
                    $t,
                    (&&&&&$crate::glue::__inspect::PropProbe(&$p)).__probe(),
                )
            ),*]
        })
    };
    ($name:literal, ($p:ident)) => {
        $crate::glue::__inspect::__inspect_component($name, ::core::file!(), ::core::line!(), || {
            #[allow(unused_imports)]
            use $crate::glue::__inspect::probe::*;
            (&&$crate::glue::__inspect::PropsProbe(&$p)).__props()
        })
    };
    ($name:expr, $file:expr, $line:expr, $props:tt) => {
        $crate::glue::__inspect::__inspect_component($name, $file, $line, || $props)
    };
}
/// A prop's name in the component registry: an event parameter `change` is
/// listed as the caller binds it, `on_change`.
#[cfg(feature = "robot")]
#[macro_export]
#[doc(hidden)]
macro_rules! __inspect_prop_name {
    ($p:ident) => {
        ::core::stringify!($p)
    };
    ($p:ident => $bound:ident) => {
        ::core::stringify!($bound)
    };
}
#[cfg(not(feature = "robot"))]
#[macro_export]
#[doc(hidden)]
macro_rules! __inspect_component {
    ($name:expr, $props:tt) => {
        $crate::glue::__inspect::__inspect_off()
    };
    ($name:expr, $file:expr, $line:expr, $props:tt) => {
        $crate::glue::__inspect::__inspect_off()
    };
}

/// `#[props]`'s `InspectProps` impl (the explicit-props form's Props table),
/// from the same one-entry-per-field data as [`__inspect_component!`]: expanded
/// in a robot build, dropped as one token tree everywhere else.
#[cfg(feature = "robot")]
#[macro_export]
#[doc(hidden)]
macro_rules! __inspect_props {
    ($ty:ident, [$($f:ident : $t:literal),* $(,)?]) => {
        impl $crate::glue::__inspect::InspectProps for $ty {
            fn __inspect_props(&self) -> ::std::vec::Vec<$crate::glue::__inspect::PropEntry> {
                #[allow(unused_imports)]
                use $crate::glue::__inspect::probe::*;
                ::std::vec![$(
                    $crate::glue::__inspect::entry(
                        ::core::stringify!($f),
                        $t,
                        (&&&&&$crate::glue::__inspect::PropProbe(&self.$f)).__probe(),
                    )
                ),*]
            }
        }
    };
}
#[cfg(not(feature = "robot"))]
#[macro_export]
#[doc(hidden)]
macro_rules! __inspect_props {
    ($ty:ident, $fields:tt) => {};
}

/// What `runtime-macros` 2.0 and older emit for `#[props]`: the `InspectProps`
/// impl as items, kept in a robot build and dropped everywhere else.
#[cfg(feature = "robot")]
#[macro_export]
#[doc(hidden)]
macro_rules! __inspect_enabled {
    ({ $($t:tt)* }) => { $($t)* };
}
#[cfg(not(feature = "robot"))]
#[macro_export]
#[doc(hidden)]
macro_rules! __inspect_enabled {
    ($t:tt) => {};
}

/// `#[derive(Remote)]`'s output: kept in a build that hosts or is a remote
/// bundle, dropped (unexpanded) everywhere else — so a library can derive
/// it unconditionally and cost nothing in apps without remote components.
#[cfg(feature = "remote")]
#[macro_export]
#[doc(hidden)]
macro_rules! __remote_enabled {
    ($($t:tt)*) => { $($t)* };
}
#[cfg(not(feature = "remote"))]
#[macro_export]
#[doc(hidden)]
macro_rules! __remote_enabled {
    ($($t:tt)*) => {};
}

// What `#[component]` / `#[props]` emit for remote components, as no-ops in
// every build that neither hosts nor is a remote bundle (the real ones live
// in `remote`). Each pair's cfgs are exact complements.
#[cfg(not(feature = "remote"))]
#[macro_export]
#[doc(hidden)]
macro_rules! __remote_nav_handle {
    ($($t:tt)*) => {};
}
#[cfg(not(feature = "remote"))]
#[macro_export]
#[doc(hidden)]
macro_rules! __remote_props {
    ($($t:tt)*) => {};
}
#[cfg(not(feature = "remote"))]
#[macro_export]
#[doc(hidden)]
macro_rules! __remote_keyed {
    ($($t:tt)*) => {};
}
#[cfg(not(all(feature = "remote", not(idealyst_stream_guest))))]
#[macro_export]
#[doc(hidden)]
macro_rules! __remote_key {
    ($($t:tt)*) => {};
}
#[cfg(not(all(feature = "remote", not(idealyst_stream_guest))))]
#[macro_export]
#[doc(hidden)]
macro_rules! __remote_app_component {
    ($($t:tt)*) => {};
}
#[cfg(not(all(feature = "remote", not(idealyst_stream_guest), not(target_arch = "wasm32"))))]
#[macro_export]
#[doc(hidden)]
macro_rules! __remote_mount_entry {
    ($($t:tt)*) => {};
}
/// The table `idealyst build/dev --web` writes, and the function
/// `idealyst::entry!` calls from `main` to install it:
///
/// ```ignore
/// runtime_vocabulary::__remote_table! {
///     components: ["__idealyst_table_component__1a2b3c4d5e6f7a8b__app::Card"],
///     keyed: [],
///     contexts: [],
///     previews: ["__idealyst_table_preview__1a2b3c4d5e6f7a8b__app::Card"],
/// }
/// ```
///
/// declares each name as an `extern "Rust"` function (a registration export:
/// `__remote_table_entry!` for the first three, `__preview_fn_entry!` for
/// previews; a string, since the name holds the item's path) and defines
/// `fn __idealyst_remote_table()` installing what they return: the remote
/// component table (`remote::table::install`) with `remote` on, the
/// preview table (`previews::install_table`) with `design-live` on. A list
/// whose feature is off is never written non-empty (nothing exports into
/// it). A name no linked crate exports is a link error, which is why the
/// build writes the table from the linked module's own exports.
#[cfg(all(target_arch = "wasm32", not(idealyst_stream_guest)))]
#[macro_export]
#[doc(hidden)]
macro_rules! __remote_table {
    (
        components: [$($c:literal),* $(,)?],
        keyed: [$($k:literal),* $(,)?],
        contexts: [$($x:literal),* $(,)?],
        previews: [$($p:literal),* $(,)?] $(,)?
    ) => {
        fn __idealyst_remote_table() {
            $crate::__table_install_remote!([$($c),*], [$($k),*], [$($x),*]);
            $crate::__table_install_previews!([$($p),*]);
        }
    };
    // One registration: its export, imported under a local name.
    (@get $name:literal, $ty:ty) => {{
        #[allow(improper_ctypes)]
        unsafe extern "Rust" {
            #[link_name = $name]
            fn __registration() -> &'static $ty;
        }
        // SAFETY: each name is a registration export defined with exactly
        // this signature; the build read the names from the module it
        // linked.
        unsafe { __registration() }
    }};
}
/// Off wasm32 (or in a bundle build) there is no table: registrations are
/// link-time slices and `inventory` there.
#[cfg(not(all(target_arch = "wasm32", not(idealyst_stream_guest))))]
#[macro_export]
#[doc(hidden)]
macro_rules! __remote_table {
    ($($t:tt)*) => {
        fn __idealyst_remote_table() {}
    };
}
#[cfg(all(feature = "remote", target_arch = "wasm32", not(idealyst_stream_guest)))]
#[macro_export]
#[doc(hidden)]
macro_rules! __table_install_remote {
    ([$($c:literal),*], [$($k:literal),*], [$($x:literal),*]) => {
        $crate::remote::table::install(
            &[$( $crate::__remote_table!(@get $c, $crate::remote::host::AppComponent) ),*],
            &[$( $crate::__remote_table!(@get $k, $crate::remote::host::KeyedEntry) ),*],
            &[$( $crate::__remote_table!(@get $x, $crate::remote::ContextEntry) ),*],
        );
    };
}
#[cfg(not(all(feature = "remote", target_arch = "wasm32", not(idealyst_stream_guest))))]
#[macro_export]
#[doc(hidden)]
macro_rules! __table_install_remote {
    ($($t:tt)*) => {};
}
#[cfg(all(feature = "design-live", target_arch = "wasm32", not(idealyst_stream_guest)))]
#[macro_export]
#[doc(hidden)]
macro_rules! __table_install_previews {
    ([$($p:literal),*]) => {
        $crate::previews::install_table(&[$( $crate::__remote_table!(@get $p, $crate::previews::PreviewFn) ),*]);
    };
}
#[cfg(not(all(feature = "design-live", target_arch = "wasm32", not(idealyst_stream_guest))))]
#[macro_export]
#[doc(hidden)]
macro_rules! __table_install_previews {
    ($($t:tt)*) => {};
}
#[cfg(not(all(feature = "remote", any(idealyst_stream_guest, feature = "remote-loopback"))))]
#[macro_export]
#[doc(hidden)]
macro_rules! __remote_import {
    // Only ever expanded in a remote bundle build (`__remote_guest_split!`'s
    // bundle branch), so reaching this twin means that build lacks the
    // vocabulary's `remote` feature: say so at compile time, rather than
    // compile a bundle whose every app component traps.
    ($($t:tt)*) => {
        ::core::compile_error! {
            "a remote bundle build needs runtime-vocabulary's `remote` feature: \
             it imports the app's components"
        }
    };
}
#[cfg(feature = "robot")]
pub mod robot;
// Without `robot`: the robot calls app code makes (`watch_signal`,
// `is_test_driven`), inert, so the app needs no `cfg` around them.
#[cfg(not(feature = "robot"))]
#[path = "robot_inert.rs"]
pub mod robot;
#[cfg(feature = "robot")]
pub(crate) mod robot_highlight;
// Always compiled (inert without `robot`): extension handlers register
// their nodes through it unconditionally.
pub mod robot_ext;
// Always compiled (inert without `robot`): `#[robot_fn]` emits
// `robot_fn::…` and SDKs register their test controls unconditionally.
pub mod robot_fn;
#[cfg(feature = "robot")]
mod robot_clock;
#[cfg(feature = "robot")]
mod robot_net;
#[cfg(feature = "robot")]
mod robot_urls;
// Always compiled (stub-shaped without `robot`): every `#[component]`
// emits `glue::__inspect::…` (and a `#[method]` component `glue::robot::…`)
// unconditionally (see robot_methods' module docs).
#[doc(hidden)]
pub mod robot_methods;
// Always compiled for the same reason: `#[component]` / `#[props]` emit
// the prop probes unconditionally (called only in robot builds).
#[doc(hidden)]
pub mod robot_props;
#[cfg(feature = "robot")]
#[doc(hidden)]
pub mod robot_watch;
// Debug-build warnings for the scoped APIs below that drop work by design.
#[doc(hidden)]
pub mod dropped_work;
// `spawn_then` — detached IO, result applied inside a turn (feature
// `async-driver`, same gate as the `spawn_detached` it builds on).
#[cfg(feature = "async-driver")]
pub mod scoped_spawn;
pub mod scoped_scheduling;
// `Debounce`: a debounced action the robot's settle waits for.
pub mod debounce;
// `Event<T>`: a component's typed output.
pub mod event;
// `Slot<T>`: UI passed into a component.
pub mod slot;
pub mod slot_style;
pub mod regions;
/// The old path of [`regions`].
#[deprecated(note = "renamed to `runtime_vocabulary::regions`; `slots` goes at the next major")]
pub mod slots {
    #[allow(deprecated)]
    pub use crate::regions::{fill_slot, fill_slot_at, slot_is_filled, slot_outlet, Slot};
}
// The dev-time overlay (`ui-overlay`): the per-node origin tag a patch
// addresses nodes by, and the split-pass version marker. No descriptor
// is compiled in — it is a build artifact. See src/overlay/mod.rs.
#[cfg(feature = "ui-overlay")]
pub mod overlay;
pub mod style_attach;
/// What a sandboxed remote bundle's tree may do with `link`, `image` and
/// overlays: the policy the mount handlers check.
pub mod sandbox;
pub mod escape_dismiss;
pub mod keyboard;
pub mod safe_area;
pub mod key_input;
pub mod app_input;
pub mod system_back;
pub mod user_activity;
pub mod text_scaling;
pub mod theme;
pub mod tokens;
pub mod viewport;
pub(crate) mod viewport_units;

pub use builders::{
    activity_indicator, anchored_overlay, button, graphics, icon, image, link, navigator_outlet,
    keyboard_avoiding_view, overlay, portal, presence, pressable, scroll_view, slider,
    stack_navigator, swap_navigator,
    text, text_area, text_input, toggle, view, virtualizer, SceneChild, TextContent,
};
pub use caps::AllCaps;
pub use handlers::{
    register_builtins, register_builtins_with, AllBuiltins, BuiltinSet, CoreOnly,
};

/// Re-export so the `builtin_set!` / `builtin_set_keep!` expansions can
/// spell `Registry` without the caller having to depend on `runtime-scene`
/// directly or import it under that name.
#[doc(hidden)]
pub use runtime_scene as __scene;
pub use style_attach::{
    attach_style, on_teardown, signal_class, IntoStyleProp, StyleProp, StyleServices,
};

/// Register one theme token into the MCP catalog.
///
/// A design system calls this from the same declaration that generates
/// the token's accessor, so tooling gets the vocabulary as data — the
/// editor completion behind `t.spacing.│`, and `list(kind: "token")` over MCP.
///
/// ```ignore
/// register_style_token!("spacing-md", "spacing.md", "spacing", "Length", "IdeaThemeRef", {
///     format!("{}px", SpacingTokens.md().value())
/// });
/// ```
///
/// The `default_value` block is a closure body evaluated by the catalog
/// consumer, not at registration — point it at the accessor so the
/// displayed default IS the accessor's fallback.
///
/// **Why the gate lives here, not at the call site.** A `#[cfg(feature =
/// "catalog")]` written in the *calling* crate sees only THAT crate's
/// features, so a design system would have to declare and propagate its
/// own `catalog` feature — and the catalog wrapper only turns on
/// `runtime-core/catalog`, so those registrations would silently never
/// appear. Gating here follows the same feature the `__mcp` re-export
/// does, which is what `recipe!` effectively does from inside the proc
/// macro.
#[cfg(feature = "catalog")]
#[macro_export]
macro_rules! register_style_token {
    ($name:expr, $path:expr, $ns:expr, $ty:expr, $vocab:expr, $default:block) => {
        $crate::glue::__mcp::inventory::submit! {
            $crate::glue::__mcp::StyleTokenEntry {
                name: $name,
                path: $path,
                namespace: $ns,
                value_type: $ty,
                default_value: $crate::glue::__mcp::TokenDefault::Resolver(|| $default),
                vocabulary: $vocab,
            }
        }
    };
}

/// No-op form when the catalog is off — see the gated definition above.
/// Expands to nothing so a design system's token declarations cost
/// exactly zero in shipped apps.
#[cfg(not(feature = "catalog"))]
#[macro_export]
macro_rules! register_style_token {
    ($name:expr, $path:expr, $ns:expr, $ty:expr, $vocab:expr, $default:block) => {};
}

/// Register every token of a `#[derive(Tokens)]` theme into the MCP
/// catalog, one `StyleTokenEntry` per token — emitted by the derive on a
/// struct with `#[tokens(default = …)]`, never written by hand.
///
/// A whole SET is registered rather than one `register_style_token!` per
/// token because the derive cannot enumerate the tokens: a nested shape's
/// fields live in another derive's expansion, and the full names exist
/// only as the theme's const-evaluated name table. The catalog expands the
/// set when it is iterated (`mcp_catalog::style_tokens`).
///
/// Gated here for the same reason as [`register_style_token!`]: the
/// calling crate's own features never see `runtime-core/catalog`.
#[cfg(feature = "catalog")]
#[macro_export]
#[doc(hidden)]
macro_rules! register_style_token_set {
    ($theme:ty) => {
        $crate::glue::__mcp::inventory::submit! {
            $crate::glue::__mcp::StyleTokenSetEntry {
                vocabulary: <$theme as $crate::tokens::TokenTheme>::NAME,
                tokens: $crate::tokens::__catalog_tokens::<$theme>,
            }
        }
    };
}

/// No-op form when the catalog is off.
#[cfg(not(feature = "catalog"))]
#[macro_export]
#[doc(hidden)]
macro_rules! register_style_token_set {
    ($theme:ty) => {};
}

/// Wraps an expression as a live value ([`glue::LiveValue::derive`]): an
/// owned closure, re-run (and tracked) wherever it is read.
///
/// It builds a `LiveValue`, not a `Reactive` handle, so it works anywhere:
/// in a prop (`tone = rx!(…)` converts into the prop's `Reactive`, owned by
/// the build that passes it), in a data field (`Blank::new(rx!(…))`,
/// `SelectOption::new(id, rx!(…))`), and in code that runs outside a build
/// (a fetch continuation, a handler), where making a `Reactive` panics.
/// Defined here (not in `runtime-core`) so the `$crate::…` expansion
/// resolves against the vocabulary; the `runtime-core` root re-exports it
/// as `runtime_core::rx!`.
#[macro_export]
macro_rules! rx {
    ($e:expr) => {
        $crate::glue::LiveValue::derive(move || $e)
    };
}

/// A scope-owned reactive effect over a bare BLOCK: the world effect is
/// collected by the ambient collector (the `component_scope` `Owned`) and
/// dropped with it. Takes a block — `effect!({ … })`; a closure argument
/// (`effect!(move || …)`) compiles but only builds the closure, so the
/// effect body never runs.
#[macro_export]
macro_rules! effect {
    ($body:expr) => {
        let _ = $crate::glue::effect(move || {
            $body;
        });
    };
}

/// Constructs a [`glue::animation::AnimatedValue`], the per-frame motion
/// handle `subscribe_and_apply(..)` / `.animate(..)` / [`timeline!`] drive.
///
/// Lands on the glue wrapper, not `runtime_shared::animation::AnimatedValue`:
/// the wrapper's `bind*` keeps the subscription alive through a world
/// effect owned by the component scope (see [`glue::animation`]). Defined
/// here for the same reason as [`rx!`]/[`effect!`]; re-exported as
/// `runtime_core::animated!`.
#[macro_export]
macro_rules! animated {
    ($value:expr) => {
        $crate::glue::animation::AnimatedValue::new($value)
    };
}

/// Schedules animator acts at session-epoch-relative times:
/// `timeline! { 0 => { av: anim }, 300 => { … } }`. Each act goes through
/// [`glue::session::after_ms`], so pending acts are cancelled when the
/// enclosing component scope drops (see [`scoped_scheduling`]). Defined
/// here for the same reason as [`rx!`]/[`effect!`]; re-exported as
/// `runtime_core::timeline!`.
#[macro_export]
macro_rules! timeline {
    ( $( $at:expr => { $( $av:ident : $animator:expr ),* $(,)? } ),* $(,)? ) => {{
        $(
            {
                let __at: u64 = $at as u64;
                $(
                    {
                        let __av = $av.clone();
                        $crate::glue::session::after_ms(__at, move || {
                            __av.animate($animator);
                        });
                    }
                )*
            }
        )*
    }};
}

/// Automation identifiers are retained only for registration or transport.
#[cfg(any(feature = "robot", feature = "remote"))]
pub type TestId = std::borrow::Cow<'static, str>;
#[cfg(not(any(feature = "robot", feature = "remote")))]
pub type TestId = &'static str;

/// What a `test_id = …` takes: an id (`&'static str`, `String`, `Cow`), or
/// an `Option` of one, where `None` sets nothing. So a component passes its
/// own optional `test_id` prop on as it is: `view(test_id = test_id)`.
///
/// `M` only tells the two implementations apart (an `Option` might one day
/// convert to a `Cow` itself). It is always inferred.
pub trait IntoTestId<M> {
    #[doc(hidden)]
    fn into_test_id(self) -> Option<std::borrow::Cow<'static, str>>;
}

/// [`IntoTestId`] for an id.
#[doc(hidden)]
pub struct GivenId;

/// [`IntoTestId`] for an optional id.
#[doc(hidden)]
pub struct OptionalId;

impl<T: Into<std::borrow::Cow<'static, str>>> IntoTestId<GivenId> for T {
    #[inline]
    fn into_test_id(self) -> Option<std::borrow::Cow<'static, str>> {
        Some(self.into())
    }
}

impl<T: Into<std::borrow::Cow<'static, str>>> IntoTestId<OptionalId> for Option<T> {
    #[inline]
    fn into_test_id(self) -> Option<std::borrow::Cow<'static, str>> {
        self.map(Into::into)
    }
}

#[inline]
#[doc(hidden)]
pub fn automation_id<M>(id: impl IntoTestId<M>) -> Option<TestId> {
    #[cfg(any(feature = "robot", feature = "remote"))]
    { id.into_test_id() }
    #[cfg(not(any(feature = "robot", feature = "remote")))]
    { let _ = id; None }
}

/// What every builder's `test_id` does: `None` keeps the id already there.
#[inline]
pub(crate) fn set_test_id<M>(slot: &mut Option<TestId>, id: impl IntoTestId<M>) {
    if let Some(id) = automation_id(id) {
        *slot = Some(id);
    }
}

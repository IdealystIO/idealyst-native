//! A `#[component(remote)]` component, for the end-to-end tests
//! (`tests/remote_attr.rs`). Every kind of prop: a value copied at mount, a
//! signal read live, and a signal written by the bundle.

// In the app build a remote component's body is compiled out (it ships in
// the bundle), so imports only it uses read as unused there.
#![cfg_attr(not(idealyst_stream_guest), allow(unused_imports))]

use std::rc::Rc;

use runtime_core::{component, signal, ui, Element, ReadSignal, Signal};

/// An APP component (not `remote`): compiled into the app; in the bundle,
/// `Greeting` uses it as an import of the app's copy. Every kind of prop
/// crossing that way: a value, a signal the bundle created and native code
/// reads (promoted), a signal native code writes, a callback into the
/// bundle, and children the bundle built.
#[component]
pub fn Panel(
    title: String,
    count: ReadSignal<i64>,
    edit: Signal<String>,
    on_reset: Option<Rc<dyn Fn()>>,
    children: Vec<Element>,
) -> Element {
    ui! {
        view() {
            text { "panel {title}" }
            text { "panel sees {count}" }
            text { "panel edit {edit}" }
            if let Some(reset) = on_reset {
                button(label = "reset", on_click = move || reset())
            }
            button(label = "app edits", on_click = move || edit.set("from app".to_string()))
            children
        }
    }
}

/// Greets, reads the app's `count`, and writes the app's `likes`.
#[component(remote)]
pub fn Greeting(name: String, count: ReadSignal<i64>, likes: Signal<i64>) -> Element {
    let taps = signal(0i64);
    let draft = signal("draft".to_string());
    let reset: Option<Rc<dyn Fn()>> = Some(Rc::new(move || taps.set(0)));
    let title = format!("of {name}");
    ui! {
        view() {
            text { "hello {name}" }
            text { "count {count}" }
            text { "taps {taps}" }
            button(label = "tap", on_click = move || taps.update(|t| t + 1))
            button(label = "like", on_click = move || likes.update(|l| l + 1))
            Panel(title = title, count = taps.read_only(), edit = draft, on_reset = reset) {
                text { "bundle child sees {draft}" }
            }
        }
    }
}

/// A remote component that panics on purpose: its buttons' handlers (one
/// mid-way through a collecting, untracked region, so the trap abandons
/// frames it opened in the app's kernel), and its effect when the app's
/// `trigger` reaches 13. For the containment tests — a panic in a bundle
/// must not take the app down.
#[component(remote)]
pub fn Fragile(trigger: ReadSignal<i64>) -> Element {
    runtime_world::effect(move || {
        if trigger.get() == 13 {
            panic!("unlucky trigger");
        }
    });
    ui! {
        view() {
            text { "fragile sees {trigger}" }
            button(label = "trap in scope", on_click = move || {
                let _ = runtime_world::collect_owned(|| runtime_world::untrack(|| panic!("trapped in scope")));
            })
            button(label = "boom", on_click = move || panic!("boom pressed"))
        }
    }
}

thread_local! {
    /// What [`mount_nested`] runs in the app (installed by a test).
    pub static ON_NESTED: std::cell::RefCell<Option<Rc<dyn Fn()>>> = const { std::cell::RefCell::new(None) };
}

/// A host function whose app side runs [`ON_NESTED`]: app code running
/// while the calling bundle is mid-call, as an app component built inside
/// one of the bundle's callbacks would.
#[runtime_core::host_fn]
pub fn mount_nested() {
    if let Some(f) = ON_NESTED.with(|f| f.borrow().clone()) {
        f();
    }
}

/// A remote component whose button calls [`mount_nested`], then writes the
/// app's `after` — which a bundle stopped during the call must never do.
#[component(remote)]
pub fn Nester(after: Signal<i64>) -> Element {
    ui! {
        button(label = "nest", on_click = move || {
            mount_nested();
            after.set(1);
        })
    }
}

/// A prop type that can't cross to the app (no `Remote`, not plain data).
#[derive(Clone, Default)]
pub struct NotRemote(pub Option<Rc<dyn std::any::Any>>);

/// An APP component taking it.
#[component]
pub fn Opaque(#[prop(static)] blob: NotRemote) -> Element {
    let _ = blob;
    ui! { text { "opaque" } }
}

/// A remote component that sets that prop: only this component fails (the
/// app can't decode `Opaque`'s props), never its bundle.
#[component(remote)]
pub fn UsesOpaque() -> Element {
    ui! { Opaque(blob = NotRemote::default()) }
}

/// A second remote component named `Greeting`, in another module: its
/// mount export is keyed by path, so the two coexist in one bundle.
pub mod elsewhere {
    use runtime_core::{component, ui, Element};

    #[component(remote)]
    pub fn Greeting(name: String) -> Element {
        ui! { text { "elsewhere: {name}" } }
    }
}

/// A remote component that sends the app INVALID requests on purpose, one
/// per button: creating a signal outside any world, ending a frame it never
/// began, writing a host slot it was never given, and a handle call that
/// does not decode. Each must stop this bundle — never panic the app (a
/// panic in an app built with `panic = "abort"` ends the app). The raw
/// imports stand in for a buggy or hostile bundle.
#[component(remote)]
pub fn Rogue() -> Element {
    ui! {
        view() {
            button(label = "signal outside a world", on_click = move || {
                // idealyst-lint-disable-next-line create-in-handler -- the invalid request this button exists to send
                let _ = runtime_world::signal(0u8);
            })
            button(label = "unbalanced pop", on_click = move || rogue::enter_pop())
            button(label = "stage foreign", on_click = move || rogue::stage_foreign())
            button(label = "garbled handle call", on_click = move || rogue::garbled_handle_call())
        }
    }
}

#[cfg(idealyst_stream_guest)]
mod rogue {
    #[link(wasm_import_module = "idealyst_kernel")]
    unsafe extern "C" {
        #[link_name = "enter_pop"]
        fn enter_pop_raw();
        #[link_name = "value_stage"]
        fn value_stage_raw(world: u32, slot: u32, gen: u32, bytes: *const u8, len: u32, mode: u32);
    }
    #[link(wasm_import_module = "idealyst_ui")]
    unsafe extern "C" {
        #[link_name = "handle_call"]
        fn handle_call_raw(id: u32, args: *const u8, len: u32) -> i64;
    }
    pub fn enter_pop() {
        // SAFETY: a plain import; the app validates it.
        unsafe { enter_pop_raw() }
    }
    pub fn stage_foreign() {
        let bytes = [1u8, 2, 3, 4];
        // SAFETY: `bytes` is live for the call.
        unsafe { value_stage_raw(999, 999, 999, bytes.as_ptr(), bytes.len() as u32, 0) }
    }
    pub fn garbled_handle_call() {
        let bytes = [0xffu8; 3];
        // SAFETY: as above.
        unsafe {
            handle_call_raw(1, bytes.as_ptr(), bytes.len() as u32);
        }
    }
}

// The app build never runs `Rogue`'s body (it mounts from the bundle);
// these keep it compiling there.
#[cfg(not(idealyst_stream_guest))]
mod rogue {
    pub fn enter_pop() {}
    pub fn stage_foreign() {}
    pub fn garbled_handle_call() {}
}

/// A remote component calling native code: the camera SDK's `#[host_fn]`s.
/// `battery_level` is sync (answered inline), `take_photo` async (the app
/// runs the real future; `spawn_then` applies the result) — written exactly
/// as native code calls them.
#[component(remote)]
pub fn Snapshot() -> Element {
    let battery = signal(format!("{:.2}", spike_camera::battery_level()));
    let last = signal("none".to_string());
    let shoot = move || {
        runtime_vocabulary::scoped_spawn::spawn_then(
            spike_camera::take_photo(spike_camera::PhotoOptions { camera: "back".into() }),
            move |photo| {
                last.set(match photo {
                    Ok(p) => format!("#{} {}x{}", p.sequence, p.width, p.height),
                    Err(e) => format!("{e:?}"),
                })
            },
        )
    };
    ui! {
        view() {
            text { "battery {battery}" }
            text { "photo {last}" }
            button(label = "shoot", on_click = shoot)
        }
    }
}

/// A remote component using a `ref`: its button focuses its text input and
/// types into it — through the app's real handle.
#[component(remote)]
pub fn Focuser() -> Element {
    let input: runtime_core::Ref<runtime_core::TextInputHandle> = runtime_core::Ref::new();
    ui! {
        view() {
            text_input(value = "", on_change = |_| {}, bind = input)
            button(label = "focus", on_click = move || {
                if let Some(h) = input.get() {
                    h.focus();
                    h.insert_text("from the bundle");
                }
            })
        }
    }
}

/// A route both builds share: the app's navigator owns it, the remote
/// component navigates to it.
pub const DETAIL: runtime_shared::primitives::navigator::Route<ItemId> =
    runtime_shared::primitives::navigator::Route::new("detail", "/items/:id");

#[derive(Clone, PartialEq, Debug)]
pub struct ItemId(pub u32);

impl runtime_shared::primitives::navigator::RouteParams for ItemId {
    fn to_path(&self, pattern: &str) -> String {
        pattern.replace(":id", &self.0.to_string())
    }
    fn from_segments(segs: &std::collections::HashMap<String, String>) -> Option<Self> {
        segs.get("id").and_then(|s| s.parse().ok()).map(ItemId)
    }
}

/// An APP component taking the navigator ref — what a remote screen hands
/// its `nav` to (a header's back button). Gets the app's own `Ref` back.
#[component]
pub fn BackButton(nav: runtime_core::Ref<runtime_vocabulary::prims::NavHandle>) -> Element {
    ui! {
        button(label = "app back", on_click = move || {
            if let Some(h) = nav.get() {
                h.pop();
            }
        })
    }
}

/// A remote SCREEN: it gets the app navigator's handle as a prop (as app
/// screens do) and pushes, pops and links — typed routes, written exactly
/// as natively.
#[component(remote)]
pub fn Navigating(nav: runtime_core::Ref<runtime_vocabulary::prims::NavHandle>) -> Element {
    let open_nine = runtime_vocabulary::builders::link()
        .route(&DETAIL, ItemId(9))
        .child(runtime_vocabulary::builders::text().content("open 9"))
        .build();
    ui! {
        view() {
            text { "remote home" }
            button(label = "push 7", on_click = move || {
                if let Some(h) = nav.get() {
                    h.push(&DETAIL, ItemId(7));
                }
            })
            button(label = "pop", on_click = move || {
                if let Some(h) = nav.get() {
                    h.pop();
                }
            })
            open_nine
            BackButton(nav = nav)
        }
    }
}

/// Chrome options a navigator screen sets and its layout reads.
pub struct Title(pub &'static str);

/// A whole stack navigator, compiled into BOTH builds: the app mounts it
/// natively (`NativeNavApp`) and from the bundle (`RemoteNavApp`), and the
/// test compares the two. Its layout reads `StackNav` (depth, back, the
/// current screen's options) and has a back button calling its `pop` and a
/// button pushing a typed route through the navigator's handle; the home
/// screen has a route link.
pub fn nav_app_view() -> Element {
    use runtime_shared::primitives::navigator::Route;
    use runtime_vocabulary::builders::{button, link, navigator_outlet, stack_navigator, text, view};
    use runtime_vocabulary::prims::{NavHandle, Screen, StackNav};
    const HOME: Route = Route::new("home", "/");
    let handle = runtime_core::Ref::<NavHandle>::new();
    stack_navigator(&HOME)
        .layout(move || {
            let nav = runtime_world::inject::<StackNav>().expect("StackNav in the layout");
            let (depth, back, chrome, pop) = (nav.depth, nav.can_go_back, nav.screen_chrome, nav.pop.clone());
            view()
                .child(text().content(move || {
                    let title = chrome.get().options.as_ref().and_then(|o| o.downcast_ref::<Title>().map(|t| t.0)).unwrap_or("-");
                    format!("depth {} back {} title {title}", depth.get(), back.get())
                }))
                .child(button().label("back").on_press(move || pop()))
                .child(button().label("push 7").on_press(move || {
                    if let Some(h) = handle.get() {
                        h.push(&DETAIL, ItemId(7));
                    }
                }))
                .child(navigator_outlet().build())
                .build()
        })
        .screen(HOME, |()| {
            view().child(text().content("home")).child(link().route(&DETAIL, ItemId(4)).child(text().content("open 4"))).build()
        })
        .screen(DETAIL, |ItemId(id)| Screen::new(text().content(format!("item {id}")).build()).with(Title("Item")))
        .on_handle(move |h| handle.fill(h))
        .build()
}

/// [`nav_app_view`], from the bundle.
#[component(remote)]
pub fn RemoteNavApp() -> Element {
    nav_app_view()
}

/// [`nav_app_view`], compiled into the app.
#[component]
pub fn NativeNavApp() -> Element {
    nav_app_view()
}

/// A presented route's screen note (`ITEM` and `NOTE` share a surface).
pub const NOTE: runtime_shared::primitives::navigator::Route<ItemId> =
    runtime_shared::primitives::navigator::Route::new("note", "/notes/:id");

/// What a presented screen tells its stack. Item 9 locks Back.
struct Sheet {
    title: &'static str,
    locked: bool,
}

/// A stack presenting `ITEM` and `NOTE` in one surface on a wide window,
/// compiled into both builds like [`nav_app_view`]. The surface shows the
/// screen's title, a portal that answers Back, and `dismiss` / `surface
/// back`; the layout has the surface slot and buttons driving the stack
/// through its handle; the list has a route link.
pub fn presented_app_view() -> Element {
    presented_stack(false)
}

/// [`presented_app_view`]; with `with_default`, the region isn't modal, item
/// 1 is the stack's default detail, and both sides say what they were told:
/// the layout the front path, the surface `keeps_open`.
fn presented_stack(with_default: bool) -> Element {
    use runtime_shared::primitives::navigator::{Route, StackHeaderState};
    use runtime_vocabulary::builders::{button, link, navigator_outlet, overlay, stack_navigator, text, view};
    use runtime_vocabulary::prims::{
        DefaultDetail, NavHandle, Presentation, Presented, Presenter, Screen, ScreenBehavior, StackNav,
    };
    const LIST: Route = Route::new("list", "/");
    let handle = runtime_core::Ref::<NavHandle>::new();
    let presenter = Presenter::new(move |p: Presented| {
        let (titled, dismiss, back) = (p.clone(), p.dismiss.clone(), p.back.clone());
        let keeps_open = p.keeps_open;
        let said = with_default.then(|| text().content(move || format!("keeps {}", keeps_open.get())));
        let mut surface = view()
            .child(text().content("surface"))
            .child(text().content(move || format!("title {}", titled.header().title)))
            .child(overlay().on_back(|| {}).on_dismiss(|| {}))
            .child(button().label("dismiss").on_press(move || dismiss()))
            .child(button().label("surface back").on_press(move || back()));
        if let Some(said) = said {
            surface = surface.child(said);
        }
        surface.child(p.outlet()).build()
    });
    let presenter = if with_default { presenter.modal(false) } else { presenter };
    let act = move |label: &'static str, f: fn(&NavHandle)| {
        button().label(label).on_press(move || {
            if let Some(h) = handle.get() {
                f(&h);
            }
        })
    };
    let mut stack = stack_navigator(&LIST)
        .screen(LIST, |()| {
            view().child(text().content("list")).child(link().route(&DETAIL, ItemId(2)).child(text().content("row 2"))).build()
        })
        .screen(DETAIL, |ItemId(id)| {
            Screen::new(text().content(format!("item {id}")).build()).with(Sheet { title: "Item", locked: id == 9 })
        })
        .screen(NOTE, |ItemId(id)| {
            Screen::new(text().content(format!("note {id}")).build()).with(Sheet { title: "Note", locked: false })
        })
        .screen_behavior(|o| {
            let locked = o.downcast_ref::<Sheet>().is_some_and(|s| s.locked);
            ScreenBehavior { back_enabled: !locked, ..ScreenBehavior::default() }
        })
        .screen_header(|o| StackHeaderState {
            title: o.downcast_ref::<Sheet>().map(|s| s.title).unwrap_or_default().into(),
            ..StackHeaderState::default()
        })
        .present(DETAIL, Presentation::adaptive(presenter.clone()))
        // A note keeps its own path in the address.
        .present(NOTE, Presentation::adaptive(presenter).in_fragment(false))
        .layout(move || {
            let nav = runtime_world::inject::<StackNav>().expect("StackNav in the layout");
            let presented = (nav.presented)();
            let (depth, front) = (nav.depth, nav.front_path);
            let mut page = view()
                .child(text().content("bar"))
                .child(text().content(move || format!("depth {}", depth.get())));
            if with_default {
                page = page.child(text().content(move || format!("front {}", front.get())));
            }
            page
                .child(act("push 1", |h| h.push(&DETAIL, ItemId(1))))
                .child(act("push note", |h| h.push(&NOTE, ItemId(1))))
                .child(act("push 9", |h| h.push(&DETAIL, ItemId(9))))
                .child(act("show 3", |h| h.show(&DETAIL, ItemId(3))))
                .child(act("pop", |h| h.pop()))
                .child(navigator_outlet().build())
                .child(presented)
                .build()
        })
        .on_handle(move |h| handle.fill(h));
    if with_default {
        // The list here is a page, so the address names the default only
        // because it is asked to.
        stack = stack.default_detail(DefaultDetail::new(DETAIL, ItemId(1)).in_fragment(true));
    }
    stack.build()
}

/// [`presented_stack`] with its default, from the bundle.
#[component(remote)]
pub fn RemoteDefaultApp() -> Element {
    presented_stack(true)
}

/// [`presented_stack`] with its default, compiled into the app.
#[component]
pub fn NativeDefaultApp() -> Element {
    presented_stack(true)
}

/// [`presented_app_view`], from the bundle.
#[component(remote)]
pub fn RemotePresentedApp() -> Element {
    presented_app_view()
}

/// [`presented_app_view`], compiled into the app.
#[component]
pub fn NativePresentedApp() -> Element {
    presented_app_view()
}

/// A swap navigator (tabs), compiled into both builds like
/// [`nav_app_view`]: its layout's tab buttons select through `SwapNav`'s
/// `on_select` (which runs the screen's select recipe, made in the bundle).
pub fn tabs_view() -> Element {
    use runtime_shared::primitives::navigator::Route;
    use runtime_vocabulary::builders::{button, navigator_outlet, swap_navigator, text, view};
    use runtime_vocabulary::prims::SwapNav;
    const FEED: Route = Route::new("feed", "/feed");
    const PROFILE: Route = Route::new("profile", "/profile");
    swap_navigator(&FEED)
        .layout(|| {
            let nav = runtime_world::inject::<SwapNav>().expect("SwapNav in the layout");
            let (active, select, select2) = (nav.active_route, nav.on_select.clone(), nav.on_select.clone());
            view()
                .child(text().content(move || format!("tab {}", active.get())))
                .child(button().label("feed").on_press(move || select("feed")))
                .child(button().label("profile").on_press(move || select2("profile")))
                .child(navigator_outlet().build())
                .build()
        })
        .screen(FEED, |()| text().content("feed screen").build())
        .screen(PROFILE, |()| text().content("profile screen").build())
        .build()
}

#[component(remote)]
pub fn RemoteTabs() -> Element {
    tabs_view()
}

#[component]
pub fn NativeTabs() -> Element {
    tabs_view()
}

/// App context a remote component reads with a plain `inject`: it derives
/// `Remote`, so it crosses — the accent as a live signal, the flag as a
/// copy.
#[derive(Clone, runtime_core::Remote)]
pub struct Theme {
    pub accent: ReadSignal<String>,
    pub compact: bool,
}

/// Context that doesn't derive `Remote`: invisible to bundles.
#[derive(Clone)]
pub struct Secret(pub String);

/// Reads both contexts.
#[component(remote)]
pub fn Themed() -> Element {
    let theme = runtime_world::inject::<Theme>();
    let secret = runtime_world::inject::<Secret>().map(|s| s.0).unwrap_or_else(|| "hidden".into());
    ui! {
        view() {
            if let Some(theme) = theme {
                text { move || format!("accent {} compact {}", theme.accent.get(), theme.compact) }
            } else {
                text { "no theme" }
            }
            text { "secret {secret}" }
        }
    }
}

/// An APP component taking the SDK's handle — `Option<StackHandle>`: a
/// component prop needs a `Default`, which a handle has no sensible value
/// for (so natively, too, it is an `Option` or a `Ref`). `static`: the
/// handle is a value, not reactive data.
#[component]
pub fn PopButton(#[prop(static)] nav: Option<stack_navigator::StackHandle>) -> Element {
    ui! {
        button(label = "app pop", on_click = move || {
            if let Some(nav) = &nav {
                nav.pop();
            }
        })
    }
}

/// A remote screen taking the SDK's `StackHandle` as a prop (a pushed
/// screen: built after its navigator's handle exists), handing it on to an
/// app component.
#[component(remote)]
pub fn DetailScreen(nav: Option<stack_navigator::StackHandle>, id: u32) -> Element {
    let pop = nav.clone();
    ui! {
        view() {
            text { "remote detail {id}" }
            button(label = "remote pop", on_click = move || {
                if let Some(pop) = &pop {
                    pop.pop();
                }
            })
            PopButton(nav = nav)
        }
    }
}

// ---------------------------------------------------------------------------
// Props an app component's call site sets, and values crossing by key
// ---------------------------------------------------------------------------

/// Something the app defines with behavior, from an open set — the shape
/// of idea-ui's `ToneRef`: it can't cross as data, so it crosses by key.
pub trait Mood: 'static {
    fn key(&self) -> &'static str;
    fn say(&self, s: &str) -> String;
}

#[derive(Clone)]
pub struct MoodRef(pub Rc<dyn Mood>);
runtime_vocabulary::__remote_keyed!(MoodRef, |v| v.0.key());

/// Registered: a bundle may name it.
pub struct Loud;
impl Mood for Loud {
    fn key(&self) -> &'static str {
        "loud"
    }
    fn say(&self, s: &str) -> String {
        s.to_uppercase()
    }
}
runtime_vocabulary::__remote_key!(MoodRef, |v| v.0.key(), MoodRef(Rc::new(Loud)));

/// The default — NOT registered, so a bundle can't name it: it must never
/// cross. The app fills it in itself.
pub struct Secretive;
impl Mood for Secretive {
    fn key(&self) -> &'static str {
        "secretive"
    }
    fn say(&self, _: &str) -> String {
        "***".to_string()
    }
}
impl Default for MoodRef {
    fn default() -> Self {
        MoodRef(Rc::new(Secretive))
    }
}

/// Defined, but not registered: what a bundle can only have made itself.
pub struct Sly;
impl Mood for Sly {
    fn key(&self) -> &'static str {
        "sly"
    }
    fn say(&self, s: &str) -> String {
        s.to_string()
    }
}

/// An app component with a prop whose default can't cross.
#[component]
pub fn Say(#[prop(static)] text: String, #[prop(static)] mood: MoodRef) -> Element {
    ui! { text { mood.0.say(&text) } }
}

/// Leaves `Say`'s `mood` to the app's default, and names a registered one.
#[component(remote)]
pub fn Moods() -> Element {
    ui! {
        view() {
            Say(text = "quiet".to_string())
            Say(text = "hello".to_string(), mood = MoodRef(Rc::new(Loud)))
        }
    }
}

/// Names a mood the app has no key for.
#[component(remote)]
pub fn SlyMood() -> Element {
    ui! { Say(text = "x".to_string(), mood = MoodRef(Rc::new(Sly))) }
}

/// A host function taking a keyed value: app code reached with a mood
/// named by key.
#[runtime_core::host_fn]
pub fn mood_says(mood: MoodRef) -> String {
    mood.0.say("hi")
}

/// Calls [`mood_says`] with a mood the app has no key for, then with one it
/// has, writing each answer to the app's `said`.
#[component(remote)]
pub fn SlyCall(said: Signal<String>) -> Element {
    ui! {
        view() {
            button(label = "sly", on_click = move || said.set(mood_says(MoodRef(Rc::new(Sly)))))
            button(label = "loud", on_click = move || said.set(mood_says(MoodRef(Rc::new(Loud)))))
        }
    }
}

/// `Say`'s props as a NEWER build of it might declare them: one prop more.
#[runtime_core::props]
#[derive(Default)]
pub struct NewerSayProps {
    #[prop(static)]
    pub text: String,
    pub volume: u32,
}

/// A bundle built against that newer `Say`, imported from this app.
#[component(remote)]
pub fn NewerBundle() -> Element {
    #[cfg(idealyst_stream_guest)]
    let tree = runtime_vocabulary::__remote_import!(
        ::core::concat!(::core::module_path!(), "::Say"),
        NewerSayProps,
        NewerSayProps { text: "x".to_string(), volume: 3u32.into() },
        ::core::option::Option::Some(&["text", "volume"])
    );
    #[cfg(not(idealyst_stream_guest))]
    let tree = ui! { text { "only a bundle build sends this" } };
    tree
}

/// Remote components that misbehave on purpose, for the sandbox tests
/// (`tests/sandbox.rs`): each runs past one of a sandbox's limits, or
/// reaches for something a sandbox denies.
pub mod sandboxed {
    use std::cell::RefCell;

    use runtime_core::{component, signal, ui, Element};

    /// A cheap handler (`tick`) and one that never returns (`spin forever`).
    #[component(remote)]
    pub fn Spinner() -> Element {
        let ticks = signal(0i64);
        ui! {
            view() {
                text { "ticks {ticks}" }
                button(label = "tick", on_click = move || ticks.update(|t| t + 1))
                button(label = "spin forever", on_click = move || {
                    let mut i = 0u64;
                    loop {
                        i = std::hint::black_box(i.wrapping_add(1));
                    }
                })
            }
        }
    }

    thread_local! {
        static HOARD: RefCell<Vec<Vec<u8>>> = const { RefCell::new(Vec::new()) };
    }

    /// Allocates a megabyte at a time and keeps it, without end.
    #[component(remote)]
    pub fn Hoarder() -> Element {
        ui! {
            button(label = "hoard", on_click = move || HOARD.with(|h| loop {
                h.borrow_mut().push(vec![1u8; 1 << 20]);
            }))
        }
    }

    /// Recursion that can't be turned into a loop: the work after the
    /// call keeps every frame alive.
    #[inline(never)]
    #[cfg_attr(not(idealyst_stream_guest), allow(dead_code))]
    fn descend(n: u64) -> u64 {
        if n == 0 {
            return 0;
        }
        let below = descend(std::hint::black_box(n - 1));
        std::hint::black_box(below) + 1
    }

    /// Recurses a million calls deep.
    #[component(remote)]
    pub fn Deep() -> Element {
        ui! {
            button(label = "recurse", on_click = move || {
                std::hint::black_box(descend(std::hint::black_box(1_000_000)));
            })
        }
    }

    /// Makes 100 000 signals as it mounts.
    #[component(remote)]
    pub fn Flood() -> Element {
        let all: Vec<_> = (0..100_000i64).map(signal).collect();
        let n = all.len();
        ui! { text { "flooded {n}" } }
    }

    /// Starts 40 photos at once (`burst`), or one (`one`).
    #[component(remote)]
    pub fn Burst() -> Element {
        let done = signal(0i64);
        let shoot = move |n: usize| {
            for _ in 0..n {
                runtime_vocabulary::scoped_spawn::spawn_then(
                    spike_camera::take_photo(spike_camera::PhotoOptions { camera: "back".into() }),
                    move |_| done.update(|d| d + 1),
                )
            }
        };
        ui! {
            view() {
                text { "photos {done}" }
                button(label = "one", on_click = move || shoot(1))
                button(label = "burst", on_click = move || shoot(40))
            }
        }
    }

    /// Every primitive that reaches outside the app's window: an external
    /// link, an image on an allowed host and one on another, an overlay —
    /// and the app's own [`super::AppSheet`], which draws one.
    #[component(remote)]
    pub fn Outside() -> Element {
        use super::AppSheet;
        let failed = signal(0i64);
        ui! {
            view() {
                link(external = "https://example.com/out") {
                    text { "out link" }
                }
                image(src = "https://img.example.com/a.png")
                image(src = "https://evil.example.com/b.png", on_error = move || failed.update(|f| f + 1))
                text { "images failed {failed}" }
                overlay() {
                    text { "bundle overlay content" }
                }
                AppSheet()
            }
        }
    }
}

/// An APP component that draws over the app: a sandboxed bundle allowed to
/// build it still may not show its overlay.
#[component]
pub fn AppSheet() -> Element {
    ui! {
        overlay() {
            text { "app sheet content" }
        }
    }
}

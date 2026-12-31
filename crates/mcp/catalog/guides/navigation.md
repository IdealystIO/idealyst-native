+++
title = "Navigation — stacks, tabs, drawers & screens"
order = 50
tags = ["navigation", "tabs", "tab-bar", "drawer", "screens", "swap", "outlet", "stack", "router", "navigator"]
+++

# Navigation

Idealyst ships a navigator system that maps the platform-native navigation chrome (`UINavigationController`, Fragment back-stack, browser History) to a single author API.

## The two navigator SDKs

- **`stack-navigator`** — push/pop depth: `push` mounts a screen on a back stack, `pop` reveals the one below. Native swipe-back on iOS, system back on Android, browser History on web.
- **`swap-navigator`** — flat Select: one visible screen, no back stack. This is the substrate for **tab** and **drawer** experiences — the tab bar / drawer chrome is author layout (idea-ui-nav ships ready-made `AppShell`, `TabBar`, `Drawer`, `StackHeader` components). There is no separate tab- or drawer-navigator crate.

Both share the same builder shape (`::new(&ROOT)` + `.screen(...)` + `.layout(...)` + `.bind(...)`); they differ only in command vocabulary (Push/Pop/Replace/Reset vs Select) and screen retention.

Per [[native_first_layout_for_web]], per-screen chrome data (title, header buttons, back-lock) rides the navigator **screen options** (`.title(...)`, `.header_right(...)` — not the `style` system). The `.layout(...)` builder is the author shell that wraps the navigator's outlet and renders that data; the same shell renders on every backend, and on mobile the native bar machinery consumes the same screen-option slots.

## Building a stack navigator

Navigators are built with a fluent **builder** — there is no `ui!` tag sugar for the stack navigator. `ui! { StackNavigator { Screen(name = ...) } }` **does not compile**; routes are typed consts and screens are registered with `.screen(route, |params| ...)`:

```rust
use idealyst::primitives::navigator::HeaderButton;
use idealyst::{component, ui, Element, Ref, Route, Screen};
// BOTH extension traits must be in scope: `StackBuilder` provides
// `.screen(...)` / `.layout(...)` / `.bind(...)` on the builder, and
// `StackScreenExt` provides `.title(...)` / `.header_right(...)` on `Screen`.
// Omitting `StackBuilder` fails with "no method named `screen`".
use stack_navigator::{
    header_state, StackBuilder, StackContext, StackHandle, StackNavigator, StackScreenExt,
};

const HOME: Route<()> = Route::<()>::new("home", "/");
const DETAIL: Route<()> = Route::<()>::new("detail", "/detail");

#[component]
pub fn app() -> Element {
    // Filled by the framework at mount; screen closures capture it and
    // read it when a press actually happens.
    let nav: Ref<StackHandle> = Ref::new();

    let builder = StackNavigator::new(&HOME)
        .screen(HOME, move |_| Screen::new(home_page(nav)).title("Home"))
        .screen(DETAIL, |_| {
            Screen::new(detail_page())
                .title("Detail")
                .header_right(HeaderButton::text("Edit").on_press(|| {}))
        });

    ui! { builder.bind(nav) }
}
```

Navigate imperatively through the bound handle:

```rust
nav.get().map(|h| h.push(&DETAIL, ())).unwrap_or_default(); // pushes /detail
// h.pop() / h.replace(...) / h.reset(...) are the other commands.
```

**Typed route params**: a route can carry a typed payload that also round-trips through the URL. Declare `const NOTE: Route<NoteId> = Route::<NoteId>::new("note", "/note/:slug");`, implement `RouteParams` for `NoteId` (`to_path` fills `:slug`; `from_segments` parses it back), and the `.screen(NOTE, |params: NoteId| ...)` closure receives the typed value — including on a web cold load of `/note/<slug>`. Pushing with the wrong param shape is a compile error.

**When two patterns match the same URL** (`/projects/new` beside `/projects/:id`), the navigator picks the most specific one, deterministically: first the pattern that consumes more URL segments, then the one with more literal (non-`:param`) segments, then the screen registered first. So `/projects/new` opens the `new` screen and `/projects/42` the `:id` one, in either registration order — no need to make `from_segments` reject its siblings' literals. A `from_segments` that returns `None` still disqualifies its route for that URL.

The compile-checked **`stack_two_screens` recipe** (visible in `list(kind: "recipe")` once `stack-navigator = { workspace = true }` is in your `Cargo.toml`) is the full list + detail skeleton with a typed param and a layout shell — copy-paste it as a starting point.

## Adaptive presentation (list → detail)

Make the detail one stack route and give it a `Presentation`. The window's width then decides whether it is pushed or drawn over the list by a presenter. The URL, `depth`, Back and the screen itself are the same at every width, so there is no `is_wide()` in the app and no second copy of the detail.

```rust
use idea_ui_nav::present::{self, Edge};
use stack_navigator::{Presentation, StackBuilder, StackNavigator};

// Build a presenter once: routes that share it share its surface.
let detail = present::inline(Edge::Trailing);

StackNavigator::new(&PROJECTS)
    .screen(PROJECTS, |_| Screen::new(ui! { ProjectList() }).title("Projects"))
    .screen(PROJECT, |p: ProjectId| Screen::new(ui! { ProjectDetail(id = p.id) }).title("Project"))
    .present(PROJECT, Presentation::adaptive(detail))
    // `nav.presented` is where an inline region goes.
    .layout(|nav| ui! {
        view(style = row) {
            view(style = main_col) { { nav.outlet } }
            { nav.presented }
        }
    })
```

| `Presentation` | Wide window | Compact window |
| --- | --- | --- |
| `push()` (default) | pushed | pushed |
| `adaptive(presenter)` | the presenter | pushed |
| `adaptive(presenter).compact(other)` | the presenter | the other presenter |
| `over(presenter)` | the presenter | the presenter |

Wide starts at `Breakpoint::Lg`; `.wide_from(breakpoint)` moves it.

**Ready-made presenters** (`idea_ui_nav::present`). `modal` takes its options; the others have a `_with` form that does:

| Presenter | Shape | Modal | Closes on an outside press |
| --- | --- | --- | --- |
| `modal(ModalOptions::default())` | centered or top-anchored card, 640 × 720 | yes | yes |
| `sheet()` | bottom sheet, up to 78% of the height | yes | yes |
| `full_screen()` | the whole window | yes | nothing is outside |
| `drawer(edge)` | panel on an edge, 480 wide or 420 tall | yes | yes |
| `inline(edge)` | region beside the list, 400 wide or 320 tall | no | nothing |

`Edge::Leading` is the left edge and `Edge::Trailing` the right. `modal`, `sheet`, `full_screen` and `drawer` draw in an overlay, so they work without `{ nav.presented }` placed. An inline region needs it. Don't use `over(present::inline(..))`: a region beside the list has no room on a phone.

**Opening one.** A route link in the list replaces what is presented over it, and a link inside the surface pushes. From a press handler use `handle.show(&PROJECT, params)`, which does what the link does; `push` would stack one entry per row clicked. With nothing presented, both push.

**The header.** A presenter draws a back arrow (once the surface holds two entries), the screen's `header_left`, title and `header_right`, and a close button. So a detail screen draws no chrome of its own. A screen that hides the header (`hide_header(true)`, or the presenter's `header` option off) needs its own way out, `inject::<Presented>()` then `dismiss`: iOS has no Escape key and a full screen has nothing outside to press.

**An author's own surface** is `Presenter::new(|p: Presented| ..)`, placing `p.outlet()` once; `.modal(false)` for one the page stays live beside, `.exit_ms(n)` for an exit animation. `docs/primitives.md`, "Presented screens", is the full contract. The `list_detail` design recipe is the complete wiring.

**The address.** A screen with a presentation is written in the URL's fragment, over the page it was opened on: `/files?sort=name#settings/profile`. A reload or a shared link brings both back. See [Addresses of presented screens](#addresses-of-presented-screens).

**A default detail.** `.default_detail(DefaultDetail::new(GENERAL, ()))` (from `stack_navigator`) shows a presented route on a wide window while nothing else is over the stack's first screen, as a settings window opens on its first category. It adds nothing to `depth`, `active_path` or the history: mark the list's open row with `front_path`. Narrowing shows the bare list and keeps the screen mounted. Escape and Back on it go to whatever is outside the stack, and its surface draws no close button (`Presented::keeps_open`). The route needs a presentation whose presenter is `.modal(false)`, such as `present::inline`. `push_when_narrowed`, `back_leaves` and `fold_own_link` change what the history holds. Where its list is itself a presented screen, the address names the default while it shows (`/chat#settings/profile`). The `settings_categories` design recipe is the complete wiring.

## Addresses of presented screens

| On screen | Address |
| --- | --- |
| Settings over Chat, Profile picked | `/chat#settings/profile` |
| The same over Files, sorted by name | `/files?sort=name#settings/profile` |
| Project 42 over the project list | `/projects#projects/42` |
| Project 42, its route opted out | `/projects/42` |

The fragment holds the screen's own full path without the leading slash, then its query. The path and query in front of `#` stay the page's. `active_path`, `query`, `screen_state` and every navigator command still take and give a screen's own path: nothing in an app reads the fragment.

- The form is the same at every width. With several presented screens open the fragment names the front one.
- A link, a reload, `navigate` or a deep link with a fragment opens the screen over that page. On the web the server renders the page alone, since it never receives the fragment, and the screen opens in the first frame.
- The screen's own path (`/projects/42`, what a route link's `href` says) still opens it, and the address is rewritten.
- `Presentation::in_fragment(false)` keeps a route's own path in the address, for a page you want a server to render and a crawler to index. A route whose path begins with a parameter (`/:slug`) always does, and `in_fragment(true)` on one panics in debug.
- `DefaultDetail::in_fragment(on)` says whether the default is named while it shows. Unset, it is when its list is in the fragment.
- A fragment that names no presented route is an anchor, as ever. Both at once is `#settings/profile;photo`: open Profile, then scroll to `photo`. A `;` inside the screen's path or query is written `%3B`.

## Passing state to a screen

Route params answer *which* screen (`/items/5`). **Screen state** answers *how it is configured* — which tab is open, what the list is filtered to, what the user searched for. State is carried as **query params**, so it survives a reload, a shared link, and the Back button.

Implement `ScreenState` on the struct the screen wants pre-populated, then use the `_with_state` verbs:

```rust
use idealyst::{QueryParams, ScreenState, screen_state};

#[derive(Clone, Debug, Default, PartialEq)]
struct Filters { tab: String, page: u32 }

impl ScreenState for Filters {
    fn to_query(&self) -> QueryParams {
        QueryParams::new()
            .with("tab", self.tab.clone())
            .with("page", self.page.to_string())
    }
    fn from_query(q: &QueryParams) -> Option<Self> {
        // Fill every missing field with a default so a truncated or
        // hand-edited URL degrades instead of failing to route.
        Some(Filters {
            tab: q.get("tab").unwrap_or("all").to_string(),
            page: q.get_as("page").unwrap_or(1),
        })
    }
}

// Navigating: writes `/inbox?tab=starred&page=2`.
nav.push_with_state(&INBOX, (), Filters { tab: "starred".into(), page: 2 });

// Reading, inside the screen builder:
.screen(INBOX, |_| {
    let filters = signal(screen_state::<Filters>().unwrap_or_default());
    // …
})
```

`screen_state` returns the same value whether the user got here by tapping through the app or by pasting the URL. That equivalence is the reason state is encoded as query params rather than as an opaque payload — an opaque payload evaporates on reload, which forces every screen to grow a second "but what if there's no state" path.

Three rules worth knowing:

- **Query params never change route identity.** `/inbox?tab=a` and `/inbox?tab=b` are the same screen: changing the query updates state *without remounting*, so a filter change doesn't reset scroll position or focus. To react to those changes, read the live query rather than the build-time `screen_state()` snapshot: `inject::<ScreenNav>()` and its `active_query()` from inside the screen, or `inject::<StackNav>().query` / `SwapNav::query` from a layout.
- **Use `replace_with_state` for filter changes**, not `push_with_state`. Replace rewrites the current entry, so Back leaves the screen instead of stepping through every intermediate filter value.
- **A route pattern can carry defaults**: `Route::new("inbox", "/inbox?tab=unread")`. Explicit state overrides a pattern default key by key.

On backends with no address bar (iOS, Android, desktop, terminal) there is nowhere durable to store the query, so the URL round-trip is a no-op there — but the in-memory path is identical, and a screen reads its state exactly the same way on every backend.

### A screen that owns a Back entry

A screen sometimes swaps an inner view, and Back should undo that swap instead of leaving the screen: pages of a tab beside a list that must not rebuild, say. Use query state on the screen's own route. `select_with_state` on the active route adds a history entry without rebuilding the screen, and the screen follows the query:

```rust
#[derive(Clone, Default)]
struct BidPage { page: String }

impl ScreenState for BidPage {
    fn to_query(&self) -> QueryParams {
        QueryParams::new().with("page", self.page.clone())
    }
    fn from_query(q: &QueryParams) -> Option<Self> {
        Some(Self { page: q.get("page").unwrap_or("summary").to_string() })
    }
}

// In the screen. `ScreenNav`, not `SwapNav`: it is there for the first screen
// too, and it is this screen's navigator however deeply navigators nest.
.screen(BIDS, |_| {
    let nav = inject::<ScreenNav>().expect("inside a screen");
    let page = rx!(nav.active_query().and_then(|q| BidPage::from_query(&q)).unwrap_or_default().page);
    ui! { BidPages(page = page) }
})

// Moving to another page. Back returns to the one before.
nav.select_with_state(&BIDS, (), BidPage { page: "scope".into() });
```

- **`active_query()` returns `None` while the screen is not on show**, so a kept-alive screen doesn't react to a sibling's query, even one of the same route (`/items/1` behind `/items/2`).
- **`ScreenNav::is_shown()` says whether this screen is the one on show**: its navigator's active screen, inside a screen that is itself on show. It is tracked; `is_shown_untracked()` is the form for an event handler. Portals in a screen hide while it is not shown (a field focused in one is blurred first, and is not refocused when the screen returns), and `on_key` listeners in it ignore key downs.
- **The history entry is a web behaviour.** Backends with no address bar have no entry to return to: the state changes the same way, but system Back on Android doesn't step through it. A screen that needs that too adds its own `on_back` handler, moves to the previous page and returns `BackOutcome::Consume`.

## Building a swap (tab) navigator

**Tabs and drawers are the swap navigator**, not a separate crate. A `swap-navigator` is a flat set of co-equal screens — selecting one swaps the single visible screen (no back stack). The tab bar (or drawer) is *author layout* wrapped around the navigator's outlet: idea-ui-nav ships a ready-made `TabBar` you wire to the navigator's reactive `active_route` / `on_select`.

Same fluent builder as the stack — there is **no `ui!` tag sugar**. Import the `SwapBuilder` extension trait, or `.screen(...)` / `.layout(...)` won't resolve ("no method named `screen`"):

```rust
use idea_ui_nav::{TabBar, TabItem};
use idealyst::{component, ui, Element, Ref, Route, Screen};
// SwapBuilder is the EXTENSION TRAIT that adds `.screen(...)` / `.layout(...)` /
// `.bind(...)` to the builder — omitting it fails with "no method named `screen`".
use swap_navigator::{SwapBuilder, SwapHandle, SwapNavigator};

const HOME: Route<()> = Route::<()>::new("home", "/");
const SEARCH: Route<()> = Route::<()>::new("search", "/search");
const PROFILE: Route<()> = Route::<()>::new("profile", "/profile");

#[component]
pub fn app() -> Element {
    let nav: Ref<SwapHandle> = Ref::new();

    let builder = SwapNavigator::new(&HOME)
        .screen(HOME, |_| Screen::new(home_page()))
        .screen(SEARCH, |_| Screen::new(search_page()))
        .screen(PROFILE, |_| Screen::new(profile_page()))
        // The layout OWNS the tree and splats `{ nav.outlet }` exactly once.
        // The outlet fills by default (`flex: 1 1 0`), so it takes the
        // remaining height and the bar sits below it.
        .layout(|nav| ui! {
            view {
                { nav.outlet }
                TabBar(
                    items = vec![
                        TabItem::new("home", "Home"),
                        TabItem::new("search", "Search"),
                        TabItem::new("profile", "Profile"),
                    ],
                    active_route = nav.active_route,
                    on_select = nav.on_select,
                )
            }
        });

    ui! { builder.bind(nav) }
}
```

`TabItem::new(route_name, label)` — the first argument is the **route name** (`"home"`), matching the name in the `Route` const so `on_select` selects the right screen. `nav.active_route` drives which tab reads as active; `nav.on_select` is the tap handler. Because the swap navigator has no stack, back/forward on web maps to selecting the previous/next screen.

> **Outlet ordering trap.** A braced `{ nav.outlet }` placed *directly after* a component call (like `TabBar(...)`) is parsed as that component's children block (see the `.layout(...)` shell traps below). Splat the outlet **before** the `TabBar` — as above — or wrap either in its own `view { … }` slot so the outlet stays a sibling. For a bottom bar with a growing content area, wrap `{ nav.outlet }` in a `view(style = grow)` (`flex_grow: 1`) inside a column shell.

Switch screens imperatively through the bound handle with typed params:

```rust
nav.get().map(|h| h.select(&SEARCH, ()));
```

The compile-checked **`swap_three_screens_tab_bar` recipe** (visible in `list(kind: "recipe")` once `swap-navigator = { workspace = true }` is in your `Cargo.toml`) is the full three-screen + tab-bar skeleton — copy-paste it as a starting point.

## Writing a `.layout(...)` shell

`.layout(|nav: StackContext| ...)` supplies the author chrome that wraps the navigator's single **outlet** (the slot where the active screen mounts). The closure gets reactive nav state (`nav.active_route`, `nav.can_go_back`, `nav.depth`, `nav.screen_chrome`) plus `nav.pop` and the one-shot `nav.outlet`. Three traps:

1. **Splat the outlet bare — don't wrap it in a styled view.** The outlet ships its own fill rules (`flex: 1 1 0; min-height: 0` — see `outlet_fill_rules` / `screen_flow_fill_rules` in `runtime-core`'s `primitives/navigator/shared.rs`), which are what make the active screen absorb the remaining height and let grow-based screens (`flex_grow` canvases, fill-the-viewport editors) actually fill. A wrapper view with its own style replaces those rules and collapses such screens to content height.

2. **A braced splat directly after a component call parses as that component's children.** Inside `ui!`, a PascalCase component call may take an optional `{ ... }` children block — so this attaches the outlet to the header instead of making it a sibling:

   ```rust
   // WRONG — `{ nav.outlet }` becomes StackHeader's children block:
   ui! {
       view(style = shell) {
           StackHeader(state = state, show_back = nav.can_go_back, on_back = Some(nav.pop.clone()))
           { nav.outlet }
       }
   }
   ```

   Put the component call inside its own `view { ... }` slot (a primitive's children block is closed by its braces, so what follows is an ordinary sibling splat):

   ```rust
   // RIGHT — the header slot view closes, `{ nav.outlet }` is a sibling:
   ui! {
       view(style = shell) {
           view(style = header_slot) {
               StackHeader(state = state, show_back = nav.can_go_back, on_back = Some(nav.pop.clone()))
           }
           { nav.outlet }
       }
   }
   ```

3. **`StackHeader` roots in a growing `Surface` (`grow = 1.0`)** — dropped directly into a column shell it flex-grows and splits the viewport with the outlet. Keep it in a non-growing slot: the `header_slot` wrapper above should set `flex_grow: 0` / `flex_shrink: 0` (i.e. `flex: 0 0 auto`) so only the outlet grows. This wrapper does double duty with trap 2.

Derive the header's data from the active screen's slots (the native bar stays hidden; `StackHeader` renders on every backend): `let state = rx!(header_state(&nav.screen_chrome));` feeds `idea_ui_nav::StackHeader`, and `nav.can_go_back` gates the back affordance (`nav.pop` is a no-op at the root).

## Scroll position between screens

A navigator moves the scroll surface around its outlet when it changes screen, the same on every platform:

- **A new screen starts at its top**: a push, a replace or reset, or selecting a swap screen that isn't kept.
- **Going back returns to where you were**: a pop, a swap navigator's Back (`back_history(true)`), and the browser's Back and Forward each restore the offset that screen was left at.
- **A kept screen keeps its place**: under the default `MountPolicy::LazyPersistent`, selecting a tab you've visited before returns to its offset.
- **Re-selecting the screen on show** (only the query changes) leaves the scroll alone.

The surface is the nearest `scroll_view` around the outlet. That's the usual shape for a website or any long-page app: one page scroller shared by every screen, often with a footer below the outlet. A navigator nested in a screen, with no scroller of its own, scrolls the page its parent scrolls, and only the navigator that changed moves it. With no `scroll_view` around the outlet, the outlet itself is the surface, which matters only when you style the outlet as its own scroll box on web. Screens that put their own `scroll_view` inside the screen keep their own offsets anyway, since each screen has its own scroller.

You don't need a `Ref<ScrollViewHandle>` and an `on_defer(active_route, …)` that calls `scroll_to_top()`; drop that if you have one.

On web the framework sets `history.scrollRestoration = "manual"` so the browser doesn't also restore the document's scroll. A `#section` fragment then scrolls to the `view(anchor = "section")` of the screen it lands on (see "In-page anchors" in `docs/primitives.md`).

Turn it off for a navigator whose screens keep their own position on purpose, such as a chat view pinned to its newest message or a feed:

```rust
SwapNavigator::new(&INBOX)
    .screen(INBOX, |_| Screen::new(inbox()))
    .screen(THREAD, |_| Screen::new(thread()))
    .scroll_restoration(false) // this navigator never touches the scroll
```

`StackNavigator` has the same `.scroll_restoration(false)`. A stack with a native presenter (UIKit's push transitions) gives each screen its own view, so there is no shared surface to move.

## Page title and metadata

A screen declares its title, description, preview image and canonical URL with `set_page_metadata`, in its body (or from an effect inside it, once the data a title needs has loaded):

```rust
use idealyst::{set_page_metadata, PageMetadata};

set_page_metadata(PageMetadata {
    title: Some("Pricing · Acme".into()),
    description: Some("Plans and limits.".into()),
    ..Default::default()
});
```

- **Sharing and indexing fields:** `og_type` (`og:type`, e.g. `"website"`), `og_url` (`og:url`), `twitter_card` (`TwitterCard::Summary` or `TwitterCard::SummaryLargeImage`; when set, the title, description and image are also written as `twitter:title`, `twitter:description` and `twitter:image`) and `noindex: bool` (`<meta name="robots" content="noindex">`). Unfurlers want `og_image` and `og_url` absolute (`https://…`).
- **SSR and SSG** write it into each page's `<head>`: `<title>`, `description`, `og:title`, `og:description`, `og:image`, `rel=canonical`, and the sharing fields above. `backend_ssr::render_document_with(page, &DocumentOptions { lang: "fr", .. })` sets `<html lang>` (`render_document` writes `en`).
- **In the browser** the web backend keeps `document.title` and the same tags current as the app moves between screens: swapping, pushing, popping, and returning to a screen a `LazyPersistent` navigator kept mounted (which is not rebuilt, so the navigator puts its metadata back on top). A field no screen on show sets gets the served page's own value back.
- **Merging:** each field comes from the newest screen on show that sets it, so a layout or outer screen can set a site-wide description and each inner screen only its title. `noindex` is on while any screen on show sets it. A second call for the same screen replaces its first.
- **Over the dev wire** (`idealyst dev` runtime-server apps) every field reaches the client's backend the same way.
- Platforms without a document ignore it.

## Drawer responsiveness

The drawer navigator should switch between modal (mobile) and pinned (desktop) based on the active theme breakpoint, not a magic pixel threshold ([[drawer_pinned_above_smell]]). Read [[current_breakpoint]] and let the theme own the threshold.

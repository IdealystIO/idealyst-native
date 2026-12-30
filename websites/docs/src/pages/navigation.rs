//! Navigation page — built via the `docs!` macro.

use docs_macro::docs;
#[allow(unused_imports)]
use crate::shell::{CodeBlock, PageHeader, CodeBlockProps, PageHeaderProps};
#[allow(unused_imports)]
use idea_ui::{Typography, Card, Stack};

docs! {
    slug = "navigation",
    title = "Navigation",
    category = Reference,
    description = "Swap and stack navigators, chrome as author layout around the outlet, and the Link primitive — typed routes and ambient navigators.",
    related = ["primitives", "components", "refs", "styles"],
    concepts = [
        Route,
        RouteParams,
        Screen,
        SwapNavigator,
        StackNavigator,
        NavigatorOutlet,
        Link,
        AmbientNavigator,
        MountPolicy,
    ],

    section(heading = "Overview") {
        p("Navigation is how your app moves between screens. Idealyst ships \
           two navigator behaviors as SDK crates — ", code("swap-navigator"),
          " (a flat set of co-equal screens the user switches between) and ",
          code("stack-navigator"), " (push/pop with depth and a back-stack) \
           — plus a ", code("Link"), " primitive that declaratively \
           dispatches navigation without you wiring up a handle."),
        p("There is deliberately no tab navigator and no drawer navigator. \
           A \"tab bar\" or a \"drawer panel\" is ordinary author layout wrapped around the navigator's single \
           outlet — the analog of react-router's ",
          code("<Outlet/>"), ". A tab UI is a swap navigator whose ",
          code(".layout(|nav| …)"), " puts a bar under ", code("{nav.outlet}"),
          "; a drawer UI is the same navigator with the outlet wrapped in a \
           side panel. ", code("idea_ui_nav"), " ships themed chrome \
           components for the common shapes: ", code("TabBar"), ", ",
          code("Drawer"), ", ", code("AppShell"), " (pinned-sidebar ⇄ drawer), \
           and ", code("StackHeader"), "."),
        p("Both navigators share a substrate: typed routes, per-screen \
           reactive scopes, an ambient-navigator stack the ", code("Link"),
          " primitive reads, URL-pattern matching, and web URL sync \
           (history, deep links, scroll restore) provided by the framework. \
           What differs is the command vocabulary — ", code("Select"),
          " for swap, ", code("Push"), "/", code("Pop"), "/", code("Replace"),
          "/", code("Reset"), " for stack — and whether covered screens \
           exist below the visible one."),
        p("This page covers all of it: routes and params, declaring screens, \
           the two navigator behaviors, chrome as layout, headers, the ",
          code("Link"), " primitive, and nested navigators."),
    },

    section(heading = "Routes") {
        p("A route is a typed name plus a URL pattern. You declare each route \
           once, give it a stable identifier, and reuse it everywhere — on \
           navigators, in ", code("Link"), "s, in pushes:"),

        code(rust, r##"
            use idealyst::Route;

            pub const HOME:    Route<()>            = Route::new("home",    "/");
            pub const PROFILE: Route<ProfileParams> = Route::new("profile", "/profile/:id");
            pub const ABOUT:   Route<()>            = Route::new("about",   "/about");
        "##),

        p("The ", code("name"), " (first arg) is the in-navigator key — what \
           the framework and chrome components use to identify the route. \
           The ", code("path"), " (second arg) is the URL pattern web and \
           SSR map ", code("window.location"), " against. Native backends \
           ignore ", code("path"), "; they work purely from ",
          code("name"), " plus boxed params."),

        p("The generic ", code("P"), " is the typed payload the route carries. \
           For no-params routes, use ", code("()"), ". For routes that take \
           data, declare a struct and implement ", code("RouteParams"), ":"),

        code(rust, r##"
            use idealyst::RouteParams;
            use std::collections::HashMap;

            pub struct ProfileParams {
                pub id: u32,
            }

            impl RouteParams for ProfileParams {
                fn to_path(&self, _pattern: &str) -> String {
                    format!("/profile/{}", self.id)
                }

                fn from_segments(segments: &HashMap<String, String>) -> Option<Self> {
                    Some(Self {
                        id: segments.get("id")?.parse().ok()?,
                    })
                }
            }
        "##),

        p("The two methods round-trip your typed struct through a URL on web \
           and SSR. ", code("to_path"), " builds the URL when you navigate to \
           the route; ", code("from_segments"), " parses it back when the \
           browser's location changes (back/forward, deep links). Native \
           backends pass the boxed struct through directly and call ",
          code("from_segments"), " only to open a deep link."),
    },

    section(heading = "Why params are typed") {
        p(code("nav.push(&PROFILE, ProfileParams { id: 42 })"), " is a \
           compile-time check that the params match the route. If you try to \
           push a mismatched payload, the compiler rejects it. Inside the \
           framework, the params get boxed into ", code("Box<dyn Any>"),
          " for storage, and each screen builder downcasts back to its \
           declared type before rendering. There's only one place that \
           downcast can fail — if you fabricate a ", code("Route<X>"),
          " at runtime with the wrong ", code("P"), " — and the framework \
           panics with a clear message rather than silently using the wrong \
           data."),
    },

    section(heading = "Screens") {
        p("A ", code("Screen"), " is what a route's render closure returns: a \
           primitive tree plus optional per-screen options."),

        code(rust, r##"
            use idealyst::{Screen, ui};
            use stack_navigator::StackScreenExt;

            fn render_home(_params: ()) -> Screen {
                Screen::new(ui! {
                    // ...home page content
                })
                .title("Home")
            }
        "##),

        p("The ", code("Screen::new(...)"), " builder takes anything that \
           converts to an ", code("Element"), ". For stack screens, the ",
          code("StackScreenExt"), " trait (from ", code("stack-navigator"),
          ") adds chainable header options:"),

        list(
            [code(".title(\"...\")"), " — the screen title. The author's ",
             code("StackHeader"), " shows it on every backend."],
            [code(".header_left(HeaderButton::text(\"Edit\").on_press(...))"),
             " — leading header slot."],
            [code(".header_right(...)"), " — trailing header slot."],
            [code(".hide_header(true)"), " — hide the header entirely for \
              this screen."],
            [code(".back_enabled(false)"), " — while this screen is on top, \
              iOS's swipe-back and Android's system Back don't pop it (an \
              imperative ", code("pop"), " still does; at the root, Back \
              still leaves the app). Web and desktop have no back gesture \
              to lock."],
            [code(".fullscreen(true)"), " — full-screen (system bars \
              hidden) while this screen is on top, on iOS and Android. The \
              stack calls ", code("set_fullscreen"),
             " only when the top screen's request changes, so your own \
              calls stand between full-screen screens."],
        ),

        p("Swap screens draw no navigator chrome of their own, so they take \
           no options today. If you don't need options, return a bare ",
          code("Element"), " — the ", code("Into<Screen>"),
          " impl wraps it for you:"),

        code(rust, r##"
            fn render_home(_: ()) -> Element {
                ui! { /* ... */ }
            }
        "##),

        p("…and either navigator builder accepts it the same way."),
    },

    section(heading = "The swap navigator") {
        p(code("SwapNavigator"), " manages a flat set of co-equal screens. \
           There is no depth: selecting a screen swaps the one visible \
           screen in the outlet. It's the behavior behind tab UIs, drawer / \
           sidebar UIs, wizards, and site shells — the chrome around the \
           outlet is what makes each of those look different."),

        code(rust, r##"
            use swap_navigator::{SwapBuilder, SwapHandle, SwapNavigator};
            use idea_ui_nav::{TabBar, TabItem};
            use idealyst::{ui, Ref, Screen};

            let nav: Ref<SwapHandle> = Ref::new();

            let builder = SwapNavigator::new(&HOME)
                .screen(HOME,    |_| Screen::new(home_page()))
                .screen(SEARCH,  |_| Screen::new(search_page()))
                .screen(PROFILE, |p: ProfileParams| Screen::new(profile_page(p)))
                // The layout OWNS the chrome tree and splats `{nav.outlet}`
                // where the active screen renders. This one is a tab UI:
                .layout(|nav| ui! {
                    view(style = fill_column) {
                        view(style = grow) { { nav.outlet } }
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
        "##),

        p("The ", code(".layout(|nav| …)"), " closure receives a ",
          code("SwapContext"), ":"),

        list(
            [code("nav.outlet"),
             " — splat it (", code("{ nav.outlet }"),
             ") where the active screen mounts. It's a one-shot, non-",
             code("Clone"),
             " value: splat it exactly once, in one stable spot. It cannot \
              be branched into a reactive ", code("if"), " / ", code("when"),
             " — responsive layouts keep the outlet pinned and reactively \
              restyle the chrome around it."],
            [code("nav.active_route"), " — ",
             code("Signal<&'static str>"),
             ", the active screen's route name. Read it to highlight the \
              live tab or sidebar link."],
            [code("nav.active_path"), " — the active screen's full path."],
            [code("nav.on_select"),
             " — switch to a sibling screen by route name. What a tab bar \
              or sidebar link calls."],
        ),

        p("For programmatic switching with typed params, ", code(".bind(...)"),
          " fills a ", code("Ref<SwapHandle>"), " and ",
          code("handle.select(&PROFILE, ProfileParams { id: 42 })"),
          " builds the URL from the params and dispatches ", code("Select"),
          ". Selecting the already-active screen is a no-op."),

        p("If you skip ", code(".layout(...)"),
          " entirely, the outlet fills the navigator with no surrounding \
           chrome — useful when a parent already draws the chrome."),
    },

    section(heading = "Swap state preservation — MountPolicy") {
        p("How an inactive swap screen behaves is controlled by ",
          code("MountPolicy"), ", set navigator-wide via ",
          code(".mount_policy(...)"), ":"),

        list(
            [code("LazyPersistent"),
             " (default) — mount the screen the first time it's selected, \
              then keep it mounted. Switching away preserves its state \
              (scroll position, nested stack depth, form fields); switching \
              back is instant. Matches React Navigation's tab default."],
            [code("EagerPersistent"),
             " — mount every screen at navigator creation. Higher memory; \
              switches are pure visibility toggles. Use when all screens \
              are \"always live.\""],
            [code("LazyDisposing"),
             " — drop the inactive screen's scope (and its background work) \
              on switch; re-mount fresh on return. Lowest memory; loses \
              state. Matches browser semantics — both doc sites use it so \
              navigating away from a page tears its work down. On web, a \
              section rebuilt this way re-reads the address bar as it \
              mounts, so navigators nested inside it come back on the \
              screen the URL names rather than their configured initial."],
        ),
    },

    section(heading = "The stack navigator") {
        p(code("StackNavigator"), " is the push/pop sibling: ", code("push"),
          " mounts a screen on top of a back-stack, ", code("pop"),
          " removes the top and reveals the one below. The visible screen \
           is the top of the stack, swapped into the same single outlet. \
           Chrome is author layout here too — typically a ",
          code("StackHeader"), " above the outlet:"),

        code(rust, r##"
            use stack_navigator::{
                header_state, StackBuilder, StackHandle, StackNavigator, StackScreenExt,
            };
            use idea_ui_nav::StackHeader;
            use idealyst::{rx, ui, Ref, Screen};

            let nav: Ref<StackHandle> = Ref::new();

            let builder = StackNavigator::new(&LIST)
                .screen(LIST, {
                    let nav = nav.clone();
                    move |_| Screen::new(list_page(nav.clone())).title("Inbox")
                })
                .screen(DETAIL, |p: DetailParams| {
                    Screen::new(detail_page(p)).title("Detail")
                })
                .layout(|nav| {
                    let screen_chrome = nav.screen_chrome;
                    let state = rx!(header_state(&screen_chrome));
                    ui! {
                        view(style = fill_column) {
                            StackHeader(
                                state = state,
                                show_back = nav.can_go_back,
                                on_back = Some(nav.pop.clone()),
                            )
                            view(style = grow) { { nav.outlet } }
                        }
                    }
                });

            ui! { builder.bind(nav) }
        "##),

        p("The handle's commands (via the bound ", code("Ref<StackHandle>"),
          "):"),

        list(
            [code("nav.push(&DETAIL, DetailParams { id: 42 })"),
             " — push a new screen onto the top."],
            [code("nav.pop()"), " — pop the top screen (no-op at the root)."],
            [code("nav.replace(&route, params)"), " — replace the top of the stack."],
            [code("nav.reset(&route, params)"),
             " — clear the stack, mount the new route as the root. Useful \
              for post-login redirects."],
            [code("nav.inner().push_with_state(&route, params, state)"),
             " — push, carrying state for the screen to start from. The \
              ", code("_with_state"), " verbs (", code("push_with_state"), ", ",
             code("replace_with_state"), ", ", code("reset_with_state"), ", ",
             code("select_with_state"), ") live on the underlying ",
             code("NavHandle"), ", which ", code("inner()"),
             " returns. See below."],
        ),

        p("The ", code(".layout(|nav| …)"), " closure receives a ",
          code("StackContext"), " — the same ", code("outlet"), " / ",
          code("active_route"), " / ", code("active_path"),
          " as swap, plus stack-specific state:"),

        list(
            [code("nav.depth"), " — stack depth (1 at the root)."],
            [code("nav.can_go_back"),
             " — whether a pop is possible (depth > 1); gate the back \
              affordance on it."],
            [code("nav.pop"), " — pop the top screen."],
            [code("nav.screen_chrome"),
             " — the active screen's header slots, updated on every \
              navigation. Read it via ", code("stack_navigator::header_state"),
             " inside ", code("rx!"), " and feed the result to a ",
             code("StackHeader"), "."],
        ),

        p("Each pushed screen runs inside its own reactive scope. Popping \
           drops the scope — every signal, effect, and ref allocated inside \
           that screen is freed in one shot. You don't write screen-teardown \
           code."),
    },

    section(heading = "Stack retention — what happens below the top") {
        p("Covered screens follow ", code("StackRetention"),
          ", resolved per platform by default:"),

        list(
            [code("Retain"),
             " — covered screens stay alive (scope + detached node); pop \
              reveals them with all state intact. Native-stack semantics; \
              the default everywhere except web."],
            [code("Rebuild"),
             " — covered screens are disposed on push; pop re-mounts the \
              revealed screen from its URL (route pattern → typed params), \
              exactly like a fresh navigation after a refresh. Browser \
              semantics; the default on web. Also applies to cold-start \
              deep links: the synthesized parent entry is URL-only and \
              never mounts until you actually pop to it."],
            [code("PlatformDefault"),
             " — the default: ", code("Rebuild"), " on web, ",
             code("Retain"), " everywhere else."],
        ),

        p("Force either with ", code(".retention(...)"),
          " on the builder. Both are right for their platform — a native \
           stack keeps covered screens alive so back reveals them with \
           state intact, while a browser treats every navigation as \
           URL-driven."),
    },

    section(heading = "Screen state — pre-populating a screen") {
        p("Route params answer which screen you are on (", code("/items/5"),
          "). Screen state answers how that screen is configured — which \
           tab is open, what the list is filtered to, what the user \
           searched for. State travels as query params, so it survives a \
           reload, a shared link, and the back button."),

        p("Implement ", code("ScreenState"), " on the struct your screen \
           wants to start from:"),

        code(rust, r##"
            use idealyst::{screen_state, QueryParams, ScreenState};

            #[derive(Clone, Debug, Default, PartialEq)]
            struct Filters { tab: String, page: u32 }

            impl ScreenState for Filters {
                fn to_query(&self) -> QueryParams {
                    QueryParams::new()
                        .with("tab", self.tab.clone())
                        .with("page", self.page.to_string())
                }
                fn from_query(q: &QueryParams) -> Option<Self> {
                    // Give every field a fallback so a truncated or
                    // hand-edited URL degrades instead of failing to route.
                    Some(Filters {
                        tab: q.get("tab").unwrap_or("all").to_string(),
                        page: q.get_as("page").unwrap_or(1),
                    })
                }
            }

            // Navigating writes /inbox?tab=starred&page=2
            // (`nav` is a bound StackHandle; the state verbs live on NavHandle.)
            nav.inner().push_with_state(&INBOX, (), Filters { tab: "starred".into(), page: 2 });

            // Reading, inside the screen builder:
            .screen(INBOX, |_| {
                let filters = signal(screen_state::<Filters>().unwrap_or_default());
                // …
            })
        "##),

        p(code("screen_state"),
          " hands back the same value whether the user tapped through the \
           app or pasted the URL. That equivalence is why state is encoded \
           as query params instead of an opaque payload: an opaque payload \
           evaporates on reload, so every screen would need a second \
           \"arrived by link\" code path."),

        p("Three things worth knowing:"),

        list(
            ["Query params never change route identity. ",
             code("/inbox?tab=a"), " and ", code("/inbox?tab=b"),
             " are the same screen, so changing the query updates state \
              without remounting — a filter change won't reset scroll \
              position or focus. To react to those changes, read the \
              reactive ", code("query"), " signal on the navigator's world \
              context — ", code("inject::<StackNav>()"), " or ",
             code("inject::<SwapNav>()"), " (from ",
             code("idealyst::prims"),
             ") — rather than the build-time ", code("screen_state()"),
             " snapshot. The layout's ", code("StackContext"), " / ",
             code("SwapContext"), " do not carry it."],
            ["Use ", code("nav.inner().replace_with_state(...)"),
             " for filter changes, not ", code("push_with_state"),
             ". Replace rewrites the current entry, so back leaves the \
              screen instead of stepping through every intermediate filter \
              value."],
            ["A route pattern can carry defaults: ",
             code("Route::new(\"inbox\", \"/inbox?tab=unread\")"),
             ". Explicit state overrides a pattern default key by key."],
        ),

        p("On backends with no address bar — iOS, Android, desktop, \
           terminal — there is nowhere durable to store the query, so the \
           URL round-trip is a no-op there. The in-memory path is \
           identical, and a screen reads its state the same way on every \
           backend."),
    },

    section(heading = "Chrome is author layout — idea-ui-nav") {
        p("Because chrome is just layout, you can build any navigation UI \
           from plain views. ", code("idea_ui_nav"),
          " packages the common, themed shapes so you don't have to:"),

        list(
            [code("TabBar"),
             " — a themed tab bar for a swap navigator. Wire ",
             code("active_route = nav.active_route"), " and ",
             code("on_select = nav.on_select"),
             "; the active tab highlights via the live route and taps \
              dispatch ", code("Select"), "."],
            [code("Drawer"),
             " — a themed side panel wrapping the outlet: sliding panel, \
              tap-to-close scrim, mount-once. ", code("is_open"),
             " is a plain ", code("Signal<bool>"),
             " the author owns — a hamburger opens it, sidebar links close \
              it after selecting."],
            [code("AppShell"),
             " — the responsive \"pinned sidebar on desktop, drawer on \
              mobile\" shell. The sidebar builds exactly ONCE; pinned vs \
              drawer is static breakpoint styling that compiles to real ",
             code("@media"),
             " rules on web and SSR, so the server-rendered first paint is \
              viewport-correct with no JS and crossing the breakpoint never \
              remounts anything. Configure with ", code("is_open"), ", ",
             code("pin_at"), " (default ", code("Breakpoint::Lg"), "), and ",
             code("width"), "; use ", code("sidebar_pinned(pin_at)"),
             " to hide the hamburger / skip drawer-closing while pinned. \
              Opening the drawer puts the soft keyboard away; ",
             code("dismiss_keyboard = false"), " turns that off. The drawer \
              slides over the screen; ",
             code("drawer_motion = DrawerMotion::Push"),
             " slides the screen aside with it instead, by its width and \
              on the same ease. The screen is moved, never laid out \
              narrower, the scrim stays over it, and under reduce-motion \
              it moves at once. ",
             code("AppFrame"), " takes the same prop."],
            [code("StackHeader"),
             " — a themed top bar for stack screens, on every backend. It \
              reads the active screen's ", code("StackHeaderState"),
             " and renders nothing when the screen set ", code("hide_header"),
             ". The native bar is always hidden, so this is the only header \
              and you place it unconditionally."],
        ),

        code(rust, r##"
            // The docs site's own shell: swap navigator + AppShell.
            SwapNavigator::new(&OVERVIEW)
                .screen(OVERVIEW, |_| Screen::new(overview_page()))
                // ...more screens...
                .mount_policy(MountPolicy::LazyDisposing)
                .layout(move |nav| ui! {
                    AppShell(
                        sidebar = vec![sidebar(nav.active_route)],
                        is_open = drawer_open,
                        pin_at = Breakpoint::Lg,
                        width = 260.0,
                    ) {
                        // The one stable spot for the one-shot outlet:
                        { nav.outlet }
                    }
                })
        "##),
    },

    section(heading = "What backends do") {
        p("Both SDKs lower to the vocabulary's built-in ",
          code("swap_navigator"), " / ", code("stack_navigator"),
          " handlers. Each is one backend-neutral registry handler that \
           builds the layout with an outlet, mounts and releases per-screen \
           subtrees, and swaps nodes using the ordinary node ops every \
           backend already has — there are no per-backend twins to drift \
           apart. Two surfaces get extra treatment:"),

        list(
            [code("Web"),
             " — URL sync is substrate-provided and automatic: ",
             code("Select"), " and ", code("Push"), " write ",
             code("history.pushState"),
             " entries, browser back/forward reconcile into ordinary nav \
              commands, cold-start deep links seed the right screen, and \
              per-entry scroll offsets restore on back. Each entry the \
              sync writes carries a small tag in history.state (under \
              __idealyst_nav, beside anything else the app keeps there), \
              so a Back or Forward the user presses while a programmatic \
              pop is still traversing is told apart from the pop and \
              followed. A navigator that \
              mounts LATER — a disposed section rebuilt by Back, or a \
              shell remounted by a signal — resolves the live URL the same \
              way a cold link does, whenever that URL names something \
              below the navigator's own base; when it stops at the base, \
              the configured initial stands. The handlers never touch the \
              URL themselves."],
            [code("iOS / Android"),
             " — the stack still FEELS native: inside the outlet lives a \
              real ", code("UINavigationController"),
             " (interactive swipe-back, native transitions) or, on \
              Android, a view-level container (", code("RustStackPresenter"),
             ") that plays Material's shared-axis transition and takes \
              system Back while more than one screen is stacked. The stack \
              SDK installs these presenters itself on iOS and Android. The \
              native bar is always hidden — the header is the author's ",
             code("StackHeader"),
             ", driven by the same ", code("screen_chrome"),
             " state, so every backend renders the same chrome with native \
              transition mechanics underneath."],
        ),

        p("Navigators need no per-backend registration at all: the handler \
           is a built-in, installed by ", code("register_builtins"),
          " on every host including SSR/SSG and the runtime-server \
           recorder. Building the navigator is enough — screen swaps ship \
           as plain node ops over the wire in ", code("idealyst dev"),
          "'s non-local mode for the same reason."),
    },

    section(heading = "Deep links") {
        p("A link from outside the app — ", code("myapp://settings/about"),
          " or ", code("https://example.com/settings/about"),
          " — opens the screen at its path. It doesn't matter whether the \
           link launched the app or arrived while it was running: the \
           navigators resolve the path the same way they resolve a URL on \
           web, including nested navigators and the back stack below a \
           linked stack screen. For a custom scheme the part after ",
          code("://"), " is the path; for a web link it is the URL's path."),

        p("Declare the links under ", code("[package.metadata.idealyst.app.links]"),
          " (", code("schemes"), ", ", code("domains"), ", and the IDs the \
           domain verification files need); the build adds what each \
           platform requires. To see links, hold one until sign-in, or \
           replay it later, use the ", code("deep-link"), " SDK (",
          code("on_link"), ", ", code("intercept"), ", ", code("route_link"),
          "). The full guide is ", code("docs/deep-links.md"), "."),
    },

    section(heading = "The Link primitive") {
        p("Imperative navigation works fine — ",
          code("nav.push(&route, params)"), " from a button's ",
          code("on_click"), " — but it has costs:"),

        list(
            ["You have to thread a handle ", code("Ref"),
             " through every component that needs to navigate."],
            ["The browser's link semantics (right-click \"copy link\", \
              cmd-click new tab, hover URL preview, keyboard activation, \
              the ", code("link"),
             " accessibility role) need separate wiring."],
            ["Static analysis tooling can't see what links your screens \
              expose, because they're hidden inside click handlers."],
        ),

        p(code("Link"), " solves all three:"),

        code(rust, r##"
            ui! {
                link(route = &PROFILE, params = ProfileParams { id: 42 }) {
                    text { "Open profile" }
                }
            }
        "##),

        p("What you get:"),

        list(
            [code("Web"), ": emits a real ", code("<a href=\"/profile/42\">"),
             " so the browser's link contract works. Right-click, \
              cmd-click, keyboard activation, screen readers — all of it."],
            [code("Native"),
             ": an invisible tappable wrapper. The press dispatches \
              in-process against the captured navigator."],
            ["Static introspection: future tooling can extract the link \
              graph by walking the primitive tree."],
            ["No prop drilling: the ", code("Link"),
             " reads the ambient navigator — the closest enclosing \
              navigator whose screen is building this subtree — and \
              dispatches through it."],
        ),

        p("The command a link dispatches follows the ambient navigator's \
           behavior: inside a swap navigator the installed link activator \
           rewrites activation to ", code("Select"),
          " (links switch, never push); inside a stack it defaults to ",
          code("Push"), ". A bare ", code("link(route = ..., params = ...)"),
          " therefore does the right thing in any context."),
    },

    section(heading = "Nested navigators") {
        p("Navigators nest by putting one navigator inside another's \
           screen. A common app shape — drawer shell at the root, tabs in \
           one section, a stack inside a tab — is three navigators deep, \
           every level author-chromed (this is exactly the ",
          code("examples/nav-showcase"), " structure):"),

        code(rust, r##"
            // Root: swap + Drawer chrome
            SwapNavigator::new(&D_HOME)
                .screen(D_HOME,     |_| Screen::new(tabs_section()))
                .screen(D_SETTINGS, |_| Screen::new(settings_stack()))
                .layout(move |nav| ui! {
                    Drawer(sidebar = sidebar(nav.on_select.clone()), is_open = drawer_open) {
                        { nav.outlet }
                    }
                });

            // "Home" section: swap + TabBar; the Feed tab hosts a stack
            fn tabs_section() -> Element {
                let builder = SwapNavigator::new(&T_FEED)
                    .screen(T_FEED,   |_| Screen::new(feed_stack()))
                    .screen(T_ALERTS, |_| Screen::new(alerts_page()))
                    .layout(|nav| ui! {
                        view(style = fill_column) {
                            view(style = grow) { { nav.outlet } }
                            TabBar(
                                items = vec![
                                    TabItem::new("feed", "Feed"),
                                    TabItem::new("alerts", "Alerts"),
                                ],
                                active_route = nav.active_route,
                                on_select = nav.on_select,
                            )
                        }
                    });
                ui! { builder }
            }

            // Feed: a stack (list → detail) inside the Feed tab
            fn feed_stack() -> Element { /* StackNavigator::new(&F_LIST)… */ }
        "##),

        p("A ", code("Link"), " inside the feed stack's detail screen \
           targets that stack — not the tabs, not the drawer. The \
           ambient-navigator stack pushes each navigator's control plane \
           as its screens build, so ", code("Link"),
          " always finds the innermost navigator by default."),

        p("If you need to break out — e.g. a \"log out\" link inside a \
           deeply nested screen needs to reset the root navigator — \
           capture the outer navigator's handle ", code("Ref"),
          " and call its imperative methods directly."),

        p("Combined with the swap default ", code("MountPolicy::LazyPersistent"),
          ", nested stacks keep their state: navigate three levels deep \
           into the Feed tab, switch to Alerts, switch back — you're still \
           three levels deep. The nested stack's screens are still \
           mounted; their signals still hold their values."),
    },

    section(heading = "Sizing — navigators and outlets fill") {
        p("The navigator's root fills its container by default (width/height \
           100% + ", code("flex-grow: 1"),
          "), so an app whose root is a navigator fills the viewport on \
           every backend. The outlet fills too: a style-less ",
          code("{nav.outlet}"),
          " defaults to a bounded, fillable flex region (",
          code("flex: 1 1 0"), " + ", code("min-height: 0"),
          "), so screens that assume they can fill — and scroll views that \
           need a bounded height — work with zero configuration. Override \
           either by styling it: ", code(".style(s)"), " on the ",
          code("SwapNavigator"), " / ", code("StackNavigator"),
          " builder replaces the root's default, and ",
          code("navigator_outlet().style(s)"), " in the layout, in place of ",
          code("{nav.outlet}"), ", replaces the outlet's."),
    },

    section(heading = "Scopes and lifecycle, recap") {
        p("Three lifecycle properties worth keeping in mind:"),

        list(
            ["Each mounted screen has its own reactive scope. When the \
              screen unmounts (pop with ", code("Rebuild"),
             " retention, swap-away with ", code("LazyDisposing"),
             "), the scope drops. Every signal, effect, and ref allocated \
              inside is freed."],
            ["Backend nodes survive when their identity is stable. Hot \
              reload preserves a screen's nodes if the screen's place in \
              the tree hasn't moved."],
            ["Navigation state itself is reactive. The layout closure's \
              context signals (", code("active_route"), ", ",
             code("active_path"), ", ", code("depth"), ", ",
             code("can_go_back"), ", ", code("screen_chrome"),
             ") are the walker's scoped nav-state mirrors — chrome and \
              external code subscribe to them like any other signal, and \
              they're freed with the navigator."],
        ),
    },

    section(heading = "Where to read more") {
        list(
            ["Routes and params — the full ", code("RouteParams"),
             " trait, the pattern matching algorithm, and the URL ↔ \
              typed-payload story."],
            ["The ", code("Link"), " primitive — every prop and how the \
              ambient stack works in detail."],
            [link("Primitives", to = "primitives"), " — where ",
             code("navigator"),
             " and the outlet sit among the other primitives."],
            [link("Writing a backend", to = "writing-a-backend"),
             " — a backend needs nothing navigator-specific; the \
              handlers run on the node ops it already implements."],
            ["Hot reload — how navigation state survives source edits."],
        ),
    },
}

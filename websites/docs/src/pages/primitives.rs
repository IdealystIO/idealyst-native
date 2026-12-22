//! Primitives page — built via the `docs!` macro.
//!
//! Migrated from `docs-content-plan/02-primitives.md`. The macro emits
//! `pub fn page() -> Element` and `pub static PAGE_META: PageMeta`.

use docs_macro::docs;
#[allow(unused_imports)]
use crate::shell::{CodeBlock, PageHeader, CodeBlockProps, PageHeaderProps};
#[allow(unused_imports)]
use idea_ui::{Typography, Card, Stack};

docs! {
    slug = "primitives",
    title = "Primitives",
    category = Foundation,
    description = "The fixed set of things the framework knows how to put on screen.",
    related = ["reactivity", "styles", "lists", "navigation", "robot"],
    concepts = [Element, Container, Content, Input, ReactiveControlFlow],

    section(heading = "Overview") {
        p("Primitives are the fixed set of things the framework knows how to put \
           on screen. Every Idealyst app — and every component library built on \
           top of the framework, including idea-ui — reduces to a tree of these."),
        p("Each primitive is a mount handler on the scene registry, generic \
           over the capability traits it calls through. Adding one to the \
           FIRST-PARTY set means adding a capability every backend is then \
           expected to carry, so the cost is high and deliberately so — but \
           the registry itself is open: a third-party crate registers its own \
           payload the same way (see ",
          link("Third-party primitives", to = "third-party-primitives"),
          "). What you build out of the primitives is unbounded."),
    },

    section(heading = "What every primitive shares") {
        p("A few things are true of every primitive on this page, so they're \
           worth saying once instead of repeating per entry:"),
        list(
            ["Styles are orthogonal. Every primitive takes an optional ",
             code("style"), " slot. A primitive can have any style applied to \
             it, and styling is its own subsystem — see Styles for the full story."],
            ["Refs are optional. Primitives take ", code("bind = my_ref"),
             " so parent code can hold a handle to the underlying node and call \
              imperative methods on it. See Refs."],
            ["Test ids are optional. Primitives accept a ", code("test_id"),
             " in every build; when the app is built with ", code("--features robot"),
             ", the Robot introspection layer uses it to find the node. See Robot."],
            ["Some primitives are reactive on their content. When an input is a \
             closure that reads a signal (or a ", code("format!"), " that reads ",
             code(".get()"), "), the framework wraps that read in an Effect and \
             updates the live node when the signal changes. The relevant \
             primitives note this below."],
        ),
    },

    section(heading = "Containers") {
        p("The structural primitives — boxes, scrolling boxes, and tappable boxes. \
           Everything else nests inside one of these at some level."),
    },

    section(heading = "View") {
        p("A generic box. The structural workhorse — everything composes inside \
           a View at some level."),
        code(rust, r##"
            ui! {
                view(style = my_view_style()) {
                    text { "hello" }
                    text { "world" }
                }
            }
        "##),
        p("Children are a flat list of primitives, laid out by the platform's \
           flex engine (via runtime-layout on native backends, via the \
           browser on web). A View has no behavior of its own — no press target, \
           no scrolling, no clipping unless its style says so."),
        p("Optional ", code("safe_area"), " opts the view into per-side \
           safe-area padding. The backend reactively adds the platform's inset \
           (status bar, home indicator, dynamic island) to the matching sides; \
           rotation and dynamic-island changes propagate without a rebuild."),
    },

    section(heading = "ScrollView") {
        p("A View that scrolls. Vertical by default; ", code("horizontal = true"),
          " flips the axis. A horizontal scroller's content is as wide as \
           what it holds, not the viewport; give it ", code("min_width: 100%"),
          " to fill the viewport when it is shorter."),
        code(rust, r##"
            ui! {
                scroll_view {
                    // ...children scroll vertically
                }
            }
        "##),
        p("Maps to a ", code("div"), " with ", code("overflow: scroll"), " on \
           web, ", code("UIScrollView"), " on iOS, ", code("ScrollView"), " or ",
          code("HorizontalScrollView"), " on Android. Like ", code("View"),
          ", it can opt into safe-area padding per side — useful at the screen \
           root so content can pass under the status bar while headers respect \
           the inset."),
    },

    section(heading = "pressable") {
        p("A View that's also tappable. No native chrome — the visual is whatever \
           its children and style say it is. ", code("on_click"), " takes the same \
           shapes as on ", code("button"), "; ", code("disabled"), " makes it inert, and ",
          code("activation = PressActivation::Down"), " fires on the press instead of \
           the release (what a menu button wants)."),
        code(rust, r##"
            use idealyst::{ui, Role};

            ui! {
                pressable(on_click = move || open_sheet(), a11y_role = Role::MenuItem) {
                    text { "Open" }
                }
            }
        "##),
        p("Use pressable when you want button behavior without button visuals: \
           tappable card surfaces, menu rows, custom-styled buttons whose look \
           is owned by the stylesheet. For a button with a label and native \
           semantics (form submission, default focus ring), use ", code("Button"),
          " instead."),
        p("State styling works the same as any other primitive — ",
          code("state hovered { ... }"), ", ", code("state pressed { ... }"), ", ",
          code("state focused { ... }"), ", ", code("state disabled { ... }"),
          " blocks in a stylesheet apply automatically."),
    },

    section(heading = "Content") {
        p("Primitives that render media — text runs, bitmaps, vector icons, \
           and embedded web content."),
    },

    section(heading = "Text") {
        p("A run of text."),
        code(rust, r##"
            ui! {
                text { "Hello, Idealyst" }
                text { format!("Count: {}", count.get()) }
            }
        "##),
        p("The child can be any expression that produces a string. If the \
           expression reads a signal (via ", code(".get()"), "), the framework \
           wraps the read in an Effect and updates the live node when the signal \
           changes. A static literal is computed once and never updated."),
    },

    section(heading = "Image") {
        p("A bitmap from a URL."),
        code(rust, r##"
            ui! {
                image(src = "https://example.com/avatar.png", alt = "Avatar")
            }
        "##),
        p(code("src"), " accepts a string or a closure for reactive URLs. ",
          code("alt"), " maps to the platform accessibility label (", code("alt"),
          " on web, ", code("accessibilityLabel"), " on iOS, ",
          code("contentDescription"), " on Android). Codec support is whatever \
           the platform handles natively."),
    },

    section(heading = "Icon") {
        p("A vector icon, rendered as inline SVG on web, ", code("CAShapeLayer"),
          " on iOS, and an ", code("android.graphics.Path"),
          " drawable on Android."),
        code(rust, r##"
            ui! {
                icon(data = icons_lucide::CHEVRON_RIGHT)
            }
        "##),
        p("The icon registry is tree-shakeable — only icons referenced by your \
           code end up in the binary. Icons support a reactive ", code("color"),
          " override and a stroke-draw animation (the path can progressively \
           reveal itself). See the Icons page for the registry and authoring \
           custom icons."),
    },

    section(heading = "Video") {
        p("Video playback lives in the ", code("video"),
          " SDK crate, not the builtin primitive set. ",
          code("AVPlayerLayer"), " on iOS and macOS, ",
          code("android.widget.VideoView"), " on Android, ",
          code("<video>"), " on web. Add the dependency and pass ",
          code("video::register"), " to the app's boot call (",
          code("start_in(\"#app\", video::register, app)"),
          "), which installs its handler on the scene registry."),
        code(rust, r##"
            use video::prelude::*;
            ui! {
                { Video(VideoProps {
                    source: url("https://example.com/clip.mp4"),
                    autoplay: true,
                    controls: true,
                    ..Default::default()
                }) }
            }
        "##),
    },

    section(heading = "WebView") {
        p("Embedded web content lives in the ", code("webview"),
          " SDK crate, not the builtin primitive set. An iframe on web, \
           WebKitGTK on Linux, WebView2 on Windows. iOS and Android have no \
           native renderer yet and show the host's \"not supported\" placeholder. \
           Pass ", code("webview::register"),
          " to the app's boot call, then use the tag:"),
        code(rust, r##"
            use webview::WebView;

            ui! {
                view {
                    WebView(url = webview::url("https://example.com"))
                }
            }
        "##),
    },

    section(heading = "Inputs") {
        p("All four input primitives are controlled: the parent owns the value \
           as a signal, and the input round-trips through ", code("on_change"), "."),
    },

    section(heading = "Button") {
        p("A labeled tappable with native button semantics."),
        code(rust, r##"
            ui! {
                button(
                    label = "Increment",
                    on_click = move || count.update(|n| n + 1),
                )
            }
        "##),
        p("Optional ", code("leading_icon"), " / ", code("trailing_icon"),
          " render before/after the label using the platform's native \
           button-icon API (", code("UIButton.setImage"), " on iOS, compound \
           drawable on Android, inline SVG on web)."),
        p("The optional ", code("disabled"), " is a reactive flag — a closure \
           that returns ", code("bool"), ". When it flips, the framework marks \
           the native widget inert and toggles the ", code("state disabled"),
          " styling block."),
    },

    section(heading = "TextInput") {
        p("A text field whose value is owned by the parent."),
        code(rust, r##"
            let value = signal(String::new());

            ui! {
                text_input(
                    value = value,
                    on_change = move |s| value.set(s),
                    placeholder = "Search...",
                )
            }
        "##),
        p("The framework writes the value back into the native widget when the \
           signal changes (cyclic but stable — widgets no-op when set to their \
           current value)."),
    },

    section(heading = "Toggle") {
        p("A switch / checkbox bound to a ", code("Signal<bool>"), "."),
        code(rust, r##"
            let enabled = signal(true);

            ui! {
                toggle(
                    value = enabled,
                    on_change = move |v| enabled.set(v),
                )
            }
        "##),
        p("The optional ", code("disabled"), " takes a plain ", code("bool"),
          " or a live source. While it is on, the switch can't be flipped or \
           focused, ", code("on_change"), " never fires, and the ",
          code("state disabled"), " styling block applies. Every backend uses \
           its native disabled state."),
    },

    section(heading = "Slider") {
        p("A numeric slider with min/max bounds and an optional step."),
        code(rust, r##"
            let volume = signal(50.0);

            ui! {
                slider(
                    value = volume,
                    on_change = move |v| volume.set(v),
                    min = 0.0,
                    max = 100.0,
                    step = 5.0,
                )
            }
        "##),
        p("When ", code("step"), " is set, the framework snaps incoming ",
          code("on_change"), " values to the nearest step before dispatching — \
           behavior matches across backends, regardless of whether the platform \
           widget supports stepping natively."),
        p(code("slider"), " takes the same ", code("disabled"), " as ",
          code("toggle"), ": the knob can't be dragged or moved with the \
           keyboard, and ", code("on_change"), " never fires."),
    },

    section(heading = "Feedback") {
        p("Primitives whose only job is to show that something is happening."),
    },

    section(heading = "ActivityIndicator") {
        p("An indeterminate loading spinner. No methods, no value — it just spins. ",
          code("size"), " is ", code("Small"), " (the default) or ", code("Large"),
          "; ", code("color"), " is a ", code("Color"), "."),
        code(rust, r##"
            ui! {
                activity_indicator(size = ActivityIndicatorSize::Large, color = my_color)
            }
        "##),
    },

    section(heading = "Reactive control flow") {
        p("These forms express dynamic structure: they decide what to build \
           based on a signal, and rebuild atomically when the signal changes. You \
           write ordinary ", code("if"), ", ", code("match"), ", and ", code("for"),
          " inside ", code("ui!"), "; the macro picks the lowering."),
    },

    section(heading = "When") {
        p("Reactive ", code("if"), "/", code("else"),
          ". You usually don't construct this directly — write a plain ",
          code("if"), " inside ", code("ui!"),
          " whose condition reads a signal, and the macro lowers it to ",
          code("when(...)"), "."),
        code(rust, r##"
            ui! {
                if logged_in.get() {
                    text { "Welcome back!" }
                } else {
                    button(label = "Log in", on_click = move || logged_in.set(true))
                }
            }
        "##),
        p("When the condition changes, the old branch's scope drops (freeing \
           every signal, effect, and node inside it) and the new branch builds \
           in a fresh scope. See Reactivity for how this works."),
    },

    section(heading = "Switch") {
        p("Reactive multi-way match — the n-way version of ", code("when"),
          ". Write a ", code("match"), " inside ", code("ui!"),
          " whose scrutinee reads a signal, and the macro lowers it to ",
          code("switch(...)"), "."),
        code(rust, r##"
            ui! {
                match mode.get() {
                    Mode::Loading => { activity_indicator() }
                    Mode::Ready => { text { "ready" } }
                    _ => { text { "error" } }
                }
            }
        "##),
        p("The scrutinee type must be ", code("PartialEq"),
          ": the arm is rebuilt only when the value actually changes."),
    },

    section(heading = "Repeat") {
        p("Bulk children. A ", code("for"), " inside ", code("ui!"),
          " over a static range with a single-node body (",
          code("for i in 0..n { ... }"), ") lowers to a repeat, which mounts the \
           whole expansion in one batched backend call — one FFI hop instead of N."),
        p("Other loops pick their lowering from the iterator's type: a plain ",
          code("Vec"), " or slice builds its rows once, and a ",
          code("Signal<Vec<T>>"), " becomes a keyed reactive list (",
          code("for item in items, key = item.id { ... }"), ")."),
        code(rust, r##"
            ui! {
                view {
                    for item in items, key = item.id {
                        Card { text { item.title.clone() } }
                    }
                }
            }
        "##),
        p("For large lists you want ", code("flat_list"),
          ", which only mounts visible rows — see below."),
    },

    section(heading = "Lists") {
        p("The virtualized-list entry point. Use this when row count is large \
           enough that materializing every row would be wasteful."),
    },

    section(heading = "Virtualizer (via flat_list)") {
        p("A virtualized list that only realizes the visible rows. The typed \
           entry point is ", code("flat_list(data, key, size, render)"), "."),
        code(rust, r##"
            ui! {
                flat_list(
                    data = signal_of_items,
                    key = |_idx, item| item.id,
                    size = fixed_size(72.0),
                    render = |_idx, item| ui! { Card { text { item.title.clone() } } },
                )
            }
        "##),
        p("Backends drive their native virtualization widget (",
          code("UICollectionView"), " on iOS, ", code("RecyclerView"),
          " on Android, a scroll-listener windowing engine on web)."),
        p("See Lists for keying, overscan, item-size strategies, and horizontal \
           lists."),
    },

    section(heading = "Navigation") {
        p("Navigation has its own page — these are the entry points."),
    },

    section(heading = "Navigator") {
        p(code("navigator"), " is the one navigation primitive — a \
           registry-dispatched extension point the navigator SDKs build on. \
           Two SDK behaviors exist: ", code("swap-navigator"),
          " (a flat set of co-equal screens switched via ", code("Select"),
          ") and ", code("stack-navigator"),
          " (push/pop with depth). Both take a declarative route table via ",
          code(".screen(route, |params| ...)"), " builders and an author ",
          code(".layout(|nav| ...)"), " that wraps the navigator's single \
           outlet (", code("{ nav.outlet }"), ") in whatever chrome the \
           design calls for — a tab bar, a drawer, a header. The docs site's \
           shell is a swap navigator inside an ", code("idea_ui_nav::AppShell"),
          "; there is no separate tab or drawer navigator kind."),
        p("Backends stay native where it matters: the stack mounts a real ",
          code("UINavigationController"), " on iOS and the Fragment \
           back-stack on Android inside its outlet (native transitions and \
           swipe-back, native bar hidden), while web gets automatic \
           History-API URL sync."),
    },

    section(heading = "Link") {
        p("Declarative navigation. Wraps a child that, when pressed, dispatches \
           a ", code("NavCommand"), " against the closest ambient navigator."),
        code(rust, r##"
            ui! {
                link(route = &PROFILE_ROUTE, params = ProfileParams { id: 42 }) {
                    text { "Open profile" }
                }
            }
        "##),
        p(code("route"), " takes a typed ", code("&Route<P>"),
          " constant (", code("Route::<ProfileParams>::new(\"profile\", \"/profile/:id\")"),
          "), resolved against the enclosing navigator. For an off-app URL use ",
          code("external = \"https://…\""), " instead."),
        p("On web, the wrapper emits an ", code("<a href=…>"),
          " so right-click \"open-in-new-tab\" works. On native, the wrapper is \
           invisible and the press dispatches in-process."),
        p("See Navigation for the full route / params / dispatch model."),
    },

    section(heading = "Floating UI — Portal, Overlay, AnchoredOverlay") {
        p("Floating subtrees that escape the parent's layout and clipping — \
           modals, popovers, drawers, sheets, tooltips."),
    },

    section(heading = "Portal") {
        p("The one render-elsewhere primitive. ",
          code("portal"),
          " renders its children at a different location in the host tree, \
           escaping the parent's layout and clipping. On each backend it \
           mounts at the platform's window-level surface — body portal on \
           web, key-window addSubview on iOS, window-level addView on Android."),
        p(code("PortalTarget"),
          " carries both the mount location AND the positioning intent: ",
          code("Viewport(placement)"),
          " for window-relative (centered, edge-pinned, full-screen) and ",
          code("Anchor { target, side, align, offset }"),
          " for element-tracking (popovers, dropdowns, tooltips). The \
           backend re-queries an anchored portal's rect on each scroll / \
           layout / orientation event and repositions automatically."),
        p("See ", link("Portal & Overlays", to = "portal"),
          " for the full target model, dismissal contract, focus-trap \
           semantics, and authoring novel floating UX directly against \
           the primitive."),
    },

    section(heading = "overlay (composition)") {
        p(code("overlay()"), " is not a primitive — it's a composition \
           that lowers to ", code("portal"),
          " with a viewport target plus a backdrop child. Defaults: ",
          code("Center"), " placement, ", code("Dismiss"),
          " backdrop, focus-trap on. Use for modals, drawers, sheets."),
        p("The host owns open/close state. Mounting opens the overlay; \
           unmounting closes it. Wire ", code("on_dismiss"),
          " to flip your open-state signal when the platform requests \
           dismissal (Escape, back gesture, backdrop tap)."),
    },

    section(heading = "anchored_overlay (composition)") {
        p(code("anchored_overlay()"),
          " is also a composition, lowering to ",
          code("portal"), " with ",
          code("PortalTarget::Anchor"),
          ". Use for popovers, tooltips, dropdowns, context menus — \
           anything that follows a trigger element."),
        p("Defaults: ", code("Below"), " side, ", code("Start"),
          " align, ", code("BackdropMode::None"),
          " (page behind stays interactive), focus-trap off — the \
           popover defaults."),
    },

    section(heading = "Presence") {
        p("Mount/unmount with enter and exit animations. Backed by a ",
          code("Signal<bool>"),
          " for the present/absent state; the framework defers the actual \
           unmount until the exit animation's duration elapses, so the leaving \
           subtree stays alive long enough to play its exit."),
        p("Presence adds no box of its own on any backend: its child lays out \
           exactly as if it were the direct child of presence's parent. A ",
          code("position: Absolute"),
          " child resolves its insets against presence's parent, a ",
          code("flex_grow"),
          " child fills, and a column of presence-wrapped toasts keeps its gap. \
           The enter and exit animation moves the child itself."),
        p("See Overlays and animation for placement, backdrop modes, focus \
           trapping, and the animation primitives."),
    },

    section(heading = "Graphics") {
        p("A GPU canvas primitive. You own the rendering; the framework hands \
           you a wgpu device and stays out of the way."),
    },

    section(heading = "Graphics primitive") {
        p("A GPU canvas. You own the rendering — ", code("on_ready"),
          " runs once after the backend has a ", code("wgpu"),
          " device available and produces your render state; ",
          code("on_resize"),
          " and (implicitly) per-frame callbacks let you update."),
        p("The framework does not interpret any of it. The GPU context is \
           type-erased, so runtime-core stays wgpu-free even though backends \
           that support graphics carry the dependency."),
        p("Not supported in runtime-server dev mode (", code("--runtime-server"), ") — \
           the wire protocol can't ship GPU work, so a runtime-server host renders a \
           placeholder. Local mode, the default, is required."),
        p("See Graphics for the lifecycle, surface configuration, and the \
           constraints."),
    },

    section(heading = "What about styles?") {
        p("Every primitive accepts an optional ", code("style"),
          " and an optional set of state-driven overrides. The mechanics of how \
           a stylesheet is declared, themed, and resolved is its own subsystem \
           — see Styles for the model."),
    },

    section(heading = "Where to read more") {
        list(
            ["Reactivity — reactive ", code("if"), ", ", code("match"), ", and ",
             code("for"), " rest on the reactive substrate."],
            ["Styles — the styling system every primitive's ", code("style"),
             " slot feeds into."],
            ["Refs — programmatic handles on a primitive."],
            ["Navigation — ", code("SwapNavigator"), ", ",
             code("StackNavigator"), ", the outlet model, and ",
             code("Link"), "."],
            ["Lists — ", code("flat_list"), " in depth."],
            [link("Portal & Overlays", to = "portal"), " — ",
             code("Portal"), " (the primitive), ", code("overlay()"),
             " / ", code("anchored_overlay()"), " (compositions), and ",
             code("Presence"), "."],
            [link("Third-party primitives", to = "third-party-primitives"),
             " — registering your own payload handler for primitives that \
              need per-platform FFI."],
            ["Graphics — the wgpu canvas primitive."],
            ["Robot — ", code("test_id"), " and the introspection layer."],
        ),
    },
}

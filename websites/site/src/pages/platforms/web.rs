//! `/platforms/web`: the app as WebAssembly in the browser. Its four
//! delivery modes, code splitting, and what else the web build adds.

use idealyst::{component, derived, signal, ui, Element, Signal};

use super::{Choice, NotYet, PlatformHeader, Topics};
use crate::styles::{
    Bar, BarFill, BarFillSize, Body, Cards, ChunkCard, ChunkHead, ChunkName, ChunkRow,
    ChunkState, CodeLine, Command, Inner, Label, Note, Pills, PrimaryButton, Section,
    SectionTone, Small, Split, SplitCol, Step, StepPlace, Strong, H2,
};

pub fn page() -> Element {
    super::super::page_meta(
        "Web · idealyst",
        "An idealyst app on the web: WebAssembly in the browser, server-rendered or static pages.",
    );
    ui! {
        view {
            PlatformHeader(
                name = "Web",
                lead = "The app compiles to WebAssembly and renders into the page's DOM. It can \
                        run purely in the browser, or be rendered first on a server or at build \
                        time and then take over in the browser.",
                cmd = "idealyst build --web --release",
            )
            WebDelivery()
            CodeSplitting()
            Topics(title = "Premint, page metadata, service worker and server functions", intro = "", items = WEB_EXTRAS, panel = false)
            Topics(title = "URLs, accessibility, fonts, phones and caching", intro = "", items = BROWSER, panel = true)
            Topics(title = "Hot reload and browser tests", intro = "", items = DEV, panel = false)
            NotYet(title = "Not yet supported on the web", items = GAPS, panel = true)
        }
    }
}

#[derive(Clone, Copy)]
enum Place {
    Build,
    Server,
    Host,
    Browser,
}

impl Place {
    fn label(self) -> &'static str {
        match self {
            Place::Build => "Build",
            Place::Server => "Server",
            Place::Host => "Host",
            Place::Browser => "Browser",
        }
    }
    fn style(self) -> StepPlace {
        match self {
            Place::Build => StepPlace::Build,
            Place::Server => StepPlace::Server,
            Place::Host => StepPlace::Host,
            Place::Browser => StepPlace::Client,
        }
    }
}

struct ModeStep {
    place: Place,
    title: &'static str,
    body: &'static str,
}

struct Mode {
    name: &'static str,
    flag: &'static str,
    first: &'static str,
    good: &'static str,
    steps: [ModeStep; 3],
}

const MODES: &[Mode] = &[
    Mode {
        name: "Client app",
        flag: "idealyst build --web",
        first: "An empty page until the WebAssembly module loads and renders.",
        good: "Apps behind a sign-in, where search engines don't matter.",
        steps: [
            ModeStep { place: Place::Build, title: "Bundle", body: "WebAssembly, loader and index.html." },
            ModeStep { place: Place::Host, title: "Any static host", body: "Serves the same index.html for every route." },
            ModeStep { place: Place::Browser, title: "Load and render", body: "Fetches the module, builds the DOM, runs the app." },
        ],
    },
    Mode {
        name: "Server-side rendering",
        flag: "idealyst build --ssr --web",
        first: "The fully rendered page, straight from the server.",
        good: "Public pages with data that changes per request.",
        steps: [
            ModeStep { place: Place::Build, title: "Server binary and bundle", body: "A native server that renders the app, plus the web bundle." },
            ModeStep { place: Place::Server, title: "Render per request", body: "Runs the app for the requested route and returns HTML with its styles and metadata." },
            ModeStep { place: Place::Browser, title: "Show, then hydrate", body: "Shows the HTML at once; the module loads and adopts the existing DOM instead of rebuilding it." },
        ],
    },
    Mode {
        name: "Static generation",
        flag: "idealyst build --ssg --web",
        first: "The fully rendered page, from a static file.",
        good: "Docs, marketing pages and blogs. This site uses it.",
        steps: [
            ModeStep { place: Place::Build, title: "Crawl every route", body: "Walks the navigators and writes one HTML file per route. Routes with parameters are skipped." },
            ModeStep { place: Place::Host, title: "Any static host", body: "S3 and CloudFront, nginx, anything that serves files." },
            ModeStep { place: Place::Browser, title: "Show, then hydrate", body: "Shows the HTML at once; the module loads and takes over." },
        ],
    },
    Mode {
        name: "Static HTML only",
        flag: "idealyst build --ssg --ssg-static",
        first: "The fully rendered page, and nothing loads after it.",
        good: "Pages that need no interaction at all.",
        steps: [
            ModeStep { place: Place::Build, title: "Crawl every route", body: "One HTML file per route, with no boot script." },
            ModeStep { place: Place::Host, title: "Any static host", body: "Plain files." },
            ModeStep { place: Place::Browser, title: "Show", body: "HTML and CSS only. No WebAssembly is downloaded." },
        ],
    },
];

const WEB_EXTRAS: &[(&str, &str)] = &[
    (
        "Styles at build time",
        "With --premint, static styles become a stylesheet at build time. The server and the \
browser stamp the same class names, so a server-rendered page hydrates without restyling.",
    ),
    (
        "Page metadata",
        "A screen sets its title, description and preview image. Server and static rendering \
write them into the page head, and the browser keeps them current as you move between pages.",
    ),
    (
        "One service worker",
        "A browser allows one service worker per site. SDKs that need one (push, notifications) \
declare their handlers, and the build composes them into a single worker.",
    ),
    (
        "Server functions",
        "A #[server] function is called from the browser like any function and runs on your \
server: your own server binary, or AWS Lambda. See Server.",
    ),
];

#[component]
fn WebDelivery() -> Element {
    let mode: Signal<usize> = signal(2);
    let m = move || &MODES[mode.get()];
    ui! {
        view(style = Section()) {
            view(style = Inner()) {
                text(style = H2()) { "Four ways to deliver the web app" }
                text(style = Body()) {
                    "The same app can reach the browser as a client app, rendered on a server \
                     per request, or exported as static pages at build time. Pick a mode to see \
                     where each step happens."
                }
                view(style = Pills()) {
                    for (i, md) in MODES.iter().enumerate() {
                        Choice(index = i, label = md.name, picked = mode)
                    }
                }
                view(style = Command()) {
                    text(style = CodeLine()) { move || m().flag.to_string() }
                }
                view(style = Cards()) {
                    for i in 0..3 {
                        ModeStepCard(mode = mode, index = i)
                    }
                }
                view(style = Cards()) {
                    view(style = Note()) {
                        text(style = Strong()) { "First thing the visitor sees" }
                        text(style = Body()) { move || m().first.to_string() }
                    }
                    view(style = Note()) {
                        text(style = Strong()) { "Good for" }
                        text(style = Body()) { move || m().good.to_string() }
                    }
                }
            }
        }
    }
}

/// One step of the chosen delivery mode, edged by where it runs.
#[component]
fn ModeStepCard(#[prop(required)] mode: Signal<usize>, #[prop(static)] index: usize) -> Element {
    let s = move || &MODES[mode.get()].steps[index];
    let style = Step().place(derived(move || s().place.style()));
    ui! {
        view(style = style) {
            text(style = Label()) { move || s().place.label().to_string() }
            text(style = Strong()) { move || s().title.to_string() }
            text(style = Small()) { move || s().body.to_string() }
        }
    }
}

#[component]
fn CodeSplitting() -> Element {
    let open: Signal<bool> = signal(false);
    ui! {
        view(style = Section().tone(SectionTone::Panel)) {
            view(style = Inner()) {
                view(style = Split()) {
                    view(style = SplitCol()) {
                        text(style = H2()) { "Code splitting" }
                        text(style = Body()) {
                            "A web app ships as one WebAssembly module, so a heavy feature used \
                             in one corner would make every visitor download it. Mark the \
                             component #[component(lazy)] and its body is compiled into a \
                             separate chunk, fetched the first time it mounts. Call sites \
                             don't change."
                        }
                        button(
                            label = move || if open.get() {
                                "Close the editor".to_string()
                            } else {
                                "Open the editor screen".to_string()
                            },
                            on_click = move || open.update(|o| !o),
                            style = PrimaryButton(),
                        )
                    }
                    view(style = SplitCol()) {
                        view(style = ChunkCard()) {
                            text(style = Label()) { "What the browser has downloaded" }
                            ChunkBar(name = "main.wasm", size = BarFillSize::Main, state = "loaded", open = None)
                            ChunkBar(name = "settings.chunk", size = BarFillSize::Small, state = "loaded", open = None)
                            ChunkBar(name = "editor.chunk", size = BarFillSize::Chunk, state = "", open = Some(open))
                            text(style = Small()) { "Bar lengths are illustrative." }
                        }
                    }
                }
            }
        }
    }
}

/// One downloaded module. With `open`, the bar fills only while it is
/// set, standing for a chunk fetched on first mount.
#[component]
fn ChunkBar(
    #[prop(static)] name: &'static str,
    #[prop(static)] size: BarFillSize,
    #[prop(static)] state: &'static str,
    #[prop(static)] open: Option<Signal<bool>>,
) -> Element {
    let fill = BarFill().size(derived(move || match open {
        Some(o) if !o.get() => BarFillSize::None,
        _ => size,
    }));
    let label = move || match open {
        Some(o) if o.get() => "fetched on mount".to_string(),
        Some(_) => "not needed yet".to_string(),
        None => state.to_string(),
    };
    ui! {
        view(style = ChunkRow()) {
            view(style = ChunkHead()) {
                text(style = ChunkName()) { name }
                text(style = ChunkState()) { label }
            }
            view(style = Bar()) {
                view(style = fill)
            }
        }
    }
}


const BROWSER: &[(&str, &str)] = &[
    (
        "The address bar",
        "Navigators keep the URL in step. Back and Forward work, nested navigators included, \
and scroll position comes back when you go Back.",
    ),
    (
        "Accessibility",
        "Labels, roles and announcements become ARIA attributes.",
    ),
    (
        "Fonts",
        "Each typeface becomes @font-face rules, one per weight, so the browser fetches only the \
weights it uses. Fonts can be preloaded.",
    ),
    (
        "Phones",
        "The page fills the visible viewport, so Safari's toolbar never covers content, and \
tapping a small field doesn't zoom.",
    ),
    (
        "Safe redeploys",
        "Every .js and .wasm file is named after a hash of the build, so a visitor never gets \
old and new halves, and files can be cached forever.",
    ),
    (
        "No wasm-bindgen of its own",
        "The framework talks to the browser through its own bindings. Browser features come \
from SDKs, not from web-sys calls in your app.",
    ),
];

const DEV: &[(&str, &str)] = &[
    (
        "Text edits",
        "Changing only text or values in ui! patches the page without running the compiler.",
    ),
    (
        "Code edits",
        "Changing function bodies loads the new code beside the running app. State is kept and \
the page doesn't reload.",
    ),
    (
        "Real browsers",
        "idealyst test runs Robot suites in Chromium, Firefox and Safari.",
    ),
];

const GAPS: &[&str] = &[
    "A list of supported browser versions.",
    "A whole app on the GPU renderer. The web canvas is only for embedded previews.",
];

//! `/platforms`: how one app is built, rendered and shipped on each
//! platform. The web goes deeper: its four delivery modes, code
//! splitting, and what else the web build adds.
//!
//! Facts here come from the CLI (`idealyst build --help` and
//! `crates/tools/cli/src/cmd/build.rs`) and the guides; a value marked
//! "to confirm" has not been checked against a real release build.

use idealyst::{component, derived, memo, signal, ui, Element, Signal};

use crate::code::CodeSample;
use crate::styles::{
    BarFill, BarFillSize, Body, ChunkCard, ChunkHead, ChunkName, ChunkState, Card, Cards, ChunkRow, CodeLine, Command, PrimaryButton, Eyebrow, H1,
    H2, H3, Inner, Label, Note, Pill, PillActive, Pills, Section, SectionTone, Small, Split,
    SplitCol, Step, StepPlace, Strong, Bar,
};

struct Fact {
    k: &'static str,
    v: &'static str,
}

struct FlowStep {
    place: &'static str,
    what: &'static str,
}

struct Platform {
    name: &'static str,
    lead: &'static str,
    cmd: &'static str,
    facts: &'static [Fact],
    flow: [FlowStep; 4],
}

const PLATFORMS: &[Platform] = &[
    Platform {
        name: "Web",
        lead: "The app compiles to WebAssembly and renders into the page's DOM. It can run purely \
in the browser, or be rendered first on a server or at build time and then take over in the \
browser.",
        cmd: "idealyst build --web --release",
        facts: &[
            Fact { k: "Builds to", v: "A WebAssembly module, a small JS loader and index.html, content-hashed for long caching." },
            Fact { k: "Renders with", v: "The DOM, with styles as CSS classes." },
            Fact { k: "Delivered as", v: "A client app, server-rendered pages, static pages, or static HTML only." },
            Fact { k: "Web extras", v: "Code splitting, build-time styles, page metadata, one composed service worker." },
        ],
        flow: [
            FlowStep { place: "Your code", what: "One app crate in Rust." },
            FlowStep { place: "Build", what: "Compiled to WebAssembly, optionally with a server binary or static pages." },
            FlowStep { place: "Host", what: "Any static host, or the SSR server." },
            FlowStep { place: "Browser", what: "Builds the DOM, or adopts the server's HTML and takes over." },
        ],
    },
    Platform {
        name: "iOS",
        lead: "The app compiles to a native ARM binary and creates UIKit views directly. The CLI \
generates and builds the Xcode project for you.",
        cmd: "idealyst dev --ios",
        facts: &[
            Fact { k: "Builds to", v: "A Rust library inside a CLI-generated Xcode project." },
            Fact { k: "Renders with", v: "UIKit views." },
            Fact { k: "Ships as", v: "An app uploaded to App Store Connect with idealyst publish." },
            Fact { k: "Extras", v: "Push, deep links, and remote components for screen updates without a store release." },
        ],
        flow: [
            FlowStep { place: "Your code", what: "The same app crate." },
            FlowStep { place: "Build", what: "Compiled for iOS and linked into the generated Xcode project." },
            FlowStep { place: "Device", what: "A native app that creates and updates UIKit views." },
            FlowStep { place: "Update", what: "Store releases, or remote components fetched at run time." },
        ],
    },
    Platform {
        name: "Android",
        lead: "The app compiles to a native library loaded by a thin Android shell, and creates \
Android views directly.",
        cmd: "idealyst dev --android",
        facts: &[
            Fact { k: "Builds to", v: "A native library inside a signed APK the CLI builds." },
            Fact { k: "Renders with", v: "Android views." },
            Fact { k: "Ships as", v: "A signed APK." },
            Fact { k: "Extras", v: "Push, deep links, device-owner and kiosk SDKs, remote components." },
        ],
        flow: [
            FlowStep { place: "Your code", what: "The same app crate." },
            FlowStep { place: "Build", what: "Compiled for Android's ABIs and packaged into an APK." },
            FlowStep { place: "Device", what: "A native app that creates and updates Android views." },
            FlowStep { place: "Update", what: "Store releases, or remote components fetched at run time." },
        ],
    },
    Platform {
        name: "macOS",
        lead: "A native AppKit app, with real windows, menus and toolbars, built from the same app \
crate.",
        cmd: "idealyst dev --macos",
        facts: &[
            Fact { k: "Builds to", v: "A native macOS app bundle." },
            Fact { k: "Renders with", v: "AppKit views." },
            Fact { k: "Ships as", v: "The Mac App Store, or a notarized download, with idealyst publish." },
            Fact { k: "Extras", v: "Menus, toolbars, keyboard shortcuts, several windows." },
        ],
        flow: [
            FlowStep { place: "Your code", what: "The same app crate." },
            FlowStep { place: "Build", what: "Compiled for Apple silicon or Intel." },
            FlowStep { place: "Desktop", what: "A native app that creates and updates AppKit views." },
            FlowStep { place: "Ship", what: "Store or direct download." },
        ],
    },
    Platform {
        name: "Windows",
        lead: "A native Win32 app built from the same app crate.",
        cmd: "idealyst build --windows",
        facts: &[
            Fact { k: "Builds to", v: "A native Windows executable, for x64 or arm64." },
            Fact { k: "Renders with", v: "Win32 windows and controls." },
            Fact { k: "Ships as", v: "A standalone .exe. No installer or code signing step yet." },
            Fact { k: "Arm PCs", v: "Build with --arch arm64. Anything Windows loads into its own processes, like a virtual camera, must match the PC's CPU." },
        ],
        flow: [
            FlowStep { place: "Your code", what: "The same app crate." },
            FlowStep { place: "Build", what: "Compiled for x64 or arm64 Windows." },
            FlowStep { place: "Desktop", what: "A native app that creates and updates Win32 windows." },
            FlowStep { place: "Ship", what: "Copy the .exe. There is no installer step yet." },
        ],
    },
    Platform {
        name: "Linux",
        lead: "A native GTK 4 app built from the same app crate.",
        cmd: "idealyst build --linux",
        facts: &[
            Fact { k: "Builds to", v: "A native Linux binary." },
            Fact { k: "Renders with", v: "GTK 4 widgets." },
            Fact { k: "Ships as", v: "A binary that needs GTK 4 on the machine. No .deb, Flatpak or AppImage step yet." },
            Fact { k: "Extras", v: "The same Robot and tests as every other target." },
        ],
        flow: [
            FlowStep { place: "Your code", what: "The same app crate." },
            FlowStep { place: "Build", what: "Compiled for the host Linux target." },
            FlowStep { place: "Desktop", what: "A native app that creates and updates GTK widgets." },
            FlowStep { place: "Ship", what: "Copy the binary to a machine with GTK 4." },
        ],
    },
    Platform {
        name: "GPU",
        lead: "The GPU renderer draws every frame itself instead of using platform views. The same \
app runs in a desktop window, on phones, or in a web canvas.",
        cmd: "idealyst dev --gpu",
        facts: &[
            Fact { k: "Builds to", v: "The app plus the wgpu renderer for the chosen host." },
            Fact { k: "Renders with", v: "Its own layout, text shaping and drawing on the GPU." },
            Fact { k: "Runs on", v: "Desktop windows, iOS, Android, and a web canvas." },
            Fact { k: "Good for", v: "Canvases, custom-drawn UI, and places without a native toolkit." },
        ],
        flow: [
            FlowStep { place: "Your code", what: "The same app crate." },
            FlowStep { place: "Build", what: "Linked with the wgpu renderer instead of a platform backend." },
            FlowStep { place: "Run", what: "Draws its own frames, with the same layout and styles." },
            FlowStep { place: "Robot", what: "Inspected and driven like every other target." },
        ],
    },
    Platform {
        name: "Terminal",
        lead: "The same app, drawn as text in a terminal.",
        cmd: "idealyst build --terminal",
        facts: &[
            Fact { k: "Builds to", v: "A native binary for the host." },
            Fact { k: "Renders with", v: "Character cells in the terminal." },
            Fact { k: "Input", v: "Keyboard and mouse from the terminal." },
            Fact { k: "Good for", v: "Command-line tools that share code with an app." },
        ],
        flow: [
            FlowStep { place: "Your code", what: "The same app crate." },
            FlowStep { place: "Build", what: "Compiled for the host with the terminal backend." },
            FlowStep { place: "Run", what: "Draws into the terminal and redraws only what changed." },
            FlowStep { place: "Ship", what: "A single binary." },
        ],
    },
    Platform {
        name: "Server",
        lead: "Not a screen, but part of the app: server functions and server-side rendering, \
written in Rust beside the components that use them.",
        cmd: "cargo build --release --bin server --features server",
        facts: &[
            Fact { k: "Server functions", v: "An async fn marked #[server]. The server keeps its body; every client calls it over HTTP with the same signature." },
            Fact { k: "Runs in", v: "Your own server binary, as an axum router next to your other routes. Or AWS Lambda." },
            Fact { k: "Streams", v: "#[subscription] and #[channel] over WebSocket, #[sse] over plain HTTP." },
            Fact { k: "Rendering", v: "The SSR server renders pages per request (see Web)." },
        ],
        flow: [
            FlowStep { place: "Your code", what: "#[server] functions beside the components that call them." },
            FlowStep { place: "Build", what: "Your server binary, or a Lambda bootstrap." },
            FlowStep { place: "Run", what: "Every client platform calls it with typed stubs." },
            FlowStep { place: "Dev", what: "idealyst dev rebuilds and restarts it when you save." },
        ],
    },
];

/// Where a delivery step runs.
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
server: in the SSR server or on AWS Lambda.",
    ),
];

pub fn page() -> Element {
    super::page_meta(
        "Platforms · idealyst",
        "How one idealyst app is built, rendered and shipped on the web, iOS, Android, macOS, \
Windows, Linux, the GPU and the terminal, and what the web adds: SSR, static generation and \
code splitting.",
    );
    let plat: Signal<usize> = signal(0);
    ui! {
        view {
            view(style = Section()) {
                view(style = Inner()) {
                    text(style = Eyebrow()) { "Platforms" }
                    text(style = H1()) { "How one app runs on each platform" }
                    text(style = Body()) {
                        "One app. Here's how each platform builds, ships and runs it."
                    }
                    view(style = Pills()) {
                        for (i, p) in PLATFORMS.iter().enumerate() {
                            Choice(index = i, label = p.name, picked = plat)
                        }
                    }
                }
            }
            PlatformDetail(plat = plat)
            if plat.get() == 0 {
                WebDelivery()
                CodeSplitting()
                WebExtras()
            }
            if PLATFORMS[plat.get()].name == "Server" {
                ServerFunctions()
            }
        }
    }
}

/// One choice in a pill picker: highlighted while `picked == index`.
#[component]
fn Choice(
    #[prop(static)] index: usize,
    #[prop(static)] label: &'static str,
    #[prop(required)] picked: Signal<usize>,
) -> Element {
    let style = Pill().active(derived(move || {
        if picked.get() == index {
            PillActive::On
        } else {
            PillActive::Off
        }
    }));
    ui! {
        button(label = label, on_click = move || picked.set(index), style = style)
    }
}

/// The chosen platform: what it builds to and renders with, and its flow
/// from source to running app.
#[component]
fn PlatformDetail(#[prop(required)] plat: Signal<usize>) -> Element {
    let p = move || &PLATFORMS[plat.get()];
    let facts_len = memo(move || p().facts.len());
    ui! {
        view(style = Section().tone(SectionTone::Panel)) {
            view(style = Inner()) {
                view(style = Split()) {
                    view(style = SplitCol()) {
                        text(style = H2()) { move || p().name.to_string() }
                        text(style = Body()) { move || p().lead.to_string() }
                        view(style = Command()) {
                            text(style = CodeLine()) { move || p().cmd.to_string() }
                        }
                    }
                    view(style = SplitCol()) {
                        view(style = Cards()) {
                            // As many cards as the chosen platform has facts. A row
                            // can read once more after a switch before the range
                            // shrinks, hence `get`.
                            for i in 0..facts_len.get() {
                                view(style = Card()) {
                                    text(style = Label()) { move || p().facts.get(i).map_or("", |f| f.k).to_string() }
                                    text(style = Body()) { move || p().facts.get(i).map_or("", |f| f.v).to_string() }
                                }
                            }
                        }
                    }
                }
                text(style = H3()) { "From source to running app" }
                view(style = Cards()) {
                    for i in 0..4 {
                        view(style = Card()) {
                            text(style = Eyebrow()) { move || p().flow[i].place.to_string() }
                            text(style = Body()) { move || p().flow[i].what.to_string() }
                        }
                    }
                }
            }
        }
    }
}

/// A server function and the component that calls it: the text of
/// `server_sample.rs`, which the tests compile, so the sample is real code.
const SERVER_SAMPLE: &str = include_str!("server_sample.rs");

/// One place a server function can run.
struct Host {
    name: &'static str,
    what: &'static str,
}

const HOSTS: [Host; 3] = [
    Host {
        name: "Your own server",
        what: "server::router() is an axum router. Serve it on its own, or mount it in your \
binary beside your own routes and static files.",
    },
    Host {
        name: "AWS Lambda",
        what: "idealyst build --serverless-lambda wraps the same functions in a Lambda \
bootstrap. Nothing in the app is tied to it.",
    },
    Host {
        name: "While you work",
        what: "idealyst dev builds your server binary, serves the app from it, and restarts \
it when you save.",
    },
];

#[component]
fn ServerFunctions() -> Element {
    ui! {
        view(style = Section()) {
            view(style = Inner()) {
                text(style = H2()) { "Server functions in a component" }
                text(style = Body()) {
                    "Write the backend as async functions beside the components that call \
                     them. Calls are typed end to end: change a signature and every caller \
                     stops compiling, on every platform."
                }
                CodeSample(source = SERVER_SAMPLE)
                text(style = H3()) { "Where they run" }
                view(style = Cards()) {
                    for h in HOSTS.iter() {
                        view(style = Card()) {
                            text(style = Eyebrow()) { h.name }
                            text(style = Body()) { h.what }
                        }
                    }
                }
            }
        }
    }
}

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

#[component]
fn WebExtras() -> Element {
    ui! {
        view(style = Section()) {
            view(style = Inner()) {
                text(style = H2()) { "What else the web build adds" }
                view(style = Cards()) {
                    for (title, body) in WEB_EXTRAS {
                        view(style = Card()) {
                            text(style = H3()) { *title }
                            text(style = Body()) { *body }
                        }
                    }
                }
            }
        }
    }
}

//! `/philosophy`: the ideas idealyst is built around, in full. The text is
//! the proposal's §2 draft; the home page opens with its first paragraph.

use idealyst::{ui, Element};

use crate::styles::{Body, Eyebrow, H1, H3, Narrow, Section};

/// One idea: a heading and its paragraph.
struct Idea {
    title: &'static str,
    body: &'static str,
}

const INTRO: &str = "Idealyst exists so that an app can be written once and run on every \
platform people use: phones, desktops, the web and the terminal. It is open source, and it is built around a few ideas.";

const IDEAS: &[Idea] = &[
    Idea {
        title: "Write it once",
        body: "An idealyst app is one tree of components in Rust. For each platform, a layer \
called a backend turns that tree into the platform's own views and handles its quirks. Adding a \
platform means writing a backend, not changing your app. The same code builds for iOS, Android, \
macOS, Windows, Linux, the web, the GPU and the terminal.",
    },
    Idea {
        title: "One set of abstractions",
        body: "Views, text, input, gestures, style, layout, animation and navigation each mean \
one thing. A backend maps them onto its platform: UIKit, Android views, AppKit, the DOM, GTK, \
Win32, the GPU, a terminal. Where platforms differ, the backend handles it.",
    },
    Idea {
        title: "Native performance",
        body: "An idealyst app compiles to native code. On iOS, Android, macOS, Windows and Linux \
there is no JavaScript runtime and no embedded browser: the app is a native binary that creates \
and updates the platform's own views directly. On the web it runs as WebAssembly against the \
DOM, and on the GPU it draws its own frames.",
    },
    Idea {
        title: "One way to work",
        body: "The same CLI builds and runs every target. Hot reload keeps the app's state while \
you edit. The inspector, the test runner and the Robot work the same on a phone, a desktop and \
a browser, so what you learn on one platform carries to the others.",
    },
    Idea {
        title: "Reactive underneath",
        body: "State lives in signals. A component runs once to build its part of the tree, and \
when state changes, only the text, style or list that reads it is updated.",
    },
    Idea {
        title: "Built for coding agents",
        body: "We build tools for coding agents as well as people. Every idealyst app carries a \
catalog of its components and their props. The Robot can see and drive a running app on any \
platform. Phase timers show where an update spends its time. The idealyst MCP servers expose \
all of this, so an agent can learn the framework, build with it, and test what it built.",
    },
];

pub fn page() -> Element {
    super::page_meta(
        "Philosophy · idealyst",
        "The ideas idealyst is built around: write an app once, one set of abstractions, \
native performance, one way to work, and reactivity underneath.",
    );
    ui! {
        view(style = Section()) {
            view(style = Narrow()) {
                text(style = Eyebrow()) { "Philosophy" }
                text(style = H1()) { "One app, every platform." }
                text(style = Body()) { INTRO }
                for idea in IDEAS {
                    text(style = H3()) { idea.title }
                    text(style = Body()) { idea.body }
                }
            }
        }
    }
}

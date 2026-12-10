//! `/`: the headline, one component and what it renders, the ideas, how
//! native views fit in, working with AI, and where to start.

use idealyst::{component, derived, signal, ui, Element, Signal};

use crate::routes::{GITHUB_URL, ISSUES_URL, PHILOSOPHY, PLATFORMS, RELEASES_URL};
use crate::styles::{
    Body, BodyOn, Card, CardNum, Cards, CodeLine, CodeLines, CodePanel, Command, CountText, DarkButton,
    Eyebrow, EyebrowOn, H1, H1On, H2, H3, Inner, Label, LinkRow, LinkText, LinkTextOn, Pill,
    PillActive, Pills, Rendered, Section, SectionTone, Small, Split, SplitCol, Strong,
};

/// The counter, as an author writes it. Shown beside its live render.
const COUNTER_SOURCE: &[&str] = &[
    "#[component]",
    "fn Counter() -> Element {",
    "    let count = signal(0);",
    "    ui! {",
    "        view {",
    "            text { \"Count: {count}\" }",
    "            button(label = \"+1\",",
    "                   on_click = move || count.update(|n| n + 1))",
    "        }",
    "    }",
    "}",
];

/// Code lines keep their indentation: text collapses runs of ordinary
/// spaces, so they become non-breaking ones.
fn keep_spaces(line: &str) -> String {
    line.replace(' ', "\u{a0}")
}

struct Idea {
    num: &'static str,
    title: &'static str,
    body: &'static str,
}

const IDEAS: &[Idea] = &[
    Idea {
        num: "01",
        title: "One set of abstractions",
        body: "Views, text, input, style, layout, animation and navigation mean the same thing \
on every platform. Each backend maps them onto its own toolkit, so the app does not branch on \
where it runs.",
    },
    Idea {
        num: "02",
        title: "Native performance",
        body: "Apps compile to native code. On a phone or a desktop there is no JavaScript \
runtime and no embedded browser: the app drives UIKit, Android views, AppKit, GTK or Win32 \
directly.",
    },
    Idea {
        num: "03",
        title: "One way to work",
        body: "The same CLI, hot reload, inspector and tests on every target. Learn the loop on \
one platform and it carries to the rest.",
    },
    Idea {
        num: "04",
        title: "Reactive underneath",
        body: "State lives in signals. A component builds once, and a change updates only the \
parts of the UI that read it, on every backend alike.",
    },
];

/// A primitive and the native view each backend builds it from.
struct Primitive {
    name: &'static str,
    views: &'static [(&'static str, &'static str)],
}

const PRIMITIVES: &[Primitive] = &[
    Primitive {
        name: "view",
        views: &[
            ("iOS", "UIView"),
            ("Android", "ViewGroup"),
            ("macOS", "NSView"),
            ("Web", "<div>"),
            ("Linux", "GTK box"),
            ("Windows", "Win32 window"),
        ],
    },
    Primitive {
        name: "text",
        views: &[
            ("iOS", "UILabel"),
            ("Android", "TextView"),
            ("macOS", "NSTextField"),
            ("Web", "<span>"),
            ("Linux", "GTK label"),
            ("Windows", "static control"),
        ],
    },
    Primitive {
        name: "text_input",
        views: &[
            ("iOS", "UITextField"),
            ("Android", "EditText"),
            ("macOS", "NSTextField"),
            ("Web", "<input>"),
            ("Linux", "GTK entry"),
            ("Windows", "edit control"),
        ],
    },
    Primitive {
        name: "scroll_view",
        views: &[
            ("iOS", "UIScrollView"),
            ("Android", "ScrollView"),
            ("macOS", "NSScrollView"),
            ("Web", "overflow: auto"),
            ("Linux", "GTK scrolled window"),
            ("Windows", "scrolling window"),
        ],
    },
];

pub fn page() -> Element {
    super::page_meta(
        "idealyst · One app, every platform",
        "An open-source Rust framework for writing an app once and running it natively on \
iOS, Android, macOS, Windows, Linux, the web, the GPU and the terminal.",
    );
    ui! {
        view {
            Hero()
            Ideas()
            NativeViews()
            WorkingWithAi()
            TryIt()
        }
    }
}

#[component]
fn Hero() -> Element {
    ui! {
        view(style = Section().tone(SectionTone::Dark)) {
            view(style = Inner()) {
                view(style = Split()) {
                    view(style = SplitCol()) {
                        text(style = Eyebrow().on(EyebrowOn::Dark)) {
                            "Open source · MIT or Apache-2.0 · written in Rust"
                        }
                        text(style = H1().on(H1On::Dark)) { "One app, every platform." }
                        text(style = Body().on(BodyOn::Dark)) {
                            "Write your app once, in Rust, and run it on iOS, Android, macOS, \
                             Windows, Linux, the web, the GPU and the terminal. Native apps \
                             compile to machine code and draw with the platform's own toolkit, \
                             with no JavaScript runtime or embedded browser in between."
                        }
                        view(style = LinkRow()) {
                            link(route = &PHILOSOPHY, params = ()) {
                                text(style = LinkText().on(LinkTextOn::Dark)) { "Read the philosophy →" }
                            }
                            link(external = GITHUB_URL) {
                                text(style = LinkText().on(LinkTextOn::Dark)) { "Browse the source →" }
                            }
                        }
                    }
                    view(style = SplitCol()) {
                        // On a phone the longest line is wider than the
                        // panel: the code scrolls sideways instead of
                        // wrapping mid-expression.
                        view(style = CodePanel()) {
                            scroll_view(horizontal = true) {
                                view(style = CodeLines()) {
                                    for line in COUNTER_SOURCE {
                                        text(style = CodeLine()) { { keep_spaces(line) } }
                                    }
                                }
                            }
                        }
                        Counter()
                    }
                }
            }
        }
    }
}

/// The live render of the code beside it.
#[component]
fn Counter() -> Element {
    let count: Signal<i32> = signal(0);
    ui! {
        view(style = Rendered()) {
            view {
                text(style = Label()) { "Rendered" }
                text(style = CountText()) { move || format!("Count: {}", count.get()) }
            }
            button(
                label = "+1",
                on_click = move || count.update(|n| n + 1),
                style = DarkButton(),
            )
        }
    }
}

#[component]
fn Ideas() -> Element {
    ui! {
        view(style = Section()) {
            view(style = Inner()) {
                text(style = H2()) { "Four ideas the framework is built around" }
                view(style = Cards()) {
                    for idea in IDEAS {
                        view(style = Card()) {
                            text(style = CardNum()) { idea.num }
                            text(style = H3()) { idea.title }
                            text(style = Body()) { idea.body }
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn NativeViews() -> Element {
    let picked: Signal<usize> = signal(0);
    ui! {
        view(style = Section().tone(SectionTone::Panel)) {
            view(style = Inner()) {
                view(style = Split()) {
                    view(style = SplitCol()) {
                        text(style = H2()) { "Same result, built from each platform's own views" }
                        text(style = Body()) {
                            "Your layout, styles and behaviour come out the same on every \
                             platform. Underneath, each backend builds them from the \
                             platform's native views, which is where the performance comes \
                             from. Pick a primitive to see what it is built from."
                        }
                        link(route = &PLATFORMS, params = ()) {
                            text(style = LinkText()) { "How each platform runs the app →" }
                        }
                    }
                    view(style = SplitCol()) {
                        view(style = Pills()) {
                            for (i, prim) in PRIMITIVES.iter().enumerate() {
                                PrimitivePill(index = i, label = prim.name, picked = picked)
                            }
                        }
                        view(style = Cards()) {
                            for slot in 0..PRIMITIVES[0].views.len() {
                                view(style = Card()) {
                                    text(style = Label()) { PRIMITIVES[0].views[slot].0 }
                                    text(style = Strong()) {
                                        move || PRIMITIVES[picked.get()].views[slot].1.to_string()
                                    }
                                }
                            }
                        }
                        text(style = Small()) {
                            "The view names are a summary; each backend's docs list exactly \
                             what it builds."
                        }
                    }
                }
            }
        }
    }
}

/// One choice in a pill picker: highlighted while `picked == index`.
#[component]
fn PrimitivePill(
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

#[component]
fn WorkingWithAi() -> Element {
    ui! {
        view(style = Section()) {
            view(style = Inner()) {
                view(style = Split()) {
                    view(style = SplitCol()) {
                        text(style = H2()) { "Tooling an agent can use" }
                        text(style = Body()) {
                            "Every idealyst app carries a catalog of its components and their \
                             props. The Robot sees and drives a running app on any platform, \
                             and phase timers show where an update spends its time. The \
                             idealyst MCP servers expose all of it, so a coding agent can learn \
                             the framework, build with it, and test what it built."
                        }
                    }
                    view(style = SplitCol()) {
                        view(style = CodePanel()) {
                            text(style = CodeLine()) { "> list_apps" }
                            text(style = CodeLine()) { "  site (web, :8040)" }
                            text(style = CodeLine()) { "> find_element text=\"+1\"" }
                            text(style = CodeLine()) { "  button #12 at 812,318" }
                            text(style = CodeLine()) { "> tap #12" }
                            text(style = CodeLine()) { "> read_signal count" }
                            text(style = CodeLine()) { "  1" }
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn TryIt() -> Element {
    ui! {
        view(style = Section().tone(SectionTone::Panel)) {
            view(style = Inner()) {
                view(style = Split()) {
                    view(style = SplitCol()) {
                        text(style = H2()) { "Try it" }
                        text(style = Body()) {
                            "Install the CLI, make an app and run it. The same project builds \
                             for every platform you add."
                        }
                        view(style = Command()) {
                            text(style = CodeLine()) { "idealyst new my-app" }
                        }
                        view(style = Command()) {
                            text(style = CodeLine()) { "idealyst dev --web" }
                        }
                    }
                    view(style = SplitCol()) {
                        text(style = H2()) { "Open source" }
                        text(style = Body()) {
                            "idealyst is free to use and change, under the MIT or Apache-2.0 \
                             license. Releases are listed in the changelog, and questions and \
                             bugs go to the issue tracker."
                        }
                        view(style = LinkRow()) {
                            link(external = GITHUB_URL) {
                                text(style = LinkText()) { "Source →" }
                            }
                            link(external = RELEASES_URL) {
                                text(style = LinkText()) { "Changelog →" }
                            }
                            link(external = ISSUES_URL) {
                                text(style = LinkText()) { "Issues →" }
                            }
                        }
                    }
                }
            }
        }
    }
}

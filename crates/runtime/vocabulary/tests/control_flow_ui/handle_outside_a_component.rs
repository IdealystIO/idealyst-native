// Only `#[component]` knows which names are handles, so a helper fn reads
// the handle: `match kind.get()`.
use runtime_macros::ui;
#[allow(unused_imports)]
use runtime_vocabulary::glue::*;

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    A,
    B,
}

fn followed(kind: Reactive<Kind>) -> Element {
    ui! { match kind.get() { Kind::A => { text { "a" } } Kind::B => {} } }
}

fn helper(kind: Reactive<Kind>) -> Element {
    ui! { match kind { Kind::A => { text { "a" } } Kind::B => {} } }
}

fn main() {}

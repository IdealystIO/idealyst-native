// `member` is `#[prop(required)]`: a `ui!` call that leaves it out must
// fail to compile, naming the prop and the component.
use runtime_macros::{component, ui};
use runtime_vocabulary::glue::Element;

pub struct Member {
    pub name: String,
}

#[component]
pub fn MemberRow(#[prop(required)] member: Member, note: String) -> Element {
    let _ = (member.name, note);
    ui! { view {} }
}

fn row() -> Element {
    ui! { MemberRow(note = "x") }
}

fn main() {
    let _ = row;
}

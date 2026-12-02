// A prop whose type has no `Default`, with neither `required` nor a
// `default`: the error must name both fixes, not only "`Member: Default`
// is not satisfied".
use runtime_macros::component;
use runtime_vocabulary::glue::Element;

pub struct Member {
    pub name: String,
}

#[component]
pub fn MemberRow(#[prop(static)] member: Member) -> Element {
    let _ = member.name;
    runtime_vocabulary::glue::fragment(Vec::new())
}

fn main() {}

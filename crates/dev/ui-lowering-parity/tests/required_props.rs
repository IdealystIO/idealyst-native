//! LumiTask #77: an inline-props `#[component]` took only prop types with a
//! `Default`, so a view over a model row (`member: Member`), a handle
//! struct, an enum with no first value, a `Memo<T>` or an `Element` could
//! not be one. `#[prop(required)]` makes such a prop required: the call
//! site must set it, and leaving it out is a compile error naming the
//! prop. Regenerate the `.stderr` snapshots after an intentional message
//! change with `TRYBUILD=overwrite`.

use runtime_macros::{component, ui};
use runtime_vocabulary::glue::Element;
use ui_lowering_parity::mount_scene;

/// A model row: no `Default`, as most app data has none.
pub struct Member {
    pub name: String,
}

/// A row over a member, with a required `Element` slot beside it.
#[component]
pub fn MemberRow(#[prop(required)] member: Member, #[prop(required)] badge: Element, note: String) -> Element {
    let line = format!("{} / {}", member.name, note.get());
    ui! {
        view {
            text { line }
            badge
        }
    }
}

#[test]
fn regression_a_required_prop_of_a_type_with_no_default_builds() {
    let scene = mount_scene(|| {
        let member = Member { name: "Ana".into() };
        let badge: Element = ui! { text { "lead".to_string() } };
        ui! { MemberRow(member = member, badge = badge, note = "on shift") }
    });
    assert!(scene.contains("Ana / on shift"), "{scene}");
    assert!(scene.contains("lead"), "{scene}");
}

#[test]
fn regression_a_call_without_a_required_prop_does_not_compile() {
    let t = trybuild::TestCases::new();
    t.compile_fail("tests/required_ui/*.rs");
}

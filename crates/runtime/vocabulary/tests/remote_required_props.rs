//! LumiTask #3967: an inline-props `#[component]` with a
//! `#[prop(required)]` prop did not compile in a build that registers
//! components for remote bundles (`remote` on). The props struct stores a
//! required prop as `Option<T>` and the registration passed it to the fn as
//! it was (E0308).
//!
//! ```sh
//! cargo test -p runtime-vocabulary --features remote-loopback --test remote_required_props
//! ```

#![cfg(feature = "remote-loopback")]

use std::rc::Rc;

use host_mock::Harness;
use runtime_macros::{component, ui};
use runtime_vocabulary::builders::text;
use runtime_vocabulary::glue::{Element, Reactive};
use runtime_vocabulary::remote::host::{decode, DecodeError, Link};
use runtime_vocabulary::remote::{bundle, to_bytes, Cb};

struct InProc;

impl Link for InProc {
    fn call(&self, cb: Cb, args: &[u8]) -> Option<Vec<u8>> {
        Some(bundle::invoke(cb, args))
    }
    fn release(&self, cb: Cb) {
        bundle::release(cb)
    }
}

/// A model row: no `Default`, as most app data has none.
#[derive(Clone, runtime_macros::Remote)]
pub struct Member {
    pub name: String,
}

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

/// What a remote component's `ui! { MemberRow(…) }` does in a bundle: send
/// the props the call site set and import the app's copy by name.
fn import_member_row(props: MemberRowProps, set: &'static [&'static str]) -> Element {
    runtime_vocabulary::__remote_import!("remote_required_props::MemberRow", MemberRowProps, props, Some(set))
}

fn props() -> MemberRowProps {
    MemberRowProps {
        member: Some(Member { name: "Ana".into() }),
        badge: Some(text().content("lead".to_string()).build()),
        note: Reactive::Static("on shift".into()),
    }
}

#[test]
fn regression_remote_component_required_prop_3967() {
    let h = Harness::new();
    let tree = h.world.enter(|| import_member_row(props(), &["member", "badge", "note"]));
    let bytes = h.world.enter(|| to_bytes(&bundle::tree(tree)));
    let element = h.world.enter(|| decode(Rc::new(InProc), &bytes).expect("decodes"));
    let realized = h.mount(element);
    h.flush();
    let shown = h.live_tree(realized.collect_nodes()[0]);
    assert!(shown.contains("Ana / on shift"), "{shown}");
    assert!(shown.contains("lead"), "{shown}");
}

/// A bundle older than the app can leave a newly required prop out. The host
/// reports it as the bundle's error; the app does not panic.
#[test]
fn regression_remote_component_required_prop_3967_missing_from_bundle() {
    let h = Harness::new();
    let tree = h.world.enter(|| import_member_row(props(), &["badge", "note"]));
    let bytes = h.world.enter(|| to_bytes(&bundle::tree(tree)));
    match h.world.enter(|| decode(Rc::new(InProc), &bytes).err()) {
        Some(DecodeError::BadProps { reason, .. }) => {
            assert!(reason.contains("required prop `member`"), "{reason}")
        }
        other => panic!("expected BadProps, got {other:?}"),
    }
}

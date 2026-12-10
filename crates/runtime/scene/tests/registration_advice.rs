//! The unregistered-payload panic's advice for an SDK payload: the panic an
//! app met when it forgot an SDK on one target named only a `TypeId` and
//! "register one on this backend's Registry" — not which crate, nor where
//! the call belongs. It now names the SDK crate (the payload type's first
//! path segment) and the one hook to add it to.
//!
//! An integration test because the payload must live outside the
//! framework's `runtime_*` crates (a payload there is a builtin and gets
//! the builtin-set advice); this file is the crate `registration_advice`.

use std::any::TypeId;

struct MapPrim;

#[test]
fn regression_unregistered_payload_advice_names_the_sdk_and_the_hook() {
    // Constructing the item records the payload's type name (debug builds).
    let _element = runtime_scene::item(MapPrim, Vec::new());
    let advice = runtime_scene::registration_advice(TypeId::of::<MapPrim>());
    if cfg!(debug_assertions) {
        assert!(advice.contains("the `registration_advice` SDK"), "{advice}");
        assert!(advice.contains("call `registration_advice::register(registry)`"), "{advice}");
    }
    assert!(advice.contains("from your app's `register_scene_extensions`"), "{advice}");
}

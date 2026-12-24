//! How many arena slots decoding a `Reactive` inside data takes.
//!
//! `cargo test -p runtime-vocabulary --features remote --test remote_reactive_slots`
#![cfg(all(feature = "remote", debug_assertions))]

use runtime_vocabulary::glue::Reactive;
use runtime_vocabulary::remote::RemoteValue;
use runtime_world::{collect_owned, World};

type Rows = Vec<(u32, Reactive<String>)>;

fn encoded(world: &World, labels: &[&str]) -> Vec<u8> {
    let (bytes, _owned) = world.enter(|| {
        collect_owned(|| {
            let rows: Rows = labels.iter().zip(0..).map(|(l, i)| (i, Reactive::Static(l.to_string()))).collect();
            let mut out = Vec::new();
            rows.encode(&mut out);
            out
        })
    });
    bytes
}

fn labels(rows: &Rows) -> Vec<String> {
    rows.iter().map(|(_, l)| l.get()).collect()
}

/// A bundle decodes an app signal's value on every read. Each decode took a
/// slot per row for the life of the world.
#[test]
fn regression_decoding_the_same_data_again_takes_no_new_slots_3990() {
    let world = World::new();
    let bytes = encoded(&world, &["Save", "Cancel", "Save"]);
    assert_eq!(world.__stored_count(), 0);

    world.enter(|| {
        let first = Rows::decode(&mut &bytes[..]).unwrap();
        for _ in 0..100 {
            assert_eq!(labels(&Rows::decode(&mut &bytes[..]).unwrap()), ["Save", "Cancel", "Save"]);
        }
        assert_eq!(world.__stored_count(), 2, "one slot per distinct label");

        // A changed value is a value of its own; the earlier handles stay.
        let changed = encoded(&world, &["Saved", "Cancel"]);
        assert_eq!(labels(&Rows::decode(&mut &changed[..]).unwrap()), ["Saved", "Cancel"]);
        assert_eq!(world.__stored_count(), 3);
        assert_eq!(labels(&first), ["Save", "Cancel", "Save"]);
    });
}

/// In a build the scope owns what a decode makes, and frees it.
#[test]
fn a_decode_inside_a_scope_is_freed_with_it() {
    let world = World::new();
    let bytes = encoded(&world, &["Save", "Cancel"]);
    let (rows, owned) = world.enter(|| {
        collect_owned(|| (0..10).map(|_| Rows::decode(&mut &bytes[..]).unwrap()).last().unwrap())
    });
    assert_eq!(labels(&rows), ["Save", "Cancel"]);
    drop(owned);
    assert_eq!(world.__stored_count(), 0);
}

/// The cache is per world and per type: the same bytes as another type, or
/// in another world, are another value.
#[test]
fn decoded_values_are_not_shared_across_worlds_or_types() {
    let (a, b) = (World::new(), World::new());
    let mut bytes = Vec::new();
    1u32.encode(&mut bytes);
    let in_a = a.enter(|| Reactive::<u32>::decode(&mut &bytes[..]).unwrap());
    a.enter(|| Reactive::<Option<()>>::decode(&mut &[0u8][..]).unwrap());
    a.enter(|| Reactive::<bool>::decode(&mut &[0u8][..]).unwrap());
    assert_eq!(a.__stored_count(), 3);
    drop(a);
    assert!(!in_a.is_alive());
    let in_b = b.enter(|| Reactive::<u32>::decode(&mut &bytes[..]).unwrap());
    assert_eq!(in_b.get(), 1);
}

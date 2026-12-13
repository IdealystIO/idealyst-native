//! The layout kit's regions in previews: a `Slot` is a lazy region and an
//! `OptionalSlot` an optional one, and a region filled with content
//! (`Preview::render_with_regions`) is what the layout builds.
//!
//!   cargo test -p idea-ui-layout --features previews --test previews

#![cfg(feature = "previews")]

use std::cell::Cell;
use std::rc::Rc;

use idea_ui_layout::{OptionalSlot, Slot};
use runtime_core::previews::{Control, ControlValue, PropControl};
use runtime_core::{ui, Element};

#[test]
fn slots_are_regions_a_model_fills_with_its_content() {
    assert_eq!(Slot::control(), Control::Element { lazy: true });
    assert!(matches!(OptionalSlot::control(), Control::Optional { inner, .. } if *inner == Control::Element { lazy: true }));

    let built = Rc::new(Cell::new(0));
    let counter = built.clone();
    let build: Rc<dyn Fn() -> Element> = Rc::new(move || {
        counter.set(counter.get() + 1);
        ui! { text { "Body" } }
    });
    let slot = Slot::from_region(build.clone()).expect("a slot takes a region");
    slot.build();
    slot.build();
    assert_eq!(built.get(), 2, "a lazy region is the builder itself: built each time the layout mounts it");
    let optional = OptionalSlot::from_region(build).expect("so does an optional one");
    assert!(optional.is_set());

    assert_eq!(OptionalSlot::default().to_value(), ControlValue::Optional(None));
    let text = ControlValue::Text("Hi".into());
    assert_eq!(Slot::value_code(&text).as_deref(), Some("move || ui! { text { \"Hi\" } }"));
    assert!(OptionalSlot::from_value(&ControlValue::Optional(Some(Box::new(text)))).is_some_and(|s| s.is_set()));
}

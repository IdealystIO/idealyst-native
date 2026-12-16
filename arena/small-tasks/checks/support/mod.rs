// Payload assertions run the same callbacks and reactive values a backend uses.
#![allow(dead_code)]

use runtime_core::prelude::Element;
use runtime_vocabulary::prims::{ButtonPrim, PrimCell, TextPrim, TextSourceProp};

pub fn payloads<T: 'static>(element: &Element) -> Vec<T> {
    match element {
        Element::Item { data, children, .. } => {
            let mut found = Vec::new();
            if let Some(cell) = data.downcast_ref::<PrimCell<T>>() {
                found.push(cell.take());
            }
            found.extend(children.iter().flat_map(payloads));
            found
        }
        Element::Owned { element, .. } => payloads(element),
        Element::Fragment(children) => children.iter().flat_map(payloads).collect(),
        _ => Vec::new(),
    }
}

pub fn button(element: Element, label: &str) -> ButtonPrim {
    payloads::<ButtonPrim>(&element)
        .into_iter()
        .find(|button| button.label.get() == label)
        .unwrap_or_else(|| panic!("missing button {label}"))
}

pub fn text_value(text: &TextPrim) -> String {
    match &text.content {
        TextSourceProp::Value(value) => value.get(),
        _ => panic!("expected a plain text payload"),
    }
}

pub fn texts(element: Element) -> Vec<String> {
    payloads::<TextPrim>(&element)
        .iter()
        .map(text_value)
        .collect()
}

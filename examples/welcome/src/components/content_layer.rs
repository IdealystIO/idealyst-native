//! Absolute, viewport-filling, flex-centered column holding the
//! welcome phrase + subtitle.

use std::rc::Rc;

use idealyst::{
    component, ui, AlignItems, FlexDirection, JustifyContent, Position, Element, StyleRules,
    StyleSheet,
};

use crate::brand::CONTENT_GAP_PX;
use crate::components::subtitle::Subtitle;
use crate::components::welcome_phrase::WelcomePhrase;
use crate::coordinator::WelcomeRefs;
use crate::style_helpers::{px, static_sheet};

#[derive(Default)]
pub struct ContentLayerProps {
    pub refs: WelcomeRefs,
}

#[component]
pub fn ContentLayer(props: &ContentLayerProps) -> Element {
    let refs = props.refs;
    let sheet = sheet();
    ui! {
        view(style = sheet) {
            WelcomePhrase(refs = refs)
            Subtitle(refs = refs)
        }
    }
}

fn sheet() -> Rc<StyleSheet> {
    static_sheet("content_layer", StyleRules {
        position: Some(Position::Absolute),
        top: Some(px(0.0)),
        left: Some(px(0.0)),
        right: Some(px(0.0)),
        bottom: Some(px(0.0)),
        flex_direction: Some(FlexDirection::Column),
        align_items: Some(AlignItems::Center),
        justify_content: Some(JustifyContent::Center),
        gap: Some(px(CONTENT_GAP_PX)),
        ..Default::default()
    })
}

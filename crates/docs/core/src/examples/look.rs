use idealyst::{component_styles, AlignItems, Color, FlexDirection, FlexWrap};

// idealyst-lint-disable-file theme-only -- no theme, so the examples need nothing but idealyst
component_styles! {
    pub Look<()> {
        slot column {
            base(_t) {
                flex_direction: FlexDirection::Column,
                align_items: AlignItems::Center,
                gap: 16.0,
            }
        }
        slot row {
            base(_t) {
                flex_direction: FlexDirection::Row,
                flex_wrap: FlexWrap::Wrap,
                align_items: AlignItems::Center,
                gap: 12.0,
            }
        }
        slot button {
            base(_t) {
                padding_vertical: 8.0,
                padding_horizontal: 14.0,
                border_radius: 8.0,
                border_width: 1.0,
                border_color: Color("rgba(128, 128, 128, 0.5)".into()),
            }
            state hovered(_t) { background: Color("rgba(128, 128, 128, 0.16)".into()) }
            state disabled(_t) { opacity: 0.5 }
        }
        slot field {
            base(_t) {
                width: 240.0,
                padding_vertical: 8.0,
                padding_horizontal: 12.0,
                border_radius: 8.0,
                border_width: 1.0,
                border_color: Color("rgba(128, 128, 128, 0.5)".into()),
            }
        }
        slot panel {
            base(_t) {
                flex_direction: FlexDirection::Column,
                align_items: AlignItems::Center,
                gap: 12.0,
                padding: 16.0,
                border_radius: 8.0,
                background: Color("rgba(128, 128, 128, 0.16)".into()),
            }
        }
    }
}

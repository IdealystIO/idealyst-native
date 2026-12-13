//! Where idea-ui caps the OS text size (#2835, docs/proposals/font-scaling.md
//! §4): text that sits in a box of fixed height or a fixed grid carries a
//! `font_scale` cap in its slot, so an app restyles it once like any other
//! property. Everything else grows freely with its text.

use idea_theme::theme::{install_idea_theme, light_theme};
use idea_ui::{
    AvatarStyles, CalendarStyles, ChipStyles, PaginationStyles, SegmentedControlStyles, TableStyles, TabsStyles,
    TagStyles, ButtonStyles,
};
use runtime_core::{resolve_style, FontScale, StyleApplication};

fn cap(app: StyleApplication) -> Option<FontScale> {
    resolve_style(&app).font_scale
}

#[test]
fn fixed_boxes_and_grids_cap_their_text() {
    let h = host_mock::Harness::new();
    h.world.enter(|| {
        install_idea_theme(light_theme());
        let cases: [(&str, StyleApplication, Option<FontScale>); 11] = [
            ("avatar initials", AvatarStyles::initials().into_style_application(), Some(FontScale::Fixed)),
            ("tab label", TabsStyles::label().into_style_application(), Some(FontScale::Max(1.3))),
            ("page number", PaginationStyles::label().into_style_application(), Some(FontScale::Max(1.5))),
            ("calendar day", CalendarStyles::day_label().into_style_application(), Some(FontScale::Max(1.3))),
            ("calendar weekday", CalendarStyles::weekday().into_style_application(), Some(FontScale::Max(1.3))),
            ("tag label", TagStyles::label().into_style_application(), Some(FontScale::Max(1.5))),
            ("chip label", ChipStyles::label().into_style_application(), Some(FontScale::Max(1.5))),
            ("segment label", SegmentedControlStyles::label().into_style_application(), Some(FontScale::Max(1.5))),
            ("table cell", TableStyles::body_text().into_style_application(), Some(FontScale::Max(1.5))),
            ("table header", TableStyles::head_text().into_style_application(), Some(FontScale::Max(1.5))),
            // A button grows with its label: no cap.
            ("button label", ButtonStyles::label().into_style_application(), None),
        ];
        for (what, app, want) in cases {
            assert_eq!(cap(app), want, "{what}");
        }
    });
}

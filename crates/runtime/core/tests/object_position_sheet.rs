//! `object_position` is an ordinary `stylesheet!` property, nameable from
//! `runtime_core` alone, as `docs/image-src.md` shows it.

use runtime_core::*;

stylesheet! {
    HeroPhotoSheet<()> {
        base(_t) {
            width: Length::pct(100.0),
            height: 320.0,
            object_fit: ObjectFit::Cover,
            object_position: ObjectPosition::Top,
        }
    }
}

#[test]
fn object_position_is_a_stylesheet_property() {
    let _ = HeroPhotoSheet;
    let _: Option<ObjectPosition> = StyleRules::default().object_position;
    assert_eq!(ObjectPosition::default(), ObjectPosition::Center);
}

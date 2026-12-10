//! The idealyst mark: the lightbulb, as one stroked path.

use idealyst::{FillRule, IconData};

/// The lightbulb logo, traced from `websites/website/assets/light.svg`
/// and rescaled to a 48×48 view box. One continuous path from the
/// threads at the bottom, around the bulb and back, so a stroke
/// animation draws it in one motion.
pub const LOGO: IconData = IconData {
    view_box: (48, 48),
    paths: &[
        "M20.119 41.566C21.957 42.179 26.553 41.668 26.553 40.443C26.553 39.217 20.119 39.728 \
         20.119 37.889C20.119 36.664 26.553 38.604 26.86 34.621C26.86 26.349 31.945 23.081 \
         32.477 17.872C33.15 11.268 30.332 6.74 24.204 6.332C18.077 6.536 15.319 10.621 \
         15.319 17.872C15.932 22.774 20.119 27.268 20.119 34.621L20.119 37.889",
    ],
    fill_rule: FillRule::NonZero,
    filled: false,
};

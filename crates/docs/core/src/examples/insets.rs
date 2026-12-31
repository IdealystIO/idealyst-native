use idealyst::{safe_area_insets, watch, Subscription};

/// Something of your own that no component owns.
pub struct Toolbar {
    /// The subscription lasts as long as the toolbar does.
    _insets: Subscription,
}

impl Toolbar {
    /// Call it while the app is built, for example in your `app` function.
    pub fn new(set_top_margin: impl Fn(f32) + 'static) -> Self {
        let insets = watch(move || set_top_margin(safe_area_insets().get().top));
        Self { _insets: insets }
    }
}

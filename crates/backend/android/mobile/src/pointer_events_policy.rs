//! `StyleRules::pointer_events` on Android: the value and the inheritance
//! rule, with no JNI, so their tests run on any host.
//!
//! CSS semantics, as on web, iOS and macOS: `None` makes a view and its
//! subtree hit-transparent, an explicit `Auto` below turns that view and its
//! own subtree back on, and the nearest explicit value up the chain wins.
//!
//! Two places apply it:
//!
//! - **Android's own dispatch** (`RustPointerEvents.kt`): every view class the
//!   backend builds declines the down it may not take, so the parent offers
//!   the touch to whatever lies behind. Run over Android's real view
//!   dispatch by `tests/pointer_events_host.rs`.
//! - **The walks that read the view tree** (hit slop and keyboard dismiss,
//!   `hit_slop_policy`), through [`ExplicitPointerEvents::accepts`].
//!
//! A view class that doesn't ask `RustPointerEvents` takes touches whatever
//! its style says, which is how an always-mounted `None` overlay (the closed
//! idea-ui-nav Drawer's scrim) once swallowed every tap in the app. The
//! tests here hold the backend's sources to it.

/// A view's own `pointer_events`, as `RustPointerEvents.setPointerEvents`
/// records it: 0 unset, 1 `Auto`, 2 `None`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ExplicitPointerEvents {
    Unset,
    Auto,
    None,
}

impl ExplicitPointerEvents {
    pub(crate) fn from_code(code: i32) -> Self {
        match code {
            1 => Self::Auto,
            2 => Self::None,
            _ => Self::Unset,
        }
    }

    pub(crate) fn to_code(style: Option<runtime_shared::PointerEvents>) -> i32 {
        match style {
            None => 0,
            Some(runtime_shared::PointerEvents::Auto) => 1,
            Some(runtime_shared::PointerEvents::None) => 2,
        }
    }

    /// Whether a view with this value takes hits, given whether its parent
    /// does.
    pub(crate) fn accepts(self, parent_accepts: bool) -> bool {
        match self {
            Self::Auto => true,
            Self::None => false,
            Self::Unset => parent_accepts,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::ExplicitPointerEvents::{self, Auto, None, Unset};

    /// Root first.
    fn resolved(chain: &[ExplicitPointerEvents]) -> bool {
        chain.iter().fold(true, |parent, own| own.accepts(parent))
    }

    #[test]
    fn the_nearest_explicit_value_wins() {
        assert!(resolved(&[Unset, Unset]));
        assert!(!resolved(&[None, Unset, Unset]), "a `none` subtree");
        assert!(resolved(&[None, Auto]), "an `auto` child of a `none` parent");
        assert!(resolved(&[None, Unset, Auto, Unset]), "and its subtree");
        assert!(!resolved(&[None, Auto, None, Unset]), "off again below a nested `none`");
    }

    #[test]
    fn codes_match_the_kotlin_constants() {
        let kotlin = include_str!("../runtime/kotlin/io/idealyst/runtime/RustPointerEvents.kt");
        for (name, style) in [
            ("AUTO", runtime_shared::PointerEvents::Auto),
            ("NONE", runtime_shared::PointerEvents::None),
        ] {
            let code = ExplicitPointerEvents::to_code(Some(style));
            assert!(kotlin.contains(&format!("const val {name} = {code}\n")), "{name}");
        }
        assert_eq!(ExplicitPointerEvents::from_code(0), Unset);
    }

    // ---- The sources ----------------------------------------------------

    fn runtime_kotlin() -> Vec<(String, String)> {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/runtime/kotlin/io/idealyst/runtime");
        std::fs::read_dir(dir)
            .expect("the runtime's Kotlin")
            .map(|e| e.unwrap().path())
            .map(|p| {
                let name = p.file_name().unwrap().to_string_lossy().into_owned();
                (name, std::fs::read_to_string(&p).unwrap())
            })
            .collect()
    }

    /// The body of the class declared by the line holding `header`: up to the
    /// closing brace at that line's indentation.
    fn class_body<'a>(source: &'a str, header: &str) -> &'a str {
        let at = source.find(header).unwrap_or_else(|| panic!("no `{header}`"));
        let start = source[..at].rfind('\n').map_or(0, |i| i + 1);
        let indent: String = source[start..].chars().take_while(|c| *c == ' ').collect();
        let close = format!("\n{indent}}}\n");
        let end = source[at..].find(&close).map_or(source.len(), |i| at + i);
        &source[at..end]
    }

    /// Every view class of the runtime that a styled node can be.
    #[test]
    fn regression_4355_closed_drawer_scrim_every_view_class_asks_before_taking_a_touch() {
        let classes = [
            "class RustView(",
            "class RustLabel(",
            "class RustSelectableText(",
            "class RustEditText(",
            "class RustPressDownLayout(",
            "class RustIconButton(",
            "class RustScrollView(",
            "class RustHorizontalScrollView(",
            "class RustTwoAxisScrollView(",
            "class RustRecyclerView(",
            "class RustVirtualGrid(",
            "class RustModalOverlay(",
            "class RustFrameLayout(",
            "class RustSwitch(",
            "class RustSeekBar(",
            "class RustProgressBar(",
            "class RustImageView(",
            "class RustTextureView(",
            "class RustExactFrameLayout(",
            "class RustDrawerLayout(",
            "class Container(",
        ];
        let files = runtime_kotlin();
        for header in classes {
            let (file, source) = files
                .iter()
                .find(|(_, s)| s.contains(header))
                .unwrap_or_else(|| panic!("no `{header}`"));
            let body = class_body(source, header);
            for asks in ["RustPointerEvents.takes(this, ev)", "RustPointerEvents.takesGeneric(this, ev)"] {
                assert!(body.contains(asks), "{file}: `{header}` never calls `{asks}`");
            }
        }
    }

    /// The backend builds no stock widget that would skip the question.
    #[test]
    fn regression_4355_the_backend_builds_no_stock_view_that_skips_the_question() {
        let sources = [
            include_str!("imp/primitives/activity_indicator.rs"),
            include_str!("imp/primitives/graphics.rs"),
            include_str!("imp/primitives/icon.rs"),
            include_str!("imp/primitives/image.rs"),
            include_str!("imp/primitives/link.rs"),
            include_str!("imp/primitives/overlay.rs"),
            include_str!("imp/primitives/scroll_view.rs"),
            include_str!("imp/primitives/slider.rs"),
            include_str!("imp/primitives/toggle.rs"),
        ];
        let stock = [
            "android/widget/FrameLayout",
            "android/widget/ImageView",
            "android/widget/ProgressBar",
            "android/widget/SeekBar",
            "android/widget/Switch",
            "android/view/TextureView",
        ];
        for source in sources {
            for class in stock {
                let built = format!("find_class(\"{class}\")");
                assert!(!source.contains(&built), "builds a stock `{class}`");
                let linked = format!("create_as(b, \"{class}\"");
                assert!(!source.contains(&linked), "builds a stock `{class}`");
            }
        }
    }
}

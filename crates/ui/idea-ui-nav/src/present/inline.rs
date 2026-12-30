//! A region beside the list, placed by the author's layout.

use runtime_core::{ui, AlignSelf, Length, Role, StyleRules, Tokenized};
use runtime_vocabulary::prims::{Presented, Presenter};

use super::{
    name_or_empty, px, surface_name, Edge, PlainPresenterEdge, PlainPresenterSlotStyles,
    PlainPresenterStyles, Side, SurfaceContent, Words,
};

/// Width of a leading or trailing region.
const SIDE_WIDTH: f32 = 400.0;
/// Height of a top or bottom region.
const STRIP_HEIGHT: f32 = 320.0;
/// The most of the container a region takes, so the list keeps the rest.
const MOST_PERCENT: f32 = 50.0;

/// What [`inline_with`] can change.
#[derive(Clone)]
pub struct InlineOptions {
    /// Width of a leading or trailing region (default 400), height of a top
    /// or bottom one (default 320), and never more than half the container.
    pub size: Option<f32>,
    /// Draw the header row (default on). See the module docs.
    pub header: bool,
    /// The close button's name; `None` reads `UiLabels::close`.
    pub close_label: Option<String>,
    /// The back arrow's name; `None` reads `UiLabels::back`.
    pub back_label: Option<String>,
    /// Per-slot restyles.
    pub styles: PlainPresenterSlotStyles,
}

impl Default for InlineOptions {
    fn default() -> Self {
        Self {
            size: None,
            header: true,
            close_label: None,
            back_label: None,
            styles: Default::default(),
        }
    }
}

/// A non-modal region with `Role::Region`, named by the screen's title. It
/// appears and goes without motion; the list keeps focus, scrolls and takes
/// keys.
///
/// The layout places it: put `{ nav.presented }` beside `{ nav.outlet }` in
/// the container that matches `edge`. Without the slot the region lands
/// under the page.
///
/// | `edge` | Container | Order |
/// | --- | --- | --- |
/// | `Trailing` | row | outlet, then presented |
/// | `Leading` | row | presented, then outlet |
/// | `Bottom` | column | outlet, then presented |
/// | `Top` | column | presented, then outlet |
///
/// It adds no safe-area inset: the container carries `safe_area`, since only
/// the author knows what sits around it. Use it with
/// `Presentation::adaptive`: `over` would halve a phone.
pub fn inline(edge: Edge) -> Presenter {
    inline_with(edge, InlineOptions::default())
}

/// [`inline`] with options.
pub fn inline_with(edge: Edge, options: InlineOptions) -> Presenter {
    let side = edge.side();
    let size = options.size.unwrap_or(match side {
        Side::Left | Side::Right => SIDE_WIDTH,
        Side::Top | Side::Bottom => STRIP_HEIGHT,
    });
    Presenter::new(move |presented: Presented| {
        let half = Some(Tokenized::Literal(Length::pct(MOST_PERCENT)));
        let axis = match side {
            Side::Left | Side::Right => StyleRules {
                width: px(size),
                max_width: half,
                min_width: px(0.0),
                ..Default::default()
            },
            Side::Top | Side::Bottom => StyleRules {
                height: px(size),
                max_height: half,
                min_height: px(0.0),
                ..Default::default()
            },
        };
        let dims = StyleRules {
            flex_grow: Some(Tokenized::Literal(0.0)),
            flex_shrink: Some(Tokenized::Literal(0.0)),
            align_self: Some(AlignSelf::Stretch),
            ..axis
        };
        let look = PlainPresenterStyles::surface()
            .set(match side {
                // The divider faces the list, on the side away from the
                // edge.
                Side::Left => PlainPresenterEdge::Left,
                Side::Right => PlainPresenterEdge::Right,
                Side::Top => PlainPresenterEdge::Top,
                Side::Bottom => PlainPresenterEdge::Bottom,
            })
            .inline_with(move || dims.clone())
            .overridden(options.styles.surface.as_ref());
        let header_look = options.header.then(|| {
            PlainPresenterStyles::header()
                .overridden(options.styles.header.as_ref())
                .into_style_application()
        });
        let words = Words::resolve(&options.close_label, &options.back_label);
        let content = {
            let presented = presented.clone();
            ui! { SurfaceContent(presented = presented, header = header_look, words = words) }
        };
        let name = name_or_empty(surface_name(&presented));
        ui! {
            view(style = look, a11y_role = Role::Region, a11y_label = name) {
                { content }
            }
        }
    })
    .modal(false)
}

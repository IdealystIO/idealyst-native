//! [`Page`] — the frame every screen stands in — and what sits in it:
//! the [`PageHeader`], a [`PageFrame`] and a [`PinnedPane`].

mod frame;
mod header;
mod page;
mod pinned_pane;

pub use frame::PageFrame;
pub(crate) use header::glyph_verb;
#[allow(deprecated)]
pub use header::HEADER_MAX_KEPT_ON_PHONE;
pub use header::{
    HeaderBackButton, HeaderBackButtonProps, HeaderTrail, HeaderTrailProps, HeaderWayBack, HeaderWayBackProps,
    PageHeader, PageHeaderProps, WayBack, HEADER_MAX_ACTIONS, HEADER_MAX_PHONE_GLYPHS,
};
pub use page::{Page, PageProps, PageVariant};
pub use pinned_pane::{PinnedPane, PinnedPaneProps};

pub(crate) use frame::watch_height;
pub(crate) use pinned_pane::pin_rules;

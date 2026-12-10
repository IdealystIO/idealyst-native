//! One module per page. Each page declares its own `<head>` metadata.

pub mod counter;
pub mod home;
pub mod philosophy;
pub mod platforms;

use idealyst::{set_page_metadata, PageMetadata};

/// Declare a page's title and description.
pub(crate) fn page_meta(title: &str, description: &str) {
    set_page_metadata(PageMetadata {
        title: Some(title.to_string()),
        description: Some(description.to_string()),
        ..Default::default()
    });
}

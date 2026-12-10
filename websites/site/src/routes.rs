//! The site's routes. Docs and the changelog live elsewhere and are
//! reached through external links (see `shell`).

use idealyst::Route;

pub const HOME: Route<()> = Route::new("home", "/");
pub const PHILOSOPHY: Route<()> = Route::new("philosophy", "/philosophy");
pub const PLATFORMS: Route<()> = Route::new("platforms", "/platforms");

/// Where the source, releases and issues live.
pub const GITHUB_URL: &str = "https://github.com/IdealystIO/idealyst-native";
pub const RELEASES_URL: &str = "https://github.com/IdealystIO/idealyst-native/releases";
pub const ISSUES_URL: &str = "https://github.com/IdealystIO/idealyst-native/issues";
/// The docs site (proposal §5). Not live yet: until it is, the link
/// points at the repository's docs folder.
pub const DOCS_URL: &str = "https://github.com/IdealystIO/idealyst-native/tree/master/docs";


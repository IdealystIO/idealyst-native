//! The site's routes. Docs and the changelog live elsewhere and are
//! reached through external links (see `shell`).

use idealyst::Route;

pub const HOME: Route<()> = Route::new("home", "/");
pub const PHILOSOPHY: Route<()> = Route::new("philosophy", "/philosophy");
pub const WEB: Route<()> = Route::new("platform-web", "/platforms/web");
pub const IOS: Route<()> = Route::new("platform-ios", "/platforms/ios");
pub const ANDROID: Route<()> = Route::new("platform-android", "/platforms/android");
pub const MACOS: Route<()> = Route::new("platform-macos", "/platforms/macos");
pub const WINDOWS: Route<()> = Route::new("platform-windows", "/platforms/windows");
pub const LINUX: Route<()> = Route::new("platform-linux", "/platforms/linux");
pub const GPU: Route<()> = Route::new("platform-gpu", "/platforms/gpu");
pub const TERMINAL: Route<()> = Route::new("platform-terminal", "/platforms/terminal");
pub const SERVER: Route<()> = Route::new("platform-server", "/platforms/server");

/// Every platform page, in menu order, with its name.
pub const PLATFORM_PAGES: [(&Route<()>, &str); 9] = [
    (&WEB, "Web"),
    (&IOS, "iOS"),
    (&ANDROID, "Android"),
    (&MACOS, "macOS"),
    (&WINDOWS, "Windows"),
    (&LINUX, "Linux"),
    (&GPU, "GPU"),
    (&TERMINAL, "Terminal"),
    (&SERVER, "Server"),
];

/// Where the source, releases and issues live.
pub const GITHUB_URL: &str = "https://github.com/IdealystIO/idealyst-native";
pub const RELEASES_URL: &str = "https://github.com/IdealystIO/idealyst-native/releases";
pub const ISSUES_URL: &str = "https://github.com/IdealystIO/idealyst-native/issues";
/// The docs site (proposal §5). Not live yet: until it is, the link
/// points at the repository's docs folder.
pub const DOCS_URL: &str = "https://github.com/IdealystIO/idealyst-native/tree/master/docs";


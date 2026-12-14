use runtime_macros::{implements, plugin_point};
use runtime_vocabulary::remote::__Element as Element;

#[plugin_point]
pub fn Tab(title: String, count: i64);

#[implements(Tab, name = "pr")]
fn PullRequest(title: String) -> Element {
    let _ = title;
    runtime_vocabulary::glue::empty_absolute_view()
}

fn main() {}

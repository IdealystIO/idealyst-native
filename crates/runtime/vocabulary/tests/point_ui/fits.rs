use runtime_macros::{implements, plugin_point};
use runtime_vocabulary::remote::__Element as Element;
use runtime_world::ReadSignal;

#[plugin_point]
pub fn Tab(title: String, width: ReadSignal<f32>);

#[implements(Tab, name = "pr")]
fn PullRequest(title: String, width: ReadSignal<f32>) -> Element {
    let _ = (title, width);
    runtime_vocabulary::glue::empty_absolute_view()
}

#[implements(Tab)]
fn Checks(title: String, width: ReadSignal<f32>) -> Element {
    let _ = (title, width);
    runtime_vocabulary::glue::empty_absolute_view()
}

fn main() {}

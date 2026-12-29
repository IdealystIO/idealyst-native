// What `#[declarative_fn]` refuses on the function itself: a returned value,
// and an argument a definition has no form for.
use runtime_macros::declarative_fn;

#[declarative_fn]
pub fn money(cents: u32) -> String {
    format!("{cents}")
}

#[declarative_fn]
pub fn later(done: std::rc::Rc<dyn Fn()>) {
    done()
}

fn main() {}

use idealyst::{mutation_with_cancel, Concurrency, Mutation};

use crate::examples::server;

/// Draws a preview. A newer one stops the one before it.
pub fn preview(stop_drawing: fn()) -> Mutation<String, Vec<&'static str>, String> {
    mutation_with_cancel(move |name: String, cancel| {
        // For work this future doesn't own, such as a platform call.
        cancel.on_cancel(stop_drawing);
        server::find_people(name)
    })
    .concurrency(Concurrency::Latest)
}

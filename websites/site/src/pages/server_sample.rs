use idealyst::{component, signal, spawn_then, ui, Element};
use server::{server, ServerError};

// Runs on your server. Every client gets a typed stub
// with the same signature that calls it over HTTP.
#[server]
pub async fn add_like() -> Result<u32, ServerError> {
    use std::sync::atomic::{AtomicU32, Ordering};
    static LIKES: AtomicU32 = AtomicU32::new(0);
    Ok(LIKES.fetch_add(1, Ordering::Relaxed) + 1)
}

#[component]
pub fn LikeButton() -> Element {
    let likes = signal(0);
    ui! {
        button(
            label = move || format!("Like · {}", likes.get()),
            on_click = move || {
                // The reply lands in the component's state.
                spawn_then(add_like(), move |result| {
                    if let Ok(n) = result {
                        likes.set(n);
                    }
                });
            },
        )
    }
}

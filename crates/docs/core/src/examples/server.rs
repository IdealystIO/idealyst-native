//! Stands in for a server, so the examples work with no network. Each answer
//! takes a moment, as a real one does.

use futures_channel::oneshot;
use idealyst::after_ms;

const PEOPLE: [&str; 6] = ["Ada", "Alan", "Barbara", "Edsger", "Grace", "Katherine"];

/// Everyone whose name holds `query`.
pub async fn find_people(query: String) -> Result<Vec<&'static str>, String> {
    wait(600).await;
    let query = query.to_lowercase();
    Ok(PEOPLE.into_iter().filter(|name| name.to_lowercase().contains(&query)).collect())
}

/// Takes an order and gives its number.
pub async fn place_order(item: String) -> Result<u32, String> {
    wait(1200).await;
    match item.as_str() {
        "" => Err("Nothing to order".into()),
        _ => Ok(1042),
    }
}

/// Finishes after `ms`, and says whether it waited: a page drawn on a server
/// has no timers. Dropping it cancels the timer.
pub async fn wait(ms: i32) -> bool {
    let (done, finished) = oneshot::channel();
    let _timer = after_ms(ms, move || {
        let _ = done.send(());
    });
    finished.await.is_ok()
}

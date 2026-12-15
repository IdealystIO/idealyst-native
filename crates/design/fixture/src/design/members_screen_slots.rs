//! Deterministic responses for the directory, including retry.
use std::cell::Cell;
thread_local! {
    pub static FAIL: Cell<bool> = const { Cell::new(false) };
    pub static EMPTY: Cell<bool> = const { Cell::new(false) };
}

pub async fn fetch_members(query: String) -> Result<Vec<String>, String> {
    if FAIL.replace(false) {
        return Err("Offline".into());
    }
    Ok(["Ada", "Lin"]
        .into_iter()
        .filter(|name| !EMPTY.get() && name.contains(&query))
        .map(String::from)
        .collect())
}

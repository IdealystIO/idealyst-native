//! In-process server for the invitation fixture.
use server::{server, ServerError};
#[cfg(feature = "server")]
thread_local! {
    pub static CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static INVITED: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
}

#[server]
pub async fn members(query: String) -> Result<Vec<String>, ServerError> {
    CALLS.set(CALLS.get() + 1);
    let mut names = vec![String::from("Ada")];
    INVITED.with(|items| names.extend(items.borrow().iter().cloned()));
    names.retain(|name| name.contains(&query));
    Ok(names)
}

#[server]
pub async fn invite(name: String, notify: bool) -> Result<(), ServerError> {
    CALLS.set(CALLS.get() + 1);
    if name.is_empty() || !notify {
        return Err(ServerError::failed("Enter a name"));
    }
    INVITED.with(|items| items.borrow_mut().push(name));
    Ok(())
}

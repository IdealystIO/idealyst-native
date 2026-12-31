+++
# generated from crates/sdk/client/storage/docs/src/pages by `cargo run -p docs-build -- export`
title = "Storage"
order = 76
tags = ["persist", "key-value", "settings", "localStorage"]
+++

# Storage

Keep small values between launches: a theme, a filter, a draft.

Use storage for things your app should remember after it closes, such as the chosen theme.
`platform_storage(name)` opens a store, and you save strings in it under a key. Stores with
different names are separate, so two parts of an app can use the same key.

```toml
[dependencies]
storage = { version = "18", registry = "idealyst" }
```

## Save a value

Read the saved value when your component is created and use it as the starting value of a
signal. When the signal changes, save the new value in the same handler.

```rust
use std::sync::Arc;

use idea_ui::{variant, Button, Stack, StackAxis};
use idealyst::{component, signal, ui, Element};
use storage::{platform_storage, Storage};

fn store() -> Arc<dyn Storage> {
    platform_storage("docs")
}

/// A count that is still there after a restart.
#[component]
pub fn SavedCount() -> Element {
    let saved = store().get_now("count").ok().flatten();
    let count = signal::<u32>(saved.and_then(|text| text.parse().ok()).unwrap_or(0));

    ui! {
        Stack {
            text { "Pressed {count} times" }
            Stack(axis = StackAxis::Row) {
                Button(label = "Add one", on_click = move || {
                    let next = count.get() + 1;
                    count.set(next);
                    let _ = store().set_now("count", &next.to_string());
                })
                Button(label = "Forget", variant = variant::Outlined, on_click = move || {
                    count.set(0);
                    let _ = store().remove_now("count");
                })
            }
        }
    }
}
```

`get_now`, `set_now` and `remove_now` don't make you wait, so the saved value is there the
first time the screen is drawn. If you load a theme this way, people don't see the wrong
colors for a moment first.

Saving can fail. Browsers refuse it when the site has used up its space, and some refuse it
in a private window. Each call returns a `Result` so you can handle that. This example
ignores it, so in that case the count works but isn't there after a reload.

## Save a signal

`persisted_signal(name, key, initial)` gives you a signal that saves its value each time it
changes, so you don't have to. The value can be any type that serde can serialize.

```rust
use idea_ui::Field;
use idealyst::{component, ui, Element};
use storage::persisted_signal;

/// A field that keeps what you typed.
#[component]
pub fn RememberedDraft() -> Element {
    let draft = persisted_signal("docs", "draft", String::new());
    ui! {
        Field(
            label = "Draft",
            help = "Type something, then reload the page.",
            value = draft,
            on_change = move |text| draft.set(text),
        )
    }
}
```

It needs the `reactive` feature:

```toml
storage = { version = "18", registry = "idealyst", features = ["reactive"] }
```

The signal starts as `initial` and changes to the saved value once that has loaded. If you
write to it before then, it keeps what you wrote. If the saved value no longer matches the
type, for example after an update to your app, it's ignored and replaced the next time you
write.

Create it in a component's body, as you do with other signals.

## Wait for a store

`Storage` is a trait, so you can write a store of your own, for example one that saves to a
server. A store like that can't answer right away, and its `_now` calls return
`StorageError::NotSupported`. If your code should work with any store, use the async calls:
`get`, `set`, `remove` and `clear`.

```rust
use std::sync::Arc;

use storage::{Storage, StorageError};

/// A list of notes in any store: the platform's in the app, one in memory in
/// a test.
pub struct Notes {
    store: Arc<dyn Storage>,
}

impl Notes {
    pub fn new(store: Arc<dyn Storage>) -> Self {
        Self { store }
    }

    pub async fn all(&self) -> Result<Vec<String>, StorageError> {
        let text = self.store.get("notes").await?.unwrap_or_default();
        Ok(text.lines().map(String::from).collect())
    }

    pub async fn add(&self, note: &str) -> Result<(), StorageError> {
        let mut notes = self.all().await?;
        notes.push(note.to_string());
        self.store.set("notes", &notes.join("\n")).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use storage::MemoryStorage;

    #[test]
    fn a_note_is_kept() {
        let store = Arc::new(MemoryStorage::new());
        store.set_now("notes", "Buy milk").unwrap();

        let notes = Notes::new(store.clone());
        pollster::block_on(notes.add("Call Sam")).unwrap();

        assert_eq!(store.get_now("notes").unwrap().unwrap(), "Buy milk\nCall Sam");
    }
}
```

This also makes the code easy to test. Pass it a `MemoryStorage`, which keeps its values in
memory and leaves nothing behind.

## Where values are kept

| Platform | How |
|---|---|
| Web | localStorage, each key prefixed with the store's name |
| iOS | NSUserDefaults, each key prefixed with the store's name |
| Android | A SharedPreferences file with the store's name |
| macOS | NSUserDefaults, each key prefixed with the store's name |
| Windows | A JSON file in %APPDATA%\idealyst |
| Linux | A JSON file in $XDG_DATA_HOME/idealyst, or ~/.local/share/idealyst |

The person using your app isn't asked for permission on any of these.

## Limits

> **Warning.** Values are saved as plain text, so anyone who can open the device or the browser profile
> can read them. For tokens and passwords, use the `credentials` SDK.

- Browsers allow about 5 MB for a whole site.
- People can clear a site's data at any time, and uninstalling an app removes its store.
- Two tabs of the same site share a store, but a `persisted_signal` doesn't update when the
  other tab changes the value.
- You can only look values up by key. There are no queries or transactions.

## API

### platform_storage

```rust
pub fn platform_storage(name: &str) -> Arc<dyn Storage>
```

An `Arc<dyn Storage>` over the current platform's native plaintext
key-value store, namespaced by `name`:

- **web** → `localStorage`, keys prefixed with `name`.
- **iOS / macOS** → `NSUserDefaults`, keys prefixed with `name`.
- **Android** → `SharedPreferences` file named `name`.
- **Windows / Linux** → a JSON `FileStorage` under the user's data dir.

### Storage

```rust
pub trait Storage: Send + Sync
```

Async key-value persistence. Values are `String`s — encode structured
data (e.g. JSON) by the caller.

- `fn get(&self, key: &str) -> StorageFuture<'_, Option<String>>`: The value at `key`, or `None` if absent.
- `fn set(&self, key: &str, value: &str) -> StorageFuture<'_, ()>`: Store `value` at `key`, replacing any existing value.
- `fn remove(&self, key: &str) -> StorageFuture<'_, ()>`: Remove `key`. A no-op if it wasn't present.
- `fn clear(&self) -> StorageFuture<'_, ()>`: Remove every key owned by this store.
- `fn get_now(&self, key: &str) -> Result<Option<String>, StorageError>`: `get`, answered **now** instead of awaited — for a value that has to be known before the first frame: a saved theme (booting light and flipping to dark a tick later is a visible flash), a collapsed sidebar, a remembered layout.
- `fn set_now(&self, key: &str, value: &str) -> Result<(), StorageError>`: `set`, completed **now** — the write-side twin of `get_now`, so a preference toggled in an event handler is persisted before anything reacting to it runs (and a reload in the same tick cannot come back with the old value). Same `StorageError::NotSupported` contract for a store that would have to wait.
- `fn remove_now(&self, key: &str) -> Result<(), StorageError>`: `remove`, completed **now**. Same contract as `get_now`.

### persisted_signal

```rust
pub fn persisted_signal<T>(namespace: &str, key: &str, initial: T) -> Signal<T>
where
    T: Clone + PartialEq + Serialize + DeserializeOwned + 'static,
```

A signal whose value persists in `platform_storage` under
`(namespace, key)` and hydrates from it on creation. See the module docs
for the exact race contract. Requires the `reactive` feature.

### persisted_signal_with

```rust
pub fn persisted_signal_with<T>(store: Arc<dyn Storage>, key: &str, initial: T) -> Signal<T>
where
    T: Clone + PartialEq + Serialize + DeserializeOwned + 'static,
```

`persisted_signal` with an explicit store — the seam tests (and
callers with a custom `Storage`) use.

### MemoryStorage

```rust
pub struct MemoryStorage
```

An in-memory `Storage`. State lives for the process lifetime; useful
for tests and ephemeral state. Cheap to clone-share behind an `Arc`.

### FileStorage

```rust
pub struct FileStorage
```

A `Storage` backed by a single JSON file holding the whole map.

### StorageError

```rust
pub enum StorageError
```

A storage failure.

- `Backend(String)`: The underlying backend failed (I/O, serialization, platform API).
- `NotSupported`: This backend doesn't support the operation on this platform.

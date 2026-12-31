//! `/sdk/storage`

use docs_kit::{Api, Code, DocPage, Example, Install, Note, Platforms, Prose, Section};
use idealyst::{component, ui, Element};

use crate::examples::remembered_draft::RememberedDraft;
use crate::examples::saved_count::SavedCount;

/// Keep small values between launches.
#[component(declarative)]
pub fn StoragePage() -> Element {
    ui! {
        DocPage(title = "Storage", summary = "Keep small values between launches: a theme, a filter, a draft.") {
            Prose(md = r#"
                Use storage for things your app should remember after it closes, such as the chosen theme.
                `platform_storage(name)` opens a store, and you save strings in it under a key. Stores with
                different names are separate, so two parts of an app can use the same key.
            "#)
            Install()

            Section(id = "save", title = "Save a value") {
                Prose(md = r#"
                    Read the saved value when your component is created and use it as the starting value of a
                    signal. When the signal changes, save the new value in the same handler.
                "#)
                Example(file = "saved_count") { SavedCount() }
                Prose(md = r#"
                    `get_now`, `set_now` and `remove_now` don't make you wait, so the saved value is there the
                    first time the screen is drawn. If you load a theme this way, people don't see the wrong
                    colors for a moment first.

                    Saving can fail. Browsers refuse it when the site has used up its space, and some refuse it
                    in a private window. Each call returns a `Result` so you can handle that. This example
                    ignores it, so in that case the count works but isn't there after a reload.
                "#)
            }

            Section(id = "signal", title = "Save a signal") {
                Prose(md = r#"
                    `persisted_signal(name, key, initial)` gives you a signal that saves its value each time it
                    changes, so you don't have to. The value can be any type that serde can serialize.
                "#)
                Example(file = "remembered_draft") { RememberedDraft() }
                Prose(md = r#"
                    It needs the `reactive` feature:

                    ```toml
                    storage = { version = "18", registry = "idealyst", features = ["reactive"] }
                    ```

                    The signal starts as `initial` and changes to the saved value once that has loaded. If you
                    write to it before then, it keeps what you wrote. If the saved value no longer matches the
                    type, for example after an update to your app, it's ignored and replaced the next time you
                    write.

                    Create it in a component's body, as you do with other signals.
                "#)
            }

            Section(id = "async", title = "Wait for a store") {
                Prose(md = r#"
                    `Storage` is a trait, so you can write a store of your own, for example one that saves to a
                    server. A store like that can't answer right away, and its `_now` calls return
                    `StorageError::NotSupported`. If your code should work with any store, use the async calls:
                    `get`, `set`, `remove` and `clear`.
                "#)
                Code(file = "notes")
                Prose(md = r#"
                    This also makes the code easy to test. Pass it a `MemoryStorage`, which keeps its values in
                    memory and leaves nothing behind.
                "#)
            }

            Section(id = "platforms", title = "Where values are kept") {
                Platforms(
                    web = "localStorage, each key prefixed with the store's name",
                    ios = "NSUserDefaults, each key prefixed with the store's name",
                    android = "A SharedPreferences file with the store's name",
                    macos = "NSUserDefaults, each key prefixed with the store's name",
                    windows = "A JSON file in %APPDATA%\\idealyst",
                    linux = "A JSON file in $XDG_DATA_HOME/idealyst, or ~/.local/share/idealyst",
                )
                Prose(md = "The person using your app isn't asked for permission on any of these.")
            }

            Section(id = "limits", title = "Limits") {
                Note(kind = "warning") {
                    Prose(md = r#"
                        Values are saved as plain text, so anyone who can open the device or the browser profile
                        can read them. For tokens and passwords, use the `credentials` SDK.
                    "#)
                }
                Prose(md = r#"
                    - Browsers allow about 5 MB for a whole site.
                    - People can clear a site's data at any time, and uninstalling an app removes its store.
                    - Two tabs of the same site share a store, but a `persisted_signal` doesn't update when the
                      other tab changes the value.
                    - You can only look values up by key. There are no queries or transactions.
                "#)
            }

            Section(id = "api", title = "API") {
                Api(items = "platform_storage, Storage, persisted_signal, persisted_signal_with, MemoryStorage, FileStorage, StorageError")
            }
        }
    }
}

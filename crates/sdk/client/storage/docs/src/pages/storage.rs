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
                `platform_storage(name)` opens the platform's own key-value store. Keys and values are
                strings. Two stores with different names never see each other's keys.
            "#)
            Install()

            Section(id = "save", title = "Save a value") {
                Prose(md = r#"
                    Read the value once, while the component is built, and make a signal from it. Then
                    write to the store in the same handler that writes to the signal.
                "#)
                Example(file = "saved_count") { SavedCount() }
                Prose(md = r#"
                    `get_now`, `set_now` and `remove_now` answer at once, so the first frame already has
                    the saved value. A theme read this way doesn't flash the wrong colors first.

                    Each returns a `Result`. A browser refuses writes when its quota is full, and some
                    refuse them in a private window. This example ignores that: the count still works, and
                    is forgotten on reload.
                "#)
            }

            Section(id = "signal", title = "Save a signal") {
                Prose(md = r#"
                    `persisted_signal(name, key, initial)` is a signal that saves itself. Use it like any
                    other. Its value can be any type that serde can write.
                "#)
                Example(file = "remembered_draft") { RememberedDraft() }
                Prose(md = r#"
                    It needs the `reactive` feature:

                    ```toml
                    storage = { version = "18", registry = "idealyst", features = ["reactive"] }
                    ```

                    - It starts as `initial`, then takes the saved value.
                    - If you write to it before the saved value arrives, your write wins.
                    - A saved value that no longer fits the type is ignored, and replaced at your next write.

                    Create it while a component is built. A signal can't be created in a click handler.
                "#)
            }

            Section(id = "async", title = "Wait for a store") {
                Prose(md = r#"
                    `get`, `set`, `remove` and `clear` are async. Use them in code that takes any store, so
                    that it works with one that has to wait, such as your own over a network. The `_now`
                    calls return `StorageError::NotSupported` from a store like that.
                "#)
                Code(file = "notes")
                Prose(md = r#"
                    `MemoryStorage` keeps its values in memory and forgets them when it is dropped. Give one
                    to the code you test.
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
                Prose(md = "It asks for no permission on any of them.")
            }

            Section(id = "limits", title = "Limits") {
                Note(kind = "warning") {
                    Prose(md = r#"
                        Values are saved as plain text. Anyone with the device or the browser profile can
                        read them. Keep tokens and passwords in the `credentials` SDK.
                    "#)
                }
                Prose(md = r#"
                    - Browsers allow about 5 MB for a whole site.
                    - A reader can clear a site's data, and uninstalling an app removes its store.
                    - Two tabs share one store, but a `persisted_signal` doesn't follow the other tab.
                    - There are no queries and no transactions.
                "#)
            }

            Section(id = "api", title = "API") {
                Api(items = "platform_storage, Storage, persisted_signal, persisted_signal_with, MemoryStorage, FileStorage, StorageError")
            }
        }
    }
}

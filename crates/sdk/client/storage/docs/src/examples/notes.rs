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

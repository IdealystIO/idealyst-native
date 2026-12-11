//! Pasted images and files — the `on_paste` channel of `text_input` and
//! `text_area`.
//!
//! A paste into a text field can carry more than text: a screenshot copied
//! to the clipboard, a file copied in Finder, an image copied from a web
//! page. The field itself only inserts text; this channel hands the rest to
//! the app as the same [`DroppedFile`]s an OS file drop delivers, so upload
//! code is identical however a file arrived (the `file-picker` SDK turns
//! both into its `PickedFile` handle: `file_picker::pasted_files`).
//!
//! It is a backend channel, not a composable primitive: only the backend
//! that owns the native field sees a paste before its text lands (the web
//! `paste` event on the `<input>` / `<textarea>`, the GPU engine's own paste
//! command, `paste:` on UIKit's field, Android's context-menu paste). The
//! backend installs a [`PasteHandler`] through
//! `TextInputOps::set_text_input_paste_handler` and calls it per paste.
//!
//! # The contract every backend keeps
//!
//! - The handler runs **only for a paste that carries at least one image or
//!   file**. A text-only paste never calls it, so a field with `on_paste`
//!   behaves exactly as one without for ordinary text.
//! - Text in the same paste still inserts as it always did, and the handler
//!   learns it was there ([`PasteEvent::has_text`]). A handler that wants
//!   only the attachment calls [`PasteEvent::skip_text`] — a file copied in
//!   Finder carries its name as text beside the file, which a chat box
//!   doesn't want typed into the message.
//! - The handler runs synchronously, before the text lands, so `skip_text`
//!   can still stop it.

use std::cell::Cell;
use std::sync::Arc;

use crate::file_drop::DroppedFile;

/// The bytes of a pasted item that has no file behind it — a screenshot on
/// the macOS, iOS or Android clipboard is image data, not a file. A backend
/// puts one in [`DroppedFile::source`] (with `path: None`); the `file-picker`
/// SDK reads it as an in-memory file.
#[derive(Clone, Debug)]
pub struct FileBytes(pub Arc<Vec<u8>>);

/// One paste into a text field that carried images or files. See the
/// [module docs](self) for when it is delivered.
///
/// `#[non_exhaustive]` so it can grow (the pasted text itself, a position)
/// without breaking handlers; build one with [`PasteEvent::new`].
#[non_exhaustive]
pub struct PasteEvent {
    /// The pasted images and files, in clipboard order. Never empty.
    pub files: Vec<DroppedFile>,
    has_text: bool,
    skip_text: Cell<bool>,
}

impl PasteEvent {
    /// A paste of `files`, with (`has_text`) or without text beside them.
    pub fn new(files: Vec<DroppedFile>, has_text: bool) -> Self {
        Self { files, has_text, skip_text: Cell::new(false) }
    }

    /// Whether the paste also carried text, which the field inserts unless
    /// the handler calls [`skip_text`](Self::skip_text).
    pub fn has_text(&self) -> bool {
        self.has_text
    }

    /// Keep this paste's text out of the field: only the files are taken.
    /// Does nothing for a paste without text.
    pub fn skip_text(&self) {
        self.skip_text.set(true);
    }

    /// Whether the handler called [`skip_text`](Self::skip_text). The
    /// backend reads it after the handler returns.
    pub fn text_skipped(&self) -> bool {
        self.skip_text.get()
    }
}

impl std::fmt::Debug for PasteEvent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PasteEvent")
            .field("files", &self.files)
            .field("has_text", &self.has_text)
            .field("skip_text", &self.skip_text.get())
            .finish()
    }
}

/// The paste handler a backend holds for a field. See [`PasteEvent`].
pub type PasteHandler = std::rc::Rc<dyn Fn(&PasteEvent)>;

/// Run `handler` for a paste of `files` (with or without text) the way every
/// backend must: not at all when there are no files, else once. Returns
/// whether the field should still insert the paste's text. The backends call
/// this so the rule lives in one place.
pub fn deliver(handler: &dyn Fn(&PasteEvent), files: Vec<DroppedFile>, has_text: bool) -> bool {
    if files.is_empty() {
        return true;
    }
    let event = PasteEvent::new(files, has_text);
    handler(&event);
    !event.text_skipped()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::rc::Rc;

    fn file(name: &str) -> DroppedFile {
        DroppedFile {
            name: name.into(),
            mime: "image/png".into(),
            size: Some(3),
            path: None,
            source: Some(Rc::new(FileBytes(Arc::new(vec![1, 2, 3])))),
        }
    }

    #[test]
    fn a_text_only_paste_never_reaches_the_handler() {
        let calls = Cell::new(0);
        let insert = deliver(&|_| calls.set(calls.get() + 1), Vec::new(), true);
        assert_eq!(calls.get(), 0);
        assert!(insert, "the text inserts as it always did");
    }

    #[test]
    fn files_reach_the_handler_and_the_text_still_inserts() {
        let seen = Cell::new((0, false));
        let insert = deliver(&|e| seen.set((e.files.len(), e.has_text())), vec![file("a.png")], true);
        assert_eq!(seen.get(), (1, true));
        assert!(insert);
    }

    #[test]
    fn skip_text_keeps_the_text_out() {
        let insert = deliver(&|e| e.skip_text(), vec![file("a.png")], true);
        assert!(!insert);
    }
}

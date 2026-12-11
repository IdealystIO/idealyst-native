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

/// What a native clipboard paste hands `on_paste`, the one rule the native
/// backends share. Copied files win (a file copied in Finder also puts its
/// icon on the pasteboard as an image, which isn't what was copied); else
/// the clipboard's image, read only then (`image` gives its MIME type and
/// bytes), as one in-memory file named `image.<ext>` — the name a browser
/// gives a pasted screenshot, so an app sees one name on every backend.
pub fn clipboard_files(
    paths: Vec<std::path::PathBuf>,
    image: impl FnOnce() -> Option<(&'static str, Vec<u8>)>,
) -> Vec<DroppedFile> {
    if !paths.is_empty() {
        return paths.into_iter().map(crate::file_drop::dropped_file_at).collect();
    }
    match image() {
        Some((mime, bytes)) => vec![image_file(mime, bytes)],
        None => Vec::new(),
    }
}

/// Whether a native field offers its Paste command (the edit menu's Paste,
/// a hardware Cmd/Ctrl+V). A toolkit field offers it only for text, so a
/// clipboard holding only a screenshot would leave Paste greyed out. A
/// field with `on_paste` also offers it while the clipboard holds an image
/// or a file.
pub fn offers_paste(native_offers: bool, has_handler: bool, clipboard_has_files: bool) -> bool {
    native_offers || (has_handler && clipboard_has_files)
}

/// A pasted image held as `bytes`, named `image.<ext>` after its `mime`.
pub fn image_file(mime: &str, bytes: Vec<u8>) -> DroppedFile {
    let ext = match mime {
        "image/png" => "png",
        "image/jpeg" => "jpg",
        "image/gif" => "gif",
        "image/tiff" => "tiff",
        "image/heic" => "heic",
        "image/webp" => "webp",
        _ => "bin",
    };
    DroppedFile {
        name: format!("image.{ext}"),
        mime: mime.to_string(),
        size: Some(bytes.len() as u64),
        path: None,
        source: Some(std::rc::Rc::new(FileBytes(Arc::new(bytes)))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::rc::Rc;

    #[test]
    fn paste_is_offered_for_an_image_only_with_a_handler() {
        assert!(offers_paste(true, false, false), "text: as the toolkit says");
        assert!(!offers_paste(false, false, true), "no handler: an image alone stays greyed out");
        assert!(offers_paste(false, true, true), "on_paste: an image alone can be pasted");
        assert!(!offers_paste(false, true, false));
    }

    #[test]
    fn copied_files_win_and_the_image_is_not_read() {
        let files = clipboard_files(vec!["/tmp/report.pdf".into()], || panic!("the image isn't read"));
        assert_eq!((files[0].name.as_str(), files[0].mime.as_str()), ("report.pdf", "application/pdf"));
    }

    #[test]
    fn an_image_alone_is_an_in_memory_file_named_like_a_browsers() {
        let files = clipboard_files(Vec::new(), || Some(("image/png", vec![1, 2])));
        assert_eq!((files[0].name.as_str(), files[0].mime.as_str(), files[0].size), ("image.png", "image/png", Some(2)));
        assert!(files[0].path.is_none());
        assert!(clipboard_files(Vec::new(), || None).is_empty());
    }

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

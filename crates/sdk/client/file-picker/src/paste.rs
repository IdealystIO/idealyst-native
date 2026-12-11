//! [`pasted_files`] — the images and files a paste into a text field
//! carried, as [`PickedFile`]s.
//!
//! `text_input` / `text_area` (and idea-ui's `TextInput` / `Textarea`) take
//! an `on_paste` handler that receives a [`PasteEvent`]. Its files are the
//! framework's neutral `DroppedFile`s; this turns each into the same lazy
//! [`PickedFile`] handle a picker or a [`FileDropZone`](crate::FileDropZone)
//! yields, so one upload path serves picking, dropping and pasting.
//!
//! ```no_run
//! # use file_picker::{pasted_files, PickedFile};
//! # use runtime_core::PasteEvent;
//! let on_paste = |e: &PasteEvent| {
//!     for f in pasted_files(e) {
//!         let _ = f.name(); // stream `f` to your uploader
//!     }
//!     // Keep a copied file's name out of the message box.
//!     e.skip_text();
//! };
//! # let _ = on_paste;
//! // ui! { text_area(value = draft, on_change = set_draft, on_paste = on_paste) }
//! ```
//!
//! A pasted item with no file behind it (a screenshot on the macOS, iOS or
//! Android clipboard) arrives as bytes; it becomes an in-memory
//! `PickedFile` with no [`path`](PickedFile::path), read through
//! [`open`](PickedFile::open) like a web file.

use runtime_core::PasteEvent;
use runtime_shared::FileBytes;

use crate::{GivenFile, PickedFile};

/// The files `event` carried, as [`PickedFile`]s, in clipboard order. A
/// file this platform can't open is left out.
pub fn pasted_files(event: &PasteEvent) -> Vec<PickedFile> {
    event
        .files
        .iter()
        .filter_map(|f| {
            if let Some(bytes) = f.source.as_ref().and_then(|s| s.downcast_ref::<FileBytes>()) {
                return Some(PickedFile::given(GivenFile {
                    name: f.name.clone(),
                    mime: f.mime.clone(),
                    bytes: bytes.0.clone(),
                }));
            }
            crate::imp::picked_from_dropped(f).map(PickedFile::from_inner)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use runtime_shared::DroppedFile;
    use std::rc::Rc;
    use std::sync::Arc;

    fn block_on<F: std::future::Future>(f: F) -> F::Output {
        let mut f = std::pin::pin!(f);
        match f.as_mut().poll(&mut std::task::Context::from_waker(std::task::Waker::noop())) {
            std::task::Poll::Ready(v) => v,
            std::task::Poll::Pending => panic!("an in-memory read finishes at once"),
        }
    }

    #[test]
    fn pasted_bytes_become_an_in_memory_picked_file() {
        let ev = PasteEvent::new(
            vec![DroppedFile {
                name: "Pasted image.png".into(),
                mime: "image/png".into(),
                size: Some(3),
                path: None,
                source: Some(Rc::new(FileBytes(Arc::new(vec![1, 2, 3])))),
            }],
            false,
        );
        let files = pasted_files(&ev);
        assert_eq!(files.len(), 1);
        assert_eq!((files[0].name(), files[0].mime(), files[0].size()), ("Pasted image.png", "image/png", Some(3)));
        assert!(files[0].path().is_none());
        assert_eq!(block_on(files[0].read_all()).unwrap(), vec![1, 2, 3]);
    }

    #[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows"))]
    #[test]
    fn a_pasted_file_url_is_the_same_picked_file_a_drop_gives() {
        let path = std::env::temp_dir().join("file_picker_pasted_files_test.txt");
        std::fs::write(&path, b"hello").unwrap();
        let ev = PasteEvent::new(
            vec![DroppedFile {
                name: "file_picker_pasted_files_test.txt".into(),
                mime: "text/plain".into(),
                size: Some(5),
                path: Some(path.clone()),
                source: None,
            }],
            true,
        );
        let files = pasted_files(&ev);
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].path(), Some(path.as_path()));
        let _ = std::fs::remove_file(&path);
    }
}

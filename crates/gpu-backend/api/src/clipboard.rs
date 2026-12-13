//! The system clipboard, as the render side's text fields reach it.
//!
//! A text field's copy, cut and paste shortcuts read and write plain text
//! here. The window shell owns the platform clipboard, so it hands the
//! render side an implementation (`render_wgpu::Host::set_clipboard`);
//! a render backend with none installed keeps its own in-process
//! clipboard, so copy and paste still work within the app.

/// Plain-text clipboard access. Synchronous: a key press reads the
/// clipboard while it is handled, so a paste lands before the next key.
pub trait Clipboard {
    /// The clipboard's text, or `None` when it holds none (empty, an
    /// image, or the platform refused the read).
    fn read_text(&self) -> Option<String>;

    /// Replace the clipboard's contents with `text`. A platform failure
    /// is dropped: the copy simply doesn't happen, as when a browser
    /// denies it.
    fn write_text(&self, text: &str);

    /// Whether the clipboard holds text, without reading it: a touch edit
    /// menu asks this to decide whether to offer Paste, and on iOS a read
    /// shows the "pasted from" banner, on Android 12+ a toast. The
    /// default reads, for a clipboard where reading costs nothing.
    fn has_text(&self) -> bool {
        self.read_text().is_some_and(|t| !t.is_empty())
    }

    /// The images and files on the clipboard, for a field's `on_paste`
    /// (`runtime_shared::paste`): a copied file as its path, a copied
    /// image as its bytes (`FileBytes`). Empty when it holds only text,
    /// or for a clipboard that can carry nothing else — the default.
    fn read_files(&self) -> Vec<runtime_shared::DroppedFile> {
        Vec::new()
    }
}

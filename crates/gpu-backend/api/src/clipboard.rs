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
}

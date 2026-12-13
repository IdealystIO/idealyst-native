//! The system clipboard a window's text fields copy to and paste from:
//! the framework's `clipboard` SDK (`NSPasteboard` on macOS,
//! `UIPasteboard` on iOS, `ClipboardManager` on Android, `arboard` on
//! Linux and Windows), which a GPU shell hands to the engine at startup
//! (`Host::set_clipboard`). One adapter for every shell, so the OS code
//! stays in the SDK.
//!
//! A field's `on_paste` also reads the clipboard's images and files
//! ([`render_api::Clipboard::read_files`]) through the SDK's
//! `clipboard::files`, the same read every backend on the OS makes. It
//! reads on macOS and iOS; elsewhere it hands over no files.

use std::future::Future;
use std::task::{Context, Poll, Waker};

/// The OS clipboard, through the `clipboard` SDK.
pub struct SystemClipboard;

impl render_api::Clipboard for SystemClipboard {
    fn read_text(&self) -> Option<String> {
        match ready(clipboard::text()) {
            Some(Ok(text)) => text,
            Some(Err(e)) => {
                log::warn!("clipboard read failed: {e}");
                None
            }
            None => None,
        }
    }

    fn write_text(&self, text: &str) {
        if let Some(Err(e)) = ready(clipboard::set_text(text)) {
            log::warn!("clipboard write failed: {e}");
        }
    }

    fn read_files(&self) -> Vec<runtime_shared::DroppedFile> {
        clipboard::files()
    }

    fn has_text(&self) -> bool {
        clipboard::has_text()
    }
}

/// A future's output if it is ready at its first poll. The SDK's API is
/// async for the web's sake; its native backends do their work inside
/// the first poll, so a key press can read the clipboard while it is
/// handled. `None` for a future that would wait.
fn ready<F: Future>(future: F) -> Option<F::Output> {
    let mut future = std::pin::pin!(future);
    match future.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(output) => Some(output),
        Poll::Pending => None,
    }
}

#[cfg(test)]
mod tests {
    use super::ready;

    // The system clipboard itself is not touched here: a test run would
    // overwrite whatever the person running it had copied. Which pasted
    // flavour wins is the clipboard SDK's (`clipboard::files`), tested there.

    #[test]
    fn ready_takes_a_future_that_finishes_at_once() {
        assert_eq!(ready(async { 7 }), Some(7));
    }

    #[test]
    fn ready_gives_up_on_a_future_that_waits() {
        assert_eq!(ready(std::future::pending::<u8>()), None);
    }
}

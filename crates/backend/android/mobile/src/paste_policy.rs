//! `on_paste` on Android: what a paste's clip items become. The JNI half
//! (`RustEditText.pasteFiles` reading the clip, `nativePaste` in
//! `imp/jni_exports.rs`) hands each non-text item over as its display
//! name, MIME type and bytes; this turns them into the `DroppedFile`s
//! `on_paste` receives. Un-gated like `soft_keyboard_policy` so its tests
//! run on the host.

use runtime_shared::DroppedFile;

/// One non-text clip item as `RustEditText` reads it: the provider's
/// `DISPLAY_NAME` (when it has one), the resolver's MIME type, its bytes.
pub(crate) struct ClipItem {
    pub(crate) name: Option<String>,
    pub(crate) mime: String,
    pub(crate) bytes: Vec<u8>,
}

/// The `DroppedFile`s for `items`, in clip order, each held in memory
/// (`FileBytes`: a content URI's read permission lasts only while the clip
/// does, so the bytes are read at paste time). An item without a name is
/// named as a browser names a pasted image (`image.png`).
pub(crate) fn pasted_files(items: Vec<ClipItem>) -> Vec<DroppedFile> {
    items
        .into_iter()
        .map(|item| {
            let mut file = runtime_shared::paste::image_file(&item.mime, item.bytes);
            if let Some(name) = item.name.filter(|n| !n.is_empty()) {
                file.name = name;
            }
            file
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_screenshot_without_a_name_is_named_like_a_browsers() {
        let files = pasted_files(vec![ClipItem { name: None, mime: "image/png".into(), bytes: vec![1, 2, 3] }]);
        assert_eq!((files[0].name.as_str(), files[0].mime.as_str(), files[0].size), ("image.png", "image/png", Some(3)));
        let bytes = files[0].source.as_ref().and_then(|s| s.downcast_ref::<runtime_shared::FileBytes>()).map(|b| b.0.to_vec());
        assert_eq!(bytes, Some(vec![1, 2, 3]));
        assert!(files[0].path.is_none());
    }

    #[test]
    fn a_named_item_keeps_its_name_and_order() {
        let files = pasted_files(vec![
            ClipItem { name: Some("Report.pdf".into()), mime: "application/pdf".into(), bytes: vec![0] },
            ClipItem { name: Some(String::new()), mime: "image/jpeg".into(), bytes: vec![0] },
        ]);
        let names: Vec<&str> = files.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["Report.pdf", "image.jpg"]);
    }
}

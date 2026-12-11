//! Which of a macOS pasteboard's flavours a paste hands over as files,
//! kept apart from the Obj-C (`apple::mac_files`) so the policy is tested
//! on every host.

use runtime_shared::DroppedFile;

/// The pasteboard reads [`pasted_items`] needs (macOS's `NSPasteboard`
/// in the app, a fake in tests).
pub(crate) trait Pasteboard {
    /// The copied files' paths (`public.file-url` items that are file
    /// URLs; a copied web link is not a file).
    fn file_paths(&self) -> Vec<std::path::PathBuf>;
    /// The bytes of the first item's `uti` flavour.
    fn data(&self, uti: &str) -> Option<Vec<u8>>;
    /// `tiff` re-encoded as PNG, `None` when it can't be decoded.
    fn tiff_to_png(&self, tiff: &[u8]) -> Option<Vec<u8>>;
}

/// The pasteboard's images and files ([`runtime_shared::paste::clipboard_files`]:
/// copied files win), the image being `public.png`, else `public.tiff`
/// re-encoded as PNG (a copy from Preview or an older app is often TIFF
/// only), kept as TIFF when it can't be converted.
pub(crate) fn pasted_items(pb: &dyn Pasteboard) -> Vec<DroppedFile> {
    runtime_shared::paste::clipboard_files(pb.file_paths(), || {
        if let Some(png) = pb.data("public.png") {
            return Some(("image/png", png));
        }
        let tiff = pb.data("public.tiff")?;
        Some(match pb.tiff_to_png(&tiff) {
            Some(png) => ("image/png", png),
            None => ("image/tiff", tiff),
        })
    })
}

#[cfg(test)]
mod tests {
    use super::{pasted_items, Pasteboard};

    /// A pasteboard holding `paths`, and `flavours` (UTI → bytes).
    struct Fake {
        paths: Vec<std::path::PathBuf>,
        flavours: Vec<(&'static str, Vec<u8>)>,
        converts: bool,
    }

    impl Pasteboard for Fake {
        fn file_paths(&self) -> Vec<std::path::PathBuf> {
            self.paths.clone()
        }
        fn data(&self, uti: &str) -> Option<Vec<u8>> {
            self.flavours.iter().find(|(u, _)| *u == uti).map(|(_, b)| b.clone())
        }
        fn tiff_to_png(&self, tiff: &[u8]) -> Option<Vec<u8>> {
            self.converts.then(|| [b"png:".as_slice(), tiff].concat())
        }
    }

    fn bytes(f: &runtime_shared::DroppedFile) -> Option<Vec<u8>> {
        f.source.as_ref()?.downcast_ref::<runtime_shared::FileBytes>().map(|b| b.0.as_ref().clone())
    }

    #[test]
    fn copied_files_win_over_their_icon_image() {
        let pb = Fake {
            paths: vec!["/tmp/report.pdf".into()],
            flavours: vec![("public.tiff", vec![1]), ("public.png", vec![2])],
            converts: true,
        };
        let items = pasted_items(&pb);
        assert_eq!(items.len(), 1);
        assert_eq!((items[0].name.as_str(), items[0].mime.as_str()), ("report.pdf", "application/pdf"));
        assert_eq!(items[0].path.as_deref(), Some(std::path::Path::new("/tmp/report.pdf")));
    }

    #[test]
    fn a_screenshot_is_png_bytes() {
        let pb = Fake { paths: vec![], flavours: vec![("public.tiff", vec![1]), ("public.png", vec![2])], converts: true };
        let items = pasted_items(&pb);
        assert_eq!((items[0].name.as_str(), items[0].mime.as_str()), ("image.png", "image/png"));
        assert_eq!(bytes(&items[0]), Some(vec![2]));
        assert!(items[0].path.is_none());
    }

    #[test]
    fn a_tiff_only_image_is_converted_or_kept() {
        let pb = Fake { paths: vec![], flavours: vec![("public.tiff", vec![9])], converts: true };
        assert_eq!(bytes(&pasted_items(&pb)[0]), Some(b"png:\x09".to_vec()));
        let pb = Fake { paths: vec![], flavours: vec![("public.tiff", vec![9])], converts: false };
        let items = pasted_items(&pb);
        assert_eq!((items[0].mime.as_str(), bytes(&items[0])), ("image/tiff", Some(vec![9])));
    }

    #[test]
    fn plain_text_has_no_items() {
        let pb = Fake { paths: vec![], flavours: vec![("public.utf8-plain-text", b"hi".to_vec())], converts: true };
        assert!(pasted_items(&pb).is_empty());
    }
}

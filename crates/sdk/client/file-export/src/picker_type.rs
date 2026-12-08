//! The file-type filter the web save offers in `showSaveFilePicker({ types })`.
//!
//! Without `types`, the Windows save dialog Chromium opens has only "All
//! files (*.*)", so it saves the name box literally: a `report.csv` the user
//! accepts or retypes can land on disk with no extension. One filter built
//! from the request's MIME type and the suggested name's extension makes the
//! dialog select that type and append its extension.
//!
//! The rules here mirror what Chromium accepts in an `accept` entry, because
//! an entry it rejects fails the whole call with a `TypeError`. A request this
//! can't describe safely gets no filter (`None`), which is the old behavior.

/// One `types` entry: `{ description, accept: { [mime]: [extension] } }`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PickerType {
    /// The filter's label in the dialog: the extension in capitals (`"CSV"`).
    pub description: String,
    /// The `accept` key: a bare `type/subtype`, lowercased, without
    /// parameters.
    pub mime: String,
    /// The `accept` value: the extension with its leading dot (`".csv"`).
    pub extension: String,
}

/// The MIME type used when the request's is missing or malformed: any file
/// type is valid under it, so the extension is still enforced.
const FALLBACK_MIME: &str = "application/octet-stream";

/// Chromium's limit on an `accept` extension, counting the leading dot
/// (`kMaxExtensionLength` in its file_system_access validation).
const MAX_EXTENSION_LEN: usize = 16;

/// The filter for saving `suggested_name` as `mime`, or `None` when the name
/// has no usable extension.
pub(crate) fn picker_type(suggested_name: &str, mime: &str) -> Option<PickerType> {
    let extension = extension_of(suggested_name)?;
    let mime = essence(mime).unwrap_or_else(|| FALLBACK_MIME.to_string());
    Some(PickerType {
        description: extension.to_ascii_uppercase(),
        mime,
        extension: format!(".{extension}"),
    })
}

/// The suggested name's last extension, without the dot, lowercased; `None`
/// when there is none or Chromium would reject it (it allows ASCII letters,
/// digits and `+`, at most 15 of them after the dot).
fn extension_of(name: &str) -> Option<String> {
    // A path-looking name still names its file last.
    let file = name.rsplit(['/', '\\']).next().unwrap_or(name);
    let (stem, ext) = file.rsplit_once('.')?;
    // ".bashrc" is a hidden file's whole name, not an extension.
    if stem.is_empty() || ext.is_empty() || ext.len() + 1 > MAX_EXTENSION_LEN {
        return None;
    }
    if !ext.chars().all(|c| c.is_ascii_alphanumeric() || c == '+') {
        return None;
    }
    Some(ext.to_ascii_lowercase())
}

/// `type/subtype` of a MIME type, lowercased with parameters dropped
/// (`"Text/CSV; charset=utf-8"` → `"text/csv"`); `None` unless both halves
/// are non-empty HTTP tokens, which is what Chromium parses.
fn essence(mime: &str) -> Option<String> {
    let bare = mime.split(';').next()?.trim();
    let (ty, sub) = bare.split_once('/')?;
    if !is_token(ty) || !is_token(sub) {
        return None;
    }
    Some(bare.to_ascii_lowercase())
}

/// An RFC 9110 `token`: one or more visible ASCII characters, none of them a
/// delimiter.
fn is_token(s: &str) -> bool {
    !s.is_empty()
        && s.bytes().all(|b| {
            b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ty(description: &str, mime: &str, extension: &str) -> Option<PickerType> {
        Some(PickerType {
            description: description.into(),
            mime: mime.into(),
            extension: extension.into(),
        })
    }

    /// #778: a CSV saved from Edge on Windows lost its `.csv`, because the
    /// picker was given no `types` and the dialog had only "All files".
    #[test]
    fn regression_windows_edge_csv_save_drops_extension() {
        assert_eq!(
            picker_type("accounting-2026-11-01-to-2026-11-15.csv", "text/csv"),
            ty("CSV", "text/csv", ".csv")
        );
        assert_eq!(
            picker_type("EPIW4103-17.csv", "text/csv"),
            ty("CSV", "text/csv", ".csv")
        );
    }

    #[test]
    fn every_common_export_type_gets_its_filter() {
        for (name, mime, desc, ext) in [
            ("clip.mp4", "video/mp4", "MP4", ".mp4"),
            ("report.pdf", "application/pdf", "PDF", ".pdf"),
            ("photo.png", "image/png", "PNG", ".png"),
            ("notes.txt", "text/plain", "TXT", ".txt"),
            ("data.json", "application/json", "JSON", ".json"),
            (
                "sheet.xlsx",
                "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
                "XLSX",
                ".xlsx",
            ),
            ("icon.svg", "image/svg+xml", "SVG", ".svg"),
            ("a.c++", "text/x-c", "C++", ".c++"),
        ] {
            assert_eq!(picker_type(name, mime), ty(desc, mime, ext), "{name}");
        }
    }

    #[test]
    fn mime_parameters_and_case_are_normalized() {
        assert_eq!(
            picker_type("a.CSV", "Text/CSV; charset=utf-8"),
            ty("CSV", "text/csv", ".csv")
        );
    }

    #[test]
    fn a_missing_or_malformed_mime_still_enforces_the_extension() {
        for mime in ["", "csv", "text/", "/csv", "text/c sv", "text/csv/x", "tëxt/csv"] {
            assert_eq!(
                picker_type("a.csv", mime),
                ty("CSV", FALLBACK_MIME, ".csv"),
                "{mime:?}"
            );
        }
    }

    #[test]
    fn a_name_without_a_usable_extension_gets_no_filter() {
        for name in [
            "",
            "report",
            "report.",
            ".bashrc",
            "dir.v2/report",
            "a.c sv",
            "a.é",
            "a.abcdefghijklmnop", // 16 characters: over Chromium's limit with the dot
        ] {
            assert_eq!(picker_type(name, "text/csv"), None, "{name:?}");
        }
    }

    #[test]
    fn the_last_extension_counts() {
        assert_eq!(
            picker_type("backup.tar.gz", "application/gzip"),
            ty("GZ", "application/gzip", ".gz")
        );
        assert_eq!(
            picker_type("a.abcdefghijklmno", "text/plain"),
            ty("ABCDEFGHIJKLMNO", "text/plain", ".abcdefghijklmno")
        );
    }
}

//! A project's images: the files under `<project>/assets/`, referenced from
//! a model as `/assets/<name>` (an `Image`'s or the `image` primitive's
//! `src`). The web build stages the same folder at the same URLs, so a path
//! that draws in the preview draws in the built app too.
//!
//! The import rules live here, once, for every way a file gets in: the live
//! studio's upload route (`POST /assets`) today, `design_asset import` later.
//! - **Images only.** The format is sniffed from the bytes, never taken from
//!   the name: png, jpg, webp, gif, svg, avif and ico ([`Format`]).
//! - **At most [`MAX_BYTES`]** per file.
//! - **Flat, clean names.** A name is lowercased, every character outside
//!   `a-z 0-9 . _ -` becomes `-` (so `/` and `\` can't name a directory), and
//!   leading dots go (no hidden files, no `..`). Its extension is the sniffed
//!   format's: a `.png` that holds a JPEG is stored as `.jpg`.
//! - **Never overwrite.** A name already holding the same bytes returns that
//!   file; a different file gets a `-2`, `-3`… suffix. The write goes to a
//!   temporary file beside the target and is linked in only if the name is
//!   still free, so two uploads racing for one name both land.
//! - **Only under `assets/`.** The folder must resolve inside the project:
//!   an `assets` symlink pointing elsewhere refuses the import, and a name
//!   taken by a symlink is skipped, never written through.

use std::io::Read as _;
use std::path::{Component, Path, PathBuf};

use serde_json::{json, Value as Json};

/// The project folder images live in.
pub const DIR: &str = "assets";
/// How a model names a file in [`DIR`]: `/assets/<name>`.
pub const URL_PREFIX: &str = "/assets/";
/// The largest image an import accepts: 20 MiB.
pub const MAX_BYTES: usize = 20 * 1024 * 1024;

/// How many suffixed names an import tries before giving up.
const MAX_SUFFIX: usize = 1000;
/// The longest stored name, before its extension.
const MAX_STEM: usize = 100;
/// How deep a listing looks under `assets/`, and how many files it reports.
const MAX_LIST_DEPTH: usize = 4;
const MAX_LISTED: usize = 1000;
/// How much of an SVG is read to tell it is one and find its size.
const SVG_HEAD: usize = 64 * 1024;

/// An image format an import accepts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Png,
    Jpeg,
    Webp,
    Gif,
    Svg,
    Avif,
    Ico,
}

impl Format {
    /// The name reported in `format`, and the stored extension.
    pub fn ext(self) -> &'static str {
        match self {
            Format::Png => "png",
            Format::Jpeg => "jpg",
            Format::Webp => "webp",
            Format::Gif => "gif",
            Format::Svg => "svg",
            Format::Avif => "avif",
            Format::Ico => "ico",
        }
    }

    /// The extensions a name may already carry for this format.
    fn accepts(self, ext: &str) -> bool {
        ext == self.ext() || (self == Format::Jpeg && ext == "jpeg")
    }

    pub fn mime(self) -> &'static str {
        match self {
            Format::Png => "image/png",
            Format::Jpeg => "image/jpeg",
            Format::Webp => "image/webp",
            Format::Gif => "image/gif",
            Format::Svg => "image/svg+xml",
            Format::Avif => "image/avif",
            Format::Ico => "image/x-icon",
        }
    }

    const ALL: [Format; 7] = [Format::Png, Format::Jpeg, Format::Webp, Format::Gif, Format::Svg, Format::Avif, Format::Ico];

    /// The format a file extension names, for serving files the import
    /// didn't write (a person copied them in).
    pub fn from_ext(ext: &str) -> Option<Format> {
        let ext = ext.to_ascii_lowercase();
        Format::ALL.into_iter().find(|f| f.accepts(&ext))
    }
}

/// The format of `bytes`, from their content, or `None` for anything that
/// isn't an image this module accepts.
pub fn sniff(bytes: &[u8]) -> Option<Format> {
    use imagesize::{Compression, ImageType};
    match imagesize::image_type(bytes) {
        Ok(ImageType::Png) => Some(Format::Png),
        Ok(ImageType::Jpeg) => Some(Format::Jpeg),
        Ok(ImageType::Webp) => Some(Format::Webp),
        Ok(ImageType::Gif) => Some(Format::Gif),
        Ok(ImageType::Ico) => Some(Format::Ico),
        Ok(ImageType::Heif(Compression::Av1)) => Some(Format::Avif),
        _ => is_svg(bytes).then_some(Format::Svg),
    }
}

/// Whether `bytes` start as an SVG document: optional BOM and whitespace,
/// then any XML declaration, comments and doctype, then an `<svg` element.
fn is_svg(bytes: &[u8]) -> bool {
    let head = &bytes[..bytes.len().min(SVG_HEAD)];
    let Ok(text) = std::str::from_utf8(head).or_else(|e| std::str::from_utf8(&head[..e.valid_up_to()])) else { return false };
    let mut rest = text.trim_start_matches('\u{feff}').trim_start();
    loop {
        if let Some(after) = rest.strip_prefix("<?") {
            let Some(end) = after.find("?>") else { return false };
            rest = after[end + 2..].trim_start();
        } else if let Some(after) = rest.strip_prefix("<!--") {
            let Some(end) = after.find("-->") else { return false };
            rest = after[end + 3..].trim_start();
        } else if let Some(after) = rest.strip_prefix("<!") {
            let Some(end) = after.find('>') else { return false };
            rest = after[end + 1..].trim_start();
        } else {
            return rest.strip_prefix("<svg").is_some_and(|after| after.starts_with(|c: char| c.is_whitespace() || c == '>' || c == '/'));
        }
    }
}

/// An SVG's size: its root's `width` and `height` in plain numbers or `px`,
/// else its `viewBox`'s.
fn svg_size(bytes: &[u8]) -> Option<(u32, u32)> {
    let head = &bytes[..bytes.len().min(SVG_HEAD)];
    let text = String::from_utf8_lossy(head);
    let start = text.find("<svg")?;
    let tag = &text[start..start + text[start..].find('>')?];
    let attr = |name: &str| -> Option<&str> {
        let mut from = 0;
        while let Some(at) = tag[from..].find(name) {
            let at = from + at;
            let before = tag[..at].chars().last();
            let after = tag[at + name.len()..].trim_start();
            if before.is_some_and(char::is_whitespace) {
                if let Some(value) = after.strip_prefix('=') {
                    let value = value.trim_start();
                    let quote = value.chars().next().filter(|q| *q == '"' || *q == '\'')?;
                    let value = &value[1..];
                    return Some(&value[..value.find(quote)?]);
                }
            }
            from = at + name.len();
        }
        None
    };
    let length = |v: &str| v.trim().trim_end_matches("px").trim().parse::<f64>().ok().filter(|n| n.is_finite() && *n > 0.0);
    if let (Some(w), Some(h)) = (attr("width").and_then(length), attr("height").and_then(length)) {
        return Some((w.round() as u32, h.round() as u32));
    }
    let view: Vec<f64> = attr("viewBox")?.split(|c: char| c.is_whitespace() || c == ',').filter(|s| !s.is_empty()).filter_map(|s| s.parse().ok()).collect();
    match view[..] {
        [_, _, w, h] if w > 0.0 && h > 0.0 => Some((w.round() as u32, h.round() as u32)),
        _ => None,
    }
}

/// The pixel size of an image in `bytes` of `format`, when its header says.
pub fn size(bytes: &[u8], format: Format) -> Option<(u32, u32)> {
    if format == Format::Svg {
        return svg_size(bytes);
    }
    imagesize::blob_size(bytes).ok().map(|s| (s.width as u32, s.height as u32))
}

/// Why an import was refused.
#[derive(Debug)]
pub enum ImportError {
    /// The bytes aren't an image of an accepted format.
    NotImage,
    /// Over [`MAX_BYTES`].
    TooLarge,
    /// The name has nothing usable once cleaned, or every suffix is taken.
    BadName(String),
    /// `assets/` resolves outside the project.
    Escapes,
    Io(std::io::Error),
}

impl ImportError {
    /// The HTTP status the upload route answers with.
    pub fn status(&self) -> u16 {
        match self {
            ImportError::NotImage => 415,
            ImportError::TooLarge => 413,
            ImportError::BadName(_) => 400,
            ImportError::Escapes => 403,
            ImportError::Io(_) => 500,
        }
    }
}

impl std::fmt::Display for ImportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ImportError::NotImage => write!(f, "not an image: png, jpg, webp, gif, svg, avif or ico, told by the file's content"),
            ImportError::TooLarge => write!(f, "too large: images are at most {} MiB", MAX_BYTES / (1024 * 1024)),
            ImportError::BadName(why) => write!(f, "{why}"),
            ImportError::Escapes => write!(f, "the project's {DIR}/ folder resolves outside the project"),
            ImportError::Io(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for ImportError {}

impl From<std::io::Error> for ImportError {
    fn from(e: std::io::Error) -> Self {
        ImportError::Io(e)
    }
}

/// `name` as stored for an image of `format`: lowercased, flat, with the
/// format's extension. `None` when nothing usable is left.
pub fn clean_name(name: &str, format: Format) -> Option<String> {
    let mut cleaned = String::with_capacity(name.len());
    for c in name.trim().chars().flat_map(char::to_lowercase) {
        let c = if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') { c } else { '-' };
        if c == '-' && cleaned.ends_with('-') {
            continue;
        }
        cleaned.push(c);
    }
    let cleaned = cleaned.trim_start_matches(['.', '-']);
    let (stem, ext) = match cleaned.rsplit_once('.') {
        Some((stem, ext)) if format.accepts(ext) => (stem, Some(ext)),
        // Another image format's extension is replaced, anything else kept
        // as part of the name.
        Some((stem, ext)) if Format::from_ext(ext).is_some() => (stem, None),
        _ => (cleaned, None),
    };
    let stem = stem.trim_end_matches(['.', '-']);
    let stem: String = stem.chars().take(MAX_STEM).collect();
    let stem = stem.trim_end_matches(['.', '-']);
    if stem.is_empty() {
        return None;
    }
    Some(format!("{stem}.{}", ext.unwrap_or(format.ext())))
}

/// One stored image, as an import and a listing report it.
#[derive(Clone, Debug, PartialEq)]
pub struct Asset {
    /// `/assets/<name>`, what a model's `src` takes.
    pub path: String,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub bytes: u64,
    pub format: Format,
}

impl Asset {
    fn describe(path: String, bytes: &[u8], format: Format) -> Asset {
        let size = size(bytes, format);
        Asset { path, width: size.map(|s| s.0), height: size.map(|s| s.1), bytes: bytes.len() as u64, format }
    }

    pub fn to_json(&self) -> Json {
        json!({"path": self.path, "width": self.width, "height": self.height, "bytes": self.bytes, "format": self.format.ext()})
    }
}

/// The project's `assets/` folder, created if missing, resolved, and
/// checked to lie inside the project.
fn folder(root: &Path) -> Result<PathBuf, ImportError> {
    let root = root.canonicalize()?;
    let dir = root.join(DIR);
    std::fs::create_dir_all(&dir)?;
    let dir = dir.canonicalize()?;
    if !dir.starts_with(&root) {
        return Err(ImportError::Escapes);
    }
    Ok(dir)
}

/// Store `bytes`, named after `name`, in the project at `root`, by the
/// rules above.
pub fn store(root: &Path, name: &str, bytes: &[u8]) -> Result<Asset, ImportError> {
    if bytes.len() > MAX_BYTES {
        return Err(ImportError::TooLarge);
    }
    let format = sniff(bytes).ok_or(ImportError::NotImage)?;
    let name = clean_name(name, format).ok_or_else(|| ImportError::BadName(format!("no usable file name in {name:?}")))?;
    let dir = folder(root)?;
    let (stem, ext) = name.rsplit_once('.').expect("a cleaned name has an extension");
    for n in 1..=MAX_SUFFIX {
        let candidate = if n == 1 { name.clone() } else { format!("{stem}-{n}.{ext}") };
        let target = dir.join(&candidate);
        match std::fs::symlink_metadata(&target) {
            Ok(meta) => {
                // A name already holding these bytes is the same image.
                if meta.is_file() && meta.len() == bytes.len() as u64 && std::fs::read(&target)? == bytes {
                    return Ok(Asset::describe(format!("{URL_PREFIX}{candidate}"), bytes, format));
                }
                continue;
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        let mut temp = tempfile::Builder::new().prefix(".upload-").tempfile_in(&dir)?;
        std::io::Write::write_all(&mut temp, bytes)?;
        match temp.persist_noclobber(&target) {
            Ok(_) => return Ok(Asset::describe(format!("{URL_PREFIX}{candidate}"), bytes, format)),
            // Taken meanwhile (another upload): look again, same or next name.
            Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => {
                if std::fs::read(&target).is_ok_and(|b| b == bytes) {
                    return Ok(Asset::describe(format!("{URL_PREFIX}{candidate}"), bytes, format));
                }
                continue;
            }
            Err(e) => return Err(e.error.into()),
        }
    }
    Err(ImportError::BadName(format!("every name from {name} to {stem}-{MAX_SUFFIX}.{ext} is taken")))
}

/// The file a request for `/assets/<rest>` names: under the project's
/// `assets/` once resolved (no `..`, no symlink out), and a regular file.
pub fn resolve(root: &Path, rest: &str) -> Option<PathBuf> {
    let relative = Path::new(rest);
    if rest.is_empty() || !relative.components().all(|c| matches!(c, Component::Normal(_))) {
        return None;
    }
    let root = root.canonicalize().ok()?;
    let dir = root.join(DIR).canonicalize().ok()?;
    if !dir.starts_with(&root) {
        return None;
    }
    let file = dir.join(relative).canonicalize().ok()?;
    (file.starts_with(&dir) && file.is_file()).then_some(file)
}

/// Read the start of `file`: enough to sniff it and, for an SVG, size it.
fn head(file: &Path) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    std::fs::File::open(file).ok()?.take(SVG_HEAD as u64).read_to_end(&mut bytes).ok()?;
    Some(bytes)
}

/// The format of the image in `file`, from its first bytes.
pub fn sniff_file(file: &Path) -> Option<Format> {
    sniff(&head(file)?)
}

/// Every image under the project's `assets/`, by path (hidden files and
/// files that aren't images skipped), each with `modified` (its file's
/// modification time in milliseconds since the Unix epoch, absent when the
/// system won't say) and the model nodes in `designs` (relative path, file)
/// whose props name it.
pub fn list(root: &Path, designs: &[(String, PathBuf)]) -> Vec<Json> {
    let mut found = Vec::new();
    let files = files(root);
    if files.is_empty() {
        return found;
    }
    let mut references = std::collections::BTreeMap::<String, Vec<Json>>::new();
    for (relative, file) in designs {
        let Ok(text) = std::fs::read_to_string(file) else { continue };
        let Ok(value) = serde_json::from_str::<Json>(&text) else { continue };
        uses(&value, None, &mut |path, node| {
            references.entry(path.to_owned()).or_default().push(json!({"file": relative, "node": node}));
        });
    }
    for (relative, file) in files {
        let Some(head) = head(&file) else { continue };
        let Some(format) = sniff(&head) else { continue };
        let size = match format {
            Format::Svg => svg_size(&head),
            _ => imagesize::size(&file).ok().map(|s| (s.width as u32, s.height as u32)),
        };
        let meta = std::fs::metadata(&file).ok();
        let bytes = meta.as_ref().map_or(0, |m| m.len());
        let modified = meta.and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok());
        let path = format!("{URL_PREFIX}{relative}");
        let asset = Asset { path: path.clone(), width: size.map(|s| s.0), height: size.map(|s| s.1), bytes, format };
        let mut entry = asset.to_json();
        if let Some(modified) = modified {
            entry["modified"] = json!(modified.as_millis() as u64);
        }
        entry["references"] = Json::Array(references.remove(&path).unwrap_or_default());
        found.push(entry);
    }
    found
}

/// The files under the project's `assets/` (hidden names, symlinks that
/// leave the folder, and an `assets` that resolves outside the project
/// skipped), as (`/`-joined path relative to `assets/`, file), sorted.
pub fn files(root: &Path) -> Vec<(String, PathBuf)> {
    let mut found = Vec::new();
    let (Ok(root), Some(dir)) = (root.canonicalize(), root.join(DIR).canonicalize().ok()) else { return found };
    if dir.starts_with(&root) {
        walk(&dir, &dir, 0, &mut found);
    }
    found
}

/// The files under `dir`, as (`/`-joined path relative to `base`, file),
/// sorted, skipping hidden names and symlinks that leave `base`.
fn walk(base: &Path, dir: &Path, depth: usize, found: &mut Vec<(String, PathBuf)>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut entries: Vec<_> = entries.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        if found.len() >= MAX_LISTED {
            return;
        }
        let name = entry.file_name();
        if name.to_string_lossy().starts_with('.') {
            continue;
        }
        let Ok(path) = entry.path().canonicalize() else { continue };
        if !path.starts_with(base) {
            continue;
        }
        if path.is_dir() {
            if depth < MAX_LIST_DEPTH {
                walk(base, &entry.path(), depth + 1, found);
            }
        } else if path.is_file() {
            let Ok(relative) = entry.path().strip_prefix(base).map(Path::to_owned) else { continue };
            let relative = relative.components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/");
            found.push((relative, path));
        }
    }
}

/// Call `found(path, node)` for each string in `value` that names a file in
/// `assets/`, with the id of the nearest node holding it (`None` outside
/// any node, such as an app's site fields).
fn uses(value: &Json, node: Option<&str>, found: &mut impl FnMut(&str, Option<&str>)) {
    match value {
        Json::String(s) if s.starts_with(URL_PREFIX) => found(s, node),
        Json::Array(items) => items.iter().for_each(|v| uses(v, node, found)),
        Json::Object(map) => {
            let node = map.get("id").and_then(Json::as_str).or(node);
            map.values().for_each(|v| uses(v, node, found));
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 3×2 PNG: the signature, then an IHDR chunk is all the sniffing and
    /// sizing read.
    pub(crate) fn png(width: u32, height: u32) -> Vec<u8> {
        let mut bytes = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        bytes.extend(width.to_be_bytes());
        bytes.extend(height.to_be_bytes());
        bytes.extend([8, 6, 0, 0, 0, 0, 0, 0, 0]);
        bytes
    }

    #[test]
    fn formats_are_told_by_content_not_name() {
        assert_eq!(sniff(&png(3, 2)), Some(Format::Png));
        assert_eq!(sniff(b"\xff\xd8\xff\xe0\0\x10JFIF\0\x01\x01\0\0\x01\0\x01\0\0"), Some(Format::Jpeg));
        assert_eq!(sniff(b"GIF89a\x03\0\x02\0\0\0\0\0\0\0\0\0"), Some(Format::Gif));
        assert_eq!(sniff(b"<?xml version=\"1.0\"?>\n<!-- logo -->\n<svg xmlns=\"http://www.w3.org/2000/svg\"/>"), Some(Format::Svg));
        assert_eq!(sniff(b"hello <svg>"), None, "text that mentions svg");
        assert_eq!(sniff(b"<svgfoo>"), None);
        assert_eq!(sniff(b"plain text"), None);
        assert_eq!(sniff(b""), None);
        assert_eq!(size(&png(3, 2), Format::Png), Some((3, 2)));
        assert_eq!(svg_size(br#"<svg width="64px" height='32' xmlns="x">"#), Some((64, 32)));
        assert_eq!(svg_size(br#"<svg viewBox="0 0 120 80">"#), Some((120, 80)));
        assert_eq!(svg_size(br#"<svg stroke-width="2" viewBox="0,0,10,20">"#), Some((10, 20)), "stroke-width is not width");
    }

    #[test]
    fn names_are_flat_lowercase_and_carry_the_real_extension() {
        assert_eq!(clean_name("Hero Photo.JPG", Format::Jpeg).as_deref(), Some("hero-photo.jpg"));
        assert_eq!(clean_name("photo.jpeg", Format::Jpeg).as_deref(), Some("photo.jpeg"));
        assert_eq!(clean_name("logo.png", Format::Jpeg).as_deref(), Some("logo.jpg"), "a .png holding a JPEG");
        assert_eq!(clean_name("v1.2 final", Format::Png).as_deref(), Some("v1.2-final.png"));
        assert_eq!(clean_name("../../etc/passwd", Format::Png).as_deref(), Some("etc-passwd.png"));
        assert_eq!(clean_name("..\\..\\x.png", Format::Png).as_deref(), Some("x.png"));
        assert_eq!(clean_name(".hidden.png", Format::Png).as_deref(), Some("hidden.png"));
        assert_eq!(clean_name("...", Format::Png), None);
        assert_eq!(clean_name("", Format::Png), None);
    }

    #[test]
    fn store_dedupes_same_bytes_and_suffixes_different_ones() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let first = store(dir.path(), "Hero.png", &png(3, 2))?;
        assert_eq!(first.path, "/assets/hero.png");
        assert_eq!((first.width, first.height, first.format), (Some(3), Some(2), Format::Png));
        assert_eq!(std::fs::read(dir.path().join("assets/hero.png"))?, png(3, 2));
        // The same bytes again: the same file, nothing new written.
        assert_eq!(store(dir.path(), "hero.png", &png(3, 2))?.path, "/assets/hero.png");
        // Different bytes under the taken name: a suffix, the first untouched.
        assert_eq!(store(dir.path(), "hero.png", &png(4, 4))?.path, "/assets/hero-2.png");
        assert_eq!(std::fs::read(dir.path().join("assets/hero.png"))?, png(3, 2));
        let names: Vec<String> = std::fs::read_dir(dir.path().join("assets"))?.map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(names.len(), 2, "no temporary file left behind: {names:?}");
        Ok(())
    }

    #[test]
    fn store_refuses_non_images_and_oversize_files_and_writes_nothing() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        assert!(matches!(store(dir.path(), "notes.png", b"just text"), Err(ImportError::NotImage)));
        let mut big = png(1, 1);
        big.resize(MAX_BYTES + 1, 0);
        assert!(matches!(store(dir.path(), "big.png", &big), Err(ImportError::TooLarge)));
        assert!(!dir.path().join("assets").exists() || std::fs::read_dir(dir.path().join("assets"))?.next().is_none());
        Ok(())
    }

    #[test]
    fn traversal_names_stay_inside_assets() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let stored = store(dir.path(), "../../outside.png", &png(1, 1))?;
        assert_eq!(stored.path, "/assets/outside.png");
        assert!(dir.path().join("assets/outside.png").is_file());
        assert!(!dir.path().join("outside.png").exists() && !dir.path().parent().unwrap().join("outside.png").exists());
        // Serving refuses `..` and absolute paths.
        std::fs::write(dir.path().join("secret.json"), "{}")?;
        assert_eq!(resolve(dir.path(), "../secret.json"), None);
        assert_eq!(resolve(dir.path(), "/etc/hosts"), None);
        assert!(resolve(dir.path(), "outside.png").is_some());
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_out_of_the_project_are_refused() -> anyhow::Result<()> {
        let outside = tempfile::tempdir()?;
        std::fs::write(outside.path().join("secret.png"), png(1, 1))?;
        // assets/ itself pointing elsewhere: no import, no serving.
        let linked = tempfile::tempdir()?;
        std::os::unix::fs::symlink(outside.path(), linked.path().join("assets"))?;
        assert!(matches!(store(linked.path(), "x.png", &png(2, 2)), Err(ImportError::Escapes)));
        assert_eq!(resolve(linked.path(), "secret.png"), None);
        assert!(list(linked.path(), &[]).is_empty());
        // A file symlink inside assets/: not served, not listed, and a name
        // it holds is skipped rather than written through.
        let project = tempfile::tempdir()?;
        std::fs::create_dir(project.path().join("assets"))?;
        std::os::unix::fs::symlink(outside.path().join("secret.png"), project.path().join("assets/hero.png"))?;
        assert_eq!(resolve(project.path(), "hero.png"), None);
        assert!(list(project.path(), &[]).is_empty());
        assert_eq!(store(project.path(), "hero.png", &png(2, 2))?.path, "/assets/hero-2.png");
        assert_eq!(std::fs::read(outside.path().join("secret.png"))?, png(1, 1), "the link's target is untouched");
        Ok(())
    }

    #[test]
    fn list_reports_images_and_the_nodes_that_use_them() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        store(dir.path(), "hero.png", &png(3, 2))?;
        std::fs::write(dir.path().join("assets/readme.txt"), "not an image")?;
        std::fs::write(dir.path().join("assets/.hidden.png"), png(1, 1))?;
        let screen = dir.path().join("home.screen.json");
        std::fs::write(&screen, json!({"tree":{"id":"root","children":[{"id":"photo","props":{"src":{"text":"/assets/hero.png"}}}]}}).to_string())?;
        let mut listed = list(dir.path(), &[("design/home.screen.json".into(), screen)]);
        // The studio lists images newest first by this.
        let modified = listed[0].as_object_mut().and_then(|o| o.remove("modified")).and_then(|m| m.as_u64());
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_millis() as u64;
        assert!(modified.is_some_and(|m| m <= now && now - m < 60_000), "{modified:?}");
        assert_eq!(
            listed,
            vec![json!({"path":"/assets/hero.png","width":3,"height":2,"bytes":png(3, 2).len(),"format":"png",
                "references":[{"file":"design/home.screen.json","node":"photo"}]})]
        );
        Ok(())
    }
}

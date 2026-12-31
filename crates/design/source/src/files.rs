//! File stamps, and the text search that says which crates to read.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Each file's modification time and length, `None` while it isn't there.
pub(crate) type Stamps = BTreeMap<PathBuf, Option<(SystemTime, u64)>>;

pub(crate) fn stamp<'a>(files: impl IntoIterator<Item = &'a PathBuf>) -> Stamps {
    files.into_iter().map(|f| (f.clone(), one(f))).collect()
}

fn one(file: &Path) -> Option<(SystemTime, u64)> {
    let meta = std::fs::metadata(file).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

/// What a crate's text mentions. It may say yes where the code says no (an
/// attribute in a string): that costs a read that finds nothing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Marks {
    /// `#[component…]`.
    pub component: bool,
    /// `#[component(declarative)]`.
    pub declarative: bool,
    /// Types a component's props or sheets may name.
    pub types: bool,
    /// `#[theme(…)]`.
    pub theme: bool,
}

/// The search of one crate, kept by file.
#[derive(Default)]
pub(crate) struct Search {
    pub done: bool,
    files: HashMap<PathBuf, (Option<(SystemTime, u64)>, Marks)>,
}

impl Search {
    /// Look through the `.rs` files beside `root` that changed.
    pub fn update(&mut self, root: &Path) {
        self.done = true;
        let mut found = Vec::new();
        if let Some(dir) = root.parent() {
            walk(dir, &mut found);
        }
        let mut next = HashMap::with_capacity(found.len());
        for file in found {
            let now = one(&file);
            let marks = match self.files.get(&file) {
                Some((seen, marks)) if *seen == now => *marks,
                _ => std::fs::read_to_string(&file).map(|t| marks(&t)).unwrap_or_default(),
            };
            next.insert(file, (now, marks));
        }
        self.files = next;
    }

    pub fn marks(&self) -> Marks {
        self.files.values().fold(Marks::default(), |all, (_, m)| Marks {
            component: all.component || m.component,
            declarative: all.declarative || m.declarative,
            types: all.types || m.types,
            theme: all.theme || m.theme,
        })
    }
}

/// Folders no crate's modules are in.
const SKIPPED: &[&str] = &["target", "node_modules"];

fn walk(dir: &Path, found: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let path = entry.path();
        if path.is_dir() {
            if !name.starts_with('.') && !SKIPPED.contains(&name.as_ref()) {
                walk(&path, found);
            }
        } else if name.ends_with(".rs") {
            found.push(path);
        }
    }
}

fn marks(text: &str) -> Marks {
    let mut out = Marks::default();
    for (at, _) in text.match_indices("component") {
        let line = text[..at].rfind('\n').map_or(0, |i| i + 1);
        // An attribute, not a comment or a path.
        if !text[line..].trim_start().starts_with("#[") {
            continue;
        }
        let rest = &text[at + "component".len()..];
        if rest.starts_with(']') {
            out.component = true;
        } else if let Some(args) = rest.strip_prefix('(') {
            out.component = true;
            out.declarative |= args.split(")]").next().is_some_and(|args| args.contains("declarative"));
        }
    }
    out.theme = text.lines().map(str::trim_start).any(|line| {
        line.strip_prefix("#[").and_then(|l| l.split('(').next()).is_some_and(|path| path.rsplit("::").next() == Some("theme"))
    });
    out.types = text.lines().map(str::trim_start).any(|line| {
        (line.starts_with("#[derive(") && ["PropControl", "IdealystSchema", "Tokens"].iter().any(|d| line.contains(d)))
            || line.starts_with("component_styles!")
            || (line.starts_with("#[") && line.contains("declarative_fn"))
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_crates_text_says_whether_to_read_it() {
        assert_eq!(marks("/// `#[component(declarative)]` is a marker.\nfn f() {}"), Marks::default());
        assert_eq!(marks("#[component]\npub fn A() {}"), Marks { component: true, ..Marks::default() });
        let split = marks("    #[runtime_core::component(\n        declarative,\n    )]\n    pub fn A() {}");
        assert_eq!(split, Marks { component: true, declarative: true, ..Marks::default() });
        assert!(marks("#[derive(Copy, Clone, PropControl)]\nenum E {}").types);
        assert!(marks("    #[runtime_core::theme(name = \"a\", mode = \"b\")]").theme);
        assert_eq!(marks("// #[theme(name)]\n#[themed(x)]"), Marks::default());
    }
}

//! The themes crates ship as design data (`design/tokens.json` and
//! `design/themes/`), for the values of the tokens a library's definitions
//! read (§9.6, D-84).

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use design_manifest::Manifest;
use design_model::v3::{resolve, Library, LibraryTokens, Theme, TokenSet};

use crate::files::{stamp, Stamps};

/// Each crate's theme by directory, with the files it was read from.
#[derive(Default)]
pub(crate) struct Themes(HashMap<PathBuf, (Stamps, LibraryTokens)>);

impl Themes {
    /// The starting values of the theme the crate at `dir` ships; empty for
    /// a crate that ships none. Of several themes, the first by file name.
    pub fn of(&mut self, dir: &Path, manifest: &Manifest) -> LibraryTokens {
        let tokens = dir.join("design/tokens.json");
        let mut files: Vec<PathBuf> = std::fs::read_dir(dir.join("design/themes"))
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e == "json"))
            .collect();
        files.sort();
        let now = stamp(files.iter().chain([&tokens]));
        if let Some((seen, held)) = self.0.get(dir) {
            if *seen == now {
                return held.clone();
            }
        }
        let read = read(&tokens, &files, manifest).unwrap_or_default();
        self.0.insert(dir.to_owned(), (now, read.clone()));
        read
    }
}

fn read(tokens: &Path, themes: &[PathBuf], manifest: &Manifest) -> Option<LibraryTokens> {
    let set = TokenSet::load(&std::fs::read_to_string(tokens).ok()?).ok()?;
    let themes: Vec<Theme> = themes.iter().filter_map(|f| Theme::load(&std::fs::read_to_string(f).ok()?).ok()).collect();
    let mut library = Library::new();
    for theme in &themes {
        library.add(theme.clone(), set.clone());
    }
    let resolved = resolve(&themes.first()?.name, &library, manifest).0?;
    Some(LibraryTokens::of_theme(&resolved))
}

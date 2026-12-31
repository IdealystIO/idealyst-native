//! The kit as the stock vocabulary carries it: its components read from
//! source, declarative ones with their definitions, so a folder with only
//! design files draws `idea_ui::Divider` without a Cargo project
//! (docs/specs/3868-design-primitives.md §9.6).

use std::collections::BTreeSet;
use std::path::Path;

use design_model::vocab::{SourceCatalog, SourceComponent, KIT_CRATES};

/// The kit's components, and those of other crates its definitions place.
/// Only a kit crate can be placed from. With them come the themes of every
/// crate read, which a design may start in or extend. Each file is written from its
/// package's folder: where this was built says nothing to who reads it.
///
/// Panics when something of the kit doesn't read: the release would ship
/// without it.
pub fn kit() -> SourceCatalog {
    let reader = design_source::Reader::new(Path::new(env!("CARGO_MANIFEST_DIR")), design_manifest::generate());
    let read = reader.read();
    assert!(read.problems.is_empty() && read.notes.is_empty(), "{:?} {:?}", read.problems, read.notes);
    let all = &read.catalog;

    let mut todo: Vec<&SourceComponent> = all.components.iter().filter(|c| KIT_CRATES.contains(&c.krate.as_str())).collect();
    let mut kept: BTreeSet<&str> = BTreeSet::new();
    while let Some(c) = todo.pop() {
        if kept.insert(&c.path) {
            let placed = c.definition.iter().flat_map(|d| d.nodes()).filter_map(|n| n.c.as_deref());
            todo.extend(placed.filter_map(|path| all.component(path)));
        }
    }
    let components: Vec<SourceComponent> = all.components.iter().filter(|c| kept.contains(c.path.as_str())).cloned().collect();
    let mut crates: Vec<_> = all.crates.iter().filter(|k| components.iter().any(|c| c.krate == k.name) || all.themes.iter().any(|t| t.krate == k.name)).cloned().collect();
    for krate in &mut crates {
        krate.direct = KIT_CRATES.contains(&krate.name.as_str());
    }
    let functions = all.functions.iter().filter(|f| crates.iter().any(|k| f.path.split("::").next() == Some(&k.name))).cloned().collect();
    let mut out = SourceCatalog { crates, components, functions, themes: all.themes.clone() };
    let crates = &out.crates;
    let in_package = |krate: &str, file: &mut String| {
        let package = crates.iter().find(|k| k.name == krate).map_or("", |k| k.package.as_str());
        if let Some(at) = file.rfind("/src/") {
            *file = format!("{package}{}", &file[at..]);
        }
    };
    out.components.iter_mut().for_each(|c| in_package(&c.krate, &mut c.file));
    out.themes.iter_mut().for_each(|t| in_package(&t.krate, &mut t.file));
    out
}

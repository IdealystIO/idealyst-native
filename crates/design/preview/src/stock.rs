//! The kit as the stock vocabulary carries it: its components read from
//! source, declarative ones with their definitions, so a folder with only
//! design files draws `idea_ui::Divider` without a Cargo project
//! (docs/specs/3868-design-primitives.md §9.6).

use std::collections::BTreeSet;
use std::path::Path;

use design_model::vocab::{SourceCatalog, SourceComponent, KIT_CRATES};

/// The kit's components, and those of other crates its definitions place.
/// Only a kit crate can be placed from. Each file is written from its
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
    let mut crates: Vec<_> = all.crates.iter().filter(|k| components.iter().any(|c| c.krate == k.name)).cloned().collect();
    for krate in &mut crates {
        krate.direct = KIT_CRATES.contains(&krate.name.as_str());
    }
    let functions = all.functions.iter().filter(|f| crates.iter().any(|k| f.path.split("::").next() == Some(&k.name))).cloned().collect();
    let mut out = SourceCatalog { crates, components, functions };
    for c in &mut out.components {
        let package = out.crates.iter().find(|k| k.name == c.krate).map_or("", |k| k.package.as_str());
        if let Some(at) = c.file.rfind("/src/") {
            c.file = format!("{package}{}", &c.file[at..]);
        }
    }
    out
}

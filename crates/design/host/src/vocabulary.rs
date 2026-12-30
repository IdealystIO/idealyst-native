//! The project's [`Vocabulary`], built from the catalog of this build.
//!
//! The host links the project with `previews` on, so its catalog holds
//! every component's controls and preview fn: the vocabulary is exactly
//! what the previews can render.

use std::collections::BTreeMap;

use design_model::vocab::{
    ComponentSpec, FieldSpec, FnSpec, IconSpec, Tier, Vocabulary, KIT_CRATES, VOCABULARY_FORMAT,
};
use runtime_core::__mcp::{origin_crate, ResolvedCatalog};

/// The vocabulary of every linked component that has a preview. `project`
/// names the app crate (its components import through `crate::`).
pub fn build(project: &str) -> Vocabulary {
    let cat = ResolvedCatalog::build();
    let controls: BTreeMap<(&str, &str), String> =
        runtime_core::__mcp::preview_controls().map(|c| ((c.module_path, c.name), (c.controls)())).collect();
    let mut components = Vec::new();
    for entry in cat.entries() {
        if runtime_core::previews::preview_fn(entry.module_path, entry.name).is_none() {
            continue;
        }
        let krate = origin_crate(entry.module_path);
        let fields: Vec<FieldSpec> = controls
            .get(&(entry.module_path, entry.name))
            .map(|json| serde_json::from_str(json).unwrap_or_else(|e| panic!("{}::{}'s controls don't parse: {e}", entry.module_path, entry.name)))
            .unwrap_or_default();
        components.push(ComponentSpec {
            path: format!("{krate}::{}", entry.name),
            name: entry.name.to_string(),
            module_path: entry.module_path.to_string(),
            file: entry.file.to_string(),
            tier: if KIT_CRATES.contains(&krate) { Tier::Kit } else { Tier::Project },
            doc: entry.docs.trim().to_string(),
            fields,
        });
    }
    name_apart(&mut components);
    let icons = cat
        .icon_sets()
        .iter()
        .flat_map(|set| {
            set.icons.iter().map(move |icon| {
                let path = format!("{}::{}", set.name, icon.name);
                IconSpec { ident: format!("{}::{}", set.import_path, icon.ident), choice: path.clone(), path }
            })
        })
        .collect();
    // One whose argument has no model form can't be called from a design.
    let functions = cat
        .declarative_fns()
        .iter()
        .filter_map(|f| {
            let types = cat.declarative_fn_args(f).ok()?;
            let args = f
                .args
                .iter()
                .zip(types)
                .map(|(a, ty)| Some((a.name.to_string(), serde_json::from_value(ty).ok()?)))
                .collect::<Option<Vec<_>>>()?;
            let numbers = if f.args.iter().all(|a| a.number.is_empty()) { Vec::new() } else { f.args.iter().map(|a| a.number.to_string()).collect() };
            Some(FnSpec { path: format!("{}::{}", f.module_path, f.name), action: f.action.into(), doc: f.doc.trim().into(), args, numbers })
        })
        .collect();
    Vocabulary {
        format: VOCABULARY_FORMAT,
        project: project.to_string(),
        surface: String::new(),
        crates: BTreeMap::new(),
        components,
        icons,
        functions,
        exports: BTreeMap::new(),
        source: Default::default(),
    }
}

/// Sort the components and give two of one name in one crate their full
/// module paths: `crate::Name` then names neither, and the check says which
/// two it could mean (`design_model::v3::could_mean`).
fn name_apart(components: &mut Vec<ComponentSpec>) {
    components.sort_by(|a, b| (a.tier, &a.path, &a.module_path).cmp(&(b.tier, &b.path, &b.module_path)));
    components.dedup_by(|a, b| a.path == b.path && a.module_path == b.module_path);
    let mut count: BTreeMap<String, usize> = BTreeMap::new();
    components.iter().for_each(|c| *count.entry(c.path.clone()).or_default() += 1);
    for c in components.iter_mut().filter(|c| count[&c.path] > 1) {
        c.path = format!("{}::{}", c.module_path, c.name);
    }
    components.sort_by(|a, b| (a.tier, &a.path).cmp(&(b.tier, &b.path)));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(module_path: &str, name: &str) -> ComponentSpec {
        let krate = module_path.split("::").next().unwrap_or(module_path);
        ComponentSpec {
            path: format!("{krate}::{name}"),
            name: name.into(),
            module_path: module_path.into(),
            file: String::new(),
            tier: Tier::Project,
            doc: String::new(),
            fields: Vec::new(),
        }
    }

    /// The vocabulary kept one of two components of one name in a crate
    /// and dropped the other without a word.
    #[test]
    fn regression_two_components_of_one_name_in_a_crate_are_both_listed() {
        let mut list = vec![spec("kit::a", "Card"), spec("kit::b", "Card"), spec("kit::a", "Card"), spec("other", "Card")];
        name_apart(&mut list);
        let paths: Vec<&str> = list.iter().map(|c| c.path.as_str()).collect();
        assert_eq!(paths, ["kit::a::Card", "kit::b::Card", "other::Card"]);
    }
}

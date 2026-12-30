//! #4242: the framework's own enums are choice types in the catalog, with
//! the keys of their variants, as they are to the compiler.

extern crate runtime_core;

use mcp_catalog::ResolvedCatalog;

#[test]
fn regression_link_target_choice_not_enumerable() {
    let catalog = ResolvedCatalog::build();
    let keys = catalog.choice_keys("LinkTarget", "app").expect("LinkTarget is a choice type");
    assert_eq!(keys, ["auto", "same_window", "new_tab"]);

    let listed: Vec<(&str, Vec<String>)> = runtime_vocabulary::declarative::FRAMEWORK_CHOICE_TYPES
        .iter()
        .map(|(name, variants)| (*name, variants.iter().map(|v| design_manifest::choice_key(v).unwrap()).collect()))
        .collect();
    assert_eq!(listed.len(), mcp_catalog::FRAMEWORK_CHOICES.len());
    let manifest = design_manifest::generate();
    for (name, keys) in listed {
        assert_eq!(catalog.choice_keys(name, "app").as_ref(), Some(&keys), "{name}");
        // Every variant the framework has, where the manifest traces the type.
        if let Some(variants) = manifest.variants(name) {
            let variants: Vec<String> = variants.iter().map(|v| design_manifest::choice_key(v).unwrap()).collect();
            assert_eq!(variants, keys, "{name}");
        }
    }
    assert!(manifest.variants("Role").is_some(), "Role, which the compiler can't check, is traced");
}

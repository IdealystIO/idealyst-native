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

/// Every framework choice type but the two with no `Default`.
#[test]
fn framework_choice_defaults_are_the_types_own() {
    use runtime_core::{
        ContentSensitivity, ElementAlign, ElementSide, FetchPriority, FontWeight, ImageLoading, KeyboardKind, LinkTarget,
        PressActivation, ReturnKey, TextAlign,
    };
    macro_rules! defaults {
        ($($ty:ident)+) => {
            vec![$((stringify!($ty), design_manifest::choice_key(&format!("{:?}", $ty::default())).unwrap())),+]
        };
    }
    let want: Vec<(&str, String)> = defaults!(ContentSensitivity ElementAlign ElementSide FetchPriority FontWeight ImageLoading
        KeyboardKind LinkTarget PressActivation ReturnKey TextAlign);
    let listed: Vec<(&str, String)> = mcp_catalog::FRAMEWORK_CHOICE_DEFAULTS.iter().map(|(n, key)| (*n, key.to_string())).collect();
    assert_eq!(listed, want);
    let none: Vec<&str> =
        mcp_catalog::FRAMEWORK_CHOICES.iter().map(|(n, _)| *n).filter(|n| !listed.iter().any(|(l, _)| l == n)).collect();
    assert_eq!(none, ["Breakpoint", "Role"]);
}

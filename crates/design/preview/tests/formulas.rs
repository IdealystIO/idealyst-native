//! T-30.5 (docs/specs/3868-design-primitives.md §12): a formula gives the
//! same bytes in the app that installs the theme, in the design check, which
//! resolves the theme read from source, and in the interpreter, which draws
//! with it.

mod pinned_theme;

use std::collections::BTreeMap;

use design_live::theme::LiveTheme;
use design_model::v3::{resolve, Library, Srgb8};
use design_source::Reader;
use pinned_theme::{pinned, pinned_dark};
use runtime_core::color::parse;
use runtime_core::{TokenEntry, TokenValue, Tokens};

type Colors = BTreeMap<String, String>;

/// The derived colours, by name.
fn made(entries: &[TokenEntry]) -> Colors {
    let color = |v: &TokenValue| match v {
        TokenValue::Color(c) => c.0.to_string(),
        other => panic!("{other:?}"),
    };
    entries.iter().filter(|e| e.name.starts_with("made-")).map(|e| (e.name.to_string(), color(&e.value))).collect()
}

#[test]
fn every_formula_gives_the_same_bytes_in_the_app_the_check_and_the_interpreter() {
    let dir = tempfile::tempdir().unwrap();
    let write = |path: &str, text: &str| {
        let file = dir.path().join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    };
    let package = |name: &str, more: &str| format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n{more}");
    write("macros/Cargo.toml", &package("runtime-macros", ""));
    write("macros/src/lib.rs", "");
    write("app/Cargo.toml", &package("my-app", "[workspace]\n[dependencies]\nruntime-macros = { path = \"../macros\" }\n"));
    write("app/src/lib.rs", include_str!("pinned_theme/mod.rs"));

    let manifest = design_manifest::generate();
    let read = Reader::new(&dir.path().join("app").canonicalize().unwrap(), manifest.clone()).read();
    assert_eq!(read.problems, Vec::new());
    let theme = read.catalog.theme("app::pinned").expect("read from source");
    let mut lib = Library::new();
    lib.add(theme.theme.clone(), theme.tokens.clone());
    let (checked, found) = resolve("app::pinned", &lib, &manifest);
    assert!(!design_model::has_errors(&found), "{found:#?}");
    let checked = checked.unwrap();
    let live = LiveTheme::new(&checked, &manifest).unwrap();

    // A formula that is a token alone is that token's value, spelled as the app
    // wrote it (`rgba(…)`); a design file writes the same bytes as hex.
    let alone = "made-alone";
    let spelled = |mut colors: Colors| {
        let written = colors.get_mut(alone).unwrap();
        *written = Srgb8::from(parse(written).unwrap()).to_hex();
        colors
    };
    for (mode, installed) in [("light", pinned()), ("dark", pinned_dark())] {
        let app = spelled(made(&installed.token_entries()));
        assert_eq!(app.len(), 18);
        let check: Colors = checked
            .mode(mode)
            .unwrap()
            .values
            .iter()
            .filter(|(name, _)| name.starts_with("made-"))
            .map(|(name, v)| (name.clone(), v["color"].as_str().unwrap().to_string()))
            .collect();
        assert_eq!(check, app, "{mode}: the check");
        assert_eq!(made(&live.mode(mode).unwrap().entries), app, "{mode}: the interpreter");
    }

    // The bytes themselves, as runtime-shared's own tests pin them.
    let light = made(&pinned().token_entries());
    for (name, bytes) in [
        ("made-mix", "#2E4DE6"),
        ("made-mix-half-up", "#808080"),
        ("made-alpha", "#3355FF80"),
        ("made-lighten", "#5C77FF"),
        ("made-darken", "#2944CC"),
        ("made-darken-float-trap", "#E6E6E6"),
        ("made-darken-decimals", "#DFDFDF"),
        ("made-over-opaque", "#DEE2EF"),
        ("made-over-hidden", "#3355FF"),
        ("made-alone", "rgba(99, 102, 241, 0.16)"),
    ] {
        assert_eq!(light[name], bytes, "{name}");
    }
}

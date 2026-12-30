//! The Rust number types of a project's `#[declarative_fn]` arguments, read
//! from its source.
//!
//! A number in a handler's call is written in the argument's Rust type
//! (`take_u32(3)`, `take_f32(2.0, …)`): neither literal compiles for the
//! other. `--project-host` has those types from the compiled project; the
//! standalone server has the stock catalog, which lists no app function, so
//! it reads the markers from `src/`.
//!
//! It follows `mod` declarations from `src/lib.rs` (or `src/main.rs`), so a
//! function has the path a definition calls it by (`app::actions::take_u32`).
//! A function reached only through a re-export, or written by a macro, isn't
//! found, and its numbers are written as floats.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use runtime_macros_declarative::props::number_type;

use design_mcp::format3::PROJECT_PREFIX;

/// Each argument's number type, or empty, of the marked functions that take
/// a number, by `app::` path and by action name.
pub(crate) fn numbers(project: &Path) -> BTreeMap<String, Vec<String>> {
    let mut out = BTreeMap::new();
    let src = project.join("src");
    for root in ["lib.rs", "main.rs"] {
        let file = src.join(root);
        if file.is_file() {
            read_file(&file, &src, PROJECT_PREFIX, &mut out);
            break;
        }
    }
    out
}

/// `children` is the directory `file`'s `mod x;` declarations resolve in.
fn read_file(file: &Path, children: &Path, path: &str, out: &mut BTreeMap<String, Vec<String>>) {
    // A file that doesn't parse is the compiler's to report.
    let Ok(parsed) = std::fs::read_to_string(file).map_err(drop).and_then(|text| syn::parse_file(&text).map_err(drop)) else {
        return;
    };
    read_items(&parsed.items, file, children, path, out);
}

fn read_items(items: &[syn::Item], file: &Path, children: &Path, path: &str, out: &mut BTreeMap<String, Vec<String>>) {
    for item in items {
        match item {
            syn::Item::Fn(f) => {
                let Some(marker) = f.attrs.iter().find(|a| a.path().segments.last().is_some_and(|s| s.ident == "declarative_fn")) else {
                    continue;
                };
                let numbers: Vec<String> = f
                    .sig
                    .inputs
                    .iter()
                    .filter_map(|a| match a {
                        syn::FnArg::Typed(a) => Some(number_type(&a.ty).unwrap_or_default().to_string()),
                        syn::FnArg::Receiver(_) => None,
                    })
                    .collect();
                if numbers.iter().all(String::is_empty) {
                    continue;
                }
                if let Some(action) = action_name(marker) {
                    out.insert(action, numbers.clone());
                }
                out.insert(format!("{path}{}", f.sig.ident), numbers);
            }
            syn::Item::Mod(m) => {
                let name = m.ident.to_string();
                let name = name.strip_prefix("r#").unwrap_or(&name);
                let path = format!("{path}{name}::");
                match &m.content {
                    Some((_, items)) => read_items(items, file, &children.join(name), &path, out),
                    None => {
                        if let Some((file, children)) = module_file(m, file, children, name) {
                            read_file(&file, &children, &path, out);
                        }
                    }
                }
            }
            _ => {}
        }
    }
}

/// The file of `mod name;` declared in `file`, and where its own modules
/// are.
fn module_file(m: &syn::ItemMod, file: &Path, children: &Path, name: &str) -> Option<(PathBuf, PathBuf)> {
    let written = m.attrs.iter().find_map(|a| match &a.meta {
        syn::Meta::NameValue(v) if v.path.is_ident("path") => string(&v.value),
        _ => None,
    });
    if let Some(written) = written {
        let target = file.parent()?.join(written);
        let beside = target.parent()?.to_path_buf();
        return Some((target, beside));
    }
    let flat = children.join(format!("{name}.rs"));
    if flat.is_file() {
        return Some((flat, children.join(name)));
    }
    let nested = children.join(name).join("mod.rs");
    nested.is_file().then(|| (nested, children.join(name)))
}

/// `toast.show` of `#[declarative_fn(name = "toast.show")]`.
fn action_name(marker: &syn::Attribute) -> Option<String> {
    let value: syn::MetaNameValue = marker.parse_args().ok()?;
    value.path.is_ident("name").then(|| string(&value.value)).flatten()
}

fn string(e: &syn::Expr) -> Option<String> {
    match e {
        syn::Expr::Lit(syn::ExprLit { lit: syn::Lit::Str(s), .. }) => Some(s.value()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marked_functions_are_found_by_the_path_a_definition_calls() {
        let dir = tempfile::tempdir().unwrap();
        let write = |file: &str, text: &str| {
            let file = dir.path().join("src").join(file);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, text).unwrap();
        };
        write("lib.rs", "pub mod actions;\nmod more;\nmod inline { #[runtime_core::declarative_fn] pub fn a(_n: i64) {} }\n");
        write(
            "actions.rs",
            "#[declarative_fn]\npub fn take(_id: String, _n: u32, _all: Vec<f32>) {}\n\
             #[declarative_fn(name = \"toast.show\")]\nfn show(_ms: u16) {}\n\
             #[declarative_fn]\nfn text(_s: String) {}\npub fn unmarked(_n: u32) {}\npub mod deep;\n",
        );
        write("actions/deep.rs", "#[declarative_fn]\npub fn b(_n: f64) {}\n");
        write("more/mod.rs", "#[path = \"other.rs\"]\nmod moved;\n");
        write("more/other.rs", "#[declarative_fn]\npub fn c(_n: usize) {}\n");
        // Not declared by any module: no path a definition could call.
        write("stray.rs", "#[declarative_fn]\npub fn d(_n: u8) {}\n");

        let found = numbers(dir.path());
        let want = |path: &str, types: &[&str]| (path.to_string(), types.iter().map(|t| t.to_string()).collect::<Vec<_>>());
        assert_eq!(
            found,
            BTreeMap::from([
                want("app::actions::take", &["", "u32", "f32"]),
                want("app::actions::show", &["u16"]),
                want("toast.show", &["u16"]),
                want("app::actions::deep::b", &["f64"]),
                want("app::inline::a", &["i64"]),
                want("app::more::moved::c", &["usize"]),
            ])
        );
    }
}

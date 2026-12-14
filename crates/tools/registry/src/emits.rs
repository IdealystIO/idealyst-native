//! Finding names a macro crate starts emitting before the crates its output
//! compiles against define them.
//!
//! The API check (`api.rs`) reads a crate's own exported items. A macro
//! crate breaks consumers a different way: its OUTPUT names items of a
//! sibling crate, and the consumer's lockfile picks that sibling's version,
//! not the macro crate. runtime-macros-expand 6.2.0 shipped as a minor whose
//! `component_styles!` emits `::runtime_core::__mcp::ComponentStylesEntry`,
//! a type only mcp-catalog 3.0 defines. The idealyst 15 line
//! (runtime-macros ^6.0 → expand ^6.0, runtime-vocabulary 14 → mcp-catalog
//! 2.17) picked it up on a fresh resolve, and idea-ui 29.2.0 stopped
//! compiling with `catalog` on. Nothing in the macro crate's own surface
//! changed, so the API check could not see it.
//!
//! So for each planned crate, this reads the token bodies of every
//! `quote!` / `quote_spanned!` in its source at its recorded release commit
//! and at HEAD, and collects the absolute paths into workspace crates
//! (`::runtime_core::…`, `::runtime_vocabulary::…`). For each path that is
//! new at HEAD, its last segment must already be a word somewhere in the
//! workspace at the release commit, outside the macro crate itself. One
//! that is not names something only a newer sibling defines: the crate is
//! a major, which drags its dependents (the proc-macro wrapper) onto the
//! new major with it and keeps every older line on the old macro major.
//!
//! The word test is deliberately loose: any mention of the name at the
//! release commit (a comment, an unrelated item) counts, so it can miss a
//! case but does not raise a crate whose names all existed. Paths built from an interpolated prefix
//! (`#krate::glue::X`) or relative to `crate::` are not followed; the
//! release skill's "build a scratch consumer of the previous line" step is
//! still the check for those.
//!
//! A path emitted only by a macro that is itself new (expand 6.3.0's
//! `plugin_point`, emitting `::runtime_vocabulary::__plugin_point`) is
//! flagged too, though no existing call site can reach it: an older line
//! only fails if someone calls the new macro there. Read the finding and
//! waive it with `--skip-api-check` when that is the case.

use std::collections::BTreeSet;
use std::path::Path;
use std::process::Command;
use std::str::FromStr;

use anyhow::{bail, Context, Result};
use proc_macro2::{Spacing, TokenStream, TokenTree};

use crate::api::Source;

/// The macros whose bodies are emitted code.
const QUOTE_MACROS: &[&str] = &["quote", "quote_spanned"];

/// Every absolute path into one of `crates` (crate names with `_`) that a
/// `quote!` body in `src` names, as `::krate::a::B`.
pub fn emitted_paths(src: &Source, crates: &BTreeSet<String>) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for text in src.contents() {
        // A file that does not lex (a fixture, a template) emits nothing
        // this check can read.
        let Ok(tokens) = TokenStream::from_str(text) else { continue };
        find_quote_bodies(tokens, crates, &mut out);
    }
    out
}

/// Walk `tokens` for `quote! { … }` / `quote_spanned!(… => …)` and collect
/// the paths in each body. Bodies nest (a `quote!` inside a `vec![…]` or
/// inside another `quote!`), so every group is searched.
fn find_quote_bodies(tokens: TokenStream, crates: &BTreeSet<String>, out: &mut BTreeSet<String>) {
    let toks: Vec<TokenTree> = tokens.into_iter().collect();
    for (i, t) in toks.iter().enumerate() {
        match t {
            TokenTree::Ident(id) if QUOTE_MACROS.contains(&id.to_string().as_str()) => {
                let bang = matches!(toks.get(i + 1), Some(TokenTree::Punct(p)) if p.as_char() == '!');
                if let (true, Some(TokenTree::Group(g))) = (bang, toks.get(i + 2)) {
                    collect_paths(g.stream(), crates, out);
                }
            }
            TokenTree::Group(g) => find_quote_bodies(g.stream(), crates, out),
            _ => {}
        }
    }
}

/// Collect `::krate::seg::…` paths from emitted tokens, recursing into
/// groups. A path starts at a `::` that does not follow an ident (so it is
/// a leading-colon path, not a later segment) and runs while `:: ident`
/// pairs continue.
fn collect_paths(tokens: TokenStream, crates: &BTreeSet<String>, out: &mut BTreeSet<String>) {
    let toks: Vec<TokenTree> = tokens.into_iter().collect();
    let is_sep = |i: usize| {
        matches!(
            (toks.get(i), toks.get(i + 1)),
            (Some(TokenTree::Punct(a)), Some(TokenTree::Punct(b)))
                if a.as_char() == ':' && a.spacing() == Spacing::Joint && b.as_char() == ':'
        )
    };
    let mut i = 0;
    while i < toks.len() {
        if let TokenTree::Group(g) = &toks[i] {
            // `#(…)*` repetitions and every bracketed body are emitted too.
            collect_paths(g.stream(), crates, out);
            i += 1;
            continue;
        }
        let after_ident = i > 0 && matches!(toks[i - 1], TokenTree::Ident(_));
        if is_sep(i) && !after_ident {
            let mut segs = Vec::new();
            let mut j = i;
            while is_sep(j) {
                match toks.get(j + 2) {
                    Some(TokenTree::Ident(id)) => {
                        segs.push(id.to_string());
                        j += 3;
                    }
                    _ => break,
                }
            }
            if segs.len() >= 2 && crates.contains(&segs[0]) {
                out.insert(format!("::{}", segs.join("::")));
            }
            i = j.max(i + 1);
            continue;
        }
        i += 1;
    }
}

/// The emitted paths new at HEAD whose last segment nothing in the
/// workspace outside `rel_dir` names at `since`. Each finding is one line
/// for the plan.
pub fn check(root: &Path, rel_dir: &str, since: &str, crates: &BTreeSet<String>) -> Result<Vec<String>> {
    check_between(root, rel_dir, since, "HEAD", crates)
}

/// [`check`] with the newer side at `head` rather than `HEAD`.
pub fn check_between(
    root: &Path,
    rel_dir: &str,
    since: &str,
    head: &str,
    crates: &BTreeSet<String>,
) -> Result<Vec<String>> {
    let unchanged = Command::new("git")
        .args(["diff", "--quiet", since, head, "--", &format!(":(glob){rel_dir}/**/*.rs")])
        .current_dir(root)
        .status()
        .context("running `git diff --quiet`")?;
    if unchanged.success() {
        return Ok(Vec::new());
    }
    let before = emitted_paths(&Source::at_commit(root, since, rel_dir)?, crates);
    let after = emitted_paths(&Source::at_commit(root, head, rel_dir)?, crates);
    let mut found = Vec::new();
    let mut checked = BTreeSet::new();
    for path in after.difference(&before) {
        let name = path.rsplit("::").next().unwrap_or(path);
        if !checked.insert(name.to_string()) {
            continue;
        }
        if !defined_at(root, since, rel_dir, name)? {
            found.push(format!(
                "emits `{path}`, and nothing outside {rel_dir} names `{name}` at {since}: \
                 an older line would resolve this version and fail to compile \
                 (waive only if a macro that did not exist at {since} is the sole emitter)"
            ));
        }
    }
    Ok(found)
}

/// Whether `name` occurs as a word in any file of the workspace at `rev`,
/// outside `rel_dir`.
fn defined_at(root: &Path, rev: &str, rel_dir: &str, name: &str) -> Result<bool> {
    let st = Command::new("git")
        .args(["grep", "-q", "-w", "-F", "-e", name, rev, "--", ".", &format!(":(exclude){rel_dir}")])
        .current_dir(root)
        .status()
        .context("running `git grep`")?;
    match st.code() {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => bail!("`git grep {name} {rev}` failed"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn crates() -> BTreeSet<String> {
        ["runtime_core", "runtime_vocabulary"].into_iter().map(String::from).collect()
    }

    fn paths(src: &str) -> BTreeSet<String> {
        emitted_paths(&Source::from_files([("m/src/lib.rs", src)]), &crates())
    }

    #[test]
    fn reads_absolute_paths_into_workspace_crates_from_quote_bodies() {
        let found = paths(
            r#"
            fn emit(name: &str) -> TokenStream {
                // ::runtime_core::InAComment is not emitted.
                let not_emitted = ::runtime_core::OutsideQuote::new();
                quote! {
                    ::runtime_core::__mcp::inventory::submit! {
                        ::runtime_core::__mcp::ComponentStylesEntry { name: #name }
                    }
                    let _: ::std::option::Option<u8> = ::core::option::Option::None;
                    #( ::runtime_vocabulary::glue::Slot::new(#xs) ),*
                }
            }
            fn spanned() { quote_spanned!(span=> ::runtime_core::Spanned) }
            "#,
        );
        let want: BTreeSet<String> = [
            "::runtime_core::__mcp::inventory::submit",
            "::runtime_core::__mcp::ComponentStylesEntry",
            "::runtime_vocabulary::glue::Slot::new",
            "::runtime_core::Spanned",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        assert_eq!(found, want);
    }

    #[test]
    fn a_nested_quote_inside_another_macro_is_read() {
        let found = paths("fn f() { let v = vec![quote! { ::runtime_core::A }]; }");
        assert!(found.contains("::runtime_core::A"), "{found:?}");
    }

    /// Run `git` in `dir`, failing the test on error.
    fn git(dir: &Path, args: &[&str]) -> String {
        let out = Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"])
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    fn write(dir: &Path, rel: &str, text: &str) {
        let p = dir.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    /// runtime-macros-expand 6.2.0 went out as a minor while its
    /// `component_styles!` started emitting `__mcp::ComponentStylesEntry`,
    /// which only the next mcp-catalog major defined; the idealyst 15 line
    /// resolved it and idea-ui 29.2.0 stopped compiling (#3334). A history
    /// shaped like that release must produce a finding (and so a major),
    /// while a new emitted path to a name the release commit already
    /// defined must not.
    #[test]
    fn regression_macro_emitting_a_name_only_a_newer_sibling_defines() {
        let tmp = std::env::temp_dir().join(format!("registry-emits-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        git(&tmp, &["init", "-q"]);
        write(&tmp, "catalog/src/lib.rs", "pub struct StylesheetEntry; pub struct Existing; pub use ::inventory;");
        write(
            &tmp,
            "expand/src/lib.rs",
            "fn e() -> T { quote! { ::runtime_core::__mcp::StylesheetEntry } }\n\
             fn s() -> T { quote! { ::runtime_core::__mcp::inventory::submit! {} } }",
        );
        git(&tmp, &["add", "."]);
        git(&tmp, &["commit", "-q", "-m", "release"]);
        let since = git(&tmp, &["rev-parse", "HEAD"]);

        // The macro crate starts emitting two new paths: one into a type
        // the catalog already had, one into a type it does not have yet.
        write(
            &tmp,
            "expand/src/lib.rs",
            "fn e() -> T { quote! { ::runtime_core::__mcp::StylesheetEntry } }\n\
             fn s() -> T { quote! { ::runtime_core::__mcp::inventory::submit! { \
                 ::runtime_core::__mcp::ComponentStylesEntry { } } } }\n\
             fn x() -> T { quote! { ::runtime_vocabulary::Existing } }",
        );
        // The sibling gains the type in the same commit: still a finding,
        // because older lines resolve the old sibling.
        write(
            &tmp,
            "catalog/src/lib.rs",
            "pub struct StylesheetEntry; pub struct Existing; pub struct ComponentStylesEntry; \
             pub use ::inventory;",
        );
        git(&tmp, &["commit", "-q", "-am", "emit"]);

        let found = check(&tmp, "expand", &since, &crates()).unwrap();
        let _ = std::fs::remove_dir_all(&tmp);
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].contains("`ComponentStylesEntry`"), "{found:?}");
    }
}

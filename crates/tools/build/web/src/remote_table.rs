//! The component table of a web app that loads remote bundles
//! (`runtime_vocabulary::remote::table`).
//!
//! On wasm32 each app component, keyed value and context type a bundle may
//! reach registers as an exported function, `__idealyst_table_<kind>__…`.
//! Exports survive the link, but nothing inside a module can list its own
//! exports, so the app's `main` installs a table naming them. This module
//! writes that table from the exports of the module cargo just linked, and
//! [`cargo_build_wasm`](super::cargo_build_wasm) relinks when the table it
//! compiled in differs:
//!
//! 1. Cargo builds with `IDEALYST_REMOTE_TABLE` naming the table file, when
//!    one exists (`idealyst::entry!` includes it and calls it from `main`).
//! 2. The linked module's registration exports are read
//!    ([`registrations`]) and written as a table ([`table_source`]).
//! 3. If that differs from the file the build compiled ([`next_step`]), the
//!    file is rewritten and cargo runs again. Only the bin crate (the one
//!    `entry!` expands in) recompiles, then the module relinks.
//!
//! The steady state is one pass: the table matches what was linked. An app
//! without remote components on exports none, gets no file and no
//! variable, and pays nothing.
//!
//! An export's name ends in the path its item is registered under
//! (`__idealyst_table_<kind>__<hash>__<module_path>::<Name>`), so an app's
//! `[package.metadata.idealyst.app.web] plugin_components` list (the same
//! entries a `ComponentSet` takes) limits which components the table names
//! ([`Registrations::limited_to`]). Such an app links through the shim in
//! [`super::link_shim`]: it keeps every registration from being exported
//! and writes their names for step 2 instead, so the table's references
//! are all that keep a registration in the module, and the components it
//! leaves out are dropped at the link like any dead code. Without a list
//! the registrations stay exports and the table names all of them.
//!
//! The previous build's table can name a registration that no longer
//! exists (a component deleted or renamed since): that link fails on the
//! undefined `__idealyst_table_` symbol, and the build retries once with
//! no table ([`stale_table_failure`]) before writing the new one.

use std::path::{Path, PathBuf};
use std::process::Command;

/// The prefix every registration export starts with
/// (`runtime_vocabulary::remote::table::TABLE_PREFIX`).
pub const TABLE_PREFIX: &str = "__idealyst_table_";

/// The variable `idealyst::entry!` reads the table's path from.
pub const TABLE_ENV: &str = "IDEALYST_REMOTE_TABLE";

/// A module's registration exports, by kind, each sorted.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Registrations {
    pub components: Vec<String>,
    pub keyed: Vec<String>,
    pub contexts: Vec<String>,
    /// Components' preview builders (`design-live`), which a live design
    /// model builds components through.
    pub previews: Vec<String>,
}

impl Registrations {
    pub fn is_empty(&self) -> bool {
        self.components.is_empty() && self.keyed.is_empty() && self.contexts.is_empty() && self.previews.is_empty()
    }
}

/// The registration exports of the wasm module `wasm`. An export whose
/// kind isn't one of the three, or whose name isn't
/// `<prefix><kind>__<16 hex digits>__<path>` with a Rust path after it, is
/// an error: it means the framework and this tool disagree about the
/// format.
pub fn registrations(wasm: &[u8]) -> anyhow::Result<Registrations> {
    let mut names = Vec::new();
    for payload in wasmparser::Parser::new(0).parse_all(wasm) {
        let wasmparser::Payload::ExportSection(exports) = payload? else { continue };
        for export in exports {
            let export = export?;
            if export.name.starts_with(TABLE_PREFIX) {
                names.push(export.name.to_string());
            }
        }
    }
    registrations_named(names.iter().map(String::as_str))
}

/// The registrations `names` are (each a registration export's name), as
/// [`registrations`] reads them from a module's exports: what the link
/// shim took out of the app's link ([`super::link_shim`]).
pub fn registrations_named<'a>(names: impl IntoIterator<Item = &'a str>) -> anyhow::Result<Registrations> {
    let mut out = Registrations::default();
    for name in names {
        let Some(rest) = name.strip_prefix(TABLE_PREFIX) else {
            anyhow::bail!("`{name}` is not a registration export");
        };
        let Some((kind, _path)) = parse(rest) else {
            anyhow::bail!(
                "registration export `{name}` is not `{TABLE_PREFIX}<kind>__<hash>__<path>`: \
                 the framework and this CLI disagree about the format (update the one that is older)"
            );
        };
        let list = match kind {
            "component" => &mut out.components,
            "keyed" => &mut out.keyed,
            "context" => &mut out.contexts,
            "preview" => &mut out.previews,
            _ => anyhow::bail!("registration export `{name}` has an unknown kind"),
        };
        list.push(name.to_string());
    }
    out.components.sort();
    out.keyed.sort();
    out.contexts.sort();
    out.previews.sort();
    out.components.dedup();
    out.keyed.dedup();
    out.contexts.dedup();
    out.previews.dedup();
    Ok(out)
}

/// `<kind>__<hash>__<path>` (an export's name after [`TABLE_PREFIX`]) as
/// its kind and path; `None` when it isn't that shape.
fn parse(rest: &str) -> Option<(&str, &str)> {
    let (kind, rest) = rest.split_once("__")?;
    let (hash, path) = rest.split_once("__")?;
    let path_ok = !path.is_empty()
        && path.split("::").all(|seg| {
            let mut chars = seg.chars();
            chars.next().is_some_and(|c| c == '_' || c.is_ascii_alphabetic())
                && chars.all(|c| c == '_' || c.is_ascii_alphanumeric())
        });
    (hash.len() == 16 && hash.chars().all(|c| c.is_ascii_hexdigit()) && path_ok).then_some((kind, path))
}

/// The path a registration export is registered under
/// (`idea_ui::components::card::Card`).
fn path_of(export: &str) -> &str {
    export.strip_prefix(TABLE_PREFIX).and_then(parse).map_or(export, |(_, path)| path)
}

/// Whether `path` is under one of `entries`: equal to one, or below one at
/// a `::` boundary. The rule `ComponentSet::contains` applies at run time
/// (`runtime_vocabulary::remote::sandbox`), so a list copied from the
/// sandbox's set keeps exactly what the sandbox lets plugins build.
fn listed(entries: &[String], path: &str) -> bool {
    entries.iter().any(|p| path == p || path.strip_prefix(p.as_str()).is_some_and(|rest| rest.starts_with("::")))
}

impl Registrations {
    /// These registrations with only the components `plugin_components`
    /// lists (`[package.metadata.idealyst.app.web]`); every one without a
    /// list. Keyed values, contexts and previews all stay: the first two
    /// are small and a listed component's props may name any of them, and
    /// previews are a live design's, not a plugin's.
    pub fn limited_to(mut self, plugin_components: Option<&[String]>) -> Registrations {
        if let Some(entries) = plugin_components {
            self.components.retain(|c| listed(entries, path_of(c)));
        }
        self
    }
}

/// The first line of every table this version writes. A table file from a
/// build whose format differs (one that named exports as identifiers, or
/// had no `previews` list) would not compile against this framework, so
/// the build ignores a file without it ([`is_current`]) and writes a new
/// one.
pub const HEADER: &str =
    "// @generated by `idealyst build --web` from the app's registrations (table format 3). Do not edit.";

/// Whether `table` (a table file's contents) was written in this version's
/// format.
pub fn is_current(table: &str) -> bool {
    table.lines().next() == Some(HEADER)
}

/// Where the link shim writes the app's registration names: beside the
/// module.
pub fn seen_path(module: &Path) -> PathBuf {
    module.with_extension("registrations")
}

/// The table's source: one `__remote_table!` call naming each export as a
/// string (an export name holds `::`), which declares each as an import of
/// its export and defines the function `entry!`'s `main` calls.
pub fn table_source(r: &Registrations) -> String {
    let list = |names: &[String]| names.iter().map(|n| format!("\n        {n:?},")).collect::<String>();
    format!(
        "{HEADER}\n\
         ::idealyst::runtime_vocabulary::__remote_table! {{\n    \
         components: [{}\n    ],\n    \
         keyed: [{}\n    ],\n    \
         contexts: [{}\n    ],\n    \
         previews: [{}\n    ],\n\
         }}\n",
        list(&r.components),
        list(&r.keyed),
        list(&r.contexts),
        list(&r.previews),
    )
}

/// Where a build's table lives: beside the module it was read from.
pub fn table_path(module: &Path) -> PathBuf {
    module.with_extension("remote-table.rs")
}

/// What to do after a successful link.
#[derive(Debug, PartialEq, Eq)]
pub enum Next {
    /// The compiled-in table matches the module (or there is none and the
    /// module exports nothing): done.
    Done,
    /// Write this source to the table file and build again.
    Rebuild(String),
}

/// Compare the table the build compiled (`compiled`: the file's contents,
/// `None` when no table was compiled in) with the module's registrations.
pub fn next_step(compiled: Option<&str>, linked: &Registrations) -> Next {
    if compiled.is_none() && linked.is_empty() {
        return Next::Done;
    }
    let source = table_source(linked);
    if compiled == Some(source.as_str()) {
        Next::Done
    } else {
        Next::Rebuild(source)
    }
}

/// Whether a failed build's errors are a stale table's: the link names a
/// registration export no crate defines any more.
pub fn stale_table_failure(errors: &[String]) -> bool {
    errors.iter().any(|e| e.contains("undefined symbol") && e.contains(TABLE_PREFIX))
}

/// A copy of `cmd`: program, arguments, working directory and every
/// variable it sets or removes. Each pass builds from a copy because
/// `dev_events::process::run_cargo` appends `--message-format` and
/// `--color` to the command it runs, and a second pass on the same
/// command would pass them twice.
pub fn command_copy(cmd: &Command) -> Command {
    let mut copy = Command::new(cmd.get_program());
    copy.args(cmd.get_args());
    if let Some(dir) = cmd.get_current_dir() {
        copy.current_dir(dir);
    }
    for (key, value) in cmd.get_envs() {
        match value {
            Some(value) => copy.env(key, value),
            None => copy.env_remove(key),
        };
    }
    copy
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A module exporting a function under each of `names`.
    fn module(names: &[&str]) -> Vec<u8> {
        let mut module = walrus::Module::default();
        for name in names {
            let mut b = walrus::FunctionBuilder::new(&mut module.types, &[], &[]);
            b.func_body();
            let f = module.funcs.add_local(b.local_func(vec![]));
            module.exports.add(name, f);
        }
        module.emit_wasm()
    }

    const H: &str = "00112233aabbccdd";

    /// An export name as `__remote_table_entry!` makes it.
    fn ex(kind: &str, path: &str) -> String {
        format!("{TABLE_PREFIX}{kind}__{H}__{path}")
    }

    #[test]
    fn registrations_are_read_by_kind_and_sorted() {
        let (zed, card) = (ex("component", "app::Zed"), ex("component", "app::screens::Card"));
        let (variant, accent) = (ex("keyed", "idea_ui::components::card::key"), ex("context", "app::Accent"));
        let preview = ex("preview", "app::screens::Card");
        let wasm = module(&["main", &zed, &card, &variant, &accent, &preview, "__idealyst_preview__app__Card__3_4"]);
        let r = registrations(&wasm).unwrap();
        assert_eq!(r.previews, [preview.clone()], "a preview builder, not the docs' symbol");
        assert_eq!(r.components, [zed.clone(), card.clone()], "sorted by name: `app::Zed` < `app::screens::Card`");
        assert_eq!(r.keyed, [variant]);
        assert_eq!(r.contexts, [accent]);
        assert_eq!(path_of(&card), "app::screens::Card");
    }

    #[test]
    fn an_unknown_kind_or_a_name_not_in_the_format_is_refused() {
        assert!(registrations(&module(&[&ex("widget", "x::Y")])).is_err());
        assert!(registrations(&module(&[&ex("component", "a::b\"c")])).is_err(), "not a path");
        assert!(registrations(&module(&[&ex("component", "")])).is_err(), "no path");
        // The format before paths: crate, name, hash, all identifiers.
        assert!(registrations(&module(&["__idealyst_table_component__app__Card__00112233aabbccdd"])).is_err());
    }

    /// The shim's names read the same as a module's exports, and the table
    /// written from them carries this version's header, so a table file in
    /// an older format (identifiers, no header) is ignored, not compiled.
    #[test]
    fn names_from_the_shim_read_as_exports_do_and_the_table_is_versioned() {
        let card = ex("component", "app::Card");
        let accent = ex("context", "app::Accent");
        let named = registrations_named([accent.as_str(), card.as_str(), card.as_str()]).unwrap();
        assert_eq!(named, registrations(&module(&[&card, &accent])).unwrap(), "a name seen twice counts once");
        assert!(registrations_named(["main"]).is_err());
        let source = table_source(&named);
        assert!(is_current(&source), "{source}");
        let old = "// @generated by `idealyst build --web` from the linked module's exports. Do not edit.\n\
                   ::idealyst::runtime_vocabulary::__remote_table! {\n    components: [\n        __idealyst_table_component__app__Card__00,\n    ],";
        assert!(!is_current(old), "the identifier format is not this one");
        assert_eq!(seen_path(Path::new("/t/app.wasm")), Path::new("/t/app.registrations"));
    }

    #[test]
    fn an_app_without_registrations_gets_no_table() {
        let none = registrations(&module(&["main"])).unwrap();
        assert_eq!(next_step(None, &none), Next::Done, "no file, no rebuild");
    }

    #[test]
    fn a_first_build_with_registrations_writes_the_table_and_rebuilds() {
        let card = ex("component", "app::Card");
        let r = registrations(&module(&[&card])).unwrap();
        let Next::Rebuild(source) = next_step(None, &r) else { panic!("expected a rebuild") };
        assert!(source.contains("::idealyst::runtime_vocabulary::__remote_table!"), "{source}");
        assert!(source.contains(&format!("\"{card}\",")), "names are string literals: {source}");
        assert!(source.contains("previews: ["), "every list is written, the previews one too: {source}");
        assert_eq!(next_step(Some(&source), &r), Next::Done, "the next build matches: one pass");
    }

    #[test]
    fn a_changed_set_rewrites_the_table_and_a_removed_one_empties_it() {
        let (card, accent) = (ex("component", "app::Card"), ex("context", "app::Accent"));
        let one = registrations(&module(&[&card])).unwrap();
        let two = registrations(&module(&[&card, &accent])).unwrap();
        let compiled = table_source(&one);
        assert!(matches!(next_step(Some(&compiled), &two), Next::Rebuild(s) if s.contains("Accent")));
        // Remote turned off: the file stays, now empty, so the next build's
        // `entry!` still finds it and installs nothing.
        let none = Registrations::default();
        assert!(matches!(next_step(Some(&compiled), &none), Next::Rebuild(s) if !s.contains("__idealyst_table_component")));
    }

    /// `plugin_components` keeps the components it lists, by crate, module
    /// or component, at `::` boundaries as `ComponentSet::contains` does;
    /// keyed values and contexts all stay; no list keeps everything.
    #[test]
    fn plugin_components_limits_the_table_to_the_listed_components() {
        let card = ex("component", "idea_ui::components::card::Card");
        let button = ex("component", "idea_ui::components::button::Button");
        let modal = ex("component", "idea_ui::components::modal::Modal");
        let shell = ex("component", "idea_ui_layout::Shell");
        let own = ex("component", "app::Home");
        let (key, ctx) = (ex("keyed", "idea_ui::components::card::key"), ex("context", "idea_ui::Weekday"));
        let all = registrations(&module(&[&card, &button, &modal, &shell, &own, &key, &ctx])).unwrap();

        assert_eq!(all.clone().limited_to(None), all, "no list: every registration");

        let list = ["idea_ui::components::card".to_string(), "idea_ui::components::button::Button".to_string()];
        let some = all.clone().limited_to(Some(&list));
        assert_eq!(some.components, [button.clone(), card.clone()], "a module and a component");
        assert_eq!((some.keyed, some.contexts), (all.keyed.clone(), all.contexts.clone()));

        let krate = all.clone().limited_to(Some(&["idea_ui".to_string()]));
        assert_eq!(krate.components, [button, card, modal], "a crate, never `idea_ui_layout`");

        assert!(all.limited_to(Some(&[])).components.is_empty(), "an empty list: none");
    }

    #[test]
    fn a_stale_table_is_recognised_by_its_undefined_symbol() {
        let lld = "error: linking with `rust-lld` failed: exit status: 1\n  = note: rust-lld: error: undefined symbol: __idealyst_table_component__app__Gone__00\n".to_string();
        assert!(stale_table_failure(&[lld]));
        assert!(!stale_table_failure(&["error[E0308]: mismatched types".to_string()]));
        assert!(!stale_table_failure(&["rust-lld: error: undefined symbol: memcpy".to_string()]));
    }

    #[test]
    fn regression_a_relink_pass_does_not_repeat_run_cargos_flags() {
        let mut base = Command::new("cargo");
        base.current_dir("/app").arg("build").env("A", "1").env_remove("B");
        let mut first = command_copy(&base);
        first.arg("--color=never");
        let second = command_copy(&base);
        let args: Vec<_> = second.get_args().collect();
        assert_eq!(args, ["build"], "the first pass's appended flag stays on the first pass");
        assert_eq!(second.get_current_dir(), Some(Path::new("/app")));
        let envs: Vec<_> = second.get_envs().collect();
        assert!(envs.contains(&("A".as_ref(), Some("1".as_ref()))), "{envs:?}");
        assert!(envs.contains(&("B".as_ref(), None)), "a removed variable stays removed: {envs:?}");
    }

    #[test]
    fn the_table_sits_beside_its_module() {
        assert_eq!(
            table_path(Path::new("/t/wasm32-unknown-unknown/debug/app.wasm")),
            Path::new("/t/wasm32-unknown-unknown/debug/app.remote-table.rs")
        );
    }
}

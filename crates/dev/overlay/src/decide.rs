//! The dev loop's decision: patch this save, or rebuild it?
//!
//! On a save the watcher has the new source. The build it is watching
//! left a descriptor set behind (see [`crate::archive`]). Together those
//! are enough to answer the question without starting a compiler — and
//! starting one is the thing worth avoiding, since a rebuild of a real
//! app is seconds and a patch is milliseconds.
//!
//! # The decision is conservative on purpose
//!
//! A save is OVERLAY-patchable only when EVERY one of these holds:
//!
//! 1. every changed file still parses;
//! 2. its [skeleton](runtime_macros_parse::file_skeleton) — the file
//!    with `ui!` bodies blanked — is byte-for-byte unchanged, so nothing
//!    outside a site moved;
//! 3. the file's `ui!` sites are the same sites, in the same order;
//! 4. every site whose descriptor changed diffs to a valid
//!    [`runtime_template::Patch`];
//! 5. the archive is the one this build produced.
//!
//! When (2), (3) or (4) fails the overlay is out, and the save asks the
//! hot-patch tier's question instead: is the file's SHAPE (everything
//! outside function bodies) unchanged? If so the edit is body-only —
//! a `ui!` literal becoming a variable, a nested `ui!` appearing inside
//! another's body — and a hot patch carries it, because it re-emits the
//! whole crate from source. If not, or if that cannot be proven, it
//! rebuilds. A file with both a patchable `ui!` edit and a logic edit
//! never takes the overlay, because (2) fails — and that is the case
//! worth being careful about: patching the label while skipping the
//! compiler that would have picked up the logic change is how a dev
//! loop starts lying about what is running.
//!
//! A session whose patch builder verifies additive patches (the web's)
//! asks one question more of a moved shape: did it move ONLY by new items
//! ([`decide_additive`], `runtime_macros_parse::additive`)? New code that
//! nothing existing can name changes no layout the process holds, so
//! those saves are hot patches too.
//!
//! The asymmetry is deliberate. A wrong REBUILD costs seconds. A wrong
//! PATCH means the screen and the source disagree with nothing to say
//! so, and every subsequent edit is reasoned about against a program
//! that is not there.

use std::collections::BTreeMap;
use std::path::Path;

use runtime_template::{diff, Edit};

use crate::archive::{ArchivedSite, DescriptorSet, FileDigest};

/// What to do with a save.
///
/// Three live outcomes and one fallback, cheapest first. See
/// [`crate::archive::FileDigest`] for what each one is decided on.
#[derive(Debug, Clone, PartialEq)]
pub enum Decision {
    /// Nothing changed that matters. No patch, no rebuild.
    Unchanged,
    /// Apply these patches; skip the compiler entirely.
    Patch(Vec<SitePatch>),
    /// Only function BODIES changed. Re-emit the user crate, link a
    /// patch dylib, rebind the jump table, re-run the mounted tree —
    /// all in the running process. Carries the files whose bodies
    /// moved, for the log.
    HotPatch(Vec<String>),
    /// Rebuild and respawn, for this reason.
    Rebuild(Reason),
}

/// One site's worth of edits, addressed by the key the compiled code
/// carries in its tags.
#[derive(Debug, Clone, PartialEq)]
pub struct SitePatch {
    pub site: u64,
    pub file: String,
    pub edits: Vec<Edit>,
}

/// Why a save could not be patched.
#[derive(Debug, Clone, PartialEq)]
pub enum Reason {
    /// There is no archived descriptor set to diff against — the first
    /// save of a session started before the overlay existed, or a
    /// `cargo clean`.
    NoArchive,
    /// A changed file is not in the archive: it is new, or it was not
    /// scanned (a file outside `src/`). A session that takes additive
    /// patches patches a new module, and ignores a file nothing declares;
    /// this is what it is left with: a file that may be a new target, or
    /// that a `#[path]` or `include!` the scan cannot see may read.
    UnknownFile { file: String },
    /// A changed file no longer parses. Mid-edit, almost always.
    DoesNotParse { file: String },
    /// Something outside the `ui!` bodies changed. This is the common
    /// one, and it covers every logic edit.
    CodeChanged { file: String },
    /// The file's SHAPE moved — a signature, a props struct, a
    /// `static`, a const's type, an attribute, the set of items. A hot patch cannot
    /// express this: the patch dylib is spliced into a process where
    /// every other crate is still the old build, so the two would
    /// disagree about layout. Only a rebuild is correct.
    ShapeChanged { file: String },
    /// A `stylesheet!` changed in a premint session. The shape ignores a
    /// value edit (it lands in function bodies), but premint generated
    /// the page's class names from the whole invocation at session start,
    /// so only a rebuild regenerates them.
    PremintStylesheet { file: String },
    /// A `const`'s VALUE changed (`item` labels it), and the crate reads
    /// that const somewhere a value outlives a patch: an array length or
    /// repeat count, a const generic argument, an enum discriminant, a
    /// `static` / `thread_local!` initializer, a `const fn`, an unknown
    /// macro, another const that is read there — or, in a premint
    /// session, a `stylesheet!` (see `runtime_macros_parse::consts`).
    /// Also when the crate has source the scan cannot see (`#[path]`,
    /// `include!`), since a read hidden there cannot be ruled out.
    ConstReadAtCompileTime { file: String, item: String },
    /// A LIBRARY crate of the app's workspace changed the body of a
    /// function its dependents compile themselves, from its metadata:
    /// a generic, `#[inline]`, `const`, `async` or `impl Trait` function,
    /// or a trait's default method (`runtime_macros_parse::downstream_bodies`)
    /// — or the VALUE of a `const` that reaches a dependent: one a
    /// dependent reads, or one such a body reads
    /// (`runtime_macros_parse::library_reach`). A patch re-emits the
    /// dependents against the BASE build's metadata, which still carries
    /// the old body, so their copies would stay old with nothing to say
    /// so. `item` names the function.
    DownstreamBody { file: String, item: String },
    /// The file's shape moved, the session takes additive patches, and
    /// this save is not one: an existing item changed, or a new one is
    /// of a kind that could change existing code (`why` says which; see
    /// `runtime_macros_parse::additive`).
    NotAdditive { file: String, why: String },
    /// An additive save introduces `name`, and `user` — a file of the
    /// crate, or of one that could see the name — already mentions an
    /// identifier it could resolve to. Existing code might now mean
    /// something else.
    AddedNameInUse { file: String, item: String, name: String, user: String },
    /// A crate the save edits mentions `name`, which an earlier patch of
    /// this base ADDED to `package`. The patch would compile the save
    /// against the base build's metadata, which does not have it.
    UsesAddedItem { file: String, package: String, name: String },
    /// A local package that is not a member of the app's cargo workspace
    /// — a `[patch]` pointing a dependency at a checkout. It is watched,
    /// so a save there rebuilds, but it is never patched: cargo builds it
    /// with the registry-dependency profile (`opt-level = 3` under
    /// `--dev-opt optimized`), where dependents inline its bodies.
    OutsideWorkspace { file: String },
}

impl std::fmt::Display for Reason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Reason::NoArchive => write!(f, "no descriptor set from this build"),
            Reason::UnknownFile { file } => write!(f, "{file} is not in this build"),
            Reason::DoesNotParse { file } => write!(f, "{file} does not parse"),
            Reason::CodeChanged { file } => write!(f, "{file} changed outside its `ui!` bodies"),
            Reason::ShapeChanged { file } => {
                write!(f, "{file} changed outside its function bodies {SINCE_LAST_BUILD}")
            }
            Reason::NotAdditive { file, why } => {
                write!(f, "{file} changed outside its function bodies {SINCE_LAST_BUILD}, and not only by adding items: {why}")
            }
            Reason::AddedNameInUse { file, item, name, user } => write!(
                f,
                "{file} adds `{item}`, whose name `{name}` {user} already mentions — existing code \
                 there could resolve to it"
            ),
            Reason::UsesAddedItem { file, package, name } => write!(
                f,
                "{file} uses `{name}`, which a patch added to {package} since the last build"
            ),
            Reason::PremintStylesheet { file } => write!(
                f,
                "{file} changed a `stylesheet!`, and this session preminted its class names"
            ),
            Reason::ConstReadAtCompileTime { file, item } => write!(
                f,
                "{file} changed the value of `{item}`, which is read at compile time (an array \
                 length, a const generic, an enum discriminant, a `static`, a `const fn`, a macro, \
                 or a premint stylesheet)"
            ),
            Reason::DownstreamBody { file, item } if is_const_label(item) => write!(
                f,
                "{file} changed the value of `{item}`, which the crates depending on it copy into \
                 their own code (they read it, or a generic / `#[inline]` body of its crate does)"
            ),
            Reason::DownstreamBody { file, item } => write!(
                f,
                "{file} changed the body of `{item}`, which the crates depending on it compile \
                 themselves (generic, `#[inline]`, `const`, `async` or `impl Trait`)"
            ),
            Reason::OutsideWorkspace { file } => write!(
                f,
                "{file} is in a local package outside the app's cargo workspace"
            ),
        }
    }
}

/// What a shape is compared against, for a message. After a fallback the
/// archive is that rebuild's, so an edit undone and made again reads as
/// moved against it, however the file compares with git.
const SINCE_LAST_BUILD: &str = "since the last build (not since git's last commit)";

/// Whether a `downstream_bodies` label names a const (`const N`,
/// `impl T::const N`, `trait T::const N`) rather than a function.
fn is_const_label(label: &str) -> bool {
    label.rsplit("::").next().is_some_and(|last| last.starts_with("const "))
}

/// One changed file, as the watcher sees it.
pub struct ChangedFile {
    /// Package-relative, `/`-separated — the spelling the archive uses.
    pub path: String,
    /// The file's new contents.
    pub text: String,
}

/// [`decide`], for a session that may be preminting its stylesheets.
///
/// With `premint` on, a save that would be a hot patch rebuilds instead
/// when it touched any `stylesheet!` — see [`Reason::PremintStylesheet`].
pub fn decide_with(
    archive: Option<&DescriptorSet>,
    changed: &[ChangedFile],
    premint: bool,
) -> Decision {
    decide_core(archive, changed, premint, false).0
}

/// One item an additive save adds, and the file it is in.
#[derive(Debug, Clone, PartialEq)]
pub struct FileAddition {
    pub file: String,
    pub addition: runtime_macros_parse::Addition,
}

/// [`decide_with`], for a session that takes ADDITIVE hot patches: a
/// save whose shape moved only by new items (see
/// `runtime_macros_parse::additive`), each of whose names is fresh in
/// this crate, is a [`Decision::HotPatch`] rather than a rebuild. The
/// additions come back beside the decision — empty unless the decision
/// is a hot patch that needs them — so the caller can check the names
/// against every crate that could see them.
///
/// Only a caller whose patch builder verifies an additive patch after
/// its replay may use this (`build_web::hotpatch_additive`).
pub fn decide_additive(
    archive: Option<&DescriptorSet>,
    changed: &[ChangedFile],
    premint: bool,
) -> (Decision, Vec<FileAddition>) {
    decide_core(archive, changed, premint, true)
}

fn decide_core(
    archive: Option<&DescriptorSet>,
    changed: &[ChangedFile],
    premint: bool,
    additive: bool,
) -> (Decision, Vec<FileAddition>) {
    let (decision, added) = decide_in(archive, changed, premint, additive);
    let (Decision::HotPatch(_), true, Some(archive)) = (&decision, premint, archive) else {
        return (decision, added);
    };
    for file in changed {
        // A new file was compared with nothing: a stylesheet in it is new.
        let recorded = match archive.files.get(&file.path) {
            Some(f) => f.sheets.clone(),
            None => crate::archive::sheets_digest(""),
        };
        if recorded != crate::archive::sheets_digest(&file.text) {
            return (Decision::Rebuild(Reason::PremintStylesheet { file: file.path.clone() }), Vec::new());
        }
    }
    (decision, added)
}

/// Decide what a save means.
///
/// Pure: no filesystem, no compiler, no clock. Everything it needs is in
/// the two arguments, which is what lets the decision table be tested
/// exhaustively without a build.
pub fn decide(archive: Option<&DescriptorSet>, changed: &[ChangedFile]) -> Decision {
    decide_in(archive, changed, false, false).0
}

/// [`decide`], knowing whether the session preminted its stylesheets —
/// which decides whether a const a `stylesheet!` reads was baked at
/// session start ([`const_value_rebuild`]).
fn decide_in(
    archive: Option<&DescriptorSet>,
    changed: &[ChangedFile],
    premint: bool,
    additive: bool,
) -> (Decision, Vec<FileAddition>) {
    let Some(archive) = archive else {
        return (Decision::Rebuild(Reason::NoArchive), Vec::new());
    };
    // A document from an older producer has no per-site keys or
    // ordinals, so nothing here can address a patch. Rebuilding
    // regenerates it in the current format.
    if archive.overlay_version != crate::archive::OVERLAY_VERSION {
        return (Decision::Rebuild(Reason::NoArchive), Vec::new());
    }

    // The archive's sites by file, in the ordinal order the producer
    // recorded — the same walk the on-save scan does.
    let mut by_file: BTreeMap<&str, Vec<&ArchivedSite>> = BTreeMap::new();
    for site in &archive.sites {
        by_file.entry(site.descriptor.site.file.as_ref()).or_default().push(site);
    }
    for sites in by_file.values_mut() {
        sites.sort_by_key(|s| s.ordinal);
    }

    let mut patches = Vec::new();
    // Files whose edit the overlay cannot carry but whose SHAPE did not
    // move — the subsecond tier. Collected rather than returned early
    // because a save can touch several files and the answer is the most
    // expensive one any of them needs.
    let mut body_only: Vec<String> = Vec::new();
    let mut added: Vec<FileAddition> = Vec::new();
    for file in changed {
        let Some(recorded) = archive.files.get(&file.path) else {
            if additive {
                continue; // Decided by what declares it, below.
            }
            return (Decision::Rebuild(Reason::UnknownFile { file: file.path.clone() }), Vec::new());
        };
        match decide_file(archive, &by_file, recorded, file, additive) {
            FileOutcome::Unchanged => {}
            FileOutcome::Patches(mut site_patches) => patches.append(&mut site_patches),
            FileOutcome::BodyOnly => body_only.push(file.path.clone()),
            FileOutcome::Additive(additions) => {
                body_only.push(file.path.clone());
                added.extend(additions.into_iter().map(|addition| FileAddition { file: file.path.clone(), addition }));
            }
            FileOutcome::Rebuild(why) => return (Decision::Rebuild(why), Vec::new()),
        }
    }
    if additive {
        if let Some(why) = decide_new_files(archive, changed, &mut body_only, &mut added) {
            return (Decision::Rebuild(why), Vec::new());
        }
    }
    if let Some(why) = added_name_in_use(archive, &added) {
        return (Decision::Rebuild(why), Vec::new());
    }

    // Most expensive outcome wins. A save that edits a literal in one
    // file and a body in another needs the compiler either way, and the
    // hot patch carries the literal along — applying the overlay patch
    // as well would address the pre-patch binary's site keys.
    if !body_only.is_empty() {
        if let Some(why) = const_value_rebuild(archive, changed, &body_only, premint) {
            return (Decision::Rebuild(why), Vec::new());
        }
        (Decision::HotPatch(body_only), added)
    } else if patches.is_empty() {
        (Decision::Unchanged, Vec::new())
    } else {
        (Decision::Patch(patches), Vec::new())
    }
}

/// The files an additive save's `mod name;` lines bring in, each checked
/// as a module nothing existing can see: `additions` against an empty
/// outline. Each joins `body_only` and `added`, so its items are checked
/// and it is named as a file of the patch.
///
/// A file that was not declared is not compiled, so it needs nothing until
/// a `mod` line brings it in; the save that adds the line reads it. The
/// exceptions rebuild ([`Reason::UnknownFile`]): a file cargo may build by
/// itself, and any crate with a `#[path]` or `include!` that could read it.
fn decide_new_files(
    archive: &DescriptorSet,
    changed: &[ChangedFile],
    body_only: &mut Vec<String>,
    added: &mut Vec<FileAddition>,
) -> Option<Reason> {
    let mut declared: Vec<String> = Vec::new();
    let mut at = 0;
    while at < added.len() {
        let parent = added[at].file.clone();
        let decl = added[at].addition.declares.clone();
        at += 1;
        let Some(decl) = decl else { continue };
        let candidates = module_file_candidates(&parent, &decl);
        let Some(file) = changed.iter().find(|f| candidates.contains(&f.path)) else {
            return Some(Reason::NotAdditive {
                file: parent,
                why: format!("`mod {};` names a file that does not exist ({})", decl.name, candidates[0]),
            });
        };
        if declared.contains(&file.path) {
            continue;
        }
        declared.push(file.path.clone());
        match runtime_macros_parse::additions(&[], &file.text, &crate::archive::outline_digest) {
            Ok(additions) => {
                if !body_only.contains(&file.path) {
                    body_only.push(file.path.clone());
                }
                added.extend(additions.into_iter().map(|addition| FileAddition { file: file.path.clone(), addition }));
            }
            Err(why) => return Some(Reason::NotAdditive { file: file.path.clone(), why }),
        }
    }
    let unreadable_source = archive.files.values().any(|f| f.consts.opaque);
    for file in changed {
        if archive.files.contains_key(&file.path) || declared.contains(&file.path) {
            continue;
        }
        let cargo_target = !file.path.starts_with("src/")
            || file.path.starts_with("src/bin/")
            || matches!(file.path.as_str(), "src/lib.rs" | "src/main.rs");
        if cargo_target || unreadable_source {
            return Some(Reason::UnknownFile { file: file.path.clone() });
        }
    }
    None
}

/// Where rustc looks for `decl`, declared in the file `parent`: `name.rs`
/// or `name/mod.rs`, in the directory the parent's module owns plus the
/// inline modules around the line.
pub(crate) fn module_file_candidates(parent: &str, decl: &runtime_macros_parse::ModDecl) -> [String; 2] {
    let mut dir = module_dir(parent);
    for segment in decl.scope.split("::").filter(|s| !s.is_empty()) {
        dir.push_str(segment);
        dir.push('/');
    }
    [format!("{dir}{}.rs", decl.name), format!("{dir}{}/mod.rs", decl.name)]
}

/// The first name an additive save introduces that a file it can reach
/// — as the running build compiled it — already mentions. Code that
/// mentions a name could resolve to the new item instead of what it
/// resolved to before (a glob import shadowed, a prelude item shadowed),
/// so the save rebuilds. A file the scan could not lex mentions
/// everything. A private name reaches its own module only
/// ([`module_files`]); any other, the whole crate. A file that defines the
/// name itself is not in use (`runtime_macros_parse::local_items`).
pub(crate) fn added_name_in_use(archive: &DescriptorSet, added: &[FileAddition]) -> Option<Reason> {
    for a in added {
        for name in &a.addition.names {
            for (path, recorded) in &archive.files {
                if name.reach == runtime_macros_parse::Reach::Module && !module_files(&a.file, path) {
                    continue;
                }
                // An item the file defines itself comes before any glob, so
                // its mentions of that name cannot resolve to this one.
                let shadowed = !name.prefix
                    && a.addition.binds.get(&name.name).is_some_and(|binds| {
                        recorded.locals.get(&name.name).is_some_and(|local| binds.shadowed_by(*local, &name.name))
                    });
                let hit = !shadowed
                    && match &recorded.idents {
                        None => true,
                        Some(idents) => idents.iter().any(|i| name.collides_with(i)),
                    };
                if hit {
                    return Some(Reason::AddedNameInUse {
                        file: a.file.clone(),
                        item: a.addition.label.clone(),
                        name: name.name.clone(),
                        user: path.clone(),
                    });
                }
            }
        }
    }
    None
}

/// What ONE changed file needs, before the save's files are combined.
enum FileOutcome {
    /// Same bytes, or a change no descriptor sees.
    Unchanged,
    /// Overlay patches for this file's sites.
    Patches(Vec<SitePatch>),
    /// Not expressible as an overlay patch, but only function bodies
    /// moved: the hot-patch tier.
    BodyOnly,
    /// Bodies moved, and the shape moved only by these new items: the
    /// hot-patch tier too, in a session that takes additive patches.
    Additive(Vec<runtime_macros_parse::Addition>),
    Rebuild(Reason),
}

fn decide_file(
    archive: &DescriptorSet,
    by_file: &BTreeMap<&str, Vec<&ArchivedSite>>,
    recorded: &FileDigest,
    file: &ChangedFile,
    additive: bool,
) -> FileOutcome {
    if recorded.content == crate::archive::digest(file.text.as_bytes()) {
        return FileOutcome::Unchanged;
    }
    // Only server code moved — a `#[server]` body, a
    // `cfg(feature = "server")` helper. The client program does not
    // contain it, so there is nothing to patch and nothing to rebuild;
    // the server's own watcher restarts the server. The archive is left
    // as it was (an `Unchanged` save is not advanced), which still
    // describes what the page runs.
    if !recorded.client.is_empty() && recorded.client == crate::archive::client_digest(&file.text) {
        return FileOutcome::Unchanged;
    }

    let Ok(sites) = runtime_macros_parse::sites_in_file(&archive.package, &file.path, &file.text)
    else {
        return FileOutcome::Rebuild(Reason::DoesNotParse { file: file.path.clone() });
    };
    let skeleton =
        crate::archive::digest(runtime_macros_parse::skeleton_of(&file.text, &sites).as_bytes());
    if skeleton != recorded.skeleton {
        // Something outside the `ui!` bodies moved, so the overlay is
        // out. Its sites are not diffed: a hot patch re-emits the whole
        // crate from source, so every literal in this file arrives with
        // it, and diffing would only risk a patch addressed at keys the
        // patched binary no longer carries.
        return body_only_or_rebuild(recorded, file, additive);
    }

    // Match by ORDINAL, not by site key. A body gaining a line moves
    // every site below it, which re-keys them — but the running binary
    // still carries the OLD keys, and the file still has the same sites
    // in the same order. Matching by position lets those saves patch;
    // keying by position alone made them all rebuild.
    //
    // The ordinal set changing means a site was added or removed — with
    // the skeleton unchanged, that is a `ui!` nested inside another
    // site's body. A new site has no compiled tag for an overlay patch to
    // address, but it is still an edit inside a function body, so it is
    // the hot-patch tier's to take if the shape agrees.
    let archived = by_file.get(file.path.as_str()).cloned().unwrap_or_default();
    if archived.len() != sites.len() {
        return body_only_or_rebuild(recorded, file, additive);
    }
    let mut patches = Vec::new();
    for (before, mut site) in archived.iter().zip(sites) {
        let code = crate::archive::digest(site.code.as_bytes());
        // A site this save cannot parse, or one this build could not
        // describe, has nothing to diff — and it is not a hot patch
        // either: a `ui!` body that does not parse is a body that does
        // not compile, so the patch build would only fail on it.
        let Some(ui) = site.ui.as_mut() else {
            return FileOutcome::Rebuild(Reason::DoesNotParse { file: file.path.clone() });
        };
        if before.descriptor.nodes.is_empty() && before.descriptor.roots.is_empty() {
            return FileOutcome::Rebuild(Reason::DoesNotParse { file: file.path.clone() });
        }
        // Describe under the ARCHIVED site id, so the diff compares two
        // versions of one site rather than refusing them as two
        // different sites — and so the patch is addressed to the key the
        // compiled code carries.
        let Ok(after) = runtime_macros_parse::describe(before.descriptor.site.clone(), ui) else {
            // The two numbering walks disagreed — a bug in this crate's
            // own pass, not in the author's code. The overlay cannot
            // address this site; a compiler can.
            return body_only_or_rebuild(recorded, file, additive);
        };
        match diff(&before.descriptor, &after) {
            // The descriptors agree. That means "nothing changed" only if
            // the source agrees too: an edit the descriptor does not record
            // is still an edit, and answering it "unchanged" leaves the
            // page on the old code with nothing to say so.
            Ok(patch) if patch.edits.is_empty() => {
                if code != before.code {
                    return body_only_or_rebuild(recorded, file, additive);
                }
            }
            Ok(patch) => patches.push(SitePatch {
                site: before.key,
                file: file.path.clone(),
                edits: patch.edits.into_owned(),
            }),
            // The differ refuses what a patch cannot express: a static
            // slot turning dynamic (`{ "Title" }` → `{ title }`), a
            // literal becoming a closure. That is new CODE inside a
            // function body — the hot-patch tier's case, not a rebuild's,
            // when nothing outside the bodies moved.
            Err(_) => return body_only_or_rebuild(recorded, file, additive),
        }
    }
    FileOutcome::Patches(patches)
}

/// The hot-patch tier's question, for a file the overlay cannot carry:
/// did anything outside its FUNCTION bodies move?
///
/// This is the safety boundary, not an optimization. Routing a shape
/// change into a patch would splice code with a new layout into a
/// process that still holds the old one everywhere else — silent
/// corruption rather than a stale screen. So anything this cannot prove
/// is body-only rebuilds: a shape that moved is `ShapeChanged`, and a
/// file whose shape cannot be computed is `DoesNotParse`.
///
/// With `additive` on, a moved shape gets one more question: did it move
/// ONLY by new items (`runtime_macros_parse::additions`)? Those patch —
/// the crate-wide freshness of their names is [`added_name_in_use`]'s
/// check, and what source cannot show is the patch builder's.
fn body_only_or_rebuild(recorded: &FileDigest, file: &ChangedFile, additive: bool) -> FileOutcome {
    let Some(shape) = runtime_macros_parse::shape_of(&file.text) else {
        return FileOutcome::Rebuild(Reason::DoesNotParse { file: file.path.clone() });
    };
    if crate::archive::digest(shape.as_bytes()) == recorded.shape {
        return FileOutcome::BodyOnly;
    }
    if !additive {
        return FileOutcome::Rebuild(Reason::ShapeChanged { file: file.path.clone() });
    }
    let not_additive = |why: String| FileOutcome::Rebuild(Reason::NotAdditive { file: file.path.clone(), why });
    let Some(outline) = &recorded.outline else {
        return not_additive("this build could not outline the file".into());
    };
    let old: Vec<runtime_macros_parse::OutlineEntry> = outline.iter().map(Into::into).collect();
    match runtime_macros_parse::additions(&old, &file.text, &crate::archive::outline_digest) {
        // Every item matches, yet the shape moved: something outside the
        // items did (an inner attribute, `#![…]`).
        Ok(added) if added.is_empty() => FileOutcome::Rebuild(Reason::ShapeChanged { file: file.path.clone() }),
        Ok(added) => FileOutcome::Additive(added),
        Err(why) => not_additive(why),
    }
}

/// Whether `other` is a file of the module `file` defines, or of one of
/// its submodules: where a private item of `file` is visible. `src/a.rs`
/// is module `a`, whose submodules live under `src/a/`; `lib.rs`,
/// `main.rs` and `mod.rs` define the module of their directory. (A
/// `#[path]` module elsewhere is not followed: the const check already
/// treats such a crate as unreadable, and here the miss would only be a
/// child declared outside its parent's directory.)
fn module_files(file: &str, other: &str) -> bool {
    if other == file {
        return true;
    }
    other.starts_with(&module_dir(file))
}

/// The directory holding the files of the module `file` defines:
/// `src/a/` for `src/a.rs`, and for `lib.rs`, `main.rs` and `mod.rs` the
/// directory they sit in.
fn module_dir(file: &str) -> String {
    let (dir, stem) = match file.rsplit_once('/') {
        Some((dir, name)) => (dir, name.strip_suffix(".rs").unwrap_or(name)),
        None => ("", file.strip_suffix(".rs").unwrap_or(file)),
    };
    if matches!(stem, "lib" | "main" | "mod") {
        if dir.is_empty() { String::new() } else { format!("{dir}/") }
    } else if dir.is_empty() {
        format!("{stem}/")
    } else {
        format!("{dir}/{stem}/")
    }
}

/// The half of the hot-patch question the shape no longer answers: did
/// a body-only file move a `const`'s VALUE that the crate reads at compile
/// time?
///
/// The shape blanks const initializers, so `const HEADLINE: &str = "…"`
/// can be a hot patch: every function body of the crate is re-emitted
/// and sees the new value. A value that also went into a type, a layout
/// or a `static` did NOT get re-emitted with it — the framework's
/// instantiations over that type, the static's storage — so if any
/// edited const can reach one of those, this rebuilds. The reach is the
/// whole CRATE's (a const in `consts.rs` sizing an array in `grid.rs`),
/// from every archived file's facts, with the save's files replaced by
/// their new ones. See `runtime_macros_parse::consts` for the rule.
fn const_value_rebuild(
    archive: &DescriptorSet,
    changed: &[ChangedFile],
    body_only: &[String],
    premint: bool,
) -> Option<Reason> {
    let now: BTreeMap<&str, crate::archive::ConstDigest> = changed
        .iter()
        .map(|f| (f.path.as_str(), crate::archive::ConstDigest::of(&f.text)))
        .collect();
    let mut edited: Vec<(&str, &str, &str)> = Vec::new(); // (file, label, name)
    for path in body_only {
        let (Some(new), Some(recorded)) = (now.get(path.as_str()), archive.files.get(path)) else {
            continue;
        };
        for (label, (name, value)) in &new.values {
            if recorded.consts.values.get(label).map(|(_, v)| v) != Some(value) {
                edited.push((path, label, name));
            }
        }
    }
    let first = edited.first()?;
    let uses: Vec<runtime_macros_parse::ConstFacts> = archive
        .files
        .iter()
        .map(|(path, recorded)| now.get(path.as_str()).unwrap_or(&recorded.consts).uses())
        // A new file can read the edited const too.
        .chain(now.iter().filter(|(path, _)| !archive.files.contains_key(**path)).map(|(_, new)| new.uses()))
        .collect();
    let rebuild = |(file, label, _): &(&str, &str, &str)| Reason::ConstReadAtCompileTime {
        file: file.to_string(),
        item: label.to_string(),
    };
    let Some(reach) = runtime_macros_parse::compile_time_reach(&uses, premint) else {
        return Some(rebuild(first));
    };
    edited.iter().find(|(_, _, name)| reach.contains(*name)).map(rebuild)
}

/// Fold a decided save back into the archive, so the NEXT save is
/// decided against what is actually running.
///
/// Call it after the save's patch has been APPLIED — an overlay patch
/// sent, or a hot patch pushed. A rebuild regenerates the archive from
/// source instead, which is also what drops every staged patch. What
/// "running" means differs by tier, so this re-derives the save's
/// decision (it is pure, and the archive has not moved since the caller
/// decided) and advances accordingly:
///
/// - **Overlay patch** (or a save no descriptor sees): the DESCRIPTORS
///   move forward, the KEYS stay. The binary still carries the keys it
///   was compiled with, and no overlay patch changes them — a `ui!` body
///   gaining a line re-keys every site below it in source, but not in
///   the binary. Without this, a second edit to the same literal would
///   diff against the original and re-send an edit that is already
///   applied — harmless once, wrong the moment the two edits are not the
///   same shape.
/// - **Hot patch**: every changed file's sites are re-derived from the
///   new source, KEYS included. The patch re-emitted the crate, and the
///   remounted tree is built by the patched code, whose tags carry the
///   keys of the source it was compiled from. Keeping the old keys would
///   address the next literal edit at a site the running tree no longer
///   has whenever the hot patch shifted a line (a `let` added above a
///   `ui!`), and keeping the old SITE LIST would leave a `ui!` the patch
///   added with no archived site at all.
///
/// What this cannot do is re-key a file the save did NOT touch: a hot
/// patch re-emits those too, and one whose sites moved since the last
/// full scan (an earlier overlay patch that grew a `ui!` body, say) is
/// re-keyed in the binary but not here. The exact fix for that is the
/// one the runtime-server host already uses — re-scan the crate
/// ([`crate::scan_crate`]) after a hot patch lands, instead of calling
/// this.
pub fn advance_archive(archive: &mut DescriptorSet, changed: &[ChangedFile]) {
    // A file the archive lacks is nothing the running build compiled; it
    // says nothing about what this save did to the rest.
    let changed: Vec<ChangedFile> = changed
        .iter()
        .filter(|f| archive.files.contains_key(&f.path))
        .map(|f| ChangedFile { path: f.path.clone(), text: f.text.clone() })
        .collect();
    let changed = &changed[..];
    let rekey = match decide(Some(archive), changed) {
        Decision::HotPatch(_) => true,
        Decision::Patch(_) | Decision::Unchanged => false,
        // Nothing was applied, so nothing is running that the archive
        // does not already describe. The caller rebuilds and re-scans.
        Decision::Rebuild(_) => return,
    };
    for file in changed {
        let Ok(sites) =
            runtime_macros_parse::sites_in_file(&archive.package, &file.path, &file.text)
        else {
            continue;
        };
        let skeleton =
            crate::archive::digest(runtime_macros_parse::skeleton_of(&file.text, &sites).as_bytes());
        archive.files.insert(
            file.path.clone(),
            FileDigest {
                content: crate::archive::digest(file.text.as_bytes()),
                skeleton,
                shape: crate::archive::digest(
                    runtime_macros_parse::shape_of(&file.text)
                        .unwrap_or_else(|| file.text.clone())
                        .as_bytes(),
                ),
                sheets: crate::archive::sheets_digest(&file.text),
                downstream: crate::archive::downstream_digests(&file.text),
                consts: crate::archive::ConstDigest::of(&file.text),
                client: crate::archive::client_digest(&file.text),
                outline: crate::archive::outline_of(&file.text),
                idents: crate::archive::idents_of(&file.text),
                locals: runtime_macros_parse::local_items(&file.text),
            },
        );
        if rekey {
            rekey_file(archive, &file.path, sites);
        } else {
            advance_descriptors(archive, &file.path, sites);
        }
    }
}

/// The overlay half of [`advance_archive`]: new descriptors, old keys.
fn advance_descriptors(
    archive: &mut DescriptorSet,
    path: &str,
    sites: Vec<runtime_macros_parse::Site>,
) {
    for (ordinal, mut site) in sites.into_iter().enumerate() {
        let Some(ui) = site.ui.as_mut() else { continue };
        let Some(slot) = archive
            .sites
            .iter_mut()
            .find(|s| s.descriptor.site.file == path && s.ordinal == ordinal as u32)
        else {
            continue;
        };
        // Describe under the archived site id and keep `key` untouched.
        // The DESCRIPTOR moves forward so the next save diffs against
        // what is running; the KEY must not, because it is what the
        // compiled binary's tags say and no overlay patch changes that.
        let Ok(after) = runtime_macros_parse::describe(slot.descriptor.site.clone(), ui) else {
            continue;
        };
        slot.descriptor = after;
        slot.code = crate::archive::digest(site.code.as_bytes());
    }
}

/// The hot-patch half of [`advance_archive`]: the file's sites exactly
/// as a fresh scan of the new source would record them.
///
/// Replaces the file's whole site list, in place, so the archive keeps
/// its file-then-document order. A site that cannot be described is
/// recorded with an empty descriptor, as the producer does — never with
/// the previous build's, which would describe a site the patched code
/// no longer builds.
fn rekey_file(archive: &mut DescriptorSet, path: &str, sites: Vec<runtime_macros_parse::Site>) {
    let fresh: Vec<ArchivedSite> = sites
        .into_iter()
        .enumerate()
        .map(|(ordinal, mut site)| {
            let key = site.id.key();
            let code = crate::archive::digest(site.code.as_bytes());
            let descriptor = site
                .ui
                .as_mut()
                .and_then(|ui| runtime_macros_parse::describe(site.id.clone(), ui).ok())
                .unwrap_or_else(|| crate::archive::empty_descriptor(site.id.clone()));
            ArchivedSite { key, ordinal: ordinal as u32, descriptor, code }
        })
        .collect();
    let at = archive
        .sites
        .iter()
        .position(|s| s.descriptor.site.file == path)
        .unwrap_or(archive.sites.len());
    archive.sites.retain(|s| s.descriptor.site.file != path);
    let at = at.min(archive.sites.len());
    archive.sites.splice(at..at, fresh);
}

/// The payload the delivery side ships, in both dev shapes.
///
/// `wire::WireOverlayPatch`'s JSON shape, spelled here rather than by
/// depending on `wire`: this crate is the WATCHER, and taking a
/// protocol dependency to emit four fields would couple the file
/// watcher to the dev-server's wire crate for no gain. The shape is
/// pinned by a test that decodes it as the real type.
pub fn wire_payload(patch: &SitePatch) -> serde_json::Value {
    serde_json::json!({
        "site": patch.site,
        "edits": patch.edits,
    })
}

/// Read the newest descriptor set a build left under `project_root`.
///
/// Newest by modification time: a build writes one file per content
/// hash, so several can accumulate over a session and the most recent is
/// the one the running binary was built from.
pub fn load_archive(project_root: &Path, app: &str) -> Option<DescriptorSet> {
    load_archive_from(&crate::archive::overlay_dir(project_root, app))
}

/// [`load_archive`], from a directory — a workspace library crate's
/// archives live in a directory of their own inside the app's (see
/// [`crate::archive::crate_overlay_dir`]).
pub fn load_archive_from(dir: &Path) -> Option<DescriptorSet> {
    let mut newest: Option<(std::time::SystemTime, std::path::PathBuf)> = None;
    for entry in std::fs::read_dir(dir).ok()?.flatten() {
        let path = entry.path();
        if path.extension().is_none_or(|e| e != "json") {
            continue;
        }
        let Ok(modified) = entry.metadata().and_then(|m| m.modified()) else {
            continue;
        };
        if newest.as_ref().is_none_or(|(t, _)| modified > *t) {
            newest = Some((modified, path));
        }
    }
    let (_, path) = newest?;
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) const APP: &str = r#"
use runtime_core::*;

fn count() -> i32 {
    1
}

#[component]
fn Screen() -> Element {
    ui! {
        view() {
            text { "hello" }
        }
    }
}
"#;

    /// Build an archive the way a real build does: scan a crate on disk.
    /// A real directory rather than a synthesized `DescriptorSet`,
    /// because the decision compares against what the PRODUCER wrote and
    /// a hand-built archive could agree with a decision that the real one
    /// would not.
    pub(super) fn archive_of(source: &str) -> (tempfile::TempDir, DescriptorSet) {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(
            dir.path().join("Cargo.toml"),
            "[package]\nname = \"decide-fixture\"\nversion = \"0.1.0\"\n",
        )
        .unwrap();
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        std::fs::write(dir.path().join("src/app.rs"), source).unwrap();
        let set = crate::archive::scan_crate(dir.path()).expect("scan");
        (dir, set)
    }

    pub(super) fn changed(text: &str) -> Vec<ChangedFile> {
        vec![ChangedFile { path: "src/app.rs".into(), text: text.to_string() }]
    }

    // --- the decision table ------------------------------------------

    /// The user's site, verbatim in shape: CrewForge's search dialog, a
    /// `Field` whose placeholder is `Some("….".to_string())`, inside a
    /// `ui!` nested in the dialog's `content = move || { … }` prop.
    fn search_dialog(placeholder: &str) -> String {
        format!(
            r#"
use runtime_core::*;

#[component]
fn SearchDialog() -> Element {{
    ui! {{
        Dialog(
            open = open,
            width = 560.0,
            content = move || {{
                let on_change = on_change.clone();
                ui! {{
                    view {{
                        Field(
                            value = text,
                            on_change = on_change.clone(),
                            placeholder = {placeholder},
                            size = FieldSize::Lg,
                        )
                        Divider()
                    }}
                }}
            }},
        )
    }}
}}
"#
        )
    }

    /// Regression: the user's edit — the placeholder's literal, inside
    /// `Some(….to_string())`, in a `ui!` nested in a closure prop — was a
    /// 49 s hot patch. Two causes: the outer site recorded the closure's
    /// whole text, nested `ui!` included, so the inner edit read as the
    /// outer's code changing; and the wrapped literal was a slot with no
    /// literal recorded. It is an overlay patch now, addressed to the
    /// INNER site, carrying the string inside the wrapper.
    #[test]
    fn regression_the_users_wrapped_placeholder_edit_is_an_overlay_patch() {
        let before = search_dialog(r#"Some(
                                "Search projects, headings, people...".to_string(),
                            )"#);
        let after = search_dialog(r#"Some(
                                "Search everything...".to_string(),
                            )"#);
        let (_d, archive) = archive_of(&before);
        match decide(Some(&archive), &changed(&after)) {
            Decision::Patch(patches) => {
                assert_eq!(patches.len(), 1, "{patches:?}");
                let inner = archive.sites.iter().find(|s| s.ordinal == 1).expect("nested site");
                assert_eq!(patches[0].site, inner.key, "addressed to the nested site");
                assert_eq!(
                    patches[0].edits,
                    vec![runtime_template::Edit::SetProp {
                        node: 1,
                        name: "placeholder".into(),
                        value: runtime_template::LiteralValue::Str("Search everything...".into()),
                    }]
                );
            }
            other => panic!("expected an overlay patch, got {other:?}"),
        }
    }

    /// A screen of idea-ui components, the shape the user edits most.
    fn idea_ui_screen(content: &str, label: &str) -> String {
        format!(
            r#"
use runtime_core::*;

#[component]
fn Screen() -> Element {{
    ui! {{
        view() {{
            Typography(content = {content}, kind = TypographyKind::H1)
            Button(label = {label}, on_click = move || save())
        }}
    }}
}}
"#
        )
    }

    /// Regression: `Typography(content = "…")` / `Button(label = "…")`
    /// literal edits decide as overlay patches addressed to the
    /// COMPONENT node, by prop name — which is what the runtime's live
    /// cells (`runtime_vocabulary::overlay::cells`) are registered under.
    /// The decider needs no knowledge of the prop's type: a prop the
    /// component declared `#[prop(static)]` gets the same patch, and the
    /// runtime reports it as waiting instead of applying it.
    #[test]
    fn regression_component_prop_literal_edits_are_overlay_patches() {
        let before = idea_ui_screen(r#""Hello""#, r#""Save""#);
        let (_d, archive) = archive_of(&before);

        let after = idea_ui_screen(r#""Hello, world""#, r#""Save changes""#);
        match decide(Some(&archive), &changed(&after)) {
            Decision::Patch(patches) => {
                assert_eq!(patches.len(), 1, "{patches:?}");
                assert_eq!(
                    patches[0].edits,
                    vec![
                        runtime_template::Edit::SetProp {
                            node: 1,
                            name: "content".into(),
                            value: runtime_template::LiteralValue::Str("Hello, world".into()),
                        },
                        runtime_template::Edit::SetProp {
                            node: 2,
                            name: "label".into(),
                            value: runtime_template::LiteralValue::Str("Save changes".into()),
                        },
                    ]
                );
            }
            other => panic!("expected an overlay patch, got {other:?}"),
        }

        // The wrapped spellings the cells convert too.
        let before = idea_ui_screen(r#""a".to_string()"#, r#"String::from("b")"#);
        let (_d, archive) = archive_of(&before);
        let after = idea_ui_screen(r#""c".to_string()"#, r#"String::from("d")"#);
        assert!(
            matches!(decide(Some(&archive), &changed(&after)), Decision::Patch(p) if p[0].edits.len() == 2),
            "a wrapped component-prop literal is an overlay patch"
        );
    }

    /// The same site with the WRAPPER changed is code: it goes to the
    /// compiler. And a real code change in the nested closure (outside
    /// the nested `ui!`) still counts against the outer site.
    #[test]
    fn a_changed_wrapper_or_closure_code_is_still_a_hot_patch() {
        let before = search_dialog(r#"Some("a".to_string())"#);
        let (_d, archive) = archive_of(&before);
        let rewrapped = search_dialog(r#"Some(String::from("a"))"#);
        assert!(matches!(decide(Some(&archive), &changed(&rewrapped)), Decision::HotPatch(_)));
        let closure_code = before.replace("on_change.clone();\n", "on_change.clone(); log();\n");
        assert_ne!(closure_code, before);
        assert!(matches!(decide(Some(&archive), &changed(&closure_code)), Decision::HotPatch(_)));
    }

    fn screen(body: &str) -> String {
        format!("use runtime_core::*;\n\n#[component]\nfn Screen() -> Element {{\n    ui! {{ {body} }}\n}}\n")
    }

    fn decide_edit(before: &str, after: &str) -> Decision {
        let (_d, archive) = archive_of(&screen(before));
        decide(Some(&archive), &changed(&screen(after)))
    }

    /// Regression (#4042): a node with a trailing `.method(…)` chain was
    /// described as a blank, so an edit to any of its literals was
    /// answered "nothing changed". Behind a chain that only hands out the
    /// handle, a literal is still an overlay edit, on the node's own tag.
    #[test]
    fn regression_a_literal_on_a_bound_node_is_an_overlay_patch_4042() {
        for (before, after, name) in [
            (r#"view { text { "a" }.bind(r) }.bind(w)"#, r#"view { text { "b" }.bind(r) }.bind(w)"#, "content"),
            (r#"view { button(label = "a", on_click = go).bind(r) }"#, r#"view { button(label = "b", on_click = go).bind(r) }"#, "label"),
            (r#"view { view(test_id = "a") { }.on_mount(f) }"#, r#"view { view(test_id = "b") { }.on_mount(f) }"#, "test_id"),
        ] {
            match decide_edit(before, after) {
                Decision::Patch(p) => assert_eq!(
                    p[0].edits,
                    vec![runtime_template::Edit::SetProp {
                        node: 1,
                        name: name.into(),
                        value: runtime_template::LiteralValue::Str("b".into()),
                    }],
                    "{after}"
                ),
                other => panic!("{after}: expected an overlay patch, got {other:?}"),
            }
        }
    }

    /// Regression (#4042): everything else in a `ui!` body the descriptor
    /// left out. Each of these edits was "nothing changed"; each is code,
    /// so it takes the compiler.
    #[test]
    fn regression_no_edit_inside_a_ui_body_is_unchanged_4042() {
        for (before, after) in [
            // The chain itself, and a literal it could override.
            (r#"text { "a" }.bind(r)"#, r#"text { "a" }.bind(q)"#),
            (r#"text { "a" }"#, r#"text { "a" }.bind(r)"#),
            (r#"text { "a" }.bind(r)"#, r#"text { "a" }"#),
            (r#"text { "a" }.a11y_label("x")"#, r#"text { "b" }.a11y_label("x")"#),
            (r#"text { "a b" }.a11y_label("x")"#, r#"text { "ab" }.a11y_label("x")"#),
            (r#"Card(title = "a").wrap()"#, r#"Card(title = "b").wrap()"#),
            (r#"Card(title = Some("a".to_string())).wrap()"#, r#"Card(title = Some("b".to_string())).wrap()"#),
            (r#"view { text { "a" } }.bind(r)"#, r#"scroll_view { text { "a" } }.bind(r)"#),
            // Control flow: patterns, guards, chains, which branch.
            (r#"for a in xs { text { "x" } }"#, r#"for (_, a) in xs { text { "x" } }"#),
            (r#"for a in xs { text { "x" } }.style(s)"#, r#"for a in xs { text { "x" } }.style(t)"#),
            (r#"for a in xs, key = String::from("a") { text { "x" } }"#, r#"for a in xs, key = String::from("b") { text { "x" } }"#),
            (r#"match m { A => { text { "x" } } _ => { text { "y" } } }"#, r#"match m { B => { text { "x" } } _ => { text { "y" } } }"#),
            (r#"match m { A if p => { text { "x" } } _ => { text { "y" } } }"#, r#"match m { A if q => { text { "x" } } _ => { text { "y" } } }"#),
            (r#"if c { text { "x" } text { "y" } } else { }"#, r#"if c { text { "x" } } else { text { "y" } }"#),
            // A child list no tagged node owns.
            (r#"if c { text { "x" } }"#, r#"if c { text { "x" } text { "y" } }"#),
            // Expressions with a literal in them.
            (r#"view { { String::from("a") } }"#, r#"view { { String::from("b") } }"#),
            (r#"text { format!("a b") }"#, r#"text { format!("ab") }"#),
            (r#"button(label = "x", on_click = save(n) => out)"#, r#"button(label = "x", on_click = save(n) => other)"#),
        ] {
            assert_eq!(
                decide_edit(before, after),
                Decision::HotPatch(vec!["src/app.rs".into()]),
                "{before}\n  -> {after}"
            );
        }
    }

    /// The backstop (#4042): when the descriptors agree and the site's
    /// source does not, the descriptor has a gap, and the answer is the
    /// compiler. Simulated by an archive whose recorded source differs.
    /// Reformatting alone is still no change.
    #[test]
    fn a_site_whose_source_moved_is_never_unchanged() {
        let src = screen(r#"view { text { "a" }.bind(r) }"#);
        let (_d, mut archive) = archive_of(&src);
        let reformatted = src.replace("view { text", "view {\n        // a comment\n        text");
        assert_ne!(reformatted, src);
        assert_eq!(decide(Some(&archive), &changed(&reformatted)), Decision::Unchanged);
        archive.sites[0].code = crate::archive::digest(b"something the descriptor does not record");
        assert_eq!(
            decide(Some(&archive), &changed(&reformatted)),
            Decision::HotPatch(vec!["src/app.rs".into()])
        );
    }

    /// Regression: a slot whose CODE changed (`x.clone()` → `y.clone()`)
    /// moved nothing in the descriptor, and the save was decided
    /// `Unchanged` — dropped, with the page still showing the old value.
    #[test]
    fn regression_a_slots_code_change_is_not_dropped_as_unchanged() {
        let before = search_dialog("Some(x.clone())");
        let (_d, archive) = archive_of(&before);
        assert!(matches!(
            decide(Some(&archive), &changed(&search_dialog("Some(y.clone())"))),
            Decision::HotPatch(_)
        ));
    }

    const SHEETED: &str = r#"
use runtime_core::*;

stylesheet! {
    pub Banner<()> {
        base(_t) { padding: 8 }
        variant tone {
            #[default]
            calm(_t) { border_width: 1 }
            loud(_t) { border_width: 3 }
        }
    }
}

#[component]
fn Screen() -> Element {
    ui! { view() { text { "hello" } } }
}
"#;

    /// Regression: an edit inside `stylesheet!` used to rebuild, because
    /// the whole invocation counted as shape. A VALUE edit only moves
    /// the `<name>_style()` body, so it is a hot patch.
    #[test]
    fn regression_a_stylesheet_value_edit_is_a_hot_patch() {
        let (_d, archive) = archive_of(SHEETED);
        let edited = SHEETED.replace("padding: 8", "padding: 16");
        assert_eq!(
            decide(Some(&archive), &changed(&edited)),
            Decision::HotPatch(vec!["src/app.rs".into()])
        );
    }

    /// A renamed arm is a renamed enum variant the rest of the program
    /// names: a rebuild.
    #[test]
    fn a_stylesheet_arm_rename_rebuilds() {
        let (_d, archive) = archive_of(SHEETED);
        let edited = SHEETED.replace("loud(_t)", "shouty(_t)");
        assert_eq!(
            decide(Some(&archive), &changed(&edited)),
            Decision::Rebuild(Reason::ShapeChanged { file: "src/app.rs".into() })
        );
    }

    /// A premint session generated its class names from the whole
    /// invocation at start, so the same value edit has to rebuild there.
    #[test]
    fn a_stylesheet_value_edit_rebuilds_under_premint() {
        let (_d, archive) = archive_of(SHEETED);
        let edited = SHEETED.replace("padding: 8", "padding: 16");
        assert_eq!(
            decide_with(Some(&archive), &changed(&edited), true),
            Decision::Rebuild(Reason::PremintStylesheet { file: "src/app.rs".into() })
        );
        // …and a body edit elsewhere is still a patch under premint.
        let body = SHEETED.replace(r#"text { "hello" }"#, r#"text { "hello" } text { "x" }"#);
        assert!(!matches!(
            decide_with(Some(&archive), &changed(&body), true),
            Decision::Rebuild(Reason::PremintStylesheet { .. })
        ));
    }

    #[test]
    fn unchanged_source_is_neither_patched_nor_rebuilt() {
        let (_d, archive) = archive_of(APP);
        assert_eq!(decide(Some(&archive), &changed(APP)), Decision::Unchanged);
    }

    #[test]
    fn a_literal_inside_a_ui_body_is_a_patch() {
        let (_d, archive) = archive_of(APP);
        let edited = APP.replace(r#""hello""#, r#""goodbye""#);
        match decide(Some(&archive), &changed(&edited)) {
            Decision::Patch(patches) => {
                assert_eq!(patches.len(), 1);
                assert_eq!(patches[0].file, "src/app.rs");
                assert_eq!(patches[0].edits.len(), 1);
                assert_ne!(patches[0].site, 0);
            }
            other => panic!("expected a patch, got {other:?}"),
        }
    }

    /// A statement inside a function body is not something the
    /// overlay can express — but it IS something a jump table can
    /// rebind, because nothing about the file's shape moved.
    #[test]
    fn a_logic_edit_is_a_hot_patch() {
        let (_d, archive) = archive_of(APP);
        let edited = APP.replace("    1\n", "    2\n");
        assert_eq!(
            decide(Some(&archive), &changed(&edited)),
            Decision::HotPatch(vec!["src/app.rs".into()])
        );
    }

    /// One save carrying both. The overlay must not apply its half:
    /// the compiler is running either way, and a hot patch re-emits the
    /// whole crate from source, so the literal arrives with it. Applying
    /// the overlay patch as well would address site keys the patched
    /// binary no longer carries.
    #[test]
    fn a_save_with_both_a_ui_edit_and_a_logic_edit_is_one_hot_patch() {
        let (_d, archive) = archive_of(APP);
        let edited = APP.replace(r#""hello""#, r#""goodbye""#).replace("    1\n", "    2\n");
        assert_eq!(
            decide(Some(&archive), &changed(&edited)),
            Decision::HotPatch(vec!["src/app.rs".into()])
        );
    }

    // ---------------------------------------------------------------
    // The decision table for the middle tier. Each of these changes
    // code the overlay cannot express; the question is only whether a
    // jump table can carry it, and getting THAT wrong is unsafe rather
    // than slow (see `Reason::ShapeChanged`).
    // ---------------------------------------------------------------

    /// A comment or blank line outside a body moves no shape — tokens,
    /// not text, are what the shape digest compares.
    #[test]
    fn a_comment_added_outside_a_body_is_a_hot_patch() {
        let (_d, archive) = archive_of(APP);
        let edited = APP.replace("#[component]", "// a new line\n#[component]");
        assert_eq!(
            decide(Some(&archive), &changed(&edited)),
            Decision::HotPatch(vec!["src/app.rs".into()])
        );
    }

    /// The dangerous-looking one: a body that gains state. Body-only,
    /// so it patches. What happens to the OLD state across the re-run
    /// is the runtime's problem, not the decision's.
    #[test]
    fn adding_a_signal_call_is_a_hot_patch() {
        let (_d, archive) = archive_of(APP);
        let edited = APP.replace(
            "fn Screen() -> Element {",
            "fn Screen() -> Element {\n    let extra = signal(0i32);",
        );
        assert_eq!(
            decide(Some(&archive), &changed(&edited)),
            Decision::HotPatch(vec!["src/app.rs".into()])
        );
    }

    /// A signature change is the boundary. The patch dylib would
    /// compute one layout while every un-re-emitted crate in the
    /// process computes another.
    #[test]
    fn changing_a_signature_rebuilds_as_a_shape_change() {
        let (_d, archive) = archive_of(APP);
        let edited = APP.replace("fn count() -> i32", "fn count() -> i64");
        assert_eq!(
            decide(Some(&archive), &changed(&edited)),
            Decision::Rebuild(Reason::ShapeChanged { file: "src/app.rs".into() })
        );
    }

    #[test]
    fn adding_a_prop_rebuilds_as_a_shape_change() {
        let (_d, archive) = archive_of(APP);
        let edited = APP.replace("fn Screen() -> Element", "fn Screen(tone: String) -> Element");
        assert_eq!(
            decide(Some(&archive), &changed(&edited)),
            Decision::Rebuild(Reason::ShapeChanged { file: "src/app.rs".into() })
        );
    }

    #[test]
    fn adding_an_item_rebuilds_as_a_shape_change() {
        let (_d, archive) = archive_of(APP);
        let edited = format!("{APP}\n pub struct Extra {{ pub n: u8 }}\n");
        assert_eq!(
            decide(Some(&archive), &changed(&edited)),
            Decision::Rebuild(Reason::ShapeChanged { file: "src/app.rs".into() })
        );
    }

    #[test]
    fn changing_a_static_rebuilds_as_a_shape_change() {
        let src = format!("{APP}\n pub static LIMIT: u32 = 1;\n");
        let (_d, archive) = archive_of(&src);
        let edited = src.replace("LIMIT: u32 = 1", "LIMIT: u32 = 2");
        assert_eq!(
            decide(Some(&archive), &changed(&edited)),
            Decision::Rebuild(Reason::ShapeChanged { file: "src/app.rs".into() })
        );
    }

    /// `static mut` too — and both keep rebuilding now that a const's
    /// value no longer does: a patch never re-initializes a static.
    #[test]
    fn changing_a_static_mut_rebuilds_as_a_shape_change() {
        let src = format!("{APP}\n pub static mut HITS: u32 = 0;\n");
        let (_d, archive) = archive_of(&src);
        assert_eq!(
            decide(Some(&archive), &changed(&src.replace("HITS: u32 = 0", "HITS: u32 = 1"))),
            Decision::Rebuild(Reason::ShapeChanged { file: "src/app.rs".into() })
        );
    }

    /// A static inside a function body is bound to the running
    /// program's by name when patched, so changing its declaration
    /// rebuilds — while the body's other statements still hot patch.
    #[test]
    fn regression_changing_a_static_inside_a_body_rebuilds() {
        let src = format!(
            "{APP}\n fn visits() -> u32 {{ let x = 1; static VISITS: AtomicU32 = AtomicU32::new(0); x }}\n"
        );
        let (_d, archive) = archive_of(&src);
        assert_eq!(
            decide(Some(&archive), &changed(&src.replace("AtomicU32::new(0)", "AtomicU32::new(1)"))),
            Decision::Rebuild(Reason::ShapeChanged { file: "src/app.rs".into() })
        );
        assert_eq!(
            decide(Some(&archive), &changed(&src.replace("let x = 1;", "let x = 2;"))),
            Decision::HotPatch(vec!["src/app.rs".into()])
        );
    }

    // --- const values ------------------------------------------------

    /// The CrewForge case: a screen's `const HEADLINE: &str`, rendered
    /// by a component. Every reader is a function body the patch
    /// re-emits, so the value edit is a hot patch, not a rebuild.
    const HEADLINED: &str = r#"
use runtime_core::*;

const HEADLINE: &str = "Run your crews";

struct Copy;
impl Copy {
    const CTA: &'static str = "Start";
}

#[component]
fn Landing() -> Element {
    ui! {
        view() {
            text { HEADLINE }
            text { Copy::CTA }
        }
    }
}
"#;

    #[test]
    fn a_const_string_value_edit_is_a_hot_patch() {
        let (_d, archive) = archive_of(HEADLINED);
        let edited = HEADLINED.replace("Run your crews", "Run every crew");
        assert_eq!(
            decide(Some(&archive), &changed(&edited)),
            Decision::HotPatch(vec!["src/app.rs".into()])
        );
        // An associated const in an `impl` is the same.
        let edited = HEADLINED.replace("\"Start\"", "\"Begin\"");
        assert_eq!(
            decide(Some(&archive), &changed(&edited)),
            Decision::HotPatch(vec!["src/app.rs".into()])
        );
    }

    #[test]
    fn a_const_type_change_rebuilds_as_a_shape_change() {
        let (_d, archive) = archive_of(HEADLINED);
        let edited = HEADLINED.replace("HEADLINE: &str", "HEADLINE: &'static str");
        assert_eq!(
            decide(Some(&archive), &changed(&edited)),
            Decision::Rebuild(Reason::ShapeChanged { file: "src/app.rs".into() })
        );
    }

    /// A value that sized a TYPE went into a layout the rest of the
    /// process agrees on: the patch would disagree with it.
    #[test]
    fn an_integer_const_used_as_an_array_length_rebuilds() {
        let src = format!("{HEADLINED}\nconst SLOTS: usize = 4;\npub struct Grid {{ cells: [u8; SLOTS] }}\n");
        let (_d, archive) = archive_of(&src);
        assert_eq!(
            decide(Some(&archive), &changed(&src.replace("SLOTS: usize = 4", "SLOTS: usize = 5"))),
            Decision::Rebuild(Reason::ConstReadAtCompileTime {
                file: "src/app.rs".into(),
                item: "const SLOTS".into(),
            })
        );
        // …through another const as well.
        let src = format!(
            "{HEADLINED}\nconst BASE: usize = 2;\nconst SLOTS: usize = BASE * 2;\n\
             pub struct Grid {{ cells: [u8; SLOTS] }}\n"
        );
        let (_d, archive) = archive_of(&src);
        assert!(matches!(
            decide(Some(&archive), &changed(&src.replace("BASE: usize = 2", "BASE: usize = 3"))),
            Decision::Rebuild(Reason::ConstReadAtCompileTime { .. })
        ));
    }

    /// An integer const read only by bodies is as patchable as a string.
    #[test]
    fn an_integer_const_read_only_by_bodies_is_a_hot_patch() {
        let src = format!("{HEADLINED}\nconst RETRIES: u32 = 3;\nfn retries() -> u32 {{ RETRIES + 1 }}\n");
        let (_d, archive) = archive_of(&src);
        assert_eq!(
            decide(Some(&archive), &changed(&src.replace("RETRIES: u32 = 3", "RETRIES: u32 = 4"))),
            Decision::HotPatch(vec!["src/app.rs".into()])
        );
    }

    /// A static's storage keeps the value it was initialized with, so a
    /// const feeding one has to rebuild even though the static's own
    /// tokens did not move.
    #[test]
    fn a_const_read_by_a_static_rebuilds() {
        let src = format!("{HEADLINED}\nstatic TITLE: &str = HEADLINE;\n");
        let (_d, archive) = archive_of(&src);
        assert!(matches!(
            decide(Some(&archive), &changed(&src.replace("Run your crews", "Run every crew"))),
            Decision::Rebuild(Reason::ConstReadAtCompileTime { .. })
        ));
    }

    /// The reach is the CRATE's: a const in one file sizing an array in
    /// another still rebuilds.
    #[test]
    fn a_const_used_as_an_array_length_in_another_file_rebuilds() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(
            dir.path().join("Cargo.toml"),
            "[package]\nname = \"decide-fixture\"\nversion = \"0.1.0\"\n",
        )
        .unwrap();
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        let consts = "pub const SLOTS: usize = 4;\npub const TITLE: &str = \"Grid\";\n";
        std::fs::write(dir.path().join("src/consts.rs"), consts).unwrap();
        std::fs::write(
            dir.path().join("src/app.rs"),
            "pub struct Grid { cells: [u8; crate::consts::SLOTS] }\n",
        )
        .unwrap();
        let archive = crate::archive::scan_crate(dir.path()).expect("scan");
        let save = |text: String| vec![ChangedFile { path: "src/consts.rs".into(), text }];
        assert_eq!(
            decide(Some(&archive), &save(consts.replace("= 4", "= 5"))),
            Decision::Rebuild(Reason::ConstReadAtCompileTime {
                file: "src/consts.rs".into(),
                item: "const SLOTS".into(),
            })
        );
        assert_eq!(
            decide(Some(&archive), &save(consts.replace("\"Grid\"", "\"Board\""))),
            Decision::HotPatch(vec!["src/consts.rs".into()])
        );
    }

    /// Premint baked every `stylesheet!`'s rules into CSS at session
    /// start, so a const a sheet reads was baked with them — though the
    /// sheet's own tokens did not move. Outside premint the same edit is
    /// a hot patch: the rules run in `<name>_style()`, a body.
    #[test]
    fn a_const_read_by_a_stylesheet_rebuilds_only_under_premint() {
        let src = format!(
            "{HEADLINED}\nconst PAD: f32 = 8.0;\n\
             stylesheet! {{ pub Banner<IdeaThemeRef> {{ base(_t) {{ padding: PAD }} }} }}\n"
        );
        let (_d, archive) = archive_of(&src);
        let edited = src.replace("PAD: f32 = 8.0", "PAD: f32 = 12.0");
        assert_eq!(
            decide_with(Some(&archive), &changed(&edited), false),
            Decision::HotPatch(vec!["src/app.rs".into()])
        );
        assert_eq!(
            decide_with(Some(&archive), &changed(&edited), true),
            Decision::Rebuild(Reason::ConstReadAtCompileTime {
                file: "src/app.rs".into(),
                item: "const PAD".into(),
            })
        );
        // A const no sheet reads still patches under premint.
        let edited = src.replace("Run your crews", "Run every crew");
        assert_eq!(
            decide_with(Some(&archive), &changed(&edited), true),
            Decision::HotPatch(vec!["src/app.rs".into()])
        );
    }

    /// After a const edit is patched, the archive holds the NEW value: a
    /// second edit diffs against what is running, and reverting is an
    /// edit too.
    #[test]
    fn a_patched_const_value_advances_the_archive() {
        let (_d, mut archive) = archive_of(HEADLINED);
        let v2 = HEADLINED.replace("Run your crews", "Run every crew");
        advance_archive(&mut archive, &changed(&v2));
        assert_eq!(decide(Some(&archive), &changed(&v2)), Decision::Unchanged);
        assert_eq!(
            decide(Some(&archive), &changed(HEADLINED)),
            Decision::HotPatch(vec!["src/app.rs".into()])
        );
    }

    /// A literal-only edit still takes the CHEAPEST tier. The hot-patch
    /// tier must not swallow saves the overlay can already handle
    /// without a compiler.
    #[test]
    fn a_literal_only_edit_still_takes_the_overlay_tier() {
        let (_d, archive) = archive_of(APP);
        let edited = APP.replace(r#""hello""#, r#""goodbye""#);
        assert!(matches!(
            decide(Some(&archive), &changed(&edited)),
            Decision::Patch(_)
        ));
    }

    /// An edit a patch cannot express — here a literal becoming a
    /// closure — is refused by the differ. That is new code inside a
    /// function body, so with the shape unchanged it is the hot-patch
    /// tier's, not a rebuild's.
    #[test]
    fn an_edit_the_differ_refuses_is_a_hot_patch_when_the_shape_holds() {
        let (_d, archive) = archive_of(APP);
        let edited = APP.replace(
            r#"text { "hello" }"#,
            r#"text { move || format!("{}", count()) }"#,
        );
        assert_eq!(
            decide(Some(&archive), &changed(&edited)),
            Decision::HotPatch(vec!["src/app.rs".into()])
        );
    }

    /// The lab-app repro: `text(style = heading) { "Hot reload lab" }`
    /// → `text(style = heading) { x }`, with `x` already bound in the
    /// body. The skeleton is unchanged (bodies are blanked in it), so the
    /// save reached the ordinal-matched diff, the differ refused a static
    /// slot turning dynamic — and the decision returned `Refused` on the
    /// spot, rebuilding and reloading the page (state lost) for an edit
    /// that never left a function body.
    #[test]
    fn regression_literal_becoming_dynamic_is_a_hot_patch() {
        let src = APP.replace(
            "fn Screen() -> Element {",
            "fn Screen() -> Element {\n    let x = \"123\".to_string();",
        );
        let (_d, archive) = archive_of(&src);
        let edited = src.replace(r#"text { "hello" }"#, "text { x }");
        assert_eq!(
            decide(Some(&archive), &changed(&edited)),
            Decision::HotPatch(vec!["src/app.rs".into()])
        );
    }

    /// A `ui!` invocation appearing inside another site's body leaves the
    /// skeleton byte-identical (the outer body is blanked in it) and
    /// changes only the ordinal count. It must not be read as moved sites
    /// (a rebuild): it is a body-only edit, and a hot patch compiles the
    /// new site in with everything else.
    #[test]
    fn regression_new_ui_site_inside_a_body_is_a_hot_patch() {
        let src = r#"
#[component]
fn A() -> Element {
    ui! { view() { presence(visible = f) { text { "inner" } } } }
}
"#;
        let (_d, archive) = archive_of(src);
        assert_eq!(archive.sites.len(), 1);

        let edited = src.replace(r#"text { "inner" }"#, r#"ui! { text { "inner" } }"#);
        let before = runtime_macros_parse::sites_in_file(&archive.package, "src/app.rs", src)
            .expect("parses");
        let after = runtime_macros_parse::sites_in_file(&archive.package, "src/app.rs", &edited)
            .expect("parses");
        assert_eq!(
            runtime_macros_parse::skeleton_of(src, &before),
            runtime_macros_parse::skeleton_of(&edited, &after),
            "the fixture must leave the skeleton alone, or it tests the other branch"
        );
        assert_eq!(after.len(), 2, "and it must add a site");

        assert_eq!(
            decide(Some(&archive), &changed(&edited)),
            Decision::HotPatch(vec!["src/app.rs".into()])
        );
    }

    /// Falling through to the hot-patch tier asks ITS question, not a
    /// free pass: a refused `ui!` edit in a save that also moves a
    /// signature is still a shape change, and still rebuilds.
    #[test]
    fn regression_literal_becoming_dynamic_with_a_signature_change_rebuilds() {
        let src = APP.replace(
            "fn Screen() -> Element {",
            "fn Screen() -> Element {\n    let x = \"123\".to_string();",
        );
        let (_d, archive) = archive_of(&src);
        let edited = src
            .replace(r#"text { "hello" }"#, "text { x }")
            .replace("fn count() -> i32", "fn count() -> i64");
        assert_eq!(
            decide(Some(&archive), &changed(&edited)),
            Decision::Rebuild(Reason::ShapeChanged { file: "src/app.rs".into() })
        );
    }

    /// The save AFTER a literal-to-dynamic hot patch. Here the same save
    /// also adds the `let` the new slot reads, so the `ui!` moves down a
    /// line: the patched code the page remounted with tags that site with
    /// the NEW position's key. A literal edit next must be an overlay
    /// patch addressed at THAT key, diffed against the patched source's
    /// descriptor. Advancing the archive the overlay way kept the build's
    /// key, so the patch went to a site the running tree no longer had and
    /// the screen silently stayed put.
    #[test]
    fn regression_literal_edit_after_a_dynamic_hot_patch_addresses_the_patched_code() {
        let src = APP.replace(r#"text { "hello" }"#, r#"text { "hello" } text { "there" }"#);
        let (_d, mut archive) = archive_of(&src);
        let built_key = archive.sites[0].key;

        let hot = src
            .replace(
                "fn Screen() -> Element {",
                "fn Screen() -> Element {\n    let x = \"123\".to_string();",
            )
            .replace(r#"text { "hello" }"#, "text { x }");
        assert_eq!(
            decide(Some(&archive), &changed(&hot)),
            Decision::HotPatch(vec!["src/app.rs".into()])
        );
        advance_archive(&mut archive, &changed(&hot));

        let patched = runtime_macros_parse::sites_in_file(&archive.package, "src/app.rs", &hot)
            .expect("parses");
        let running_key = patched[0].id.key();
        assert_ne!(running_key, built_key, "the fixture must move the site, or this proves nothing");
        assert_eq!(archive.sites.len(), 1);
        assert_eq!(archive.sites[0].key, running_key, "the patched code's key, not the build's");

        let next = hot.replace(r#""there""#, r#""everyone""#);
        match decide(Some(&archive), &changed(&next)) {
            Decision::Patch(patches) => {
                assert_eq!(patches.len(), 1);
                assert_eq!(patches[0].site, running_key);
                // And the edits are the ones a diff against the PATCHED
                // source gives — the dynamic slot is not re-sent as a
                // literal, and nothing else is touched.
                let mut sites = runtime_macros_parse::sites_in_file(
                    &archive.package,
                    "src/app.rs",
                    &hot,
                )
                .unwrap();
                let mut next_sites = runtime_macros_parse::sites_in_file(
                    &archive.package,
                    "src/app.rs",
                    &next,
                )
                .unwrap();
                let id = sites[0].id.clone();
                let a = runtime_macros_parse::describe(id.clone(), sites[0].ui.as_mut().unwrap())
                    .unwrap();
                let b = runtime_macros_parse::describe(id, next_sites[0].ui.as_mut().unwrap())
                    .unwrap();
                assert_eq!(patches[0].edits, diff(&a, &b).unwrap().edits.into_owned());
            }
            other => panic!("expected an overlay patch, got {other:?}"),
        }
    }

    /// A site the hot patch ADDED is in the patched code, so it is in the
    /// archive afterwards, and a literal edit inside it patches. Advancing
    /// the overlay way left it out — the ordinal count then disagreed on
    /// every later save of that file until a full rebuild.
    ///
    /// The new `ui!` is a `let` in a body rather than nested inside the
    /// existing site: an edit inside a nested site is also an edit to the
    /// OUTER site's opaque child expression, which the overlay rightly
    /// refuses.
    #[test]
    fn a_site_a_hot_patch_added_is_patchable_on_the_next_save() {
        let (_d, mut archive) = archive_of(APP);
        let hot = APP.replace(
            "fn Screen() -> Element {",
            "fn Screen() -> Element {\n    let _extra = ui! { text { \"inner\" } };",
        );
        assert!(matches!(decide(Some(&archive), &changed(&hot)), Decision::HotPatch(_)));
        advance_archive(&mut archive, &changed(&hot));
        assert_eq!(archive.sites.len(), 2);
        assert_eq!(archive.sites.iter().map(|s| s.ordinal).collect::<Vec<_>>(), vec![0, 1]);

        let next = hot.replace(r#""inner""#, r#""inner!""#);
        let new_site = runtime_macros_parse::sites_in_file(&archive.package, "src/app.rs", &hot)
            .unwrap()[0]
            .id
            .key();
        match decide(Some(&archive), &changed(&next)) {
            Decision::Patch(patches) => {
                assert_eq!(patches.len(), 1);
                assert_eq!(patches[0].site, new_site);
            }
            other => panic!("expected an overlay patch, got {other:?}"),
        }
    }

    /// A body edit that shifts a line (the common `let` added above a
    /// `ui!`) re-keys the site in the patched code. The next literal edit
    /// must address the new key — the build's is gone from the tree.
    #[test]
    fn regression_literal_edit_after_a_line_shifting_hot_patch_uses_the_new_key() {
        let (_d, mut archive) = archive_of(APP);
        let built_key = archive.sites[0].key;
        let hot = APP.replace(
            "fn Screen() -> Element {",
            "fn Screen() -> Element {\n    let extra = signal(0i32);",
        );
        assert!(matches!(decide(Some(&archive), &changed(&hot)), Decision::HotPatch(_)));
        advance_archive(&mut archive, &changed(&hot));

        let next = hot.replace(r#""hello""#, r#""goodbye""#);
        match decide(Some(&archive), &changed(&next)) {
            Decision::Patch(patches) => {
                assert_eq!(patches.len(), 1);
                assert_ne!(patches[0].site, built_key, "the build's key is not in the tree");
                assert_eq!(
                    patches[0].site,
                    runtime_macros_parse::sites_in_file(&archive.package, "src/app.rs", &hot)
                        .unwrap()[0]
                        .id
                        .key()
                );
            }
            other => panic!("expected an overlay patch, got {other:?}"),
        }
    }

    /// An overlay patch must NOT re-key: the binary was not recompiled,
    /// so it still carries the build's key even when the patch grew a
    /// `ui!` body and moved a site below it in source.
    #[test]
    fn advancing_after_an_overlay_patch_keeps_the_builds_keys() {
        let two_sites = format!(
            "{APP}\n#[component]\nfn Other() -> Element {{\n    ui! {{ text {{ \"two\" }} }}\n}}\n"
        );
        let (_d, mut archive) = archive_of(&two_sites);
        let keys: Vec<u64> = archive.sites.iter().map(|s| s.key).collect();
        let edited = two_sites.replace(
            "            text { \"hello\" }\n",
            "            text { \"hello\" }\n            text { \"extra\" }\n",
        );
        assert!(matches!(decide(Some(&archive), &changed(&edited)), Decision::Patch(_)));
        advance_archive(&mut archive, &changed(&edited));
        assert_eq!(archive.sites.iter().map(|s| s.key).collect::<Vec<_>>(), keys);
    }

    /// A `ui!` body gaining a line moves every site BELOW it in the
    /// file, which re-keys them — the compiled tags still carry the old
    /// keys. Matching by ORDINAL instead of by key is what lets this
    /// save patch: the file still has the same sites in the same order,
    /// and the patch is addressed to the key the binary actually has.
    ///
    /// Before ordinal matching this rebuilt, which meant adding one line
    /// to a `ui!` body cost a full compile no matter how trivial the
    /// edit was.
    #[test]
    fn a_body_growing_a_line_patches_the_sites_below_it_instead_of_rebuilding() {
        let two_sites = format!(
            "{APP}\n#[component]\nfn Other() -> Element {{\n    ui! {{ text {{ \"two\" }} }}\n}}\n"
        );
        let (_d, archive) = archive_of(&two_sites);
        assert_eq!(archive.sites.len(), 2, "the fixture must have a site below the edit");
        let second_key = archive.sites[1].key;

        let edited = two_sites.replace(
            "            text { \"hello\" }\n",
            "            text { \"hello there\" }\n            text { \"extra\" }\n",
        );
        match decide(Some(&archive), &changed(&edited)) {
            Decision::Patch(patches) => {
                assert_eq!(patches.len(), 1, "only the edited site changed: {patches:?}");
                assert_eq!(patches[0].site, archive.sites[0].key);
            }
            other => panic!("expected a patch, got {other:?}"),
        }

        // The untouched site below must still be addressable by the key
        // the binary holds, not by the one its new line number implies.
        let moved = runtime_macros_parse::sites_in_file(
            &archive.package,
            "src/app.rs",
            &edited,
        )
        .expect("parses");
        assert_ne!(
            moved[1].id.key(),
            second_key,
            "the fixture must actually re-key the site below, or this proves nothing"
        );
    }

    /// A site APPEARING has no compiled tag to address, so there is
    /// nothing a patch could reach. It rebuilds — and in practice the
    /// SKELETON catches it one step before the ordinal check does,
    /// because writing a new `ui!` invocation means writing the code
    /// around it too. Both guards are real; this pins the outcome
    /// without pinning which one fires, since that depends on how the
    /// site was added.
    #[test]
    fn adding_a_site_rebuilds() {
        let (_d, archive) = archive_of(APP);
        let edited = format!(
            "{APP}\n#[component]\nfn New() -> Element {{ ui! {{ text {{ \"new\" }} }} }}\n"
        );
        assert!(
            matches!(decide(Some(&archive), &changed(&edited)), Decision::Rebuild(_)),
            "a new site has no compiled tag to address"
        );
    }

    /// The ordinal check on its own, reached by removing a site while
    /// leaving the skeleton byte-identical — only possible from INSIDE
    /// another site's body, which is where nested sites live. The
    /// vanished site had a compiled tag, so the overlay cannot express
    /// it; the edit is still inside a function body, so a hot patch can.
    #[test]
    fn removing_a_nested_site_is_a_hot_patch_on_the_ordinal_check() {
        let source = r#"
#[component]
fn A() -> Element {
    ui! { view() { presence(visible = f) { ui! { text { "inner" } } } } }
}
"#;
        let (_d, archive) = archive_of(source);
        assert_eq!(archive.sites.len(), 2, "outer and inner");

        let edited = source.replace(r#"ui! { text { "inner" } }"#, r#"text { "inner" }"#);
        assert_eq!(
            decide(Some(&archive), &changed(&edited)),
            Decision::HotPatch(vec!["src/app.rs".into()]),
            "one site fewer: not an overlay patch, but body-only"
        );
    }

    /// A site nested in another macro's tokens counts in document
    /// order, so the sites after it keep their ordinals. Get this wrong
    /// — append nested sites at the end, say — and every patch after the
    /// nested one addresses the wrong site.
    #[test]
    fn a_nested_site_takes_its_place_in_the_ordinal_order() {
        let source = r#"
#[component]
fn A() -> Element {
    ui! { text { "first" } }
}

#[component]
fn B() -> Element {
    pressable(vec![ui! { text { "nested" } }], || {})
}

#[component]
fn C() -> Element {
    ui! { text { "third" } }
}
"#;
        let (_d, archive) = archive_of(source);
        assert_eq!(archive.sites.len(), 3, "the nested site is archived too");
        assert_eq!(
            archive.sites.iter().map(|s| s.ordinal).collect::<Vec<_>>(),
            vec![0, 1, 2]
        );

        // Editing the LAST site must patch the last site. If the nested
        // one were appended rather than slotted in at ordinal 1, this
        // would address the nested site instead.
        let edited = source.replace(r#""third""#, r#""third!""#);
        match decide(Some(&archive), &changed(&edited)) {
            Decision::Patch(patches) => {
                assert_eq!(patches.len(), 1);
                assert_eq!(patches[0].site, archive.sites[2].key);
            }
            other => panic!("expected a patch, got {other:?}"),
        }

        // And the nested site itself is patchable, which it never was
        // before: `syn` does not descend into a macro's tokens.
        let edited = source.replace(r#""nested""#, r#""nested!""#);
        match decide(Some(&archive), &changed(&edited)) {
            Decision::Patch(patches) => {
                assert_eq!(patches.len(), 1);
                assert_eq!(patches[0].site, archive.sites[1].key);
            }
            other => panic!("expected a patch, got {other:?}"),
        }
    }

    #[test]
    fn a_file_that_does_not_parse_rebuilds() {
        let (_d, archive) = archive_of(APP);
        assert_eq!(
            decide(Some(&archive), &changed("fn oops( {")),
            Decision::Rebuild(Reason::DoesNotParse { file: "src/app.rs".into() })
        );
    }

    #[test]
    fn a_file_the_build_never_saw_rebuilds() {
        let (_d, archive) = archive_of(APP);
        let new_file = vec![ChangedFile { path: "src/new.rs".into(), text: APP.into() }];
        assert_eq!(
            decide(Some(&archive), &new_file),
            Decision::Rebuild(Reason::UnknownFile { file: "src/new.rs".into() })
        );
    }

    #[test]
    fn no_archive_rebuilds() {
        assert_eq!(decide(None, &changed(APP)), Decision::Rebuild(Reason::NoArchive));
    }

    /// After a patch, the archive must describe what is RUNNING. Without
    /// this the next save diffs against the original and re-sends an
    /// edit that is already applied — harmless once, wrong the moment
    /// the two edits are not the same shape.
    #[test]
    fn advancing_the_archive_makes_the_next_save_diff_against_the_patch() {
        let (_d, mut archive) = archive_of(APP);
        let once = APP.replace(r#""hello""#, r#""goodbye""#);
        assert!(matches!(decide(Some(&archive), &changed(&once)), Decision::Patch(_)));

        advance_archive(&mut archive, &changed(&once));
        assert_eq!(
            decide(Some(&archive), &changed(&once)),
            Decision::Unchanged,
            "the same source must now be a no-op"
        );

        let twice = APP.replace(r#""hello""#, r#""farewell""#);
        match decide(Some(&archive), &changed(&twice)) {
            Decision::Patch(patches) => assert_eq!(patches.len(), 1),
            other => panic!("expected a patch, got {other:?}"),
        }
    }
}

/// The watcher emits its patch payload by hand rather than depending on
/// the protocol crate. These tests are what make that safe.
#[cfg(test)]
mod payload_tests {
    use super::*;
    use std::borrow::Cow;

    fn every_shape() -> SitePatch {
        SitePatch {
            site: u64::MAX,
            file: "src/app.rs".into(),
            edits: vec![
                Edit::SetProp {
                    node: 4,
                    name: Cow::Borrowed("content"),
                    value: runtime_template::LiteralValue::Str(Cow::Borrowed("hi")),
                },
                Edit::SetProp {
                    node: 5,
                    name: Cow::Borrowed("count"),
                    value: runtime_template::LiteralValue::Int(-2),
                },
                Edit::SetProp {
                    node: 6,
                    name: Cow::Borrowed("ratio"),
                    value: runtime_template::LiteralValue::Float(1.5),
                },
                Edit::SetProp {
                    node: 7,
                    name: Cow::Borrowed("loud"),
                    value: runtime_template::LiteralValue::Bool(false),
                },
                Edit::SetProp {
                    node: 8,
                    name: Cow::Borrowed("tone"),
                    value: runtime_template::LiteralValue::Path(Cow::Borrowed("tone::Danger")),
                },
                Edit::SetChildren {
                    node: 0,
                    children: Cow::Owned(vec![runtime_template::NewNode {
                        kind: Cow::Borrowed("view"),
                        props: Cow::Owned(vec![
                            runtime_template::PropEntry {
                                name: Cow::Borrowed("style"),
                                value: runtime_template::PropValue::Slot(3),
                            },
                            runtime_template::PropEntry {
                                name: Cow::Borrowed("is_container"),
                                value: runtime_template::PropValue::Lit(
                                    runtime_template::LiteralValue::Bool(true),
                                ),
                            },
                        ]),
                        children: Cow::Owned(vec![runtime_template::NewNode {
                            kind: Cow::Borrowed("text"),
                            props: Cow::Borrowed(&[]),
                            children: Cow::Borrowed(&[]),
                        }]),
                    }]),
                },
            ],
        }
    }

    /// The watcher's hand-written JSON must decode as the protocol's
    /// own type, field for field, over every shape an edit can take.
    ///
    /// This is the seam a mirror type usually loses on: a tuple where
    /// the other side has a struct, a renamed field, a variant spelled
    /// differently. None of it would fail loudly — the patch would
    /// decode partially, or not at all, and the page would quietly not
    /// change.
    #[test]
    fn the_watchers_payload_decodes_as_the_protocol_type() {
        let patch = every_shape();
        let json = serde_json::to_string(&wire_payload(&patch)).expect("encode");
        let decoded: wire::WireOverlayPatch =
            serde_json::from_str(&json).expect("the protocol type must accept it");

        assert_eq!(decoded.site, patch.site);
        assert_eq!(
            decoded.to_edits(),
            patch.edits,
            "and converting back must give the same edits"
        );
    }

    /// The payload travels on one SSE `data:` line, so it must not
    /// contain a newline. `serde_json::to_string` is compact, and this
    /// is what stops a later switch to `to_string_pretty` from
    /// truncating every patch at the first line break.
    #[test]
    fn the_payload_is_one_line() {
        let json = serde_json::to_string(&wire_payload(&every_shape())).expect("encode");
        assert!(!json.contains('\n'), "{json}");
    }
}

#[cfg(test)]
mod archive_tests {
    use super::*;

    /// What the producer writes, the decision must be able to load.
    ///
    /// Two halves that only meet on disk: `write_for` names the file by
    /// content hash under `target/idealyst/<app>/overlay/`, and
    /// `load_archive` finds the newest one there. A mismatch in either
    /// spelling would make every save rebuild — quietly, because
    /// "no archive" is a perfectly ordinary reason to rebuild.
    #[test]
    fn the_watcher_writes_an_archive_the_decision_can_load() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(
            dir.path().join("Cargo.toml"),
            "[package]\nname = \"archive-fixture\"\nversion = \"0.1.0\"\n",
        )
        .unwrap();
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        std::fs::write(
            dir.path().join("src/app.rs"),
            "#[component]\nfn S() -> Element { ui! { text { \"x\" } } }\n",
        )
        .unwrap();

        assert!(
            load_archive(dir.path(), "archive-fixture").is_none(),
            "nothing to load before a build"
        );

        crate::archive::write_for(dir.path(), dir.path()).expect("write");
        let loaded = load_archive(dir.path(), "archive-fixture").expect("load");
        assert_eq!(loaded.package, "archive-fixture");
        assert_eq!(loaded.sites.len(), 1);
        assert_eq!(loaded, crate::archive::scan_crate(dir.path()).unwrap());
    }
}

#[cfg(test)]
mod additive_tests {
    use super::tests::{archive_of, changed, APP};
    use super::*;

    /// The save the report asks for: one-public-component-per-file, so a
    /// new component is a `mod` line, a `use` line, a body edit and a file.
    #[test]
    fn regression_a_new_file_with_only_mod_and_use_lines_is_a_hot_patch() {
        let (_d, archive) = archive_of(APP);
        let parent = APP.replace("use runtime_core::*;", "use runtime_core::*;\nmod badge;\nuse badge::Badge;")
            .replace(r#"text { "hello" }"#, r#"Badge()"#);
        let badge = "use runtime_core::*;\n\n#[component]\npub fn Badge() -> Element {\n    ui! { text { \"b\" } }\n}\n";
        let save = vec![
            ChangedFile { path: "src/app.rs".into(), text: parent },
            ChangedFile { path: "src/app/badge.rs".into(), text: badge.into() },
        ];
        let (decision, added) = decide_additive(Some(&archive), &save, false);
        assert_eq!(decision, Decision::HotPatch(vec!["src/app.rs".into(), "src/app/badge.rs".into()]));
        assert!(added.iter().any(|a| a.file == "src/app/badge.rs" && a.addition.label == "fn Badge"));
    }

    #[test]
    fn a_mod_line_finds_its_file_where_rustc_does() {
        let at = |parent: &str, scope: &str| {
            module_file_candidates(parent, &runtime_macros_parse::ModDecl { scope: scope.into(), name: "x".into() })
        };
        assert_eq!(at("src/lib.rs", ""), ["src/x.rs".to_string(), "src/x/mod.rs".to_string()]);
        assert_eq!(at("src/a.rs", ""), ["src/a/x.rs".to_string(), "src/a/x/mod.rs".to_string()]);
        assert_eq!(at("src/a/mod.rs", ""), ["src/a/x.rs".to_string(), "src/a/x/mod.rs".to_string()]);
        assert_eq!(at("src/a.rs", "in::deep"), ["src/a/in/deep/x.rs".to_string(), "src/a/in/deep/x/mod.rs".to_string()]);
    }

    #[test]
    fn a_mod_line_with_no_file_rebuilds_and_says_so() {
        let (_d, archive) = archive_of(APP);
        let save = changed(&format!("{APP}\nmod missing;\n"));
        let (decision, _) = decide_additive(Some(&archive), &save, false);
        let Decision::Rebuild(why) = decision else { panic!("{decision:?}") };
        assert!(why.to_string().contains("src/app/missing.rs"), "{why}");
    }

    /// Whatever would be refused in an existing file is refused in a new
    /// one, and the name of a new module is as checked as any other.
    #[test]
    fn a_new_file_is_held_to_what_an_addition_may_be() {
        let (_d, archive) = archive_of(APP);
        let parent = format!("{APP}\nmod extra;\n");
        let with = |extra: &str| {
            vec![
                ChangedFile { path: "src/app.rs".into(), text: parent.clone() },
                ChangedFile { path: "src/app/extra.rs".into(), text: extra.into() },
            ]
        };
        let refused = |extra: &str| {
            let (decision, _) = decide_additive(Some(&archive), &with(extra), false);
            match decision {
                Decision::Rebuild(Reason::NotAdditive { file, .. }) => assert_eq!(file, "src/app/extra.rs"),
                other => panic!("{extra}: {other:?}"),
            }
        };
        refused("static COUNT: u32 = 0;\n");
        refused("impl Default for Screen { fn default() -> Self { todo!() } }\n");
        refused("fn broken( {");
        assert!(matches!(decide_additive(Some(&archive), &with("pub fn fine() {}\n"), false).0, Decision::HotPatch(_)));

        let (_d, archive) = archive_of(&format!("{APP}\nfn f() {{ let extra = 1; }}\n"));
        let parent = format!("{APP}\nfn f() {{ let extra = 1; }}\nmod extra;\n");
        let save = vec![
            ChangedFile { path: "src/app.rs".into(), text: parent },
            ChangedFile { path: "src/app/extra.rs".into(), text: "pub fn fine() {}\n".into() },
        ];
        assert!(matches!(
            decide_additive(Some(&archive), &save, false).0,
            Decision::Rebuild(Reason::AddedNameInUse { .. })
        ));
    }

    /// A new file's own `mod` line brings in one more.
    #[test]
    fn a_new_file_can_declare_another() {
        let (_d, archive) = archive_of(APP);
        let save = vec![
            ChangedFile { path: "src/app.rs".into(), text: format!("{APP}\nmod extra;\n") },
            ChangedFile { path: "src/app/extra.rs".into(), text: "mod deeper;\n".into() },
            ChangedFile { path: "src/app/extra/deeper.rs".into(), text: "pub fn fine() {}\n".into() },
        ];
        assert_eq!(
            decide_additive(Some(&archive), &save, false).0,
            Decision::HotPatch(vec!["src/app.rs".into(), "src/app/extra.rs".into(), "src/app/extra/deeper.rs".into()])
        );
    }

    /// Nothing declares it, so it is not compiled: nothing to do until a
    /// `mod` line brings it in. A session without additive patches rebuilds
    /// as it always did (`a_file_the_build_never_saw_rebuilds`).
    #[test]
    fn a_new_file_nothing_declares_changes_nothing() {
        let (_d, archive) = archive_of(APP);
        let file = |path: &str| vec![ChangedFile { path: path.into(), text: APP.into() }];
        assert_eq!(decide_additive(Some(&archive), &file("src/new.rs"), false).0, Decision::Unchanged);
        for target in ["src/bin/tool.rs", "src/main.rs", "src/lib.rs", "tests/smoke.rs", "build.rs"] {
            assert_eq!(
                decide_additive(Some(&archive), &file(target), false).0,
                Decision::Rebuild(Reason::UnknownFile { file: target.into() }),
                "cargo may build {target} by itself"
            );
        }
        let (_d, opaque) = archive_of(&format!("{APP}\ninclude!(\"generated.rs\");\n"));
        assert_eq!(
            decide_additive(Some(&opaque), &file("src/generated.rs"), false).0,
            Decision::Rebuild(Reason::UnknownFile { file: "src/generated.rs".into() }),
            "an `include!` the scan cannot read may read it"
        );
    }

    /// A stylesheet in a new file generates class names premint never saw.
    #[test]
    fn a_new_file_with_a_stylesheet_rebuilds_under_premint() {
        let (_d, archive) = archive_of(APP);
        let save = |extra: &str| {
            vec![
                ChangedFile { path: "src/app.rs".into(), text: format!("{APP}\nmod extra;\n") },
                ChangedFile { path: "src/app/extra.rs".into(), text: extra.into() },
            ]
        };
        assert!(matches!(decide_additive(Some(&archive), &save("pub fn fine() {}\n"), true).0, Decision::HotPatch(_)));
        assert!(matches!(
            decide_additive(Some(&archive), &save("stylesheet! { pub Sheet<()> { base(_t) { padding: 8 } } }\n"), true).0,
            Decision::Rebuild(Reason::PremintStylesheet { .. })
        ));
    }

    /// An orphan beside an overlay edit must not keep the edit out of the
    /// archive, or the next save re-sends it.
    #[test]
    fn advancing_the_archive_ignores_a_file_it_lacks() {
        let (_d, mut archive) = archive_of(APP);
        let edited = APP.replace(r#""hello""#, r#""goodbye""#);
        let save = vec![
            ChangedFile { path: "src/app.rs".into(), text: edited.clone() },
            ChangedFile { path: "src/orphan.rs".into(), text: "fn x() {}\n".into() },
        ];
        advance_archive(&mut archive, &save);
        assert_eq!(decide(Some(&archive), &changed(&edited)), Decision::Unchanged);
        assert!(!archive.files.contains_key("src/orphan.rs"));
    }

    /// A scan of `src/app.rs` holding `app` and `src/app/table.rs` holding
    /// `table`, the private child that sees `app`'s names through a glob.
    fn parent_and_child(app: &str, table: &str) -> (tempfile::TempDir, DescriptorSet) {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("Cargo.toml"), "[package]\nname = \"glob\"\nversion = \"0.1.0\"\n").unwrap();
        std::fs::create_dir_all(dir.path().join("src/app")).unwrap();
        std::fs::write(dir.path().join("src/app.rs"), app).unwrap();
        std::fs::write(dir.path().join("src/app/table.rs"), table).unwrap();
        let set = crate::archive::scan_crate(dir.path()).unwrap();
        (dir, set)
    }

    const PARENT: &str = "mod table;\npub fn app() {}\n";

    fn import_phone(archive: &DescriptorSet) -> Decision {
        let save = vec![ChangedFile { path: "src/app.rs".into(), text: format!("use icons_lucide::PHONE;\n{PARENT}") }];
        decide_additive(Some(archive), &save, false).0
    }

    /// The report's refusal: `use icons_lucide::PHONE` beside a child with
    /// `const PHONE` and `use super::*`. A local item beats a glob, so the
    /// child's mentions cannot resolve to the import.
    #[test]
    fn regression_a_name_a_child_defines_itself_is_not_in_use() {
        let table = "use super::*;\nconst PHONE: u8 = 1;\npub fn cell() -> u8 { PHONE }\n";
        let (_d, archive) = parent_and_child(PARENT, table);
        assert_eq!(import_phone(&archive), Decision::HotPatch(vec!["src/app.rs".into()]));
    }

    #[test]
    fn a_child_that_only_mentions_the_name_still_refuses() {
        let (_d, archive) = parent_and_child(PARENT, "use super::*;\npub fn cell() -> u8 { PHONE }\n");
        assert!(matches!(import_phone(&archive), Decision::Rebuild(Reason::AddedNameInUse { .. })));
    }

    /// Each shape a local definition does not protect.
    #[test]
    fn a_local_definition_that_cannot_shadow_still_refuses() {
        for table in [
            // Reached through a path, past the local item.
            "const PHONE: u8 = 1;\npub fn cell() -> u8 { super::PHONE + PHONE }\n",
            // A mention in the macro namespace.
            "const PHONE: u8 = 1;\npub fn cell() -> u8 { PHONE!() + PHONE }\n",
            // Not compiled in every build.
            "use super::*;\n#[cfg(test)]\nconst PHONE: u8 = 1;\npub fn cell() -> u8 { PHONE }\n",
            // An inline module's mention has a glob of its own.
            "const PHONE: u8 = 1;\nmod deep { use super::super::*; pub fn cell() -> u8 { PHONE } }\npub fn f() -> u8 { PHONE }\n",
        ] {
            let (_d, archive) = parent_and_child(PARENT, table);
            assert!(
                matches!(import_phone(&archive), Decision::Rebuild(Reason::AddedNameInUse { .. })),
                "{table}"
            );
        }
    }

    /// A value does not stand in front of a type of its name: `Vec` the
    /// function leaves `Vec` the type to a new import.
    #[test]
    fn a_local_value_does_not_shadow_an_import_that_may_be_a_type() {
        let (_d, archive) = parent_and_child(PARENT, "use super::*;\nfn Vec() {}\npub fn cell(v: Vec<u8>) { Vec() }\n");
        let save = vec![ChangedFile { path: "src/app.rs".into(), text: format!("use elsewhere::Vec;\n{PARENT}") }];
        assert!(matches!(
            decide_additive(Some(&archive), &save, false).0,
            Decision::Rebuild(Reason::AddedNameInUse { .. })
        ));
    }

    /// A new `fn` binds a value only, and a local `fn` covers that; a
    /// `#[component]` derives more names than the local item can cover.
    #[test]
    fn a_new_item_is_shadowed_only_in_the_namespace_it_binds() {
        let table = "use super::*;\nfn helper() -> u8 { 1 }\npub fn cell() -> u8 { helper() }\n";
        let (_d, archive) = parent_and_child(PARENT, table);
        let save = |extra: &str| vec![ChangedFile { path: "src/app.rs".into(), text: format!("{PARENT}{extra}") }];
        assert_eq!(
            decide_additive(Some(&archive), &save("fn helper() {}\n"), false).0,
            Decision::HotPatch(vec!["src/app.rs".into()])
        );
        assert!(matches!(
            decide_additive(Some(&archive), &save("struct helper;\n"), false).0,
            Decision::Rebuild(Reason::AddedNameInUse { .. })
        ));

        let table = "use super::*;\nfn Card() -> u8 { 1 }\npub fn cell() -> u8 { Card() }\n";
        let (_d, archive) = parent_and_child(PARENT, table);
        assert!(matches!(
            decide_additive(Some(&archive), &save("#[component]\nfn Card() -> Element { todo!() }\n"), false).0,
            Decision::Rebuild(Reason::AddedNameInUse { .. })
        ));
    }

    /// The message has to say what changed and what it was compared with:
    /// the report's "an existing item changed … (near fn …)" gave neither,
    /// and a revert-and-redo after a fallback read as a puzzle.
    #[test]
    fn regression_a_refusal_names_the_item_and_the_diff_base() {
        let before = "/// Shows it.\nfn display() {}\n";
        let (_d, archive) = {
            let dir = tempfile::tempdir().unwrap();
            std::fs::write(dir.path().join("Cargo.toml"), "[package]\nname = \"msg\"\nversion = \"0.1.0\"\n").unwrap();
            std::fs::create_dir_all(dir.path().join("src")).unwrap();
            std::fs::write(dir.path().join("src/app.rs"), before).unwrap();
            let set = crate::archive::scan_crate(dir.path()).unwrap();
            (dir, set)
        };
        let save = vec![ChangedFile {
            path: "src/app.rs".into(),
            text: "/// Shows it.\nfn separator() {}\nfn display() {}\n".into(),
        }];
        let (decision, _) = decide_additive(Some(&archive), &save, false);
        let Decision::Rebuild(why) = decision else { panic!("{decision:?}") };
        let text = why.to_string();
        assert!(text.contains("`fn display` lost its doc comment"), "{text}");
        assert!(text.contains("since the last build"), "{text}");
        assert!(text.contains("src/app.rs changed outside its function bodies"), "{text}");
    }

    #[test]
    fn a_private_item_is_visible_in_its_module_and_submodules_only() {
        assert!(module_files("src/app.rs", "src/app.rs"));
        assert!(module_files("src/app.rs", "src/app/child.rs"));
        assert!(!module_files("src/app.rs", "src/components.rs"));
        assert!(!module_files("src/app.rs", "src/app_two.rs"));
        assert!(module_files("src/lib.rs", "src/components.rs"), "the crate root's children are the crate");
        assert!(module_files("src/ui/mod.rs", "src/ui/card.rs"));
        assert!(!module_files("src/ui/mod.rs", "src/other.rs"));
    }

    /// `app.rs` adds a private `fn render_more` and imports `component`;
    /// `components.rs` mentions both names. A private name cannot reach
    /// that module, so the save is additive — the same name `pub(crate)`
    /// can, so it is not.
    #[test]
    fn freshness_is_checked_where_the_name_can_reach() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("Cargo.toml"), "[package]\nname = \"reach\"\nversion = \"0.1.0\"\n").unwrap();
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        let app = "use runtime_core::{ui, Element};\npub fn app() -> Element { ui! { view {} } }\n";
        std::fs::write(dir.path().join("src/app.rs"), app).unwrap();
        std::fs::write(
            dir.path().join("src/components.rs"),
            "use runtime_core::component;\nuse crate::app::*;\n#[component]\nfn Card() -> Element { render_more() }\n",
        )
        .unwrap();
        let archive = crate::archive::scan_crate(dir.path()).unwrap();
        let save = |text: String| vec![ChangedFile { path: "src/app.rs".into(), text }];

        let private = app.replace("{ui, Element}", "{component, ui, Element}") + "fn render_more() {}\n";
        let (decision, added) = decide_additive(Some(&archive), &save(private), false);
        assert_eq!(decision, Decision::HotPatch(vec!["src/app.rs".into()]));
        let names: Vec<&str> = added.iter().flat_map(|a| a.addition.names.iter().map(|n| n.name.as_str())).collect();
        assert_eq!(names, vec!["component", "render_more"]);

        let crate_wide = app.to_string() + "pub(crate) fn render_more() {}\n";
        assert!(matches!(
            decide_additive(Some(&archive), &save(crate_wide), false).0,
            Decision::Rebuild(Reason::AddedNameInUse { ref user, .. }) if user == "src/components.rs"
        ));
    }
}

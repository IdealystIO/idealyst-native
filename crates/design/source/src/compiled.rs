//! The project's compiled text ([`runtime_macros_parse::compiled_text`]):
//! what a build of it would see, without what the interpreter draws from
//! data. It decides whether an edit needs a compiler (§8.7, API-2).
//!
//! It covers more than the catalog does: every local crate the project is
//! built from, whether or not it can use the macros, and the files of every
//! target. So `mod` lines are followed here, whatever their `cfg`, and not by
//! the catalog's reader, which goes by the host's.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::mpsc;

use catalog_scan::plan::{Graph, LocalCrate};
use runtime_macros_parse::{compiled_text, declared_names, CompiledText, ModLine, SourceFile};

use crate::files::{stamp, Stamps};

/// The files of the last read, each with its stamp and what it holds.
#[derive(Default)]
pub(crate) struct Compiled {
    files: HashMap<PathBuf, (Stamps, Kept)>,
    manifests: BTreeMap<String, String>,
    /// The names the text was made of, to make it again only when they or
    /// something they hold differs.
    named: BTreeMap<String, PathBuf>,
    text: CompiledText,
}

#[derive(Clone, PartialEq)]
struct Kept {
    file: SourceFile,
    /// It has parsed. One that never has stands for its bytes, and gives way
    /// to the first that does.
    parsed: bool,
}

/// A source file to read, and the crate it is in.
#[derive(Clone)]
struct Visit {
    krate: usize,
    path: PathBuf,
    /// Its child modules sit beside it (`lib.rs`, `mod.rs`, a `#[path]`
    /// file), not in a folder of its name.
    beside: bool,
}

impl Compiled {
    /// Read the files that changed, and give the text with every file it is
    /// made of.
    pub fn read(&mut self, graph: &Graph) -> (CompiledText, BTreeSet<PathBuf>) {
        let mut watch: BTreeSet<PathBuf> = BTreeSet::new();
        let mut named: BTreeMap<String, PathBuf> = BTreeMap::new();
        let mut changed = false;
        let mut seen: BTreeSet<PathBuf> = BTreeSet::new();
        let roots = graph.local.iter().enumerate();
        let mut level: Vec<Visit> = roots.map(|(krate, c)| Visit { krate, path: c.root.clone(), beside: true }).collect();
        while !level.is_empty() {
            level.retain(|v| seen.insert(v.path.clone()));
            let stale: Vec<PathBuf> = level.iter().filter(|v| !self.is_current(&v.path)).map(|v| v.path.clone()).collect();
            for (path, stamps, text) in read_all(stale) {
                changed |= self.keep(path, stamps, text);
            }
            let mut next = Vec::new();
            for v in level {
                watch.insert(v.path.clone());
                let Some((_, kept)) = self.files.get(&v.path) else { continue };
                named.insert(name_of(&graph.local[v.krate], &v.path), v.path.clone());
                for line in &kept.file.mods {
                    children(&v, line, &mut next, &mut watch);
                }
            }
            level = next;
        }
        self.files.retain(|path, _| seen.contains(path));

        let mut manifests: BTreeMap<String, String> = BTreeMap::new();
        let own = graph.local.iter().map(|c| (format!("{}/Cargo.toml", c.package), c.dir.join("Cargo.toml")));
        let shared = graph.workspace.iter().filter_map(|p| Some((p.file_name()?.to_string_lossy().into_owned(), p.clone())));
        for (name, path) in own.chain(shared) {
            if let Ok(text) = std::fs::read_to_string(&path) {
                manifests.insert(name, text);
            }
            watch.insert(path);
        }
        if changed || manifests != self.manifests || named != self.named {
            let files = named.iter().map(|(name, path)| (name.as_str(), &self.files[path].1.file));
            self.text = compiled_text(files, manifests.iter().map(|(n, t)| (n.as_str(), t.as_str())));
            self.manifests = manifests;
            self.named = named;
        }
        (self.text.clone(), watch)
    }

    /// Whether `path` is as it was last read; true for one that isn't there.
    fn is_current(&self, path: &PathBuf) -> bool {
        let now = stamp([path]);
        match self.files.get(path) {
            Some((then, _)) => *then == now,
            None => now[path].is_none(),
        }
    }

    /// Keep what a file read as, and say whether it holds something else
    /// now: a comment is no change. One that doesn't parse keeps what it last
    /// held, so nothing builds until it parses again.
    fn keep(&mut self, path: PathBuf, stamps: Stamps, text: Text) -> bool {
        let last = self.files.remove(&path).map(|(_, kept)| kept);
        let kept = match (text, &last) {
            (Text::Gone, last) => return last.is_some(),
            (Text::Broken(_), Some(last)) if last.parsed => last.clone(),
            (Text::Broken(bytes), _) => Kept { file: SourceFile::opaque(&bytes), parsed: false },
            (Text::Parsed(file), _) => Kept { file, parsed: true },
        };
        let changed = last.as_ref() != Some(&kept);
        self.files.insert(path, (stamps, kept));
        changed
    }
}

/// A file as it was read just now.
enum Text {
    Gone,
    Parsed(SourceFile),
    Broken(String),
}

/// The files a thread takes before a second one is worth starting.
const FILES_PER_THREAD: usize = 32;

/// Read and parse `paths`. A framework checkout is a few thousand files, so
/// many are shared out over the machine's cores. Each thread ends with the
/// call: the spans `proc_macro2` keeps live as long as their thread.
fn read_all(paths: Vec<PathBuf>) -> Vec<(PathBuf, Stamps, Text)> {
    let cores = std::thread::available_parallelism().map_or(1, usize::from);
    let threads = paths.len().div_ceil(FILES_PER_THREAD).min(cores);
    if threads <= 1 {
        return paths.into_iter().map(read_one).collect();
    }
    let (send, out) = mpsc::channel();
    std::thread::scope(|scope| {
        for own in 0..threads {
            let (send, paths) = (send.clone(), &paths);
            let work = move || {
                for path in paths.iter().skip(own).step_by(threads) {
                    let _ = send.send(read_one(path.clone()));
                }
            };
            std::thread::Builder::new().name("design-source-text".into()).stack_size(crate::STACK).spawn_scoped(scope, work).expect("start a thread");
        }
    });
    drop(send);
    out.into_iter().collect()
}

fn read_one(path: PathBuf) -> (PathBuf, Stamps, Text) {
    // Stamped first: a write in between is read again next time.
    let stamps = stamp([&path]);
    let text = match std::fs::read_to_string(&path) {
        Err(_) => Text::Gone,
        Ok(text) => SourceFile::read(&text, &declares).map_or_else(|| Text::Broken(text), Text::Parsed),
    };
    (path, stamps, text)
}

/// The names a sheet or a data type declares, from the macro itself.
fn declares(kind: &str, tokens: proc_macro2::TokenStream) -> Option<Vec<String>> {
    declared_names(match kind {
        "component_styles" => runtime_macros_expand::component_styles(tokens),
        "stylesheet" => runtime_macros_expand::stylesheet(tokens),
        "PropControl" => runtime_macros_expand::derive_prop_control(tokens),
        "IdealystSchema" => runtime_macros_expand::derive_idealyst_schema(tokens),
        "Tokens" => runtime_macros_expand::derive_tokens(tokens),
        _ => return None,
    })
}

/// What a file is called in the text: the same wherever the project is.
fn name_of(krate: &LocalCrate, path: &Path) -> String {
    format!("{}/{}", krate.package, path.strip_prefix(&krate.dir).unwrap_or(path).display())
}

/// The files `line` of the file `of` may mean, and where one that isn't
/// there yet would appear.
fn children(of: &Visit, line: &ModLine, next: &mut Vec<Visit>, watch: &mut BTreeSet<PathBuf>) {
    let Some(parent) = of.path.parent() else { return };
    let mut own = parent.to_path_buf();
    if !of.beside {
        own.extend(of.path.file_stem());
    }
    own.extend(&line.inside);
    // An attribute's path starts from the file's folder, and inside an
    // inline module from that module's.
    let from = if line.inside.is_empty() { parent } else { &own };
    let mut found = false;
    let mut add = |path: PathBuf, beside: bool| {
        if path.is_file() {
            found = true;
            next.push(Visit { krate: of.krate, path, beside });
        }
    };
    line.path.iter().chain(&line.cfg_paths).for_each(|p| add(tidy(&from.join(p)), true));
    if line.path.is_none() {
        add(own.join(format!("{}.rs", line.name)), false);
        add(own.join(&line.name).join("mod.rs"), true);
    }
    if !found {
        let missing = line.path.as_ref().map_or_else(|| own.join(format!("{}.rs", line.name)), |p| tidy(&from.join(p)));
        watch.extend(missing.parent().map(Path::to_path_buf));
        watch.insert(missing);
    }
}

/// `path` with its `..` steps taken, so one file has one name.
fn tidy(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            std::path::Component::ParentDir => {
                out.pop();
            }
            std::path::Component::CurDir => {}
            part => out.push(part),
        }
    }
    out
}

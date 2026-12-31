//! The components of a project and of every crate it depends on, read from
//! source (docs/specs/3868-design-primitives.md §9.6). Nothing is compiled.
//!
//! A [`Reader`] holds one project. Each [`Reader::read`] gives a
//! [`Snapshot`]: a [`SourceCatalog`] with every component found, a
//! declarative one with its format-3 definition, and what is wrong with the
//! source now.
//!
//! **Which crates.** `cargo metadata` gives the dependency graph; it runs
//! again only when a manifest or the lockfile changes. A crate that doesn't
//! reach the component macros is never opened. The others are searched as
//! text, and read when they hold a declarative component or a `#[theme]`,
//! when the project names them and they hold any component, or when a read
//! crate depends on them for a type or a component.
//!
//! **Themes.** A `#[theme]` fn's values come from its source the same way
//! ([`SourceCatalog::themes`], §9.7).
//!
//! **What a second read costs.** The file stamps of what can change: the
//! project, workspace members and path dependencies. A file is expanded again
//! only when its text differs, or a macro it calls does. A registry crate is
//! read once.
//!
//! **What a build would see** ([`Snapshot::compiled`]). The same read says
//! whether an edit needs a compiler: the text of every local crate the
//! project is built from, without what the interpreter draws from data.
//!
//! **A broken file** keeps the components it last gave, each with the error.
//!
//! The macros' own expansion does the reading ([`catalog_scan::read`]) and
//! the catalog makes the definitions, as for a compiled catalog: there is no
//! second lowering.

mod build;
mod compiled;
mod files;
mod themes;
mod tokens;

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use catalog_scan::plan::{graph, Graph};
use catalog_scan::read::CrateRead;
use catalog_scan::MacroCrate;
use design_manifest::Manifest;
use design_model::vocab::SourceCatalog;

pub use runtime_macros_parse::CompiledText;

use files::{stamp, Search, Stamps};

/// How often [`Reader::poll`] looks at the files.
pub const POLL: Duration = Duration::from_millis(200);

/// The stack a scan runs on: the macros recurse through the bodies they
/// expand.
const STACK: usize = 64 * 1024 * 1024;

/// What one read found.
#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    /// Empty for a folder that isn't a Cargo project.
    pub catalog: SourceCatalog,
    /// What is wrong with the source of the crates that can change.
    pub problems: Vec<Problem>,
    /// What couldn't be read at all, said once: no dependency graph, or a
    /// second version of a crate left out.
    pub notes: Vec<String>,
    /// What a build of the project would see (§8.7): two snapshots with the
    /// same digest need no build between them.
    pub compiled: CompiledText,
    /// Goes up when anything above changes.
    pub generation: u64,
    /// The packages whose files were opened, and how many files this read
    /// expanded.
    pub opened: Vec<String>,
    pub expanded: usize,
}

/// Something wrong with a source file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    /// As [`design_model::vocab::SourceComponent::file`] has it.
    pub file: String,
    /// 1-based; 0 when it is about the file as a whole.
    pub line: usize,
    pub message: String,
}

/// Reads one project, again and again. Clones share what was read.
#[derive(Clone)]
pub struct Reader(Arc<Mutex<State>>);

struct State {
    dir: PathBuf,
    manifest: Arc<Manifest>,
    graph: Option<Graph>,
    /// The graph's input files when it was made, or last failed.
    planned: Stamps,
    /// By crate directory.
    searched: HashMap<PathBuf, Search>,
    read: HashMap<PathBuf, CrateRead>,
    tokens: tokens::Themes,
    compiled: compiled::Compiled,
    /// The files whose change a poll looks for, as the last read saw them.
    watched: Stamps,
    /// A change the last poll saw, read once the files hold still.
    settling: Option<Stamps>,
    polled: Option<Instant>,
    last: Option<Arc<Snapshot>>,
}

impl Reader {
    /// A reader of the project at `dir`, the folder with its `Cargo.toml`.
    /// `manifest` is the framework's, which says what kind each token a
    /// theme sets is.
    pub fn new(dir: &Path, manifest: Manifest) -> Reader {
        Reader(Arc::new(Mutex::new(State {
            dir: dir.to_owned(),
            manifest: Arc::new(manifest),
            graph: None,
            planned: Stamps::new(),
            searched: HashMap::new(),
            read: HashMap::new(),
            tokens: tokens::Themes::default(),
            compiled: compiled::Compiled::default(),
            watched: Stamps::new(),
            settling: None,
            polled: None,
            last: None,
        })))
    }

    /// Whether there is a Cargo project to read.
    pub fn is_cargo(&self) -> bool {
        self.state().dir.join("Cargo.toml").exists()
    }

    /// What the source says now.
    pub fn read(&self) -> Arc<Snapshot> {
        self.state().read()
    }

    /// What the source said a moment ago, for a caller that asks many times
    /// a second: the files are looked at every [`POLL`], and a change is
    /// read once they have held still for one more, so a save caught halfway
    /// isn't. A new file or crate that nothing read names is seen by the next
    /// [`Reader::read`].
    pub fn poll(&self) -> Arc<Snapshot> {
        self.state().poll()
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl State {
    fn poll(&mut self) -> Arc<Snapshot> {
        let Some(last) = self.last.clone() else { return self.read() };
        if self.polled.is_some_and(|t| t.elapsed() < POLL) {
            return last;
        }
        self.polled = Some(Instant::now());
        let now = stamp(self.watched.keys());
        if now == self.watched {
            self.settling = None;
            return last;
        }
        if self.settling.as_ref() != Some(&now) {
            self.settling = Some(now);
            return last;
        }
        self.read()
    }

    fn read(&mut self) -> Arc<Snapshot> {
        self.settling = None;
        self.polled = Some(Instant::now());
        let mut next = self.scan();
        if let Some(last) = &self.last {
            let same = last.catalog == next.catalog && last.problems == next.problems && last.notes == next.notes && last.compiled == next.compiled;
            next.generation = if same { last.generation } else { last.generation + 1 };
        }
        let next = Arc::new(next);
        self.last = Some(next.clone());
        next
    }

    /// Make the graph again when a file it comes from changed. An error
    /// keeps the last one.
    fn plan(&mut self) -> Option<String> {
        let manifest = self.dir.join("Cargo.toml");
        let now = stamp(self.planned.keys().chain([&manifest]));
        if now == self.planned {
            return None;
        }
        let (error, inputs) = match graph(&self.dir) {
            Ok(g) => {
                let inputs = g.inputs.clone();
                self.graph = Some(g);
                (None, inputs)
            }
            Err(e) => (Some(format!("The project's dependencies can't be read: {e:#}")), self.planned.keys().cloned().collect()),
        };
        // `cargo metadata` may write the lockfile: stamp after it ran.
        self.planned = stamp(inputs.iter().chain([&manifest]));
        error
    }

    fn scan(&mut self) -> Snapshot {
        if !self.dir.join("Cargo.toml").exists() {
            self.watched = stamp([&self.dir.join("Cargo.toml")]);
            return Snapshot::default();
        }
        // An error is said until the graph is made again.
        let kept = self.last.iter().flat_map(|s| &s.notes).filter(|n| n.starts_with("The project's dependencies")).cloned();
        let mut notes: Vec<String> = kept.collect();
        let before = self.planned.clone();
        let failed = self.plan();
        if self.planned != before {
            notes = failed.into_iter().collect();
        }
        let Some(graph) = self.graph.clone() else {
            self.watched = self.planned.clone();
            return Snapshot { notes, ..Snapshot::default() };
        };

        for krate in &graph.crates {
            let searched = self.searched.entry(krate.dir.clone()).or_default();
            if krate.local || !searched.done {
                searched.update(&krate.scan.root);
            }
        }
        let (set, left_out) = self.read_set(&graph);
        notes.extend(left_out);
        let sources = |i: usize| MacroCrate {
            name: graph.crates[i].scan.name.clone(),
            src_dir: graph.crates[i].scan.root.parent().map(Path::to_path_buf).unwrap_or_default(),
        };
        let mut expanded = 0;
        let State { read, tokens, compiled, manifest, dir, .. } = self;
        // Token spans are kept per thread for as long as it lives, and the
        // expansion recurses deeply: a thread per read.
        let built = std::thread::scope(|scope| {
            let work = || {
                for &i in &set {
                    let krate = &graph.crates[i];
                    let previous = read.get(&krate.dir);
                    if previous.is_some() && !krate.local {
                        continue;
                    }
                    let macros: Vec<MacroCrate> = closure(&graph, i).into_iter().skip(1).map(sources).collect();
                    let next = catalog_scan::read::read(&krate.scan, &macros, previous, &|p| std::fs::read_to_string(p));
                    expanded += next.expanded;
                    read.insert(krate.dir.clone(), next);
                }
                (build::build(&graph, &set, read, tokens, manifest, dir), compiled.read(&graph))
            };
            std::thread::Builder::new().name("design-source".into()).stack_size(STACK).spawn_scoped(scope, work).map(|t| t.join())
        });
        let ((catalog, problems), (compiled, sources)) = match built {
            Ok(Ok(built)) => built,
            Ok(Err(_)) => {
                notes.push("Reading the project's source failed; this is a bug in design-source.".into());
                let last = self.last.as_ref().map(|l| ((l.catalog.clone(), l.problems.clone()), (l.compiled.clone(), Default::default())));
                last.unwrap_or_default()
            }
            Err(e) => {
                notes.push(format!("The project's source can't be read: {e}"));
                Default::default()
            }
        };

        let mut watch: BTreeSet<PathBuf> = self.planned.keys().cloned().chain(sources).collect();
        for krate in set.iter().map(|&i| &graph.crates[i]).filter(|k| k.local) {
            for file in self.read.get(&krate.dir).into_iter().flat_map(CrateRead::files) {
                // A module's file that isn't there yet may arrive as
                // `name.rs` or in a folder: its parent shows either.
                if !file.exists() {
                    watch.extend(file.parent().map(Path::to_path_buf));
                }
                watch.insert(file.to_path_buf());
            }
        }
        self.watched = stamp(&watch);
        let opened = graph.crates.iter().map(|k| k.package.clone()).collect();
        Snapshot { catalog, problems, notes, compiled, generation: 1, opened, expanded }
    }

    /// The crates to read, and what to say of those left out.
    fn read_set(&self, graph: &Graph) -> (Vec<usize>, Vec<String>) {
        let marks = |i: usize| self.searched.get(&graph.crates[i].dir).map(|s| s.marks()).unwrap_or_default();
        let mut set: BTreeSet<usize> = BTreeSet::new();
        for (i, krate) in graph.crates.iter().enumerate() {
            let named = krate.namespace.is_some() && marks(i).component;
            if Some(i) == graph.root || named || marks(i).declarative || marks(i).theme {
                set.insert(i);
            }
        }
        let used: Vec<usize> = set.iter().flat_map(|&i| graph.crates[i].deps.iter().copied()).filter(|&d| marks(d).component || marks(d).types).collect();
        set.extend(used);
        // A catalog knows a crate by its name alone, so of two versions one
        // is read: the project's own dependency, else the newest.
        let version = |i: usize| -> Vec<u64> { graph.crates[i].version.split(['.', '-', '+']).map(|p| p.parse().unwrap_or(0)).collect() };
        let mut notes = Vec::new();
        let mut kept: Vec<usize> = Vec::new();
        for i in set {
            let Some(at) = kept.iter().position(|&k| graph.crates[k].scan.name == graph.crates[i].scan.name) else {
                kept.push(i);
                continue;
            };
            let rank = |i: usize| (graph.crates[i].namespace.is_some(), version(i));
            let (keep, drop) = if rank(i) > rank(kept[at]) { (i, kept[at]) } else { (kept[at], i) };
            kept[at] = keep;
            if marks(drop).declarative {
                let (k, d) = (&graph.crates[keep], &graph.crates[drop]);
                notes.push(format!("{} {} isn't read: the project also has {}, which is.", d.package, d.version, k.version));
            }
        }
        (kept, notes)
    }
}

/// `from` and every crate it reaches, nearest first.
pub(crate) fn closure(graph: &Graph, from: usize) -> Vec<usize> {
    let mut out = vec![from];
    let mut at = 0;
    while let Some(&i) = out.get(at) {
        for &d in &graph.crates[i].deps {
            if !out.contains(&d) {
                out.push(d);
            }
        }
        at += 1;
    }
    out
}

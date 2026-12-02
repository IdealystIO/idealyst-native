//! Which functions of a patch differ from the base, and which of them
//! the jump table has to redirect.
//!
//! A patch re-emits whole crates. Unfiltered, every function of theirs
//! whose address the patch takes gets a jump-table entry: 32,195 for a
//! one-line edit in a crate ~30 others depend on (CrewForge), where a
//! leaf crate's edit redirected 2,170. Linking, resolving and stripping
//! all of that, and installing the table on the page, cost ~1.6 s of a
//! 3.6 s save. Almost none of it changed.
//!
//! # What "unchanged" can be compared against
//!
//! Not the base module: the base is compiled for a fixed address space
//! and a patch as position-independent code, so the same source compiles
//! to different instructions. What CAN be compared is a patch replay of
//! the crate against a replay of its BASE sources, with the same flags —
//! which is exactly what the background seed (`hotpatch_build`'s
//! `SeedQueue`) produces after every base build. Its objects are digested
//! per function (a [`CrateFns`]) and kept as the crate's baseline.
//!
//! A function's digest covers its type and its body bytes, with every
//! relocation site replaced by what it refers to: a function, global or
//! table by symbol name, a call_indirect type by its signature, and a
//! data symbol by its name, its bytes and the relocations inside them
//! (string literals are anonymous symbols named by position, so a name
//! alone would equate `"a"` with `"b"`). Two functions with one digest
//! compile to the same code against the same symbols.
//!
//! # Why an unchanged function may still need redirecting
//!
//! A patch does not write to the page's `__indirect_function_table`: its jump
//! table is a map only `dev_hot::call` reads, and only a component's
//! `__<Name>_hot_impl` and the app root (`glue::__hot_root`) are called that
//! way. Every other call in base code, direct or through a vtable or `fn`
//! pointer, runs the base's copy. So an unchanged function that calls a
//! changed one, takes its address, or refers to a vtable holding it must be
//! redirected too, up to the component or root whose rebuild reaches it
//! ([`plan`]). A changed function some path reaches from neither is an
//! escape ([`RedirectPlan::escapes`]): the patch could not make the page run
//! it there, so the build rebuilds instead. A closure built by base code that outlives
//! the rebuild keeps its base body, which is why the slots are not simply
//! overwritten: a new body could read an old instance whose
//! captures have a different layout.
//!
//! Anything this cannot account for turns the filter off for that patch
//! (every function redirected): a crate with no baseline, an
//! object it cannot parse, a relocation kind it does not know.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;

use anyhow::{bail, Context, Result};
use sha2::{Digest as _, Sha256};
use wasmparser::{Parser, Payload, RelocationType, SymbolFlags, SymbolInfo};

/// One defined function of a crate's objects.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FnFacts {
    /// See the module docs.
    pub digest: [u8; 16],
    /// Functions it calls directly, by symbol name.
    pub calls: Vec<String>,
    /// Functions whose address (table slot) it takes, by symbol name.
    pub addr_of: Vec<String>,
    /// Data symbols it refers to, by name: how a function reaches a vtable.
    pub data_refs: Vec<String>,
}

/// Every defined function of one crate's objects, by symbol name, and
/// the data symbols that take a function's address (a vtable, a `static`
/// holding a `fn` pointer): `(data symbol, function)`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CrateFns {
    pub fns: HashMap<String, FnFacts>,
    pub data_addr_of: Vec<(String, String)>,
    /// Data symbols that point at other data symbols (a vtable inside a
    /// `static`): `(holder, data symbol)`.
    pub data_data_of: Vec<(String, String)>,
    /// What each object file defines and needs, for [`keep_objects`].
    pub objects: Vec<ObjectFacts>,
    /// The constructors the crate's objects declare (`__ctor` from
    /// `ctor`, a `web_glue::import!` registration): the page runs a patch's
    /// own when it loads it, so a changed one runs without any redirect.
    pub ctors: std::collections::BTreeSet<String>,
}

/// One object file of a crate's replay, as the link sees it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ObjectFacts {
    pub path: std::path::PathBuf,
    /// Every function and data symbol it defines, local ones included.
    pub defines: Vec<String>,
    /// Every function and data symbol it references but does not define:
    /// what the link resolves against the other objects (or, failing
    /// them, imports from the base).
    pub refs: Vec<String>,
    /// Whether it declares constructors, which the page runs when it
    /// loads the patch.
    pub init: bool,
}

impl CrateFns {
    /// Digest every object of a crate's replay.
    pub fn of_objects(objects: &[impl AsRef<Path>]) -> Result<Self> {
        let mut out = CrateFns::default();
        for path in objects {
            let path = path.as_ref();
            let bytes = std::fs::read(path).with_context(|| format!("read {}", path.display()))?;
            let mut one = analyze_object(&bytes).with_context(|| format!("digesting {}", path.display()))?;
            for o in &mut one.objects {
                o.path = path.to_path_buf();
            }
            out.merge(one);
        }
        Ok(out)
    }

    fn merge(&mut self, other: CrateFns) {
        for (name, facts) in other.fns {
            match self.fns.get_mut(&name) {
                // One symbol defined in two objects (a COMDAT copy). Equal
                // copies are one function; unequal ones get a digest of
                // both, so the pair matches only the same pair again.
                Some(existing) if existing.digest != facts.digest => {
                    let (a, b) = if existing.digest < facts.digest {
                        (existing.digest, facts.digest)
                    } else {
                        (facts.digest, existing.digest)
                    };
                    let mut h = Sha256::new();
                    h.update(a);
                    h.update(b);
                    existing.digest = truncate(h.finalize().into());
                    existing.calls.extend(facts.calls);
                    existing.addr_of.extend(facts.addr_of);
                    existing.data_refs.extend(facts.data_refs);
                }
                Some(_) => {}
                None => {
                    self.fns.insert(name, facts);
                }
            }
        }
        self.data_addr_of.extend(other.data_addr_of);
        self.data_data_of.extend(other.data_data_of);
        self.objects.extend(other.objects);
        self.ctors.extend(other.ctors);
    }
}

/// The objects a trimmed patch links: those defining a function the plan
/// redirects through a slot or something that takes its address
/// ([`RedirectPlan::roots`]), those declaring constructors, and every
/// object defining a symbol a kept one references — transitively. Each
/// kept object is linked whole, as before trimming existed.
///
/// Whole objects rather than a garbage-collected link, for two reasons
/// that both showed on a real app: a GC root has to be EXPORTED, and the
/// linker only exports global symbols, so a local address-taker (an
/// anonymous vtable, a private fn) was dropped and took its target's
/// table slot with it; and dropped code would drop constructors the page
/// runs. A reference across objects is always by a global name, so
/// keeping every definer of every referenced name loses nothing a kept
/// object needs.
pub fn keep_objects(plan: &RedirectPlan, crates: &[&CrateFns]) -> Vec<std::path::PathBuf> {
    let all: Vec<&ObjectFacts> = crates.iter().flat_map(|c| c.objects.iter()).collect();
    let mut definers: HashMap<&str, Vec<usize>> = HashMap::new();
    for (i, o) in all.iter().enumerate() {
        for d in &o.defines {
            definers.entry(d.as_str()).or_default().push(i);
        }
    }
    let mut kept = vec![false; all.len()];
    let mut stack: Vec<usize> = all
        .iter()
        .enumerate()
        .filter(|(_, o)| o.init || o.defines.iter().any(|d| plan.roots.contains(d)))
        .map(|(i, _)| i)
        .collect();
    while let Some(i) = stack.pop() {
        if std::mem::replace(&mut kept[i], true) {
            continue;
        }
        for r in &all[i].refs {
            stack.extend(definers.get(r.as_str()).into_iter().flatten().copied().filter(|j| !kept[*j]));
        }
    }
    all.iter().zip(kept).filter(|(_, k)| *k).map(|(o, _)| o.path.clone()).collect()
}

/// What the jump table redirects, and what the patch link keeps.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RedirectPlan {
    /// Functions that differ from the base, or reach one by a direct call, an
    /// address they take or a vtable they refer to.
    pub redirect: BTreeSet<String>,
    /// [`Self::slotted`], plus whatever takes the address of one of them
    /// — a function, or a data symbol: the objects defining these are the
    /// ones a trimmed link starts from ([`keep_objects`]), so each of them
    /// keeps its table slot.
    pub roots: BTreeSet<String>,
    /// The members of `redirect` whose address something in the patch's
    /// objects takes: the ones the patch gives a table slot, so the only
    /// ones a jump table can redirect. (The base's table holds every
    /// function; a patch's only those it points at.) After a trimmed link
    /// each of these must still have its slot.
    pub slotted: BTreeSet<String>,
    /// How many functions differ from the base.
    pub changed: usize,
    /// Changed functions the patch cannot make the page run, each with the
    /// function its callers top out at: `(changed, top)`. A redirect only
    /// takes effect where the page calls through `dev_hot::call`, which is a
    /// component's hot impl or a hot entry (`is_entry`). A changed function
    /// with a chain of callers that reaches neither, ending at a function
    /// nothing in the patch calls (the app root, called from outside), runs
    /// its base body on that path however the table is set. A patch with
    /// any of these must rebuild instead.
    pub escapes: Vec<(String, String)>,
}

/// The plan for a patch of these crates: each crate's facts now, beside
/// its baseline. `None` when any crate has no baseline — nothing can be
/// proven unchanged there, so every function is redirected.
pub fn plan(crates: &[(&CrateFns, Option<&CrateFns>)]) -> Option<RedirectPlan> {
    plan_with(crates, &|_| false, &|_| true, &|_| true)
}

/// [`plan`], with `is_entry` naming functions the page calls through
/// `dev_hot::call` besides components' hot impls (the app root, when the
/// boot path calls it that way), and `is_own` the functions an escape is
/// looked for from: those the patched crates' source defines, not a
/// dependency's generic instantiated here, whose digest can differ with no
/// edit. `escapes_at` says whether a function nothing in the patch calls
/// counts as an escape when a path tops out there: a plain function (the
/// app root, a boot function) does; a trait method the framework dispatches
/// to (`<T as BuildElement>::build`, `<T as OverlayProps>::overlay_build`)
/// is macro glue that only an edit changing the component's shape changes,
/// and such an edit rebuilds anyway, while codegen shuffles it on unrelated
/// saves.
pub fn plan_with(
    crates: &[(&CrateFns, Option<&CrateFns>)],
    is_entry: &dyn Fn(&str) -> bool,
    is_own: &dyn Fn(&str) -> bool,
    escapes_at: &dyn Fn(&str) -> bool,
) -> Option<RedirectPlan> {
    let mut changed: HashSet<&str> = HashSet::new();
    // Changed functions the base has: a function new to the base is in no
    // running code path yet, so it cannot be stuck on an old body.
    let mut changed_existing: Vec<&str> = Vec::new();
    for (now, baseline) in crates {
        let baseline = (*baseline)?;
        for (name, facts) in &now.fns {
            match baseline.fns.get(name).map(|b| b.digest) {
                Some(d) if d == facts.digest => {}
                Some(_) => {
                    changed.insert(name.as_str());
                    if is_own(name) {
                        changed_existing.push(name.as_str());
                    }
                }
                None => {
                    changed.insert(name.as_str());
                }
            }
        }
    }

    // Reverse edges across every crate of the patch: a dependent's function
    // reaches a library's by name.
    let mut callers: HashMap<&str, Vec<&str>> = HashMap::new();
    let mut takers: HashMap<&str, Vec<&str>> = HashMap::new();
    let mut data_readers: HashMap<&str, Vec<&str>> = HashMap::new();
    let mut data_holders_of_fn: HashMap<&str, Vec<&str>> = HashMap::new();
    let mut data_holders_of_data: HashMap<&str, Vec<&str>> = HashMap::new();
    for (now, _) in crates {
        for (name, facts) in &now.fns {
            for callee in &facts.calls {
                callers.entry(callee.as_str()).or_default().push(name.as_str());
            }
            for target in &facts.addr_of {
                takers.entry(target.as_str()).or_default().push(name.as_str());
            }
            for data in &facts.data_refs {
                data_readers.entry(data.as_str()).or_default().push(name.as_str());
            }
        }
        for (holder, f) in &now.data_addr_of {
            data_holders_of_fn.entry(f.as_str()).or_default().push(holder.as_str());
        }
        for (holder, data) in &now.data_data_of {
            data_holders_of_data.entry(data.as_str()).or_default().push(holder.as_str());
        }
    }
    let mut redirect: BTreeSet<String> = BTreeSet::new();
    let mut stack: Vec<&str> = changed.iter().copied().collect();
    while let Some(f) = stack.pop() {
        if !redirect.insert(f.to_string()) {
            continue;
        }
        stack.extend(callers.get(f).into_iter().flatten().copied());
        // `dev_hot::call` reaches a component's hot impl through the jump
        // table, so what takes its address need not be redirected.
        if is_hot_impl(f) {
            continue;
        }
        stack.extend(takers.get(f).into_iter().flatten().copied());
        let mut holders: Vec<&str> = data_holders_of_fn.get(f).cloned().unwrap_or_default();
        let mut seen: HashSet<&str> = HashSet::new();
        while let Some(data) = holders.pop() {
            if seen.insert(data) {
                stack.extend(data_readers.get(data).into_iter().flatten().copied());
                holders.extend(data_holders_of_data.get(data).into_iter().flatten().copied());
            }
        }
    }

    // Upward from each changed function, stopping at what the page calls
    // through `dev_hot::call`: every path must end at one of those. The
    // walk above goes PAST a hot impl on purpose (its wrapper is
    // redirected too), so this one is separate.
    let up = |f: &str| -> Vec<&str> {
        let mut out: Vec<&str> = callers.get(f).cloned().unwrap_or_default();
        out.extend(takers.get(f).into_iter().flatten().copied());
        let mut holders: Vec<&str> = data_holders_of_fn.get(f).cloned().unwrap_or_default();
        let mut seen: HashSet<&str> = HashSet::new();
        while let Some(data) = holders.pop() {
            if seen.insert(data) {
                out.extend(data_readers.get(data).into_iter().flatten().copied());
                holders.extend(data_holders_of_data.get(data).into_iter().flatten().copied());
            }
        }
        out
    };
    // A constructor runs when the page loads the patch: an entry too.
    let ctors: HashSet<&str> = crates.iter().flat_map(|(now, _)| now.ctors.iter().map(String::as_str)).collect();
    let mut escapes: Vec<(String, String)> = Vec::new();
    changed_existing.sort_unstable();
    for start in changed_existing {
        let mut seen: HashSet<&str> = HashSet::new();
        let mut stack = vec![start];
        while let Some(f) = stack.pop() {
            if !seen.insert(f) || is_hot_impl(f) || is_entry(f) || ctors.contains(f) {
                continue;
            }
            let above = up(f);
            if above.is_empty() {
                if escapes_at(f) {
                    escapes.push((start.to_string(), f.to_string()));
                    break;
                }
                continue;
            }
            stack.extend(above);
        }
    }

    let mut slotted = BTreeSet::new();
    for (now, _) in crates {
        for facts in now.fns.values() {
            slotted.extend(facts.addr_of.iter().filter(|t| redirect.contains(*t)).cloned());
        }
        slotted.extend(now.data_addr_of.iter().filter(|(_, f)| redirect.contains(f)).map(|(_, f)| f.clone()));
    }
    // Only a slotted function can be redirected; the rest of `redirect`
    // is in the patch only as something a slotted one calls, which the
    // link keeps by itself.
    let mut roots = slotted.clone();
    for (now, _) in crates {
        for (name, facts) in &now.fns {
            if facts.addr_of.iter().any(|t| redirect.contains(t)) {
                roots.insert(name.clone());
            }
        }
        for (data, f) in &now.data_addr_of {
            if redirect.contains(f) {
                roots.insert(data.clone());
            }
        }
    }
    Some(RedirectPlan { redirect, roots, slotted, changed: changed.len(), escapes })
}

/// Whether `symbol` is a non-generic component's `__<Name>_hot_impl` itself
/// rather than a closure inside it, whose name also carries that path. A
/// generic component's does not match and is followed further up, which only
/// redirects more.
fn is_hot_impl(symbol: &str) -> bool {
    symbol.starts_with("_RNv") && symbol.ends_with("_hot_impl")
}

fn truncate(d: [u8; 32]) -> [u8; 16] {
    let mut out = [0u8; 16];
    out.copy_from_slice(&d[..16]);
    out
}

/// A symbol of the object's `linking` table, owned.
#[derive(Debug, Clone)]
enum Sym {
    Func { name: Option<String>, index: u32, undefined: bool },
    Data { name: String, def: Option<(u32, u32, u32)> },
    Global { name: Option<String>, index: u32 },
    /// A section, event or table symbol: identified by its debug text.
    #[allow(dead_code)]
    Other(String),
}

/// One object's facts. See the module docs for what a digest covers.
pub fn analyze_object(bytes: &[u8]) -> Result<CrateFns> {
    let mut types: Vec<String> = Vec::new();
    let mut func_imports: Vec<String> = Vec::new();
    let mut global_imports: Vec<String> = Vec::new();
    let mut func_types: Vec<u32> = Vec::new();
    let mut code_start: Option<usize> = None;
    let mut bodies: Vec<std::ops::Range<usize>> = Vec::new();
    let mut data_start: Option<usize> = None;
    // Absolute byte range of each data segment's contents.
    let mut segments: Vec<std::ops::Range<usize>> = Vec::new();
    let mut symbols: Vec<Sym> = Vec::new();
    let mut relocs: Vec<(u32, Vec<wasmparser::RelocationEntry>)> = Vec::new();
    let mut section_index = 0u32;
    let mut code_section = None;
    let mut data_section = None;
    let mut has_init = false;
    let mut init_symbols: Vec<u32> = Vec::new();

    for payload in Parser::new(0).parse_all(bytes) {
        let payload = payload?;
        let is_section = !matches!(
            payload,
            Payload::Version { .. } | Payload::End(_) | Payload::CodeSectionEntry(_)
        );
        match payload {
            Payload::TypeSection(r) => {
                for group in r {
                    for ty in group?.into_types() {
                        types.push(format!("{:?}", ty.composite_type));
                    }
                }
            }
            Payload::ImportSection(r) => {
                for import in r {
                    let import = import?;
                    match import.ty {
                        wasmparser::TypeRef::Func(_) => func_imports.push(import.name.to_string()),
                        wasmparser::TypeRef::Global(_) => global_imports.push(import.name.to_string()),
                        _ => {}
                    }
                }
            }
            Payload::FunctionSection(r) => {
                for t in r {
                    func_types.push(t?);
                }
            }
            Payload::CodeSectionStart { range, .. } => {
                code_start = Some(range.start);
                code_section = Some(section_index);
            }
            Payload::CodeSectionEntry(body) => bodies.push(body.range()),
            Payload::DataSection(r) => {
                data_start = Some(r.range().start);
                data_section = Some(section_index);
                for d in r {
                    let d = d?;
                    segments.push(d.range.end - d.data.len()..d.range.end);
                }
            }
            Payload::CustomSection(c) if c.name() == "linking" => {
                let reader = wasmparser::LinkingSectionReader::new(wasmparser::BinaryReader::new(
                    c.data(),
                    c.data_offset(),
                ))?;
                for sub in reader.subsections() {
                    let table = match sub? {
                        wasmparser::Linking::SymbolTable(table) => table,
                        wasmparser::Linking::InitFuncs(funcs) => {
                            for f in funcs {
                                init_symbols.push(f?.symbol_index);
                            }
                            has_init |= !init_symbols.is_empty();
                            continue;
                        }
                        _ => continue,
                    };
                    for s in table {
                        symbols.push(match s? {
                            SymbolInfo::Func { flags, index, name } => Sym::Func {
                                name: name.map(str::to_string),
                                index,
                                undefined: flags.contains(SymbolFlags::UNDEFINED),
                            },
                            SymbolInfo::Data { name, symbol, .. } => Sym::Data {
                                name: name.to_string(),
                                def: symbol.map(|d| (d.index, d.offset, d.size)),
                            },
                            SymbolInfo::Global { index, name, .. } => {
                                Sym::Global { name: name.map(str::to_string), index }
                            }
                            other => Sym::Other(format!("{other:?}")),
                        });
                    }
                }
            }
            Payload::CustomSection(c) if c.name().starts_with("reloc.") => {
                let reader = wasmparser::RelocSectionReader::new(wasmparser::BinaryReader::new(
                    c.data(),
                    c.data_offset(),
                ))?;
                let entries: Vec<_> = reader.entries().into_iter().collect::<Result<_, _>>()?;
                relocs.push((reader.section_index(), entries));
            }
            _ => {}
        }
        if is_section {
            section_index += 1;
        }
    }
    if symbols.is_empty() && !bodies.is_empty() {
        bail!("no `linking` symbol table: not a relocatable object");
    }

    let func_name = |sym: &Sym| -> Option<String> {
        match sym {
            Sym::Func { name: Some(n), .. } => Some(n.clone()),
            Sym::Func { name: None, index, .. } => func_imports.get(*index as usize).cloned(),
            _ => None,
        }
    };
    let code_relocs: Vec<wasmparser::RelocationEntry> = relocs
        .iter()
        .filter(|(s, _)| Some(*s) == code_section)
        .flat_map(|(_, e)| e.iter().copied())
        .collect();
    let data_relocs: Vec<wasmparser::RelocationEntry> = relocs
        .iter()
        .filter(|(s, _)| Some(*s) == data_section)
        .flat_map(|(_, e)| e.iter().copied())
        .collect();

    // A data symbol's identity: its name, bytes and the relocations in
    // them. Memoized; a cycle (two statics pointing at each other) falls
    // back to the name, which still differs when the name does.
    let mut data_ids: HashMap<u32, Vec<u8>> = HashMap::new();
    fn data_identity(
        index: u32,
        symbols: &[Sym],
        segments: &[std::ops::Range<usize>],
        data_start: Option<usize>,
        data_relocs: &[wasmparser::RelocationEntry],
        bytes: &[u8],
        memo: &mut HashMap<u32, Vec<u8>>,
        visiting: &mut HashSet<u32>,
    ) -> Vec<u8> {
        if let Some(id) = memo.get(&index) {
            return id.clone();
        }
        let Some(Sym::Data { name, def }) = symbols.get(index as usize) else {
            return b"?data".to_vec();
        };
        let mut h = Sha256::new();
        h.update(name.as_bytes());
        if let (Some((seg, off, size)), Some(start)) = (def, data_start) {
            if visiting.insert(index) {
                if let Some(range) = segments.get(*seg as usize) {
                    let lo = range.start + *off as usize;
                    let hi = (lo + *size as usize).min(range.end);
                    let mut cursor = lo;
                    let mut inside: Vec<_> = data_relocs
                        .iter()
                        .filter(|r| {
                            let at = start + r.offset as usize;
                            at >= lo && at < hi
                        })
                        .collect();
                    inside.sort_by_key(|r| r.offset);
                    for r in inside {
                        let at = start + r.offset as usize;
                        h.update(&bytes[cursor..at]);
                        h.update([0xff, r.ty as u8]);
                        let target = match symbols.get(r.index as usize) {
                            Some(Sym::Data { .. }) => data_identity(
                                r.index, symbols, segments, data_start, data_relocs, bytes, memo, visiting,
                            ),
                            Some(Sym::Func { name, .. }) => name.clone().unwrap_or_default().into_bytes(),
                            Some(other) => format!("{other:?}").into_bytes(),
                            None => b"?".to_vec(),
                        };
                        h.update(&target);
                        h.update(r.addend.to_le_bytes());
                        cursor = (at + r.ty.extent()).min(hi);
                    }
                    h.update(&bytes[cursor.min(hi)..hi]);
                }
                visiting.remove(&index);
            }
        }
        let id = h.finalize()[..16].to_vec();
        memo.insert(index, id.clone());
        id
    }

    let mut out = CrateFns::default();
    for i in &init_symbols {
        if let Some(Sym::Func { name: Some(n), .. }) = symbols.get(*i as usize) {
            out.ctors.insert(n.clone());
        }
    }
    let mut facts = ObjectFacts { init: has_init, ..ObjectFacts::default() };
    for s in &symbols {
        match s {
            Sym::Func { name: Some(n), undefined: false, .. } => facts.defines.push(n.clone()),
            Sym::Func { undefined: true, .. } => {
                if let Some(n) = func_name(s) {
                    facts.refs.push(n);
                }
            }
            Sym::Data { name, def: Some(_) } => facts.defines.push(name.clone()),
            Sym::Data { name, def: None } => facts.refs.push(name.clone()),
            _ => {}
        }
    }
    out.objects.push(facts);
    let Some(code_start) = code_start else { return Ok(out) };
    let mut sorted = code_relocs.clone();
    sorted.sort_by_key(|r| r.offset);
    let mut next = 0usize;
    let mut visiting = HashSet::new();

    // Defined function index -> its symbol name.
    let mut defined: HashMap<u32, String> = HashMap::new();
    for s in &symbols {
        if let Sym::Func { name: Some(n), index, undefined: false } = s {
            defined.entry(*index).or_insert_with(|| n.clone());
        }
    }

    for (i, body) in bodies.iter().enumerate() {
        let index = (func_imports.len() + i) as u32;
        let ty = func_types.get(i).and_then(|t| types.get(*t as usize)).cloned().unwrap_or_default();
        let mut h = Sha256::new();
        h.update(ty.as_bytes());
        h.update([0]);
        let mut calls = Vec::new();
        let mut addr_of = Vec::new();
        let mut data_refs = Vec::new();
        let mut cursor = body.start;
        while next < sorted.len() && code_start + (sorted[next].offset as usize) < body.end {
            let r = sorted[next];
            next += 1;
            let at = code_start + r.offset as usize;
            if at < body.start {
                continue;
            }
            h.update(&bytes[cursor..at]);
            h.update([0xff, r.ty as u8]);
            let sym = symbols.get(r.index as usize);
            use RelocationType::*;
            match r.ty {
                TypeIndexLeb => {
                    h.update(types.get(r.index as usize).map(String::as_bytes).unwrap_or(b"?type"));
                }
                FunctionIndexLeb | FunctionIndexI32 => {
                    let name = sym.and_then(func_name).unwrap_or_default();
                    h.update(name.as_bytes());
                    calls.push(name);
                }
                TableIndexSleb | TableIndexI32 | TableIndexRelSleb | TableIndexSleb64
                | TableIndexI64 | TableIndexRelSleb64 => {
                    let name = sym.and_then(func_name).unwrap_or_default();
                    h.update(name.as_bytes());
                    addr_of.push(name);
                }
                GlobalIndexLeb | GlobalIndexI32 => match sym {
                    // A GOT entry for a function: its address.
                    Some(s @ Sym::Func { .. }) => {
                        let name = func_name(s).unwrap_or_default();
                        h.update(b"got.func");
                        h.update(name.as_bytes());
                        addr_of.push(name);
                    }
                    Some(Sym::Data { name, .. }) => {
                        data_refs.push(name.clone());
                        h.update(b"got.mem");
                        let id = data_identity(
                            r.index, &symbols, &segments, data_start, &data_relocs, bytes, &mut data_ids,
                            &mut visiting,
                        );
                        h.update(&id);
                    }
                    Some(Sym::Global { name, index }) => {
                        let n = name.clone().or_else(|| global_imports.get(*index as usize).cloned());
                        h.update(n.unwrap_or_default().as_bytes());
                    }
                    other => h.update(format!("{other:?}").as_bytes()),
                },
                MemoryAddrLeb | MemoryAddrSleb | MemoryAddrI32 | MemoryAddrRelSleb | MemoryAddrLeb64
                | MemoryAddrSleb64 | MemoryAddrI64 | MemoryAddrRelSleb64 | MemoryAddrTlsSleb
                | MemoryAddrTlsSleb64 | MemoryAddrLocrelI32 => {
                    if let Some(Sym::Data { name, .. }) = sym {
                        data_refs.push(name.clone());
                    }
                    let id = data_identity(
                        r.index, &symbols, &segments, data_start, &data_relocs, bytes, &mut data_ids,
                        &mut visiting,
                    );
                    h.update(&id);
                }
                TableNumberLeb => h.update(format!("{sym:?}").as_bytes()),
                FunctionOffsetI32 | FunctionOffsetI64 | SectionOffsetI32 | EventIndexLeb => {
                    bail!("relocation {:?} in code: not something a patch digest accounts for", r.ty)
                }
            }
            h.update(r.addend.to_le_bytes());
            cursor = (at + r.ty.extent()).min(body.end);
        }
        h.update(&bytes[cursor.min(body.end)..body.end]);
        let Some(name) = defined.get(&index).cloned() else {
            // A function no symbol names cannot be called or redirected
            // by name; it is part of whichever function references it.
            continue;
        };
        let facts = FnFacts { digest: truncate(h.finalize().into()), calls, addr_of, data_refs };
        out.merge(CrateFns { fns: HashMap::from([(name, facts)]), ..CrateFns::default() });
    }

    // Data symbols that hold a function's address, or another data symbol's.
    if let Some(start) = data_start {
        for r in &data_relocs {
            use RelocationType::*;
            let at = start + r.offset as usize;
            let holder = || {
                symbols.iter().find_map(|s| match s {
                    Sym::Data { name, def: Some((seg, off, size)) } => {
                        let range = segments.get(*seg as usize)?;
                        let lo = range.start + *off as usize;
                        (at >= lo && at < lo + *size as usize).then(|| name.clone())
                    }
                    _ => None,
                })
            };
            if matches!(r.ty, TableIndexI32 | TableIndexI64 | TableIndexSleb | TableIndexSleb64) {
                let Some(target) = symbols.get(r.index as usize).and_then(func_name) else { continue };
                if let Some(holder) = holder() {
                    out.data_addr_of.push((holder, target));
                }
            } else if matches!(r.ty, MemoryAddrI32 | MemoryAddrI64) {
                let Some(Sym::Data { name: target, .. }) = symbols.get(r.index as usize) else { continue };
                if let Some(holder) = holder() {
                    out.data_data_of.push((holder, target.clone()));
                }
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts(digest: u8, calls: &[&str], addr_of: &[&str]) -> FnFacts {
        FnFacts {
            digest: [digest; 16],
            calls: calls.iter().map(|s| s.to_string()).collect(),
            addr_of: addr_of.iter().map(|s| s.to_string()).collect(),
            data_refs: Vec::new(),
        }
    }

    fn krate(fns: &[(&str, FnFacts)]) -> CrateFns {
        CrateFns { fns: fns.iter().map(|(n, f)| (n.to_string(), f.clone())).collect(), ..CrateFns::default() }
    }

    /// The changed function, everything that reaches it by a direct call or
    /// its address (across crates), and the data holding its address —
    /// nothing else.
    #[test]
    fn the_plan_redirects_the_changed_and_what_reaches_them() {
        let lib_base = krate(&[("lib::g", facts(1, &[], &[])), ("lib::h", facts(2, &[], &[]))]);
        let lib_now = krate(&[("lib::g", facts(9, &[], &[])), ("lib::h", facts(2, &[], &[]))]);
        let app = krate(&[
            ("app::calls_g", facts(3, &["lib::g"], &[])),
            ("app::calls_caller", facts(4, &["app::calls_g"], &[])),
            ("app::calls_h", facts(5, &["lib::h"], &[])),
            ("app::points_at_g", facts(6, &[], &["lib::g"])),
            ("app::unrelated", facts(7, &[], &[])),
        ]);
        let mut app_with_data = app.clone();
        app_with_data.data_addr_of.push(("app::VTABLE".into(), "app::calls_g".into()));
        let p = plan(&[(&lib_now, Some(&lib_base)), (&app_with_data, Some(&app))]).unwrap();
        assert_eq!(p.changed, 1);
        assert_eq!(
            p.redirect.iter().map(String::as_str).collect::<Vec<_>>(),
            vec!["app::calls_caller", "app::calls_g", "app::points_at_g", "lib::g"]
        );
        assert!(p.roots.contains("app::points_at_g") && p.roots.contains("app::VTABLE"));
        assert!(!p.roots.contains("app::calls_caller"), "redirected only through its callee's slot: not a root");
        assert_eq!(
            p.slotted.iter().map(String::as_str).collect::<Vec<_>>(),
            vec!["app::calls_g", "lib::g"],
            "only what something points at gets a slot"
        );
        assert!(!p.roots.contains("app::unrelated") && !p.roots.contains("app::calls_h"));
    }

    /// `src` compiled the way a patch replay compiles a crate: a wasm32
    /// relocatable object, position-independent, many codegen units.
    fn compile(src: &str) -> CrateFns {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("lib.rs"), src).unwrap();
        let out = std::process::Command::new("rustc")
            .args([
                "--edition=2021", "--crate-type=lib", "--crate-name=fixture", "--target=wasm32-unknown-unknown",
                "--emit=obj", "-Crelocation-model=pic", "-Ccodegen-units=16", "-Copt-level=1",
                "-Cmetadata=fixed", "lib.rs",
            ])
            .current_dir(dir.path())
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        let objs: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.extension().is_some_and(|e| e == "o"))
            .collect();
        assert!(!objs.is_empty());
        CrateFns::of_objects(&objs).unwrap()
    }

    const SRC: &str = r#"
use core::hint::black_box;
#[inline(never)] pub fn label(i: usize) -> u8 { black_box("first").as_bytes()[i % 5] }
#[inline(never)] pub fn uses_label(i: usize) -> u32 { black_box(label(i)) as u32 + 1 }
#[inline(never)] pub fn far_caller(i: usize) -> u32 { black_box(uses_label(i)) * 2 }
#[inline(never)] pub fn independent(x: u32) -> u32 { x.wrapping_mul(31) ^ 7 }
#[inline(never)] pub fn pointer() -> fn(usize) -> u32 { far_caller }
"#;

    fn name<'a>(c: &'a CrateFns, part: &str) -> &'a str {
        c.fns.keys().find(|k| k.contains(part)).unwrap_or_else(|| panic!("no {part} in {:?}", c.fns.keys()))
    }

    const ROOTED: &str = r#"
use core::hint::black_box;
#[inline(never)] pub fn boot_line(i: usize) -> u8 { black_box("boot1").as_bytes()[i % 5] }
#[inline(never)] pub fn boot_app(i: usize) -> u32 { black_box(boot_line(i)) as u32 }
#[inline(never)] pub fn app(i: usize) -> u32 { black_box(boot_app(i)) + 1 }
#[inline(never)] pub fn row_line(i: usize) -> u8 { black_box("row01").as_bytes()[i % 5] }
#[allow(non_snake_case)]
#[inline(never)] pub fn __Row_hot_impl(i: usize) -> u32 { black_box(row_line(i)) as u32 }
#[allow(non_snake_case)]
#[inline(never)] pub fn Row(i: usize) -> u32 { let f: fn(usize) -> u32 = __Row_hot_impl; black_box(f)(i) }
#[inline(never)] pub fn mount(i: usize) -> u32 { black_box(Row(i)) + black_box(app(i)) }
"#;

    /// Regression (lumiboard): an edit in a plain function reached from the
    /// app root by direct calls patched "N functions redirected" and the page
    /// kept running the old body, because nothing on its path is called
    /// through `dev_hot::call`. The plan names it, with the function its
    /// callers top out at, so the build rebuilds instead.
    #[test]
    fn regression_an_edit_reached_only_from_the_root_escapes() {
        let base = compile(ROOTED);
        let now = compile(&ROOTED.replace("\"boot1\"", "\"boot2\""));
        let p = plan(&[(&now, Some(&base))]).unwrap();
        let (line, mount) = (name(&now, "9boot_line"), name(&now, "5mount"));
        assert_eq!(p.escapes, vec![(line.to_string(), mount.to_string())], "{p:?}");

        // Naming the root an entry (the boot path calls it through
        // `dev_hot::call`): the chain ends there, nothing escapes.
        let root = name(&now, "3app").to_string();
        let p = plan_with(&[(&now, Some(&base))], &|f| f == root, &|_| true, &|_| true).unwrap();
        assert!(p.escapes.is_empty(), "{p:?}");
    }

    /// An edit only a component's hot impl reaches stops there: the rebuild
    /// of that component runs it. Its wrapper's callers (up to the root)
    /// are not consulted.
    #[test]
    fn an_edit_under_a_hot_impl_does_not_escape() {
        let base = compile(ROOTED);
        let now = compile(&ROOTED.replace("\"row01\"", "\"row02\""));
        let p = plan(&[(&now, Some(&base))]).unwrap();
        assert!(p.changed > 0 && p.escapes.is_empty(), "{p:?}");
    }

    /// A constructor runs when the page loads the patch, so a changed one
    /// is reached without a redirect (a `web_glue::import!` added to a body
    /// changes the crate's registration constructor).
    #[test]
    fn a_changed_constructor_does_not_escape() {
        const CTOR: &str = r#"
#[used]
#[link_section = ".init_array"]
static INIT: extern "C" fn() = init;
#[no_mangle]
pub extern "C" fn init() { core::hint::black_box("ctor1"); }
"#;
        let base = compile(CTOR);
        let now = compile(&CTOR.replace("ctor1", "ctor2"));
        assert!(now.ctors.iter().any(|c| c == "init"), "the init function is recorded: {:?}", now.ctors);
        let p = plan(&[(&now, Some(&base))]).unwrap();
        assert!(p.changed > 0, "{p:?}");
        assert!(p.escapes.is_empty(), "{p:?}");
    }

    /// A function new to the base is on no running path: an addition nothing
    /// calls yet never starts an escape. (Adding it can renumber the
    /// anonymous literals other functions use, which makes THEM differ; with
    /// the root an entry those reach it and do not escape either.)
    #[test]
    fn a_new_uncalled_function_does_not_escape() {
        let base = compile(ROOTED);
        let now = compile(&format!("{ROOTED}\n#[inline(never)] pub fn added(x: u32) -> u32 {{ x ^ 9 }}\n"));
        let added = name(&now, "5added").to_string();
        let p = plan(&[(&now, Some(&base))]).unwrap();
        assert!(!p.escapes.iter().any(|(start, _)| *start == added), "{p:?}");
        let root = name(&now, "3app").to_string();
        let mount = name(&now, "5mount").to_string();
        let p = plan_with(&[(&now, Some(&base))], &|f| f == root || f == mount, &|_| true, &|_| true).unwrap();
        assert!(p.escapes.is_empty(), "{p:?}");
    }

    /// Against real rustc output. The same source digests the same; a
    /// string literal's edit (an anonymous data symbol, named by
    /// position) changes its function; the plan redirects it and every
    /// caller up the chain, and the function that takes one of their
    /// addresses — but not the unrelated one.
    #[test]
    fn real_objects_find_a_literal_edit_and_its_callers() {
        let base = compile(SRC);
        assert_eq!(compile(SRC).fns, base.fns, "two compiles of one source must digest the same");
        let now = compile(&SRC.replace("\"first\"", "\"later\""));
        let p = plan(&[(&now, Some(&base))]).unwrap();
        let (label, uses, far, indep, ptr) = (
            name(&now, "5label"),
            name(&now, "10uses_label"),
            name(&now, "10far_caller"),
            name(&now, "11independent"),
            name(&now, "7pointer"),
        );
        assert!(p.redirect.contains(label), "{p:?}");
        assert!(p.redirect.contains(uses) && p.redirect.contains(far), "callers up the chain: {p:?}");
        assert!(!p.redirect.contains(indep) && !p.roots.contains(indep), "{p:?}");
        assert!(p.roots.contains(ptr) && p.redirect.contains(ptr), "the address-taker runs base code otherwise: {p:?}");
        assert!(p.slotted.contains(far), "{p:?}");

        // A different arithmetic constant changes the bytes themselves.
        let now = compile(&SRC.replace("31", "37"));
        let p = plan(&[(&now, Some(&base))]).unwrap();
        assert_eq!(p.redirect.iter().map(String::as_str).collect::<Vec<_>>(), vec![name(&now, "11independent")]);
    }

    /// The shape of `ui! { text { move || logic_line(count.get()) } }`: the
    /// edited code runs in a closure its component only boxes. Nothing calls
    /// the closure directly and the component's own bytes do not change, so a
    /// plan following direct calls alone redirected the closure, the rebuild
    /// ran the base component, and the base component boxed the base closure:
    /// the page reported a patch and kept showing the old text.
    #[test]
    fn regression_a_body_edit_reached_only_through_a_boxed_closure_reaches_the_page() {
        const SRC: &str = r#"
use core::hint::black_box;
extern crate alloc;
use alloc::boxed::Box;
#[inline(never)] pub fn label(i: usize) -> u8 { black_box("first").as_bytes()[i % 5] }
#[inline(never)] pub fn __Root_hot_impl() -> Box<dyn Fn(usize) -> u8> { Box::new(|i| label(black_box(i))) }
#[inline(never)] pub fn Root() -> Box<dyn Fn(usize) -> u8> {
    let inner: fn() -> Box<dyn Fn(usize) -> u8> = __Root_hot_impl;
    black_box(inner)()
}
#[inline(never)] pub fn unrelated(x: u32) -> u32 { x.wrapping_mul(31) ^ 7 }
"#;
        let base = compile(SRC);
        let now = compile(&SRC.replace("\"first\"", "\"later\""));
        let p = plan(&[(&now, Some(&base))]).unwrap();
        let hot_impl = now.fns.keys().find(|k| k.ends_with("15___Root_hot_impl")).expect("the hot impl");
        assert!(p.redirect.contains(hot_impl), "the rebuild must run a component that boxes the new closure: {p:?}");
        assert!(p.slotted.contains(hot_impl), "a component is redirected through its slot: {p:?}");
        assert!(
            !p.redirect.contains(name(&now, "4Root")),
            "`dev_hot::call` reaches the hot impl through the table, so the outer fn stays: {p:?}"
        );
        assert!(!p.redirect.contains(name(&now, "9unrelated")), "{p:?}");
    }

    fn object(path: &str, defines: &[&str], refs: &[&str], init: bool) -> ObjectFacts {
        ObjectFacts {
            path: path.into(),
            defines: defines.iter().map(|s| s.to_string()).collect(),
            refs: refs.iter().map(|s| s.to_string()).collect(),
            init,
        }
    }

    /// An object holding a root is linked, with everything it needs from
    /// other objects, and so is one with constructors; the rest is not.
    #[test]
    fn keep_objects_follows_references_from_roots_and_keeps_constructors() {
        let plan = RedirectPlan { roots: BTreeSet::from(["root".to_string()]), ..RedirectPlan::default() };
        let c = CrateFns {
            objects: vec![
                object("a.o", &["root", ".Lanon.local.0"], &["helper", "from_base"], false),
                object("b.o", &["helper"], &["deep"], false),
                object("c.o", &["deep"], &[], false),
                object("d.o", &["unrelated"], &["helper"], false),
                object("e.o", &["registers"], &[], true),
            ],
            ..CrateFns::default()
        };
        let mut kept: Vec<String> =
            keep_objects(&plan, &[&c]).into_iter().map(|p| p.display().to_string()).collect();
        kept.sort();
        assert_eq!(kept, vec!["a.o", "b.o", "c.o", "e.o"]);
    }

    #[test]
    fn a_new_function_is_changed_and_a_missing_baseline_turns_the_filter_off() {
        let base = krate(&[("a", facts(1, &[], &[]))]);
        let now = krate(&[("a", facts(1, &[], &[])), ("b", facts(2, &[], &[]))]);
        assert_eq!(plan(&[(&now, Some(&base))]).unwrap().redirect, BTreeSet::from(["b".to_string()]));
        assert!(plan(&[(&now, Some(&base)), (&now, None)]).is_none());
    }
}

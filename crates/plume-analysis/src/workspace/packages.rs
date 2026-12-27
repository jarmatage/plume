//! Package versions (Tcl 8.6's `package vcompare` and `package vsatisfies`)
//! and the index of the packages the workspace can find.

use std::cmp::Ordering;
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

use super::cache::{SummaryCache, may_provide};
use super::host::WorkspaceHost;
use super::root_of;
use crate::paths::normalize_path;
use crate::summary::{FileSummary, IfNeeded, SourceTarget};

/// The packages that ship with Tcl 8.6 and whose commands the bundled
/// signatures describe: requiring one keeps the command set knowable.
pub const BUNDLED_PACKAGES: &[&str] = &[
    "http",
    "msgcat",
    "tcltest",
    "platform",
    "platform::shell",
    "opt",
    "Tcl",
    "TclOO",
];

/// The extensions the Tcl 8.6 source distribution bundles, which plume has no
/// signatures for, `registry` and `dde` being Windows DLLs.
/// Every name starting with `tdbc::` is known too.
pub const KNOWN_PACKAGES: &[&str] = &[
    "Tk", "Thread", "Itcl", "itcl", "sqlite3", "tdbc", "Ttrace", "registry", "dde",
];

/// One component of a version: `a` and `b` order below every number, as in
/// Tcl (`1.0a1 < 1.0b2 < 1.0`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Part {
    Alpha,
    Beta,
    /// A number without leading zeros, as (digit count, digits), so numbers of
    /// any size compare without overflow; zero has no digits.
    Num(usize, String),
}

impl Part {
    fn number(digits: &str) -> Part {
        let digits = digits.trim_start_matches('0');
        Part::Num(digits.len(), digits.to_owned())
    }

    fn zero() -> Part {
        Part::number("")
    }
}

/// Dot-separated runs of ASCII digits, all non-empty.
fn numbers(text: &str, out: &mut Vec<Part>) -> bool {
    text.split('.').all(|digits| {
        let ok = !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit());
        if ok {
            out.push(Part::number(digits));
        }
        ok
    })
}

/// Tcl's version syntax: numbers separated by dots, with at most one `a` or
/// `b` between two numbers (`1.0a1`, `1.0b2.3`).
fn parse(version: &str) -> Option<Vec<Part>> {
    let mut parts = Vec::new();
    match version.find(['a', 'b']) {
        None => numbers(version, &mut parts).then_some(parts),
        Some(at) => {
            let (head, tail) = (&version[..at], &version[at + 1..]);
            let qualifier = if version[at..].starts_with('a') {
                Part::Alpha
            } else {
                Part::Beta
            };
            if !numbers(head, &mut parts) {
                return None;
            }
            parts.push(qualifier);
            numbers(tail, &mut parts).then_some(parts)
        }
    }
}

/// Compares part lists, a missing part counting as zero.
fn compare_parts(a: &[Part], b: &[Part]) -> Ordering {
    let zero = Part::zero();
    (0..a.len().max(b.len()))
        .map(|i| a.get(i).unwrap_or(&zero).cmp(b.get(i).unwrap_or(&zero)))
        .find(|order| order.is_ne())
        .unwrap_or(Ordering::Equal)
}

/// A requirement's bound is a prefix: a version that continues with more
/// parts than the bound and agrees with it so far is not below it, even when
/// the rest is an `a` or `b` (tclsh: `1.0a1` satisfies `1.0` and `1.0-`, is
/// not below the maximum of `0.9-1.0`, but is below `1.0.0`).
fn compare_to_bound(version: &[Part], bound: &[Part]) -> Ordering {
    if version.len() > bound.len() && compare_parts(&version[..bound.len()], bound).is_eq() {
        return Ordering::Greater;
    }
    compare_parts(version, bound)
}

/// Orders two versions as `package vcompare` does. A malformed version
/// orders below every valid one, and two of them by their text.
#[must_use]
pub fn vcompare(a: &str, b: &str) -> Ordering {
    match (parse(a), parse(b)) {
        (Some(a), Some(b)) => compare_parts(&a, &b),
        (Some(_), None) => Ordering::Greater,
        (None, Some(_)) => Ordering::Less,
        (None, None) => a.cmp(b),
    }
}

/// Whether `version` meets `requirement` as `package vsatisfies` decides:
/// `min` means `min-(major+1)`, `min-` any version from `min`, `min-max`
/// `min <= version < max` (and `version == min` when `min == max`). A
/// malformed version or requirement is `false`.
pub fn vsatisfies(version: &str, requirement: &str) -> bool {
    let Some(version) = parse(version) else {
        return false;
    };
    let mut bounds = requirement.split('-');
    let (min, max) = (bounds.next(), bounds.next());
    if bounds.next().is_some() {
        return false;
    }
    let Some(min) = min.and_then(parse) else {
        return false;
    };
    match max {
        None => {
            let next_major = [Part::number(&major_plus_one(&min))];
            compare_to_bound(&version, &min).is_ge()
                && compare_to_bound(&version, &next_major).is_lt()
        }
        Some("") => compare_to_bound(&version, &min).is_ge(),
        Some(max) => {
            let Some(max) = parse(max) else {
                return false;
            };
            if compare_parts(&min, &max).is_eq() {
                compare_parts(&version, &min).is_eq()
            } else {
                compare_to_bound(&version, &min).is_ge() && compare_to_bound(&version, &max).is_lt()
            }
        }
    }
}

/// The decimal text of the first number of `parts` plus one.
fn major_plus_one(parts: &[Part]) -> String {
    let mut digits: Vec<u8> = match parts.first() {
        Some(Part::Num(_, digits)) => digits.bytes().collect(),
        _ => Vec::new(),
    };
    let mut at = digits.len();
    loop {
        if at == 0 {
            digits.insert(0, b'1');
            break;
        }
        at -= 1;
        if digits[at] == b'9' {
            digits[at] = b'0';
        } else {
            digits[at] += 1;
            break;
        }
    }
    String::from_utf8(digits).unwrap_or_default()
}

/// One version of one package the workspace can find.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageEntry {
    /// The package name.
    pub name: String,
    /// The version.
    pub version: String,
    /// The files that provide the package, in the order they load.
    pub files: Vec<PathBuf>,
    /// The `ifneeded` script may load code plume can't see, or `source` a file
    /// plume can't resolve.
    pub opaque: bool,
    /// The `pkgIndex.tcl` (or the module file) that declares the entry.
    pub index: PathBuf,
}

/// Whether `version` satisfies `package require [-exact] NAME requirements`:
/// like Tcl, a version that satisfies any one of several requirements is
/// accepted; with `exact`, a version must equal one of them.
pub(crate) fn satisfies(version: &str, requirements: &[String], exact: bool) -> bool {
    requirements.is_empty()
        || requirements.iter().any(|requirement| {
            if exact {
                parse(version).is_some()
                    && parse(requirement).is_some()
                    && vcompare(version, requirement).is_eq()
            } else {
                vsatisfies(version, requirement)
            }
        })
}

/// What a `package require` finds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Lookup<'a> {
    /// A package that ships with Tcl; the version is ignored.
    Bundled,
    /// A package plume knows exists but has no files for.
    Known,
    /// Every entry that satisfies the requirements.
    Found(Vec<&'a PackageEntry>),
    /// Entries exist, but none satisfies; their versions, sorted.
    Version {
        /// The versions that exist.
        found: Vec<String>,
    },
    /// No entry.
    Missing,
}

/// The packages declared by `pkgIndex.tcl` files and Tcl modules.
#[derive(Debug, Clone, Default)]
pub struct PackageIndex {
    entries: BTreeMap<String, Vec<PackageEntry>>,
}

impl PackageIndex {
    /// Every entry, by name and then in the order added.
    pub(crate) fn entries(&self) -> impl Iterator<Item = &PackageEntry> {
        self.entries.values().flatten()
    }

    /// Adds a `package ifneeded` of the `pkgIndex.tcl` at `index`.
    pub fn add_ifneeded(&mut self, index: &Path, entry: &IfNeeded) {
        let files = entry
            .sources
            .iter()
            .filter_map(|target| match target {
                SourceTarget::Path { path, .. } => Some(PathBuf::from(path)),
                _ => None,
            })
            .collect();
        // A relative or computed `source` reads a file plume can't see, so the
        // entry may define more than its `files` show.
        let opaque = entry.opaque
            || entry
                .sources
                .iter()
                .any(|target| !matches!(target, SourceTarget::Path { .. }));
        self.entries
            .entry(entry.name.clone())
            .or_default()
            .push(PackageEntry {
                name: entry.name.clone(),
                version: entry.version.clone(),
                files,
                opaque,
                index: index.to_path_buf(),
            });
    }

    /// Adds the Tcl module `file` (`NAME-VERSION.tm`) found under `root`. It
    /// provides `NAME` and `D1::...::NAME` for every suffix of its directory
    /// path below `root`, since plume can't know the module root.
    pub fn add_module(&mut self, file: &Path, root: &Path) {
        let Some(stem) = file
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(|name| name.strip_suffix(".tm"))
        else {
            return;
        };
        // The name is greedy, as in Tcl's `^(.*)-([0-9].*)\.tm$`.
        let Some((name, version)) = stem
            .rmatch_indices('-')
            .map(|(at, _)| (&stem[..at], &stem[at + 1..]))
            .find(|(_, version)| parse(version).is_some())
        else {
            return;
        };
        if name.is_empty() {
            return;
        }
        let dirs: Vec<String> = file
            .parent()
            .and_then(|dir| dir.strip_prefix(root).ok())
            .map(|below| {
                below
                    .components()
                    .filter_map(|c| c.as_os_str().to_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default();
        for skip in 0..=dirs.len() {
            let mut qualified = dirs[skip..].join("::");
            if !qualified.is_empty() {
                qualified.push_str("::");
            }
            qualified.push_str(name);
            self.entries
                .entry(qualified.clone())
                .or_default()
                .push(PackageEntry {
                    name: qualified,
                    version: version.to_owned(),
                    files: vec![file.to_path_buf()],
                    opaque: false,
                    index: file.to_path_buf(),
                });
        }
    }

    /// What `package require [-exact] name requirements...` finds. Like Tcl,
    /// a version that satisfies any one of several requirements is accepted;
    /// with `exact`, a version must equal one of them.
    #[must_use]
    pub fn lookup(&self, name: &str, requirements: &[String], exact: bool) -> Lookup<'_> {
        if BUNDLED_PACKAGES.contains(&name) {
            return Lookup::Bundled;
        }
        if KNOWN_PACKAGES.contains(&name) || name.starts_with("tdbc::") {
            return Lookup::Known;
        }
        let Some(entries) = self.entries.get(name) else {
            return Lookup::Missing;
        };
        let found: Vec<&PackageEntry> = entries
            .iter()
            .filter(|entry| satisfies(&entry.version, requirements, exact))
            .collect();
        if !found.is_empty() {
            return Lookup::Found(found);
        }
        let mut versions: Vec<String> = entries.iter().map(|e| e.version.clone()).collect();
        sort_versions(&mut versions);
        Lookup::Version { found: versions }
    }
}

/// What a `package require` found, owned so the graph can keep it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Found {
    /// [`Lookup::Bundled`].
    Bundled,
    /// [`Lookup::Known`].
    Known,
    /// The files of every entry that satisfies the requirements, in order,
    /// whether some entry is opaque, and each entry's version with the
    /// index file that declares it.
    Files {
        files: Vec<PathBuf>,
        opaque: bool,
        versions: Vec<(String, PathBuf)>,
    },
    /// [`Lookup::Version`].
    Version(Vec<String>),
    /// [`Lookup::Missing`].
    Missing,
}

impl Found {
    fn of(lookup: Lookup<'_>) -> Found {
        match lookup {
            Lookup::Bundled => Found::Bundled,
            Lookup::Known => Found::Known,
            Lookup::Found(entries) => {
                let mut files: Vec<PathBuf> = Vec::new();
                for file in entries.iter().flat_map(|entry| &entry.files) {
                    if !files.contains(file) {
                        files.push(file.clone());
                    }
                }
                let opaque = entries.iter().any(|entry| entry.opaque);
                let versions = entries
                    .iter()
                    .map(|entry| (entry.version.clone(), entry.index.clone()))
                    .collect();
                Found::Files {
                    files,
                    opaque,
                    versions,
                }
            }
            Lookup::Version { found } => Found::Version(found),
            Lookup::Missing => Found::Missing,
        }
    }
}

/// Package roots that are read together, and what was found in them.
#[derive(Debug, Clone, Default)]
struct Layer {
    index: PackageIndex,
    /// The roots in search order, without repeats.
    roots: Vec<PathBuf>,
    /// How many of `roots` have had their `pkgIndex.tcl` files read.
    scanned: usize,
    /// The `pkgIndex.tcl` files read and the module files added.
    indexed: HashSet<PathBuf>,
    /// `(root, package name)` pairs whose module directory was listed.
    module_scans: HashSet<(usize, String)>,
}

/// Where a lookup searches, in this order; the first layer with a version
/// that satisfies answers it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    /// The workspace files.
    Workspace,
    /// What the workspace's walk left out as ignored.
    Ignored,
    /// `package-paths`, `TCLLIBPATH` and static `auto_path` additions.
    External,
    /// The interpreter's `auto_path`.
    Interpreter,
}

/// The package index of a workspace and its package roots, in layers, each
/// read only when the ones before don't answer a lookup:
/// what a lookup finds then doesn't depend on the lookups made before it.
#[derive(Debug, Clone, Default)]
pub(crate) struct PackageSearch {
    workspace: PackageIndex,
    /// The workspace roots, which name the workspace's modules.
    workspace_roots: Vec<PathBuf>,
    /// The files whose `ifneeded`s the workspace index holds.
    workspace_files: HashSet<PathBuf>,
    /// The ignored files and directories that haven't been walked yet.
    ignored: Vec<PathBuf>,
    ignored_index: PackageIndex,
    external: Layer,
    interpreter: Layer,
    /// Whether the host was asked for the interpreter's `auto_path`.
    asked_interpreter: bool,
    /// A directory, or a `pkgIndex.tcl`, couldn't be read, so any package
    /// may be there.
    unreadable: bool,
    /// The names whose module directory under some root couldn't be listed.
    unreadable_modules: HashSet<String>,
    /// How many roots were added by external `pkgIndex.tcl` files.
    followed: usize,
}

/// The most roots external `pkgIndex.tcl` files may add.
const MAX_FOLLOWED_ROOTS: usize = 64;

impl PackageSearch {
    /// A search of the workspace at `roots`, whose walk left out the
    /// `ignored` paths; `unlisted` when it couldn't list a directory.
    pub(crate) fn new(roots: &[PathBuf], ignored: &[PathBuf], unlisted: bool) -> PackageSearch {
        PackageSearch {
            workspace_roots: roots.to_vec(),
            ignored: ignored.to_vec(),
            unreadable: unlisted,
            ..PackageSearch::default()
        }
    }

    /// Every entry found so far, in any layer.
    pub(crate) fn entries(&self) -> impl Iterator<Item = &PackageEntry> {
        [
            &self.workspace,
            &self.ignored_index,
            &self.external.index,
            &self.interpreter.index,
        ]
        .into_iter()
        .flat_map(PackageIndex::entries)
    }

    /// Indexes a workspace file: its `ifneeded`s and, for a `.tm` file, the
    /// module, whose root is the workspace root that contains it.
    pub(crate) fn add_workspace_file(&mut self, path: &Path, summary: &FileSummary) {
        if !self.workspace_files.insert(path.to_path_buf()) {
            return;
        }
        for entry in &summary.ifneeded {
            self.workspace.add_ifneeded(path, entry);
        }
        if is_module(path) {
            let root = root_of(&self.workspace_roots, path)
                .or_else(|| path.parent())
                .unwrap_or(path);
            self.workspace.add_module(path, root);
        }
    }

    /// Adds an external package root after the ones already there, unless
    /// it is one of them.
    pub(crate) fn add_root(&mut self, root: &Path) {
        let root = normalize_path(root);
        if !self.external.roots.contains(&root) {
            self.external.roots.push(root);
        }
    }

    /// What `package require [-exact] name requirements...` finds, reading
    /// each layer only when the ones before can't answer, and asking for
    /// the interpreter's `auto_path` (once) after all the others.
    pub(crate) fn lookup(
        &mut self,
        host: &mut dyn WorkspaceHost,
        cache: &mut SummaryCache,
        name: &str,
        requirements: &[String],
        exact: bool,
    ) -> Found {
        let mut versions = Vec::new();
        for place in [
            Place::Workspace,
            Place::Ignored,
            Place::External,
            Place::Interpreter,
        ] {
            let index = match place {
                Place::Workspace => &self.workspace,
                Place::Ignored => {
                    self.walk_ignored(host, cache);
                    &self.ignored_index
                }
                Place::External => {
                    self.scan(host, cache, Place::External, name);
                    &self.external.index
                }
                Place::Interpreter => {
                    self.ask_interpreter(host);
                    self.scan(host, cache, Place::Interpreter, name);
                    &self.interpreter.index
                }
            };
            match Found::of(index.lookup(name, requirements, exact)) {
                Found::Version(found) => versions.extend(found),
                Found::Missing => {}
                found => return found,
            }
        }
        // A place the package may be in that couldn't be read: the lookup
        // abstains, as for a package found but opaque.
        if self.unreadable || self.unreadable_modules.contains(name) {
            return Found::Files {
                files: Vec::new(),
                opaque: true,
                versions: Vec::new(),
            };
        }
        if versions.is_empty() {
            return Found::Missing;
        }
        sort_versions(&mut versions);
        Found::Version(versions)
    }

    fn ask_interpreter(&mut self, host: &mut dyn WorkspaceHost) {
        if self.asked_interpreter {
            return;
        }
        self.asked_interpreter = true;
        for dir in host.default_auto_path() {
            let dir = normalize_path(&dir);
            if !self.external.roots.contains(&dir) && !self.interpreter.roots.contains(&dir) {
                self.interpreter.roots.push(dir);
            }
        }
    }

    /// Indexes, once, the `pkgIndex.tcl` files and modules among what the
    /// workspace's walk left out as ignored, and adds the `auto_path`
    /// entries of its Tcl files to the external roots, as those of the
    /// workspace files are.
    fn walk_ignored(&mut self, host: &mut dyn WorkspaceHost, cache: &mut SummaryCache) {
        for top in std::mem::take(&mut self.ignored) {
            let (files, complete) = cache.files_below(host, &top);
            self.unreadable |= !complete;
            for file in files {
                if self.workspace_files.contains(&file) {
                    continue;
                }
                let index = file.file_name().is_some_and(|name| name == "pkgIndex.tcl");
                let module = is_module(&file);
                if module {
                    let root = root_of(&self.workspace_roots, &file)
                        .or_else(|| file.parent())
                        .unwrap_or(&file);
                    self.ignored_index.add_module(&file, root);
                }
                if !index && !module && file.extension().is_none_or(|ext| ext != "tcl") {
                    continue;
                }
                if cache.skips(&file) {
                    continue;
                }
                let (summary, readable) = if let Some(held) = cache.held(&file) {
                    held
                } else {
                    let text = host.read(&file);
                    // Summarizing is what costs: only an index, or a text
                    // that names what a package could be found by.
                    if !index && !text.as_deref().is_some_and(may_provide) {
                        cache.pass_over(file);
                        continue;
                    }
                    let readable = text.is_some();
                    (cache.summarize_text(host, &file, text), readable)
                };
                self.unreadable |= index && !readable;
                for entry in &summary.ifneeded {
                    self.ignored_index.add_ifneeded(&file, entry);
                }
                for entry in &summary.auto_path {
                    self.add_root(Path::new(entry));
                }
            }
        }
    }

    /// Adds the directories an external `pkgIndex.tcl` adds to `auto_path`
    /// as roots of its layer, as `tclPkgUnknown` searches them:
    /// those that exist, up to [`MAX_FOLLOWED_ROOTS`]. A computed entry, or
    /// one past the cap, may hold any package, as an unreadable root may.
    fn follow_auto_path(
        &mut self,
        host: &mut dyn WorkspaceHost,
        place: Place,
        summary: &FileSummary,
    ) {
        self.unreadable |= summary.dynamic_auto_path;
        for entry in &summary.auto_path {
            let dir = normalize_path(Path::new(entry));
            if self.external.roots.contains(&dir)
                || (place == Place::Interpreter && self.interpreter.roots.contains(&dir))
            {
                continue;
            }
            // A missing or empty directory holds nothing; one that can't be
            // listed is added, and its scan abstains.
            if host
                .list_dir(&dir)
                .is_some_and(|children| children.is_empty())
            {
                continue;
            }
            if self.followed >= MAX_FOLLOWED_ROOTS {
                self.unreadable = true;
                continue;
            }
            self.followed += 1;
            self.layer(place).roots.push(dir);
        }
    }

    /// The layer of an external place.
    fn layer(&mut self, place: Place) -> &mut Layer {
        if place == Place::Interpreter {
            &mut self.interpreter
        } else {
            &mut self.external
        }
    }

    /// Reads the `pkgIndex.tcl` files of the layer's roots not read yet, at
    /// Tcl's depth (`R/pkgIndex.tcl`, `R/*/pkgIndex.tcl`), and the modules
    /// of `name` under every root of it. The roots that the files read add
    /// are read too, until none is new.
    fn scan(
        &mut self,
        host: &mut dyn WorkspaceHost,
        cache: &mut SummaryCache,
        place: Place,
        name: &str,
    ) {
        loop {
            let layer = self.layer(place);
            let Some(root) = layer.roots.get(layer.scanned).cloned() else {
                break;
            };
            layer.scanned += 1;
            let mut candidates = vec![root.join("pkgIndex.tcl")];
            let children = host.list_dir(&root);
            self.unreadable |= children.is_none();
            candidates.extend(
                children
                    .into_iter()
                    .flatten()
                    .map(|child| child.join("pkgIndex.tcl")),
            );
            for index in candidates {
                if self.workspace_files.contains(&index)
                    || self.layer(place).indexed.contains(&index)
                    || !host.is_file(&index)
                {
                    continue;
                }
                let (summary, readable) = cache.held(&index).unwrap_or_else(|| {
                    let text = host.read(&index);
                    let readable = text.is_some();
                    (cache.summarize_text(host, &index, text), readable)
                });
                self.unreadable |= !readable;
                for entry in &summary.ifneeded {
                    self.layer(place).index.add_ifneeded(&index, entry);
                }
                self.follow_auto_path(host, place, &summary);
                self.layer(place).indexed.insert(index);
            }
        }
        // `a::b` is the module `a/b-VERSION.tm` under a root.
        let segments: Vec<&str> = name.split("::").collect();
        if segments.iter().any(|s| s.is_empty() || s.contains('/')) {
            return;
        }
        let Some((tail, dirs)) = segments.split_last() else {
            return;
        };
        let prefix = format!("{tail}-");
        for at in 0..self.layer(place).roots.len() {
            let layer = self.layer(place);
            if !layer.module_scans.insert((at, name.to_owned())) {
                continue;
            }
            let root = layer.roots[at].clone();
            let dir = dirs.iter().fold(root.clone(), |dir, d| dir.join(d));
            let Some(files) = host.list_dir(&dir) else {
                self.unreadable_modules.insert(name.to_owned());
                continue;
            };
            for file in files {
                let module = is_module(&file)
                    && file
                        .file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.starts_with(&prefix));
                if module
                    && !self.workspace_files.contains(&file)
                    && !self.layer(place).indexed.contains(&file)
                    && host.is_file(&file)
                {
                    let layer = self.layer(place);
                    layer.index.add_module(&file, &root);
                    layer.indexed.insert(file);
                }
            }
        }
    }
}

/// Tcl globs `*.tm`, which is case-sensitive where the file system is.
fn is_module(file: &Path) -> bool {
    file.extension().is_some_and(|ext| ext == "tm")
}

/// Orders versions as [`vcompare`] does, each listed once.
fn sort_versions(versions: &mut Vec<String>) {
    versions.sort_by(|a, b| vcompare(a, b).then_with(|| a.cmp(b)));
    versions.dedup();
}

//! The file graph of a workspace: `source`, `ifneeded` and `package require`
//! edges, the roots and closures they give, and the sources and packages a
//! file names that can't be found.

use std::cell::OnceCell;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use plume_syntax::TextRange;

use super::cache::{Setting, SummaryCache, summary_from};
use super::host::WorkspaceHost;
use super::packages::{Found, PackageSearch, satisfies};
use super::root_of;
use crate::paths::normalize_path;
use crate::summary::{Anchor, FileSummary, IfNeeded, Require, SourceEdge, SourceTarget};

/// A `source` or `ifneeded` file that doesn't exist.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MissingSource {
    /// The `source` path word, or the `ifneeded` script word.
    pub range: TextRange,
    /// The path that doesn't exist, normalized.
    pub path: String,
}

/// A `package require` that finds no package, or no version of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MissingPackage {
    /// The package name word of the `package require`.
    pub range: TextRange,
    /// What to report, in Tcl's wording.
    pub message: String,
}

pub(crate) type FileId = usize;

/// How one file reaches another.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EdgeKind {
    /// A `source` command, which may be in a proc body.
    Source { in_proc: bool },
    /// A `source` of a `package ifneeded` script.
    IfNeeded,
    /// A `package require` that found the package.
    Require,
}

/// An edge of the graph, with the command it comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Edge {
    pub(crate) from: FileId,
    pub(crate) to: FileId,
    pub(crate) kind: EdgeKind,
    /// The `source` or `package require` command, or the `ifneeded` script
    /// word.
    pub(crate) range: TextRange,
}

#[derive(Debug, Clone)]
pub(crate) struct FileNode {
    pub(crate) path: PathBuf,
    pub(crate) summary: FileSummary,
    /// Reached by an edge, outside the workspace files.
    pub(crate) external: bool,
    /// A workspace file that can't link and that isn't summarized: its
    /// `summary` is empty.
    pub(crate) deferred: bool,
    /// What each of `summary.requires` found, in order; `None` for a
    /// computed name.
    pub(crate) found: Vec<Option<Found>>,
    pub(crate) missing_sources: Vec<MissingSource>,
    /// Indexes into [`Graph::edges`].
    pub(crate) outgoing: Vec<usize>,
    pub(crate) incoming: Vec<usize>,
    /// Every file reachable from this one, itself included, sorted.
    closure: OnceLock<Vec<FileId>>,
}

/// The workspace files, the external files their edges reach, and the
/// edges.
#[derive(Debug, Clone, Default)]
pub(crate) struct Graph {
    pub(crate) files: Vec<FileNode>,
    ids: HashMap<PathBuf, FileId>,
    pub(crate) edges: Vec<Edge>,
    /// The files [`Graph::summarize_seen`] was given, without those that
    /// stand alone: nothing they see is deferred.
    complete: HashSet<FileId>,
}

impl Graph {
    /// The graph of the workspace `files` (normalized, with their summaries,
    /// `None` for a deferred one), following edges out of the workspace;
    /// `roots` are the workspace roots.
    pub(crate) fn build(
        host: &mut dyn WorkspaceHost,
        cache: &mut SummaryCache,
        roots: &[PathBuf],
        files: Vec<(PathBuf, Option<FileSummary>)>,
        packages: &mut PackageSearch,
    ) -> Graph {
        let mut graph = Graph::default();
        for (path, summary) in files {
            let deferred = summary.is_none();
            let id = graph.add(path, summary.unwrap_or_default(), false);
            graph.files[id].deferred = deferred;
        }
        // Linking a wave of files adds the files they reach, which are
        // summarized together and linked as the next wave.
        let mut wave = 0..graph.files.len();
        while !wave.is_empty() {
            let end = wave.end;
            for id in wave {
                graph.link(host, cache, roots, packages, id);
            }
            wave = end..graph.files.len();
            let new: Vec<FileId> = wave.clone().collect();
            graph.summarize(host, cache, &new);
        }
        graph
    }

    /// Summarizes the files `ids`.
    fn summarize(
        &mut self,
        host: &mut dyn WorkspaceHost,
        cache: &mut SummaryCache,
        ids: &[FileId],
    ) {
        let paths: Vec<PathBuf> = ids.iter().map(|&id| self.files[id].path.clone()).collect();
        let summaries = cache.summarize_files(host, &paths, &mut |_, _| false);
        for (&id, summary) in ids.iter().zip(summaries) {
            let file = &mut self.files[id];
            file.summary = summary.unwrap_or_default();
            file.deferred = false;
        }
    }

    fn add(&mut self, path: PathBuf, summary: FileSummary, external: bool) -> FileId {
        let id = self.files.len();
        self.ids.insert(path.clone(), id);
        self.files.push(FileNode {
            path,
            summary,
            external,
            deferred: false,
            found: Vec::new(),
            missing_sources: Vec::new(),
            outgoing: Vec::new(),
            incoming: Vec::new(),
            closure: OnceLock::new(),
        });
        id
    }

    fn exists(&self, host: &mut dyn WorkspaceHost, path: &Path) -> bool {
        self.ids.contains_key(path) || host.is_file(path)
    }

    /// The id of `path`, which exists; a new file has no summary yet.
    fn reach(&mut self, path: &Path) -> FileId {
        if let Some(&id) = self.ids.get(path) {
            id
        } else {
            self.add(path.to_path_buf(), FileSummary::default(), true)
        }
    }

    fn connect(&mut self, from: FileId, to: &Path, kind: EdgeKind, range: TextRange) {
        let to = self.reach(to);
        let edge = Edge {
            from,
            to,
            kind,
            range,
        };
        if self.files[from]
            .outgoing
            .iter()
            .any(|&at| self.edges[at] == edge)
        {
            return;
        }
        let at = self.edges.len();
        self.edges.push(edge);
        self.files[from].outgoing.push(at);
        self.files[to].incoming.push(at);
    }

    /// Adds the edges of file `id`, and records its missing sources and
    /// what its requires found.
    fn link(
        &mut self,
        host: &mut dyn WorkspaceHost,
        cache: &mut SummaryCache,
        roots: &[PathBuf],
        packages: &mut PackageSearch,
        id: FileId,
    ) {
        let summary = &self.files[id].summary;
        let (sources, ifneeded, requires) = (
            summary.sources.clone(),
            summary.ifneeded.clone(),
            summary.requires.clone(),
        );
        let path = self.files[id].path.clone();
        let root = if self.files[id].external {
            None
        } else {
            root_of(roots, &path)
        };
        let mut missing = Vec::new();
        // The file's summary as its real directory gives it, made when a
        // target is first missing.
        let real = OnceCell::new();
        // A `source` in an ifneeded script (a braced one is also parsed as
        // a callback) is followed only as the ifneeded's source, below.
        for (at, edge) in sources.iter().enumerate() {
            if in_ifneeded(&ifneeded, edge) {
                continue;
            }
            let kind = EdgeKind::Source {
                in_proc: edge.place.in_proc,
            };
            match &edge.target {
                SourceTarget::Path { path: target, .. } => {
                    let target = normalize_path(Path::new(target));
                    if self.exists(host, &target) {
                        self.connect(id, &target, kind, edge.range);
                        continue;
                    }
                    let moved = real
                        .get_or_init(|| from_real_directory(host, &path))
                        .as_ref()
                        .and_then(|summary| file_of(&summary.sources.get(at)?.target))
                        .filter(|moved| self.exists(host, moved));
                    if let Some(moved) = moved {
                        self.connect(id, &moved, kind, edge.range);
                    } else if reports_missing(edge) {
                        missing.push(MissingSource {
                            range: edge.word,
                            path: target.to_string_lossy().into_owned(),
                        });
                    }
                }
                // Read against the working directory at run time: beside
                // the file, else at its workspace root; quiet
                // when neither exists.
                SourceTarget::Relative(relative) => {
                    let candidates = path
                        .parent()
                        .into_iter()
                        .chain(root)
                        .map(|dir| normalize_path(&dir.join(relative)));
                    for target in candidates {
                        if self.exists(host, &target) {
                            self.connect(id, &target, kind, edge.range);
                            break;
                        }
                    }
                }
                SourceTarget::Dynamic => {}
            }
        }
        self.link_ifneeded(host, id, &ifneeded, &real, &mut missing);
        let mut found = Vec::with_capacity(requires.len());
        for require in &requires {
            let Some(name) = &require.name else {
                found.push(None);
                continue;
            };
            let result = packages.lookup(host, cache, name, &require.requirements, require.exact);
            if let Found::Files { files, .. } = &result {
                for file in files {
                    if self.exists(host, file) {
                        self.connect(id, file, EdgeKind::Require, require.range);
                    }
                }
            }
            found.push(Some(result));
        }
        missing.sort_by_key(|m| m.range.start());
        let file = &mut self.files[id];
        file.missing_sources = missing;
        file.found = found;
    }

    /// Adds the edges the `ifneeded` scripts of file `id` name; `real` is
    /// the file's summary as [`from_real_directory`] gives it, once made.
    ///
    /// Tcl reads a relative ifneeded source against the working directory
    /// when the package is required, so only absolute ones are followed;
    /// an optional entry's missing files aren't reported.
    fn link_ifneeded(
        &mut self,
        host: &mut dyn WorkspaceHost,
        id: FileId,
        ifneeded: &[IfNeeded],
        real: &OnceCell<Option<FileSummary>>,
        missing: &mut Vec<MissingSource>,
    ) {
        for (at, entry) in ifneeded.iter().enumerate() {
            for (nth, target) in entry.sources.iter().enumerate() {
                let Some(target) = file_of(target) else {
                    continue;
                };
                if self.exists(host, &target) {
                    self.connect(id, &target, EdgeKind::IfNeeded, entry.range);
                    continue;
                }
                let moved = real
                    .get_or_init(|| from_real_directory(host, &self.files[id].path))
                    .as_ref()
                    .and_then(|summary| file_of(summary.ifneeded.get(at)?.sources.get(nth)?))
                    .filter(|moved| self.exists(host, moved));
                if let Some(moved) = moved {
                    self.connect(id, &moved, EdgeKind::IfNeeded, entry.range);
                } else if !entry.optional {
                    missing.push(MissingSource {
                        range: entry.range,
                        path: target.to_string_lossy().into_owned(),
                    });
                }
            }
        }
    }

    /// The summary of every file, by path.
    pub(crate) fn into_summaries(self) -> HashMap<PathBuf, FileSummary> {
        self.files
            .into_iter()
            .map(|file| (file.path, file.summary))
            .collect()
    }

    /// Gives file `id` the summary `new` in place, when `new` links as the
    /// summary it has does: the same `source`, `package require` and
    /// `package ifneeded` commands and `auto_path` additions, wherever in
    /// the file they now are. The file's edges keep their targets and its
    /// requires what they found, with no lookup and no call of the host.
    /// `false`, with the graph as it was, when it links otherwise.
    pub(crate) fn patch(&mut self, id: FileId, new: FileSummary) -> bool {
        let Some(moves) = moves(&self.files[id].summary, &new) else {
            return false;
        };
        let file = &mut self.files[id];
        for &at in &file.outgoing {
            let edge = &mut self.edges[at];
            let of_kind = match edge.kind {
                EdgeKind::Source { .. } => &moves.sources,
                EdgeKind::IfNeeded => &moves.ifneeded,
                EdgeKind::Require => &moves.requires,
            };
            if let Some(&range) = of_kind.get(&edge.range) {
                edge.range = range;
            }
        }
        for missing in &mut file.missing_sources {
            if let Some(&range) = moves.reported.get(&missing.range) {
                missing.range = range;
            }
        }
        file.missing_sources.sort_by_key(|m| m.range.start());
        file.summary = new;
        true
    }

    /// The graph of the one file at `path`, which has no edge.
    pub(crate) fn of_one(path: PathBuf, summary: FileSummary) -> Graph {
        let mut graph = Graph::default();
        graph.add(path, summary, false);
        graph
    }

    /// Summarizes the deferred files that some of the files at `paths`
    /// sees, but for those of `paths` that stand alone: that no edge reaches.
    /// It gives the ids of these. A deferred file has no edge of its own, so
    /// the graph stays as it is.
    pub(crate) fn summarize_seen(
        &mut self,
        host: &mut dyn WorkspaceHost,
        cache: &mut SummaryCache,
        paths: &[PathBuf],
    ) -> Vec<FileId> {
        if !self.files.iter().any(|file| file.deferred) {
            return Vec::new();
        }
        let (alone, others): (HashSet<FileId>, HashSet<FileId>) = paths
            .iter()
            .filter_map(|path| self.id(path))
            .partition(|&id| self.files[id].deferred && self.files[id].incoming.is_empty());
        self.complete = others;
        // What the files see together, in one walk: the closures of all
        // that reaches any of them.
        let mut seen = self.complete.clone();
        for incoming in [true, false] {
            let mut stack: Vec<FileId> = seen.iter().copied().collect();
            while let Some(at) = stack.pop() {
                let file = &self.files[at];
                let edges = if incoming {
                    &file.incoming
                } else {
                    &file.outgoing
                };
                for &edge in edges {
                    let edge = &self.edges[edge];
                    let next = if incoming { edge.from } else { edge.to };
                    if seen.insert(next) {
                        stack.push(next);
                    }
                }
            }
        }
        let mut deferred: Vec<FileId> = seen
            .into_iter()
            .filter(|&id| self.files[id].deferred)
            .collect();
        deferred.sort_unstable();
        self.summarize(host, cache, &deferred);
        alone.into_iter().collect()
    }

    /// Whether file `id` sees a file that has no summary.
    pub(crate) fn sees_deferred(&self, id: FileId) -> bool {
        !self.complete.contains(&id)
            && self.files.iter().any(|file| file.deferred)
            && self
                .visible_ids(id)
                .into_iter()
                .any(|at| self.files[at].deferred)
    }

    pub(crate) fn id(&self, path: &Path) -> Option<FileId> {
        self.ids.get(&normalize_path(path)).copied()
    }

    /// The node of `path`, normalized.
    pub(crate) fn node(&self, path: &Path) -> Option<&FileNode> {
        self.id(path).map(|id| &self.files[id])
    }

    pub(crate) fn is_standalone(&self, path: &Path) -> bool {
        self.id(path).is_none_or(|id| !self.reached(id))
    }

    /// Some other file reaches `id` by an edge: a file that sources itself
    /// (`proc reload {} {source [info script]}`) can still be a root.
    fn reached(&self, id: FileId) -> bool {
        self.files[id]
            .incoming
            .iter()
            .any(|&edge| self.edges[edge].from != id)
    }

    /// Every file reachable from `id`, itself included, sorted by id.
    pub(crate) fn closure(&self, id: FileId) -> &[FileId] {
        self.files[id].closure.get_or_init(|| {
            let mut seen = HashSet::from([id]);
            let mut stack = vec![id];
            while let Some(at) = stack.pop() {
                for &edge in &self.files[at].outgoing {
                    let to = self.edges[edge].to;
                    if seen.insert(to) {
                        stack.push(to);
                    }
                }
            }
            let mut closure: Vec<FileId> = seen.into_iter().collect();
            closure.sort_unstable();
            closure
        })
    }

    /// Every file that reaches `id` by edges, `id` included.
    pub(crate) fn ancestors(&self, id: FileId) -> Vec<FileId> {
        let mut seen = HashSet::from([id]);
        let mut stack = vec![id];
        let mut ancestors = Vec::new();
        while let Some(at) = stack.pop() {
            ancestors.push(at);
            for &edge in &self.files[at].incoming {
                let from = self.edges[edge].from;
                if seen.insert(from) {
                    stack.push(from);
                }
            }
        }
        ancestors
    }

    /// The files no other file reaches that reach `id`; `id` itself when
    /// there are none.
    pub(crate) fn root_ids(&self, id: FileId) -> Vec<FileId> {
        let roots: Vec<FileId> = self
            .ancestors(id)
            .into_iter()
            .filter(|&at| !self.reached(at))
            .collect();
        if roots.is_empty() { vec![id] } else { roots }
    }

    /// The union of the closures of every file that reaches `id` and of
    /// `id` itself, sorted: the closures of its roots, and of the files of a
    /// cycle above it that no root reaches. One walk down from them all.
    pub(crate) fn visible_ids(&self, id: FileId) -> Vec<FileId> {
        let mut stack = self.ancestors(id);
        let mut seen: HashSet<FileId> = stack.iter().copied().collect();
        while let Some(at) = stack.pop() {
            for &edge in &self.files[at].outgoing {
                let to = self.edges[edge].to;
                if seen.insert(to) {
                    stack.push(to);
                }
            }
        }
        let mut visible: Vec<FileId> = seen.into_iter().collect();
        visible.sort_unstable();
        visible
    }

    fn sorted_paths(&self, ids: impl IntoIterator<Item = FileId>) -> Vec<PathBuf> {
        let mut paths: Vec<PathBuf> = ids
            .into_iter()
            .map(|id| self.files[id].path.clone())
            .collect();
        paths.sort();
        paths
    }

    /// The names of the packages whose files reach each file by `source`
    /// and `ifneeded` edges, by file id.
    pub(crate) fn packages(&self, search: &PackageSearch) -> Vec<BTreeSet<String>> {
        let mut packages = vec![BTreeSet::new(); self.files.len()];
        for entry in search.entries() {
            let mut stack: Vec<FileId> = entry.files.iter().filter_map(|f| self.id(f)).collect();
            let mut seen: HashSet<FileId> = stack.iter().copied().collect();
            while let Some(at) = stack.pop() {
                packages[at].insert(entry.name.clone());
                for &edge in &self.files[at].outgoing {
                    let edge = &self.edges[edge];
                    if edge.kind != EdgeKind::Require && seen.insert(edge.to) {
                        stack.push(edge.to);
                    }
                }
            }
        }
        packages
    }

    pub(crate) fn roots_of(&self, path: &Path) -> Vec<PathBuf> {
        match self.id(path) {
            Some(id) => self.sorted_paths(self.root_ids(id)),
            None => vec![normalize_path(path)],
        }
    }

    pub(crate) fn visible(&self, path: &Path) -> Vec<PathBuf> {
        match self.id(path) {
            Some(id) => self.sorted_paths(self.visible_ids(id)),
            None => vec![normalize_path(path)],
        }
    }

    /// Some chain of `source` edges into `path` passes through a `source`
    /// in a proc body, so the file's top-level code may run in a proc's
    /// frame: one into the file, or into a file that
    /// sources it.
    pub(crate) fn sourced_in_proc(&self, path: &Path) -> bool {
        self.through_source(path, &|edge| {
            edge.kind == EdgeKind::Source { in_proc: true }
        })
    }

    /// Some chain of `source` edges into `path` passes through a `source`
    /// in a namespace other than the global one, so the file's top-level
    /// code may run there.
    pub(crate) fn sourced_in_namespace(&self, path: &Path) -> bool {
        self.through_source(path, &|edge| {
            self.files[edge.from]
                .summary
                .sources
                .iter()
                .any(|source| source.range == edge.range && source.place.in_namespace)
        })
    }

    /// Whether some `source` edge on a chain of `source` edges into `path`
    /// satisfies `test`; each file is visited once, so a cycle ends. A
    /// `package require` or `ifneeded` edge starts a chain afresh: Tcl runs
    /// a package's script at global level.
    fn through_source(&self, path: &Path, test: &dyn Fn(&Edge) -> bool) -> bool {
        let Some(id) = self.id(path) else {
            return false;
        };
        let mut seen = HashSet::from([id]);
        let mut work = vec![id];
        while let Some(at) = work.pop() {
            for &e in &self.files[at].incoming {
                let edge = &self.edges[e];
                if !matches!(edge.kind, EdgeKind::Source { .. }) {
                    continue;
                }
                if test(edge) {
                    return true;
                }
                if seen.insert(edge.from) {
                    work.push(edge.from);
                }
            }
        }
        false
    }

    pub(crate) fn missing_sources(&self, path: &Path) -> Vec<MissingSource> {
        self.node(path)
            .map(|file| file.missing_sources.clone())
            .unwrap_or_default()
    }

    /// The non-probe requires of `path` that find nothing, unless a file it
    /// can see computes an `auto_path` entry, or `package
    /// provide`s the package in a version that satisfies the require, or a
    /// computed one.
    pub(crate) fn missing_packages(&self, path: &Path) -> Vec<MissingPackage> {
        let Some(id) = self.id(path) else {
            return Vec::new();
        };
        if self.files[id].summary.requires.is_empty() {
            return Vec::new();
        }
        let visible = self.visible_ids(id);
        let dynamic = visible
            .iter()
            .any(|&at| self.files[at].summary.dynamic_auto_path);
        if dynamic {
            return Vec::new();
        }
        let provided = |require: &Require| {
            visible
                .iter()
                .flat_map(|&at| &self.files[at].summary.provides)
                .any(|provide| {
                    require.name.as_ref() == Some(&provide.name)
                        && provide.version.as_deref().is_none_or(|version| {
                            satisfies(version, &require.requirements, require.exact)
                        })
                })
        };
        let file = &self.files[id];
        file.summary
            .requires
            .iter()
            .zip(&file.found)
            .filter(|(require, _)| !require.probe && !provided(require))
            .filter_map(|(require, found)| {
                Some(MissingPackage {
                    range: require.word,
                    message: missing_message(require, found.as_ref()?)?,
                })
            })
            .collect()
    }
}

/// The path a target names, normalized, when it is known.
fn file_of(target: &SourceTarget) -> Option<PathBuf> {
    match target {
        SourceTarget::Path { path, .. } => Some(normalize_path(Path::new(path))),
        _ => None,
    }
}

/// The summary of the file at `path` as the file of its real directory;
/// `None` when the directory is no other. A path through a symlinked
/// directory is normalized lexically, so a `..` from it can name another
/// file than the one Tcl opens. The file itself may be a symlink: `info
/// script` names the link, and its directory is what counts.
fn from_real_directory(host: &mut dyn WorkspaceHost, path: &Path) -> Option<FileSummary> {
    let dir = path.parent()?;
    let real = host.real_path(dir).filter(|real| real != dir)?;
    let moved = real.join(path.file_name()?);
    let text = host.read(path)?;
    Some(summary_from(&moved, &text, &Setting::of(host, path), None))
}

/// Whether the `source` is in an `ifneeded` script of its file.
fn in_ifneeded(ifneeded: &[IfNeeded], edge: &SourceEdge) -> bool {
    ifneeded
        .iter()
        .any(|entry| entry.range.contains_range(edge.range))
}

/// Where the commands that link a file moved: each map is from the range one
/// had to the range it has.
#[derive(Default)]
struct Moves {
    /// The `source` commands.
    sources: HashMap<TextRange, TextRange>,
    /// The `package require` commands.
    requires: HashMap<TextRange, TextRange>,
    /// The `package ifneeded` script words.
    ifneeded: HashMap<TextRange, TextRange>,
    /// Where a missing file is reported: `source` path words and
    /// `ifneeded` script words.
    reported: HashMap<TextRange, TextRange>,
}

/// How the commands that link `old` moved to give those of `new`; `None`
/// when the two differ in more than where things are.
fn moves(old: &FileSummary, new: &FileSummary) -> Option<Moves> {
    if old.auto_path != new.auto_path
        || old.dynamic_auto_path != new.dynamic_auto_path
        || old.sources.len() != new.sources.len()
        || old.requires.len() != new.requires.len()
        || old.ifneeded.len() != new.ifneeded.len()
    {
        return None;
    }
    let record = |map: &mut HashMap<TextRange, TextRange>, from, to| {
        (*map.entry(from).or_insert(to) == to).then_some(())
    };
    let mut moves = Moves::default();
    // Each is compared with the new one put where the old one was, so that
    // every other field counts.
    for (a, b) in old.sources.iter().zip(&new.sources) {
        let unmoved = SourceEdge {
            range: a.range,
            word: a.word,
            ..b.clone()
        };
        let inside = in_ifneeded(&old.ifneeded, a);
        if *a != unmoved || inside != in_ifneeded(&new.ifneeded, b) {
            return None;
        }
        record(&mut moves.sources, a.range, b.range)?;
        if !inside {
            record(&mut moves.reported, a.word, b.word)?;
        }
    }
    for (a, b) in old.requires.iter().zip(&new.requires) {
        let unmoved = Require {
            range: a.range,
            word: a.word,
            ..b.clone()
        };
        if *a != unmoved {
            return None;
        }
        record(&mut moves.requires, a.range, b.range)?;
    }
    for (a, b) in old.ifneeded.iter().zip(&new.ifneeded) {
        let unmoved = IfNeeded {
            range: a.range,
            ..b.clone()
        };
        if *a != unmoved {
            return None;
        }
        record(&mut moves.ifneeded, a.range, b.range)?;
        record(&mut moves.reported, a.range, b.range)?;
    }
    Some(moves)
}

/// Whether a `source` of a file that doesn't exist is reported: not when
/// it is tried or may not run, nor when `info script` in a
/// proc body names it, since that is the file sourced at call time.
fn reports_missing(edge: &SourceEdge) -> bool {
    let info_in_proc = edge.place.in_proc
        && matches!(
            edge.target,
            SourceTarget::Path {
                anchor: Anchor::InfoScript,
                ..
            }
        );
    !(edge.probe || edge.conditional || info_in_proc)
}

/// The message of a require that found `found`, when it found nothing.
fn missing_message(require: &Require, found: &Found) -> Option<String> {
    let name = require.name.as_deref()?;
    match found {
        Found::Missing => Some(format!(
            "package \"{name}\" can't be found in the workspace or on the package path"
        )),
        Found::Version(versions) => {
            let requirements = require.requirements.join(" ");
            let versions = versions.join(", ");
            Some(if require.exact {
                format!("package \"{name}\" has no version {requirements} (found {versions})")
            } else {
                format!(
                    "package \"{name}\" has no version that satisfies {requirements} (found {versions})"
                )
            })
        }
        Found::Bundled | Found::Known | Found::Files { .. } => None,
    }
}

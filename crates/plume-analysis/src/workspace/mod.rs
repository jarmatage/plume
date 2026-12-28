//! The workspace: file access through a host, the package index, the file
//! graph and the per-file contexts.

mod cache;
mod context;
mod defer;
mod graph;
mod host;
mod packages;
mod parses;
mod proc_names;

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;

use plume_signatures::Registry;
use plume_syntax::TextRange;

use crate::build::Analyzed;
use crate::model::ObjectMethods;
use crate::names::{qualify, tail};
use crate::paths::normalize_path;
use crate::summary::{FileSummary, ProcSummary, Require, SourceTarget};
use graph::{EdgeKind, Graph};
use packages::PackageSearch;
use parses::Parses;
use proc_names::ProcNames;
pub(crate) use proc_names::ProjectProcs;

use cache::{Setting, summary_of};
pub use cache::{SummaryCache, may_provide};
pub(crate) use context::{ClassAt, ClassTable, ProcAt, ProcTable, canonical};
pub use context::{ClassView, Ctor, FileContext, Loads, Membership, MethodInfo, Resolved};
pub use defer::may_link;
use defer::may_redefine;
pub(crate) use graph::FileId;
pub use graph::{MissingPackage, MissingSource};
pub use host::{MemoryHost, Source, WorkspaceHost};
pub(crate) use packages::Found;
pub use packages::{
    BUNDLED_PACKAGES, KNOWN_PACKAGES, Lookup, PackageEntry, PackageIndex, vcompare, vsatisfies,
};

/// Where the workspace is and where else packages are searched.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorkspaceOptions {
    /// The workspace roots: a relative `source` is also read against the
    /// root that contains the file, and a workspace module's name is its
    /// path below that root.
    pub roots: Vec<PathBuf>,
    /// External package roots (`TCLLIBPATH`, `package-paths`), searched
    /// before static `auto_path` additions and the interpreter's
    /// `auto_path`.
    pub package_paths: Vec<PathBuf>,
    /// The files the caller will ask a context for, when it will ask for no
    /// others: the build may then leave a workspace file that none of them
    /// sees without a summary, and one of them that neither links nor is
    /// reached to [`Workspace::context_of`]. `None` summarizes every file.
    pub checked: Option<Vec<PathBuf>>,
    /// How many threads summarize files; one is the calling thread alone,
    /// `None` is every core.
    pub jobs: Option<NonZeroUsize>,
    /// The files and directories below the roots that the walk left out as
    /// ignored: a `package require` that no workspace file answers looks
    /// through them before the external roots.
    pub ignored: Vec<PathBuf>,
    /// A directory below a root couldn't be listed, so a `package require`
    /// that nothing answers abstains.
    pub unlisted: bool,
}

/// What [`Workspace::update`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Updated {
    /// The files that were summarized again, in the order they were given:
    /// those whose text or registry is new.
    pub changed: Vec<PathBuf>,
    /// The file graph and the package index were built again, since what
    /// links the files changed.
    pub rebuilt: bool,
    /// The bundled commands that the files redefine changed, which every
    /// context that sees code plume can't read depends on.
    pub redefined: bool,
    /// The names of the procs that a project's files define changed, which the
    /// contexts of all its files depend on ([`FileContext::is_project_proc`]).
    pub procs: bool,
}

/// The workspace files, what they reach, and the packages they can find.
#[derive(Debug, Clone)]
pub struct Workspace {
    graph: Graph,
    /// The names of the packages whose files reach each file without
    /// following requires, by file id.
    packages: Vec<BTreeSet<String>>,
    /// The packages the index has read, by name.
    package_names: BTreeSet<String>,
    /// What the files reach and may load, shared by every context.
    loads: context::LoadCache,
    /// What the graph was built from, to build it again; `None` for a
    /// build with [`WorkspaceOptions::checked`], which may have left files
    /// without a summary and is never updated.
    inputs: Option<Inputs>,
    /// The checked files that the build left without a summary, since they
    /// stand alone: no file reaches them and they reach none. Whoever checks
    /// one analyzes it anyway, and gives it to [`Workspace::context_of`].
    alone: HashMap<FileId, Setting>,
    /// The parses of checked files that the build made, for whoever checks
    /// them.
    parses: Option<Arc<Parses>>,
    /// The names of the procs that the workspace's own files define.
    proc_names: ProcNames,
}

/// The files and options of a build, normalized and without repeats.
#[derive(Debug, Clone)]
struct Inputs {
    files: Vec<PathBuf>,
    roots: Vec<PathBuf>,
    package_paths: Vec<PathBuf>,
    ignored: Vec<PathBuf>,
    unlisted: bool,
}

impl Workspace {
    /// Summarizes the workspace `files` and follows their `source`,
    /// `ifneeded` and `package require` edges, reading external package
    /// roots only when a lookup needs them. With
    /// [`WorkspaceOptions::checked`], a file that can't link is summarized
    /// only when another file reaches it that a checked file sees.
    pub fn build(
        host: &mut dyn WorkspaceHost,
        files: &[PathBuf],
        options: &WorkspaceOptions,
    ) -> Workspace {
        Workspace::build_cached(host, files, options, &mut SummaryCache::forgetful())
    }

    /// [`Workspace::build`], taking from `cache` the summary of each file
    /// whose text and registry are those of the build before, and leaving
    /// in it the summaries of the files this build read.
    pub fn build_cached(
        host: &mut dyn WorkspaceHost,
        files: &[PathBuf],
        options: &WorkspaceOptions,
        cache: &mut SummaryCache,
    ) -> Workspace {
        cache.jobs = options.jobs;
        let mut seen = HashSet::new();
        let inputs = Inputs {
            files: files
                .iter()
                .map(|file| normalize_path(file))
                .filter(|path| seen.insert(path.clone()))
                .collect(),
            roots: options.roots.iter().map(|r| normalize_path(r)).collect(),
            package_paths: options.package_paths.clone(),
            ignored: options.ignored.iter().map(|p| normalize_path(p)).collect(),
            unlisted: options.unlisted,
        };
        let checked: Option<Vec<PathBuf>> = options
            .checked
            .as_ref()
            .map(|files| files.iter().map(|file| normalize_path(file)).collect());
        let names = ProcNames::below(&inputs.roots);
        Workspace::assemble(host, cache, inputs, checked.as_deref(), names)
    }

    /// The build of `inputs`, for the `checked` files only when there are
    /// some (normalized). `proc_names` are those of the files that the cache
    /// is trusted for.
    fn assemble(
        host: &mut dyn WorkspaceHost,
        cache: &mut SummaryCache,
        inputs: Inputs,
        checked: Option<&[PathBuf]>,
        mut proc_names: ProcNames,
    ) -> Workspace {
        cache.begin();
        cache.parses = checked.map(|checked| Arc::new(Parses::of(checked)));
        // Which names are bundled is the same in every registry.
        let registry = match (checked, inputs.files.first()) {
            (Some(_), Some(file)) => Some(host.registry(file)),
            _ => None,
        };
        let summaries = cache.summarize_files(host, &inputs.files, &mut |path, text| {
            proc_names.note(path, text);
            registry
                .as_ref()
                .is_some_and(|registry| !may_link(text) && !may_redefine(text, registry))
        });
        let summaries: Vec<(PathBuf, Option<FileSummary>)> =
            inputs.files.iter().cloned().zip(summaries).collect();
        let mut packages = PackageSearch::new(&inputs.roots, &inputs.ignored, inputs.unlisted);
        let empty = FileSummary::default();
        for (path, summary) in &summaries {
            let summary = summary.as_ref().unwrap_or(&empty);
            packages.add_workspace_file(path, summary);
        }
        for root in &inputs.package_paths {
            packages.add_root(root);
        }
        for summary in summaries.iter().filter_map(|(_, summary)| summary.as_ref()) {
            for entry in &summary.auto_path {
                packages.add_root(Path::new(entry));
            }
        }
        let mut graph = Graph::build(host, cache, &inputs.roots, summaries, &mut packages);
        let alone = checked.map(|checked| graph.summarize_seen(host, cache, checked));
        let alone = alone.into_iter().flatten();
        let alone = alone
            .map(|id| (id, Setting::of(host, &graph.files[id].path)))
            .collect();
        cache.finish();
        let package_names = packages.entries().map(|entry| entry.name.clone()).collect();
        let packages = graph.packages(&packages);
        let threads = cache
            .jobs
            .or_else(|| thread::available_parallelism().ok())
            .unwrap_or(NonZeroUsize::MIN);
        let loads = context::LoadCache::new(&graph, threads);
        Workspace {
            graph,
            packages,
            package_names,
            loads,
            inputs: checked.is_none().then_some(inputs),
            alone,
            parses: cache.parses.take(),
            proc_names,
        }
    }

    /// Reads the files at `paths` again and brings the workspace up to
    /// date with their texts; `cache` is the one it was built through.
    ///
    /// While each changed file links as it did, the graph is patched in
    /// place and nothing else is asked of the host. Otherwise the graph and
    /// the package index are built again, in the order of the last build,
    /// from the summaries the cache keeps: the host is asked which files
    /// exist and what the package roots hold, and reads only the files the
    /// workspace didn't have. A change on disk to a file that isn't among
    /// `paths` is not seen either way.
    ///
    /// `None` when that can't be done, and the caller builds the workspace
    /// again: the workspace doesn't hold one of the paths, the host can't
    /// read one, or the build had [`WorkspaceOptions::checked`].
    pub fn update(
        &mut self,
        host: &mut dyn WorkspaceHost,
        cache: &mut SummaryCache,
        paths: &[PathBuf],
    ) -> Option<Updated> {
        self.inputs.as_ref()?;
        // Every path is read before anything changes, so that a `None`
        // leaves the workspace and the cache as they were.
        let mut seen = HashSet::new();
        let mut changed: Vec<PathBuf> = Vec::new();
        let mut ids = Vec::new();
        let mut texts = HashMap::new();
        for path in paths {
            let path = normalize_path(path);
            if !seen.insert(path.clone()) {
                continue;
            }
            let id = self.graph.id(&path)?;
            let text = host.read(&path)?;
            if !cache.holds(&path, &text, &Setting::of(host, &path)) {
                ids.push(id);
                texts.insert(path.clone(), text);
                changed.push(path);
            }
        }
        let mut procs = false;
        for (&id, path) in ids.iter().zip(&changed) {
            if !self.graph.files[id].external
                && let Some(text) = texts.get(path)
            {
                procs |= self.proc_names.note(path, text);
            }
        }
        let summaries =
            cache.summarize_files(&mut AlreadyRead { host, texts }, &changed, &mut |_, _| {
                false
            });
        let (mut rebuilt, mut redefined) = (false, false);
        for ((&id, summary), path) in ids.iter().zip(summaries).zip(&changed) {
            let summary = summary.unwrap_or_default();
            redefined |= self
                .summary(path)
                .is_none_or(|old| old.redefines != summary.redefines);
            rebuilt |= !self.graph.patch(id, summary);
        }
        if rebuilt {
            let inputs = self.inputs.take()?;
            // The new graph takes the summaries of the old one: cloning
            // each from the cache and dropping the old cost more than the
            // rest of the build.
            let mut held = std::mem::take(&mut self.graph).into_summaries();
            // The old graph's summary of a changed file may be the old one.
            for path in &changed {
                held.remove(path);
            }
            cache.trust(held);
            let names = std::mem::take(&mut self.proc_names);
            *self = Workspace::assemble(host, cache, inputs, None, names);
            cache.distrust();
        } else if !ids.is_empty() {
            self.loads.patch(&self.graph, &ids.into_iter().collect());
        }
        Some(Updated {
            changed,
            rebuilt,
            redefined,
            procs,
        })
    }

    /// The summary of a workspace or external file.
    pub(crate) fn summary(&self, path: &Path) -> Option<&FileSummary> {
        self.graph.node(path).map(|file| &file.summary)
    }

    /// No edge from another file reaches the file (a file that sources
    /// itself can still be standalone).
    #[must_use]
    pub fn is_standalone(&self, path: &Path) -> bool {
        self.graph.is_standalone(path)
    }

    /// The files that reach the file and that no other file reaches,
    /// sorted; the file itself when there are none.
    #[must_use]
    pub fn roots_of(&self, path: &Path) -> Vec<PathBuf> {
        self.graph.roots_of(path)
    }

    /// Every file reachable from a file that reaches the file, or from the
    /// file itself, sorted: the closures of its roots, and of a cycle above
    /// it that no root reaches.
    #[must_use]
    pub fn visible(&self, path: &Path) -> Vec<PathBuf> {
        self.graph.visible(path)
    }

    /// Some `source` that reaches the file is in a proc body.
    #[must_use]
    pub fn sourced_in_proc(&self, path: &Path) -> bool {
        self.graph.sourced_in_proc(path)
    }

    /// The files the file's `source` commands and `ifneeded` scripts name
    /// that don't exist.
    #[must_use]
    pub fn missing_sources(&self, path: &Path) -> Vec<MissingSource> {
        self.graph.missing_sources(path)
    }

    /// The file's `package require`s that find no package or no version of
    /// it.
    #[must_use]
    pub fn missing_packages(&self, path: &Path) -> Vec<MissingPackage> {
        self.graph.missing_packages(path)
    }

    /// What the file at `path` sees of the workspace: the procs, classes,
    /// objects, globals and packages of the files its roots reach. A file
    /// the workspace doesn't hold gets [`FileContext::standalone`], and so
    /// does one that sees a file the build left without a summary: one that
    /// is none of [`WorkspaceOptions::checked`], or that is and stands alone,
    /// for which there is [`Workspace::context_of`].
    #[must_use]
    pub fn context(&self, path: &Path) -> FileContext {
        match self.graph.id(path) {
            Some(id) if !self.graph.sees_deferred(id) => {
                let context = context::file_context(&self.graph, &self.packages, &self.loads, id);
                context.with_project_procs(self.proc_names.around(&self.graph.files[id].path))
            }
            _ => FileContext::standalone(),
        }
    }

    /// The analysis of the checked file at `path`, whose text is `text`,
    /// without a BOM and with normalized line endings. It isn't parsed again
    /// if the build made and kept that parse, which is given once.
    #[must_use]
    pub fn analyzed(&self, path: &Path, text: &str, registry: &Registry) -> Analyzed {
        let kept = self.parses.as_ref();
        match kept.and_then(|kept| kept.take(&normalize_path(path), text, registry)) {
            Some(parsed) => Analyzed::of(parsed, text, registry),
            None => Analyzed::new(text, registry),
        }
    }

    /// How many parses the build kept that nobody has taken.
    pub(crate) fn parses_kept(&self) -> usize {
        self.parses.as_ref().map_or(0, |parses| parses.len())
    }

    /// [`Workspace::context`] of a file the caller has analyzed, which must be
    /// `file`, as the build read it and with its registry: a checked file that
    /// stands alone gets the context a build with its summary would give.
    #[must_use]
    pub fn context_of(&self, path: &Path, file: &Analyzed) -> FileContext {
        let alone = self
            .graph
            .id(path)
            .and_then(|id| Some((id, self.alone.get(&id)?)));
        let Some((id, setting)) = alone else {
            return self.context(path);
        };
        let summary = summary_of(&self.graph.files[id].path, file, setting);
        let context =
            context::context_of_one(&self.graph, &self.packages, &self.loads, id, summary);
        context.with_project_procs(self.proc_names.around(&self.graph.files[id].path))
    }
}

/// A host that gives the texts already read, and asks `host` for the rest.
struct AlreadyRead<'a> {
    host: &'a mut dyn WorkspaceHost,
    texts: HashMap<PathBuf, String>,
}

impl WorkspaceHost for AlreadyRead<'_> {
    fn read(&mut self, path: &Path) -> Option<String> {
        self.texts.remove(path)
    }

    fn is_file(&mut self, path: &Path) -> bool {
        self.host.is_file(path)
    }

    fn list_dir(&mut self, path: &Path) -> Option<Vec<PathBuf>> {
        self.host.list_dir(path)
    }

    fn files_below(&mut self, path: &Path) -> (Vec<PathBuf>, bool) {
        self.host.files_below(path)
    }

    fn real_path(&mut self, path: &Path) -> Option<PathBuf> {
        self.host.real_path(path)
    }

    fn registry(&mut self, path: &Path) -> Arc<Registry> {
        self.host.registry(path)
    }

    fn env(&mut self, path: &Path) -> Arc<BTreeMap<String, String>> {
        self.host.env(path)
    }

    fn default_auto_path(&mut self) -> Vec<PathBuf> {
        self.host.default_auto_path()
    }

    fn stored(&mut self, source: &Source<'_>) -> Option<FileSummary> {
        self.host.stored(source)
    }

    fn store(&mut self, source: &Source<'_>, summary: &FileSummary) {
        self.host.store(source, summary);
    }
}

/// What navigation asks of the workspace.
impl Workspace {
    /// The id of the file at `path`, a workspace or external file.
    pub(crate) fn file_id(&self, path: &Path) -> Option<FileId> {
        self.graph.id(path)
    }

    /// The procs file `id` sees, for navigation.
    pub(crate) fn proc_table(&self, id: FileId) -> ProcTable {
        self.proc_table_with(id, &self.graph.files[id].summary)
    }

    /// The classes file `id` sees, for navigation.
    pub(crate) fn class_table(&self, id: FileId) -> ClassTable {
        self.class_table_with(id, &self.graph.files[id].summary)
    }

    /// The procs file `id` sees, with `own` as the file's summary: the
    /// document as it is now, not as the last pass saw it.
    pub(crate) fn proc_table_with(&self, id: FileId, own: &FileSummary) -> ProcTable {
        self.proc_table_over(id, own, &[])
    }

    /// [`Workspace::proc_table_with`], of a file that sees the files `more`
    /// too.
    pub(crate) fn proc_table_over(
        &self,
        id: FileId,
        own: &FileSummary,
        more: &[FileId],
    ) -> ProcTable {
        let others = self
            .loads
            .proc_table(&self.graph, self.others_and(id, more));
        ProcTable::over(id, own, &others)
    }

    /// The classes file `id` sees, with `own` as the file's summary.
    pub(crate) fn class_table_with(&self, id: FileId, own: &FileSummary) -> ClassTable {
        self.class_table_over(id, own, &[])
    }

    /// [`Workspace::class_table_with`], of a file that sees the files `more`
    /// too.
    pub(crate) fn class_table_over(
        &self,
        id: FileId,
        own: &FileSummary,
        more: &[FileId],
    ) -> ClassTable {
        let others = self
            .loads
            .class_table(&self.graph, self.others_and(id, more));
        ClassTable::over(id, own, others)
    }

    /// The files that file `id`, whose summary is now `current`, sees by a
    /// `source` or `package require` the last pass didn't have, among those
    /// the workspace holds; sorted, none that it saw already.
    pub(crate) fn files_from(&self, id: FileId, current: &FileSummary) -> Vec<FileId> {
        let node = &self.graph.files[id];
        let old = &node.summary;
        let dirs: Vec<&Path> = node
            .path
            .parent()
            .into_iter()
            .chain(self.root_of_file(&node.path))
            .collect();
        let sourced = current
            .sources
            .iter()
            .filter(|edge| !old.sources.iter().any(|o| o.target == edge.target))
            .filter_map(|edge| match &edge.target {
                SourceTarget::Path { path, .. } => self.graph.id(&normalize_path(Path::new(path))),
                SourceTarget::Relative(relative) => dirs
                    .iter()
                    .find_map(|dir| self.graph.id(&normalize_path(&dir.join(relative)))),
                SourceTarget::Dynamic => None,
            });
        let required: Vec<&String> = current
            .requires
            .iter()
            .filter_map(|r| r.name.as_ref())
            .filter(|name| !old.requires.iter().any(|o| o.name.as_ref() == Some(name)))
            .collect();
        let provide = (0..self.packages.len()).filter(|&at| {
            required
                .iter()
                .any(|&name| self.packages[at].contains(name))
        });
        let mut more: BTreeSet<FileId> = sourced
            .chain(provide)
            .flat_map(|at| self.graph.closure(at).iter().copied())
            .collect();
        for seen in self.graph.visible_ids(id) {
            more.remove(&seen);
        }
        more.remove(&id);
        more.into_iter().collect()
    }

    /// The names of the packages the index has read.
    pub(crate) fn package_names(&self) -> impl Iterator<Item = &str> {
        self.package_names.iter().map(String::as_str)
    }

    /// The workspace root that holds `path`.
    pub(crate) fn root_of_file(&self, path: &Path) -> Option<&Path> {
        root_of(&self.inputs.as_ref()?.roots, path)
    }

    /// The paths of the workspace's own files.
    pub(crate) fn own_files(&self) -> impl Iterator<Item = &Path> {
        self.graph
            .files
            .iter()
            .filter(|f| !f.external)
            .map(|f| f.path.as_path())
    }

    /// Every file of the graph and its summary.
    pub(crate) fn summaries(&self) -> impl Iterator<Item = (&Path, &FileSummary)> {
        self.graph
            .files
            .iter()
            .map(|f| (f.path.as_path(), &f.summary))
    }

    /// The classes of every file, whoever sees whom: what a rename of a
    /// method needs to know of a hierarchy.
    pub(crate) fn hierarchies(&self) -> ClassTable {
        let all: Vec<FileId> = (0..self.graph.files.len()).collect();
        ClassTable::of_files(&self.graph, &all)
    }

    /// The files file `id` sees but itself, whose tables are kept between
    /// requests.
    fn others_and(&self, id: FileId, more: &[FileId]) -> Vec<FileId> {
        let mut others = self.graph.visible_ids(id);
        if !more.is_empty() {
            others.extend_from_slice(more);
            others.sort_unstable();
            others.dedup();
        }
        others.retain(|&at| at != id);
        others
    }

    /// How many proc and class tables navigation has had built, for the
    /// tests of their reuse.
    pub(crate) fn tables_built(&self) -> usize {
        self.loads.tables_built()
    }

    /// The summaries of the files file `id` sees, but the file itself, in
    /// path order.
    pub(crate) fn seen_summaries(
        &self,
        id: FileId,
        more: &[FileId],
    ) -> Vec<(FileId, &FileSummary)> {
        let mut files: Vec<(FileId, &graph::FileNode)> = self
            .others_and(id, more)
            .into_iter()
            .map(|at| (at, &self.graph.files[at]))
            .collect();
        files.sort_by(|a, b| a.1.path.cmp(&b.1.path));
        files.into_iter().map(|(at, f)| (at, &f.summary)).collect()
    }

    /// The procs of the workspace's own files that file `id` doesn't see,
    /// in path order.
    pub(crate) fn unseen_procs(&self, id: FileId, more: &[FileId]) -> Vec<&ProcSummary> {
        let seen: std::collections::HashSet<FileId> =
            self.others_and(id, more).into_iter().collect();
        let mut files: Vec<&graph::FileNode> = self
            .graph
            .files
            .iter()
            .enumerate()
            .filter(|&(at, f)| at != id && !f.external && !seen.contains(&at))
            .map(|(_, f)| f)
            .collect();
        files.sort_by(|a, b| a.path.cmp(&b.path));
        files
            .into_iter()
            .flat_map(|f| f.summary.procs.iter())
            .collect()
    }

    /// The `oo::objdefine` record at `at`, with the path of its file.
    pub(crate) fn object_methods_at(&self, at: ClassAt) -> Option<(&Path, &ObjectMethods)> {
        let node = self.graph.files.get(at.file?)?;
        Some((
            node.path.as_path(),
            node.summary.object_methods.get(at.index)?,
        ))
    }

    /// The class definition at `at`, with the path of its file.
    pub(crate) fn class_at(&self, at: ClassAt) -> Option<(&Path, &crate::model::ClassDef)> {
        let node = self.graph.files.get(at.file?)?;
        Some((node.path.as_path(), node.summary.classes.get(at.index)?))
    }

    /// The definitions of class `key` that create it in the workspace's own
    /// files but file `id`, by file in path order.
    pub(crate) fn own_class_creates(
        &self,
        id: FileId,
        key: &str,
    ) -> Vec<(&Path, &crate::model::ClassDef)> {
        let mut files: Vec<&graph::FileNode> = self
            .graph
            .files
            .iter()
            .enumerate()
            .filter(|&(at, f)| at != id && !f.external)
            .map(|(_, f)| f)
            .collect();
        files.sort_by(|a, b| a.path.cmp(&b.path));
        files
            .into_iter()
            .flat_map(|f| {
                f.summary
                    .classes
                    .iter()
                    .filter(|c| c.name == key && !c.created_at.is_empty())
                    .map(|c| (f.path.as_path(), c))
            })
            .collect()
    }

    /// The proc at `at`, with the path of its file.
    pub(crate) fn proc_at(&self, at: ProcAt) -> Option<(&Path, &ProcSummary)> {
        let node = self.graph.files.get(at.file?)?;
        Some((node.path.as_path(), node.summary.procs.get(at.index)?))
    }

    /// The workspace's own files (not external ones), in path order.
    pub(crate) fn own_paths(&self) -> Vec<PathBuf> {
        let mut paths: Vec<PathBuf> = self
            .graph
            .files
            .iter()
            .filter(|f| !f.external)
            .map(|f| f.path.clone())
            .collect();
        paths.sort();
        paths
    }

    /// Whether the file at `path` is one of the workspace's own files.
    pub(crate) fn is_own(&self, path: &Path) -> bool {
        self.graph.node(path).is_some_and(|f| !f.external)
    }

    /// A proc or class named `qualified` in the workspace's own files, with
    /// its file and name word; the first in path order.
    pub(crate) fn own_definition(&self, qualified: &str) -> Option<(PathBuf, TextRange)> {
        let wanted = canonical(qualified);
        let mut files: Vec<&graph::FileNode> =
            self.graph.files.iter().filter(|f| !f.external).collect();
        files.sort_by(|a, b| a.path.cmp(&b.path));
        files.into_iter().find_map(|f| {
            let proc = f
                .summary
                .procs
                .iter()
                .find(|p| canonical(&p.qualified) == wanted)
                .map(|p| p.range);
            let class = f
                .summary
                .classes
                .iter()
                .filter(|c| format!("::{}", c.name) == wanted)
                .find_map(|c| c.created_at.first().copied());
            proc.or(class).map(|range| (f.path.clone(), range))
        })
    }

    /// The files file `id`'s `source` whose path word is `word` reads, in
    /// the order the graph reached them.
    pub(crate) fn sourced_by(&self, id: FileId, word: plume_syntax::TextRange) -> Vec<PathBuf> {
        let node = &self.graph.files[id];
        let Some(edge) = node.summary.sources.iter().find(|e| e.word == word) else {
            return Vec::new();
        };
        let mut files: Vec<PathBuf> = Vec::new();
        for &at in &node.outgoing {
            let e = &self.graph.edges[at];
            let path = &self.graph.files[e.to].path;
            if matches!(e.kind, EdgeKind::Source { .. })
                && e.range == edge.range
                && !files.contains(path)
            {
                files.push(path.clone());
            }
        }
        files
    }

    /// The `package require` of file `id` whose name word is `word`, and
    /// what it found; `None` for a computed name.
    pub(crate) fn required_by(
        &self,
        id: FileId,
        word: plume_syntax::TextRange,
    ) -> Option<(&Require, &Found)> {
        let node = &self.graph.files[id];
        let at = node.summary.requires.iter().position(|r| r.word == word)?;
        Some((&node.summary.requires[at], node.found.get(at)?.as_ref()?))
    }

    /// Every proc, class and method of the workspace's own files, in path
    /// order then source order. A proc and a class are named by their
    /// qualified name without the leading `::`, a method by its own name
    /// with its class as container.
    pub(crate) fn own_symbols(&self) -> Vec<crate::navigate::WorkspaceSymbol> {
        use crate::navigate::{OutlineKind, WorkspaceSymbol};
        let mut files: Vec<&graph::FileNode> =
            self.graph.files.iter().filter(|f| !f.external).collect();
        files.sort_by(|a, b| a.path.cmp(&b.path));
        let mut out = Vec::new();
        for f in files {
            let mut symbols: Vec<WorkspaceSymbol> = Vec::new();
            let mut symbol = |name: &str, kind, container: Option<&str>, range| {
                symbols.push(WorkspaceSymbol {
                    name: name.to_owned(),
                    kind,
                    container: container.map(str::to_owned),
                    path: f.path.clone(),
                    range,
                });
            };
            for p in &f.summary.procs {
                symbol(
                    p.qualified.trim_start_matches("::"),
                    OutlineKind::Proc,
                    None,
                    p.range,
                );
            }
            for class in &f.summary.classes {
                for &range in &class.created_at {
                    symbol(&class.name, OutlineKind::Class, None, range);
                }
                for m in &class.methods {
                    symbol(&m.name, OutlineKind::Method, Some(&class.name), m.word);
                }
            }
            symbols.sort_by_key(|s| s.range.start());
            out.extend(symbols);
        }
        out
    }

    /// The places the files file `id` sees, but the file itself, set the
    /// global or namespace variable `name`, by file in path order.
    pub(crate) fn global_sites_seen(
        &self,
        id: FileId,
        name: &str,
    ) -> Vec<(PathBuf, Vec<TextRange>)> {
        let files = self
            .graph
            .visible_ids(id)
            .into_iter()
            .filter(|&at| at != id)
            .map(|at| &self.graph.files[at]);
        Workspace::sites_in(files, name)
    }

    /// The places the workspace's own files (not external ones), but file
    /// `id`, set `name`, by file in path order.
    pub(crate) fn global_sites_own(
        &self,
        id: FileId,
        name: &str,
    ) -> Vec<(PathBuf, Vec<TextRange>)> {
        let files = self
            .graph
            .files
            .iter()
            .enumerate()
            .filter(|&(at, f)| at != id && !f.external)
            .map(|(_, f)| f);
        Workspace::sites_in(files, name)
    }

    fn sites_in<'a>(
        files: impl Iterator<Item = &'a graph::FileNode>,
        name: &str,
    ) -> Vec<(PathBuf, Vec<TextRange>)> {
        let mut files: Vec<&graph::FileNode> = files.collect();
        files.sort_by(|a, b| a.path.cmp(&b.path));
        files
            .into_iter()
            .filter_map(|f| {
                let ranges = f.summary.globals.sites.get(name)?;
                Some((f.path.clone(), ranges.clone()))
            })
            .collect()
    }

    /// The procs of the workspace's own files (not external ones) that a
    /// call of `name` in `namespace` may run, by the walk of `table`
    /// without imports; in an unknown namespace, every one with the name's
    /// tail, `::name` first.
    pub(crate) fn own_procs_named(
        &self,
        table: &ProcTable,
        namespace: &str,
        name: &str,
    ) -> Vec<ProcAt> {
        let mut files: Vec<(&Path, FileId)> = self
            .graph
            .files
            .iter()
            .enumerate()
            .filter(|(_, f)| !f.external)
            .map(|(id, f)| (f.path.as_path(), id))
            .collect();
        files.sort();
        let procs = |matching: &dyn Fn(&str) -> bool| -> Vec<ProcAt> {
            files
                .iter()
                .flat_map(|&(_, file)| {
                    self.graph.files[file]
                        .summary
                        .procs
                        .iter()
                        .enumerate()
                        .filter(|(_, p)| matching(&canonical(&p.qualified)))
                        .map(move |(index, _)| ProcAt {
                            file: Some(file),
                            index,
                        })
                })
                .collect()
        };
        if namespace.is_empty() && !name.starts_with("::") {
            let global = canonical(&qualify("::", name));
            let mut found = procs(&|q| q == global);
            found.extend(procs(&|q| q != global && tail(q) == tail(name)));
            return found;
        }
        for candidate in table.candidates(namespace, name) {
            let found = procs(&|q| q == candidate);
            if !found.is_empty() {
                return found;
            }
        }
        Vec::new()
    }
}

/// The innermost of `roots` that contains `path`.
pub(crate) fn root_of<'a>(roots: &'a [PathBuf], path: &Path) -> Option<&'a Path> {
    roots
        .iter()
        .filter(|root| path.starts_with(root))
        .max_by_key(|root| root.components().count())
        .map(PathBuf::as_path)
}

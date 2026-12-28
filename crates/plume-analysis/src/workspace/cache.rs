//! The summaries of the files a workspace build read, kept from one build to
//! the next so that only a file whose text changed is summarized again.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::num::NonZeroUsize;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;

use plume_signatures::Registry;
use plume_syntax::{normalize_line_endings, split_bom};

use super::host::{Source, WorkspaceHost};
use super::parses::Parses;
use crate::build::Analyzed;
use crate::summary::{FileSummary, summarize};

/// How much source text is analyzed at once, since analysis takes about a
/// hundred times a file's size in memory.
const AT_ONCE: usize = 16 << 20;

/// The stack of a worker: the main thread's usual one, so that nesting which
/// analyzes there analyzes on a worker too.
const WORKER_STACK: usize = 8 << 20;

/// What the project's settings give the analysis of a file.
#[derive(Debug, Clone)]
pub(crate) struct Setting {
    registry: Arc<Registry>,
    /// [`WorkspaceHost::env`].
    env: Arc<BTreeMap<String, String>>,
}

impl Setting {
    pub(crate) fn of(host: &mut dyn WorkspaceHost, path: &Path) -> Setting {
        Setting {
            registry: host.registry(path),
            env: host.env(path),
        }
    }

    /// Whether the two give the same summary: a registry is the same only
    /// when it is the same allocation.
    fn is(&self, other: &Setting) -> bool {
        Arc::ptr_eq(&self.registry, &other.registry) && self.env == other.env
    }
}

/// A file for a worker to summarize.
struct Job {
    /// Its place among the paths asked for.
    at: usize,
    text: String,
    /// The host gave the text: one it couldn't read is summarized as empty.
    readable: bool,
    setting: Setting,
}

impl Job {
    /// What the summary of the file at `path` is made of; `None` for a file
    /// that couldn't be read, whose text says nothing.
    fn source<'a>(&'a self, path: &'a Path) -> Option<Source<'a>> {
        self.readable.then(|| Source {
            path,
            text: &self.text,
            registry: &self.setting.registry,
            env: &self.setting.env,
        })
    }
}

/// What a worker made of a [`Job`].
struct Done {
    at: usize,
    /// The length of the text, which no longer counts against [`AT_ONCE`].
    bytes: usize,
    /// The summary and the job it came from, or the panic that stopped it.
    result: thread::Result<(FileSummary, Job)>,
}

/// The file summaries of the last [`Workspace`](super::Workspace) build
/// through this cache.
///
/// A summary depends on the file's path, its text, the registry it is
/// parsed with and the environment variables its project promises, and on
/// nothing else: the next build takes it from here when the host gives the
/// same text, the same registry (the same allocation, [`Arc::ptr_eq`]) and
/// equal variables for that path. Every file a build summarizes goes
/// through the cache: the workspace files, the files their `source` and
/// `package require` commands reach, and the `pkgIndex.tcl` files of the
/// package path. A file the last build didn't read is forgotten.
///
/// The cache holds the text of every file of the last build, so it costs
/// the size of the workspace in memory: [`Workspace::build`](super::Workspace::build)
/// is the build of a workspace that is built once, and keeps nothing.
#[derive(Debug, Default)]
pub struct SummaryCache {
    entries: HashMap<PathBuf, Entry>,
    /// How many summaries were computed, over every build.
    summarized: usize,
    /// [`WorkspaceOptions::jobs`](super::WorkspaceOptions::jobs) of the
    /// last build.
    pub(super) jobs: Option<NonZeroUsize>,
    /// How many worker threads were started, over every build.
    workers: usize,
    /// Nothing is kept: the cache of a build that has no next one.
    forgetful: bool,
    /// `Some` while an update builds the workspace again: the files the
    /// cache holds are then taken as they are, without a read. It holds the
    /// summaries of the graph being replaced, which are handed on instead
    /// of cloned.
    trusted: Option<HashMap<PathBuf, FileSummary>>,
    /// What the last build that read the files saw below each ignored path
    /// it walked, and whether it could list all of it.
    below: HashMap<PathBuf, (Vec<PathBuf>, bool)>,
    /// The ignored files it read and found nothing to summarize in.
    passed_over: HashSet<PathBuf>,
    /// Where the build under way keeps parses, if it does.
    pub(super) parses: Option<Arc<Parses>>,
}

/// Whether an ignored file with this text may say where packages are, by an
/// `ifneeded` or an `auto_path` or `tm::path` addition.
#[must_use]
pub fn may_provide(text: &str) -> bool {
    ["ifneeded", "auto_path", "tm::path"]
        .iter()
        .any(|word| text.contains(word))
}

/// What a file was summarized from, and its summary.
#[derive(Debug)]
struct Entry {
    /// The text as the host gave it, before the BOM and the line endings
    /// are dealt with.
    text: String,
    /// As [`Job::readable`].
    readable: bool,
    setting: Setting,
    summary: FileSummary,
    /// The build under way asked for this file.
    used: bool,
}

impl SummaryCache {
    /// An empty cache.
    #[must_use]
    pub fn new() -> SummaryCache {
        SummaryCache::default()
    }

    /// A cache that keeps nothing, for a workspace that is built once: the
    /// texts of the files it reads are dropped as soon as they are
    /// summarized, as they were before there was a cache.
    pub(crate) fn forgetful() -> SummaryCache {
        SummaryCache {
            forgetful: true,
            ..SummaryCache::default()
        }
    }

    /// The text of the file at `path` as the last build read it, before the
    /// byte order mark and the line endings are dealt with; `None` when the
    /// build didn't read the file (or kept nothing).
    #[must_use]
    pub fn text(&self, path: &Path) -> Option<&str> {
        self.entries.get(path).map(|entry| entry.text.as_str())
    }

    /// Every file of the last build.
    pub fn paths(&self) -> impl Iterator<Item = &Path> {
        self.entries.keys().map(PathBuf::as_path)
    }

    /// The text of the file at `path` and the registry it was parsed with,
    /// as the last build read them; `None` when the build didn't read the
    /// file. The text is as [`SummaryCache::text`] gives it.
    pub(crate) fn source(&self, path: &Path) -> Option<(&str, &Arc<Registry>)> {
        self.entries
            .get(path)
            .map(|entry| (entry.text.as_str(), &entry.setting.registry))
    }

    /// The registry the file at `path` was parsed with in the last build;
    /// `None` when the build didn't read the file.
    #[must_use]
    pub fn registry(&self, path: &Path) -> Option<&Arc<Registry>> {
        self.entries.get(path).map(|entry| &entry.setting.registry)
    }

    /// How many summaries the builds through this cache computed, in all:
    /// one for each file that was new to its build, or whose text,
    /// registry or environment variables had changed since the build before.
    #[must_use]
    pub fn summarized(&self) -> usize {
        self.summarized
    }

    /// How many worker threads the builds through this cache started.
    pub(crate) fn workers_started(&self) -> usize {
        self.workers
    }

    /// The ignored files the last build read without summarizing them,
    /// none of which [`may_provide`] a package.
    pub fn passed_over(&self) -> impl Iterator<Item = &Path> {
        self.passed_over.iter().map(PathBuf::as_path)
    }

    /// [`WorkspaceHost::files_below`], which a build that trusts the cache
    /// doesn't ask again.
    pub(crate) fn files_below(
        &mut self,
        host: &mut dyn WorkspaceHost,
        top: &Path,
    ) -> (Vec<PathBuf>, bool) {
        if self.trusted.is_some()
            && let Some(below) = self.below.get(top)
        {
            return below.clone();
        }
        let below = host.files_below(top);
        self.below.insert(top.to_owned(), below.clone());
        below
    }

    /// Whether the build trusts the cache and an earlier one passed the
    /// ignored file at `path` over.
    pub(crate) fn skips(&self, path: &Path) -> bool {
        self.trusted.is_some() && self.passed_over.contains(path)
    }

    /// Notes an ignored file that has nothing to summarize.
    pub(crate) fn pass_over(&mut self, path: PathBuf) {
        self.passed_over.insert(path);
    }

    /// Starts a build: no entry is used yet.
    pub(crate) fn begin(&mut self) {
        if self.trusted.is_none() {
            self.below.clear();
            self.passed_over.clear();
        }
        for entry in self.entries.values_mut() {
            entry.used = false;
        }
    }

    /// Takes what the cache holds as it is until
    /// [`SummaryCache::distrust`]; `summaries` are copies of some of it.
    pub(crate) fn trust(&mut self, summaries: HashMap<PathBuf, FileSummary>) {
        self.trusted = Some(summaries);
    }

    /// Reads the files again from now on.
    pub(crate) fn distrust(&mut self) {
        self.trusted = None;
    }

    /// While the cache is trusted, the summary it holds of the file at
    /// `path` and whether the file could be read; `None` for a file to
    /// read.
    pub(crate) fn held(&mut self, path: &Path) -> Option<(FileSummary, bool)> {
        let trusted = self.trusted.as_mut()?;
        let entry = self.entries.get_mut(path)?;
        entry.used = true;
        let summary = trusted
            .remove(path)
            .unwrap_or_else(|| entry.summary.clone());
        Some((summary, entry.readable))
    }

    /// Ends a build: forgets the files it didn't ask for.
    pub(crate) fn finish(&mut self) {
        self.entries.retain(|_, entry| entry.used);
    }

    /// The summaries of the files at `paths`, in that order, read through
    /// `host` in that order too and computed on `jobs` threads; an
    /// unreadable file is empty. A file whose text `skip` takes is read
    /// and left without a summary; `skip` is asked about each that is read. While the cache is trusted, a file it
    /// holds isn't read.
    pub(crate) fn summarize_files(
        &mut self,
        host: &mut dyn WorkspaceHost,
        paths: &[PathBuf],
        skip: &mut dyn FnMut(&Path, &str) -> bool,
    ) -> Vec<Option<FileSummary>> {
        let mut summaries = vec![None; paths.len()];
        let jobs_allowed = self
            .jobs
            .or_else(|| thread::available_parallelism().ok())
            .map_or(1, NonZeroUsize::get);
        thread::scope(|scope| {
            let (sender, queue) = channel::<Job>();
            let queue = Arc::new(Mutex::new(queue));
            let (done, results) = channel::<Done>();
            let mut workers = 0;
            // The jobs given to workers and not yet taken back, and the bytes
            // of their texts.
            let (mut busy, mut bytes) = (0, 0);
            for (at, path) in paths.iter().enumerate() {
                if let Some((summary, _)) = self.held(path) {
                    summaries[at] = Some(summary);
                    continue;
                }
                let read = host.read(path);
                let readable = read.is_some();
                let text = read.unwrap_or_default();
                if skip(path, &text) {
                    continue;
                }
                let setting = Setting::of(host, path);
                if let Some(summary) = self.hit(path, &text, readable, &setting) {
                    summaries[at] = Some(summary);
                    continue;
                }
                let job = Job {
                    at,
                    text,
                    readable,
                    setting,
                };
                if let Some(summary) = job.source(path).and_then(|s| host.stored(&s)) {
                    summaries[at] = Some(self.hold(path, job, summary));
                    continue;
                }
                // A worker adds nothing to a single file, or to a single job.
                let here = paths.len() == 1 || jobs_allowed == 1;
                // Take back what is done, waiting while there is no room.
                loop {
                    let finished = if bytes > 0 && bytes + job.text.len() > AT_ONCE {
                        results.recv().ok()
                    } else {
                        results.try_recv().ok()
                    };
                    let Some(finished) = finished else {
                        break;
                    };
                    busy -= 1;
                    bytes -= finished.bytes;
                    self.take(host, paths, &mut summaries, finished);
                }
                // A worker is started only when all of them have a job: each
                // more is more memory held.
                if !here && busy >= workers && workers < jobs_allowed {
                    let (queue, done) = (Arc::clone(&queue), done.clone());
                    let parses = self.parses.clone();
                    let started = thread::Builder::new()
                        .stack_size(WORKER_STACK)
                        .spawn_scoped(scope, move || work(paths, &queue, &done, parses.as_deref()));
                    workers += usize::from(started.is_ok());
                    self.workers += usize::from(started.is_ok());
                }
                if here || workers == 0 {
                    let parses = self.parses.as_deref();
                    let summary = summary_from(path, &job.text, &job.setting, parses);
                    summaries[at] = Some(self.keep(host, path, job, summary));
                    continue;
                }
                busy += 1;
                bytes += job.text.len();
                // The queue is alive: this holds its receiving end.
                let _ = sender.send(job);
            }
            // The workers end when the queue is empty, and the results when
            // the last of them has.
            drop(sender);
            drop(done);
            for finished in results {
                self.take(host, paths, &mut summaries, finished);
            }
        });
        summaries
    }

    /// Whether the cache holds the summary of the file at `path` with this
    /// text, which was just read, and registry.
    pub(crate) fn holds(&mut self, path: &Path, text: &str, setting: &Setting) -> bool {
        self.hit(path, text, true, setting).is_some()
    }

    /// The summary of the file at `path` whose text is `text`, `None` for
    /// one that couldn't be read.
    pub(crate) fn summarize_text(
        &mut self,
        host: &mut dyn WorkspaceHost,
        path: &Path,
        read: Option<String>,
    ) -> FileSummary {
        let readable = read.is_some();
        let text = read.unwrap_or_default();
        let setting = Setting::of(host, path);
        if let Some(summary) = self.hit(path, &text, readable, &setting) {
            return summary;
        }
        let job = Job {
            at: 0,
            text,
            readable,
            setting,
        };
        if let Some(summary) = job.source(path).and_then(|s| host.stored(&s)) {
            return self.hold(path, job, summary);
        }
        let summary = summary_from(path, &job.text, &job.setting, self.parses.as_deref());
        self.keep(host, path, job, summary)
    }

    /// The summary the cache holds of the file at `path` with this text and
    /// setting.
    fn hit(
        &mut self,
        path: &Path,
        text: &str,
        readable: bool,
        setting: &Setting,
    ) -> Option<FileSummary> {
        let entry = self.entries.get_mut(path)?;
        if entry.text != text || !entry.setting.is(setting) {
            return None;
        }
        entry.used = true;
        entry.readable = readable;
        Some(entry.summary.clone())
    }

    /// Files a worker's result; its panic goes on in this thread.
    fn take(
        &mut self,
        host: &mut dyn WorkspaceHost,
        paths: &[PathBuf],
        summaries: &mut [Option<FileSummary>],
        done: Done,
    ) {
        match done.result {
            Ok((summary, job)) => {
                summaries[done.at] = Some(self.keep(host, &paths[done.at], job, summary));
            }
            Err(panic) => resume_unwind(panic),
        }
    }

    /// Counts a computed summary, offers it to the host's store, and holds it.
    fn keep(
        &mut self,
        host: &mut dyn WorkspaceHost,
        path: &Path,
        job: Job,
        summary: FileSummary,
    ) -> FileSummary {
        self.summarized += 1;
        if let Some(source) = job.source(path) {
            host.store(&source, &summary);
        }
        self.hold(path, job, summary)
    }

    /// Holds a summary with what it came from, unless the cache is forgetful.
    fn hold(&mut self, path: &Path, job: Job, summary: FileSummary) -> FileSummary {
        if self.forgetful {
            return summary;
        }
        self.entries.insert(
            path.to_path_buf(),
            Entry {
                text: job.text,
                readable: job.readable,
                setting: job.setting,
                summary: summary.clone(),
                used: true,
            },
        );
        summary
    }
}

/// Summarizes the jobs of `queue` until it closes.
fn work(
    paths: &[PathBuf],
    queue: &Mutex<Receiver<Job>>,
    done: &Sender<Done>,
    parses: Option<&Parses>,
) {
    loop {
        // The lock is held while waiting, not while summarizing.
        let job = queue.lock().unwrap_or_else(PoisonError::into_inner).recv();
        let Ok(job) = job else {
            return;
        };
        let (at, bytes) = (job.at, job.text.len());
        // The panic is handed on: a worker that just died would leave the
        // caller waiting for room that never comes.
        let result = catch_unwind(AssertUnwindSafe(|| {
            let summary = summary_from(&paths[job.at], &job.text, &job.setting, parses);
            (summary, job)
        }));
        if done.send(Done { at, bytes, result }).is_err() {
            return;
        }
    }
}

/// The summary of the file at `path` whose text is `text` as the host gave it;
/// its parse goes to `parses`.
pub(super) fn summary_from(
    path: &Path,
    text: &str,
    setting: &Setting,
    parses: Option<&Parses>,
) -> FileSummary {
    let registry = &setting.registry;
    let (_, text) = split_bom(text);
    let text = normalize_line_endings(text);
    let file = Analyzed::new(&text, registry);
    let summary = summary_of(path, &file, setting);
    if let Some(parses) = parses {
        parses.keep(path, text.len(), registry, file.parsed);
    }
    summary
}

/// The summary of the file at `path`, analyzed with the registry of `setting`.
pub(super) fn summary_of(path: &Path, file: &Analyzed, setting: &Setting) -> FileSummary {
    let Analyzed { parsed, model } = file;
    summarize(path, parsed, model, &setting.registry, &setting.env)
}

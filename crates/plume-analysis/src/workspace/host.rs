//! File access for the workspace: the trait the workspace reads through and
//! an in-memory host for tests.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use plume_signatures::Registry;

use crate::summary::FileSummary;

/// What the summary of a file is made of: two equal sources have equal
/// summaries.
#[derive(Debug, Clone, Copy)]
pub struct Source<'a> {
    /// The file, absolute and normalized.
    pub path: &'a Path,
    /// Its text as [`WorkspaceHost::read`] gave it.
    pub text: &'a str,
    /// The registry it is parsed with.
    pub registry: &'a Arc<Registry>,
    /// Its [`WorkspaceHost::env`].
    pub env: &'a BTreeMap<String, String>,
}

/// Everything the workspace needs from the outside world. The CLI implements
/// it over the file system; tests use [`MemoryHost`].
pub trait WorkspaceHost {
    /// The text of a file, decoded lossily; `None` when it is missing or
    /// unreadable.
    fn read(&mut self, path: &Path) -> Option<String>;
    /// Whether `path` is a regular file. A path the host can't check (below
    /// a directory it may not search) counts as one that exists but can't be
    /// read.
    fn is_file(&mut self, path: &Path) -> bool;
    /// The direct children of a directory, sorted; empty when `path` is
    /// missing or not a directory, `None` when it may be a directory but
    /// can't be listed.
    fn list_dir(&mut self, path: &Path) -> Option<Vec<PathBuf>>;
    /// The files below `path`, sorted, or `path` itself when it is a file:
    /// hidden entries below it are left out and symlinked directories
    /// aren't entered. The flag is `false` when a directory couldn't be
    /// listed.
    fn files_below(&mut self, path: &Path) -> (Vec<PathBuf>, bool);
    /// The directory `path` with every symlink on the way resolved; `None`
    /// when that can't be done.
    fn real_path(&mut self, path: &Path) -> Option<PathBuf>;
    /// The registry the file is parsed with.
    fn registry(&mut self, path: &Path) -> Arc<Registry>;
    /// The environment variables whose values the file's project promises,
    /// by name; empty when it promises none.
    fn env(&mut self, path: &Path) -> Arc<BTreeMap<String, String>>;
    /// The interpreter's `auto_path`; empty when unknown.
    fn default_auto_path(&mut self) -> Vec<PathBuf>;
    /// The summary that an earlier build, of this run or another, gave
    /// [`WorkspaceHost::store`] for an equal source. A host that keeps none
    /// (the default) has every file summarized.
    fn stored(&mut self, _source: &Source<'_>) -> Option<FileSummary> {
        None
    }
    /// Offers the summary of a source that was just made.
    fn store(&mut self, _source: &Source<'_>, _summary: &FileSummary) {}
}

/// A host over files held in memory, recording what the workspace reads.
#[derive(Debug, Clone)]
pub struct MemoryHost {
    files: BTreeMap<PathBuf, String>,
    registry: Arc<Registry>,
    reads: Vec<PathBuf>,
    stats: Vec<PathBuf>,
    listings: Vec<PathBuf>,
    auto_path: Vec<PathBuf>,
    auto_path_calls: usize,
    unreadable: Vec<PathBuf>,
    env: Arc<BTreeMap<String, String>>,
}

impl MemoryHost {
    /// A host with these `(path, text)` files and the bundled registry.
    #[must_use]
    pub fn new(files: &[(&str, &str)]) -> MemoryHost {
        MemoryHost::sharing(files, Arc::new(Registry::bundled()))
    }

    /// A host with these `(path, text)` files and a registry that exists
    /// already, so that building one doesn't parse the bundled signatures.
    #[must_use]
    pub fn sharing(files: &[(&str, &str)], registry: Arc<Registry>) -> MemoryHost {
        MemoryHost {
            files: files
                .iter()
                .map(|(path, text)| (PathBuf::from(path), (*text).to_owned()))
                .collect(),
            registry,
            reads: Vec::new(),
            stats: Vec::new(),
            listings: Vec::new(),
            auto_path: Vec::new(),
            auto_path_calls: 0,
            unreadable: Vec::new(),
            env: Arc::default(),
        }
    }

    /// The same host with another registry.
    #[must_use]
    pub fn with_registry(mut self, registry: Arc<Registry>) -> MemoryHost {
        self.registry = registry;
        self
    }

    /// The same host whose [`env`](WorkspaceHost::env) gives every file
    /// these variables (none by default).
    #[must_use]
    pub fn with_env(mut self, env: &[(&str, &str)]) -> MemoryHost {
        self.env = Arc::new(
            env.iter()
                .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
                .collect(),
        );
        self
    }

    /// The same host whose [`default_auto_path`](WorkspaceHost::default_auto_path)
    /// returns these directories (empty by default).
    #[must_use]
    pub fn with_auto_path(mut self, dirs: &[&str]) -> MemoryHost {
        self.auto_path = dirs.iter().map(PathBuf::from).collect();
        self
    }

    /// The same host with these directories unreadable, as a directory
    /// plume may neither list nor search is: listing one, or a directory
    /// below it, fails, and a path below one may be a file but can't be
    /// read. Each still appears in its parent's listing.
    #[must_use]
    pub fn with_unreadable(mut self, dirs: &[&str]) -> MemoryHost {
        self.unreadable = dirs.iter().map(PathBuf::from).collect();
        self
    }

    /// Writes the file at `path`.
    pub fn set(&mut self, path: &str, text: &str) {
        self.files.insert(PathBuf::from(path), text.to_owned());
    }

    /// Deletes the file at `path`.
    pub fn remove(&mut self, path: &str) {
        self.files.remove(Path::new(path));
    }

    /// Whether `path` is an unreadable directory or below one.
    fn in_unreadable(&self, path: &Path) -> bool {
        self.unreadable.iter().any(|dir| path.starts_with(dir))
    }

    /// Whether `path` is strictly below an unreadable directory.
    fn below_unreadable(&self, path: &Path) -> bool {
        self.unreadable
            .iter()
            .any(|dir| path != dir && path.starts_with(dir))
    }

    /// Every path `read` was called with, in order.
    #[must_use]
    pub fn reads(&self) -> Vec<PathBuf> {
        self.reads.clone()
    }

    /// Every path `is_file` was called with, in order.
    #[must_use]
    pub fn stats(&self) -> Vec<PathBuf> {
        self.stats.clone()
    }

    /// Every path `list_dir` was called with, in order.
    #[must_use]
    pub fn listings(&self) -> Vec<PathBuf> {
        self.listings.clone()
    }

    /// How many times `default_auto_path` was called.
    #[must_use]
    pub fn auto_path_calls(&self) -> usize {
        self.auto_path_calls
    }
}

impl WorkspaceHost for MemoryHost {
    fn read(&mut self, path: &Path) -> Option<String> {
        self.reads.push(path.to_path_buf());
        if self.below_unreadable(path) {
            return None;
        }
        self.files.get(path).cloned()
    }

    fn is_file(&mut self, path: &Path) -> bool {
        self.stats.push(path.to_path_buf());
        self.files.contains_key(path) || self.below_unreadable(path)
    }

    fn list_dir(&mut self, path: &Path) -> Option<Vec<PathBuf>> {
        self.listings.push(path.to_path_buf());
        if self.in_unreadable(path) {
            return None;
        }
        let mut children = BTreeSet::new();
        for file in self.files.keys().chain(&self.unreadable) {
            let Ok(rest) = file.strip_prefix(path) else {
                continue;
            };
            if let Some(first) = rest.components().next() {
                children.insert(path.join(first));
            }
        }
        Some(children.into_iter().collect())
    }

    fn files_below(&mut self, path: &Path) -> (Vec<PathBuf>, bool) {
        self.listings.push(path.to_path_buf());
        let complete =
            !self.in_unreadable(path) && !self.unreadable.iter().any(|dir| dir.starts_with(path));
        let files = self
            .files
            .keys()
            .filter(|file| {
                file.strip_prefix(path).is_ok_and(|rest| {
                    !rest
                        .components()
                        .any(|part| part.as_os_str().to_string_lossy().starts_with('.'))
                }) && !self.in_unreadable(file)
            })
            .cloned()
            .collect();
        (files, complete)
    }

    /// There are no symlinks in memory.
    fn real_path(&mut self, _path: &Path) -> Option<PathBuf> {
        None
    }

    fn registry(&mut self, _path: &Path) -> Arc<Registry> {
        Arc::clone(&self.registry)
    }

    fn env(&mut self, _path: &Path) -> Arc<BTreeMap<String, String>> {
        Arc::clone(&self.env)
    }

    fn default_auto_path(&mut self) -> Vec<PathBuf> {
        self.auto_path_calls += 1;
        self.auto_path.clone()
    }
}

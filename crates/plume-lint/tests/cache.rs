//! A workspace rebuilt through a summary cache gives every file the
//! findings a fresh build gives: each row builds a `before` workspace, then
//! an `after` one through the same cache, and lints every workspace file of
//! `after` with the contexts of that rebuild and of a build from nothing.
//!
//! The files under `/w/` are the workspace files (root `/w`); `/pkgs` is
//! the package path.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use plume_analysis::testing::MemoryHost;
use plume_analysis::{
    FileSummary, Source, SummaryCache, Workspace, WorkspaceHost, WorkspaceOptions,
};
use plume_lint::{Diagnostic, LintOptions, lint_in};
use plume_signatures::Registry;

mod common;

use common::{Files, ROWS};

/// The workspace of `files`, built through `cache` when there is one.
fn build(files: Files, registry: &Arc<Registry>, cache: Option<&mut SummaryCache>) -> Workspace {
    let mut host = MemoryHost::new(files).with_registry(Arc::clone(registry));
    build_on(&mut host, files, cache)
}

/// [`build`] on a `host` that has the files.
fn build_on(
    host: &mut dyn WorkspaceHost,
    files: Files,
    cache: Option<&mut SummaryCache>,
) -> Workspace {
    let workspace_files: Vec<PathBuf> = files
        .iter()
        .filter(|(path, _)| path.starts_with("/w/"))
        .map(|(path, _)| PathBuf::from(path))
        .collect();
    let options = WorkspaceOptions {
        roots: vec![PathBuf::from("/w")],
        package_paths: vec![PathBuf::from("/pkgs")],
        checked: None,
        jobs: None,
        ignored: Vec::new(),
        unlisted: false,
    };
    match cache {
        Some(cache) => Workspace::build_cached(host, &workspace_files, &options, cache),
        None => Workspace::build(host, &workspace_files, &options),
    }
}

/// The summaries that a [`StoringHost`] was given, written out, by path and
/// text, and how many of them it gave back.
#[derive(Default)]
struct Stored {
    summaries: HashMap<(PathBuf, String), String>,
    found: usize,
}

/// A host that keeps summaries from one build to the next as `plume check`
/// keeps them on disk.
struct StoringHost<'a> {
    host: MemoryHost,
    stored: &'a mut Stored,
}

impl WorkspaceHost for StoringHost<'_> {
    fn read(&mut self, path: &Path) -> Option<String> {
        self.host.read(path)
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
        let key = (source.path.to_owned(), source.text.to_owned());
        let summary = self.stored.summaries.get(&key)?;
        self.stored.found += 1;
        Some(serde_json::from_str(summary).unwrap())
    }
    fn store(&mut self, source: &Source<'_>, summary: &FileSummary) {
        let key = (source.path.to_owned(), source.text.to_owned());
        let summary = serde_json::to_string(summary).unwrap();
        self.stored.summaries.insert(key, summary);
    }
}

/// The findings of every workspace file of `files`, by path.
fn findings(
    files: Files,
    workspace: &Workspace,
    registry: &Registry,
) -> Vec<(&'static str, Vec<Diagnostic>)> {
    files
        .iter()
        .filter(|(path, _)| path.starts_with("/w/"))
        .map(|(path, text)| {
            let context = workspace.context(Path::new(path));
            let found = lint_in(text, registry, &LintOptions::default(), &context);
            (*path, found)
        })
        .collect()
}

#[test]
fn a_cached_rebuild_gives_the_findings_of_a_fresh_build() {
    let registry = Arc::new(Registry::bundled());
    // The rows whose change shows in the findings: the table must not
    // compare empty lists with empty lists.
    let mut changed = Vec::new();
    for (what, before, after) in ROWS {
        let mut cache = SummaryCache::new();
        let first = build(before, &registry, Some(&mut cache));
        let rebuilt = build(after, &registry, Some(&mut cache));
        let fresh = build(after, &registry, None);
        let cached = findings(after, &rebuilt, &registry);
        assert_eq!(cached, findings(after, &fresh, &registry), "{what}");
        let earlier = findings(before, &first, &registry);
        let all = |found: &[(&str, Vec<Diagnostic>)]| -> Vec<Diagnostic> {
            found.iter().flat_map(|(_, d)| d.clone()).collect()
        };
        if all(&earlier) != all(&cached) {
            changed.push(*what);
        }
    }
    let expected: Vec<&str> = ROWS[1..].iter().map(|(what, _, _)| *what).collect();
    assert_eq!(changed, expected);
}

#[test]
fn a_build_from_stored_summaries_gives_the_findings_of_a_fresh_one() {
    let registry = Arc::new(Registry::bundled());
    for (what, before, after) in ROWS {
        let mut stored = Stored::default();
        for files in [before, after, after] {
            let mut host = StoringHost {
                host: MemoryHost::new(files).with_registry(Arc::clone(&registry)),
                stored: &mut stored,
            };
            let rebuilt = build_on(&mut host, files, None);
            let fresh = build(files, &registry, None);
            assert_eq!(
                findings(files, &rebuilt, &registry),
                findings(files, &fresh, &registry),
                "{what}"
            );
        }
        // The last build made no summary of its own.
        let made = stored.summaries.len();
        let mut host = StoringHost {
            host: MemoryHost::new(after).with_registry(Arc::clone(&registry)),
            stored: &mut stored,
        };
        let mut cache = SummaryCache::new();
        build_on(&mut host, after, Some(&mut cache));
        assert_eq!(cache.summarized(), 0, "{what}");
        assert_eq!(stored.summaries.len(), made, "{what}");
        assert!(stored.found > 0, "{what}");
    }
}

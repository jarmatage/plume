//! The summary cache: a workspace build through a [`SummaryCache`]
//! summarizes a file only when its text or its registry is new, wherever
//! the build reads the file (a workspace file, a file reached by `source`,
//! an external `pkgIndex.tcl`).

use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use plume_analysis::testing::{MemoryHost, summary_of, workers_started};
use plume_analysis::{SummaryCache, Workspace, WorkspaceOptions};
use plume_signatures::Registry;

const MAIN: &str = "source lib.tcl\nsource /ext/x.tcl\npackage require foo\n";
const FOO_INDEX: &str = "package ifneeded foo 1.0 [list source [file join $dir foo.tcl]]\n";

/// A workspace under `/w` with `main` as its `main.tcl` and `lib` as its
/// `lib.tcl`; `main.tcl` reaches `/ext/x.tcl` by `source` and
/// `/pkgs/foo/foo.tcl` through the package path `/pkgs`.
fn files<'a>(main: &'a str, lib: &'a str) -> Vec<(&'a str, &'a str)> {
    vec![
        ("/w/main.tcl", main),
        ("/w/lib.tcl", lib),
        ("/w/other.tcl", "proc other {} {}\n"),
        ("/ext/x.tcl", "proc x {} {}\n"),
        ("/pkgs/foo/pkgIndex.tcl", FOO_INDEX),
        ("/pkgs/foo/foo.tcl", "proc foo::f {} {}\n"),
    ]
}

/// Builds the workspace of the `files` under `/w` through `cache`, parsed
/// with `registry`.
fn build(files: &[(&str, &str)], registry: &Arc<Registry>, cache: &mut SummaryCache) -> Workspace {
    let mut host = MemoryHost::new(files).with_registry(Arc::clone(registry));
    let workspace_files: Vec<PathBuf> = files
        .iter()
        .map(|(path, _)| PathBuf::from(path))
        .filter(|path| path.starts_with("/w"))
        .collect();
    let options = WorkspaceOptions {
        roots: vec![PathBuf::from("/w")],
        package_paths: vec![PathBuf::from("/pkgs")],
        checked: None,
        jobs: None,
        ignored: Vec::new(),
        unlisted: false,
    };
    Workspace::build_cached(&mut host, &workspace_files, &options, cache)
}

/// With `jobs` 1 the calling thread summarizes every file.
#[test]
fn one_job_starts_no_worker() {
    let files = files(MAIN, "proc lib {} {}\n");
    let workers = |jobs| {
        let paths: Vec<PathBuf> = files.iter().map(|(path, _)| path.into()).collect();
        let options = WorkspaceOptions {
            roots: vec![PathBuf::from("/w")],
            jobs: NonZeroUsize::new(jobs),
            ..WorkspaceOptions::default()
        };
        let mut cache = SummaryCache::new();
        Workspace::build_cached(&mut MemoryHost::new(&files), &paths, &options, &mut cache);
        assert_eq!(cache.summarized(), files.len());
        workers_started(&cache)
    };
    assert_eq!(workers(1), 0);
    assert!(workers(4) > 0);
}

#[test]
fn an_unchanged_file_is_summarized_once() {
    let registry = Arc::new(Registry::bundled());
    let mut cache = SummaryCache::new();
    let lib = "proc lib {} {}\n";
    let workspace = build(&files(MAIN, lib), &registry, &mut cache);
    // Three workspace files, the sourced file, the index and the package's file.
    assert_eq!(cache.summarized(), 6);
    assert!(summary_of(&workspace, Path::new("/ext/x.tcl")).is_some());
    assert!(summary_of(&workspace, Path::new("/pkgs/foo/foo.tcl")).is_some());

    // Nothing changed: the external file and the external index included.
    build(&files(MAIN, lib), &registry, &mut cache);
    assert_eq!(cache.summarized(), 6);

    // One changed file is one summary, and the build sees the new text.
    let workspace = build(&files(MAIN, "proc lib {a} {}\n"), &registry, &mut cache);
    assert_eq!(cache.summarized(), 7);
    let lib = summary_of(&workspace, Path::new("/w/lib.tcl")).unwrap();
    assert_eq!(lib.procs[0].params.as_ref().map(Vec::len), Some(1));

    // The old text again is a change too: one entry per path.
    build(&files(MAIN, "proc lib {} {}\n"), &registry, &mut cache);
    assert_eq!(cache.summarized(), 8);
}

#[test]
fn a_change_summarizes_one_file_whatever_the_size_of_the_workspace() {
    let registry = Arc::new(Registry::bundled());
    let names: Vec<String> = (0..200).map(|i| format!("/w/f{i}.tcl")).collect();
    let texts: Vec<String> = (0..200).map(|i| format!("proc p{i} {{}} {{}}\n")).collect();
    let mut files: Vec<(&str, &str)> = names
        .iter()
        .zip(&texts)
        .map(|(name, text)| (name.as_str(), text.as_str()))
        .collect();
    let mut cache = SummaryCache::new();
    build(&files, &registry, &mut cache);
    assert_eq!(cache.summarized(), 200);
    files[117].1 = "proc changed {} {}\n";
    build(&files, &registry, &mut cache);
    assert_eq!(cache.summarized(), 201);
}

#[test]
fn another_registry_summarizes_every_file_again() {
    let registry = Arc::new(Registry::bundled());
    let mut cache = SummaryCache::new();
    let files = files(MAIN, "proc lib {} {}\n");
    build(&files, &registry, &mut cache);
    assert_eq!(cache.summarized(), 6);
    // An equal registry at another address is another registry.
    build(&files, &Arc::new(Registry::bundled()), &mut cache);
    assert_eq!(cache.summarized(), 12);
}

/// The variables are compared by value: a host makes a new table when its
/// config is read again.
#[test]
fn another_environment_summarizes_every_file_again() {
    let registry = Arc::new(Registry::bundled());
    let mut cache = SummaryCache::new();
    let files = [
        ("/w/main.tcl", "source $::env(DIR)/lib.tcl\n"),
        ("/w/a/lib.tcl", "proc a {} {}\n"),
        ("/w/b/lib.tcl", "proc b {} {}\n"),
    ];
    let mut build = |dir: &str| {
        Workspace::build_cached(
            &mut MemoryHost::new(&files)
                .with_registry(Arc::clone(&registry))
                .with_env(&[("DIR", dir)]),
            &files.map(|(path, _)| PathBuf::from(path)),
            &WorkspaceOptions::default(),
            &mut cache,
        );
        cache.summarized()
    };
    assert_eq!(build("/w/a"), 3);
    assert_eq!(build("/w/a"), 3);
    assert_eq!(build("/w/b"), 6);
}

#[test]
fn a_file_the_last_build_did_not_read_is_forgotten() {
    let registry = Arc::new(Registry::bundled());
    let mut cache = SummaryCache::new();
    let all = files(MAIN, "proc lib {} {}\n");
    build(&all, &registry, &mut cache);
    assert_eq!(cache.summarized(), 6);
    // Without `main.tcl` nothing reaches the three external files.
    build(&all[1..], &registry, &mut cache);
    assert_eq!(cache.summarized(), 6);
    build(&all, &registry, &mut cache);
    assert_eq!(cache.summarized(), 10);
}

#[test]
fn an_unreadable_index_stays_unreadable_through_the_cache() {
    let registry = Arc::new(Registry::bundled());
    let mut cache = SummaryCache::new();
    let files = [("/w/main.tcl", "package require nosuch\n")];
    let missing = |cache: &mut SummaryCache| {
        let mut host = MemoryHost::new(&files)
            .with_registry(Arc::clone(&registry))
            .with_unreadable(&["/pkgs/locked"]);
        let options = WorkspaceOptions {
            roots: vec![PathBuf::from("/w")],
            package_paths: vec![PathBuf::from("/pkgs")],
            checked: None,
            jobs: None,
            ignored: Vec::new(),
            unlisted: false,
        };
        let workspace =
            Workspace::build_cached(&mut host, &[PathBuf::from("/w/main.tcl")], &options, cache);
        workspace.missing_packages(Path::new("/w/main.tcl")).len()
    };
    // The package may be in the index that can't be read,
    // on the first build and on the cached one.
    assert_eq!(missing(&mut cache), 0);
    assert_eq!(missing(&mut cache), 0);
}

//! What [`Workspace::update`] reads: the files it is given and no others,
//! with no stat and no listing unless what links the files changed, counted
//! through [`MemoryHost`].

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use plume_analysis::testing::{MemoryHost, summary_of};
use plume_analysis::{
    Navigation, Referent, SummaryCache, Updated, Workspace, WorkspaceOptions, analyze, parse_source,
};
use plume_signatures::Registry;

const MAIN: &str = "source lib.tcl\npackage require foo\nproc main {} {\n    lib\n}\n";
const LIB: &str = "proc lib {} {\n    puts one\n}\n";
const FOO_INDEX: &str = "package ifneeded foo 1.0 [list source [file join $dir foo.tcl]]\n";
const BAR_INDEX: &str = "package ifneeded bar 1.0 [list source [file join $dir bar.tcl]]\n";

/// A workspace under `/w` whose `main.tcl` sources `lib.tcl` and requires
/// `foo` from the package path `/pkgs`.
struct Setup {
    host: MemoryHost,
    cache: SummaryCache,
    workspace: Workspace,
}

fn options(checked: Option<Vec<PathBuf>>) -> WorkspaceOptions {
    WorkspaceOptions {
        roots: vec![PathBuf::from("/w")],
        package_paths: vec![PathBuf::from("/pkgs")],
        checked,
        jobs: None,
        ignored: Vec::new(),
        unlisted: false,
    }
}

const WORKSPACE_FILES: [&str; 3] = ["/w/main.tcl", "/w/lib.tcl", "/w/other.tcl"];

fn host() -> MemoryHost {
    MemoryHost::new(&[
        ("/w/main.tcl", MAIN),
        ("/w/lib.tcl", LIB),
        ("/w/other.tcl", "proc other {} {}\n"),
        ("/ext/x.tcl", "proc x {} {}\n"),
        ("/pkgs/foo/pkgIndex.tcl", FOO_INDEX),
        ("/pkgs/foo/foo.tcl", "proc foo::f {} {}\n"),
        ("/pkgs/bar/pkgIndex.tcl", BAR_INDEX),
        ("/pkgs/bar/bar.tcl", "proc bar::b {} {}\n"),
    ])
}

fn setup() -> Setup {
    let mut host = host();
    let mut cache = SummaryCache::new();
    let files: Vec<PathBuf> = WORKSPACE_FILES.iter().map(PathBuf::from).collect();
    let workspace = Workspace::build_cached(&mut host, &files, &options(None), &mut cache);
    Setup {
        host,
        cache,
        workspace,
    }
}

/// What one update read and made of what it read.
struct Counts {
    updated: Option<Updated>,
    reads: Vec<PathBuf>,
    stats: Vec<PathBuf>,
    listings: Vec<PathBuf>,
    summarized: usize,
}

impl Setup {
    /// Writes `text` to `path` and updates the workspace for it.
    fn edit(&mut self, path: &str, text: &str) -> Counts {
        self.host.set(path, text);
        self.update(&[path])
    }

    fn update(&mut self, paths: &[&str]) -> Counts {
        let (reads, stats, listings) = (
            self.host.reads().len(),
            self.host.stats().len(),
            self.host.listings().len(),
        );
        let summarized = self.cache.summarized();
        let paths: Vec<PathBuf> = paths.iter().map(PathBuf::from).collect();
        let updated = self
            .workspace
            .update(&mut self.host, &mut self.cache, &paths);
        Counts {
            updated,
            reads: self.host.reads().split_off(reads),
            stats: self.host.stats().split_off(stats),
            listings: self.host.listings().split_off(listings),
            summarized: self.cache.summarized() - summarized,
        }
    }
}

/// Edits that leave what links the files as it was.
#[test]
fn an_edit_that_links_nothing_new_reads_the_edited_file_alone() {
    for (what, path, text) in [
        (
            "a proc body",
            "/w/lib.tcl",
            "proc lib {} {\n    puts two\n}\n",
        ),
        (
            "a proc added",
            "/w/lib.tcl",
            "proc lib {} {}\nproc more {a} {}\n",
        ),
        (
            "a line before the source and the require",
            "/w/main.tcl",
            "# a comment\nsource lib.tcl\npackage require foo\nproc main {} {\n    lib\n}\n",
        ),
        (
            "the source and the require swapped",
            "/w/main.tcl",
            "package require foo\nsource lib.tcl\n",
        ),
        (
            "a file of a required package",
            "/pkgs/foo/foo.tcl",
            "proc foo::f {x} {}\n",
        ),
    ] {
        let mut setup = setup();
        let counts = setup.edit(path, text);
        assert_eq!(
            counts.updated,
            Some(Updated {
                changed: vec![PathBuf::from(path)],
                rebuilt: false,
                redefined: false,
                // The swap drops `proc main` too.
                procs: ["a proc added", "the source and the require swapped"].contains(&what),
            }),
            "{what}"
        );
        assert_eq!(counts.reads, [PathBuf::from(path)], "{what}");
        assert_eq!(counts.stats, [] as [PathBuf; 0], "{what}");
        assert_eq!(counts.listings, [] as [PathBuf; 0], "{what}");
        assert_eq!(counts.summarized, 1, "{what}");
        // The workspace holds the new summary.
        assert!(summary_of(&setup.workspace, Path::new(path)).is_some());
    }
}

#[test]
fn a_text_that_is_the_one_held_changes_nothing() {
    let mut setup = setup();
    let counts = setup.update(&["/w/lib.tcl", "/w/main.tcl"]);
    assert_eq!(
        counts.updated,
        Some(Updated {
            changed: Vec::new(),
            rebuilt: false,
            redefined: false,
            procs: false,
        })
    );
    assert_eq!(counts.summarized, 0);
}

/// Edits that change a `source` target or a `package require`.
#[test]
fn an_edit_that_changes_what_links_reads_nothing_it_read_before_but_the_file() {
    for (what, text, reached) in [
        ("a source target", "source /ext/x.tcl\n", "/ext/x.tcl"),
        ("a require", "package require bar\n", "/pkgs/bar/bar.tcl"),
    ] {
        let mut setup = setup();
        let before: HashSet<PathBuf> = setup.host.reads().into_iter().collect();
        let counts = setup.edit("/w/main.tcl", text);
        assert_eq!(
            counts.updated,
            Some(Updated {
                changed: vec![PathBuf::from("/w/main.tcl")],
                rebuilt: true,
                redefined: false,
                procs: true,
            }),
            "{what}"
        );
        let again: Vec<&PathBuf> = counts
            .reads
            .iter()
            .filter(|path| before.contains(*path))
            .collect();
        assert_eq!(again, [Path::new("/w/main.tcl")], "{what}");
        assert_eq!(
            setup.workspace.visible(Path::new("/w/main.tcl")),
            [PathBuf::from(reached), PathBuf::from("/w/main.tcl")],
            "{what}"
        );
    }
}

#[test]
fn a_path_the_workspace_does_not_hold_or_cannot_be_read_is_not_updated() {
    let mut setup = setup();
    setup.host.set("/w/new.tcl", "");
    assert_eq!(setup.update(&["/w/new.tcl"]).updated, None);
    // An index the search read, which no edge reaches.
    assert_eq!(setup.update(&["/pkgs/bar/pkgIndex.tcl"]).updated, None);
    // A file that is gone, with one that changed beside it: neither is
    // taken.
    setup.host.remove("/w/lib.tcl");
    setup.host.set("/w/other.tcl", "proc other {a} {}\n");
    let counts = setup.update(&["/w/other.tcl", "/w/lib.tcl"]);
    assert_eq!(counts.updated, None);
    assert_eq!(counts.summarized, 0);
}

/// A build for some checked files may leave others without a summary.
#[test]
fn a_workspace_built_for_checked_files_is_not_updated() {
    let mut setup = setup();
    let files: Vec<PathBuf> = WORKSPACE_FILES.iter().map(PathBuf::from).collect();
    let checked = Some(vec![PathBuf::from("/w/lib.tcl")]);
    setup.workspace =
        Workspace::build_cached(&mut setup.host, &files, &options(checked), &mut setup.cache);
    assert_eq!(setup.update(&["/w/lib.tcl"]).updated, None);
}

/// Navigation matches a `source` word with the graph's edges by their
/// ranges, which an update moves.
#[test]
fn a_source_that_moved_still_leads_to_its_file() {
    let mut setup = setup();
    let text = "# a comment\n\nsource lib.tcl\npackage require foo\n";
    assert!(setup.edit("/w/main.tcl", text).updated.is_some());
    let registry = Registry::bundled();
    let parsed = parse_source(text, &registry);
    let model = analyze(&parsed, &registry);
    let navigation = Navigation {
        model: &model,
        registry: &registry,
        path: Some(Path::new("/w/main.tcl")),
        workspace: Some(&setup.workspace),
    };
    let at = u32::try_from(text.find("lib.tcl").unwrap()).unwrap();
    let named = navigation.named_at(at.into()).unwrap();
    assert_eq!(
        named.referent,
        Referent::Source(vec![PathBuf::from("/w/lib.tcl")])
    );
}

/// A lookup abstains where an index can't be read, and a
/// rebuild, which doesn't read the index again, still knows that.
#[test]
fn a_rebuild_remembers_an_index_that_could_not_be_read() {
    let mut setup = setup();
    setup.host = host().with_unreadable(&["/pkgs/locked"]);
    let files: Vec<PathBuf> = WORKSPACE_FILES.iter().map(PathBuf::from).collect();
    setup.cache = SummaryCache::new();
    setup.host.set("/w/main.tcl", "package require nosuch\n");
    setup.workspace =
        Workspace::build_cached(&mut setup.host, &files, &options(None), &mut setup.cache);
    let main = Path::new("/w/main.tcl");
    assert_eq!(setup.workspace.missing_packages(main), []);
    let counts = setup.edit("/w/main.tcl", "package require nosuch_either\n");
    assert!(counts.updated.is_some_and(|updated| updated.rebuilt));
    assert_eq!(setup.workspace.missing_packages(main), []);
}

//! A workspace brought up to date by [`Workspace::update`] gives what a
//! fresh build gives: after each change, every file has the findings,
//! `visible`, `roots_of`, `missing_sources` and `missing_packages` of a
//! workspace built from nothing. Where `update` gives `None`, the workspace
//! is built again, as the language server does.
//!
//! The files under `/w/` are the workspace files (root `/w`); `/pkgs` is
//! the package path.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use plume_analysis::testing::{MemoryHost, summary_of};
use plume_analysis::{SummaryCache, Updated, Workspace, WorkspaceOptions};
use plume_lint::{LintOptions, lint_in};
use plume_signatures::Registry;
use proptest::prelude::*;

mod common;

use common::ROWS;

/// The files on disk, by path.
type Texts = BTreeMap<String, String>;

/// A workspace that is kept up to date with its files.
struct Kept {
    texts: Texts,
    registry: Arc<Registry>,
    host: MemoryHost,
    cache: SummaryCache,
    workspace: Workspace,
}

/// A host over `texts`.
fn host(texts: &Texts, registry: &Arc<Registry>) -> MemoryHost {
    let files: Vec<(&str, &str)> = texts
        .iter()
        .map(|(path, text)| (path.as_str(), text.as_str()))
        .collect();
    MemoryHost::new(&files).with_registry(Arc::clone(registry))
}

fn build(texts: &Texts, host: &mut MemoryHost, cache: Option<&mut SummaryCache>) -> Workspace {
    let files: Vec<PathBuf> = texts
        .keys()
        .filter(|path| path.starts_with("/w/"))
        .map(PathBuf::from)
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
        Some(cache) => Workspace::build_cached(host, &files, &options, cache),
        None => Workspace::build(host, &files, &options),
    }
}

/// What the workspace says of each file of `texts`.
fn answers(texts: &Texts, workspace: &Workspace, registry: &Registry) -> Vec<String> {
    texts
        .iter()
        .map(|(path, text)| {
            let at = Path::new(path);
            let context = workspace.context(at);
            format!(
                "{path}\n findings {:?}\n visible {:?}\n roots {:?}\n missing sources {:?}\n \
                 missing packages {:?}",
                lint_in(text, registry, &LintOptions::default(), &context),
                workspace.visible(at),
                workspace.roots_of(at),
                workspace.missing_sources(at),
                workspace.missing_packages(at),
            )
        })
        .collect()
}

impl Kept {
    fn new(texts: Texts, registry: Arc<Registry>) -> Kept {
        let mut host = host(&texts, &registry);
        let mut cache = SummaryCache::new();
        let workspace = build(&texts, &mut host, Some(&mut cache));
        Kept {
            texts,
            registry,
            host,
            cache,
            workspace,
        }
    }

    /// Makes the files those of `texts`, updates the workspace for the
    /// ones that differ (else builds it again), and compares it with a
    /// fresh build. What `update` gave.
    fn change(&mut self, texts: Texts, what: &str) -> Option<Updated> {
        let mut paths = Vec::new();
        for (path, text) in &texts {
            if self.texts.get(path) != Some(text) {
                self.host.set(path, text);
                paths.push(PathBuf::from(path));
            }
        }
        for path in self.texts.keys().filter(|path| !texts.contains_key(*path)) {
            self.host.remove(path);
            paths.push(PathBuf::from(path));
        }
        self.texts = texts;
        let updated = self
            .workspace
            .update(&mut self.host, &mut self.cache, &paths);
        if updated.is_none() {
            self.workspace = build(&self.texts, &mut self.host, Some(&mut self.cache));
        }
        let fresh = build(&self.texts, &mut host(&self.texts, &self.registry), None);
        assert_eq!(
            answers(&self.texts, &self.workspace, &self.registry),
            answers(&self.texts, &fresh, &self.registry),
            "{what}: {:#?}",
            self.texts
        );
        updated
    }
}

fn texts(files: common::Files) -> Texts {
    files
        .iter()
        .map(|(path, text)| ((*path).to_owned(), (*text).to_owned()))
        .collect()
}

#[test]
fn an_update_gives_what_a_fresh_build_gives() {
    let registry = Arc::new(Registry::bundled());
    // The rows `update` can't take: a file appears or goes, or a package
    // index that no edge reaches changes.
    let rebuilt_by_the_caller = [
        "a sourced file is deleted",
        "a sourced file appears",
        "a package appears in the workspace",
        "the index of a package on the package path",
    ];
    for (what, before, after) in ROWS {
        let mut kept = Kept::new(texts(before), Arc::clone(&registry));
        let updated = kept.change(texts(after), what);
        assert_eq!(
            updated.is_none(),
            rebuilt_by_the_caller.contains(what),
            "{what}: {updated:?}"
        );
    }
}

/// The calls proc bodies make are indexed once for all contexts, and an
/// update that patches the graph has to keep the index true.
#[test]
fn an_update_follows_the_calls_that_proc_bodies_make() {
    let caller = "source /w/far.tcl\nsource /w/mid.tcl\nproc top {} {mid; puts $v}\n";
    let far = "proc far {} {upvar 2 v w; set w 1}\n";
    let with = |mid: &str| -> Texts {
        [
            ("/w/main.tcl", caller),
            ("/w/far.tcl", far),
            ("/w/mid.tcl", mid),
        ]
        .into_iter()
        .map(|(path, text)| (path.to_owned(), text.to_owned()))
        .collect()
    };
    let calls = with("proc mid {} {far}\n");
    let calls_nothing = with("proc mid {} {}\n");
    let mut kept = Kept::new(calls.clone(), Arc::new(Registry::bundled()));
    let at = Path::new("/w/main.tcl");
    // A context is asked for before each change, so that the index exists.
    let findings = |kept: &Kept| {
        let context = kept.workspace.context(at);
        lint_in(caller, &kept.registry, &LintOptions::default(), &context).len()
    };
    let mut found = vec![findings(&kept)];
    for texts in [calls_nothing, calls] {
        assert!(kept.change(texts, "mid.tcl").is_some_and(|u| !u.rebuilt));
        found.push(findings(&kept));
    }
    assert_eq!(found, [0, 1, 0]);
}

/// The same for what methods call, and for the names that a file gives other
/// commands, which count for files that don't see it.
#[test]
fn an_update_follows_what_methods_call_and_files_rename() {
    let texts = |lib: &str, main: &str| -> Texts {
        [("/w/main.tcl", main), ("/w/lib.tcl", lib)]
            .into_iter()
            .map(|(path, text)| (path.to_owned(), text.to_owned()))
            .collect()
    };
    let class = "proc far {} {uplevel 2 {set v 1}}\n";
    let unseen = "source $::env(X)/lib.tcl\nread\n";
    let own = "proc f {args} {}\nproc my::read {args} {}\n";
    for (main, quiet, loud, redefined) in [
        (
            "source /w/lib.tcl\nproc top {o} {$o m; puts $v}\n",
            format!("{class}oo::class create C {{method m {{}} {{far}}}}\n"),
            format!("{class}oo::class create C {{method m {{}} {{}}}}\n"),
            false,
        ),
        (
            unseen,
            format!("{own}rename f read\n"),
            own.to_owned(),
            true,
        ),
        (
            unseen,
            format!("{own}namespace import -force ::my::*\n"),
            own.to_owned(),
            true,
        ),
    ] {
        let mut kept = Kept::new(texts(&loud, main), Arc::new(Registry::bundled()));
        let findings = |kept: &Kept| {
            let context = kept.workspace.context(Path::new("/w/main.tcl"));
            lint_in(main, &kept.registry, &LintOptions::default(), &context).len()
        };
        let before = findings(&kept);
        for (lib, fewer) in [(&quiet, 1), (&loud, 0)] {
            let updated = kept.change(texts(lib, main), "lib.tcl").unwrap();
            assert_eq!(
                (updated.rebuilt, updated.redefined),
                (false, redefined),
                "{lib}"
            );
            assert_eq!(findings(&kept), before - fewer, "{lib}");
        }
    }
}

/// The names of the procs of every file count for the others.
#[test]
fn an_update_follows_the_names_of_procs() {
    let main = "load_desing\n";
    let with = |lib: &str| -> Texts {
        [("/w/main.tcl", main), ("/w/lib.tcl", lib)]
            .into_iter()
            .map(|(path, text)| (path.to_owned(), text.to_owned()))
            .collect()
    };
    let mut kept = Kept::new(with(""), Arc::new(Registry::bundled()));
    for (lib, procs, found) in [
        ("proc load_design {} {}\n", true, 1),
        ("proc load_design {x} {}\n", false, 1),
        // What links is new: the graph is built again.
        ("proc load_design {} {}\nsource /w/gone.tcl\n", false, 1),
        ("proc load_designs {} {}\nsource /w/gone.tcl\n", true, 0),
        ("proc load_design {} {}\n", true, 1),
        ("# proc load_design {} {}\n", true, 0),
    ] {
        let updated = kept.change(with(lib), lib).unwrap();
        assert_eq!(updated.procs, procs, "{lib}");
        let context = kept.workspace.context(Path::new("/w/main.tcl"));
        let findings = lint_in(main, &kept.registry, &LintOptions::default(), &context);
        assert_eq!(findings.len(), found, "{lib}: {findings:?}");
    }
}

/// The files of the random workspaces; each workspace holds the first four
/// to six.
const PATHS: [&str; 6] = [
    "/w/a.tcl",
    "/w/b.tcl",
    "/pkgs/p/pkgIndex.tcl",
    "/pkgs/p/p.tcl",
    "/w/c.tcl",
    "/w/lib/pkgIndex.tcl",
];

/// The lines of the random files: those that link files, and those that
/// only move the others about or give the rules something to say.
const LINKING: &[&str] = &[
    "source /w/a.tcl",
    "source /w/b.tcl",
    "source /w/c.tcl",
    "source b.tcl",
    "source /pkgs/p/p.tcl",
    "source /w/gone.tcl",
    "namespace eval ns {source /w/b.tcl}",
    "proc load_it {} {source /w/c.tcl}",
    "catch {source /w/gone.tcl}",
    "package require p",
    "package require p 2",
    "package require q",
    "package ifneeded p 1.0 [list source [file join $dir p.tcl]]",
    "package ifneeded p 2.0 [list source [file join $dir gone.tcl]]",
    "package ifneeded q 1.0 {source /w/b.tcl}",
    "lappend auto_path /more",
    "lappend auto_path $elsewhere",
];

const PLAIN: &[&str] = &[
    "",
    "# a comment",
    "package provide p 1.0",
    "package provide q 1.0",
    "proc f {} {}",
    "proc f {x} {}",
    "proc f {x y} {}",
    "f",
    "f 1",
    "f 1 2",
    "f 1 2 3",
    "set g 1",
    "puts $g",
    "load_it",
    // A call that reaches two frames up through another, which the index of
    // callers says.
    "proc far {} {upvar 2 v w; set w 1}",
    "proc mid {} {far}",
    "proc mid {} {}",
    "proc top {} {mid; puts $v}",
    // A bundled command another file may redefine.
    "proc read {args} {}",
    "read",
    "rename f read",
    "interp alias {} read {} f",
    "proc my::read {args} {}",
    "namespace import -force ::my::*",
    // Reach that methods and word bodies pass on.
    "proc mid {} far",
    "proc far {} {uplevel 3 {set v 1}}",
    "oo::class create C {method m {} {far}; constructor {} {uplevel 1 {set v 1}}}",
    "proc mid {} {set o [C new]; $o m}",
    "proc top {o m} {$o $m; puts $v}",
    "proc top {k} {$k create nm; puts $v}",
    "oo::class create R {method g {} {return $x}}",
    "mystery {oo::define $c variable x}",
    // A proc of the project whose name a call misspells, seen or not.
    "proc load_design {} {}",
    "namespace eval ns {proc load_design {} {}}",
    "load_desing",
];

fn line() -> impl Strategy<Value = &'static str> {
    prop_oneof![
        1 => prop::sample::select(LINKING),
        2 => prop::sample::select(PLAIN),
    ]
}

fn file() -> impl Strategy<Value = String> {
    prop::collection::vec(line(), 0..6).prop_map(|lines| {
        let mut text = String::new();
        for line in lines {
            text.push_str(line);
            text.push('\n');
        }
        text
    })
}

/// How a step replaces the text of a file.
#[derive(Debug, Clone)]
enum Change {
    /// A new text.
    New(String),
    /// The text with a line put in before one of its lines, which moves the
    /// ones after it.
    Insert(prop::sample::Index, &'static str),
}

fn change() -> impl Strategy<Value = (prop::sample::Index, Change)> {
    (
        any::<prop::sample::Index>(),
        prop_oneof![
            file().prop_map(Change::New),
            (any::<prop::sample::Index>(), prop::sample::select(PLAIN))
                .prop_map(|(at, line)| Change::Insert(at, line)),
        ],
    )
}

fn inserted(text: &str, at: prop::sample::Index, line: &str) -> String {
    let mut lines: Vec<&str> = text.lines().collect();
    lines.insert(at.index(lines.len() + 1), line);
    let mut text = lines.join("\n");
    text.push('\n');
    text
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(32))]

    #[test]
    fn updates_after_random_edits_give_what_fresh_builds_give(
        files in prop::collection::vec(file(), 4..=PATHS.len()),
        steps in prop::collection::vec(change(), 1..=6),
    ) {
        let registry = Arc::new(Registry::bundled());
        let start: Texts = PATHS
            .iter()
            .zip(files)
            .map(|(path, text)| ((*path).to_owned(), text))
            .collect();
        let mut kept = Kept::new(start, registry);
        for (at, change) in steps {
            let mut texts = kept.texts.clone();
            let paths: Vec<String> = texts.keys().cloned().collect();
            let path = at.get(&paths).clone();
            let text = texts.entry(path.clone()).or_default();
            let new = match change {
                Change::New(new) => new,
                Change::Insert(at, line) => inserted(text, at, line),
            };
            let edited = *text != new;
            *text = new;
            let held = summary_of(&kept.workspace, Path::new(&path)).is_some();
            let updated = kept.change(texts, &path);
            // No file appears or goes: only a package index that no edge
            // reaches is beyond an update.
            prop_assert_eq!(updated.is_some(), held || !edited, "{}", path);
        }
    }
}

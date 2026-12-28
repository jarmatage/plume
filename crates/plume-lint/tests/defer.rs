//! A build for some files only: a file outside them that sees a file left
//! without a summary is linted as on its own, and one of them that stands
//! alone as in a full build.

use std::path::{Path, PathBuf};

use plume_analysis::testing::MemoryHost;
use plume_analysis::{Analyzed, SummaryCache, Workspace, WorkspaceOptions};
use plume_lint::{LintOptions, Mode, RuleSet, explain_analyzed, lint_analyzed, lint_in};
use plume_signatures::Registry;

const USER: &str = "source [file join [file dirname [info script]] p.tcl]\np 1 2\n";

/// How many `command-args` findings `/w/u.tcl` has in a workspace built for
/// `checked`.
fn findings(checked: Option<&str>) -> usize {
    let files = [
        ("/w/c.tcl", "puts hi\n"),
        ("/w/u.tcl", USER),
        ("/w/p.tcl", "proc p {x} {}\n"),
    ];
    let paths: Vec<PathBuf> = files.iter().map(|(path, _)| path.into()).collect();
    let options = WorkspaceOptions {
        roots: vec![PathBuf::from("/w")],
        package_paths: Vec::new(),
        checked: checked.map(|path| vec![path.into()]),
        jobs: None,
        ignored: Vec::new(),
        unlisted: false,
    };
    let workspace = Workspace::build(&mut MemoryHost::new(&files), &paths, &options);
    let context = workspace.context(Path::new("/w/u.tcl"));
    let options = LintOptions {
        rules: RuleSet::only("command-args"),
        ..LintOptions::default()
    };
    lint_in(USER, &Registry::bundled(), &options, &context).len()
}

#[test]
fn a_file_seeing_a_file_without_a_summary_is_linted_on_its_own() {
    assert_eq!(findings(None), 1);
    assert_eq!(findings(Some("/w/u.tcl")), 1);
    assert_eq!(findings(Some("/w/c.tcl")), 0);
}

/// A file that gives a bundled command's name to another command counts for a
/// checked file that doesn't see it, so a build for that file summarizes it.
#[test]
fn a_build_for_one_file_knows_what_the_others_redefine() {
    const MAIN: &str = "eval $::env(CODE)\nlindex\n";
    let findings = |others: &[(&str, &str)], checked: Option<&str>| {
        let mut files = vec![("/w/main.tcl", MAIN)];
        files.extend(others);
        let paths: Vec<PathBuf> = files.iter().map(|(path, _)| path.into()).collect();
        let options = WorkspaceOptions {
            roots: vec![PathBuf::from("/w")],
            package_paths: Vec::new(),
            checked: checked.map(|path| vec![path.into()]),
            jobs: None,
            ignored: Vec::new(),
            unlisted: false,
        };
        let workspace = Workspace::build(&mut MemoryHost::new(&files), &paths, &options);
        let registry = Registry::bundled();
        let file = Analyzed::new(MAIN, &registry);
        let context = workspace.context_of(Path::new("/w/main.tcl"), &file);
        let options = LintOptions {
            rules: RuleSet::only("command-args"),
            ..LintOptions::default()
        };
        lint_analyzed(MAIN, &file, &registry, &options, &context).len()
    };
    let import = ("/w/i.tcl", "namespace import -force ::my::*\n");
    let rows: [(&[(&str, &str)], usize); 8] = [
        (&[("/w/a.tcl", "rename mine lindex\n")], 0),
        (&[("/w/a.tcl", "{rename} mine \\\n lindex\n")], 0),
        (&[("/w/a.tcl", "ren\\ame mine lindex\n")], 1),
        (&[("/w/a.tcl", "interp al\\ias {} lindex {} mine\n")], 0),
        (&[("/w/a.tcl", "interp alias {} lindex {} mine\n")], 0),
        (&[("/w/a.tcl", "proc ::my::lindex {args} {}\n"), import], 0),
        (
            &[
                ("/w/a.tcl", "namespace eval my {proc lindex {args} {}}\n"),
                import,
            ],
            0,
        ),
        (&[("/w/a.tcl", "set renamed lindex\n")], 1),
    ];
    for (others, expected) in rows {
        for checked in [None, Some("/w/main.tcl")] {
            assert_eq!(
                findings(others, checked),
                expected,
                "{others:?} {checked:?}"
            );
        }
    }
}

/// Files that neither link nor redefine a bundled command, for each part of a
/// context: globals, procs, classes, code plume can't read, a syntax error.
const ALONE: &[(&str, &str)] = &[
    (
        "/w/globals.tcl",
        "set ::width 1\nproc p {} {global width; puts $widht; puts $::height}\nputs $wdith\n",
    ),
    (
        "/w/procs.tcl",
        "proc add {a b} {expr {$a + $b}}\nadd 1\nad 1 2\nnamespace eval n {proc q {} {}}\nn::q 1\n",
    ),
    (
        "/w/classes.tcl",
        "oo::class create C {\n    variable v\n    method m {a} {puts $w}\n}\nset c [C new]\n$c m\n$c n\n",
    ),
    (
        "/w/unread.tcl",
        "eval $code\nputs $never\nlindex\n::msgcat::mcset\nexpr $a+1\n",
    ),
    (
        "/w/broken.tcl",
        "proc p {a} {\n    puts $a\nputs [llength\n",
    ),
    (
        "/w/clocks.sdc",
        "create_clock -name clk -period 10 [get_ports clk]  \n",
    ),
    // A module is found by its name, which makes it a package's file.
    (
        "/w/tm-1.0.tm",
        "proc ::tm::f {a} {}\n::tm::f\nsnit::type x\n",
    ),
    // `::dir` is set where this file runs.
    ("/w/sub/pkgIndex.tcl", "puts $dir\nputs $dri\n"),
];

/// `check .` leaves them to whoever lints them, and finds there what it would
/// with their summaries, beside a file that redefines a bundled command too.
#[test]
fn a_file_that_stands_alone_is_linted_as_in_a_full_build() {
    let redefines = ("/w/redefines.tcl", "rename mine lindex\n");
    let namespaced = ("/w/namespaced.tcl", "proc ::msgcat::mcset {args} {}\n");
    let evaluated = (
        "/w/evaluated.tcl",
        "namespace eval ::msgcat {\n    proc mcset {args} {}\n}\n",
    );
    // This one reaches `procs.tcl`, which then no longer stands alone.
    let reaches = (
        "/w/reaches.tcl",
        "source [file join [file dirname [info script]] procs.tcl]\nset ::height 1\n",
    );
    let options = LintOptions {
        rules: RuleSet::for_mode(Mode::Strict, &[""; 0], &[""; 0]).unwrap(),
        ..LintOptions::default()
    };
    let registry = Registry::bundled();
    for (others, summarized) in [
        (vec![], 0),
        (vec![redefines], 1),
        (vec![namespaced], 1),
        (vec![evaluated], 1),
        (vec![reaches], 2),
        (vec![redefines, reaches], 3),
    ] {
        let files = [ALONE, &others].concat();
        let paths: Vec<PathBuf> = files.iter().map(|(path, _)| path.into()).collect();
        let build = |checked: Option<Vec<PathBuf>>, cache: &mut SummaryCache| {
            let options = WorkspaceOptions {
                roots: vec![PathBuf::from("/w")],
                checked,
                ..WorkspaceOptions::default()
            };
            Workspace::build_cached(&mut MemoryHost::new(&files), &paths, &options, cache)
        };
        let full = build(None, &mut SummaryCache::new());
        let mut cache = SummaryCache::new();
        let deferring = build(Some(paths.clone()), &mut cache);
        assert_eq!(cache.summarized(), summarized, "{others:?}");
        for (path, text) in &files {
            let file = Analyzed::new(text, &registry);
            let explained = |workspace: &Workspace| {
                let context = workspace.context_of(Path::new(path), &file);
                explain_analyzed(text, &file, &registry, &options, &context)
            };
            let (now, before) = (explained(&deferring), explained(&full));
            assert_eq!(now, before, "{path} {others:?}");
            // Each says something, or it would show nothing.
            let says = !now.findings.is_empty() || !now.quiet.is_empty();
            assert!(
                says || others.iter().any(|(other, _)| other == path),
                "{path}"
            );
        }
    }
}

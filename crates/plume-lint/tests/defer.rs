//! A build for some files only: a file outside them that sees a file left
//! without a summary is linted as on its own.

use std::path::{Path, PathBuf};

use plume_analysis::testing::MemoryHost;
use plume_analysis::{Workspace, WorkspaceOptions};
use plume_lint::{LintOptions, RuleSet, lint_in};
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
        let context = workspace.context(Path::new("/w/main.tcl"));
        let options = LintOptions {
            rules: RuleSet::only("command-args"),
            ..LintOptions::default()
        };
        lint_in(MAIN, &Registry::bundled(), &options, &context).len()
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

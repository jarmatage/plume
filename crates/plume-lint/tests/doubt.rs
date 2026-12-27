//! Why a rule stays quiet: each reason that [`explain_in`] may give, in a
//! script with its cause, next to the same script without it, which gives the
//! finding.

mod common;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use common::{REGISTRY, TCL_SOURCE, options_with, position, token_soup};
use plume_analysis::testing::MemoryHost;
use plume_analysis::{FileContext, Workspace, WorkspaceOptions};
use plume_lint::{DOUBTS, Explained, LintOptions, Mode, Quiet, RuleSet, explain_in, lint, lint_in};
use proptest::prelude::*;

/// The files of a workspace; the first is the one that is checked.
type Files = &'static [(&'static str, &'static str)];

/// A reason and a place where it holds.
struct Row {
    doubt: &'static str,
    rule: &'static str,
    /// The files with the cause.
    unsure: Files,
    /// The place where the rule is quiet, what it would say, and the reason in
    /// parentheses.
    quiet: &'static str,
    /// The files without the cause.
    sure: Files,
}

const fn row(
    doubt: &'static str,
    rule: &'static str,
    unsure: Files,
    quiet: &'static str,
    sure: Files,
) -> Row {
    Row {
        doubt,
        rule,
        unsure,
        quiet,
        sure,
    }
}

const SOURCE_B: &str = "source [file join [file dirname [info script]] b.tcl]\n";

const COMMANDS: &[Row] = &[
    row(
        "replaced",
        "command-args",
        &[(
            "/w/a.tcl",
            "rename puts _puts\ninterp alias {} puts {} log\nputs a b c d\n",
        )],
        "3:10 wrong # args: should be \"puts ?-nonewline? ?channelId? string\" (line 1 may give the name \"puts\" to another command)",
        &[("/w/a.tcl", "puts a b c d\n")],
    ),
    row(
        "replaced",
        "abbreviated-name",
        &[
            (
                "/w/a.tcl",
                concat!(
                    "source [file join [file dirname [info script]] b.tcl]\n",
                    "string len x\n"
                ),
            ),
            ("/w/b.tcl", "proc string {args} {}\n"),
        ],
        "2:8 \"len\" is an abbreviation of \"length\" (a proc of another file may replace \"string\")",
        &[
            (
                "/w/a.tcl",
                concat!(
                    "source [file join [file dirname [info script]] b.tcl]\n",
                    "string len x\n"
                ),
            ),
            ("/w/b.tcl", ""),
        ],
    ),
    row(
        "replaced",
        "command-args",
        &[
            (
                "/w/a.tcl",
                concat!(
                    "source [file join [file dirname [info script]] b.tcl]\n",
                    "puts a b c d\n"
                ),
            ),
            (
                "/w/b.tcl",
                "rename puts _puts\ninterp alias {} puts {} log\n",
            ),
        ],
        "2:10 wrong # args: should be \"puts ?-nonewline? ?channelId? string\" (another file may give the name \"puts\" to another command)",
        &[
            (
                "/w/a.tcl",
                concat!(
                    "source [file join [file dirname [info script]] b.tcl]\n",
                    "puts a b c d\n"
                ),
            ),
            ("/w/b.tcl", ""),
        ],
    ),
    row(
        "reconfigured",
        "command-args",
        &[(
            "/w/a.tcl",
            "namespace ensemble configure string -map $map\nstring shout x\n",
        )],
        "2:8 unknown subcommand \"shout\": must be bytelength, cat, compare, equal, first, index, is, last, length, map, match, range, repeat, replace, reverse, tolower, totitle, toupper, trim, trimleft, trimright, wordend, or wordstart (a script may give \"string\" other subcommands)",
        &[("/w/a.tcl", "string shout x\n")],
    ),
    row(
        "data",
        "command-args",
        &[
            (
                "/w/a.tcl",
                concat!(
                    "source [file join [file dirname [info script]] b.tcl]\n",
                    "if 1 {\n    incr n abc\n}\n"
                ),
            ),
            ("/w/b.tcl", "proc if {args} {}\n"),
        ],
        "3:12 expected integer but got \"abc\" (it is in an argument of \"if\" on line 2, which may not run it)",
        &[("/w/a.tcl", "if 1 {\n    incr n abc\n}\n")],
    ),
    row(
        "caught",
        "expr-syntax",
        &[("/w/a.tcl", "catch {\n    expr {$a + nn}\n}\n")],
        "2:16 invalid bareword \"nn\"; a string needs quotes, and a variable a \"$\" (\"catch\" on line 1 catches the error)",
        &[("/w/a.tcl", "expr {$a + nn}\n")],
    ),
    row(
        "function-defined",
        "command-args",
        &[(
            "/w/a.tcl",
            "proc tcl::mathfunc::sin {a b} {}\nexpr {sin(1, 2)}\n",
        )],
        "2:7 too many arguments for math function \"sin\" (a script may define the function)",
        &[("/w/a.tcl", "expr {sin(1, 2)}\n")],
    ),
];

const TABLES: &[&[Row]] = &[COMMANDS];

fn context(files: &[(&str, &str)]) -> FileContext {
    let paths: Vec<PathBuf> = files.iter().map(|(path, _)| PathBuf::from(path)).collect();
    let options = WorkspaceOptions {
        roots: vec![PathBuf::from("/w")],
        ..WorkspaceOptions::default()
    };
    let workspace = Workspace::build(&mut MemoryHost::new(files), &paths, &options);
    workspace.context(Path::new(files[0].0))
}

/// What `rule` alone finds in the first of `files`, and where it is quiet.
fn explained(files: &[(&str, &str)], rule: &str) -> Explained {
    let options = options_with(RuleSet::only(rule));
    explain_in(files[0].1, &REGISTRY, &options, &context(files))
}

fn shown(src: &str, q: &Quiet) -> String {
    let place = position(src, q.range.start());
    format!("{place} {} ({})", q.message, q.reason)
}

/// What is wrong with a row, if anything is.
fn problem(row: &Row) -> Option<String> {
    let src = row.unsure[0].1;
    let got = explained(row.unsure, row.rule);
    let Some(at) = got.quiet.iter().find(|q| shown(src, q) == row.quiet) else {
        let quiet: Vec<String> = got.quiet.iter().map(|q| shown(src, q)).collect();
        return Some(format!("it is quiet at {quiet:#?}"));
    };
    if at.doubt != row.doubt {
        return Some(format!("the reason is {}", at.doubt));
    }
    // Without the cause.
    let got = explained(row.sure, row.rule);
    let found = got.findings.iter().any(|d| d.message == at.message);
    if !found || got.quiet.iter().any(|q| q.message == at.message) {
        return Some(format!("without the cause: {got:#?}"));
    }
    None
}

#[test]
fn each_reason() {
    let problems: Vec<String> = TABLES
        .iter()
        .copied()
        .flatten()
        .filter_map(|row| {
            let problem = problem(row)?;
            Some(format!("{}: {}\n{problem}", row.doubt, row.unsure[0].1))
        })
        .collect();
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

#[test]
fn every_reason_has_a_row() {
    let rows: BTreeSet<&str> = TABLES.iter().copied().flatten().map(|r| r.doubt).collect();
    assert_eq!(rows, DOUBTS.iter().copied().collect());
}

/// What isn't reported for another cause than a doubt isn't explained.
#[test]
fn what_is_never_reported() {
    const QUIET: &str = "catch {incr n abc}\n";
    let quiet = |src: &str, rule: &str| explained(&[("/w/a.tcl", src)], rule).quiet.len();
    assert_eq!(quiet(QUIET, "command-args"), 1);
    assert_eq!(quiet(QUIET, "expr-syntax"), 0);
    assert_eq!(
        quiet("catch {incr n abc} ;# noqa: command-args\n", "command-args"),
        0
    );
    assert_eq!(
        quiet("# plume: noqa-file\ncatch {incr n abc}\n", "command-args"),
        0
    );
    assert_eq!(
        quiet("if 0 {\n    catch {incr n abc}\n}\n", "command-args"),
        0
    );
}

fn agrees(text: &str) {
    let options = LintOptions {
        rules: RuleSet::for_mode(Mode::Strict, &[] as &[&str], &[] as &[&str]).unwrap(),
        ..LintOptions::default()
    };
    let files = [("/w/a.tcl", text), ("/w/b.tcl", SOURCE_B)];
    let context = context(&files);
    let explained = explain_in(text, &REGISTRY, &options, &context);
    assert_eq!(
        explained.findings,
        lint_in(text, &REGISTRY, &options, &context)
    );
    for q in &explained.quiet {
        assert!(DOUBTS.contains(&q.doubt), "{q:?}");
        let same = |rule, range| rule == q.rule && range == q.range;
        assert!(
            !explained.findings.iter().any(|d| same(d.rule, d.range)),
            "{q:?}"
        );
        assert_eq!(
            explained
                .quiet
                .iter()
                .filter(|p| same(p.rule, p.range))
                .count(),
            1
        );
    }
    let alone = explain_in(text, &REGISTRY, &options, &FileContext::standalone());
    assert_eq!(alone.findings, lint(text, &REGISTRY, &options));
}

proptest! {
    #[test]
    fn explaining_changes_no_finding(text in TCL_SOURCE) {
        agrees(&text);
    }

    #[test]
    fn explaining_changes_no_finding_of_tokens(text in token_soup()) {
        agrees(&text);
    }
}

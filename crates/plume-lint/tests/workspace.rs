//! Rules that read the workspace (`package-not-found`, `source-not-found`,
//! cross-file `command-args` and `unknown-command`, and
//! `command-before-require`), linted with a file context from a
//! [`MemoryHost`] workspace (root `/w`).
//!
//! Every row that depends on how Tcl runs a script was checked against
//! tclsh 8.6.14.
//!
//! [`MemoryHost`]: plume_analysis::testing::MemoryHost

mod common;

use std::path::{Path, PathBuf};

use common::{REGISTRY, rule_findings, ws_findings, ws_findings_with};
use plume_analysis::testing::MemoryHost;
use plume_analysis::{Workspace, WorkspaceOptions};
use plume_lint::{LintOptions, RuleSet, lint, lint_in};

const PACKAGE: &str = "package-not-found";
const SOURCE: &str = "source-not-found";

const FOO_INDEX: &str = "package ifneeded foo 1.3 [list source [file join $dir foo.tcl]]\n";

/// The findings of `rule` in `/w/main.tcl` = `main`, next to the `foo`
/// package and `extra` files, with `package_paths`.
fn main_findings(
    main: &str,
    extra: &[(&str, &str)],
    package_paths: &[&str],
    rule: &str,
) -> Vec<String> {
    let mut files = vec![
        ("/w/foo/pkgIndex.tcl", FOO_INDEX),
        ("/w/foo/foo.tcl", "proc foo::x {} {}\n"),
        ("/w/main.tcl", main),
    ];
    files.extend_from_slice(extra);
    ws_findings_with(
        &files,
        "/w/main.tcl",
        rule,
        package_paths,
        LintOptions::default(),
    )
}

#[test]
fn package_not_found() {
    let main = "package require foo\npackage require nosuch\npackage require foo 2.0\npackage require -exact foo 1.2\n";
    assert_eq!(
        main_findings(main, &[], &[], PACKAGE),
        [
            "2:17 package \"nosuch\" can't be found in the workspace or on the package path",
            "3:17 package \"foo\" has no version that satisfies 2.0 (found 1.3)",
            "4:24 package \"foo\" has no version 1.2 (found 1.3)"
        ]
    );
}

/// Review Focus 2: optional, platform and bundled packages are never
/// missing.
#[test]
fn packages_that_are_not_missing() {
    for main in [
        "package require http 2.9",
        "package require Tcl 8.6",
        "package require Thread",
        "package require registry",
        "package require dde 1.4",
        "catch {package require nosuch}",
        "try {package require tbcload} on error {} {}",
        "if {[catch {package require registry 1.1}]} {}",
        "package require $p",
        // A braced word of a command plume doesn't know is data.
        "mytool {package require nosuch}",
        "proc p {} {catch {package require x}}",
        "lappend auto_path $x\npackage require gone",
    ] {
        assert_eq!(
            main_findings(main, &[], &[], PACKAGE),
            [] as [&str; 0],
            "{main}"
        );
    }
    // Package paths: `pkgIndex.tcl` one level down and modules.
    let ext = [
        (
            "/ext/bar/pkgIndex.tcl",
            "package ifneeded bar 1.0 [list source [file join $dir bar.tcl]]\n",
        ),
        ("/ext/bar/bar.tcl", ""),
        ("/ext/util/str-1.2.tm", ""),
    ];
    for main in ["package require bar", "package require util::str"] {
        assert_eq!(
            main_findings(main, &ext, &["/ext"], PACKAGE),
            [] as [&str; 0],
            "{main}"
        );
        // Without the package path, they are missing.
        assert_eq!(main_findings(main, &ext, &[], PACKAGE).len(), 1, "{main}");
    }
    // A static `auto_path` addition is a package root.
    let opt = [(
        "/opt/lib/baz/pkgIndex.tcl",
        "package ifneeded baz 1.0 [list source [file join $dir baz.tcl]]\n",
    )];
    assert_eq!(
        main_findings(
            "lappend auto_path /opt/lib\npackage require baz",
            &opt,
            &[],
            PACKAGE
        ),
        [] as [&str; 0]
    );
    assert_eq!(
        main_findings("package require baz", &opt, &[], PACKAGE).len(),
        1
    );
}

/// A package a file of the chain provides with `package provide` needs no
/// index entry: once provided, `package require` just returns its version
/// (tclsh 8.6.14 runs each row; final review C3). One whose version doesn't
/// satisfy is still missing.
#[test]
fn packages_a_sourced_file_provides() {
    let lib = |path: &str| format!("source [file join [file dirname [info script]] {path}]\n");
    let extra = [
        ("/w/lib/bar.tcl", "package provide bar 1.0\n"),
        ("/w/lib/foo2.tcl", "package provide foo 2.0\n"),
        ("/w/lib/baz.tcl", "set v 1.5\npackage provide baz $v\n"),
        ("/w/scripts/flowlib.tcl", "package provide flowlib 1.2\n"),
    ];
    for main in [
        format!("{}package require bar", lib("lib bar.tcl")),
        format!("{}package require bar 1.0", lib("lib bar.tcl")),
        format!("{}package require -exact bar 1.0", lib("lib bar.tcl")),
        // The version found in the index (1.3) doesn't satisfy, the
        // provided one does.
        format!("{}package require foo 2.0", lib("lib foo2.tcl")),
        // A computed version may be any.
        format!("{}package require baz 3", lib("lib baz.tcl")),
        // The run directory form (Review Focus 1).
        "source scripts/flowlib.tcl\npackage require flowlib 1.0".to_owned(),
    ] {
        assert_eq!(
            main_findings(&main, &extra, &[], PACKAGE),
            [] as [&str; 0],
            "{main}"
        );
    }
    let main = format!(
        "{}package require bar 2.0\npackage require nosuch\npackage require foo 3.0",
        lib("lib bar.tcl")
    );
    assert_eq!(
        main_findings(&main, &extra, &[], PACKAGE),
        [
            "2:17 package \"bar\" can't be found in the workspace or on the package path",
            "3:17 package \"nosuch\" can't be found in the workspace or on the package path",
            "4:17 package \"foo\" has no version that satisfies 3.0 (found 1.3)"
        ]
    );
    // Only a file the require's file can see counts: here nothing sources
    // `foo2.tcl` or `bar.tcl`.
    assert_eq!(
        main_findings(
            "package require foo 2.0\npackage require bar",
            &extra,
            &[],
            PACKAGE
        ),
        [
            "1:17 package \"foo\" has no version that satisfies 2.0 (found 1.3)",
            "2:17 package \"bar\" can't be found in the workspace or on the package path"
        ]
    );
}

#[test]
fn source_not_found() {
    let main =
        "source [file join [file dirname [info script]] missing.tcl]\nsource /abs/none.tcl\n";
    assert_eq!(
        ws_findings(&[("/w/flow/main.tcl", main)], "/w/flow/main.tcl", SOURCE),
        [
            "1:8 sourced file \"/w/flow/missing.tcl\" doesn't exist",
            "2:8 sourced file \"/abs/none.tcl\" doesn't exist"
        ]
    );
    // A missing file a `pkgIndex.tcl` names, at the ifneeded script word.
    let index = "package ifneeded foo 1.0 [list source [file join $dir gone.tcl]]\n";
    assert_eq!(
        ws_findings(
            &[("/w/foo/pkgIndex.tcl", index)],
            "/w/foo/pkgIndex.tcl",
            SOURCE
        ),
        ["1:26 sourced file \"/w/foo/gone.tcl\" doesn't exist"]
    );
}

/// Review Focus 1: relative paths are read against the run directory, and
/// a proc's `info script` names the file sourced when it runs.
#[test]
fn sources_that_are_not_missing() {
    let setup = [("/w/scripts/setup.tcl", "set s 1\n")];
    let lib = [("/w/flow/lib.tcl", "proc lib {} {}\n")];
    for (main, extra) in [
        ("source setup.tcl", &[][..]),
        ("source scripts/setup.tcl", &[][..]),
        ("source scripts/setup.tcl", &setup[..]),
        ("source $f", &[][..]),
        (
            "source -encoding utf-8 [file join [file dirname [info script]] lib.tcl]",
            &lib[..],
        ),
        (
            "proc p {} {source [file join [file dirname [info script]] x.tcl]}",
            &[][..],
        ),
        // A braced word of a command plume doesn't know is data.
        ("mytool {source /abs/none.tcl}", &[][..]),
    ] {
        let mut files = vec![("/w/flow/main.tcl", main)];
        files.extend_from_slice(extra);
        assert_eq!(
            ws_findings(&files, "/w/flow/main.tcl", SOURCE),
            [] as [&str; 0],
            "{main}"
        );
    }
}

/// `lint` checks the file on its own: the workspace rules abstain.
#[test]
fn lint_is_standalone() {
    let src = "package require nosuch\nsource /abs/none.tcl\n";
    let options = LintOptions {
        rules: RuleSet::new(&[PACKAGE, SOURCE], &[] as &[&str]).unwrap(),
        ..LintOptions::default()
    };
    assert_eq!(lint(src, &REGISTRY, &options), []);
    assert_eq!(rule_findings(src, PACKAGE), [] as [&str; 0]);
    assert_eq!(rule_findings(src, SOURCE), [] as [&str; 0]);
}

const ARGS: &str = "command-args";
const ABBREV: &str = "abbreviated-name";
const UNKNOWN: &str = "unknown-command";

const LIB: &str = "namespace eval lib {}\nproc lib::add {a {b 0}} {}\n";

/// A `source` of `file` beside the sourcing file, then `rest`.
fn sourcing(file: &str, rest: &str) -> String {
    format!("source [file join [file dirname [info script]] {file}]\n{rest}")
}

/// The findings of `rule` in `/w/main.tcl` = `main`, which sees
/// `/w/lib.tcl` = `lib` and the `foo` package with `foo.tcl` = `package`.
fn with_lib(main: &str, lib: &str, package: &str, rule: &str) -> Vec<String> {
    let files = [
        ("/w/foo/pkgIndex.tcl", FOO_INDEX),
        ("/w/foo/foo.tcl", package),
        ("/w/lib.tcl", lib),
        ("/w/main.tcl", main),
    ];
    ws_findings(&files, "/w/main.tcl", rule)
}

#[test]
fn cross_file_proc_arity() {
    let main = sourcing("lib.tcl", "lib::add 1\nlib::add 1 2 3\n");
    let files = [
        ("/w/main.tcl", main.as_str()),
        ("/w/lib.tcl", LIB),
        // Nothing sources it: main doesn't see it.
        ("/w/other.tcl", "proc lib::add {} {}\n"),
    ];
    assert_eq!(
        ws_findings(&files, "/w/main.tcl", ARGS),
        ["3:1 wrong # args: should be \"lib::add a ?b?\""]
    );
    // Through a package.
    assert_eq!(
        with_lib(
            "package require foo\nfoo::run\n",
            "",
            "proc foo::run {mode} {}\n",
            ARGS
        ),
        ["2:1 wrong # args: should be \"foo::run mode\""]
    );
    // Through an import: the usage names the command as called (tclsh
    // 8.6.14: `wrong # args: should be "fmt s"`).
    let util = "namespace eval util {\n    namespace export fmt\n    proc fmt {s} {}\n}\n";
    let main = sourcing("util.tcl", "namespace import util::fmt\nfmt\n");
    let files = [("/w/util.tcl", util), ("/w/main.tcl", main.as_str())];
    assert_eq!(
        ws_findings(&files, "/w/main.tcl", ARGS),
        ["3:1 wrong # args: should be \"fmt s\""]
    );
}

/// Review Focus 3: two tools define `report` differently and both source
/// `shared.tcl`. Each root's calls are checked against its own definition;
/// the shared file's abstain.
#[test]
fn one_proc_defined_for_two_tools() {
    let shared = "source [file join [file dirname [info script]] .. shared.tcl]\n";
    let a = format!("proc report {{x}} {{}}\n{shared}report 1 2\n");
    let b = format!("proc report {{x y}} {{}}\n{shared}report 1 2\n");
    let files = [
        ("/w/a/run.tcl", a.as_str()),
        ("/w/b/run.tcl", b.as_str()),
        ("/w/shared.tcl", "report 1\n"),
    ];
    assert_eq!(
        ws_findings(&files, "/w/a/run.tcl", ARGS),
        ["3:1 wrong # args: should be \"report x\""]
    );
    assert_eq!(ws_findings(&files, "/w/b/run.tcl", ARGS), [] as [&str; 0]);
    assert_eq!(ws_findings(&files, "/w/shared.tcl", ARGS), [] as [&str; 0]);
}

#[test]
fn cross_file_arity_abstains() {
    for (main, lib, rule) in [
        // Definitions disagree, the file's own included.
        (
            format!(
                "proc helper {{a b}} {{}}\n{}",
                sourcing("lib.tcl", "helper 1\n")
            ),
            "proc helper {a} {}\n",
            ARGS,
        ),
        // A visible proc named like a bundled command. A
        // lone `lsort -bogus` sorts the list `-bogus` (tclsh 8.6.14), so
        // `$l` makes `-bogus` a bad option.
        (
            sourcing("lib.tcl", "lsort -bogus\nlsort -bogus $l\n"),
            "proc lsort {args} {}\n",
            ARGS,
        ),
        (
            sourcing("lib.tcl", "lsort -incr $l\n"),
            "proc lsort {args} {}\n",
            ABBREV,
        ),
        (sourcing("lib.tcl", "lib::add {*}$args\n"), LIB, ARGS),
        // The file's proc isn't the one Tcl runs: `ns::helper` is.
        (
            sourcing(
                "lib.tcl",
                "proc helper {a b} {}\nnamespace eval ns {helper 1}\n",
            ),
            "proc ns::helper {a} {}\n",
            ARGS,
        ),
        // Another interpreter has procs of its own.
        (
            sourcing(
                "lib.tcl",
                "interp create kid\ninterp eval kid {lib::add 1 2 3}\n",
            ),
            LIB,
            ARGS,
        ),
        // A script word of a visible proc named like a bundled command is
        // data passed to the proc.
        (
            sourcing("lib.tcl", "after 0 {lib::add 1 2 3}\n"),
            &format!("{LIB}proc after {{args}} {{}}\n"),
            ARGS,
        ),
        // A name a visible file renames or re-creates by other means than
        // `proc` may not be that proc (tclsh 8.6.14 runs each
        // without error).
        (
            sourcing("lib.tcl", "helper 1 2\n"),
            "proc helper {a} {}\nrename helper {}\nproc h2 {a b} {}\nrename h2 helper\n",
            ARGS,
        ),
        (
            sourcing("lib.tcl", "interp alias {} helper {} list\nhelper 1 2\n"),
            "proc helper {a} {}\n",
            ARGS,
        ),
        (
            sourcing("lib.tcl", "namespace eval ns {helper 1}\n"),
            "proc helper {a b} {}\nnamespace eval ns {}\ninterp alias {} ns::helper {} list\n",
            ARGS,
        ),
    ] {
        assert_eq!(with_lib(&main, lib, "", rule), [] as [&str; 0], "{main}");
    }
    // Two visible definitions of a bundled name that disagree.
    let main = format!(
        "{}{}",
        sourcing("lib.tcl", ""),
        sourcing("lib2.tcl", "lsort -bogus $l\nlsort -incr $l\n")
    );
    let files = [
        ("/w/lib.tcl", "proc lsort {args} {}\n"),
        ("/w/lib2.tcl", "proc lsort {a} {}\n"),
        ("/w/main.tcl", main.as_str()),
    ];
    for rule in [ARGS, ABBREV] {
        assert_eq!(
            ws_findings(&files, "/w/main.tcl", rule),
            [] as [&str; 0],
            "{rule}"
        );
    }
}

/// A file nothing sources keeps the single-file findings.
#[test]
fn standalone_files_keep_their_findings() {
    let files = [("/w/main.tcl", "lsort -bogus $l\nlsort -incr $l\n")];
    let got = ws_findings(&files, "/w/main.tcl", ARGS);
    assert_eq!(got.len(), 1, "{got:?}");
    assert!(
        got[0].starts_with("1:7 bad option \"-bogus\": must be -ascii, "),
        "{got:?}"
    );
    assert_eq!(
        ws_findings(&files, "/w/main.tcl", ABBREV),
        ["2:7 \"-incr\" is an abbreviation of \"-increasing\""]
    );
}

#[test]
fn unknown_commands_in_a_workspace() {
    let run = "proc foo::run {mode} {}\n";
    for (main, expected) in [
        (
            sourcing("lib.tcl", "lib::add 1\nnope\n"),
            "3:1 unknown command \"nope\"",
        ),
        (
            "package require foo\nfoo::run x\nnope\n".to_owned(),
            "3:1 unknown command \"nope\"",
        ),
        // An unresolved relative `source` doesn't stop.
        (
            "source setup.tcl\nnope\n".to_owned(),
            "2:1 unknown command \"nope\"",
        ),
    ] {
        assert_eq!(with_lib(&main, LIB, run, UNKNOWN), [expected], "{main}");
    }
    // Nor does one in another visible file.
    assert_eq!(
        with_lib(
            &sourcing("lib.tcl", "nope\n"),
            "source setup.tcl\n",
            run,
            UNKNOWN
        ),
        ["2:1 unknown command \"nope\""]
    );
}

#[test]
fn unknown_commands_abstain_in_a_workspace() {
    let run = "proc foo::run {mode} {}\n";
    for (main, lib) in [
        ("source $f\nnope\n".to_owned(), LIB),
        ("package require nosuch\nnope\n".to_owned(), LIB),
        ("package require Thread\nnope\n".to_owned(), LIB),
        (sourcing("lib.tcl", "nope\n"), "load x.so\n"),
        (sourcing("lib.tcl", "nope\n"), "proc unknown args {}\n"),
        (
            sourcing("lib.tcl", "obj m\n"),
            "oo::class create C\nC create obj\n",
        ),
        // A script word of a visible proc named like a bundled command is
        // data.
        (
            sourcing("lib.tcl", "after 0 {nope}\n"),
            "proc after {args} {}\n",
        ),
    ] {
        assert_eq!(
            with_lib(&main, lib, run, UNKNOWN),
            [] as [&str; 0],
            "{main} / {lib}"
        );
    }
    // A sourced file calls a proc of its root.
    let main = sourcing("lib.tcl", "proc helper {} {}\n");
    let files = [("/w/main.tcl", main.as_str()), ("/w/lib.tcl", "helper\n")];
    assert_eq!(ws_findings(&files, "/w/lib.tcl", UNKNOWN), [] as [&str; 0]);
}

const BEFORE: &str = "command-before-require";

/// The findings of `command-before-require` in `checked`, next to the
/// `foo` package (`foo.tcl` defines `foo::run`) and `files`.
fn before_require(files: &[(&str, &str)], checked: &str) -> Vec<String> {
    let mut all = vec![
        ("/w/foo/pkgIndex.tcl", FOO_INDEX),
        ("/w/foo/foo.tcl", "proc foo::run {} {}\n"),
    ];
    all.extend_from_slice(files);
    ws_findings(&all, checked, BEFORE)
}

#[test]
fn command_before_require() {
    assert_eq!(
        before_require(
            &[("/w/main.tcl", "foo::run\npackage require foo\n")],
            "/w/main.tcl"
        ),
        ["1:1 \"foo::run\" is a command of package \"foo\", which is required later (line 2)"]
    );
    // A namespace body runs at load time too.
    assert_eq!(
        before_require(
            &[(
                "/w/main.tcl",
                "namespace eval app {foo::run}\nset x 1\npackage require foo\npackage require foo\n"
            )],
            "/w/main.tcl"
        ),
        ["1:21 \"foo::run\" is a command of package \"foo\", which is required later (line 3)"]
    );
    // A command substitution runs where its command does.
    assert_eq!(
        before_require(
            &[("/w/main.tcl", "set x [foo::run]\npackage require foo\n")],
            "/w/main.tcl"
        ),
        ["1:8 \"foo::run\" is a command of package \"foo\", which is required later (line 2)"]
    );
    // Code plume can't read after the call doesn't silence it.
    assert_eq!(
        before_require(
            &[("/w/main.tcl", "foo::run\neval $x\npackage require foo\n")],
            "/w/main.tcl"
        ),
        ["1:1 \"foo::run\" is a command of package \"foo\", which is required later (line 3)"]
    );
    let main = sourcing("lib.tcl", "package require foo\n");
    assert_eq!(
        before_require(
            &[("/w/main.tcl", main.as_str()), ("/w/lib.tcl", "foo::run\n")],
            "/w/lib.tcl"
        ),
        [
            "1:1 \"foo::run\" is a command of package \"foo\", which isn't required yet when this file is sourced"
        ]
    );
}

const BEFORE_REQUIRE_ONE_FILE: &[&str] = &[
    "package require foo\nfoo::run\n",
    "proc p {} {foo::run}\npackage require foo\n",
    "after 0 {foo::run}\npackage require foo\n",
    // Never required.
    "foo::run\n",
    // The file's own proc.
    "proc foo::run {} {}\nfoo::run\npackage require foo\n",
    // An optional package isn't evidence.
    "if {[catch {package require foo}]} {}\nfoo::run\n",
    // Any earlier require may have loaded it (tclsh 8.6.14
    // runs each without error).
    "catch {package require foo}\nfoo::run\npackage require foo\n",
    "proc init {} {package require foo}\ninit\nfoo::run\npackage require foo\n",
    "foreach p {foo} {package require $p}\nfoo::run\npackage require foo\n",
    // The words of a command run before it.
    "foo::run [package require foo]\n",
    // A command that may not run, or may run again, abstains.
    "if {[catch {foo::run}]} {package require foo; foo::run}\n",
    "foreach i {1 2} {if {$i == 2} {foo::run}; package require foo}\n",
    "uplevel #0 {foo::run}\npackage require foo\n",
    // Another interpreter.
    "interp create kid\ninterp eval kid {foo::run}\npackage require foo\n",
];

#[test]
fn command_before_require_abstains() {
    for main in BEFORE_REQUIRE_ONE_FILE {
        assert_eq!(
            before_require(&[("/w/main.tcl", main)], "/w/main.tcl"),
            [] as [&str; 0],
            "{main}"
        );
    }
    let lib = sourcing("lib.tcl", "");
    let setup = sourcing("setup.tcl", "");
    for (files, checked) in [
        // Required before the file is sourced.
        (
            vec![
                ("/w/main.tcl", format!("package require foo\n{lib}")),
                ("/w/lib.tcl", "foo::run\n".to_owned()),
            ],
            "/w/lib.tcl",
        ),
        // Union of chains: another root requires it first.
        (
            vec![
                ("/w/main.tcl", format!("{lib}package require foo\n")),
                ("/w/main2.tcl", format!("package require foo\n{lib}")),
                ("/w/lib.tcl", "foo::run\n".to_owned()),
            ],
            "/w/lib.tcl",
        ),
        // A file sourced earlier requires it.
        (
            vec![
                ("/w/main.tcl", format!("{setup}{lib}")),
                ("/w/setup.tcl", "package require foo\n".to_owned()),
                ("/w/lib.tcl", "foo::run\npackage require foo\n".to_owned()),
            ],
            "/w/lib.tcl",
        ),
        (
            vec![
                ("/w/main.tcl", format!("{setup}foo::run\n")),
                ("/w/setup.tcl", "package require foo\n".to_owned()),
            ],
            "/w/main.tcl",
        ),
        (
            vec![
                ("/w/main.tcl", format!("{setup}foo::run\n")),
                ("/w/setup.tcl", sourcing("deeper.tcl", "")),
                ("/w/deeper.tcl", "package require foo\n".to_owned()),
            ],
            "/w/main.tcl",
        ),
        // A probe before the file is sourced may have loaded it.
        (
            vec![
                (
                    "/w/main.tcl",
                    format!("catch {{package require foo}}\n{lib}package require foo\n"),
                ),
                ("/w/lib.tcl", "foo::run\n".to_owned()),
            ],
            "/w/lib.tcl",
        ),
        // A bundled package may be preloaded by the tool.
        (
            vec![
                (
                    "/w/msgcat/pkgIndex.tcl",
                    "package ifneeded msgcat 1.0 [list source [file join $dir msgcat.tcl]]\n"
                        .to_owned(),
                ),
                (
                    "/w/msgcat/msgcat.tcl",
                    "proc msgcat::mc {s} {}\n".to_owned(),
                ),
                (
                    "/w/main.tcl",
                    format!("{lib}{}", sourcing(&format!("msgcat {}", "msgcat.tcl"), "")),
                ),
                (
                    "/w/lib.tcl",
                    "msgcat::mc x\npackage require msgcat\n".to_owned(),
                ),
            ],
            "/w/lib.tcl",
        ),
    ] {
        let files: Vec<(&str, &str)> = files.iter().map(|(p, t)| (*p, t.as_str())).collect();
        assert_eq!(
            before_require(&files, checked),
            [] as [&str; 0],
            "{files:?}"
        );
    }
}

/// Fix round 1: what may have loaded the package before the call, though
/// plume can't name it. tclsh 8.6.14 runs each without
/// error.
#[test]
fn command_before_require_abstains_after_code_plume_cant_read() {
    for main in [
        "source $env(SETUP)\nfoo::run\npackage require foo\n",
        // An unfound relative `source`.
        "source setup.tcl\nfoo::run\npackage require foo\n",
        "set setup {package require foo}\neval $setup\nfoo::run\npackage require foo\n",
        "set setup {package require foo}\nuplevel #0 $setup\nfoo::run\npackage require foo\n",
        "set loader {package require}\n{*}$loader foo\nfoo::run\npackage require foo\n",
        // A binary extension may load anything (not run in tclsh).
        "load ./foo.so\nfoo::run\npackage require foo\n",
        // The package's own file, sourced directly.
        "source [file join [file dirname [info script]] foo foo.tcl]\nfoo::run\npackage require foo\n",
    ] {
        assert_eq!(
            before_require(&[("/w/main.tcl", main)], "/w/main.tcl"),
            [] as [&str; 0],
            "{main}"
        );
    }
    let computed = sourcing("setup.tcl", "foo::run\npackage require foo\n");
    assert_eq!(
        before_require(
            &[
                ("/w/run.tcl", computed.as_str()),
                ("/w/setup.tcl", "foreach p {foo} {package require $p}\n"),
            ],
            "/w/run.tcl"
        ),
        [] as [&str; 0]
    );
    // The same before the edge into a sourced file.
    let then_a_b = format!("{}{}", sourcing("a.tcl", ""), sourcing("b.tcl", ""));
    for (first, setup) in [
        (
            sourcing("setup.tcl", ""),
            "foreach p {foo} {package require $p}\n",
        ),
        ("source $env(SETUP)\n".to_owned(), ""),
        ("source setup.tcl\n".to_owned(), ""),
        (sourcing("setup.tcl", ""), "eval $setup\n"),
        (sourcing("setup.tcl", ""), "source setup2.tcl\n"),
        (sourcing("foo foo.tcl", ""), ""),
    ] {
        let run = format!("{first}{then_a_b}");
        let mut files = vec![
            ("/w/run.tcl", run.as_str()),
            ("/w/a.tcl", "foo::run\n"),
            ("/w/b.tcl", "package require foo\n"),
        ];
        if first.contains("info script") && !first.contains("foo.tcl") {
            files.push(("/w/setup.tcl", setup));
        }
        assert_eq!(
            before_require(&files, "/w/a.tcl"),
            [] as [&str; 0],
            "{run} / {setup}"
        );
    }
}

/// `lint` checks the file on its own: `command-before-require` abstains.
#[test]
fn command_before_require_is_standalone_in_lint() {
    assert_eq!(
        rule_findings("foo::run\npackage require foo\n", BEFORE),
        [] as [&str; 0]
    );
}

const VAR: &str = "unknown-variable";
const UNUSED: &str = "unused-variable";

/// `/w/main.tcl` = `"set cfg 1\n{extra}"` and a `source` of `lib.tcl`.
fn main_sourcing_lib(extra: &str) -> String {
    format!("set cfg 1\n{extra}{}", sourcing("lib.tcl", ""))
}

/// The findings of `rule` in `/w/lib.tcl` = `lib`, sourced by `main`, with
/// `options`.
fn lib_findings(main: &str, lib: &str, rule: &str, options: LintOptions) -> Vec<String> {
    let files = [
        ("/w/foo/pkgIndex.tcl", FOO_INDEX),
        ("/w/foo/foo.tcl", "proc foo::x {} {}\n"),
        ("/w/main.tcl", main),
        ("/w/lib.tcl", lib),
    ];
    ws_findings_with(&files, "/w/lib.tcl", rule, &[], options)
}

/// A sourced file's global and namespace code is checked against
/// the globals every visible file defines.
#[test]
fn global_scope_variables() {
    let main = main_sourcing_lib("");
    assert_eq!(
        lib_findings(
            &main,
            "puts $cfg\nputs $typo\nnamespace eval ns {puts $w}\n",
            VAR,
            LintOptions::default()
        ),
        [
            "2:6 can't read \"typo\": no such variable",
            "3:25 can't read \"w\": no such variable"
        ]
    );
    // A package nobody requires is checked as if loaded into a fresh
    // interpreter.
    let files = [
        ("/w/foo/pkgIndex.tcl", FOO_INDEX),
        ("/w/foo/foo.tcl", "puts $nope\n"),
    ];
    assert_eq!(
        ws_findings(&files, "/w/foo/foo.tcl", VAR),
        ["1:6 can't read \"nope\": no such variable"]
    );
    // Proc bodies keep the single-file check.
    assert_eq!(
        lib_findings(
            &main,
            "proc p {} {puts $cfg}\n",
            VAR,
            LintOptions::default()
        ),
        ["1:17 can't read \"cfg\": no such variable"]
    );
}

/// Review Focus 5: globals the loader sets, and globals the tool provides
/// (read by the root without being set).
#[test]
fn globals_the_loader_or_the_tool_sets() {
    let files = [
        ("/w/foo/pkgIndex.tcl", FOO_INDEX),
        ("/w/foo/foo.tcl", "puts $design\n"),
        ("/w/run.tcl", "set design top\npackage require foo\n"),
    ];
    assert_eq!(ws_findings(&files, "/w/foo/foo.tcl", VAR), [] as [&str; 0]);
    let run = format!("puts $tool_var\n{}", sourcing("lib.tcl", ""));
    let files = [
        ("/w/run.tcl", run.as_str()),
        ("/w/lib.tcl", "puts $tool_var\n"),
    ];
    assert_eq!(ws_findings(&files, "/w/lib.tcl", VAR), [] as [&str; 0]);
    assert_eq!(ws_findings(&files, "/w/run.tcl", VAR), [] as [&str; 0]);
}

/// Global-scope reads that are no `unknown-variable`: Tcl's own globals,
/// guarded and order-insensitive reads, links, and what plume can't place.
/// The rows on Tcl's lookup (a namespace read falling back to the global,
/// a caught read, a caller's variables set by `uplevel` or `upvar`) were
/// run in tclsh 8.6.14 without error.
#[test]
fn global_scope_variables_that_are_defined() {
    let main = main_sourcing_lib("");
    for lib in [
        "puts $env(HOME)",
        "puts $::env(HOME)",
        "puts $argv",
        "puts $::argv0",
        "puts $errorInfo",
        "puts $tcl_platform(os)",
        "puts $auto_path",
        "if {[info exists q]} {puts $q}",
        "if {[info exists ::q]} {puts $::q}",
        // Contexts are order-insensitive.
        "puts $x\nset x 1",
        "foreach i {1 2} {puts $i}",
        "catch {foo} msg\nputs $msg",
        "global gv\nputs $gv",
        "namespace eval ns {variable nv\nputs $nv}",
        // A namespace read falls back to the global variable.
        "namespace eval ns {puts $cfg}",
        "namespace eval ns {puts $::cfg}",
        // A namespace plume can't name, and a script that runs elsewhere.
        "set n app\nnamespace eval $n {puts $q}",
        "interp eval kid {puts $kidvar}",
        "proc p {} {uplevel 1 {puts $u}}",
        // A literal argument of a command plume can't see into may be the
        // name of a variable it sets.
        "mytool -out res\nputs $res",
        // A read whose error is caught, Tk's globals, and
        // the variables of other namespaces.
        "catch {puts $maybe}",
        "if {[catch {set tool_var} v]} {set v default}",
        "puts $tk_version",
        "puts $::foo::state",
        "puts $other::state",
    ] {
        assert_eq!(
            lib_findings(&main, lib, VAR, LintOptions::default()),
            [] as [&str; 0],
            "{lib}"
        );
    }
    // `known-globals`.
    let options = LintOptions {
        known_globals: vec!["design".to_owned()],
        ..LintOptions::default()
    };
    assert_eq!(
        lib_findings(&main, "puts $design\nputs $::design", VAR, options),
        [] as [&str; 0]
    );
    // What the main file defines.
    for (extra, lib) in [
        (
            "namespace eval ns {variable v 1}\n",
            "namespace eval ns {puts $v}",
        ),
        ("proc init {} {global g; set g 1}\n", "puts $g"),
        ("set w 1\n", "namespace eval ns {puts $w}"),
        ("proc init {} {set ::qg 1}\n", "puts $qg"),
        // A proc may write its caller's variables.
        (
            "proc helper {} {uplevel 1 {set foo 1}}\n",
            "helper\nputs $foo",
        ),
        (
            "proc helper {} {upvar 1 foo f; set f 1}\n",
            "helper\nputs $foo",
        ),
        (
            "proc helper {} {upvar foo f; set f 1}\n",
            "helper\nputs $foo",
        ),
    ] {
        let main = main_sourcing_lib(extra);
        assert_eq!(
            lib_findings(&main, lib, VAR, LintOptions::default()),
            [] as [&str; 0],
            "{extra} / {lib}"
        );
    }
}

/// Where plume can't know the globals, global and namespace code isn't
/// checked.
#[test]
fn global_scope_variables_abstain() {
    for extra in [
        "eval $setup\n",
        "uplevel #0 $setup\n",
        "set $name 1\n",
        "proc p {} {global $n}\n",
        // Code plume can't read at global scope.
        "source $env(SETUP)\n",
        "source setup.tcl\n",
        "source /abs/none.tcl\n",
        "package require nosuch\n",
        "package require Tk\n",
        "catch {package require nosuch}\n",
        "package require $p\n",
        "load ./tool.so\n",
    ] {
        let main = main_sourcing_lib(extra);
        assert_eq!(
            lib_findings(
                &main,
                "puts $x\nnamespace eval ns {puts $y}",
                VAR,
                LintOptions::default()
            ),
            [] as [&str; 0],
            "{extra}"
        );
    }
    // The file's own code plume can't read.
    let main = main_sourcing_lib("");
    for lib in [
        "eval $setup\nputs $x",
        "source $f\nputs $x",
        "package require nosuch\nputs $x",
        "dict with d {}\nputs $x",
        "namespace eval ns {eval $s; puts $x}",
    ] {
        assert_eq!(
            lib_findings(&main, lib, VAR, LintOptions::default()),
            [] as [&str; 0],
            "{lib}"
        );
    }
    // A file sourced in a proc body runs in the proc's frame,
    // and one sourced in a namespace in that namespace (tclsh 8.6.14:
    // `namespace eval app {variable c 1; source lib.tcl}` lets `lib.tcl` read
    // `$c`).
    let sourced = sourcing("lib.tcl", "");
    for main in [
        format!("proc load {{}} {{{}}}\n", sourced.trim_end()),
        format!(
            "namespace eval app {{variable c 1; {}}}\n",
            sourced.trim_end()
        ),
    ] {
        assert_eq!(
            lib_findings(&main, "puts $c\nputs $x", VAR, LintOptions::default()),
            [] as [&str; 0],
            "{main}"
        );
    }
    // A file nothing sources is checked on its own: the single-file rule.
    let files = [("/w/lib.tcl", "puts $x\n")];
    assert_eq!(ws_findings(&files, "/w/lib.tcl", VAR), [] as [&str; 0]);
    // `lint` checks the file on its own.
    assert_eq!(rule_findings("puts $x\n", VAR), [] as [&str; 0]);
}

const CLASS_MAIN: &str =
    "oo::class create C {variable v}\nsource [file join [file dirname [info script]] m.tcl]\n";

/// The findings of `rule` in `/w/m.tcl` = `m`, sourced by `main`, with
/// `extra` files.
fn method_findings(main: &str, m: &str, extra: &[(&str, &str)], rule: &str) -> Vec<String> {
    let mut files = vec![("/w/main.tcl", main), ("/w/m.tcl", m)];
    files.extend_from_slice(extra);
    ws_findings(&files, "/w/m.tcl", rule)
}

/// A method defined in another file than its class sees every
/// visible `variable` declaration of the class.
#[test]
fn cross_file_class_variables() {
    let m = "oo::define C method m {} {return $v$w}\n";
    assert_eq!(
        method_findings(CLASS_MAIN, m, &[], VAR),
        ["1:36 can't read \"w\": no such variable"]
    );
    // Checked on its own.
    assert_eq!(
        ws_findings(&[("/w/m.tcl", m)], "/w/m.tcl", VAR),
        [] as [&str; 0]
    );
    assert_eq!(rule_findings(m, VAR), [] as [&str; 0]);
    // Declarations in other visible files count, and one plume can't read
    // keeps the method abstaining.
    for other in [
        "oo::define C variable w\n",
        "oo::define C variable $x\n",
        "oo::define C $defs\n",
        "oo::define $cls variable w\n",
        "namespace eval ns {oo::define C variable w}\n",
    ] {
        let main = format!("{CLASS_MAIN}{}", sourcing("other.tcl", ""));
        assert_eq!(
            method_findings(&main, m, &[("/w/other.tcl", other)], VAR),
            [] as [&str; 0],
            "{other}"
        );
    }
    // A class created in no visible file.
    assert_eq!(
        method_findings(&sourcing("m.tcl", ""), m, &[], VAR),
        [] as [&str; 0]
    );
    // The class's own file sees another file's declarations too.
    let main = format!(
        "oo::class create C {{variable v; method n {{}} {{return $v$w}}}}\n{}",
        sourcing("other.tcl", "")
    );
    let files = [
        ("/w/main.tcl", main.as_str()),
        ("/w/other.tcl", "oo::define C variable w\n"),
    ];
    assert_eq!(ws_findings(&files, "/w/main.tcl", VAR), [] as [&str; 0]);
    let files = [
        ("/w/main.tcl", main.as_str()),
        ("/w/other.tcl", "oo::define C variable $x\n"),
    ];
    assert_eq!(ws_findings(&files, "/w/main.tcl", VAR), [] as [&str; 0]);
}

#[test]
fn cross_file_class_variables_unused() {
    assert_eq!(
        method_findings(
            CLASS_MAIN,
            "oo::define C method m {} {set t 1; return}\n",
            &[],
            UNUSED
        ),
        ["1:31 variable \"t\" is set but never read"]
    );
    // A class variable outlives the method.
    assert_eq!(
        method_findings(
            CLASS_MAIN,
            "oo::define C method m {} {set v 1; return}\n",
            &[],
            UNUSED
        ),
        [] as [&str; 0]
    );
    assert_eq!(
        method_findings(
            CLASS_MAIN,
            "oo::define C method m {a} {}\n",
            &[],
            "unused-parameter"
        ),
        ["1:24 parameter \"a\" is never used"]
    );
    // Checked on its own, the method abstains.
    let m = "oo::define C method m {a} {set t 1; return}\n";
    for rule in [UNUSED, "unused-parameter"] {
        assert_eq!(
            ws_findings(&[("/w/m.tcl", m)], "/w/m.tcl", rule),
            [] as [&str; 0],
            "{rule}"
        );
    }
}

/// Fix round 1, review of 6599124: false findings of the global-scope
/// check, each run by tclsh 8.6.14 without error.
#[test]
fn global_scope_variables_abstain_fix_1() {
    // Global code plume can't read, in a visible file or in
    // the checked one, may set any global.
    for extra in [
        "set body {set ::x 1}\nnamespace eval ns $body\n",
        "namespace eval ns {}\nset body {set ::x 1}\nnamespace inscope ns $body\n",
        "set c {set x 1}\nafter 0 $c; update\n",
        "set cmd {set x 1}\n{*}$cmd\n",
        "set l {{} {uplevel #0 {set x 1}}}\napply $l\n",
        "set s {[set x 1]}\nsubst $s\n",
    ] {
        let main = main_sourcing_lib(extra);
        assert_eq!(
            lib_findings(&main, "puts $x", VAR, LintOptions::default()),
            [] as [&str; 0],
            "{extra}"
        );
    }
    let main = main_sourcing_lib("");
    assert_eq!(
        lib_findings(
            &main,
            "set cmd {set x 1}\n{*}$cmd\nputs $x",
            VAR,
            LintOptions::default()
        ),
        [] as [&str; 0]
    );
    // Code plume can't read in a proc body runs in the proc's frame: the check stays.
    let main = main_sourcing_lib("proc p {} {{*}$cmd}\n");
    assert_eq!(
        lib_findings(&main, "puts $x", VAR, LintOptions::default()),
        ["1:6 can't read \"x\": no such variable"]
    );
    // A file sourced at top level by one sourced in a proc
    // body or a namespace runs there too.
    let a = sourcing("lib.tcl", "");
    for main in [
        format!(
            "proc load {{}} {{set x 1; {}}}\nload\n",
            sourcing("a.tcl", "").trim_end()
        ),
        format!(
            "namespace eval app {{variable x 1; {}}}\n",
            sourcing("a.tcl", "").trim_end()
        ),
    ] {
        let files = [
            ("/w/main.tcl", main.as_str()),
            ("/w/a.tcl", a.as_str()),
            ("/w/lib.tcl", "puts $x\n"),
        ];
        assert_eq!(
            ws_findings(&files, "/w/lib.tcl", VAR),
            [] as [&str; 0],
            "{main}"
        );
    }
    // A root's read of `$::tool_var`, a namespace read and a
    // proc body's `$::tool_var` are environment evidence.
    for pre in [
        "puts $::tool_var\n",
        "namespace eval ns {puts $tool_var}\n",
        "proc p {} {puts $::tool_var}\n",
    ] {
        let run = format!("{pre}{}", sourcing("lib.tcl", ""));
        let files = [
            ("/w/run.tcl", run.as_str()),
            ("/w/lib.tcl", "puts $tool_var\n"),
        ];
        assert_eq!(
            ws_findings(&files, "/w/lib.tcl", VAR),
            [] as [&str; 0],
            "{pre}"
        );
    }
    // `array exists` guards as `info exists` does.
    let main = main_sourcing_lib("");
    assert_eq!(
        lib_findings(
            &main,
            "if {[array exists opt]} {puts $opt(a)}",
            VAR,
            LintOptions::default()
        ),
        [] as [&str; 0]
    );
}

/// A method call through a typed receiver of a class complete
/// in the context, whose hierarchy has no method that reaches into its
/// caller's frame, runs a visible method body, as a proc call does: it
/// doesn't make global facts unknowable.
#[test]
fn typed_method_calls_keep_global_scope_checks() {
    let class = "oo::class create C {method m {args} {return 1}}\n";
    for calls in [
        "set o [C new]\n$o m\n",
        "set o [C new]\nputs [$o m]\n",
        "C create obj\nobj m\n",
    ] {
        let main = main_sourcing_lib(&format!("{class}{calls}"));
        assert_eq!(
            lib_findings(&main, "puts $x", VAR, LintOptions::default()),
            ["1:6 can't read \"x\": no such variable"],
            "{calls}"
        );
    }
    // In the checked file itself.
    let main = main_sourcing_lib(class);
    assert_eq!(
        lib_findings(
            &main,
            "set o [C new]\n$o m\nputs $x",
            VAR,
            LintOptions::default()
        ),
        ["3:6 can't read \"x\": no such variable"]
    );
    // A call plume can't follow into a visible method body still may set
    // any global: an untyped receiver, a class whose hierarchy isn't
    // complete, or one with a method that runs code in its caller's frame
    // (tclsh 8.6.14 runs each without error).
    for extra in [
        "set o [C new]\nset p $o\n$p m\n",
        "oo::class create D {superclass Ext; method m {} {}}\nset o [D new]\n$o m\n",
        "oo::class create R {method run {s} {uplevel 1 $s}}\nset o [R new]\n$o run {set x 1}\n",
        // Fix round 1: a receiver retyped by a proc, by a namespace body,
        // or to a class with a forward or an object with methods of its
        // own, may run code in the caller's frame (tclsh 8.6.14 sets `x`
        // in each).
        "oo::class create R {method m {s} {uplevel 1 $s}}\nproc reset {} {global o; set o [R new]}\nset o [C new]\nreset\nset s {set x 1}\n$o m $s\n",
        "proc hp {m s} {uplevel 1 $s}\nset o [C new]\nnamespace eval ns {set o hp}\nset s {set x 1}\n$o m $s\n",
        "proc helper {s} {uplevel 1 $s}\noo::class create F {forward m helper}\nset o [F new]\nset s {set x 1}\n$o m $s\n",
        "proc helper {s} {uplevel 1 $s}\nC create obj\noo::objdefine obj forward m helper\nproc reset {} {global o; set o obj}\nset o [C new]\nreset\nset s {set x 1}\n$o m $s\n",
        // Fix round 2: a method that calls a proc reaching past its caller,
        // directly or through a mixin; an object command replaced under a
        // computed name, through `unknown`, or by a trace that retypes the
        // receiver; and a proc that retypes it through `global` to a
        // command that sets the variable its argument names (tclsh 8.6.14
        // sets `x` in each).
        "proc helper {s} {uplevel 2 $s}\noo::class create H {method m {s} {helper $s}}\nset o [H new]\nset s {set x 1}\n$o m $s\n",
        "proc helper {s} {uplevel 2 $s}\noo::class create M {method m {s} {helper $s}}\noo::class create H {mixin M}\nset o [H new]\nset s {set x 1}\n$o m $s\n",
        "proc hp {m s} {uplevel 1 $s}\nset o [C new]\nrename $o {}\ninterp alias {} $o {} hp\nset s {set x 1}\n$o m $s\n",
        "set o [C new]\nrename $o {}\nproc $o {m s} {uplevel 1 $s}\nset s {set x 1}\n$o m $s\n",
        "set o [C new]\nrename $o {}\nproc unknown {args} {uplevel 1 [lindex $args end]}\nset s {set x 1}\n$o m $s\n",
        "proc hp {m s} {uplevel 1 $s}\nset o [C new]\ntrace add variable o read {apply {{a b c} {uplevel 1 {set o hp}}}}\nset s {set x 1}\n$o m $s\n",
        "proc reset {} {global o; set o lassign}\nset o [C new]\nreset\nset s x\n$o m $s\n",
    ] {
        let main = main_sourcing_lib(&format!("{class}{extra}"));
        assert_eq!(
            lib_findings(&main, "puts $x", VAR, LintOptions::default()),
            [] as [&str; 0],
            "{extra}"
        );
    }
    // Another visible file: fix round 1's repro 2 (it retypes the
    // receiver to a class whose method reaches into its caller), a retype
    // to a command that sets the variable its argument names, and a proc
    // reaching past its caller that a method calls (tclsh 8.6.14 sets `x`
    // in each).
    for (before, a, after) in [
        (
            "set o [C new]\n",
            "oo::class create R {method m {s} {uplevel 1 $s}}\nset o [R new]\n",
            "set s {set x 1}\n$o m $s\n",
        ),
        ("set o [C new]\n", "set o lassign\n", "set s x\n$o m $s\n"),
        (
            "",
            "proc helper {s} {uplevel 2 $s}\n",
            "oo::class create H {method m {s} {helper $s}}\nset o [H new]\nset s {set x 1}\n$o m $s\n",
        ),
    ] {
        let main = format!(
            "{class}{before}{}{after}{}",
            sourcing("a.tcl", ""),
            sourcing("lib.tcl", "")
        );
        let files = [
            ("/w/main.tcl", main.as_str()),
            ("/w/a.tcl", a),
            ("/w/lib.tcl", "puts $x\n"),
        ];
        assert_eq!(
            ws_findings(&files, "/w/lib.tcl", VAR),
            [] as [&str; 0],
            "{a}"
        );
    }
}

const METHOD: &str = "unknown-method";

/// Extra workspace files: `(path, text)`.
type Files = Vec<(&'static str, &'static str)>;

/// `/w/main.tcl`: sources each of `files`, runs `code` at the top level,
/// then sources `lib.tcl`.
fn calling(files: &[&str], code: &str) -> String {
    let mut main: String = files.iter().map(|f| sourcing(f, "")).collect();
    main.push_str(code);
    main.push_str(&sourcing("lib.tcl", ""));
    main
}

/// The first line of the code of a row that passes a script on as `$s`.
macro_rules! set_s {
    () => {
        "set s {set x 1}\n"
    };
}

const READS_X: &str = "puts $x\n";

/// `(files, sourced, code, lib)`: `/w/main.tcl` is [`calling`]`(sourced, code)`,
/// and `lib.tcl`, which reads the variable the call may set, is `lib`.
type Reaching = (Extra, Sourced, &'static str, &'static str);
/// Like [`Reaching`], where `lib.tcl` is [`READS_X`].
type NotReaching = (Extra, Sourced, &'static str);
type Extra = &'static [(&'static str, &'static str)];
type Sourced = &'static [&'static str];

const REACHING_CALLS: &[Reaching] = &[
    // The flow-utility idiom (`final/p13`).
    (
        &[("/w/utils.tcl", SET_DEFAULT)],
        &["utils.tcl"],
        "foreach {var val} {x 500} {set_default $var $val}\n",
        READS_X,
    ),
    // In a namespace body: `upvar 1` links a namespace variable.
    (
        &[("/w/utils.tcl", SET_DEFAULT)],
        &["utils.tcl"],
        "set n x\nnamespace eval cfg {set_default $::n 1}\n",
        "puts $cfg::x\n",
    ),
    // `uplevel 1 [list source $f]` (`final/p6`).
    (
        &[
            (
                "/w/utils.tcl",
                "proc source_if_exists {f} {if {[file exists $f]} {uplevel 1 [list source $f]}}\n",
            ),
            ("/w/ov.tcl", "set x 1\n"),
        ],
        &["utils.tcl"],
        "source_if_exists [file join [file dirname [info script]] ov.tcl]\n",
        READS_X,
    ),
    // Two frames up through a proc of a third file.
    (
        &[
            ("/w/helper.tcl", "proc helper {s} {uplevel 2 $s}\n"),
            ("/w/wrap.tcl", "proc wrap {s} {helper $s}\n"),
        ],
        &["helper.tcl", "wrap.tcl"],
        concat!(set_s!(), "wrap $s\n"),
        READS_X,
    ),
    // A method of the class of a literal object (`final/p4d`), the class in
    // another file.
    (
        &[(
            "/w/cls.tcl",
            "oo::class create C {method m {s} {uplevel 1 $s}}\n",
        )],
        &["cls.tcl"],
        concat!("C create obj\n", set_s!(), "obj m $s\n"),
        READS_X,
    ),
    (
        &[],
        &[],
        concat!(
            "oo::class create C {method m {s} {uplevel 1 $s}}\nC create obj\n",
            set_s!(),
            "obj m $s\n"
        ),
        READS_X,
    ),
    // The object's own method (`final/p4b`), or a mixin of its own.
    (
        &[],
        &[],
        concat!(
            "oo::class create C {method m {s} {return}}\nC create obj\noo::objdefine obj method m {s} {uplevel 1 $s}\n",
            set_s!(),
            "obj m $s\n"
        ),
        READS_X,
    ),
    (
        &[],
        &[],
        concat!(
            "oo::class create M {method m {s} {uplevel 1 $s}}\noo::class create C {method m {s} {return}}\nC create obj\noo::objdefine obj mixin M\n",
            set_s!(),
            "obj m $s\n"
        ),
        READS_X,
    ),
    // A class's own method (`final/p4e`), and a constructor.
    (
        &[],
        &[],
        concat!(
            "oo::class create Cfg {self method load {s} {uplevel 1 $s}}\n",
            set_s!(),
            "Cfg load $s\n"
        ),
        READS_X,
    ),
    (
        &[],
        &[],
        concat!(
            "oo::class create C {constructor {s} {uplevel 1 $s}}\n",
            set_s!(),
            "C create obj $s\n"
        ),
        READS_X,
    ),
];

/// Positive controls: a proc that doesn't reach, a reaching proc that names
/// its variable by a literal (it defines only `a`), a `source` in a proc's
/// own frame, and a method that doesn't reach.
const NOT_REACHING_CALLS: &[NotReaching] = &[
    (
        &[("/w/utils.tcl", "proc note {var val} {puts $var}\n")],
        &["utils.tcl"],
        "foreach {var val} {x 500} {note $var $val}\n",
    ),
    (
        &[("/w/utils.tcl", SET_DEFAULT)],
        &["utils.tcl"],
        "set_default a 1\n",
    ),
    (
        &[
            ("/w/utils.tcl", "proc load_file {f} {source $f}\n"),
            ("/w/ov.tcl", "set x 1\n"),
        ],
        &["utils.tcl"],
        "load_file [file join [file dirname [info script]] ov.tcl]\n",
    ),
    (
        &[("/w/cls.tcl", "oo::class create C {method m {s} {return}}\n")],
        &["cls.tcl"],
        concat!("C create obj\n", set_s!(), "obj m $s\n"),
    ),
];

/// Final review C2: a top-level call of a proc or method of another file
/// that reaches into its caller's frame may set any global, so the global
/// facts of the files that see the call are unknowable.
/// tclsh 8.6.14 runs each row of [`REACHING_CALLS`], and fails each of
/// [`NOT_REACHING_CALLS`] with `can't read "x": no such variable`.
#[test]
fn global_scope_variables_after_reaching_calls() {
    let check = |extra: Extra, main: &str, lib: &str| {
        let mut files = vec![("/w/main.tcl", main), ("/w/lib.tcl", lib)];
        files.extend_from_slice(extra);
        ws_findings(&files, "/w/lib.tcl", VAR)
    };
    for &(extra, sourced, code, lib) in REACHING_CALLS {
        let main = calling(sourced, code);
        assert_eq!(check(extra, &main, lib), [] as [&str; 0], "{main}");
    }
    let found = ["1:6 can't read \"x\": no such variable"];
    for &(extra, sourced, code) in NOT_REACHING_CALLS {
        let main = calling(sourced, code);
        assert_eq!(check(extra, &main, READS_X), found, "{main}");
    }
}

/// A one-file workspace. The constructor's body isn't empty: tclsh
/// 8.6.14 deletes a constructor with an empty body, and then
/// accepts `C new`.
const OO_A: &str = "oo::class create C {
    constructor {a {b 1}} {list $a $b}
    method m {x} {my Helper}
    method Helper {} {}
}
set o [C new 1]
$o m 1
$o bogus
$o Helper
C create obj 1
obj m 1 2
C new
$o destroy
";

/// Unknown and unexported methods, and method and constructor
/// arity, with tclsh 8.6.14's own usage strings.
#[test]
fn methods_and_constructors() {
    let files = [("/w/a.tcl", OO_A)];
    assert_eq!(
        ws_findings(&files, "/w/a.tcl", METHOD),
        [
            "8:4 unknown method \"bogus\" for class \"C\"",
            "9:4 method \"Helper\" of class \"C\" isn't exported, so only \"my Helper\" can call it"
        ]
    );
    assert_eq!(
        ws_findings(&files, "/w/a.tcl", ARGS),
        [
            "11:1 wrong # args: should be \"obj m x\"",
            "12:1 wrong # args: should be \"C new a ?b?\""
        ]
    );
    // `C create NAME` takes the name before the constructor's arguments.
    let files = [(
        "/w/a.tcl",
        "oo::class create C {constructor {a {b 1}} {list $a $b}}\nC create x\nC create y 1 2 3\nC create z 1\n",
    )];
    assert_eq!(
        ws_findings(&files, "/w/a.tcl", ARGS),
        [
            "2:1 wrong # args: should be \"C create x a ?b?\"",
            "3:1 wrong # args: should be \"C create y a ?b?\""
        ]
    );
    // An unexported method called from outside fails as `unknown method`
    // whatever its arguments (tclsh 8.6.14), so only `unknown-method`
    // reports it (final review M3); `my Helper 1` and an exported method
    // are still checked.
    let files = [(
        "/w/a.tcl",
        "oo::class create C {
    method Helper {} {return}
    method run {} {return}
    method go {} {my Helper 1}
}
C create obj
proc go {} {
    set o [C new]
    $o Helper 1
    $o run 1
    obj Helper 1
}
",
    )];
    assert_eq!(
        ws_findings(&files, "/w/a.tcl", ARGS),
        [
            "4:19 wrong # args: should be \"my Helper\"",
            "10:5 wrong # args: should be \"$o run\""
        ]
    );
    assert_eq!(
        ws_findings(&files, "/w/a.tcl", METHOD),
        [
            "9:8 method \"Helper\" of class \"C\" isn't exported, so only \"my Helper\" can call it",
            "11:9 method \"Helper\" of class \"C\" isn't exported, so only \"my Helper\" can call it"
        ]
    );
    // `lint` resolves no class.
    assert_eq!(rule_findings(OO_A, METHOD), [] as [&str; 0]);
    assert_eq!(rule_findings(OO_A, ARGS), [] as [&str; 0]);
}

/// Working code whose `unexport`s and constructors don't hold for the call:
/// tclsh 8.6.17 runs every row but the last two, which fail as reported.
#[test]
fn redefined_methods_and_constructors() {
    const CTOR: &str = "oo::class create C {constructor {a} {list $a}}\n";
    let findings = |text: &str| {
        let files = [("/w/a.tcl", text)];
        let mut found = ws_findings(&files, "/w/a.tcl", METHOD);
        found.extend(ws_findings(&files, "/w/a.tcl", ARGS));
        found
    };
    for text in [
        "oo::class create C {unexport m; method m {} {}}\nset o [C new]\n$o m\n".to_owned(),
        "oo::class create P {method m {} {}; unexport m}\noo::class create C {superclass P; method m {} {}}\nset o [C new]\n$o m\n".to_owned(),
        "oo::class create C {method m {} {}}\nproc hide {} {oo::define C unexport m}\nset o [C new]\n$o m\n".to_owned(),
        format!("{CTOR}if {{$argc > 9}} {{oo::define C constructor {{a b}} {{list $a}}}}\nC new 1\n"),
        format!("{CTOR}proc late {{}} {{oo::define C constructor {{a b}} {{list $a}}}}\nC new 1\nlate\nC new 1 2\n"),
        format!("if {{$argc < 9}} {{\n{CTOR}}} else {{\noo::class create C {{constructor {{a b}} {{list $a}}}}\n}}\nC new 1\n"),
        format!("{CTOR}C destroy\noo::class create C\nC new 1 2\n"),
    ] {
        assert_eq!(findings(&text), [] as [&str; 0], "{text}");
    }
    assert_eq!(
        findings("oo::class create C {method m {} {}; unexport m}\nset o [C new]\n$o m\n"),
        ["3:4 method \"m\" of class \"C\" isn't exported, so only \"my m\" can call it"]
    );
    assert_eq!(
        findings(&format!(
            "{CTOR}oo::define C constructor {{a b}} {{list $a}}\nC new 1\n"
        )),
        ["3:1 wrong # args: should be \"C new a b\""]
    );
}

const BASE: &str = "oo::class create Base {method run {} {my step; my nostep}}\n";

/// A file that sources `base.tcl` and defines a subclass of `Base` with
/// `step`'s params.
fn subclass(name: &str, params: &str) -> String {
    sourcing(
        "base.tcl",
        &format!("oo::class create {name} {{superclass Base; method step {{{params}}} {{}}}}\n"),
    )
}

/// Review Focus 4: `my m` is checked against the class and every visible
/// subclass.
#[test]
fn abstract_base_classes() {
    let impl_ = subclass("Impl", "");
    let files = [("/w/base.tcl", BASE), ("/w/impl.tcl", impl_.as_str())];
    assert_eq!(
        ws_findings(&files, "/w/base.tcl", METHOD),
        ["1:51 unknown method \"nostep\" for class \"Base\""]
    );
    assert_eq!(ws_findings(&files, "/w/base.tcl", ARGS), [] as [&str; 0]);
    // Every subclass that has the method agrees on its params.
    let base = "oo::class create Base {method run {} {my step 1}}\n";
    let files = [("/w/base.tcl", base), ("/w/impl.tcl", impl_.as_str())];
    assert_eq!(
        ws_findings(&files, "/w/base.tcl", ARGS),
        ["1:39 wrong # args: should be \"my step\""]
    );
    // A second subclass in another visible file disagrees.
    let second = subclass("Impl2", "a");
    for base in [BASE, base] {
        let files = [
            ("/w/base.tcl", base),
            ("/w/impl.tcl", impl_.as_str()),
            ("/w/impl2.tcl", second.as_str()),
        ];
        assert_eq!(ws_findings(&files, "/w/base.tcl", ARGS), [] as [&str; 0]);
    }
    // Checked on its own, `step` is nowhere.
    let files = [("/w/base.tcl", BASE)];
    assert_eq!(
        ws_findings(&files, "/w/base.tcl", METHOD),
        [
            "1:42 unknown method \"step\" for class \"Base\"",
            "1:51 unknown method \"nostep\" for class \"Base\""
        ]
    );
}

/// Constructors are inherited; with none in a complete hierarchy, any
/// arguments are accepted (tclsh 8.6.14).
#[test]
fn inherited_constructors() {
    let g = sourcing("a.tcl", "oo::class create G {superclass C}\nG new\n");
    let files = [("/w/a.tcl", OO_A), ("/w/g.tcl", g.as_str())];
    assert_eq!(
        ws_findings(&files, "/w/g.tcl", ARGS),
        ["3:1 wrong # args: should be \"G new a ?b?\""]
    );
    let files = [("/w/f.tcl", "oo::class create F\nF new a b c\n")];
    assert_eq!(ws_findings(&files, "/w/f.tcl", ARGS), [] as [&str; 0]);
}

/// `/w/main.tcl` for [`methods_abstain_after_code_plume_cant_read`]: it
/// sources `shapes.tcl` (class `Rect` with `area {}`), runs `code`, then
/// calls `$r extra` and `$r area 1` in a proc.
fn rect_main(code: &str) -> String {
    format!(
        "{}{code}\nproc go {{}} {{\n    set r [Rect new]\n    $r extra\n    $r area 1\n}}\ngo\n",
        sourcing("shapes.tcl", "")
    )
}

/// The `unknown-method` and `command-args` findings of `/w/main.tcl` =
/// `main`, next to `shapes.tcl` and `extra` files.
fn rect_findings(main: &str, extra: &[(&str, &str)]) -> Vec<String> {
    let mut files = vec![
        (
            "/w/shapes.tcl",
            "oo::class create Rect {method area {} {return 1}}\n",
        ),
        (
            "/w/ext/ext.tcl",
            "oo::define Rect method extra {} {return extra}\n",
        ),
        ("/w/main.tcl", main),
    ];
    files.extend_from_slice(extra);
    let mut findings = ws_findings(&files, "/w/main.tcl", METHOD);
    findings.extend(ws_findings(&files, "/w/main.tcl", ARGS));
    findings
}

/// Final review I1: code plume can't read may add methods to any class
/// (`oo::define Rect method extra …`), so method and constructor checks
/// abstain when a file the checked file sees has some, as `unknown-command`
/// does. tclsh 8.6.14 runs each row's `$r extra` (with
/// `EXT=ext/ext.tcl`, `ext.tcl` in the run directory, and `plugin` on
/// `TCLLIBPATH` defining the method).
#[test]
fn methods_abstain_after_code_plume_cant_read() {
    const S: &str = "set s {oo::define Rect method extra {} {return extra}}\n";
    let found = [
        "5:8 unknown method \"extra\" for class \"Rect\"",
        "6:5 wrong # args: should be \"$r area\"",
    ];
    assert_eq!(rect_findings(&rect_main(""), &[]), found);
    for code in [
        "source $env(EXT)".to_owned(),
        "eval [list source ext/ext.tcl]".to_owned(),
        // A relative `source` found nowhere: the run directory may have it.
        "source ext.tcl".to_owned(),
        format!("{S}uplevel #0 $s"),
        format!("{S}namespace eval ns $s"),
        "set cmd [list oo::define Rect method extra {} {return extra}]\n{*}$cmd".to_owned(),
        "catch {package require plugin}".to_owned(),
        // In a proc body too: `oo::define` works from any frame.
        format!("{S}proc ext {{}} {{eval $::s}}\next"),
        "set sub {[oo::define Rect method extra {} {return extra}]}\nsubst $sub".to_owned(),
        // A computed `auto_path` entry may hold the package.
        "lappend auto_path $env(PLUGINS)\npackage require plugin".to_owned(),
    ] {
        let main = rect_main(&code);
        assert_eq!(rect_findings(&main, &[]), [] as [&str; 0], "{code}");
    }
    // In another file the checked file sees: one it sources, or one that
    // sources it.
    let lib = [("/w/lib.tcl", "source $env(EXT)\n")];
    let main = rect_main(&sourcing("lib.tcl", ""));
    assert_eq!(rect_findings(&main, &lib), [] as [&str; 0]);
    let run = format!("{}eval $::env(SETUP)\n", sourcing("main.tcl", ""));
    let run = [("/w/run.tcl", run.as_str())];
    assert_eq!(rect_findings(&rect_main(""), &run), [] as [&str; 0]);
    // Positive controls: a call through a computed command name (`$o m`,
    // as `unknown-command` reads it), a found and readable package, a
    // `source` and a require that Tcl fails on (each reported), and
    // unread code in a file the checked file can't see.
    for (code, extra) in [
        ("proc each {o} {$o area}", vec![]),
        ("package require nosuch", vec![]),
        (
            "source [file join [file dirname [info script]] nosuch.tcl]",
            vec![],
        ),
        (
            "package require foo",
            vec![
                ("/w/foo/pkgIndex.tcl", FOO_INDEX),
                ("/w/foo/foo.tcl", "package provide foo 1.3\n"),
            ],
        ),
        ("", vec![("/w/elsewhere.tcl", "source $env(EXT)\n")]),
    ] {
        assert_eq!(rect_findings(&rect_main(code), &extra), found, "{code}");
    }
}

/// The class `C` of [`OO_A`], a class `D` with a method `d`, and an object
/// `$o` of `C`, for [`methods_that_abstain`].
const OO_C: &str = "oo::class create C {
    constructor {a {b 1}} {list $a $b}
    method m {x} {}
}
oo::class create D {method d {} {}}
set o [C new 1]
";

/// The rows of [`methods_that_abstain`] that are one file after `OO_C`.
const ABSTAINING_METHODS: &[&str] = &[
    // Built-in methods, a method name that isn't a receiver, a
    // forward.
    "oo::class create K {method k {} {my variable x; my eval {}; [self] m 1}; method m {a} {}}\nK create k\nk k\n",
    "oo::define C forward fw list\n$o fw 1 2\n",
    // An `unknown` method takes every name.
    "oo::class create U {method unknown args {}; method u {} {my nothing}}\nset u [U new]\n$u bogus\n$u u\n",
    // Hierarchies plume can't see whole.
    "oo::class create X {superclass Ext; method x {} {my nothing}}\nset x [X new]\n$x bogus\nX new 1 2 3\n",
    "oo::define C method $n {} {}\n$o bogus\n$o m 1 2\nC new\n",
    "oo::define C deletemethod m\n$o bogus\n$o m 1 2\n",
    // A filter takes every call (tclsh runs both).
    "oo::define C {method f args {}; filter f}\n$o bogus\n$o m 1 2\n",
    // A mixin's methods are the object's.
    "oo::class create M {method mx {} {}}\noo::class create E {mixin M}\nset e [E new]\n$e mx\n",
    // Expanded arguments, `next`.
    "$o m {*}$args\n",
    "oo::define C method n {} {next 1 2}\n",
    // A renamed object.
    "C create obj 1\nrename obj o2\no2 bogus\nobj bogus\n",
    // `dict create a 1` makes no object of a class.
    "dict create a 1\na foo\n",
    // Ruling R1: a visible proc with the name may be what runs (tclsh
    // runs the proc defined after `create`, and `proc C` replaces the
    // class).
    "C create obj 1\nproc obj {args} {}\nobj m 1 2\nobj bogus\n",
    // Class objects with methods of their own may make `new` and
    // `create` anything.
    "oo::class create S {constructor {a} {list $a}; self method new {args} {D new}}\nS new\nset s [S new]\n$s d\n",
    "oo::class create T {constructor {a} {list $a}}\noo::objdefine T method create {args} {D create ::t}\nT create t 1 2 3\nt d\n",
    "oo::class create V {constructor {a} {list $a}}\noo::define V self forward new list\nV new\n",
    // A literal `oo::objdefine` may give any object methods of its own.
    "oo::class create W {method w {} {my extra}}\nW create wo\noo::objdefine wo method extra {} {}\nwo w\n",
    // A computed object name.
    "C create $n\n",
    // A global receiver another scope or file may retype.
    "proc reset {} {global o; set o [D new]}\nreset\n$o d\n",
    "proc reset {} {set ::o [D new]}\nreset\n$o d\n",
    "proc reset {} {upvar #0 o x; set x [D new]}\nreset\n$o d\n",
    "namespace eval ns {set o [D new]}\n$o d\n",
    // A method that runs code or links names in its caller's frame may
    // retype the receiver there, at the top level or in a proc body
    // (tclsh runs each).
    "oo::define C method run {s} {uplevel 1 $s}\nset s {set o [D new]}\n$o run $s\n$o d\n",
    "oo::define C method run {s} {uplevel 1 $s}\nproc p {s} {set o [C new 1]; $o run $s; $o d}\np {set o [D new]}\n",
    "oo::class create E {method run {} {upvar 1 o x; set x [D new]}}\nproc q {} {set o [E new]; $o run; $o d}\nq\n",
];

/// `(other, calls)`: the text of `other.tcl`, and what the file that sources it
/// then runs.
const ABSTAINING_BESIDE_OTHER: &[(&str, &str)] = &[
    (
        "oo::objdefine $p method x {} {}\n",
        "$o bogus\n$o m 1 2\nC new\n",
    ),
    // Two definitions of `m` disagree.
    ("oo::define C method m {x y} {}\n", "$o m 1 2\n"),
    ("set o [D new]\n", "$o d\n"),
    // A method of another file reaches into its caller,
    // here or at that file's top level.
    (
        "oo::define C method run {s} {uplevel 1 $s}\n",
        "set s {set o [D new]}\n$o run $s\n$o d\nproc p {s} {set o [C new 1]; $o run $s; $o d}\n",
    ),
    (
        "oo::class create R {method run {s} {uplevel 1 $s}}\nset q [R new]\nset s {set o [D new]}\n$q run $s\n",
        "$o d\n",
    ),
    // Ruling R1.
    ("proc C {args} {}\n", "C new\nC create obj 1\n$o bogus\n"),
    (
        "proc obj {args} {}\n",
        "C create obj 1\nobj m 1 2\nobj bogus\n",
    ),
];

/// No `unknown-method` or `command-args` finding. A row that ends in a
/// call plume would otherwise report runs in tclsh 8.6.14 without error;
/// the others are facts plume can't see whole.
#[test]
fn methods_that_abstain() {
    let other = |text: &str| -> (String, Vec<(&'static str, String)>) {
        (
            sourcing("other.tcl", ""),
            vec![("/w/other.tcl", text.to_owned())],
        )
    };
    let mut rows: Vec<(String, Vec<(&'static str, String)>)> = ABSTAINING_METHODS
        .iter()
        .map(|main| ((*main).to_owned(), vec![]))
        .collect();
    // Facts of another visible file.
    for (text, calls) in ABSTAINING_BESIDE_OTHER {
        let (main, extra) = other(text);
        rows.push((format!("{main}{calls}"), extra));
    }
    // Fix round 1's reproduction, on its own.
    let repro = "oo::class create C {method m {} {}; method run {s} {uplevel 1 $s}}\noo::class create D {method d {} {return d}}\nset s {set o [D new]}\nset o [C new]\n$o run $s\nputs [$o d]\n";
    for rule in [METHOD, ARGS] {
        assert_eq!(
            ws_findings(&[("/w/r.tcl", repro)], "/w/r.tcl", rule),
            [] as [&str; 0],
            "{rule}"
        );
    }
    // A `$o` of the file's global scope in a file sourced in a proc.
    rows.push((
        "proc load {} {source [file join [file dirname [info script]] other.tcl]}\nload\n"
            .to_owned(),
        vec![("/w/other.tcl", format!("{OO_C}$o bogus\n"))],
    ));
    for (main, extra) in &rows {
        let main = format!("{OO_C}{main}");
        let mut files: Vec<(&str, &str)> = vec![("/w/main.tcl", main.as_str())];
        files.extend(extra.iter().map(|(p, t)| (*p, t.as_str())));
        for checked in files.iter().map(|(p, _)| *p).collect::<Vec<_>>() {
            for rule in [METHOD, ARGS] {
                assert_eq!(
                    ws_findings(&files, checked, rule),
                    [] as [&str; 0],
                    "{rule} in {checked}: {main}"
                );
            }
        }
    }
}

/// Never-run arms of `if` require and source nothing.
#[test]
fn never_run_if_arms_reach_nothing() {
    let main = "if 0 {package require nosuch}\n";
    assert_eq!(main_findings(main, &[], &[], PACKAGE), [] as [&str; 0]);
    let main = "if 0 {source [file join [file dirname [info script]] nope.tcl]}\n";
    assert_eq!(main_findings(main, &[], &[], SOURCE), [] as [&str; 0]);
    // A proc defined there is not one of the workspace's.
    let files = [
        ("/w/lib.tcl", "if 0 {proc helper {a} {}}\n"),
        ("/w/main.tcl", "source lib.tcl\nhelper 1 2\n"),
    ];
    assert_eq!(
        ws_findings(&files, "/w/main.tcl", "command-args"),
        [] as [&str; 0]
    );
}

/// A visible file that reconfigures a bundled ensemble gives it
/// subcommands everywhere it is seen.
#[test]
fn ensembles_reconfigured_in_another_file() {
    const LIB: &str = "proc ::tcl::dict::getnull {d args} {}\nnamespace ensemble configure dict -map [dict replace [namespace ensemble configure dict -map] getnull ::tcl::dict::getnull]\n";
    let files = [
        ("/w/lib.tcl", LIB),
        (
            "/w/main.tcl",
            "source [file join [file dirname [info script]] lib.tcl]\ndict getnull {a 1} a\nstring getnull a\n",
        ),
        ("/w/other.tcl", "dict getnull {a 1} a\n"),
    ];
    let main = ws_findings(&files, "/w/main.tcl", "command-args");
    assert_eq!(main.len(), 1, "{main:?}");
    assert!(main[0].starts_with("3:8 "), "{main:?}");
    // A file that doesn't see the reconfiguration is still checked.
    assert_eq!(ws_findings(&files, "/w/other.tcl", "command-args").len(), 1);
}

/// A call before the file's own `proc package` is the bundled one, so its
/// requirement counts.
#[test]
fn a_require_before_a_proc_named_package() {
    let main = "package require nosuch\nproc package {text} {}\n";
    assert_eq!(main_findings(main, &[], &[], PACKAGE).len(), 1);
}

/// A driver outside the workspace gives an unknown command its meaning for
/// the rows below: `proc fic {v coll body} {upvar 1 $v x; foreach x $coll
/// {uplevel 1 $body}}`. tclsh 8.6.17 runs each negative row, and fails each
/// control with `can't read "x": no such variable`.
const SET_DEFAULT: &str =
    "proc set_default {var val} {upvar 1 $var v; if {![info exists v]} {set v $val}}\n";

/// The `unknown-variable` findings of `/w/lib.tcl` = `puts $x`, which
/// `/w/main.tcl` sources after `utils.tcl` (= `utils`) and `code`.
fn after_code(utils: &str, code: &str) -> Vec<String> {
    let main = calling(&["utils.tcl"], code);
    let files = [
        ("/w/main.tcl", main.as_str()),
        ("/w/utils.tcl", utils),
        ("/w/ov.tcl", "set x 1\n"),
        ("/w/lib.tcl", "puts $x\n"),
    ];
    ws_findings(&files, "/w/lib.tcl", VAR)
}

/// The code of a top-level possible script may run at the top level: what
/// it calls and loads there counts, as the file's own commands do.
#[test]
fn possible_script_code_reaches_global_facts() {
    const OV: &str = "set f [file join [file dirname [info script]] ov.tcl]\n";
    for code in [
        // Case 1: a reaching proc of another file.
        "set pairs {{x 500}}\nfic pair $pairs {set_default [lindex $pair 0] [lindex $pair 1]}\n"
            .to_owned(),
        "set n x\nnamespace eval cfg {fic p {1} {set_default $::n 1}}\n".to_owned(),
        // Code plume can't read, and what loads code.
        format!("{OV}fic p {{1}} {{source $f}}\n"),
        "fic p {1} {source ov.tcl}\n".to_owned(),
        "fic p {1} {package require plugin}\n".to_owned(),
        "set cmd {set x 1}\nfic p {1} {{*}$cmd}\n".to_owned(),
        "set cmd set\nfic p {1} {$cmd x 1}\n".to_owned(),
        "set body {set ::x 1}\nfic p {1} {namespace eval ns $body}\n".to_owned(),
        // A diverted call, and a method that reaches its caller.
        "oo::class create C {method m {args} {}}\nproc hp {m s} {upvar 1 $s v; set v 1}\nset o [C new]\nfic p {1} {rename $o {}; interp alias {} $o {} hp}\nset s x\n$o m $s\n"
            .to_owned(),
        "oo::class create R {method run {s} {fic p {1} {uplevel 1 $s}}}\nset o [R new]\n$o run {set x 1}\n"
            .to_owned(),
        "oo::class create R {method run {s} {fic p {1} {uplevel 1 $s}}}\nR create obj\nobj run {set x 1}\n"
            .to_owned(),
    ] {
        assert_eq!(after_code(SET_DEFAULT, &code), [] as [&str; 0], "{code}");
    }
    // A global that only a possible script names or writes, in a proc body.
    for body in [
        "set ::x 1",
        "global x; set x 1",
        "upvar #0 x y; set y 1",
        "variable ::x 1",
        "uplevel #0 {set x 1}",
    ] {
        let code = format!("proc init {{}} {{fic p {{1}} {{{body}}}}}\ninit\n");
        assert_eq!(after_code(SET_DEFAULT, &code), [] as [&str; 0], "{code}");
    }
    for code in [
        "fic p {1} {set ::x 1}\n",
        "fic p {1} {upvar #0 x y; set y 1}\n",
    ] {
        assert_eq!(after_code(SET_DEFAULT, code), [] as [&str; 0], "{code}");
    }
    let found = ["1:6 can't read \"x\": no such variable"];
    for code in [
        // Another global's name there.
        "proc init {} {fic p {1} {global y; set y 1; set ::z 1}}\ninit\n",
        // A proc that doesn't reach, and one that names what it sets.
        "proc note {args} {}\nfic p {1} {note $p}\n",
        "fic p {1} {set_default a 1}\n",
        // A `source` in a proc's own frame.
        "proc load_file {f} {fic p {1} {source $f}}\nload_file ov.tcl\n",
    ] {
        assert_eq!(after_code(SET_DEFAULT, code), found, "{code}");
    }
}

/// `my eval` runs its script in a frame of the object's namespace, so
/// `uplevel 2` there reaches the method's caller.
#[test]
fn my_eval_scripts_reach() {
    for code in [
        "oo::class create C {method m {} {my eval {uplevel 2 {set x 1}}}}\nC create obj\nobj m\n",
        "oo::class create C {method m {} {my eval {uplevel 2 {set x 1}}}}\nset o [C new]\n$o m\n",
        "oo::class create C {method m {} {my eval {upvar 2 x y; set y 1}}}\nC create obj\nobj m\n",
    ] {
        assert_eq!(after_code(SET_DEFAULT, code), [] as [&str; 0], "{code}");
    }
    let code = "oo::class create C {method m {} {my eval {set y 1}}}\nC create obj\nobj m\n";
    assert_eq!(
        after_code(SET_DEFAULT, code),
        ["1:6 can't read \"x\": no such variable"]
    );
}

/// The `rule` findings of `/w/a.tcl`, which sources each of `others` and
/// then runs `code`.
fn body_findings(others: &[(&str, &str)], code: &str, rule: &str) -> Vec<String> {
    let mut a = String::new();
    for (path, _) in others {
        a.push_str(&sourcing(path.trim_start_matches("/w/"), ""));
    }
    a.push_str(code);
    let mut files = vec![("/w/a.tcl", a.as_str())];
    files.extend_from_slice(others);
    ws_findings(&files, "/w/a.tcl", rule)
}

/// A proc, method or lambda body that calls a reaching proc of another file
/// abstains, through procs of a third file too.
#[test]
fn proc_bodies_after_reaching_calls_of_other_files() {
    const SET_X: &str = "proc set_x {} {uplevel 1 {set x 1}}\n";
    let utils = |text: &'static str| vec![("/w/utils.tcl", text)];
    let negatives: Vec<(Files, &str)> = vec![
        // Case 5.
        (
            utils(SET_DEFAULT),
            "proc setup {} {foreach {var val} {x 500} {set_default $var $val}; puts $x}\n",
        ),
        // Its possible-script forms.
        (
            utils(SET_DEFAULT),
            "proc setup {l} {fic p $l {set_default [lindex $p 0] 1}; puts $x}\n",
        ),
        (utils(SET_X), "proc f {l} {fic p $l {set_x}; return $x}\n"),
        (utils(SET_X), "apply {{} {set_x; return $x}}\n"),
        (
            utils(SET_X),
            "oo::class create C {method m {} {set_x; return $x}}\n",
        ),
        // Three files: `a` calls `c`, `c` calls `b`, which reaches two
        // frames up.
        (
            vec![
                ("/w/b.tcl", "proc b {} {uplevel 2 {set x 1}}\n"),
                ("/w/c.tcl", "proc c {} {b}\n"),
            ],
            "proc a {} {c; return $x}\n",
        ),
        // The same through a possible script of `c`.
        (
            vec![
                ("/w/b.tcl", "proc b {} {uplevel 2 {set x 1}}\n"),
                ("/w/c.tcl", "proc c {l} {fic p $l {b}}\n"),
            ],
            "proc a {} {c 1; return $x}\n",
        ),
        // A constructor and a method of an object that reach.
        (
            utils("oo::class create C {constructor {} {uplevel 1 {set x 1}}}\n"),
            "proc f {} {C create obj; return $x}\n",
        ),
        (
            utils("oo::class create C {method m {} {uplevel 1 {set x 1}}}\nC create obj\n"),
            "proc f {} {obj m; return $x}\n",
        ),
    ];
    for (others, code) in &negatives {
        assert_eq!(body_findings(others, code, VAR), [] as [&str; 0], "{code}");
    }
    // A callee that reads by `upvar` uses the variable.
    let dump = utils("proc dump {} {upvar 1 target v; puts $v}\n");
    assert_eq!(
        body_findings(&dump, "proc f {} {set target 1; dump}\n", UNUSED),
        [] as [&str; 0]
    );
    // Controls: a callee that doesn't reach, one that names what it sets,
    // one whose `uplevel 1` stops at its caller, and one that reaches the
    // global frame.
    for (others, code, expected) in [
        (
            utils("proc note {var} {puts $var}\n"),
            "proc f {n} {note $n; puts $x}\n",
            "2:27 can't read \"x\": no such variable",
        ),
        (
            utils(SET_DEFAULT),
            "proc f {} {set_default a 1; puts $x}\n",
            "2:34 can't read \"x\": no such variable",
        ),
        (
            vec![
                ("/w/b.tcl", "proc b {} {uplevel 1 {set x 1}}\n"),
                ("/w/c.tcl", "proc c {} {b}\n"),
            ],
            "proc a {} {c; return $x}\n",
            "3:22 can't read \"x\": no such variable",
        ),
        (
            utils("proc g {} {uplevel #0 {set y 1}}\n"),
            "proc a {} {g; return $x}\n",
            "2:22 can't read \"x\": no such variable",
        ),
    ] {
        assert_eq!(body_findings(&others, code, VAR), [expected], "{code}");
    }
}

/// The `unknown-method` and `command-args` findings of `/w/main.tcl`: class
/// `C` with `m {a}`, a command `hp`, `code`, and `others` sourced first.
fn retargeted(others: &[(&str, &str)], code: &str) -> Vec<String> {
    let mut main = String::new();
    for (path, _) in others {
        main.push_str(&sourcing(path.trim_start_matches("/w/"), ""));
    }
    main.push_str("oo::class create C {method m {a} {return $a}}\nproc hp {args} {}\n");
    main.push_str(code);
    let mut files = vec![("/w/main.tcl", main.as_str())];
    files.extend_from_slice(others);
    let mut findings = ws_findings(&files, "/w/main.tcl", METHOD);
    findings.extend(ws_findings(&files, "/w/main.tcl", ARGS));
    findings
}

/// A receiver or named object whose command another one may have replaced.
/// tclsh 8.6.17 runs each negative row without error.
#[test]
fn retargeted_receivers_and_objects() {
    let receiver =
        |before: &str| format!("proc go {{}} {{set o [C new]; {before}$o m 1 2; $o zap}}\ngo\n");
    let retarget = [(
        "/w/r.tcl",
        "proc retarget {o} {rename $o {}; interp alias {} $o {} hp}\n",
    )];
    for code in [
        // Case 4.
        receiver("rename $o {}; interp alias {} $o {} hp; "),
        receiver("rename $o {}; proc $o {args} {}; "),
        receiver("rename $o {}; rename hp $o; "),
        receiver("interp alias {} $o {} hp; "),
        format!("proc unknown {{args}} {{}}\n{}", receiver("rename $o {}; ")),
        format!("namespace unknown hp\n{}", receiver("rename $o {}; ")),
        // A named object with an alias of its name, literal or computed.
        "C create obj\ninterp alias {} obj {} hp\nobj m 1 2\nobj zap\n".to_owned(),
        "proc go {} {C create obj; interp alias {} obj {} hp; obj m 1 2; obj zap}\ngo\n".to_owned(),
        "C create obj\nset n obj\ninterp alias {} $n {} hp\nobj m 1 2\nobj zap\n".to_owned(),
        "C create obj\nset n obj\nrename obj {}\nproc $n {args} {}\nobj m 1 2\nobj zap\n"
            .to_owned(),
    ] {
        assert_eq!(retargeted(&[], &code), [] as [&str; 0], "{code}");
    }
    // In a possible script (`fic`, as above).
    for code in [
        receiver("fic p {1} {rename $o {}; interp alias {} $o {} hp}; "),
        receiver("fic p {1} {rename $o {}; proc $o {args} {}}; "),
        format!(
            "fic p {{1}} {{proc unknown {{args}} {{}}}}\n{}",
            receiver("rename $o {}; ")
        ),
        "C create obj\nfic p {1} {interp alias {} obj {} hp}\nobj m 1 2\nobj zap\n".to_owned(),
        "C create obj\nfic p {1} {rename obj {}; rename hp obj}\nobj m 1 2\nobj zap\n".to_owned(),
        "C create obj\nfic p {1} {rename obj {}; proc obj {args} {}}\nobj m 1 2\nobj zap\n"
            .to_owned(),
    ] {
        assert_eq!(retargeted(&[], &code), [] as [&str; 0], "{code}");
    }
    // The same through another visible file.
    assert_eq!(
        retargeted(&retarget, &receiver("retarget $o; ")),
        [] as [&str; 0]
    );
    let alias = [("/w/r.tcl", "interp alias {} obj {} hp\n")];
    let code = "proc go {} {C create obj; obj m 1 2; obj zap}\n";
    assert_eq!(retargeted(&alias, code), [] as [&str; 0]);
    // Controls: nothing visible replaces the command, with an alias of
    // another name too.
    for alias in ["", "interp alias {} other {} hp\n"] {
        let code = format!("{alias}{}", receiver(""));
        assert_eq!(
            retargeted(&[], &code).len(),
            2,
            "receiver: {code} {:?}",
            retargeted(&[], &code)
        );
        let code = format!("{alias}C create obj\nobj m 1 2\nobj zap\n");
        assert_eq!(
            retargeted(&[], &code).len(),
            2,
            "named: {code} {:?}",
            retargeted(&[], &code)
        );
    }
}

/// Asserts that no row of `rows`, `(others, code)`, has a `rule` finding in
/// `/w/a.tcl`, which sources `others` and runs `code`.
#[track_caller]
fn quiet(rule: &str, rows: &[(&[(&str, &str)], &str)]) {
    for (others, code) in rows {
        assert_eq!(
            body_findings(others, code, rule),
            [] as [&str; 0],
            "{others:?} {code}"
        );
    }
}

/// Asserts that each row of `rows` has one `rule` finding.
#[track_caller]
fn found(rule: &str, rows: &[(&[(&str, &str)], &str)]) {
    for (others, code) in rows {
        let findings = body_findings(others, code, rule);
        assert_eq!(findings.len(), 1, "{others:?} {code} {findings:?}");
    }
}

const FAR: &str = "oo::class create C {method m {} {uplevel 2 {set x 1}}}\nC create obj\n";
const NEAR: &str = "oo::class create C {method m {} {uplevel 1 {set x 1}}}\nC create obj\n";

/// A proc that calls a method reaching two or more frames up reaches its own
/// caller. tclsh 8.6 runs each negative row and fails each
/// control with `can't read "x"`.
#[test]
fn method_reach_passes_through_procs() {
    quiet(
        VAR,
        &[
            (
                &[("/w/c.tcl", FAR)],
                "proc c {} {obj m}\nproc a {} {c; puts $x}\na\n",
            ),
            (
                &[("/w/c.tcl", FAR)],
                "proc c {} {set o [C new]; $o m}\nproc a {} {c; puts $x}\na\n",
            ),
            (
                &[("/w/c.tcl", FAR), ("/w/u.tcl", "proc u {o} {$o m}\n")],
                "proc a {} {u ::obj; puts $x}\na\n",
            ),
            (
                &[(
                    "/w/c.tcl",
                    "oo::class create C {method m {} {uplevel 3 {set x 1}}}\nC create obj\n",
                )],
                "proc d {} {obj m}\nproc c {} {d}\nproc a {} {c; puts $x}\na\n",
            ),
            // The method's class is a superclass.
            (
                &[("/w/c.tcl", FAR)],
                "oo::class create D {superclass C}\nproc c {} {set o [D new]; $o m}\nproc a {} {c; puts $x}\na\n",
            ),
            // One frame, called here through a computed name.
            (&[("/w/c.tcl", NEAR)], "proc a {o} {$o m; puts $x}\na obj\n"),
        ],
    );
    found(
        VAR,
        &[
            (
                &[("/w/c.tcl", NEAR)],
                "proc c {} {obj m}\nproc a {} {c; puts $x}\na\n",
            ),
            (
                &[("/w/c.tcl", NEAR), ("/w/u.tcl", "proc u {o} {$o m}\n")],
                "proc a {} {u ::obj; puts $x}\na\n",
            ),
            // Another class's method reaches, not this one's.
            (
                &[("/w/c.tcl", FAR)],
                "oo::class create D {method m {} {}}\nproc c {} {set o [D new]; $o m}\nproc a {} {c; puts $x}\na\n",
            ),
        ],
    );
}

/// `tailcall CMD` runs CMD in the caller's frame. tclsh 8.6 runs
/// each negative row and fails each control.
#[test]
fn tailcall_runs_in_the_callers_frame() {
    const SX: &str = "proc sx {} {uplevel 1 {set x 1}}\n";
    const SXX: &str = "proc sxx {} {uplevel 2 {set x 1}}\n";
    quiet(
        VAR,
        &[
            (
                &[("/w/sx.tcl", SX)],
                "proc w {} {tailcall sx}\nproc a {} {w; puts $x}\na\n",
            ),
            (
                &[("/w/w.tcl", "proc w {} {tailcall set x 1}\n")],
                "proc a {} {w; puts $x}\na\n",
            ),
            (
                &[("/w/sx.tcl", SXX)],
                "proc w {} {tailcall sxx}\nproc v {} {w}\nproc a {} {v; puts $x}\na\n",
            ),
            (
                &[],
                "proc w {} {tailcall uplevel 1 {set x 1}}\nproc v {} {w}\nproc a {} {v; puts $x}\na\n",
            ),
            // A name the call passes on, and one the tail call gives.
            (
                &[("/w/s.tcl", "proc sn {n} {upvar 1 $n v; set v 1}\n")],
                "proc w {n} {tailcall sn $n}\nproc a {} {set n x; w $n; puts $x}\na\n",
            ),
            (
                &[("/w/s.tcl", "proc sn {n} {upvar 1 $n v; set v 1}\n")],
                "proc w {} {tailcall sn x}\nproc a {} {w; puts $x}\na\n",
            ),
            (
                &[],
                "proc sx {} {uplevel 1 {set x 1}}\nproc w {} {set c sx; tailcall $c}\nproc a {} {w; puts $x}\na\n",
            ),
            (
                &[("/w/c.tcl", NEAR)],
                "proc w {} {tailcall obj m}\nproc a {} {w; puts $x}\na\n",
            ),
            (
                &[("/w/sx.tcl", SX)],
                "oo::class create C {method m {} {tailcall sx}}\nC create obj\nproc a {} {obj m; puts $x}\na\n",
            ),
            // A command no visible file defines.
            (
                &[],
                "proc w {} {tailcall tool_cmd}\nproc a {} {w; puts $x}\n",
            ),
        ],
    );
    found(
        VAR,
        &[
            (
                &[],
                "proc w {} {tailcall string length abc}\nproc a {} {w; puts $x}\na\n",
            ),
            (
                &[("/w/q.tcl", "proc q {} {return 1}\n")],
                "proc w {} {tailcall q}\nproc a {} {w; puts $x}\na\n",
            ),
            (
                &[],
                "proc w {} {tailcall set x 1}\nproc v {} {w}\nproc a {} {v; puts $x}\na\n",
            ),
        ],
    );
}

/// `eval` of a script plume can't read may reach the caller, and only a
/// callee that runs a parameter as a script passes its reach by arguments on.
/// tclsh 8.6 runs each negative row and fails each control.
#[test]
fn eval_of_a_value_reaches_the_caller() {
    quiet(
        VAR,
        &[
            (
                &[(
                    "/w/p.tcl",
                    "proc p {} {set s {uplevel 1 {set x 1}}; eval $s}\n",
                )],
                "proc a {} {p; puts $x}\na\n",
            ),
            (
                &[("/w/p.tcl", "proc p {s} {eval $s}\n")],
                "proc a {} {set s {uplevel 1 {set x 1}}; p $s; puts $x}\na\n",
            ),
            // Two scripts deep.
            (
                &[
                    ("/w/p.tcl", "proc p {s} {uplevel 1 $s}\n"),
                    ("/w/q.tcl", "proc q {s} {p $s}\n"),
                ],
                "proc a {} {set s {uplevel 1 {set x 1}}; q $s; puts $x}\na\n",
            ),
        ],
    );
    found(
        VAR,
        &[
            (
                &[("/w/p.tcl", "proc p {} {eval {set y 1}}\n")],
                "proc a {} {p; puts $x}\na\n",
            ),
            (
                &[("/w/p.tcl", "proc p {s} {eval $s}\n")],
                "proc a {} {p {set y 1}; puts $x}\na\n",
            ),
            // `callee` links a name of `mid`'s frame alone.
            (
                &[(
                    "/w/p.tcl",
                    "proc callee {n} {upvar 1 $n v; set v 1}\nproc mid {n} {callee $n}\n",
                )],
                "proc a {} {set n x; mid $n; puts $x}\na\n",
            ),
            // `::info` is the bundled command, not `ns::info`.
            (
                &[(
                    "/w/p.tcl",
                    "namespace eval ns {proc info {} {uplevel 1 {set q 1}}}\n",
                )],
                "proc a {} {::info commands; puts $q}\na\n",
            ),
            (
                &[],
                "namespace eval ns {proc info {} {uplevel 1 {set q 1}}}\nproc a {} {::info commands; puts $q}\na\n",
            ),
        ],
    );
}

/// A receiver remade by a command that makes one under a computed name. tclsh
/// 8.6 runs each negative row and fails the controls with `wrong # args` and
/// `unknown method`.
#[test]
fn receivers_remade_under_computed_names() {
    let go =
        |remake: &str| format!("proc go {{}} {{set o [C new]; {remake}$o m 1 2; $o zap}}\ngo\n");
    let class = "oo::class create D {method m {args} {}; method zap {} {}}\n";
    for code in [
        format!("{class}{}", go("rename $o {}; D create $o; ")),
        format!("{class}D create k\n{}", go("rename $o {}; oo::copy k $o; ")),
        format!(
            "namespace eval ens {{proc m {{args}} {{}}; proc zap {{}} {{}}}}\n{}",
            go(
                "rename $o {}; namespace ensemble create -command $o -map {m ::ens::m zap ::ens::zap}; "
            )
        ),
        go("rename $o {}; tcl::OptProc $o {args} {}; "),
        go("rename $o {}; oo::class create $o {self method m {args} {}; self method zap {} {}}; "),
        format!("{class}{}", go("fic p {1} {rename $o {}; D create $o}; ")),
    ] {
        assert_eq!(retargeted(&[], &code), [] as [&str; 0], "{code}");
    }
    let remake = [(
        "/w/r.tcl",
        "oo::class create D {method m {args} {}; method zap {} {}}\nproc remake {o} {rename $o {}; D create $o}\n",
    )];
    assert_eq!(retargeted(&remake, &go("remake $o; ")), [] as [&str; 0]);
    // `dict create` makes a value.
    for code in [go("dict create $o 1; "), go("list create $o; ")] {
        assert_eq!(retargeted(&[], &code).len(), 2, "{code}");
    }
    found(ARGS, &[(&[], "proc a {x} {}\ndict create a 1\na 1 2\n")]);
    found(
        ARGS,
        &[(
            &[("/w/p.tcl", "proc a {x} {}\n")],
            "dict create a 1\na 1 2\n",
        )],
    );
}

/// Code plume can't read may declare class variables. tclsh 8.6
/// runs each negative row and fails the control with `can't read "x"`.
#[test]
fn class_variables_declared_by_unread_code() {
    const R: &str =
        "oo::class create R {constructor {} {set x 1; return}; method g {} {return $x}}\n";
    let code = |rest: &str| format!("{R}{rest}[R new] g\n");
    let same = code("set s {oo::define R variable x}\neval $s\n");
    for rule in [VAR, UNUSED] {
        quiet(
            rule,
            &[
                (&[], &same),
                (
                    &[(
                        "/w/v.tcl",
                        "proc v {} {set s {oo::define R variable x}; eval $s}\n",
                    )],
                    &code("v\n"),
                ),
            ],
        );
    }
    found(VAR, &[(&[], &code(""))]);
    found(UNUSED, &[(&[], &code(""))]);
}

/// `$cmd R variable x` may be an `oo::define`. tclsh 8.6 runs
/// each negative row.
#[test]
fn computed_class_definitions() {
    const R: &str =
        "oo::class create R {constructor {} {set x 1; return}; method g {} {return $x}}\n";
    let code = |rest: &str| format!("{R}{rest}[R new] g\n");
    let same = code("set cmd oo::define\n$cmd R variable x\n");
    for rule in [VAR, UNUSED] {
        quiet(
            rule,
            &[
                (&[], &same),
                (
                    &[("/w/v.tcl", "proc v {cmd} {$cmd R variable x}\n")],
                    &code("v oo::define\n"),
                ),
            ],
        );
    }
    // The script form, and one that isn't a definition.
    let script = |body: &str| code(&format!("set cmd oo::define\n$cmd R {{{body}}}\n"));
    for rule in [VAR, UNUSED] {
        quiet(rule, &[(&[], &script("variable x"))]);
        quiet(
            rule,
            &[(
                &[],
                &script("\n    superclass oo::object\n    variable x\n"),
            )],
        );
    }
    found(VAR, &[(&[], &code("set k [list a]\n$k R {a variable}\n"))]);
    // A method defined that way, called.
    quiet(
        METHOD,
        &[(
            &[],
            "oo::class create R {}\nset cmd oo::define\n$cmd R method m {} {}\nproc go {} {set o [R new]; $o m}\ngo\n",
        )],
    );
    // A plain method call defines nothing.
    found(
        VAR,
        &[(
            &[],
            &code("oo::class create K {method v {} {}}\nset k [K new]\n$k v\n"),
        )],
    );
}

/// A bundled command that some workspace file redefines, in a file that sees
/// code plume can't read. tclsh 8.6 runs the negative rows and
/// fails the controls with `wrong # args`.
#[test]
fn builtins_a_workspace_file_redefines() {
    let io = "proc read {args} {return $args}\n";
    let main = "source $::env(PDIR)/io.tcl\nread\n";
    for io in [
        io,
        "proc ::read {args} {}\n",
        "namespace eval :: {proc read {args} {}}\n",
        "if {1} {\n  proc \\\n    read {args} {}\n}\n",
    ] {
        assert_eq!(
            ws_findings(
                &[("/w/io.tcl", io), ("/w/main.tcl", main)],
                "/w/main.tcl",
                ARGS
            ),
            [] as [&str; 0],
            "{io}"
        );
    }
    for (io, main) in [
        // Nothing redefines it, or only in a namespace.
        ("proc reader {args} {}\n", main),
        ("proc ns::read {args} {}\n", main),
        // The file sees no code that could load the other.
        (io, "read\n"),
        // Another command.
        (io, "source $::env(PDIR)/io.tcl\nllength\n"),
    ] {
        assert_eq!(
            ws_findings(
                &[("/w/io.tcl", io), ("/w/main.tcl", main)],
                "/w/main.tcl",
                ARGS
            )
            .len(),
            1,
            "{io} {main}"
        );
    }
}

/// A computed call may be a proc of another file that reads the variable
/// with `upvar`. tclsh 8.6 runs the row.
#[test]
fn upvar_in_another_file_reads_a_variable() {
    let show = "proc show {} {upvar 1 status s; puts $s}\n";
    let go = "proc go {cmd} {set status ok; $cmd; return}\ngo show\n";
    quiet(UNUSED, &[(&[("/w/lib.tcl", show)], go)]);
    found(
        UNUSED,
        &[
            (&[("/w/lib.tcl", "proc show {} {}\n")], go),
            (
                &[("/w/lib.tcl", show)],
                "proc go {} {set status ok; llength {}; return}\ngo\n",
            ),
        ],
    );
}

/// `[project.env]` makes `$::env(NAME)` a static value.
#[test]
fn env_paths_are_followed() {
    let lib = ("/w/scripts/lib.tcl", "proc helper {a} {}\n");
    let findings = |env: &[(&str, &str)], main: &str| {
        let files = [lib, ("/w/main.tcl", main)];
        let workspace = Workspace::build(
            &mut MemoryHost::new(&files).with_env(env),
            &[PathBuf::from(lib.0), PathBuf::from("/w/main.tcl")],
            &WorkspaceOptions {
                roots: vec![PathBuf::from("/w")],
                package_paths: Vec::new(),
                checked: None,
                jobs: None,
                ignored: Vec::new(),
                unlisted: false,
            },
        );
        let options = LintOptions {
            rules: RuleSet::only(ARGS),
            ..LintOptions::default()
        };
        let context = workspace.context(Path::new("/w/main.tcl"));
        lint_in(main, &REGISTRY, &options, &context).len()
    };
    let env = [("SCRIPTS_DIR", "/w/scripts"), ("LIB", "lib")];
    for main in [
        "source $::env(SCRIPTS_DIR)/lib.tcl\nhelper 1 2\n",
        "source $env(SCRIPTS_DIR)/lib.tcl\nhelper 1 2\n",
        "source [file join $::env(SCRIPTS_DIR) $::env(LIB).tcl]\nhelper 1 2\n",
        "set d $::env(SCRIPTS_DIR)\nsource $d/lib.tcl\nhelper 1 2\n",
        "proc load_it {} {source $::env(SCRIPTS_DIR)/lib.tcl}\nload_it\nhelper 1 2\n",
    ] {
        assert_eq!(findings(&env, main), 1, "{main}");
        assert_eq!(findings(&[], main), 0, "{main}");
    }
    // A name the table lacks, and a proc's own `env`.
    for main in [
        "source $::env(OTHER)/lib.tcl\nhelper 1 2\n",
        "proc load_it {env} {source $env(SCRIPTS_DIR)/lib.tcl}\nhelper 1 2\n",
        "source $::env($n)/lib.tcl\nhelper 1 2\n",
    ] {
        assert_eq!(findings(&env, main), 0, "{main}");
    }
}

/// An `export` word is a name, not a pattern: after `export M*`,
/// tclsh 8.6 gives `unknown method "Ma"`, and runs the exact name.
#[test]
fn export_words_are_names() {
    let call = |word: &str| {
        format!("oo::class create Y {{method Ma {{}} {{}}; export {word}}}\nset y [Y new]\n$y Ma\n")
    };
    found(METHOD, &[(&[], &call("M*")), (&[], &call("Mb"))]);
    quiet(METHOD, &[(&[], &call("Ma"))]);
}

/// A class with a method of one argument.
const ONE_ARG: &str = "oo::class create C {method m {a} {}}\n";

/// Methods are checked on receivers of a namespace body and of a proc as on
/// those of the top level.
#[test]
fn receivers_of_namespaces_and_procs_are_checked() {
    let others: &[(&str, &str)] = &[("/w/c.tcl", ONE_ARG)];
    for (rule, call) in [(METHOD, "$o bogus"), (ARGS, "$o m 1 2")] {
        for code in [
            format!("namespace eval app {{set o [C new]; {call}}}\n"),
            format!("proc go {{}} {{set o [C new]; {call}}}\ngo\n"),
            format!("proc go {{}} {{set o [C create x]; if 1 {{{call}}}}}\ngo\n"),
            format!("oo::class create D {{method go {{}} {{set o [C new]; {call}}}}}\n"),
        ] {
            found(rule, &[(others, &code)]);
        }
        // The right call, and another class's object in the same variable.
        for code in [
            "namespace eval app {set o [C new]; $o m 1}\n".to_owned(),
            "proc go {} {set o [C new]; $o m 1}\ngo\n".to_owned(),
            format!("proc go {{o}} {{{call}}}\ngo [C new]\n"),
            format!("proc go {{}} {{set o [C new]; set o $::other; {call}}}\ngo\n"),
        ] {
            quiet(rule, &[(others, &code)]);
        }
    }
}

/// Code plume can't read, or that answers any call, next to the same code
/// without it, which is reported.
#[test]
fn unread_and_catch_all_code_stays_quiet() {
    // A computed `source` or `package require` may define any command.
    for unread in ["source $f\n", "package require $p\n"] {
        found(UNKNOWN, &[(&[], "frobnicate 1\n")]);
        quiet(UNKNOWN, &[(&[], &format!("{unread}frobnicate 1\n"))]);
    }
    // A proc of another file with a bundled command's name.
    let lsort = "lsort 1 2 3\n";
    found(ARGS, &[(&[("/w/b.tcl", "proc other {} {}\n")], lsort)]);
    quiet(ARGS, &[(&[("/w/b.tcl", "proc lsort {a b c} {}\n")], lsort)]);
    // `next` runs a method of a superclass, `[self]` is an object plume
    // doesn't type.
    let method = |body: &str| {
        format!("{ONE_ARG}oo::class create D {{superclass C; method m {{a b}} {{{body}}}}}\n")
    };
    found(ARGS, &[(&[], &method("my m 1"))]);
    found(METHOD, &[(&[], &method("my bogus"))]);
    for body in ["next 1", "next", "[self] m 1", "[self] bogus"] {
        for rule in [ARGS, METHOD, UNKNOWN] {
            quiet(rule, &[(&[], &method(body))]);
        }
    }
    // `method unknown` answers any name.
    let calls = "set o [D new]\n$o bogus\n";
    let class = |own: &str| format!("oo::class create D {{method m {{}} {{}}; {own}}}\n{calls}");
    found(METHOD, &[(&[], &class("method n {} {}"))]);
    quiet(METHOD, &[(&[], &class("method unknown {name args} {}"))]);
    let base = "oo::class create B {method unknown {name args} {}}\n";
    quiet(METHOD, &[(&[("/w/b.tcl", base)], &class("superclass B"))]);
}

/// `source` and `subst` run in the caller's frame after a `tailcall` too. tclsh
/// 8.6 runs each quiet row and fails the control.
#[test]
fn tailcall_of_source_and_subst_reaches_the_caller() {
    let v = ("/w/v.tcl", "set width 8\n");
    let main = |body: &str| format!("proc w {{}} {{{body}}}\nproc a {{}} {{w; puts $width}}\na\n");
    quiet(
        VAR,
        &[
            (
                &[v],
                &main("tailcall source [file join [file dirname [info script]] v.tcl]"),
            ),
            (&[], &main("tailcall subst {[set width 8]}")),
        ],
    );
    let read = "proc w {} {tailcall source /w/r.tcl}\nproc a {} {set y 3; w}\na\n";
    quiet(UNUSED, &[(&[("/w/r.tcl", "puts $y\n")], read)]);
    found(VAR, &[(&[], &main("tailcall string length a"))]);
}

/// An untyped receiver takes the reach of every method its method may call:
/// one of a superclass, and a constructor. tclsh 8.6 runs
/// each quiet row and fails the controls.
#[test]
fn untyped_receivers_reach_through_the_hierarchy() {
    const BASE: &str = "oo::class create Base {method Set {n v} {uplevel 2 [list set $n $v]}}\n";
    let cfg = (
        "/w/c.tcl",
        "oo::class create Cfg {superclass Base; method load {} {my Set width 8}; method other {} {}}\noo::class create Far {method apart {} {}}\n",
    );
    let main = |call: &str| format!("proc main {{cfg}} {{{call}; puts $width}}\nmain [Cfg new]\n");
    quiet(VAR, &[(&[("/w/b.tcl", BASE), cfg], &main("$cfg load"))]);
    // No class with such a method has `apart`, and none reaches without `Set`.
    found(VAR, &[(&[("/w/b.tcl", BASE), cfg], &main("$cfg apart"))]);
    let plain = ("/w/b.tcl", "oo::class create Base {method Set {n v} {}}\n");
    found(VAR, &[(&[plain, cfg], &main("$cfg load"))]);
    let class = "oo::class create K {constructor {} {uplevel 1 {set width 8}}}\n";
    quiet(
        VAR,
        &[(
            &[("/w/k.tcl", class)],
            "proc main {k} {$k new; puts $width}\nmain K\n",
        )],
    );
}

/// An `eval` of a script plume can't read reaches a method's caller as it
/// does a proc's. tclsh 8.6 runs the quiet row and fails
/// the control.
#[test]
fn eval_of_a_value_in_a_method_reaches_the_caller() {
    let code = |body: &str| {
        format!(
            "oo::class create Cfg {{method load {{}} {{{body}}}}}\nCfg create c\nproc main {{}} {{c load; puts $width}}\nmain\n"
        )
    };
    quiet(
        VAR,
        &[(&[], &code("set s {uplevel 1 {set width 8}}; eval $s"))],
    );
    found(VAR, &[(&[], &code("eval {set width 8}"))]);
}

/// A method passes on what the procs and methods it calls reach. tclsh 8.6
/// runs each quiet row and fails the controls with `can't read "x"`.
#[test]
fn procs_that_methods_call_reach_their_callers() {
    const MAIN: &str = "proc inner {o} {$o m}\nproc a {o} {inner $o; puts $x}\na [C new]\n";
    const NEAR: &str = "proc a {o} {$o m; puts $x}\na [C new]\n";
    let class = |body: &str| format!("oo::class create C {{method m {{}} {{{body}}}}}\n");
    let up = |levels: u8| format!("proc deep {{}} {{uplevel {levels} {{set x 1}}}}\n");
    let far = "oo::class create B {method far {} {uplevel 2 {set x 1}}}\nB create obj\n";
    let typed = "oo::class create C {method m {} {set b [B new]; $b far}}\n";
    let mid = "proc mid {} {deep}\n";
    for (levels, body, main) in [
        (3, "deep", MAIN),
        (2, "tailcall deep", MAIN),
        (2, "deep", NEAR),
        (1, "tailcall deep", NEAR),
        (4, "mid", MAIN),
        (2, "my variable v; mystery {deep}", NEAR),
    ] {
        let lib = format!("{}{mid}{}", up(levels), class(body));
        quiet(VAR, &[(&[("/w/c.tcl", &lib)], main)]);
    }
    for (levels, body, main) in [
        (2, "deep", MAIN),
        (1, "deep", NEAR),
        (1, "tailcall deep", MAIN),
        (3, "mid", MAIN),
    ] {
        let lib = format!("{}{mid}{}", up(levels), class(body));
        found(VAR, &[(&[("/w/c.tcl", &lib)], main)]);
    }
    // Each in a file of its own, and methods that call others.
    quiet(
        VAR,
        &[
            (&[("/w/d.tcl", &up(3)), ("/w/c.tcl", &class("deep"))], MAIN),
            (&[("/w/b.tcl", far), ("/w/c.tcl", &class("obj far"))], NEAR),
            (&[("/w/b.tcl", far), ("/w/c.tcl", typed)], NEAR),
        ],
    );
}

/// `$k create name` runs a constructor, which may set the caller's variable.
/// tclsh 8.6 runs each quiet row and fails the last control.
#[test]
fn constructors_reach_the_caller_of_an_untyped_create() {
    const MAIN: &str = "proc a {k} {$k create nm; puts $x}\na K\n";
    for class in [
        "oo::class create K {constructor {} {uplevel 1 {set x 1}}}\n",
        "oo::class create B {constructor {} {uplevel 1 {set x 1}}}\noo::class create K {superclass B}\n",
        "oo::class create K {constructor {} {my Set}; method Set {} {uplevel 2 {set x 1}}}\n",
        "proc two {} {uplevel 2 {set x 1}}\noo::class create K {}\noo::define K constructor {} {two}\n",
    ] {
        quiet(VAR, &[(&[("/w/k.tcl", class)], MAIN)]);
    }
    let class = "oo::class create K {constructor {} {uplevel 1 {set x 1}}}\n";
    let canvas = "proc a {w} {$w create line 1 2 3 4; puts $x}\n";
    let method = "oo::class create K {method m {} {uplevel 1 {set x 1}}}\n";
    found(
        VAR,
        &[
            (&[("/w/k.tcl", class)], canvas),
            (&[("/w/k.tcl", method)], MAIN),
        ],
    );
}

/// Where the method is computed too, only the names that some method is known
/// to set in its caller are taken to be set. tclsh 8.6 runs each quiet row.
#[test]
fn computed_methods_set_the_names_plume_knows() {
    let class = |body: &str| format!("oo::class create C {{method m {{}} {{{body}}}}}\n");
    let two = "proc two {} {uplevel 2 {set x 1}}\n";
    for body in [
        "uplevel 1 {set x 1}",
        "uplevel {if 1 {foreach x {1} {}}}",
        "uplevel 1 [list set x 1]",
        "uplevel 1 set x 1",
        "upvar 1 x y; set y 1",
        "two",
    ] {
        let lib = format!("{two}{}", class(body));
        for main in [
            "proc a {o m} {$o $m; puts $x}\na [C new] m\n",
            "proc a {call} {{*}$call; puts $x}\na [list [C new] m]\n",
        ] {
            quiet(VAR, &[(&[("/w/c.tcl", &lib)], main)]);
        }
    }
    let lib = class("uplevel 1 {set x 1}");
    found(
        VAR,
        &[
            // Another name, a call that is no method's, and none at all.
            (&[("/w/c.tcl", &lib)], "proc a {o m} {$o $m; puts $z}\n"),
            (&[("/w/c.tcl", &lib)], "proc a {o} {$o; puts $x}\n"),
            (&[("/w/c.tcl", &lib)], "proc a {o} {puts $x}\n"),
            // A proc sets it one frame up, in the method's own frame.
            (
                &[(
                    "/w/c.tcl",
                    "proc one {} {uplevel 1 {set x 1}}\noo::class create C {method m {} {one; uplevel 1 {set y 1}}}\n",
                )],
                "proc a {o m} {$o $m; puts $x}\n",
            ),
        ],
    );
}

/// A definition of a class in a script passed to an unknown command, or under
/// another name for `oo::define`, may declare variables for any class. tclsh
/// 8.6 runs each quiet row.
#[test]
fn class_definitions_under_other_names() {
    const R: &str =
        "oo::class create R {constructor {} {set x 1; return}; method g {} {return $x}}\n";
    let mystery = "proc mystery {b} {foreach c R {uplevel #0 [list set c $c]; uplevel #0 $b}}\n";
    for (lib, line) in [
        (mystery, "mystery {oo::define $c variable x}"),
        (mystery, "mystery {oo::define R {variable x}}"),
        ("interp alias {} def {} oo::define\n", "def R variable x"),
        ("rename ::oo::define def\n", "def R variable x"),
        ("namespace import ::oo::*\n", "define R variable x"),
    ] {
        for rule in [VAR, UNUSED] {
            quiet(rule, &[(&[("/w/l.tcl", lib)], &format!("{R}{line}\n"))]);
        }
    }
    for lib in [
        "interp alias {} def {} oo::copy\n",
        "namespace import ::ooh::*\n",
        "fic {oo::class create K {}}\n",
    ] {
        found(VAR, &[(&[("/w/l.tcl", lib)], R)]);
    }
}

/// A bundled command's name given to another command by other means than a
/// `proc`: in the file, in one it sees, or in one that code plume can't read
/// may load. tclsh 8.6 runs each quiet row, and calls Tcl's own command in the
/// controls.
#[test]
fn builtins_renamed_onto() {
    const UNSEEN: &str = "source $::env(PDIR)/io.tcl\nlreverse\n";
    const SEEN: &str = "source /w/io.tcl\nlreverse\n";
    let args = |io: &str, main: &str| {
        ws_findings(
            &[("/w/io.tcl", io), ("/w/main.tcl", main)],
            "/w/main.tcl",
            ARGS,
        )
        .len()
    };
    let my = "namespace eval my {proc lreverse {args} {}; namespace export *}\n";
    for line in [
        "rename lreverse {}; rename mine lreverse",
        "proc install {} {rename lreverse {}; rename mine ::lreverse}",
        "interp alias {} lreverse {} mine",
        "namespace eval ns {interp alias {} lreverse {} mine}",
        "namespace import -force ::my::*",
        "namespace import -force my::lr*",
        "rename lreverse {}; namespace import ::my::lreverse",
        "mystery {rename mine lreverse}",
        "mystery {proc lreverse {args} {}}",
    ] {
        let io = format!("proc mine {{args}} {{}}\n{my}{line}\n");
        for main in [UNSEEN, SEEN] {
            assert_eq!(args(&io, main), 0, "{line} {main}");
        }
        assert_eq!(args("", &format!("{io}lreverse\n")), 0, "{line}");
        // The file sees no code that could load it.
        assert_eq!(args(&io, "lreverse\n"), 1, "{line}");
    }
    for line in [
        "rename lreverse old",
        "rename mine lreverses",
        "namespace eval ns {rename ::mine lreverse}",
        // The original is put back.
        "rename lreverse _lreverse; rename _lreverse lreverse",
        "interp alias kid lreverse {} mine",
        "interp alias $kid lreverse {} mine",
        "interp alias {} lreverse {}",
        "namespace import ::my::*",
        "namespace import -force ::other::*",
        "namespace eval ns {namespace import -force ::my::*}",
    ] {
        let io = format!("proc mine {{args}} {{}}\n{my}{line}\n");
        assert_eq!(args(&io, UNSEEN), 1, "{line}");
    }
    // The procs an import brings are another file's.
    let files = [
        ("/w/my.tcl", "proc ::my::lreverse {args} {}\n"),
        ("/w/io.tcl", "namespace import -force ::my::*\n"),
        ("/w/main.tcl", UNSEEN),
    ];
    assert_eq!(ws_findings(&files, "/w/main.tcl", ARGS), [] as [&str; 0]);
    // What stands in for `proc` still defines procs.
    let profiled = "interp alias {} proc {} profProc\n";
    let main = "source $::env(PDIR)/io.tcl\nproc f {x} {}\nproc g {} {f}\n";
    assert_eq!(args(profiled, main), 1);
}

/// A misspelled global in a file of a workspace: no visible file may name
/// it, plume needn't know the globals, and a read is reported once.
#[test]
fn misspelled_globals() {
    const R: &str = "unknown-variable";
    const MAIN: &str = "set clock_period 2\nsource [file join [file dirname [info script]] b.tcl]\nputs $clock_perod\n";
    let warning =
        "3:6 can't read \"clock_perod\": no such variable; did you mean \"clock_period\"?";
    let main = |b: &str| ws_findings(&[("/w/a.tcl", MAIN), ("/w/b.tcl", b)], "/w/a.tcl", R);
    for b in ["puts hi\n", "source $f\n", "eval $x\n"] {
        assert_eq!(main(b), [warning], "{b}");
    }
    for b in [
        "set clock_perod 1\n",
        "set ::clock_perod 1\n",
        "proc p {} {global clock_perod}\n",
        "namespace eval n {variable clock_perod 1}\n",
        "puts $clock_perod\n",
        "proc p {} {puts $::clock_perod}\n",
        "my_tool {set ::clock_perod 1}\n",
        "source $f\nset clock_perod 1\n",
        "source $f\nputs $clock_perod\n",
    ] {
        assert_eq!(main(b), [] as [&str; 0], "{b}");
    }
    // Where plume knows every global the read is the rule's error, once.
    let sub = "set clock_period 2\nputs $clock_perod\n";
    let run = "source [file join [file dirname [info script]] b.tcl]\n";
    let files = [("/w/a.tcl", run), ("/w/b.tcl", sub)];
    assert_eq!(
        ws_findings(&files, "/w/b.tcl", R),
        ["2:6 can't read \"clock_perod\": no such variable"]
    );
    // Sourced from a proc, its variables may be the proc's.
    let run = "proc run {clock_perod} {source [file join [file dirname [info script]] b.tcl]}\n";
    let files = [("/w/a.tcl", run), ("/w/b.tcl", sub)];
    assert_eq!(ws_findings(&files, "/w/b.tcl", R), [] as [&str; 0]);
}

/// A misspelled variable in a proc that calls one of another file which
/// reaches its caller: no visible file may set the name there.
#[test]
fn misspelled_variables_after_calls_that_reach() {
    const R: &str = "unknown-variable";
    const MAIN: &str = "source [file join [file dirname [info script]] b.tcl]\nproc p {clock_period} {set_up; puts $clock_perod}\n";
    let main = |b: &str| ws_findings(&[("/w/a.tcl", MAIN), ("/w/b.tcl", b)], "/w/a.tcl", R);
    for b in [
        "proc set_up {} {uplevel 1 {set other 1}}\n",
        "proc set_up {} {upvar 1 other x; set x 1}\n",
        "proc set_up {} {uplevel 1 $::code}\n",
        "proc set_up {} {uplevel 1 {set clock_perod2 1}}\n",
    ] {
        assert_eq!(
            main(b),
            ["2:37 can't read \"clock_perod\": no such variable; did you mean \"clock_period\"?"],
            "{b}"
        );
    }
    for b in [
        "proc set_up {} {uplevel 1 {set clock_perod 1}}\n",
        "proc set_up {} {uplevel 1 set clock_perod 1}\n",
        "proc set_up {} {uplevel 1 [list set clock_perod 1]}\n",
        "proc set_up {} {uplevel 1 \"set clock_perod $::x\"}\n",
        "proc set_up {} {uplevel 1 {foreach {x clock_perod} {1 2} {}}}\n",
        "proc set_up {} {upvar 1 clock_perod x; set x 1}\n",
        "proc set_up {} {upvar 1 clock_perod(a) x; set x 1}\n",
        "proc set_up {} {::uplevel 1 {set clock_perod 1}}\n",
        "proc set_up {} {tailcall set clock_perod 1}\n",
        "proc set_up {} {my_loop x {uplevel 1 {set clock_perod 1}}}\n",
        "proc set_up {} \"uplevel 1 {set clock_perod 1}\"\n",
        "proc set_up {} {set_up2}\nproc set_up2 {} {uplevel 2 {set clock_perod 1}}\n",
        "oo::class create C {method m {} {uplevel 1 {set clock_perod 1}}}\nproc set_up {} {uplevel 1 {}}\n",
        // A global that the callee may link there.
        "set clock_perod 1\nproc set_up {} {uplevel 1 $::code}\n",
    ] {
        assert_eq!(main(b), [] as [&str; 0], "{b}");
    }
}

/// A stray `else` beside a file that may define commands, or defines it.
#[test]
fn stray_else_in_a_workspace() {
    const MAIN: &str =
        "source [file join [file dirname [info script]] b.tcl]\nif {$x} {puts a}\nelse {puts b}\n";
    let main = |b: &str| {
        ws_findings(
            &[("/w/a.tcl", MAIN), ("/w/b.tcl", b)],
            "/w/a.tcl",
            "unknown-command",
        )
    };
    for b in ["source $f\n", "load libx.so\n"] {
        assert_eq!(
            main(b),
            [
                "3:1 unknown command \"else\"; it must be on the line of the \"}\" that ends the \"if\" body"
            ],
            "{b}"
        );
    }
    for b in [
        "proc else {body} {}\n",
        "proc unknown args {}\n",
        "proc $name {} {}\n",
    ] {
        assert_eq!(main(b), [] as [&str; 0], "{b}");
    }
}

/// A misspelled proc of a file that nothing links to this one: a proc counts by
/// the name that a call from the global namespace gives it.
#[test]
fn misspelled_procs_of_files_that_are_not_seen() {
    const R: &str = "misspelled-proc";
    let main = |a: &str, b: &str| ws_findings(&[("/w/a.tcl", a), ("/w/b.tcl", b)], "/w/a.tcl", R);
    let found = ["1:1 unknown command \"report_sumary\"; did you mean \"report_summary\"?"];
    for b in [
        "proc report_summary {} {}\n",
        "proc ::report_summary {} {}\nsource $f\n",
        "set x 1\nif {$x} {\n    proc report_summary {} {}\n}\n",
        // Before the namespace, it is a global one.
        "proc report_summary {} {}\nnamespace eval lib {}\n",
    ] {
        assert_eq!(main("report_sumary\n", b), found, "{b}");
        assert_eq!(main("report_sumary\nsource $f\n", b), found, "{b}");
    }
    assert_eq!(
        main("lib::report_sumary\n", "proc lib::report_summary {} {}\n"),
        ["1:1 unknown command \"lib::report_sumary\"; did you mean \"lib::report_summary\"?"]
    );
    for (a, b) in [
        // Another namespace, or one that plume doesn't know.
        ("critcl::ccode\n", "proc x::code {} {}\n"),
        ("critcl::ccode x\n", "proc code {} {}\n"),
        ("report_sumary\n", "proc lib::report_summary {} {}\n"),
        (
            "report_sumary\n",
            "namespace eval lib {proc report_summary {} {}}\n",
        ),
        (
            "lib::report_sumary\n",
            "namespace eval lib {proc report_summary {} {}}\n",
        ),
        ("lib::report_sumary\n", "proc report_summary {} {}\n"),
        // The name is the tool's, or one of the project too.
        (
            "report_sumary\nreport_sumary\n",
            "proc report_summary {} {}\n",
        ),
        (
            "report_sumary\n",
            "proc report_summary {} {}\nnamespace eval lib {proc report_sumary {} {}}\n",
        ),
        // No proc, or none that plume can name.
        (
            "report_sumary\n",
            "proc $n {} {report_summary}\nset n report_summary\n",
        ),
        ("report_sumary\n", "# proc report_summary {} {}\n"),
        // The project makes the command by other means.
        (
            "report_sumary\n",
            "proc report_summary {} {}\ninterp alias {} report_sumary {} puts\n",
        ),
        (
            "report_sumary new\n",
            "proc report_summary {} {}\noo::class create report_sumary\n",
        ),
        (
            "report_sumary\n",
            "proc report_summary {} {}\nproc {report_sumary} {} {}\n",
        ),
        ("get_cell x\n", "proc get_cells {} {}\n"),
        ("catch {report_sumary}\n", "proc report_summary {} {}\n"),
        (
            "proc unknown args {}\nreport_sumary\n",
            "proc report_summary {} {}\n",
        ),
    ] {
        assert_eq!(main(a, b), [] as [&str; 0], "{a}{b}");
    }
    // A file outside the workspace has no project.
    let files = [("/w/b.tcl", "proc report_summary {} {}\n")];
    let outside = [files[0], ("/ext/a.tcl", "report_sumary\n")];
    assert_eq!(ws_findings(&outside, "/ext/a.tcl", R), [] as [&str; 0]);
}

/// A misspelled proc of another file; a name that a second file calls is a
/// command of the tool.
#[test]
fn misspelled_procs_of_other_files() {
    const R: &str = "misspelled-proc";
    const LIB: &str = "proc report_summary {} {}\n";
    const MAIN: &str =
        "source [file join [file dirname [info script]] b.tcl]\nproc p {} {report_sumary}\n";
    let main = |b: &str| ws_findings(&[("/w/a.tcl", MAIN), ("/w/b.tcl", b)], "/w/a.tcl", R);
    let found = ["2:12 unknown command \"report_sumary\"; did you mean \"report_summary\"?"];
    assert_eq!(main(LIB), found);
    assert_eq!(main(&format!("{LIB}report_timing\n")), found);
    assert_eq!(main(&format!("{LIB}source $f\n")), found);
    for b in [
        "proc report_other {} {}\n",
        "proc report_summary {} {}\nreport_sumary\n",
        "proc report_summary {} {report_sumary}\n",
        "proc report_summary {} {}\nproc report_sumary {} {}\n",
        "namespace eval lib {proc report_summary {} {}}\n",
    ] {
        assert_eq!(main(b), [] as [&str; 0], "{b}");
    }
}

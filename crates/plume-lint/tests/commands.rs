//! The command rules: argument counts, subcommands and options.

mod common;

use common::{findings, rule_findings};

const CA: &str = "command-args";

#[track_caller]
fn check(src: &str, expected: &[&str]) {
    assert_eq!(rule_findings(src, CA), expected, "src: {src:?}");
}

#[track_caller]
fn clean(sources: &[&str]) {
    for src in sources {
        check(src, &[]);
    }
}

#[test]
fn command_args_of_known_commands() {
    check(
        "llength\n",
        &["1:1 wrong # args: should be \"llength list\""],
    );
    check(
        "binary bogus x\n",
        &["1:8 unknown subcommand \"bogus\": must be decode, encode, format, or scan"],
    );
    check(
        "string l x\n",
        &["1:8 ambiguous subcommand \"l\": could be last or length"],
    );
    check(
        "lsort -in $l\n",
        &["1:7 ambiguous option \"-in\": could be -increasing, -index, -indices, or -integer"],
    );
    check(
        "if {$x} {a} elsif {$y} {b}\n",
        &[
            "1:13 wrong # args: should be \"if expr1 ?then? body1 elseif expr2 ?then? body2 elseif ... ?else? ?bodyN?\"",
        ],
    );
}

#[test]
fn command_args_bad_option_lists_the_choices() {
    let got = rule_findings("lsort -bogus $l\n", CA);
    assert_eq!(got.len(), 1, "{got:?}");
    assert!(
        got[0].starts_with("1:7 bad option \"-bogus\": must be -ascii, "),
        "{got:?}"
    );
}

#[test]
fn command_args_of_user_procs() {
    check(
        "proc p {a {b 1} args} {}\np\n",
        &["2:1 wrong # args: should be \"p a ?b? ?arg ...?\""],
    );
    check(
        "proc q {a} {}\nq 1 2\n",
        &["2:1 wrong # args: should be \"q a\""],
    );
    check(
        "proc z {} {}\nz 1\n",
        &["2:1 wrong # args: should be \"z\""],
    );
    check(
        "namespace eval ns {\n    proc p {a} {}\n    p\n}\n",
        &["3:5 wrong # args: should be \"p a\""],
    );
}

#[test]
fn proc_arity_follows_tcl() {
    // {{a 1} b}: exactly 2.
    check(
        "proc p {{a 1} b} {}\np x\n",
        &["2:1 wrong # args: should be \"p ?a? b\""],
    );
    check("proc p {{a 1} b} {}\np x y\n", &[]);
    check(
        "proc p {{a 1} b} {}\np x y z\n",
        &["2:1 wrong # args: should be \"p ?a? b\""],
    );
    // {a {b 1} c}: exactly 3.
    check(
        "proc p {a {b 1} c} {}\np x y\n",
        &["2:1 wrong # args: should be \"p a ?b? c\""],
    );
    check("proc p {a {b 1} c} {}\np x y z\n", &[]);
    // {a {b 1} args}: at least 1.
    check(
        "proc p {a {b 1} args} {}\np\n",
        &["2:1 wrong # args: should be \"p a ?b? ?arg ...?\""],
    );
    check("proc p {a {b 1} args} {}\np x y z w\n", &[]);
    // {{a 1} args b}: exactly 3, and a non-final args is a plain word.
    check(
        "proc p {{a 1} args b} {}\np x y\n",
        &["2:1 wrong # args: should be \"p ?a? args b\""],
    );
    check(
        "proc p {{a 1} args b} {}\np x y z w\n",
        &["2:1 wrong # args: should be \"p ?a? args b\""],
    );
    check("proc p {{a 1} args b} {}\np x y z\n", &[]);
}

/// `args` with a default still takes the rest where it is last, but tclsh
/// 8.6.17 writes it as any parameter with a default.
#[test]
fn usage_of_args_with_a_default() {
    for (src, usage) in [
        ("proc p {a {args 5}} {}\np\n", "p a ?args?"),
        ("proc p {{args 5} b} {}\np 1\n", "p ?args? b"),
        ("proc p {{args 5} b} {}\np 1 2 3\n", "p ?args? b"),
        ("proc p {args b} {}\np 1\n", "p args b"),
    ] {
        let want = format!("2:1 wrong # args: should be \"{usage}\"");
        check(src, &[&want]);
    }
    for src in [
        "proc p {a {args 5}} {}\np 1\n",
        "proc p {a {args 5}} {}\np 1 2 3\n",
        "proc p {{args 5}} {}\np\n",
        "proc p {{args 5}} {}\np 1 2\n",
    ] {
        check(src, &[]);
    }
}

#[test]
fn command_args_abstains() {
    clean(&[
        "proc p {a} {}\np {*}$x\n",
        "namespace eval ns {proc p {a} {}}\np\n",
        "proc p {a} {}\nproc p {a b} {}\np 1 2\n",
        "unset -nocomp x\n",
        "history\n",
        "puts -nonew x\n",
        "string length $s\n",
        "set x 1 # c\n",
        "proc ::lsort {args} {}\nlsort -bogus\n",
        "proc p args {}\np 1 2 3\n",
        "$p x y\n",
        "oo::class create C {\n    method m {a} {}\n}\n",
    ]);
}

/// Vendor shells extend `source` with their own options (Synopsys's
/// `-echo` and `-verbose`), so its options aren't checked.
#[test]
fn source_options_are_not_checked() {
    clean(&[
        "source -echo -verbose f.tcl\n",
        "source -e f.tcl\n",
        "source -encoding utf-8 f.tcl\n",
        "source f.tcl\n",
    ]);
    check(
        "source\n",
        &[
            "1:1 wrong # args: should be \"source fileName\nsource -encoding encodingName fileName\"",
        ],
    );
}

#[test]
fn misplaced_comment_takes_the_finding() {
    let got = findings("set x 1 # note\n");
    assert_eq!(got.len(), 1, "{got:?}");
    assert!(got[0].contains(" misplaced-comment "), "{got:?}");
    // Skipped even when misplaced-comment is off.
    check("set x 1 # note\n", &[]);
}

/// A script that reconfigures a bundled ensemble may give it any
/// subcommand.
#[test]
fn reconfigured_ensembles_take_any_subcommand() {
    clean(&[
        "namespace ensemble configure dict -map [dict replace [namespace ensemble configure dict -map] getnull ::tcl::dict::getnull]\ndict getnull {a 1} a\n",
        "proc init {} {namespace ensemble configure ::dict -map {getnull ::g}}\ndict getnull {a 1} a\n",
        "namespace ensemble configure string -subcommands {shout}\nstring shout x\n",
        "namespace ensemble configure info -unknown ::u\ninfo anything\n",
        // In a script some command of the file may run (tcllib's `PROC`).
        "proc P {s} {eval $s}\nP {namespace ensemble configure dict -map {x y}}\ndict x\n",
    ]);
    // A query reconfigures nothing, and neither does another ensemble.
    for src in [
        "namespace ensemble configure dict -map\ndict getnull {a 1} a\n",
        "namespace ensemble configure dict -prefixes 0\ndict getnull {a 1} a\n",
        "namespace ensemble configure string -map {x y}\ndict getnull {a 1} a\n",
    ] {
        assert_eq!(rule_findings(src, CA).len(), 1, "{src:?}");
    }
}

/// In `::tcl::<ensemble>` a relative name is the ensemble's own command:
/// `for` there is `dict for`.
#[test]
fn commands_of_an_ensembles_namespace() {
    clean(&[
        "proc ::tcl::dict::f {b} {for {k v} $b {puts $k$v}}\n",
        "namespace eval ::tcl::dict {for {k v} {a 1} {}}\n",
        "namespace eval ::tcl::dict {proc f {b} {for {k v} $b {puts $k$v}}}\n",
    ]);
    for src in [
        "proc ::tcl::string::f {b} {for {k v} $b {}}\n",
        "proc ::other::f {b} {for {k v} $b {}}\n",
        "proc ::tcl::dict::f {b} {::for {k v} $b {}}\n",
    ] {
        assert_eq!(rule_findings(src, CA).len(), 1, "{src:?}");
    }
    assert_eq!(
        rule_findings(
            "proc ::tcl::dict::f {b} {for {k v} $b {puts $k$v}}\n",
            "unknown-variable"
        ),
        [] as [&str; 0]
    );
    // Nor is such a name unknown.
    for src in [
        "proc ::tcl::dict::f {b} {for {k v} $b {puts $k$v}}\n",
        "namespace eval ::tcl::dict {get {a 1} a}\n",
    ] {
        assert_eq!(
            rule_findings(src, "unknown-command"),
            [] as [&str; 0],
            "{src:?}"
        );
    }
    assert_eq!(
        rule_findings("proc ::tcl::dict::f {} {nosuch}\n", "unknown-command"),
        ["1:25 unknown command \"nosuch\""]
    );
}

/// A top-level call before the file's own `proc` of a bundled name runs the
/// bundled command (tclsh 8.6.17).
#[test]
fn calls_before_a_proc_of_a_bundled_name() {
    clean(&[
        "package require msgcat\nproc package {text} {puts $text}\n",
        "if 1 {puts a} else {puts b}\nproc if {a} {}\n",
        "namespace eval n {\n    llength {}\n}\nproc llength {a b} {}\n",
        // A loop runs the call again after the definition.
        "foreach i {1 2} {\n    if {$i == 2} {puts a b c d e}\n    proc puts {a b c d e} {}\n}\n",
    ]);
    for src in [
        "proc package {text} {}\npackage require msgcat\n",
        // A proc body may run after the definition.
        "proc f {} {package require msgcat}\nproc package {text} {}\n",
    ] {
        assert_eq!(rule_findings(src, CA).len(), 1, "{src:?}");
    }
    // The bundled command is still checked.
    check(
        "llength\nproc llength {a b} {}\n",
        &["1:1 wrong # args: should be \"llength list\""],
    );
}

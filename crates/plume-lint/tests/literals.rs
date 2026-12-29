//! Literal words that Tcl always rejects, and the functions and numbers of
//! expressions: where they are reported, by which rule, and when not. What
//! Tcl accepts is `plume-signatures`' `literals.rs`.

mod common;

use common::{findings, rule_findings, ws_findings};

const CA: &str = "command-args";

#[track_caller]
fn check(rule: &str, src: &str, expected: &[&str]) {
    assert_eq!(rule_findings(src, rule), expected, "src: {src:?}");
}

#[track_caller]
fn clean(rule: &str, sources: &[&str]) {
    for src in sources {
        check(rule, src, &[]);
    }
}

#[test]
fn a_literal_is_reported_at_its_word() {
    check(
        CA,
        "incr n abc\n",
        &["1:8 expected integer but got \"abc\""],
    );
    check(
        CA,
        "puts stdout hello world\n",
        &["1:19 wrong # args: should be \"puts ?-nonewline? ?channelId? string\""],
    );
    check(
        CA,
        "proc p {} {return -code eror x}\n",
        &[
            "1:25 bad completion code \"eror\": must be ok, error, return, break, continue, or an integer",
        ],
    );
    check(
        CA,
        "set x [string repeat a [lrepeat b c]]\n",
        &["1:33 expected integer but got \"b\""],
    );
    check(
        CA,
        "after foo\n",
        &["1:7 bad argument \"foo\": must be cancel, idle, info, or an integer"],
    );
    // One finding for each word of a call.
    assert_eq!(rule_findings("lrange $l a b\n", CA).len(), 2);
}

#[test]
fn delays_of_after() {
    clean(
        CA,
        &[
            "after -5\n",
            "after 0x10 {puts a}\n",
            "after { 5 } {puts a}\n",
            "after +1 a b\n",
        ],
    );
}

/// A script may probe for the error, or the words may not be Tcl's.
#[test]
fn literals_abstain() {
    clean(
        CA,
        &[
            "puts stdout hello nonewline\n",
            "puts stdout hello $how\n",
            "catch {incr n abc}\n",
            "if {[catch {string is wideint 5; string is foo 5} msg]} {puts $msg}\n",
            "catch {if {$x} {incr n abc}}\n",
            "catch {namespace eval ns {incr n abc}}\n",
            "try {incr n abc} on error {} {puts bad}\n",
            "try {incr n abc} trap {TCL VALUE} {} {puts bad}\n",
            "try {incr n abc} on 1 {} {puts bad}\n",
            "if 0 {incr n abc}\n",
            "proc incr {name how} {}\nincr n abc\n",
            "namespace ensemble configure string -map {is ::my::is}\nstring is foo 5\n",
            "run_later {incr n abc}\n",
        ],
    );
    // Nothing catches these.
    for src in [
        "try {incr n abc} finally {puts done}\n",
        "try {incr n abc} on ok {} {puts done}\n",
        "if {[catch {f}]} {incr n abc}\n",
        "catch {after 10 {incr n abc}}\n",
        "catch {proc p {} {incr n abc}}\n",
    ] {
        assert_eq!(rule_findings(src, CA).len(), 1, "{src:?}");
    }
}

/// A visible proc of a bundled name takes other words.
#[test]
fn literals_of_a_replaced_command() {
    let files = [
        (
            "/w/main.tcl",
            "source [file join [file dirname [info script]] lib.tcl]\nincr n abc\n",
        ),
        ("/w/lib.tcl", "proc incr {name how} {}\n"),
    ];
    assert_eq!(ws_findings(&files, "/w/main.tcl", CA), [""; 0]);
}

/// `incr i n` is one mistake, which `missing-dollar` names when it is on.
#[test]
fn a_missing_dollar_is_reported_once() {
    let src = "proc p {n} {\n    set i 0\n    incr i n\n    return $i\n}\n";
    assert_eq!(rule_findings(src, "missing-dollar").len(), 1);
    check(CA, src, &["3:12 expected integer but got \"n\""]);
    let all = findings(src);
    assert_eq!(all.len(), 1, "{all:?}");
    assert!(all[0].contains("missing-dollar"), "{all:?}");
}

/// A pattern without a body is reported at the pattern, unless
/// `suspicious-switch` says that a comment is why.
#[test]
fn switch_arms_without_a_body() {
    check(
        CA,
        "switch $x {\n    1 {puts one}\n    2\n}\n",
        &["3:5 extra switch pattern with no body"],
    );
    check(
        CA,
        "switch $x {a}\n",
        &["1:12 extra switch pattern with no body"],
    );
    check(
        CA,
        "switch $x {}\n",
        &[
            "1:11 wrong # args: should be \"switch ?-option ...? string {?pattern body ...? ?default body?}\"",
        ],
    );
    clean(
        CA,
        &[
            "switch $x {1 {a} 2 {b}}\n",
            "switch $x {1 {a} default {}}\n",
            "switch $x $arms\n",
            "catch {switch $x {a}}\n",
        ],
    );
    let src = "switch $x {\n    # two words\n    1 {puts a}\n}\n";
    let all = findings(src);
    assert_eq!(all.len(), 1, "{all:?}");
    assert!(all[0].contains("suspicious-switch"), "{all:?}");
    check(
        CA,
        src,
        &[
            "3:7 extra switch pattern with no body, this may be due to a comment incorrectly placed outside of a switch body",
        ],
    );
}

#[test]
fn math_function_arguments() {
    check(
        CA,
        "set y [expr {sqrt(1,2)}]\n",
        &["1:14 too many arguments for math function \"sqrt\""],
    );
    check(
        CA,
        "if {$a > pow($b)} {}\n",
        &["1:10 not enough arguments for math function \"pow\""],
    );
    check(
        CA,
        "while {rand(1) + (1 ? max() : atan2(int(1, 2)))} {}\n",
        &[
            "1:8 too many arguments for math function \"rand\"",
            "1:23 not enough arguments for math function \"max\"",
            "1:31 not enough arguments for math function \"atan2\"",
            "1:37 too many arguments for math function \"int\"",
        ],
    );
    clean(
        CA,
        &[
            "expr {rand() + srand(1) + max(1) + min(1, 2, 3) + hypot($a, [f 1, 2])}\n",
            "expr {sqrt(pow($x, 2))}\n",
            "expr {foo(1, 2)}\n",
            // A syntax error is `expr-syntax`'s.
            "expr {pow(1}\n",
            "catch {expr {sqrt(1,2)}}\n",
            "proc ::tcl::mathfunc::sqrt {a b} {}\nexpr {sqrt(1,2)}\n",
            "namespace eval tcl::mathfunc {proc sqrt {a b} {}}\nexpr {sqrt(1,2)}\n",
            "namespace eval ns {proc tcl::mathfunc::sqrt {a b} {}}\nexpr {sqrt(1,2)}\n",
            "interp alias {} tcl::mathfunc::sqrt {} f\nexpr {sqrt(1,2)}\n",
            "foreach f {sqrt} {proc ::tcl::mathfunc::$f {a b} {}}\nexpr {sqrt(1,2)}\n",
            "define {proc ::tcl::mathfunc::sqrt {a b} {}}\nexpr {sqrt(1,2)}\n",
        ],
    );
    let files = [
        (
            "/w/main.tcl",
            "source [file join [file dirname [info script]] lib.tcl]\nexpr {sqrt(1,2)}\n",
        ),
        ("/w/lib.tcl", "proc ::tcl::mathfunc::sqrt {a b} {}\n"),
    ];
    assert_eq!(ws_findings(&files, "/w/main.tcl", CA), [""; 0]);
}

/// A function that nothing visible defines is `unknown-command`'s, with that
/// rule's care.
#[test]
fn unknown_math_functions() {
    const R: &str = "unknown-command";
    check(
        R,
        "expr {foo(1) + sqrt(4)}\n",
        &["1:7 unknown math function \"foo\""],
    );
    check(
        R,
        "proc p {} {expr {SQRT(4)}}\n",
        &["1:18 unknown math function \"SQRT\""],
    );
    assert_eq!(findings("puts [expr {foo(1)}]\n"), [""; 0]);
    clean(
        R,
        &[
            "expr {sqrt(4) + isqrt(4)}\n",
            "proc ::tcl::mathfunc::foo {a} {}\nexpr {foo(1)}\n",
            "expr {foo(1)}\nnamespace eval tcl::mathfunc {proc foo {a} {}}\n",
            "interp alias {} ::tcl::mathfunc::foo {} bar\nexpr {foo(1)}\n",
            "proc unknown {args} {}\nexpr {foo(1)}\n",
            "proc ::tcl::mathfunc::$f {} {}\nexpr {foo(1)}\n",
            "source x.tcl\nexpr {foo(1)}\n",
            "proc p {} {expr {foo(1)}}\nload libx.so\n",
        ],
    );
    let files = [
        (
            "/w/main.tcl",
            "source [file join [file dirname [info script]] lib.tcl]\nexpr {foo(1)}\nexpr {bar(1)}\n",
        ),
        ("/w/lib.tcl", "proc ::tcl::mathfunc::foo {a} {}\n"),
    ];
    assert_eq!(
        ws_findings(&files, "/w/main.tcl", R),
        ["3:7 unknown math function \"bar\""]
    );
}

/// Each row fails in `tclsh8.6` with `invalid bareword`, and each clean one
/// that Tcl can read has a value.
#[test]
fn bare_names_in_expressions() {
    const R: &str = "expr-syntax";
    let plain = |at: &str, name: &str| {
        format!("{at} invalid bareword \"{name}\"; a string needs quotes, and a variable a \"$\"")
    };
    let variable = |at: &str, name: &str| {
        format!("{at} invalid bareword \"{name}\"; did you mean \"${name}\"?")
    };
    for (src, findings) in [
        ("if {x == 1} {}\n", vec![plain("1:5", "x")]),
        ("proc f {x} {if {x == 1} {}}\n", vec![variable("1:17", "x")]),
        (
            "set i 0\nwhile {i < 3} {incr i}\n",
            vec![variable("2:8", "i")],
        ),
        (
            "set w 2\nexpr {w * 2 + h}\n",
            vec![variable("2:7", "w"), plain("2:15", "h")],
        ),
        ("if {$mode eq fast} {}\n", vec![plain("1:14", "fast")]),
        ("expr {1 || foo}\n", vec![plain("1:12", "foo")]),
        (
            "expr {$a ? foo : !bar}\n",
            vec![plain("1:12", "foo"), plain("1:19", "bar")],
        ),
        (
            "expr {max(foo, 1) + (bar)}\n",
            vec![plain("1:11", "foo"), plain("1:22", "bar")],
        ),
        (
            "expr {o || infi || true1}\n",
            vec![
                plain("1:7", "o"),
                plain("1:12", "infi"),
                plain("1:20", "true1"),
            ],
        ),
        // Another scope's variable.
        ("set x 1\nproc f {} {if {x} {}}\n", vec![plain("2:16", "x")]),
        (
            "my_tool\nfor {set i 0} {i < 3} {incr i} {}\n",
            vec![variable("2:16", "i")],
        ),
    ] {
        let findings: Vec<&str> = findings.iter().map(String::as_str).collect();
        check(R, src, &findings);
    }
    clean(
        R,
        &[
            "expr {true && on || yes || !off || no != false}\n",
            "expr {t || tr || TRUE || yE || n || of || oN || fa}\n",
            "expr {1 < inf || Infinity > 2 || NaN}\n",
            "expr {abs (1) + sqrt(4)}\n",
            "expr {$a eq \"foo\" || $a in {foo bar} || [foo bar] || $a(foo)}\n",
            // Caught, never run, or not Tcl's `expr`.
            "catch {expr {foo + 1}}\n",
            "try {expr {foo + 1}} on error {} {}\n",
            "if 0 {expr {foo + 1}}\n",
            "my_filter {area > 3}\n",
            "proc expr {args} {}\nexpr {foo + 1}\n",
            // A syntax error is reported once.
            "set x {foo + 1}\n",
        ],
    );
}

#[test]
fn bad_octal_numbers_in_expressions() {
    const R: &str = "expr-syntax";
    check(R, "expr {08 + 1}\n", &["1:7 invalid octal number \"08\""]);
    check(
        R,
        "if {$m == 09 || int(019)} {}\n",
        &[
            "1:11 invalid octal number \"09\"",
            "1:21 invalid octal number \"019\"",
        ],
    );
    clean(
        R,
        &[
            "expr {010 + 007 + 0 + 00}\n",
            "expr {08.5 + 09e1 + 0x89 + 80}\n",
            "expr {$m eq \"08\" || $m in {08 09}}\n",
            "expr {[f 08] + $a(08)}\n",
            "catch {expr {08 + 1}}\n",
            "if 0 {expr {08 + 1}}\n",
        ],
    );
}

/// Tcl computes with a string only if it is a number.
#[test]
fn strings_as_operands() {
    const R: &str = "expr-syntax";
    let message =
        |at: &str, op: &str| format!("{at} can't use non-numeric string as operand of \"{op}\"");
    for (src, at, op) in [
        ("expr {\"a\" + 1}\n", "1:7", "+"),
        ("expr {$x * {b}}\n", "1:12", "*"),
        ("expr {-\"a\"}\n", "1:8", "-"),
        ("if {($x % \"yes\") == 0} {}\n", "1:11", "%"),
    ] {
        check(R, src, &[&message(at, op)]);
    }
    clean(
        R,
        &[
            "expr {\"a\" == 1 || \"a\" < {b} || \"a\" ne $x || \"a\" in $l}\n",
            "expr {\"1\" + { 2 } + \"0x1f\" + \"1e3\" + \"inf\" + \"$x\" + \"[f]\"}\n",
            "expr {$x ? \"a\" : \"b\"}\n",
            "expr {!\"yes\"}\n",
            "catch {expr {\"a\" + 1}}\n",
        ],
    );
}

/// Without braces and substitutions the words are the expression.
#[test]
fn unbraced_literal_expressions() {
    const R: &str = "expr-syntax";
    check(R, "expr 1 +\n", &["1:6 missing operand"]);
    check(R, "expr (1 + 2\n", &["1:6 unbalanced open paren"]);
    check(R, "set x [expr 1 2]\n", &["1:13 missing operator"]);
    check(
        R,
        "if foo {}\n",
        &["1:4 invalid bareword \"foo\"; a string needs quotes, and a variable a \"$\""],
    );
    clean(
        R,
        &[
            "expr 1 + 2\n",
            "expr 1 + + 2\n",
            "expr true\n",
            "expr \"1 + 2\"\n",
            "while 1 {}\n",
            // Substitution may complete it.
            "expr $x +\n",
            "expr 1 [f]\n",
            "expr {*}$words +\n",
            "catch {expr 1 +}\n",
        ],
    );
}

/// A channel's type may have options of its own; none is all but one of those
/// that every channel has.
#[test]
fn misspelled_channel_options() {
    check(
        CA,
        "fconfigure stdout -bufering none\n",
        &["1:19 bad option \"-bufering\"; did you mean \"-buffering\"?"],
    );
    check(
        CA,
        "chan configure $f -blocking 0 -encodng utf-8\n",
        &["1:31 bad option \"-encodng\"; did you mean \"-encoding\"?"],
    );
    clean(
        CA,
        &[
            "fconfigure $f -mode 9600,n,8,1 -peername\n",
            "fconfigure $f -buffer full\n",
            "fconfigure $f -block 0\n",
            "fconfigure $f $option none\n",
            "fconfigure $f -eofchar -bufering\n",
            "catch {fconfigure $f -bufering none}\n",
        ],
    );
}

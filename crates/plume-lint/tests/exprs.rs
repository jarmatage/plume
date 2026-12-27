//! The expression rules: `unbraced-expr`, `redundant-expr` and
//! `string-compare-op`.

mod common;

use common::{diagnostics, fixed, options_with, rule_findings};
use plume_lint::{Applicability, RuleSet};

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

#[track_caller]
fn fix(rule: &str, src: &str, expected: &[&str]) {
    assert_eq!(fixed(src, rule), expected, "src: {src:?}");
}

const BRACE: &str = "1:{} expression should be braced";

fn braced_at(pos: &str) -> String {
    BRACE.replacen("1:{}", pos, 1)
}

#[test]
fn unbraced_expr_findings_and_fixes() {
    const R: &str = "unbraced-expr";
    let cases: &[(&str, &str, &str)] = &[
        ("expr $a + 1\n", "1:6", "expr {$a + 1}\n"),
        (
            "while \"$i < 3\" {incr i}\n",
            "1:7",
            "while {$i < 3} {incr i}\n",
        ),
        ("set y [expr $x * 2]\n", "1:13", "set y [expr {$x * 2}]\n"),
        (
            "for {set i 0} $i<3 {incr i} {}\n",
            "1:15",
            "for {set i 0} {$i<3} {incr i} {}\n",
        ),
        ("expr \"$a\" + [foo $b]\n", "1:6", "expr {$a + [foo $b]}\n"),
        (
            "if 1 {} elseif $y>1 {}\n",
            "1:16",
            "if 1 {} elseif {$y>1} {}\n",
        ),
        ("expr  $a   +\t1\n", "1:7", "expr  {$a   +\t1}\n"),
        ("expr $a(1) + $b(x)\n", "1:6", "expr {$a(1) + $b(x)}\n"),
        ("expr max($a, $b)\n", "1:6", "expr {max($a, $b)}\n"),
    ];
    for (src, pos, fixed_src) in cases {
        check(R, src, &[&braced_at(pos)]);
        fix(R, src, &[fixed_src]);
    }
}

#[test]
fn unbraced_expr_without_a_safe_fix() {
    const R: &str = "unbraced-expr";
    // Reported, but braceless text would change meaning or can't be proved.
    for (src, pos) in [
        ("expr {$a} + 1\n", "1:6"),
        ("expr $a$op$b\n", "1:6"),
        ("expr $a\\\n + 1\n", "1:6"),
        ("expr \"$a\\n\" + 1\n", "1:6"),
        ("expr [list {a}] + $x\n", "1:6"),
        ("expr \"$a == \\\"x\\\"\"\n", "1:6"),
        ("expr $a +\n", "1:6"),
        ("if $a==\"x\" {}\n", "1:4"),
        ("expr ${a} + 1\n", "1:6"),
        ("expr $a . 1\n", "1:6"),
        // A lone substitution may hold or make expression text on purpose,
        // which braces would stop evaluating.
        ("if $x {puts a}\n", "1:4"),
        ("expr $e\n", "1:6"),
        ("expr \"$e\"\n", "1:6"),
        ("expr [join $l +]\n", "1:6"),
        ("while $c {}\n", "1:7"),
        ("if 1 {} elseif $y {}\n", "1:16"),
    ] {
        check(R, src, &[&braced_at(pos)]);
        fix(R, src, &[]);
    }
}

#[test]
fn unbraced_expr_abstains() {
    clean(
        "unbraced-expr",
        &[
            "expr {$a + 1}\n",
            "expr 1 + 2\n",
            "expr 1\n",
            "expr\n",
            "if {$x} {}\n",
            "if 1 {}\n",
            "if true {}\n",
            "while {$i < 3} {incr i}\n",
            "for {set i 0} {$i < 3} {incr i} {}\n",
            "expr {*}$args\n",
            "expr {*}{1 + 2}\n",
            // Not the commands expr, if, while, for.
            "proc expr {a} {}\nexpr $a + 1\n",
            "proc ::if {a} {}\nif $x {}\n",
            "puts $a\n",
            "foo $a + 1\n",
            "if {$x} $body\n",
            "if {$x} {} else {expr {$a}}\n",
            "set x \"expr $a\"\n",
        ],
    );
    // A data script handed to a user proc is not code plume can see.
    clean("unbraced-expr", &["proc run {s} {}\nrun {expr $a + 1}\n"]);
}

#[test]
fn redundant_expr_findings_and_fixes() {
    const R: &str = "redundant-expr";
    let msg = "[expr] inside an expression is redundant";
    check(R, "if {[expr {$a + 1}] > 2} {}\n", &[&format!("1:5 {msg}")]);
    fix(
        R,
        "if {[expr {$a + 1}] > 2} {}\n",
        &["if {($a + 1) > 2} {}\n"],
    );
    check(R, "expr {[expr {$a}] * 2}\n", &[&format!("1:7 {msg}")]);
    fix(R, "expr {[expr {$a}] * 2}\n", &["expr {($a) * 2}\n"]);
    check(R, "expr {[expr $a] + 1}\n", &[&format!("1:7 {msg}")]);
    fix(R, "expr {[expr $a] + 1}\n", &[]);
    check(R, "while {![expr {$a}]} {}\n", &[&format!("1:9 {msg}")]);
    fix(R, "while {![expr {$a}]} {}\n", &["while {!($a)} {}\n"]);
    // A backslash or a comment would read differently, or be lost.
    fix(R, "expr {[expr {\"a\\x\"}] eq $b}\n", &[]);
    fix(R, "expr {[expr {$a}\n# c\n] * 2}\n", &[]);
    // Two arguments, an expression error, or a body with more commands.
    fix(R, "expr {[expr {$a} + 1] * 2}\n", &[]);
    fix(R, "expr {[expr {1 +}] * 2}\n", &[]);
    check(R, "expr {[expr {1 +}] * 2}\n", &[&format!("1:7 {msg}")]);
}

#[test]
fn redundant_expr_abstains() {
    clean(
        "redundant-expr",
        &[
            "set x [expr {$a}]\n",
            "if {[llength $l] > 2} {}\n",
            "if {[expr {$a}; foo] > 2} {}\n",
            "if {[foo; expr {$a}] > 2} {}\n",
            "if {[foo [expr {$a}]] > 2} {}\n",
            "if {[foo expr {$a}] > 2} {}\n",
            "if {[] > 2} {}\n",
            "proc expr {a} {}\nif {[expr {$a}] > 2} {}\n",
            "proc run {s} {}\nrun {if {[expr {$a}] > 2} {}}\n",
            "expr {1 + [string length [expr {$a}]]}\n",
            // Not an operand: an array index or part of a string.
            "expr {$a([expr {1}])}\n",
            "expr {\"x[expr {1}]\"}\n",
        ],
    );
}

#[test]
fn string_compare_op_findings() {
    const R: &str = "string-compare-op";
    check(
        R,
        "if {$x == \"abc\"} {}\n",
        &["1:8 \"==\" compares as numbers when it can; use \"eq\" for strings"],
    );
    check(
        R,
        "expr {$x != {}}\n",
        &["1:10 \"!=\" compares as numbers when it can; use \"ne\" for strings"],
    );
    check(
        R,
        "expr {\"abc\" == $x}\n",
        &["1:13 \"==\" compares as numbers when it can; use \"eq\" for strings"],
    );
    check(
        R,
        "while {$x != \"\"} {}\n",
        &["1:11 \"!=\" compares as numbers when it can; use \"ne\" for strings"],
    );
    check(
        R,
        "expr {$x == {a b}}\n",
        &["1:10 \"==\" compares as numbers when it can; use \"eq\" for strings"],
    );
    check(
        R,
        "expr {$x == \"0x\"}\n",
        &["1:10 \"==\" compares as numbers when it can; use \"eq\" for strings"],
    );
}

/// A `nan` with a payload in hexadecimal is a number, which equals nothing,
/// itself included; with any other it is a string (tclsh 8.6.17: `expr {$v
/// == $v}` is 0 for the first and 1 for the second).
#[test]
fn string_compare_op_reads_nan_payloads() {
    for number in [
        "nan(1)",
        "NaN(123)",
        "nan(ABC)",
        "nan(fffffffffffff)",
        "nan(1234567890123)",
        "nan( 1 2 3 4 5 6 7 8 9 0 1 2 3 )",
        "-nan(1)",
        "+nan(7)",
        " nan(7) ",
        "nan( 1 )",
        "nan(1 2)",
    ] {
        clean(
            "string-compare-op",
            &[&format!("expr {{$x == \"{number}\"}}\n")],
        );
    }
    for string in [
        "nan()",
        "nan( )",
        "nan(xyz)",
        "nan(0x1)",
        "nan(-1)",
        "nan(1.5)",
        "nan(1",
        "nan(7)x",
        "nan (1)",
        "inf(1)",
        "nan(12345678901234)",
        "nan(0000000000000001)",
    ] {
        check(
            "string-compare-op",
            &format!("expr {{$x == \"{string}\"}}\n"),
            &["1:10 \"==\" compares as numbers when it can; use \"eq\" for strings"],
        );
    }
}

#[test]
fn string_compare_op_abstains() {
    clean(
        "string-compare-op",
        &[
            "expr {$x == \"1\"}\n",
            "expr {$x == 0x1F}\n",
            "expr {$x eq \"abc\"}\n",
            "expr {$x ne \"abc\"}\n",
            "expr {$x == $y}\n",
            "expr {$x == \"1.5e3\"}\n",
            "expr {$x == \" 12 \"}\n",
            "expr {$x == \"017\"}\n",
            "expr {$x == \"0o17\"}\n",
            "expr {$x == \"0b101\"}\n",
            "expr {$x == \"0X1f\"}\n",
            "expr {$x == \"-5\"}\n",
            "expr {$x == \"+5\"}\n",
            "expr {$x == \"Inf\"}\n",
            "expr {$x == \"-Inf\"}\n",
            "expr {$x == \"NaN\"}\n",
            "expr {$x == \"inf\"}\n",
            "expr {$x == \"nan\"}\n",
            "expr {$x == \".5\"}\n",
            "expr {$x == \"5.\"}\n",
            "expr {$x == {1e3}}\n",
            "expr {$x == \"$y\"}\n",
            "expr {$x == \"a$y\"}\n",
            "expr {$x == \"[foo]\"}\n",
            "expr {$x == 1}\n",
            "expr {$x < \"abc\"}\n",
            "expr {$x in \"abc\"}\n",
            "expr {($x == 1) && ($y == 2)}\n",
        ],
    );
}

/// Whether each fix of `rule` in `src` is safe.
fn safety(src: &str, rule: &str) -> Vec<Applicability> {
    diagnostics(src, &options_with(RuleSet::only(rule)))
        .into_iter()
        .filter_map(|d| d.fix)
        .map(|fix| fix.applicability)
        .collect()
}

#[test]
fn redundant_expr_is_safe_only_for_an_operators_result() {
    use Applicability::{Safe, Unsafe};
    // tclsh 8.6 with `x` 0x10: `[expr {$x}] eq "16"` is 1, `($x) eq "16"` 0.
    for (src, expected) in [
        ("expr {[expr {$x}] eq \"16\"}\n", Unsafe),
        ("expr {[expr {($x)}] eq \"16\"}\n", Unsafe),
        ("expr {[expr {0x10}] in {16}}\n", Unsafe),
        ("expr {[expr {$a ? $x : 0}] eq \"16\"}\n", Unsafe),
        ("expr {[expr {max($x, 1)}] eq \"16\"}\n", Unsafe),
        ("expr {[expr {abs($x)}] eq \"16\"}\n", Unsafe),
        ("expr {[expr {$x + 1}] * 2}\n", Safe),
        // `0x10 ** 1` is `0x10`.
        ("expr {[expr {$x ** 1}]}\n", Unsafe),
        ("expr {[expr {(($x + 1))}] * 2}\n", Safe),
        ("expr {[expr {+$x}] eq \"16\"}\n", Safe),
        ("expr {[expr {!$x}] || 1}\n", Safe),
        ("expr {[expr {$x || 0}] eq \"1\"}\n", Safe),
    ] {
        assert_eq!(safety(src, "redundant-expr"), [expected], "src: {src:?}");
    }
}

#[test]
fn every_fix_says_whether_it_is_safe() {
    use Applicability::{Safe, Unsafe};
    for (rule, src, expected) in [
        ("trailing-whitespace", "set x 1  \n", Safe),
        ("abbreviated-name", "string len abc\n", Safe),
        ("redundant-expr", "expr {[expr {$x + 1}] * 2}\n", Safe),
        ("unbraced-expr", "expr $a + 1\n", Unsafe),
        ("missing-dollar", "proc p {l} {llength l}\n", Unsafe),
    ] {
        assert_eq!(safety(src, rule), [expected], "rule: {rule}");
    }
}

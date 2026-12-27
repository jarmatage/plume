//! `noqa` directives.

mod common;

use common::{findings, findings_with, options_with};
use plume_lint::RuleSet;

#[track_caller]
fn check(src: &str, expected: &[&str]) {
    let rules = RuleSet::new(&["line-length"], &[] as &[&str]).unwrap();
    let found = findings_with(src, &options_with(rules));
    assert_eq!(found, expected, "src: {src:?}");
}

#[test]
fn line_directives() {
    check("expr {1 +} ;# noqa: expr-syntax\n", &[]);
    check("expr {1 +} ;# noqa\n", &[]);
    check("expr {1 +} ;#NOQA:expr-syntax\n", &[]);
    check("expr {1 +} ;# note # noqa: expr-syntax\n", &[]);
    check(
        "expr {1 +} ;# noqa: unused-variable\n",
        &["1:9 expr-syntax missing operand"],
    );
    check("expr {1 +} ;# noqa: unused-variable, expr-syntax\n", &[]);
    // A `# noqa` in a string is no comment.
    check(
        "expr {1 +} ; puts \"# noqa\"\n",
        &["1:9 expr-syntax missing operand"],
    );
    // Unknown rule names are ignored.
    check(
        "expr {1 +} ;# noqa: bogus\n",
        &["1:9 expr-syntax missing operand"],
    );
}

#[test]
fn syntax_errors_are_never_suppressed() {
    let got = findings("set x \"a\"b ;# noqa\n");
    assert!(got.iter().any(|f| f.contains("syntax-error")), "{got:?}");
    let got = findings("# plume: noqa-file\nset x {a\n");
    assert_eq!(got, ["2:7 syntax-error missing close-brace"]);
}

#[test]
fn file_directives() {
    check("# plume: noqa-file expr-syntax\nexpr {1 +}\n", &[]);
    check("# plume: noqa-file\nexpr {1 +}\n", &[]);
    check(
        "# plume: noqa-file unused-variable\nexpr {1 +}\n",
        &["2:9 expr-syntax missing operand"],
    );
    // Anywhere in the file, nested scripts included.
    check("expr {1 +}\nproc p {} {\n    # plume: noqa-file\n}\n", &[]);
}

/// Review Focus 5: a directive trailing a backslash-continued command
/// covers the command's every line.
#[test]
fn continued_commands() {
    check("expr {1 +} \\\n    ;# noqa: expr-syntax\n", &[]);
    check("if {1 +} \\\n    {puts a} ;# noqa: expr-syntax\n", &[]);
    // The same inside bodies.
    check(
        "proc p {} {\n    expr {1 +} \\\n        ;# noqa: expr-syntax\n}\n",
        &[],
    );
    check(
        "namespace eval n {\n    expr {1 +} \\\n        ;# noqa: expr-syntax\n}\n",
        &[],
    );
    check(
        "if {1} {\n    expr {1 +} \\\n        ;# noqa: expr-syntax\n}\n",
        &[],
    );
    // A line break inside braces isn't a continuation of the command line.
    check(
        "if {1 +} {\n    puts a\n} ;# noqa: expr-syntax\n",
        &["1:7 expr-syntax missing operand"],
    );
    // A comment on its own line covers only that line.
    check("expr {1 +}\n# noqa\n", &["1:9 expr-syntax missing operand"]);
}

#[test]
fn braced_data_is_not_a_comment() {
    check(
        "set y {\n# noqa\n}\nexpr {1 +}\n",
        &["4:9 expr-syntax missing operand"],
    );
    check(
        "set y {# noqa}; expr {1 +}\n",
        &["1:25 expr-syntax missing operand"],
    );
}

#[test]
fn comments_in_bodies() {
    check("proc p {} {\n    expr {1 +} ;# noqa\n}\n", &[]);
}

/// The braced arguments of a command plume can't see into may be scripts: a
/// comment in one is a comment, as in normal code.
#[test]
fn comments_in_possible_scripts() {
    let long = format!("puts \"{}\"", "x".repeat(100));
    check(
        &format!("foreach_in_collection c $cells {{\n    {long} ;# noqa: line-length\n}}\n"),
        &[],
    );
    check(
        &format!("foreach_in_collection c $cells {{\n    {long} ;# noqa\n}}\n"),
        &[],
    );
    check(
        &format!("foreach_in_collection c $cells {{\n    {long}\n}}\n"),
        &["2:101 line-length line is 111 characters long (limit 100)"],
    );
    // A continued command, nested possible scripts, and a call of a proc
    // of the file.
    check(
        &format!("vendor_cmd {{\n    {long} \\\n        -x ;# noqa: line-length\n}}\n"),
        &[],
    );
    check(
        &format!(
            "redirect -variable rpt {{\n    foreach_in_collection c $x {{\n        {long} ;# noqa\n    }}\n}}\n"
        ),
        &[],
    );
    check(
        &format!("proc run {{body}} {{uplevel 1 $body}}\nrun {{\n    {long} ;# noqa\n}}\n"),
        &[],
    );
    check(
        &format!("vendor_cmd {{\n    # plume: noqa-file line-length\n}}\n{long}\n"),
        &[],
    );
    // Only the comment's own line.
    check(
        &format!("vendor_cmd {{\n    {long}\n    # noqa\n}}\n"),
        &["2:101 line-length line is 111 characters long (limit 100)"],
    );
}

//! Formatting of `switch` arm lists, lambdas, and the bodies of `TclOO`,
//! `try` and `tcltest` commands.

mod common;

use common::check_fmt;

#[test]
fn arms_table() {
    let rows: &[(&str, &str)] = &[
        (
            "switch $x {\na {\nputs a\n}\n  default {puts d}\n}\n",
            "switch $x {\n    a {\n        puts a\n    }\n    default {puts d}\n}\n",
        ),
        (
            "switch $x {a   {puts a}   b -   c {}}",
            "switch $x {a {puts a} b - c {}}\n",
        ),
        (
            "switch $x {\n\n  a {}\n\n\n  b {}\n\n}\n",
            "switch $x {\n    a {}\n\n    b {}\n}\n",
        ),
        (
            "switch -glob -- $x {\n{a*} {\nputs [x]\n}\n}\n",
            "switch -glob -- $x {\n    {a*} {\n        puts [x]\n    }\n}\n",
        ),
        (
            "switch $x a {\nputs a\n} b {\nputs b\n}\n",
            "switch $x a {\n    puts a\n} b {\n    puts b\n}\n",
        ),
        (
            "switch $x {\n  # c\n  a {}\n}\n",
            "switch $x {\n    # c\n    a {}\n}\n",
        ),
        (
            "apply {{x} {\nreturn [expr {$x+1}]\n}} 1\n",
            "apply {{x} {\n    return [expr {$x + 1}]\n}} 1\n",
        ),
        (
            "oo::class create C {\nconstructor {} {\nset x 1\n}\nmethod m {a} {\nreturn $a\n}\n}\n",
            "oo::class create C {\n    constructor {} {\n        set x 1\n    }\n    method m {a} {\n        return $a\n    }\n}\n",
        ),
        (
            "oo::define C method m {} {\nreturn 1\n}\n",
            "oo::define C method m {} {\n    return 1\n}\n",
        ),
        (
            "try {\nfoo\n} on error {m} {\nbar\n} finally {\nbaz\n}\n",
            "try {\n    foo\n} on error {m} {\n    bar\n} finally {\n    baz\n}\n",
        ),
        (
            "tcltest::test t-1 {d} -body {\nfoo\n} -result 1\n",
            "tcltest::test t-1 {d} -body {\n    foo\n} -result 1\n",
        ),
    ];
    for (input, expected) in rows {
        check_fmt(input, expected);
    }
}

#[test]
fn arm_list_layout() {
    let rows: &[(&str, &str)] = &[
        // A continuation between elements.
        (
            "switch $x {a {} \\\n      b {}}",
            "switch $x {a {} \\\n    b {}}\n",
        ),
        // Ruling R6: a continuation after the opener or before the closer
        // keeps its line break.
        ("switch $x {a {} \\\n}", "switch $x {a {} \\\n}\n"),
        ("switch $x {\\\n a {}}", "switch $x {\\\n    a {}}\n"),
        (
            "switch $x {\\\n a {} \\\n b {} \\\n}",
            "switch $x {\\\n    a {} \\\n    b {} \\\n}\n",
        ),
        (
            "proc p {} {\nswitch $x {\\\na {} \\\n}\n}\n",
            "proc p {} {\n    switch $x {\\\n        a {} \\\n    }\n}\n",
        ),
        // Arm lists and their bodies nest by the line's level.
        (
            "proc p {} {\nswitch $x {\na {\nfoo\n}\n}\n}\n",
            "proc p {} {\n    switch $x {\n        a {\n            foo\n        }\n    }\n}\n",
        ),
        // An element on the opener's line stays; no `\n` before the closer
        // keeps the closer on the last element's line.
        (
            "switch $x {a {}\n   b {}\n}\n",
            "switch $x {a {}\n    b {}\n}\n",
        ),
        ("switch $x {\na {}}", "switch $x {\n    a {}}\n"),
        // Empty arm lists.
        ("switch $x {  }", "switch $x { }\n"),
        ("switch $x {\n\n}", "switch $x {\n}\n"),
        // Patterns and data-like elements keep their bytes.
        (
            "switch $x {\n\"a  b\" {}\n  {c\n   d} {puts c}\n}\n",
            "switch $x {\n    \"a  b\" {}\n    {c\n   d} {puts c}\n}\n",
        ),
        // A one-line arm body with several commands splits like any body.
        (
            "switch $x {a {foo; bar}}",
            "switch $x {a {\n    foo\n    bar\n}}\n",
        ),
    ];
    for (input, expected) in rows {
        check_fmt(input, expected);
    }
}

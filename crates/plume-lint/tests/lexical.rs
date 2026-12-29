//! The lexical rules: whitespace, line length, comments and quotes.

mod common;

use common::{fixed, rule_findings, rule_findings_with};
use plume_lint::LintOptions;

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

const TW: &str = "trailing-whitespace";

#[test]
fn trailing_whitespace() {
    check(TW, "set x 1  \n", &["1:8 trailing whitespace"]);
    assert_eq!(fixed("set x 1  \n", TW), ["set x 1\n"]);
    check(TW, "# c \nset x 1\n", &["1:4 trailing whitespace"]);
    assert_eq!(fixed("# c \nset x 1\n", TW), ["# c\nset x 1\n"]);
    check(
        TW,
        "proc p {} {\n    set x 1 \n}\n",
        &["2:12 trailing whitespace"],
    );
    check(TW, "   \nset x 1\n", &["1:1 trailing whitespace"]);
    check(TW, "set x 1\t", &["1:8 trailing whitespace"]);
    check(TW, "expr {1 +  \n    2}\n", &["1:10 trailing whitespace"]);
    check(
        TW,
        "puts a\\ \n",
        &["1:7 \"\\ \" at the end of a line is an escaped space, not a line continuation"],
    );
    assert_eq!(fixed("puts a\\ \n", TW), [] as [&str; 0]);
    // Several blanks after the backslash: still the escaped-space case.
    check(
        TW,
        "puts a\\  \n",
        &["1:7 \"\\ \" at the end of a line is an escaped space, not a line continuation"],
    );
    assert_eq!(fixed("puts a\\  \n", TW), [] as [&str; 0]);
    clean(
        TW,
        &[
            "set x {a  \n b}\n",
            "puts \"a  \nb\"\n",
            "my_tool {\n  x  \n}\n",
            "set x 1\n",
            "puts a\\ b\n",
            "set x 1 \\\n    2\n",
        ],
    );
}

#[test]
fn trailing_whitespace_after_backslash_in_comment_has_no_fix() {
    // Deleting it would make the comment swallow the next line.
    check(TW, "# a \\ \nset x 1\n", &["1:6 trailing whitespace"]);
    assert_eq!(fixed("# a \\ \nset x 1\n", TW), [] as [&str; 0]);
}

const LL: &str = "line-length";

#[test]
fn line_length() {
    let long = format!("set x {}", "a".repeat(95));
    check(
        LL,
        &long,
        &["1:101 line is 101 characters long (limit 100)"],
    );
    clean(
        LL,
        &[
            &format!("set x {}", "a".repeat(94)),
            &format!("# see https://{}", "x".repeat(100)),
            &format!("set x {}", "é".repeat(94)),
        ],
    );
    let options = LintOptions {
        line_length: 10,
        ..LintOptions::default()
    };
    assert_eq!(
        rule_findings_with("set x 12345", LL, options.clone()),
        ["1:11 line is 11 characters long (limit 10)"]
    );
    assert_eq!(
        rule_findings_with("set x 1\nset y 123456\n", LL, options),
        ["2:11 line is 12 characters long (limit 10)"]
    );
}

const CC: &str = "comment-continuation";

#[test]
fn comment_continuation() {
    check(
        CC,
        "# note \\\nset x 1\n",
        &["1:8 comment ends in \"\\\", so the next line is part of the comment"],
    );
    check(
        CC,
        "proc p {} {\n    # a \\\n    return\n}\n",
        &["2:9 comment ends in \"\\\", so the next line is part of the comment"],
    );
    clean(
        CC,
        &["# a \\\\\nset x 1\n", "puts a ;# c\n", "# a\nset x 1\n"],
    );
    // The indent is compared with the comment's column, not the line's.
    check(
        CC,
        "foreach f $files { ;# all \\\n    puts \"got $f\"\n}\n",
        &["1:27 comment ends in \"\\\", so the next line is part of the comment"],
    );
    check(
        CC,
        "proc p {} { # setup \\\n    return\n}\n",
        &["1:21 comment ends in \"\\\", so the next line is part of the comment"],
    );
    // A trailing comment's next line is swallowed too.
    check(
        CC,
        "puts a ;# b \\\nputs c\n",
        &["1:13 comment ends in \"\\\", so the next line is part of the comment"],
    );
}

/// Swallowing a line is harmless when it is a comment itself or blank, and
/// intended when it is indented deeper: the rest of a commented-out
/// command (the Tcl library's `##Log ... -\` idiom).
#[test]
fn comment_continuation_abstains_on_intended_continuations() {
    clean(
        CC,
        &[
            "# a \\\n# b\nset x 1\n",
            "# a \\\n    # b\nset x 1\n",
            "# a \\\n\nset x 1\n",
            "proc p {} {\n    ##Log x -\\\n\t    token $t\n}\n",
            "proc p {} {\n\t##Log x -\\\n\t\ttoken $t\n}\n",
        ],
    );
    check(
        CC,
        "proc p {} {\n        # a \\\n    puts b\n}\n",
        &["2:13 comment ends in \"\\\", so the next line is part of the comment"],
    );
}

const BIC: &str = "brace-in-comment";

#[test]
fn brace_in_comment() {
    check(
        BIC,
        "proc p {} {\n    # {\n    puts a\n    # }\n}\n",
        &[
            "2:5 comment has an unbalanced brace, which Tcl still counts when matching braces",
            "4:5 comment has an unbalanced brace, which Tcl still counts when matching braces",
        ],
    );
    clean(
        BIC,
        &[
            "# {\nset x 1\n",
            "proc p {} {\n    # {a}\n}\n",
            "proc p {} {\n    # \\{\n}\n",
            "proc p {} {\n    # \\\\{}\n}\n",
        ],
    );
}

/// Consecutive comment lines whose braces balance together (commented-out
/// code) leave the enclosing body's brace matching as it looks.
#[test]
fn brace_in_comment_balanced_blocks() {
    clean(
        BIC,
        &["proc p {} {\n    # if {$x} {\n    #     puts a\n    # }\n    return\n}\n"],
    );
    check(
        BIC,
        "proc p {} {\n    # a {\n    # b\n    puts c\n    # }\n}\n",
        &[
            "2:5 comment has an unbalanced brace, which Tcl still counts when matching braces",
            "5:5 comment has an unbalanced brace, which Tcl still counts when matching braces",
        ],
    );
}

const MC: &str = "misplaced-comment";

#[test]
fn misplaced_comment() {
    check(
        MC,
        "set x 1 # note\n",
        &["1:9 \"#\" starts an argument here, not a comment; use \";#\""],
    );
    check(
        MC,
        "puts a b # c\n",
        &["1:10 \"#\" starts an argument here, not a comment; use \";#\""],
    );
    // One finding per command, at the first `#` word.
    check(
        MC,
        "set x 1 # a #b\n",
        &["1:9 \"#\" starts an argument here, not a comment; use \";#\""],
    );
    clean(
        MC,
        &[
            "uplevel #0 {set x 1}\n",
            "puts #\n",
            "set c #ff0000\n",
            "foo a # b\n",
            "string trim $s #\n",
            "set x \"#\" y z\n",
        ],
    );
}

const UQ: &str = "unopened-quote";

#[test]
fn unopened_quote() {
    check(
        UQ,
        "puts -nonewline\"hi\"\n",
        &["1:16 quote in the middle of a word is a literal character"],
    );
    check(
        UQ,
        "set x a\"b\n",
        &["1:8 quote in the middle of a word is a literal character"],
    );
    check(
        UQ,
        "puts $a\"b\n",
        &["1:8 quote in the middle of a word is a literal character"],
    );
    // Once, for the word the quote is in, not again for the word around it.
    check(
        UQ,
        "set x [list a\"b]\n",
        &["1:14 quote in the middle of a word is a literal character"],
    );
    check(
        UQ,
        "set x p[list [list a\"b]]\n",
        &["1:21 quote in the middle of a word is a literal character"],
    );
    // The first of a word's, also around a command with one of its own.
    check(
        UQ,
        "set x a\"b\"c\nset y a($i\")[list d\"e]\"\n",
        &[
            "1:8 quote in the middle of a word is a literal character",
            "2:11 quote in the middle of a word is a literal character",
            "2:20 quote in the middle of a word is a literal character",
        ],
    );
    // Not in text that never runs.
    clean(UQ, &["if 0 {puts a\"b}\n"]);
    clean(
        UQ,
        &[
            "puts \"a\\\"b\"\n",
            "puts a\\\"b\n",
            "set x {a\"b}\n",
            "puts \"a\"\n",
            // Expression words keep their quotes as string delimiters.
            "if $x==\"1\" {puts y}\n",
            "expr $x==\"1\"\n",
            "while $x!=\"1\" {break}\n",
        ],
    );
    // An index is bare text in both positions.
    check(
        UQ,
        "set a(\"x\") 1\n",
        &["1:7 quote in the middle of a word is a literal character"],
    );
    check(
        UQ,
        "puts $a(\"x\")\n",
        &["1:9 quote in the middle of a word is a literal character"],
    );
}

/// The sh restart idiom swallows an `exec` line on purpose: in the file's
/// leading comment block only.
#[test]
fn comment_continuation_of_the_sh_restart_idiom() {
    clean(
        CC,
        &[
            "#!/bin/sh\n# the next line restarts using tclsh \\\nexec tclsh \"$0\" \"$@\"\n",
            "#!/bin/sh\n\n# -*- tcl -*- \\\nexec tclsh \"$0\" ${1+\"$@\"}\nputs hi\n",
        ],
    );
    check(
        CC,
        "puts hi\n# x \\\nexec ls\n",
        &["2:5 comment ends in \"\\\", so the next line is part of the comment"],
    );
    check(
        CC,
        "proc p {} {\n# x \\\nexec ls\n}\n",
        &["2:5 comment ends in \"\\\", so the next line is part of the comment"],
    );
    check(
        CC,
        "# x \\\nexecutor run\n",
        &["1:5 comment ends in \"\\\", so the next line is part of the comment"],
    );
}

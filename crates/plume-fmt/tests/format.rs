//! Formatter output for concrete inputs.

mod common;

use common::{REGISTRY, check_fmt, format};
use plume_fmt::{FormatError, FormatOptions};

#[test]
fn top_level_table() {
    let rows: &[(&str, &str)] = &[
        ("set x 1", "set x 1\n"),
        ("  set   x    1   \n", "set x 1\n"),
        ("  \tset x 1", "set x 1\n"),
        ("set x 1\n\n\n\n\nset y 2\n", "set x 1\n\n\nset y 2\n"),
        ("\n\n# c\nset x 1\n\n\n", "# c\nset x 1\n"),
        ("a; b\n", "a\nb\n"),
        ("a;\n", "a\n"),
        ("a;;b", "a\nb\n"),
        ("a ; # c\n", "a ;# c\n"),
        ("a;# c\n", "a ;# c\n"),
        ("a   ;#  c   \n", "a ;#  c\n"),
        (
            "foo a \\\n        b \\\n  c\n",
            "foo a \\\n    b \\\n    c\n",
        ),
        ("set x {a   \n   b}  \n", "set x {a   \n   b}\n"),
        ("puts \"a  b\"", "puts \"a  b\"\n"),
        ("puts a\\ \n", "puts a\\ \n"),
        ("# c \\ \nset x 1\n", "# c \\ \nset x 1\n"),
        ("# a\\\n   b\nset x 1\n", "# a\\\n   b\nset x 1\n"),
        (
            "\u{feff}set  x 1\r\nset y {a\r\nb}\r\n",
            "\u{feff}set x 1\r\nset y {a\r\nb}\r\n",
        ),
        ("set x 1\nset y 2\r\n", "set x 1\nset y 2\n"),
    ];
    for &(input, expected) in rows {
        check_fmt(input, expected);
    }
}

/// A `\n` after an unescaped backslash at the end of the input would make
/// a continuation and change the word's value, so none is added.
#[test]
fn trailing_backslash_gets_no_newline() {
    let rows: &[(&str, &str)] = &[
        ("puts a\\", "puts a\\"),
        ("# c\\", "# c\\"),
        ("# c\\\\  ", "# c\\\\\n"),
    ];
    for &(input, expected) in rows {
        check_fmt(input, expected);
    }
}

/// Line endings are read like Tcl's `source -translation auto`: `\r\n`
/// and a lone `\r` are each one line ending, also inside a braced word.
/// The first line ending decides whether the output uses CRLF.
#[test]
fn lone_cr_line_endings() {
    let rows: &[(&str, &str)] = &[
        ("set x {a\r\r\nb}\n", "set x {a\n\nb}\n"),
        ("set x {a\rb}\n", "set x {a\nb}\n"),
        (
            "set x 1\r\nset y {a\r\r\nb}\r\n",
            "set x 1\r\nset y {a\r\n\r\nb}\r\n",
        ),
        ("a\rb\r\n", "a\nb\n"),
        ("a\r\nb\rc", "a\r\nb\r\nc\r\n"),
        ("# c\r  \nx", "# c\n\nx\n"),
        ("puts a\\\r", "puts a\n"),
        ("a\\\r;b", "a\nb\n"),
    ];
    for &(input, expected) in rows {
        check_fmt(input, expected);
    }
}

/// Ruling R6: a continuation that would be left dangling, before a `;`
/// that ends the command or at the end of the input, is dropped and its
/// command joined, as is one between two top-level commands or before a
/// trailing comment (rule 6 keeps that as `cmd ;# comment`).
#[test]
fn dangling_continuations_join() {
    let rows: &[(&str, &str)] = &[
        ("foo -x y \\\n    ;\nbar\n", "foo -x y\nbar\n"),
        ("foo -x y \\\n    ; bar\n", "foo -x y\nbar\n"),
        ("foo \\\n", "foo\n"),
        ("\\\nfoo\n", "foo\n"),
        ("a; \\\n  b\n", "a\nb\n"),
        ("a \\\n ;# c\n", "a ;# c\n"),
        (
            "proc p {} {\nfoo -x y \\\n ;\n}\n",
            "proc p {} {\n    foo -x y\n}\n",
        ),
    ];
    for &(input, expected) in rows {
        check_fmt(input, expected);
    }
}

#[test]
fn empty_inputs() {
    assert_eq!(
        format("", &REGISTRY, FormatOptions::default()),
        Ok(String::new())
    );
    assert_eq!(
        format("\n\n  \n", &REGISTRY, FormatOptions::default()),
        Ok(String::new())
    );
}

#[test]
fn syntax_error_refused() {
    assert_eq!(
        format("set x {a", &REGISTRY, FormatOptions::default()),
        Err(FormatError::Syntax {
            line: 1,
            col: 7,
            message: "missing close-brace".to_owned(),
        })
    );
    assert!(format("puts [a\n", &REGISTRY, FormatOptions::default()).is_err());
    // Lone `\r` and `\r\n` each count as one line ending.
    assert_eq!(
        format("a\rb\r\nset x {a", &REGISTRY, FormatOptions::default()),
        Err(FormatError::Syntax {
            line: 3,
            col: 7,
            message: "missing close-brace".to_owned(),
        })
    );
}

#[test]
fn shadowing_proc_keeps_data() {
    // `try` is a user proc here, so its braced word is data, not a script.
    check_fmt(
        "proc ::try {a} {}\ntry {\nset x 1\n}\n",
        "proc ::try {a} {}\ntry {\nset x 1\n}\n",
    );
}

/// An arm of `if` that Tcl never runs is formatted as any other, except
/// that one which doesn't parse is left byte for byte.
#[test]
fn never_run_if_arms() {
    let rows: &[(&str, &str)] = &[
        ("if 0 {\n  puts   a\n}\n", "if 0 {\n    puts a\n}\n"),
        (
            "if 0 {\n      set x \"abc\n}\nset   y 1\n",
            "if 0 {\n      set x \"abc\n}\nset y 1\n",
        ),
        (
            "proc p {} {\n  if 0 {  puts [x  }\n}\n",
            "proc p {} {\n    if 0 {  puts [x  }\n}\n",
        ),
        (
            "if 1 {  a  } else {  set x \"abc  }\n",
            "if 1 {a} else {  set x \"abc  }\n",
        ),
        ("if 1 {a} elseif {[x} {b}\n", "if 1 {a} elseif {[x} {b}\n"),
    ];
    for &(input, expected) in rows {
        check_fmt(input, expected);
    }
    // An arm that may run is still refused.
    assert!(
        format(
            "if {1 == 2} {set x \"abc}\n",
            &REGISTRY,
            FormatOptions::default()
        )
        .is_err()
    );
}

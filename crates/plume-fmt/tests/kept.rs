//! What `format` leaves as written: `# plume-format off` regions, and the
//! `after` scripts of a file that cancels one by its text.

mod common;

use common::{REGISTRY, format, format_lines};
use plume_fmt::FormatOptions;
use plume_fmt::verify::{Violation, check};

#[track_caller]
fn formats(input: &str, expected: &str) {
    let got = format(input, &REGISTRY, FormatOptions::default())
        .unwrap_or_else(|e| panic!("{input:?}: {e}"));
    assert_eq!(got, expected, "input: {input:?}");
    assert_eq!(
        check(input, &got, &REGISTRY, FormatOptions::default()),
        Ok(()),
        "input: {input:?}"
    );
}

#[test]
fn a_region_stays_as_written() {
    formats(
        "set  a 1\n# plume-format off\nset  b   2 ;  set c 3   \n\n\n\n   # x   \n  # plume-format on\nset  d 4\n",
        "set a 1\n# plume-format off\nset  b   2 ;  set c 3   \n\n\n\n   # x   \n# plume-format on\nset d 4\n",
    );
    // An empty region, and one of blank lines.
    formats(
        "# plume-format off\n# plume-format on\nset  a 1\n",
        "# plume-format off\n# plume-format on\nset a 1\n",
    );
    formats(
        "# plume-format off\n\n\n\n\n# plume-format on\n",
        "# plume-format off\n\n\n\n\n# plume-format on\n",
    );
}

#[test]
fn a_region_in_a_body_that_is_indented_again() {
    formats(
        "proc f {} {\n  # plume-format off\n   set m {\n a }\n     set  x 1\n  # plume-format on\n  set  y 2\n}\n",
        "proc f {} {\n    # plume-format off\n   set m {\n a }\n     set  x 1\n    # plume-format on\n    set y 2\n}\n",
    );
}

#[test]
fn a_region_without_an_on_runs_to_the_end_of_its_script() {
    // The closer's indentation is part of it.
    formats(
        "if 1 {\n  # plume-format off\n  set  a 1\n   }\nset  b 2\n",
        "if 1 {\n    # plume-format off\n  set  a 1\n   }\nset b 2\n",
    );
    formats(
        "if 1 {\n# plume-format off\nset  a 1 }\nset  b 2\n",
        "if 1 {\n    # plume-format off\nset  a 1 }\nset b 2\n",
    );
    // At the top, with and without a newline at the end.
    formats(
        "# plume-format off\nset  a 1\n\n\n",
        "# plume-format off\nset  a 1\n\n\n",
    );
    formats(
        "# plume-format off\nset  a 1",
        "# plume-format off\nset  a 1",
    );
    formats("# plume-format off\n", "# plume-format off\n");
    formats("# plume-format off", "# plume-format off\n");
}

#[test]
fn an_on_in_another_script_ends_nothing() {
    formats(
        "# plume-format off\nif 1 {\n# plume-format on\n}\nset  a 1\n",
        "# plume-format off\nif 1 {\n# plume-format on\n}\nset  a 1\n",
    );
    formats(
        "if 1 {\n# plume-format off\nset  a 1\n}\n# plume-format on\nset  b 2\n",
        "if 1 {\n    # plume-format off\nset  a 1\n}\n# plume-format on\nset b 2\n",
    );
}

#[test]
fn what_counts_as_a_directive() {
    for off in [
        "#plume-format off",
        "# plume-format: off",
        "#  plume-format :off",
        "# plume-format off, the table is aligned by hand",
    ] {
        let text = format!("{off}\nset  a 1\n");
        formats(&text, &text);
    }
    for text in [
        "# plume-formatoff\nset  a 1\n",
        "# plume-format offf\nset  a 1\n",
        "# see plume-format off\nset  a 1\n",
        // After a command it does nothing.
        "puts hi ;# plume-format off\nset  a 1\n",
    ] {
        let got = format(text, &REGISTRY, FormatOptions::default()).unwrap();
        assert!(got.ends_with("set a 1\n"), "{got:?}");
    }
}

#[test]
fn a_separator_before_a_directive_goes() {
    for before in ["; ", " ;; ", "\\\n"] {
        formats(
            &format!("set  a 1\n{before}# plume-format off\nset  b 2\n"),
            "set a 1\n# plume-format off\nset  b 2\n",
        );
    }
}

#[test]
fn line_endings_become_one_style_in_a_region_too() {
    formats(
        "set a 1\r\n# plume-format off\nset  b 2\nset  c 3\r\n",
        "set a 1\r\n# plume-format off\r\nset  b 2\r\nset  c 3\r\n",
    );
}

#[test]
fn a_syntax_error_in_a_region_refuses_the_file() {
    assert!(
        format(
            "# plume-format off\nset a {\n",
            &REGISTRY,
            FormatOptions::default()
        )
        .is_err()
    );
}

#[test]
fn after_scripts_of_a_file_that_cancels_by_text_stay() {
    formats(
        "after  100 {puts  a; puts b}\nafter cancel {puts  a; puts b}\n",
        "after 100 {puts  a; puts b}\nafter cancel {puts  a; puts b}\n",
    );
    formats(
        "proc p {} {\n  after idle {set  x 1}\n}\nif 1 {after cancel set x 1}\n",
        "proc p {} {\n    after idle {set  x 1}\n}\nif 1 {after cancel set x 1}\n",
    );
    // The script comes from a variable, whose text is in the file.
    formats(
        "after 20 {set  x 1}\nafter 30 {set  y 1}\nset s {set  x 1}\nafter cancel $s\n",
        "after 20 {set  x 1}\nafter 30 {set y 1}\nset s {set  x 1}\nafter cancel $s\n",
    );
    formats(
        "after 20 {set  x 1}\nafter cancel [script \"set  x 1\"]\n",
        "after 20 {set  x 1}\nafter cancel [script \"set  x 1\"]\n",
    );
    // Or in an element of a list there, at any depth.
    formats(
        "array set j {b {set  x 1}}\nafter 20 {set  x 1}\nafter 30 {set  y 1}\nafter cancel $j(b)\n",
        "array set j {b {set  x 1}}\nafter 20 {set  x 1}\nafter 30 {set y 1}\nafter cancel $j(b)\n",
    );
    for list in [
        "set l {{a {set  x 1}} {b \"set  y 1\"}}",
        "foreach s {{set  x 1} {set  y 1}} {\n    puts $s\n}",
    ] {
        let text =
            format!("{list}\nafter 20 {{set  x 1}}\nafter 30 {{set  y 1}}\nafter cancel $s\n");
        formats(&text, &text);
    }
    // A script with the same text is no such value: it is laid out too.
    formats(
        "after 20 {set  x 1}\nafter 30 {set  x 1}\nproc p {} {set  x 1}\nafter cancel $s\n",
        "after 20 {set x 1}\nafter 30 {set x 1}\nproc p {} {set x 1}\nafter cancel $s\n",
    );
    // Cancelled by id, or not at all: the script is tidied.
    for cancel in ["after cancel $id\n", "after cancel after#1\n", ""] {
        let text = format!("after 100 {{puts  a}}\n{cancel}");
        formats(&text, &format!("after 100 {{puts a}}\n{cancel}"));
    }
}

/// Tcl's `source` stops at a Ctrl-Z, and a script may read what follows as
/// data of its own.
#[test]
fn what_follows_a_ctrl_z_stays() {
    for (input, expected) in [
        (
            "puts  a\n\u{1a}key     value\n",
            "puts a\n\u{1a}key     value\n",
        ),
        ("puts  a\n\u{1a}{ [ \"", "puts a\n\u{1a}{ [ \""),
        ("puts  a\u{1a}b\r\nc\nd\r", "puts a\n\u{1a}b\r\nc\nd\r"),
        (
            "puts  a\r\n\u{1a}b\nc  \u{1a}\n",
            "puts a\r\n\u{1a}b\nc  \u{1a}\n",
        ),
        ("\u{1a}a  b", "\u{1a}a  b"),
        ("\u{feff}\u{1a}a  b", "\u{feff}\u{1a}a  b"),
    ] {
        formats(input, expected);
        let lines = format_lines(input, &REGISTRY, FormatOptions::default(), 0..1);
        assert_eq!(lines.unwrap(), expected, "{input:?}");
    }
    // The braces before it aren't closed after it.
    assert!(
        format(
            "proc p {} {\n\u{1a}}\n",
            &REGISTRY,
            FormatOptions::default()
        )
        .is_err()
    );
    let changed = check(
        "a\n\u{1a}b  c",
        "a\n\u{1a}b c",
        &REGISTRY,
        FormatOptions::default(),
    );
    assert_eq!(changed, Err(Violation::Tail));
}

//! Formatting some lines changes the commands on them only.

mod common;

use std::ops::Range;

use common::{REGISTRY, TCL_SOURCE, format, format_lines};
use plume_fmt::FormatOptions;
use plume_fmt::verify::content;
use proptest::prelude::*;

const OPTIONS: FormatOptions = FormatOptions { line_length: 40 };

/// Formatting `lines` of `input` gives `expected`.
#[track_caller]
fn formats(input: &str, lines: Range<u32>, expected: &str) {
    let got = format_lines(input, &REGISTRY, OPTIONS, lines.clone());
    assert_eq!(got.as_deref(), Ok(expected), "{lines:?} of {input:?}");
    assert_eq!(content(input, expected, &REGISTRY), Ok(()));
}

#[test]
fn one_command_of_several() {
    let input = "set  a 1\n\n\n\n\nset  b 2\n# c  \nset  d 4\n";
    formats(input, 5..6, "set  a 1\n\n\n\n\nset b 2\n# c  \nset  d 4\n");
    formats(input, 5..7, "set  a 1\n\n\n\n\nset b 2\n# c\nset  d 4\n");
    // Blank lines around the run stay, those in it are capped.
    formats(input, 3..6, "set  a 1\n\n\n\n\nset b 2\n# c  \nset  d 4\n");
    formats(input, 0..6, "set a 1\n\n\nset b 2\n# c  \nset  d 4\n");
}

#[test]
fn blank_lines_alone_change_nothing() {
    let input = "set  a 1\n\n  \n\nset  b 2\n";
    formats(input, 1..4, input);
    formats(input, 2..2, input);
    formats(input, 9..12, input);
}

#[test]
fn in_a_body_with_another_indentation() {
    let input = "proc f {} {\n  set  a 1\n  set  b 2\n  }\n";
    formats(input, 1..2, "proc f {} {\n    set a 1\n  set  b 2\n  }\n");
    // The closer belongs to the `proc`.
    formats(input, 2..4, "proc f {} {\n    set a 1\n    set b 2\n}\n");
}

#[test]
fn commands_that_share_a_line() {
    let input = "set  x 0\nset  a 1; set  b {\n}; set  c 3\nset  d 4\n";
    let expected = "set  x 0\nset a 1\nset b {\n}\nset c 3\nset  d 4\n";
    formats(input, 1..2, expected);
    formats(input, 2..3, expected);
    // Only once it is formatted is the comment on the command's line.
    formats(
        "set  a 1 ;\\\n # c\nset  b 2\n",
        1..2,
        "set a 1 ;# c\nset  b 2\n",
    );
}

#[test]
fn a_semicolon_on_the_line_after_a_continuation_parts_nothing() {
    formats(
        "set  x 0\nset  a 1 \\\n; set  b 2\nset  c 3\n",
        2..3,
        "set  x 0\nset a 1\nset b 2\nset  c 3\n",
    );
}

#[test]
fn a_line_of_separators_alone_changes_nothing() {
    for separator in [";", "\\", " ; ;"] {
        let input = format!("set  a 1\n{separator}\n\nset  b 2\n");
        formats(&input, 1..2, &input);
        let input = format!("proc  f {{}} {{\n set  a 1\n {separator}\n\n set  b 2\n}}\n");
        formats(&input, 2..3, &input);
    }
}

#[test]
fn a_body_on_the_line_of_its_command() {
    let input = "set  a 1\nif {1} {set  b 2\nset  c 3}\nset  d 4\n";
    formats(
        input,
        2..3,
        "set  a 1\nif {1} {set b 2\n    set c 3}\nset  d 4\n",
    );
    formats(
        "if {1} {set  b 2}\nset  c 3\n",
        0..1,
        "if {1} {set b 2}\nset  c 3\n",
    );
}

#[test]
fn an_arm_of_a_switch() {
    let input = "switch  $x {\n a {\n  foo  a\n  foo  b\n }\n b {foo  c}\n}\nset  c 3\n";
    // A command of an arm is in a script of its own, the arm isn't.
    formats(
        input,
        2..3,
        "switch  $x {\n a {\n        foo a\n  foo  b\n }\n b {foo  c}\n}\nset  c 3\n",
    );
    formats(
        input,
        5..6,
        "switch $x {\n    a {\n        foo a\n        foo b\n    }\n    b {foo c}\n}\nset  c 3\n",
    );
}

#[test]
fn a_part_of_a_continued_command() {
    formats(
        "set  a 1\nfoo  a \\\n b \\\n c\nset  d 4\n",
        2..3,
        "set  a 1\nfoo a \\\n    b \\\n    c\nset  d 4\n",
    );
}

#[test]
fn a_long_line_is_wrapped() {
    formats(
        "set  a 1\nset x [concat $first_list $second_list $third]\nset  b 2\n",
        1..2,
        "set  a 1\nset x [concat $first_list $second_list \\\n    $third]\nset  b 2\n",
    );
}

#[test]
fn line_endings_outside_the_lines_stay() {
    let input = "\u{feff}set  a 1\r\nset  b 2\rset  c 3\nset  d 4\n";
    formats(
        input,
        1..3,
        "\u{feff}set  a 1\r\nset b 2\r\nset c 3\r\nset  d 4\n",
    );
    // A missing final newline is added with its line only.
    formats("set  a 1\nset  b 2", 0..1, "set a 1\nset  b 2");
    formats("set  a 1\nset  b 2", 1..2, "set  a 1\nset b 2\n");
}

#[test]
fn a_kept_region_stays() {
    let input = "set  a 1\n# plume-format off\nset  b 2\n# plume-format on\nset  c 3\n";
    formats(input, 2..3, input);
    formats(
        input,
        1..5,
        "set  a 1\n# plume-format off\nset  b 2\n# plume-format on\nset c 3\n",
    );
}

#[test]
fn a_syntax_error_anywhere_is_refused() {
    assert!(format_lines("set  a 1\nset b {\n", &REGISTRY, OPTIONS, 0..1).is_err());
}

/// Lines of code in and around bodies.
fn source() -> impl Strategy<Value = String> {
    let line = prop::sample::select(vec![
        "set  a   1",
        "  foo  a; foo  b",
        "if {$a} {",
        "  }",
        "}",
        "} else {",
        "foo  a \\",
        " -x 1  -y 2 -z [list aaaaaaa bbbbbbb]",
        "",
        "  ",
        "# c  ",
        "foo ;# c  ",
        "switch $x {",
        " a  {foo  b}",
        "set x \"",
        "\"",
        "  # plume-format off",
        "# plume-format on",
        "if {$a} {foo  a; foo b}",
        "set y [",
        "]",
        "; foo \\",
        "after cancel {foo  a}",
    ]);
    let end = prop::sample::select(vec!["\n", "\n", "\n", "\r\n", "\r"]);
    prop::collection::vec((line, end), 0..20).prop_map(|lines| {
        lines
            .into_iter()
            .flat_map(|(line, end)| [line, end])
            .collect()
    })
}

fn check_lines(text: &str, lines: Range<u32>) -> Result<(), TestCaseError> {
    let Ok(all) = format(text, &REGISTRY, OPTIONS) else {
        return Ok(());
    };
    let some = format_lines(text, &REGISTRY, OPTIONS, lines.clone()).unwrap();
    prop_assert_eq!(content(text, &some, &REGISTRY), Ok(()));
    // The rest is formatted as if the lines hadn't been.
    prop_assert_eq!(format(&some, &REGISTRY, OPTIONS), Ok(all), "{:?}", some);
    // The same lines, wherever they went, are formatted.
    let every = format_lines(text, &REGISTRY, OPTIONS, 0..u32::MAX);
    prop_assert_eq!(every, format(text, &REGISTRY, OPTIONS));
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(4096))]

    #[test]
    fn line_properties(text in source(), start in 0u32..20, count in 0u32..6) {
        check_lines(&text, start..start + count)?;
    }
}

proptest! {
    #[test]
    fn arbitrary_text(text in TCL_SOURCE, start in 0u32..9, count in 0u32..6) {
        check_lines(&text, start..start + count)?;
    }
}

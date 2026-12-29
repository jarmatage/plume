//! `verify::check` rejects each way an output can break the formatter's
//! promise, and accepts what the formatter writes.

mod common;

use std::fs;
use std::path::PathBuf;

use common::{REGISTRY, format};
use plume_fmt::FormatOptions;
use plume_fmt::verify::{Violation, check, meaning};

#[test]
fn rejects_broken_outputs() {
    type Expected = fn(&Violation) -> bool;
    let skeleton: Expected = |v| matches!(v, Violation::Skeleton { .. });
    let line_break: Expected = |v| matches!(v, Violation::LineBreak { .. });
    let rows: [(&str, &str, Expected); 10] = [
        ("set x {a  b}\n", "set x {a b}\n", skeleton),
        ("puts \"a  b\"\n", "puts \"a b\"\n", skeleton),
        // The braced word of a shadowed command is data, not an expression.
        (
            "proc expr {x} {puts $x}\nexpr {1  +  2}\n",
            "proc expr {x} {puts $x}\nexpr {1 + 2}\n",
            skeleton,
        ),
        // An expression that doesn't parse keeps its trivia.
        ("expr {a  b}\n", "expr {a b}\n", skeleton),
        ("expr {max(1,  a  b)}\n", "expr {max(1, a b)}\n", skeleton),
        ("cmd a \\\n b\n", "cmd a b\n", line_break),
        ("set x 1\nset y 2\n", "set x 1; set y 2\n", line_break),
        ("if 1 {\n}\n", "if 1 { }\n", line_break),
        ("set  x 1\n", "set  x 1\n", |v| {
            *v == Violation::NotIdempotent { line: 1 }
        }),
        ("set x 1\n", "set x {\n", |v| {
            matches!(v, Violation::Refused(_))
        }),
    ];
    for (input, output, expected) in rows {
        match check(input, output, &REGISTRY, FormatOptions::default()) {
            Err(v) => assert!(expected(&v), "{input:?} to {output:?}: {v:?}"),
            Ok(()) => panic!("{input:?} to {output:?} passed"),
        }
    }
}

/// The control of [`rejects_broken_outputs`]: the formatter's own outputs
/// pass.
#[test]
fn accepts_formatted_outputs() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data");
    let mut texts: Vec<String> = fs::read_dir(&dir)
        .expect("the fixtures exist")
        .map(|e| e.expect("readable dir entry").path())
        .map(|p| fs::read_to_string(p).expect("a UTF-8 fixture"))
        .collect();
    assert!(!texts.is_empty(), "no fixtures found");
    texts.extend(
        [
            "",
            "\n\n",
            "set  x   1 ; set y 2",
            "cmd a \\\n b\n",
            "set x [\\\n]\n",
            "cmd \\\n # not a comment\n",
            "if {$a&&$b} {\r\n  puts hi\r\n}\r\n",
            "\u{feff}switch $x {a {b}  c {d}}\n",
            "set x 1 \\\n;# why\n",
            "proc expr {x} {puts $x}\nexpr  {1  +  2}\n",
            // Failed expressions, with substitutions that are formatted.
            "expr  {a  b [set  x  1]}\n",
            "if {max(1,  a  b) + [expr  {1+2}]} {\n  x\n}\n",
            "expr {a \\\n   b}\n",
        ]
        .map(str::to_owned),
    );
    for text in texts {
        let out = format(&text, &REGISTRY, FormatOptions::default())
            .unwrap_or_else(|e| panic!("{text:?}: {e}"));
        assert_eq!(
            check(&text, &out, &REGISTRY, FormatOptions::default()),
            Ok(()),
            "{text:?}"
        );
    }
}

#[test]
fn meaning_reports_what_an_output_changed() {
    type Expected = fn(&Violation) -> bool;
    let skeleton: Expected = |v| matches!(v, Violation::Skeleton { .. });
    let bom: Expected = |v| *v == Violation::Bom;
    let endings: Expected = |v| *v == Violation::LineEndings;
    let rows: [(&str, &str, Expected); 13] = [
        ("set x {a  b}\n", "set x {a b}\n", skeleton),
        ("while 1 { }\n", "while 1 {}\n", skeleton),
        ("while 1 {}\n", "while 1 {\n}\n", skeleton),
        (
            "oo::define C destructor {\n}\n",
            "oo::define C destructor {}\n",
            skeleton,
        ),
        ("set x 1\n", "set x {\n", skeleton),
        ("set x 1\n", "set x 1\nset y 2\n", skeleton),
        ("# a  b\n", "# a b\n", skeleton),
        ("\u{feff}set x 1\n", "set x 1\n", bom),
        ("set x 1\n", "\u{feff}set x 1\n", bom),
        ("set x 1\n", "set x 1\r\n", endings),
        ("set x 1\r\n", "set x 1\n", endings),
        ("a\r\nb\r\n", "a\r\nb\n", endings),
        ("a\nb\n", "a\rb\n", endings),
    ];
    for (input, output, expected) in rows {
        match meaning(input, output, &REGISTRY) {
            Err(v) => assert!(expected(&v), "{input:?} to {output:?}: {v:?}"),
            Ok(()) => panic!("{input:?} to {output:?} passed"),
        }
    }
    // What `check` also asks for is no change of meaning.
    for (input, output) in [
        ("cmd a \\\n b\n", "cmd a b\n"),
        ("set x 1\nset y 2\n", "set x 1; set y 2\n"),
        ("set  x 1\n", "set  x 1\n"),
        ("a\r\nb\n", "a\r\nb\r\n"),
        ("a\rb", "a\nb\n"),
        ("if 1 {\n}\n", "if 1 { }\n"),
        ("set x [ ]\n", "set x []\n"),
    ] {
        assert_eq!(meaning(input, output, &REGISTRY), Ok(()), "{input:?}");
    }
}

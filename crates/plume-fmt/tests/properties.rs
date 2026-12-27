//! Properties every formatting must have: no panics, and everything
//! [`plume_fmt::verify::check`] asks of an output.

mod common;

use std::fs;
use std::path::PathBuf;

use common::{REGISTRY, TCL_SOURCE, format};
use plume_fmt::FormatOptions;
use plume_fmt::verify::check;
use proptest::prelude::*;
use proptest::test_runner::TestCaseError;

/// If `text` formats, the output passes [`check`], also where most lines
/// are too long.
fn check_properties(text: &str) -> Result<(), TestCaseError> {
    for line_length in [100, 40, 20] {
        let options = FormatOptions { line_length };
        if let Ok(out) = format(text, &REGISTRY, options)
            && let Err(v) = check(text, &out, &REGISTRY, options)
        {
            return Err(TestCaseError::fail(format!(
                "{text:?} at {line_length}: {v}"
            )));
        }
    }
    Ok(())
}

/// Line breaks next to brackets, the shapes Ruling R6 keeps, in a body, a
/// command substitution, an expression and an arm list.
#[test]
fn continuations_next_to_brackets_survive() {
    for text in [
        "set x [list \\\n a \\\n]\n",
        "set x [\\\n a]\n",
        "if {\\\n $a\\\n} {\\\n x \\\n}\n",
        "switch $x {\\\n a {} \\\n}\n",
    ] {
        if let Err(e) = check_properties(text) {
            panic!("{e}");
        }
    }
}

/// Minimized inputs of the `format` fuzz target.
#[test]
fn fuzz_findings() {
    for text in [
        // U+FEFF past the start of a file is part of a word, not a BOM: the
        // output must not move it to the start.
        "\t\u{feff}",
        "\n\u{feff}# no comment\r\n",
        "; \\\n \u{feff}",
        // The control: here the file has a BOM of its own.
        "\u{feff}\n\u{feff}x",
    ] {
        if let Err(e) = check_properties(text) {
            panic!("{e}");
        }
    }
}

/// Separator trivia: none, spaces, newlines, continuations, and `;`s next
/// to them.
fn separator() -> impl Strategy<Value = &'static str> {
    prop::sample::select(vec![
        "", " ", "\n", "\n\n\n", "\\\n", " \\\n  ", "\\\n\n", ";", " ; \\\n", " \\\n ;",
    ])
}

/// Word-separating trivia: like [`separator`], but never empty or a `;`.
fn word_gap() -> impl Strategy<Value = &'static str> {
    prop::sample::select(vec![" ", "  ", "\\\n", " \\\n    "])
}

/// Commands whose bodies, command substitutions, expressions and arm lists
/// have arbitrary separators right after their opener and before their
/// closer, the places a continuation was once joined.
fn bracketed_source() -> impl Strategy<Value = String> {
    let words = prop::sample::select(vec!["a", "-x 1", "[f]", "$v", "{d  e}"]);
    let command = (words.clone(), word_gap(), words).prop_map(|(a, g, b)| format!("cmd {a}{g}{b}"));
    let piece = (separator(), command, separator(), separator(), separator()).prop_flat_map(
        |(t1, c, t2, t3, t4)| {
            prop::sample::select(vec![
                format!("set x [{t1}{c}{t2}]"),
                format!("if {{{t1}$a && $b{t2}}} {{{t3}{c}{t4}}}"),
                format!("proc p {{}} {{{t1}{c}{t2}{c}{t3}}}"),
                format!("switch $x {{{t1}a {{{t2}{c}{t3}}}{t4}}}"),
                format!("set y [list{t1}\\\n a [{t2}{c}{t3}]{t4}]"),
            ])
        },
    );
    prop::collection::vec((piece, separator()), 1..4).prop_map(|pieces| {
        pieces
            .into_iter()
            .map(|(p, s)| format!("{p}{s}"))
            .collect::<Vec<_>>()
            .join("\n")
    })
}

/// Lines of code with directives between them, in bodies and at the top.
fn region_source() -> impl Strategy<Value = String> {
    let line = prop::sample::select(vec![
        "# plume-format off",
        "  # plume-format: on",
        "# plume-format on",
        "set  a   1",
        "  if {$a} {",
        "  }",
        "proc p {} {",
        "}",
        "switch $x {",
        "  a  {b  c}",
        "after  1 {puts  a}",
        "after cancel {puts  a}",
        "set x [list \\",
        "  ]",
        "# c \\",
        "  ;#  t  ",
        "",
    ]);
    let end = prop::sample::select(vec!["\n", "\n", "\r\n", "; ", " ", ""]);
    prop::collection::vec((line, end), 0..16).prop_map(|lines| {
        lines
            .into_iter()
            .flat_map(|(line, end)| [line, end])
            .collect()
    })
}

/// Commands with what is wrapped in ways of its own, nested in each other.
fn long_source() -> impl Strategy<Value = String> {
    let leaf = prop::sample::select(vec![
        "$v",
        "word",
        "-opt",
        "-x 1",
        "{d  e}",
        "\"s t\"",
        "a[f  g]b",
        "$a(b  c)",
        "é😀",
        "{}",
        "\"two\nlines\"",
        "http://x",
        "\\\n",
    ])
    .prop_map(str::to_owned);
    let nested = leaf.prop_recursive(5, 48, 5, |inner| {
        let words = prop::collection::vec(inner.clone(), 1..5).prop_map(|w| w.join(" "));
        (words, inner.clone(), inner).prop_flat_map(|(words, a, b)| {
            prop::sample::select(vec![
                format!("[cmd {words}]"),
                format!("{{*}}[cmd {words}]"),
                format!("[expr {{[cmd {words}] + $b && ({a} || $c) || !$d}}]"),
                format!("[expr {{$c ? max([cmd {a}], $b * 2) : -$d - [cmd {b}]}}]"),
                format!("[lmap x [cmd {a}] {{cmd {words}}}]"),
                format!("[if {{$x == [cmd {a}]}} {{cmd {b}}} else {{cmd {words}; cmd}}]"),
                format!("[switch $x {{a {{cmd {words}}} b - c {{cmd {a}}}}}]"),
                format!("[after 1 {{cmd {words}}}]"),
                format!("[catch {{cmd {words} ;# note}}]"),
            ])
        })
    });
    let end = prop::sample::select(vec!["", " ;# note", " ;# noqa", " \\\n -y 2"]);
    prop::collection::vec((nested, end), 1..4).prop_map(|commands| {
        commands
            .into_iter()
            .flat_map(|(words, end)| ["cmd ".to_owned(), words, end.to_owned(), "\n".to_owned()])
            .collect()
    })
}

proptest! {
    /// Lines that are broken by every rule.
    #[test]
    fn wrap_properties(src in long_source()) {
        check_properties(&src)?;
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(2048))]

    /// Text with kept regions formats like any other.
    #[test]
    fn region_properties(src in region_source()) {
        check_properties(&src)?;
    }
}

proptest! {
    /// Generated commands with separators next to every opener and closer.
    #[test]
    fn bracket_properties(src in bracketed_source()) {
        check_properties(&src)?;
        check_properties(&format!("proc q {{}} {{\n{src}\n}}"))?;
    }

    /// Arbitrary source, plain and as a `proc` body and `switch` arms.
    #[test]
    fn format_properties(src in TCL_SOURCE) {
        check_properties(&src)?;
        check_properties(&format!("proc p {{a}} {{{src}}}"))?;
        check_properties(&format!("switch $x {{{src}}}"))?;
    }
}

#[test]
fn syntax_fixtures() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../plume-syntax/tests/data");
    let mut files: Vec<PathBuf> = fs::read_dir(&dir)
        .expect("plume-syntax fixtures exist")
        .map(|e| e.expect("readable dir entry").path())
        .filter(|p| p.extension().is_some_and(|e| e == "tcl"))
        .collect();
    files.sort();
    assert!(!files.is_empty(), "no fixtures found");
    for path in files {
        let src = String::from_utf8(fs::read(&path).expect("readable fixture"))
            .expect("fixture is UTF-8");
        let result = format(&src, &REGISTRY, FormatOptions::default());
        if path.ends_with("errors_recovery.tcl") {
            assert!(result.is_err(), "{} formatted", path.display());
            continue;
        }
        assert!(result.is_ok(), "{}: {result:?}", path.display());
        if let Err(e) = check_properties(&src) {
            panic!("{}: {e}", path.display());
        }
    }
}

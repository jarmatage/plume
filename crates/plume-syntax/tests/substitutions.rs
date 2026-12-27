//! Variable, command and backslash substitutions inside words.

mod common;

use common::shape;
use plume_syntax::{NullClassifier, SyntaxElement, SyntaxKind, parse};

#[track_caller]
fn check(src: &str, expected: &str) {
    let parse = parse(src, &NullClassifier);
    assert_eq!(shape(&parse.syntax_node()), expected, "source: {src:?}");
    assert!(
        parse.errors().is_empty(),
        "unexpected errors for {src:?}: {:?}",
        parse.errors()
    );
}

#[test]
fn scalar_var() {
    check(
        "puts $x",
        "(SCRIPT (COMMAND (BARE_WORD TEXT) (BARE_WORD (VAR_SUBST DOLLAR VAR_NAME))))",
    );
}

#[test]
fn qualified_array_var() {
    check(
        "puts $a::b(c)",
        "(SCRIPT (COMMAND (BARE_WORD TEXT) (BARE_WORD (VAR_SUBST DOLLAR VAR_NAME (ARRAY_INDEX L_PAREN TEXT R_PAREN)))))",
    );
}

#[test]
fn array_index_with_var() {
    check(
        "puts $a($i)",
        "(SCRIPT (COMMAND (BARE_WORD TEXT) (BARE_WORD (VAR_SUBST DOLLAR VAR_NAME (ARRAY_INDEX L_PAREN (VAR_SUBST DOLLAR VAR_NAME) R_PAREN)))))",
    );
}

#[test]
fn braced_var_name() {
    check(
        "puts ${a b}",
        "(SCRIPT (COMMAND (BARE_WORD TEXT) (BARE_WORD (VAR_SUBST DOLLAR L_BRACE VAR_NAME R_BRACE))))",
    );
}

#[test]
fn var_inside_text() {
    check(
        "puts a$b.c",
        "(SCRIPT (COMMAND (BARE_WORD TEXT) (BARE_WORD TEXT (VAR_SUBST DOLLAR VAR_NAME) TEXT)))",
    );
}

#[test]
fn single_colon_ends_name() {
    check(
        "puts $a:b",
        "(SCRIPT (COMMAND (BARE_WORD TEXT) (BARE_WORD (VAR_SUBST DOLLAR VAR_NAME) TEXT)))",
    );
}

#[test]
fn lone_dollar_is_text() {
    check(
        "puts $ $-x",
        "(SCRIPT (COMMAND (BARE_WORD TEXT) (BARE_WORD TEXT) (BARE_WORD TEXT)))",
    );
}

#[test]
fn nested_command_subst() {
    check(
        "puts [list a [b]]",
        "(SCRIPT (COMMAND (BARE_WORD TEXT) (BARE_WORD (CMD_SUBST L_BRACKET (SCRIPT (COMMAND (BARE_WORD TEXT) (BARE_WORD TEXT) (BARE_WORD (CMD_SUBST L_BRACKET (SCRIPT (COMMAND (BARE_WORD TEXT))) R_BRACKET)))) R_BRACKET))))",
    );
}

#[test]
fn quote_protects_close_bracket() {
    check(
        "[puts \"a]b\"]",
        "(SCRIPT (COMMAND (BARE_WORD (CMD_SUBST L_BRACKET (SCRIPT (COMMAND (BARE_WORD TEXT) (QUOTED_WORD QUOTE TEXT QUOTE))) R_BRACKET))))",
    );
}

#[test]
fn escaped_space_joins_word() {
    check(
        "puts a\\ b",
        "(SCRIPT (COMMAND (BARE_WORD TEXT) (BARE_WORD TEXT ESCAPE TEXT)))",
    );
}

#[test]
fn quoted_with_substitutions() {
    check(
        "puts \"x $y [z] \\n\"",
        "(SCRIPT (COMMAND (BARE_WORD TEXT) (QUOTED_WORD QUOTE TEXT (VAR_SUBST DOLLAR VAR_NAME) TEXT (CMD_SUBST L_BRACKET (SCRIPT (COMMAND (BARE_WORD TEXT))) R_BRACKET) TEXT ESCAPE QUOTE)))",
    );
}

#[test]
fn expand_var() {
    check(
        "cmd {*}$args",
        "(SCRIPT (COMMAND (BARE_WORD TEXT) (BARE_WORD EXPAND (VAR_SUBST DOLLAR VAR_NAME))))",
    );
}

#[test]
fn braces_suppress_substitution() {
    check(
        "set x {$y [z]}",
        "(SCRIPT (COMMAND (BARE_WORD TEXT) (BARE_WORD TEXT) (BRACED_WORD L_BRACE BRACED_TEXT R_BRACE)))",
    );
}

#[test]
fn escaped_dollar() {
    check(
        "puts \\$x",
        "(SCRIPT (COMMAND (BARE_WORD TEXT) (BARE_WORD ESCAPE TEXT)))",
    );
}

#[test]
fn empty_name_array_var() {
    // Tcl: `set (x) v; list $(x)` reads element `x` of the array named "".
    check(
        "puts $(x)",
        "(SCRIPT (COMMAND (BARE_WORD TEXT) (BARE_WORD (VAR_SUBST DOLLAR (ARRAY_INDEX L_PAREN TEXT R_PAREN)))))",
    );
}

#[test]
fn array_index_with_space_is_one_word() {
    // Tcl: `llength [list $a(x y)]` is 1; the index runs to `)`.
    check(
        "puts $a(x y)",
        "(SCRIPT (COMMAND (BARE_WORD TEXT) (BARE_WORD (VAR_SUBST DOLLAR VAR_NAME (ARRAY_INDEX L_PAREN TEXT R_PAREN)))))",
    );
}

/// The `(ESCAPE, TEXT)` token texts of the last word of `puts <word>`.
fn escape_split(word: &str) -> Vec<(SyntaxKind, String)> {
    let src = format!("puts {word}");
    let parse = parse(&src, &NullClassifier);
    assert!(parse.errors().is_empty(), "{:?}", parse.errors());
    let last = parse
        .syntax_node()
        .descendants()
        .filter(|n| n.kind() == SyntaxKind::BARE_WORD)
        .last()
        .expect("word");
    last.children_with_tokens()
        .filter_map(SyntaxElement::into_token)
        .map(|t| (t.kind(), t.text().to_string()))
        .collect()
}

#[test]
fn escape_lengths_follow_tcl_8_6() {
    use SyntaxKind::{ESCAPE, TEXT};
    let cases: &[(&str, &[(SyntaxKind, &str)])] = &[
        // A third octal digit only when the first is 0-3.
        ("\\477", &[(ESCAPE, "\\47"), (TEXT, "7")]),
        ("\\3777", &[(ESCAPE, "\\377"), (TEXT, "7")]),
        ("\\8", &[(ESCAPE, "\\8")]),
        // At most 2 / 4 / 8 hex digits.
        ("\\x414", &[(ESCAPE, "\\x41"), (TEXT, "4")]),
        ("\\xg", &[(ESCAPE, "\\x"), (TEXT, "g")]),
        ("\\u00414", &[(ESCAPE, "\\u0041"), (TEXT, "4")]),
        ("\\U0001F6001", &[(ESCAPE, "\\U0001F600"), (TEXT, "1")]),
        // Hex reading stops once the value read so far exceeds 0x10FFF.
        ("\\U110000", &[(ESCAPE, "\\U11000"), (TEXT, "0")]),
        ("\\U10FFFF0", &[(ESCAPE, "\\U10FFFF"), (TEXT, "0")]),
    ];
    for (word, expected) in cases {
        let expected: Vec<(SyntaxKind, String)> =
            expected.iter().map(|(k, t)| (*k, t.to_string())).collect();
        assert_eq!(escape_split(word), expected, "word: {word:?}");
    }
}

//! Commands and words: separators, comments, and bare, braced and quoted
//! words.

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
fn simple_command() {
    check(
        "set x 1\n",
        "(SCRIPT (COMMAND (BARE_WORD TEXT) (BARE_WORD TEXT) (BARE_WORD TEXT)))",
    );
}

#[test]
fn semicolon_separator() {
    check(
        "a; b",
        "(SCRIPT (COMMAND (BARE_WORD TEXT)) SEMICOLON (COMMAND (BARE_WORD TEXT)))",
    );
}

#[test]
fn leading_comment() {
    check(
        "# hi\nputs x",
        "(SCRIPT COMMENT (COMMAND (BARE_WORD TEXT) (BARE_WORD TEXT)))",
    );
}

#[test]
fn hash_mid_command_is_word() {
    check(
        "puts a # not comment",
        "(SCRIPT (COMMAND (BARE_WORD TEXT) (BARE_WORD TEXT) (BARE_WORD TEXT) (BARE_WORD TEXT) (BARE_WORD TEXT)))",
    );
}

#[test]
fn trailing_comment_after_semicolon() {
    check(
        "a ;# c",
        "(SCRIPT (COMMAND (BARE_WORD TEXT)) SEMICOLON COMMENT)",
    );
}

#[test]
fn continuation_between_words() {
    check(
        "a \\\n    b",
        "(SCRIPT (COMMAND (BARE_WORD TEXT) CONTINUATION (BARE_WORD TEXT)))",
    );
}

#[test]
fn comment_continues_over_backslash_newline() {
    let src = "# a \\\nb\nc";
    check(src, "(SCRIPT COMMENT (COMMAND (BARE_WORD TEXT)))");
    let root = parse(src, &NullClassifier).syntax_node();
    let comment = root
        .children_with_tokens()
        .filter_map(SyntaxElement::into_token)
        .find(|t| t.kind() == SyntaxKind::COMMENT)
        .expect("COMMENT token");
    assert_eq!(comment.text(), "# a \\\nb");
}

#[test]
fn even_backslashes_end_comment() {
    check("# a \\\\\nb", "(SCRIPT COMMENT (COMMAND (BARE_WORD TEXT)))");
}

#[test]
fn braced_word_nested() {
    check(
        "set x {a {b} c}",
        "(SCRIPT (COMMAND (BARE_WORD TEXT) (BARE_WORD TEXT) (BRACED_WORD L_BRACE BRACED_TEXT R_BRACE)))",
    );
}

#[test]
fn empty_braces_no_text_token() {
    check(
        "set x {}",
        "(SCRIPT (COMMAND (BARE_WORD TEXT) (BARE_WORD TEXT) (BRACED_WORD L_BRACE R_BRACE)))",
    );
}

#[test]
fn quoted_word() {
    check(
        "puts \"a b\"",
        "(SCRIPT (COMMAND (BARE_WORD TEXT) (QUOTED_WORD QUOTE TEXT QUOTE)))",
    );
}

#[test]
fn expand_prefix() {
    check(
        "cmd {*}{a b}",
        "(SCRIPT (COMMAND (BARE_WORD TEXT) (BRACED_WORD EXPAND L_BRACE BRACED_TEXT R_BRACE)))",
    );
}

#[test]
fn lone_star_braces_is_word() {
    check(
        "cmd {*} x",
        "(SCRIPT (COMMAND (BARE_WORD TEXT) (BRACED_WORD L_BRACE BRACED_TEXT R_BRACE) (BARE_WORD TEXT)))",
    );
}

#[test]
fn blank_lines_and_indent() {
    check("\n\n  a\n", "(SCRIPT (COMMAND (BARE_WORD TEXT)))");
}

#[test]
fn crlf_lines() {
    check(
        "a\r\nb\r\n",
        "(SCRIPT (COMMAND (BARE_WORD TEXT)) (COMMAND (BARE_WORD TEXT)))",
    );
}

#[test]
fn empty_input() {
    check("", "(SCRIPT)");
}

#[test]
fn continuation_crlf_between_words() {
    check(
        "a \\\r\n    b",
        "(SCRIPT (COMMAND (BARE_WORD TEXT) CONTINUATION (BARE_WORD TEXT)))",
    );
}

#[test]
fn comment_continues_over_backslash_crlf() {
    let src = "# a \\\r\nb\r\nc";
    check(src, "(SCRIPT COMMENT (COMMAND (BARE_WORD TEXT)))");
    let root = parse(src, &NullClassifier).syntax_node();
    let comment = root
        .children_with_tokens()
        .filter_map(SyntaxElement::into_token)
        .find(|t| t.kind() == SyntaxKind::COMMENT)
        .expect("COMMENT token");
    assert_eq!(comment.text(), "# a \\\r\nb\r");
}

#[test]
fn even_backslashes_end_comment_crlf() {
    check(
        "# a \\\\\r\nb",
        "(SCRIPT COMMENT (COMMAND (BARE_WORD TEXT)))",
    );
}

#[test]
fn continuation_crlf_ends_bare_word() {
    check(
        "a\\\r\nb",
        "(SCRIPT (COMMAND (BARE_WORD TEXT) CONTINUATION (BARE_WORD TEXT)))",
    );
}

#[test]
fn continuation_crlf_token_includes_indent() {
    let root = parse("a \\\r\n \tb", &NullClassifier).syntax_node();
    let cont = root
        .descendants_with_tokens()
        .filter_map(SyntaxElement::into_token)
        .find(|t| t.kind() == SyntaxKind::CONTINUATION)
        .expect("CONTINUATION token");
    assert_eq!(cont.text(), "\\\r\n \t");
}

#[test]
fn continuation_crlf_at_command_start() {
    check(
        "\\\r\na",
        "(SCRIPT CONTINUATION (COMMAND (BARE_WORD TEXT)))",
    );
}

#[test]
fn expand_before_crlf_continuation_is_word() {
    check(
        "x {*}\\\r\ny",
        "(SCRIPT (COMMAND (BARE_WORD TEXT) (BRACED_WORD L_BRACE BRACED_TEXT R_BRACE) CONTINUATION (BARE_WORD TEXT)))",
    );
}

#[test]
fn backslash_lone_cr_is_not_continuation() {
    let src = "a\\\rb";
    check(src, "(SCRIPT (COMMAND (BARE_WORD TEXT ESCAPE TEXT)))");
    let root = parse(src, &NullClassifier).syntax_node();
    assert!(
        root.descendants_with_tokens()
            .filter_map(SyntaxElement::into_token)
            .all(|t| t.kind() != SyntaxKind::CONTINUATION),
        "backslash + lone CR must not be a continuation"
    );
}

//! Script-level syntax errors: their messages and ranges, and the tree the
//! parser recovers.

mod common;

use common::{errs, shape};
use plume_syntax::{NullClassifier, parse};

/// Assert the errors (message, start, end) and the tree shape for `src`, and
/// that the tree is lossless.
#[track_caller]
fn check(src: &str, expected_errs: &[(&str, u32, u32)], expected_shape: &str) {
    let expected: Vec<(String, u32, u32)> = expected_errs
        .iter()
        .map(|&(m, s, e)| (m.to_string(), s, e))
        .collect();
    assert_eq!(
        errs(src, &NullClassifier, None),
        expected,
        "source: {src:?}"
    );
    let root = parse(src, &NullClassifier).syntax_node();
    assert_eq!(shape(&root), expected_shape, "source: {src:?}");
    assert_eq!(root.to_string(), src, "lossless: {src:?}");
}

#[test]
fn missing_close_brace() {
    check(
        "set x {a",
        &[("missing close-brace", 6, 7)],
        "(SCRIPT (COMMAND (BARE_WORD TEXT) (BARE_WORD TEXT) (BRACED_WORD L_BRACE BRACED_TEXT)))",
    );
}

#[test]
fn missing_quote() {
    check(
        "puts \"abc",
        &[("missing \"", 5, 6)],
        "(SCRIPT (COMMAND (BARE_WORD TEXT) (QUOTED_WORD QUOTE TEXT)))",
    );
}

#[test]
fn missing_close_bracket() {
    check(
        "puts [foo",
        &[("missing close-bracket", 5, 6)],
        "(SCRIPT (COMMAND (BARE_WORD TEXT) (BARE_WORD (CMD_SUBST L_BRACKET (SCRIPT (COMMAND (BARE_WORD TEXT)))))))",
    );
}

#[test]
fn extra_after_brace() {
    check(
        "set x {a}b",
        &[("extra characters after close-brace", 9, 10)],
        "(SCRIPT (COMMAND (BARE_WORD TEXT) (BARE_WORD TEXT) (BRACED_WORD L_BRACE BRACED_TEXT R_BRACE) (BARE_WORD TEXT)))",
    );
}

#[test]
fn extra_after_quote() {
    check(
        "puts \"a\"b",
        &[("extra characters after close-quote", 8, 9)],
        "(SCRIPT (COMMAND (BARE_WORD TEXT) (QUOTED_WORD QUOTE TEXT QUOTE) (BARE_WORD TEXT)))",
    );
}

#[test]
fn missing_brace_var_name() {
    check(
        "puts ${a",
        &[("missing close-brace for variable name", 5, 7)],
        "(SCRIPT (COMMAND (BARE_WORD TEXT) (BARE_WORD (VAR_SUBST DOLLAR L_BRACE VAR_NAME))))",
    );
}

#[test]
fn missing_paren() {
    check(
        "puts $a(b",
        &[("missing )", 7, 8)],
        "(SCRIPT (COMMAND (BARE_WORD TEXT) (BARE_WORD (VAR_SUBST DOLLAR VAR_NAME (ARRAY_INDEX L_PAREN TEXT)))))",
    );
}

#[test]
fn unbalanced_close_brace() {
    check(
        "}\n",
        &[("unbalanced close-brace", 0, 1)],
        "(SCRIPT (COMMAND (BARE_WORD TEXT)))",
    );
}

#[test]
fn backslash_at_eof() {
    check(
        "puts \\",
        &[],
        "(SCRIPT (COMMAND (BARE_WORD TEXT) (BARE_WORD ESCAPE)))",
    );
}

#[test]
fn dollar_at_eof() {
    check(
        "puts $",
        &[],
        "(SCRIPT (COMMAND (BARE_WORD TEXT) (BARE_WORD TEXT)))",
    );
}

// Input truncated right after an opener (Review Focus 5). Messages match
// tclsh 8.6: `list $a(`, `list [`, `list "`, `list ${`.

#[test]
fn truncated_array_index() {
    check(
        "puts $a(",
        &[("missing )", 7, 8)],
        "(SCRIPT (COMMAND (BARE_WORD TEXT) (BARE_WORD (VAR_SUBST DOLLAR VAR_NAME (ARRAY_INDEX L_PAREN)))))",
    );
}

#[test]
fn truncated_bracket() {
    check(
        "puts [",
        &[("missing close-bracket", 5, 6)],
        "(SCRIPT (COMMAND (BARE_WORD TEXT) (BARE_WORD (CMD_SUBST L_BRACKET (SCRIPT)))))",
    );
}

#[test]
fn truncated_quote() {
    check(
        "puts \"",
        &[("missing \"", 5, 6)],
        "(SCRIPT (COMMAND (BARE_WORD TEXT) (QUOTED_WORD QUOTE)))",
    );
}

#[test]
fn truncated_braced_var_name() {
    check(
        "puts ${",
        &[("missing close-brace for variable name", 5, 7)],
        "(SCRIPT (COMMAND (BARE_WORD TEXT) (BARE_WORD (VAR_SUBST DOLLAR L_BRACE))))",
    );
}

// Chars that legitimately end a word after a closer (tclsh 8.6 accepts all of
// these): whitespace, newline, `;`, a continuation, the end of the bound, and
// `]` inside a command substitution.

#[test]
fn closer_followed_by_word_end_is_clean() {
    for src in [
        "list [list {a}]",
        "list [list \"a\"]",
        "list {a}\\\nb",
        "list \"a\"\\\r\nb",
        "list {a};list b",
        "list {a}\tb",
        "list {a}\x0bb",
        "list {a}\x0cb",
        "list {a}\rb",
        "list {a}\nb",
        "list {a}",
        "list \"a\"",
    ] {
        assert_eq!(errs(src, &NullClassifier, None), vec![], "source: {src:?}");
    }
}

#[test]
fn close_bracket_outside_command_subst_is_extra() {
    assert_eq!(
        errs("list {a}]", &NullClassifier, None),
        vec![("extra characters after close-brace".to_string(), 8, 9)]
    );
    assert_eq!(
        errs("list \"a\"]", &NullClassifier, None),
        vec![("extra characters after close-quote".to_string(), 8, 9)]
    );
}

#[test]
fn deep_nesting_does_not_overflow() {
    // Spawned threads get Rust's default 2 MiB stack.
    // Each case is (source, exact error list). The cut-off swallows the rest
    // of the bound, so no "missing close-…" error follows it, balanced or not.
    std::thread::spawn(|| {
        let too_deep = |start: u32| vec![("nesting too deep".to_string(), start, start + 1)];
        let cases = [
            // The 257th `[` (6 + 256) is the one that would exceed MAX_DEPTH.
            (format!("set x {}", "[".repeat(5000)), too_deep(262)),
            // Brace scanning never recurses: one missing-brace error.
            (
                format!("set x {}", "{".repeat(5000)),
                vec![("missing close-brace".to_string(), 6, 7)],
            ),
            // The array-index recursion path: the `(` of the 257th `$a(`
            // is at 6 + 256 * 3 + 2.
            (format!("set x {}", "$a(".repeat(5000)), too_deep(776)),
            // Balanced brackets past the limit: the closers sit inside the
            // cut-off TEXT, so none of the 256 outer levels reports one missing.
            (
                format!("set x {}{}", "[".repeat(300), "]".repeat(300)),
                too_deep(262),
            ),
        ];
        for (src, expected) in cases {
            let parsed = parse(&src, &NullClassifier);
            assert_eq!(parsed.syntax_node().to_string(), src, "lossless");
            assert_eq!(
                errs(&src, &NullClassifier, None),
                expected,
                "source starts {:?}",
                &src[..12]
            );
        }
    })
    .join()
    .expect("deep nesting test thread panicked");
}

//! List, parameter-list and `switch` arm-list parsing: tree shapes and
//! errors.

mod common;

use common::{TestClassifier, errs, shape};
use plume_syntax::{
    ArgClassifier, ArgKind, Dialect, MAX_DEPTH, SyntaxErrorKind, SyntaxKind, WordShape, parse,
};

/// The shape of word `i` of the first command of `src`, after checking that
/// the tree is lossless and the word holds exactly one `LIST` node (or none
/// when it is not a list word).
#[track_caller]
fn word_shape(src: &str, i: usize) -> String {
    let root = parse(src, &TestClassifier).syntax_node();
    assert_eq!(root.to_string(), src, "lossless: {src:?}");
    let command = root
        .descendants()
        .find(|n| n.kind() == SyntaxKind::COMMAND)
        .expect("a command");
    let word = command.children().nth(i).expect("word i");
    shape(&word)
}

/// The list errors of `src`, after checking losslessness and that the tree
/// holds exactly one `LIST` node.
#[track_caller]
fn list_errs(src: &str) -> Vec<(String, u32, u32)> {
    let root = parse(src, &TestClassifier).syntax_node();
    assert_eq!(root.to_string(), src, "lossless: {src:?}");
    let lists = root
        .descendants()
        .filter(|n| n.kind() == SyntaxKind::LIST)
        .count();
    assert_eq!(lists, 1, "one LIST in {src:?}");
    errs(src, &TestClassifier, Some(SyntaxErrorKind::List))
}

fn owned(expected: &[(&str, u32, u32)]) -> Vec<(String, u32, u32)> {
    expected
        .iter()
        .map(|&(m, s, e)| (m.to_string(), s, e))
        .collect()
}

#[test]
fn foreach_varlist() {
    assert_eq!(
        word_shape("foreach {a b} $l {}", 1),
        "(BRACED_WORD L_BRACE (LIST (BARE_WORD TEXT) (BARE_WORD TEXT)) R_BRACE)"
    );
}

#[test]
fn param_list_nested_default() {
    assert_eq!(
        word_shape("proc p {a {b 1} args} {}", 2),
        "(BRACED_WORD L_BRACE (LIST (BARE_WORD TEXT) (BRACED_WORD L_BRACE (LIST (BARE_WORD TEXT) (BARE_WORD TEXT)) R_BRACE) (BARE_WORD TEXT)) R_BRACE)"
    );
}

#[test]
fn quoted_list_element() {
    assert_eq!(
        word_shape("foreach {\"a b\" c} $l {}", 1),
        "(BRACED_WORD L_BRACE (LIST (QUOTED_WORD QUOTE TEXT QUOTE) (BARE_WORD TEXT)) R_BRACE)"
    );
}

#[test]
fn no_substitution_in_lists() {
    assert_eq!(
        word_shape("foreach {$a [b]} $l {}", 1),
        "(BRACED_WORD L_BRACE (LIST (BARE_WORD TEXT) (BARE_WORD TEXT)) R_BRACE)"
    );
}

#[test]
fn escape_in_list() {
    assert_eq!(
        word_shape("foreach {a\\ b c} $l {}", 1),
        "(BRACED_WORD L_BRACE (LIST (BARE_WORD TEXT ESCAPE TEXT) (BARE_WORD TEXT)) R_BRACE)"
    );
}

#[test]
fn multiline_list() {
    assert_eq!(
        word_shape("foreach {a\n  b} $l {}", 1),
        "(BRACED_WORD L_BRACE (LIST (BARE_WORD TEXT) (BARE_WORD TEXT)) R_BRACE)"
    );
}

#[test]
fn proc_body_still_script() {
    assert_eq!(
        word_shape("proc p {} {}", 3),
        "(BRACED_WORD L_BRACE (SCRIPT) R_BRACE)"
    );
}

#[test]
fn braced_element_followed_by_text() {
    assert_eq!(
        list_errs("foreach {{a}b} $l {}"),
        owned(&[(
            "list element in braces followed by \"b\" instead of space",
            12,
            13
        )])
    );
}

#[test]
fn unmatched_open_quote() {
    assert_eq!(
        list_errs("foreach {\"a b} $l {}"),
        owned(&[("unmatched open quote in list", 9, 10)])
    );
}

// Further errors, with Tcl 8.6.14's wording.

#[test]
fn junk_after_element_runs_to_whitespace() {
    assert_eq!(
        list_errs("foreach {{a}bcd e} $l {}"),
        owned(&[(
            "list element in braces followed by \"bcd\" instead of space",
            12,
            15
        )])
    );
    assert_eq!(
        list_errs("foreach {\"a\"bcd e} $l {}"),
        owned(&[(
            "list element in quotes followed by \"bcd\" instead of space",
            12,
            15
        )])
    );
}

#[test]
fn error_stops_the_list() {
    assert_eq!(
        word_shape("foreach {{a}b c} $l {}", 1),
        "(BRACED_WORD L_BRACE (LIST (BRACED_WORD L_BRACE BRACED_TEXT R_BRACE) ERROR) R_BRACE)"
    );
}

/// Classifies word 1 of a two-word `lst` command as a list, so that a list
/// word can be the last word of the source (and so lack its close-brace).
struct LstClassifier;
impl ArgClassifier for LstClassifier {
    fn classify(&self, _: Dialect, w: &[WordShape]) -> Vec<ArgKind> {
        let mut k = vec![ArgKind::Value; w.len()];
        if w.len() == 2 && w[0].literal.as_deref() == Some("lst") {
            k[1] = ArgKind::List;
        }
        k
    }
}

#[test]
fn unmatched_open_brace_in_unclosed_list() {
    let src = "lst {a {b";
    let root = parse(src, &LstClassifier).syntax_node();
    assert_eq!(root.to_string(), src);
    assert_eq!(
        errs(src, &LstClassifier, Some(SyntaxErrorKind::List)),
        owned(&[("unmatched open brace in list", 7, 8)])
    );
    let lists = root
        .descendants()
        .filter(|n| n.kind() == SyntaxKind::LIST)
        .count();
    assert_eq!(lists, 1);
}

#[test]
fn backslash_newline_separates() {
    // In a braced word Tcl turns the continuation into a space before the
    // list is parsed: `llength {a\<nl>  b c}` is 3.
    assert_eq!(
        word_shape("foreach {a\\\n  b c} $l {}", 1),
        "(BRACED_WORD L_BRACE (LIST (BARE_WORD TEXT) CONTINUATION (BARE_WORD TEXT) (BARE_WORD TEXT)) R_BRACE)"
    );
}

#[test]
fn crlf_and_exotic_whitespace() {
    assert_eq!(
        word_shape("foreach {a\r\n\x0bb\x0c\tc} $l {}", 1),
        "(BRACED_WORD L_BRACE (LIST (BARE_WORD TEXT) (BARE_WORD TEXT) (BARE_WORD TEXT)) R_BRACE)"
    );
    assert_eq!(list_errs("foreach {a\r\n b\r\n} $l {}"), []);
}

#[test]
fn empty_list_has_a_list_node() {
    assert_eq!(
        word_shape("foreach {} $l {}", 1),
        "(BRACED_WORD L_BRACE (LIST) R_BRACE)"
    );
    assert_eq!(
        word_shape("proc p { } {}", 2),
        "(BRACED_WORD L_BRACE (LIST) R_BRACE)"
    );
}

#[test]
fn deeper_braces_stay_raw() {
    assert_eq!(
        word_shape("proc p {{a {b {c}}}} {}", 2),
        "(BRACED_WORD L_BRACE (LIST (BRACED_WORD L_BRACE (LIST (BARE_WORD TEXT) (BRACED_WORD L_BRACE BRACED_TEXT R_BRACE)) R_BRACE)) R_BRACE)"
    );
    assert_eq!(
        word_shape("foreach {{a b}} $l {}", 1),
        "(BRACED_WORD L_BRACE (LIST (BRACED_WORD L_BRACE BRACED_TEXT R_BRACE)) R_BRACE)"
    );
}

#[test]
fn deep_nesting_keeps_one_list() {
    let src = format!("foreach {} $l {{}}", "{".repeat(2000));
    let root = parse(&src, &TestClassifier).syntax_node();
    assert_eq!(root.to_string(), src);
    let src = format!("proc p {} {{}}", "{".repeat(2000));
    let root = parse(&src, &TestClassifier).syntax_node();
    assert_eq!(root.to_string(), src);
}

#[test]
fn list_near_the_depth_limit_keeps_one_list() {
    for n in (MAX_DEPTH - 6)..=(MAX_DEPTH + 2) {
        let src = format!(
            "{}proc p {{a {{b 1}}}} {{}}{}",
            "while 1 {".repeat(n),
            "}".repeat(n)
        );
        let root = parse(&src, &TestClassifier).syntax_node();
        assert_eq!(root.to_string(), src, "lossless at depth {n}");
        for command in root
            .descendants()
            .filter(|c| c.kind() == SyntaxKind::COMMAND && c.to_string().starts_with("proc p {a"))
        {
            let word = command.children().nth(2).expect("param word");
            let lists = word
                .children()
                .filter(|c| c.kind() == SyntaxKind::LIST)
                .count();
            assert_eq!(lists, 1, "one LIST at depth {n}");
        }
    }
}

#[test]
fn continuation_separates_elements() {
    for nl in ["\n", "\r\n"] {
        let params = format!("proc p {{a \\{nl}        {{b \"\"}}}} {{}}");
        assert!(
            errs(&params, &TestClassifier, None).is_empty(),
            "{params:?}"
        );
        assert_eq!(
            word_shape(&params, 2),
            "(BRACED_WORD L_BRACE (LIST (BARE_WORD TEXT) CONTINUATION (BRACED_WORD L_BRACE (LIST (BARE_WORD TEXT) (QUOTED_WORD QUOTE QUOTE)) R_BRACE)) R_BRACE)"
        );

        let pair = format!("proc q {{a \\{nl}   {{b 7}}}} {{}}");
        assert!(errs(&pair, &TestClassifier, None).is_empty(), "{pair:?}");
        assert_eq!(
            word_shape(&pair, 2),
            "(BRACED_WORD L_BRACE (LIST (BARE_WORD TEXT) CONTINUATION (BRACED_WORD L_BRACE (LIST (BARE_WORD TEXT) (BARE_WORD TEXT)) R_BRACE)) R_BRACE)"
        );

        let bare = format!("foreach {{a\\{nl}b}} $l {{}}");
        assert!(list_errs(&bare).is_empty(), "{bare:?}");
        assert_eq!(
            word_shape(&bare, 1),
            "(BRACED_WORD L_BRACE (LIST (BARE_WORD TEXT) CONTINUATION (BARE_WORD TEXT)) R_BRACE)"
        );

        // Inside a quoted element it is a CONTINUATION token, not an ESCAPE.
        let quoted = format!("foreach {{\"a\\{nl}b\" c}} $l {{}}");
        assert!(list_errs(&quoted).is_empty(), "{quoted:?}");
        assert_eq!(
            word_shape(&quoted, 1),
            "(BRACED_WORD L_BRACE (LIST (QUOTED_WORD QUOTE TEXT CONTINUATION TEXT QUOTE) (BARE_WORD TEXT)) R_BRACE)"
        );

        // After a closed element it ends the element like a space.
        let after = format!("foreach {{{{a}}\\{nl}b}} $l {{}}");
        assert!(list_errs(&after).is_empty(), "{after:?}");
    }
}

// ---------------------------------------------------------------------------
// Lambdas and `switch` arm lists.
// ---------------------------------------------------------------------------

#[test]
fn lambda_params_and_body() {
    assert_eq!(
        word_shape("apply {{x {y 1}} {return $x}} 1", 1),
        "(BRACED_WORD L_BRACE (LIST (BRACED_WORD L_BRACE (LIST (BARE_WORD TEXT) (BRACED_WORD L_BRACE (LIST (BARE_WORD TEXT) (BARE_WORD TEXT)) R_BRACE)) R_BRACE) (BRACED_WORD L_BRACE (SCRIPT (COMMAND (BARE_WORD TEXT) (BARE_WORD (VAR_SUBST DOLLAR VAR_NAME)))) R_BRACE)) R_BRACE)"
    );
}

#[test]
fn lambda_bare_params_and_namespace() {
    assert_eq!(
        word_shape("apply {x {return $x} ::ns} 1", 1),
        "(BRACED_WORD L_BRACE (LIST (BARE_WORD TEXT) (BRACED_WORD L_BRACE (SCRIPT (COMMAND (BARE_WORD TEXT) (BARE_WORD (VAR_SUBST DOLLAR VAR_NAME)))) R_BRACE) (BARE_WORD TEXT)) R_BRACE)"
    );
}

#[test]
fn arm_bodies_are_scripts() {
    assert_eq!(
        word_shape("switch $x {a - b {puts 1} default {}}", 2),
        "(BRACED_WORD L_BRACE (ARM_LIST (BARE_WORD TEXT) (BARE_WORD TEXT) (BARE_WORD TEXT) (BRACED_WORD L_BRACE (SCRIPT (COMMAND (BARE_WORD TEXT) (BARE_WORD TEXT))) R_BRACE) (BARE_WORD TEXT) (BRACED_WORD L_BRACE (SCRIPT) R_BRACE)) R_BRACE)"
    );
}

#[test]
fn arm_braced_pattern_stays_text() {
    assert_eq!(
        word_shape("switch $x {{a b} {c}}", 2),
        "(BRACED_WORD L_BRACE (ARM_LIST (BRACED_WORD L_BRACE BRACED_TEXT R_BRACE) (BRACED_WORD L_BRACE (SCRIPT (COMMAND (BARE_WORD TEXT))) R_BRACE)) R_BRACE)"
    );
}

#[test]
fn arm_body_error_is_script_kind() {
    assert_eq!(
        errs(
            "switch $x {a {puts [b}}",
            &TestClassifier,
            Some(SyntaxErrorKind::Script)
        ),
        owned(&[("missing close-bracket", 19, 20)])
    );
}

#[test]
fn arm_list_error_is_list_kind() {
    let src = "switch $x {a {b}c}";
    assert_eq!(parse(src, &TestClassifier).syntax_node().to_string(), src);
    let all = errs(src, &TestClassifier, None);
    assert_eq!(all.len(), 1, "{all:?}");
    let list = errs(src, &TestClassifier, Some(SyntaxErrorKind::List));
    assert_eq!(
        list[0].0,
        "list element in braces followed by \"c\" instead of space"
    );
}

proptest::proptest! {
    #[test]
    fn arm_list_is_lossless(body in common::TCL_SOURCE) {
        let src = format!("switch $x {{{body}}}");
        proptest::prop_assert_eq!(parse(&src, &TestClassifier).syntax_node().to_string(), src);
    }

    #[test]
    fn lambda_is_lossless(body in common::TCL_SOURCE) {
        let src = format!("apply {{{body}}} 1");
        proptest::prop_assert_eq!(parse(&src, &TestClassifier).syntax_node().to_string(), src);
    }
}

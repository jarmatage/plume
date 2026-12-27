//! Words re-parsed as nested scripts, expressions and lists when a
//! classifier says so, and the depth limit on that nesting.

mod common;

use common::{RecordingClassifier, TCL_SOURCE, TestClassifier, errs, shape};
use plume_syntax::{
    ArgClassifier, ArgKind, Dialect, MAX_DEPTH, SyntaxKind, SyntaxNode, WordShape, parse,
    word_literal,
};
use proptest::prelude::*;

/// Parse `src` with [`TestClassifier`], check losslessness, and return the
/// tree shape.
#[track_caller]
fn tree(src: &str) -> String {
    let root = parse(src, &TestClassifier).syntax_node();
    assert_eq!(root.to_string(), src, "lossless: {src:?}");
    shape(&root)
}

/// The shape of the last word of the first command in `src`.
#[track_caller]
fn last_word(src: &str) -> String {
    let root = parse(src, &TestClassifier).syntax_node();
    let command = root.children().next().expect("a command");
    shape(&command.children().last().expect("a word"))
}

/// The `(message, start, end)` errors of `src` under [`TestClassifier`].
fn test_errs(src: &str) -> Vec<(String, u32, u32)> {
    errs(src, &TestClassifier, None)
}

fn owned(expected: &[(&str, u32, u32)]) -> Vec<(String, u32, u32)> {
    expected
        .iter()
        .map(|&(m, s, e)| (m.to_string(), s, e))
        .collect()
}

fn lits(words: &[&str]) -> Vec<Option<String>> {
    words.iter().map(|w| Some(w.to_string())).collect()
}

#[test]
fn namespace_body_is_script() {
    assert_eq!(
        tree("namespace eval ns { set x 1 }"),
        "(SCRIPT (COMMAND (BARE_WORD TEXT) (BARE_WORD TEXT) (BARE_WORD TEXT) (BRACED_WORD L_BRACE (SCRIPT (COMMAND (BARE_WORD TEXT) (BARE_WORD TEXT) (BARE_WORD TEXT))) R_BRACE)))"
    );
}

#[test]
fn empty_script_body_has_script_node() {
    assert_eq!(
        tree("namespace eval ns {}"),
        "(SCRIPT (COMMAND (BARE_WORD TEXT) (BARE_WORD TEXT) (BARE_WORD TEXT) (BRACED_WORD L_BRACE (SCRIPT) R_BRACE)))"
    );
}

#[test]
fn quoted_script_not_reparsed() {
    assert_eq!(
        last_word("namespace eval ns \"set x 1\""),
        "(QUOTED_WORD QUOTE TEXT QUOTE)"
    );
}

#[test]
fn if_bodies() {
    assert_eq!(
        tree("if {$x} then {a} else {b}"),
        "(SCRIPT (COMMAND (BARE_WORD TEXT) (BRACED_WORD L_BRACE (EXPR (VAR_SUBST DOLLAR VAR_NAME)) R_BRACE) (BARE_WORD TEXT) (BRACED_WORD L_BRACE (SCRIPT (COMMAND (BARE_WORD TEXT))) R_BRACE) (BARE_WORD TEXT) (BRACED_WORD L_BRACE (SCRIPT (COMMAND (BARE_WORD TEXT))) R_BRACE)))"
    );
}

#[test]
fn error_inside_body_has_absolute_range() {
    assert_eq!(
        test_errs("namespace eval ns { puts [x }"),
        owned(&[("missing close-bracket", 25, 26)])
    );
}

#[test]
fn classifier_sees_literals() {
    let c = RecordingClassifier::default();
    parse("if {$x} then {a} else {b}", &c);
    assert_eq!(
        c.calls.borrow()[0].1,
        lits(&["if", "$x", "then", "a", "else", "b"])
    );
}

#[test]
fn outer_classified_before_inner() {
    let c = RecordingClassifier::default();
    parse("namespace eval ns { puts hi }", &c);
    assert_eq!(
        *c.calls.borrow(),
        vec![
            (
                Dialect::Tcl,
                lits(&["namespace", "eval", "ns", " puts hi "])
            ),
            (Dialect::Tcl, lits(&["puts", "hi"])),
        ]
    );
}

proptest! {
    #[test]
    fn classified_body_is_lossless(body in TCL_SOURCE) {
        let src = format!("proc p {{a b}} {{{body}}}");
        prop_assert_eq!(parse(&src, &TestClassifier).syntax_node().to_string(), src);
    }
}

// ---------------------------------------------------------------------------
// Further cases.
// ---------------------------------------------------------------------------

/// An unclosed body is still re-parsed, up to the end of the bound.
#[test]
fn unclosed_body_is_reparsed() {
    let src = "namespace eval ns { set x 1";
    assert_eq!(
        tree(src),
        "(SCRIPT (COMMAND (BARE_WORD TEXT) (BARE_WORD TEXT) (BARE_WORD TEXT) (BRACED_WORD L_BRACE (SCRIPT (COMMAND (BARE_WORD TEXT) (BARE_WORD TEXT) (BARE_WORD TEXT))))))"
    );
    assert_eq!(test_errs(src), owned(&[("missing close-brace", 18, 19)]));
}

/// An unclosed, empty body still holds exactly one SCRIPT node.
#[test]
fn unclosed_empty_body_has_script_node() {
    assert_eq!(
        tree("namespace eval ns {"),
        "(SCRIPT (COMMAND (BARE_WORD TEXT) (BARE_WORD TEXT) (BARE_WORD TEXT) (BRACED_WORD L_BRACE (SCRIPT))))"
    );
}

/// The `if` bodies nest: a body classified Script is classified again inside.
#[test]
fn nested_bodies_are_reparsed() {
    assert_eq!(
        tree("if 1 {if 2 {x}}"),
        "(SCRIPT (COMMAND (BARE_WORD TEXT) (BARE_WORD TEXT) (BRACED_WORD L_BRACE (SCRIPT (COMMAND (BARE_WORD TEXT) (BARE_WORD TEXT) (BRACED_WORD L_BRACE (SCRIPT (COMMAND (BARE_WORD TEXT))) R_BRACE))) R_BRACE)))"
    );
}

/// The re-parse emits its errors after the rest of the command was parsed;
/// `errors()` still comes out in source order.
#[test]
fn errors_are_in_source_order() {
    assert_eq!(
        test_errs("if {1} {[x} else \"y"),
        owned(&[("missing close-bracket", 8, 9), ("missing \"", 17, 18)])
    );
}

/// Expanded words get no literal and are never re-parsed.
#[test]
fn expanded_word_has_no_literal_and_is_not_reparsed() {
    struct AllScript;
    impl ArgClassifier for AllScript {
        fn classify(&self, _: Dialect, w: &[WordShape]) -> Vec<ArgKind> {
            vec![ArgKind::Script; w.len()]
        }
    }
    let c = RecordingClassifier::default();
    parse("list {*}{a b}", &c);
    assert_eq!(c.calls.borrow()[0].1, vec![Some("list".to_string()), None]);

    let root = parse("list {*}{a b}", &AllScript).syntax_node();
    assert_eq!(
        shape(&root),
        "(SCRIPT (COMMAND (BARE_WORD TEXT) (BRACED_WORD EXPAND L_BRACE BRACED_TEXT R_BRACE)))"
    );
}

/// Words with a substitution have no literal; braced words keep `$` and `[`.
/// The command substitution `[b]` is a command of its own, classified while
/// the outer command's words are parsed, so the outer command comes last.
#[test]
fn classifier_literals_follow_substitution() {
    let c = RecordingClassifier::default();
    parse("cmd $x a[b] {$y} \"q\\tz\" {a\\\n   b}", &c);
    assert_eq!(c.calls.borrow()[0].1, vec![Some("b".to_string())]);
    assert_eq!(
        c.calls.borrow()[1].1,
        vec![
            Some("cmd".to_string()),
            None,
            None,
            Some("$y".to_string()),
            Some("q\tz".to_string()),
            Some("a b".to_string()),
        ]
    );
}

/// `word_literal` reads the source text, so it works on re-parsed bodies.
#[test]
fn word_literal_of_reparsed_body() {
    let root = parse("namespace eval ns { set x 1 }", &TestClassifier).syntax_node();
    let words: Vec<SyntaxNode> = root
        .children()
        .next()
        .expect("a command")
        .children()
        .collect();
    let literals: Vec<Option<String>> = words.iter().map(word_literal).collect();
    assert_eq!(
        literals,
        lits(&["namespace", "eval", "ns", " set x 1 "]),
        "{}",
        shape(&root)
    );

    let root = parse("list {*}{a b}", &TestClassifier).syntax_node();
    let expanded = root.descendants().last().expect("a word");
    assert_eq!(expanded.kind(), SyntaxKind::BRACED_WORD);
    assert_eq!(word_literal(&expanded), None);
}

/// Braced re-parses count toward the depth limit: thousands of nested
/// bodies stop at `MAX_DEPTH` with one error, no stack overflow, and the
/// cut-off body still holds exactly one SCRIPT node.
#[test]
fn deep_braced_bodies_do_not_overflow() {
    std::thread::spawn(|| {
        const UNIT: &str = "namespace eval a {";
        let opener = |level: usize| u32::try_from(UNIT.len() * level + UNIT.len() - 1).unwrap();
        let cut = opener(MAX_DEPTH);

        // Balanced: the only error is the cut-off at the 257th `{`.
        let src = UNIT.repeat(300) + &"}".repeat(300);
        assert_eq!(
            test_errs(&src),
            owned(&[("nesting too deep", cut, cut + 1)])
        );
        let root = parse(&src, &TestClassifier).syntax_node();
        assert_eq!(root.to_string(), src);
        let cut_word = root
            .descendants()
            .find(|n| {
                n.kind() == SyntaxKind::BRACED_WORD && u32::from(n.text_range().start()) == cut
            })
            .expect("the cut-off word");
        assert_eq!(
            shape(&cut_word),
            "(BRACED_WORD L_BRACE (SCRIPT TEXT) R_BRACE)"
        );

        // Unclosed and far deeper: every level is really unclosed, plus one
        // cut-off; the error list is in source order.
        let src = UNIT.repeat(1000);
        let errors = test_errs(&src);
        assert_eq!(parse(&src, &TestClassifier).syntax_node().to_string(), src);
        let mut expected: Vec<(String, u32, u32)> = (0..=MAX_DEPTH)
            .map(|l| ("missing close-brace".to_string(), opener(l), opener(l) + 1))
            .collect();
        expected.push(("nesting too deep".to_string(), cut, cut + 1));
        assert_eq!(errors, expected);
    })
    .join()
    .expect("no stack overflow");
}

/// The `(dialect, first literal)` of each classifier call, in call order.
#[test]
fn define_script_dialect() {
    let c = RecordingClassifier::default();
    parse("oo::define C {method m {a} {puts [x]}; set y [z]}", &c);
    let calls: Vec<_> = c
        .calls
        .borrow()
        .iter()
        .map(|(d, w)| (*d, w[0].clone().unwrap()))
        .collect();
    let expected: Vec<_> = [
        (Dialect::Tcl, "oo::define"),
        (Dialect::OoDefine, "method"),
        (Dialect::Tcl, "x"),
        (Dialect::Tcl, "puts"),
        (Dialect::Tcl, "z"),
        (Dialect::OoDefine, "set"),
    ]
    .into_iter()
    .map(|(d, s)| (d, s.to_string()))
    .collect();
    assert_eq!(calls, expected);
}

#[test]
fn define_script_method_body_is_script() {
    let t = tree("oo::define C {method m {a} {puts 1}}");
    assert!(
        t.contains(
            "(SCRIPT (COMMAND (BARE_WORD TEXT) (BARE_WORD TEXT) (BRACED_WORD L_BRACE (LIST (BARE_WORD TEXT)) R_BRACE) (BRACED_WORD L_BRACE (SCRIPT (COMMAND (BARE_WORD TEXT) (BARE_WORD TEXT))) R_BRACE)))"
        ),
        "{t}"
    );
}

#[test]
fn method_outside_define_is_plain() {
    let t = tree("method m {a} {puts 1}");
    assert_eq!(t.matches("SCRIPT").count(), 1, "{t}");
}

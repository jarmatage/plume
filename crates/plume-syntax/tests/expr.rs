//! Expression parsing: tree shapes, operators and precedence, errors and the
//! depth limit.

mod common;

use common::{TCL_SOURCE, TestClassifier, errs, shape};
use plume_syntax::{MAX_DEPTH, SyntaxElement, SyntaxErrorKind, SyntaxKind, SyntaxNode, parse};
use proptest::prelude::*;

/// Every `EXPR` node in the tree of `src`, after checking losslessness.
#[track_caller]
fn exprs(src: &str) -> Vec<SyntaxNode> {
    let root = parse(src, &TestClassifier).syntax_node();
    assert_eq!(root.to_string(), src, "lossless: {src:?}");
    root.descendants()
        .filter(|n| n.kind() == SyntaxKind::EXPR)
        .collect()
}

/// Parse `expr {src}` with [`TestClassifier`] and return the shape of its
/// single `EXPR` node. The expression must parse without errors.
#[track_caller]
fn expr_shape(src: &str) -> String {
    let full = format!("expr {{{src}}}");
    assert_eq!(
        errs(&full, &TestClassifier, None),
        vec![],
        "errors in {full:?}"
    );
    let nodes = exprs(&full);
    assert_eq!(nodes.len(), 1, "one EXPR in {full:?}");
    shape(&nodes[0])
}

/// The expression errors of the full source `src`, after checking that its
/// tree is lossless and holds exactly one `EXPR`.
#[track_caller]
fn expr_errs(src: &str) -> Vec<(String, u32, u32)> {
    assert_eq!(exprs(src).len(), 1, "one EXPR in {src:?}");
    errs(src, &TestClassifier, Some(SyntaxErrorKind::Expr))
}

fn owned(expected: &[(&str, u32, u32)]) -> Vec<(String, u32, u32)> {
    expected
        .iter()
        .map(|&(m, s, e)| (m.to_string(), s, e))
        .collect()
}

#[test]
fn precedence_mul_over_add() {
    assert_eq!(
        expr_shape("1 + 2 * 3"),
        "(EXPR (BINARY_EXPR NUMBER OP (BINARY_EXPR NUMBER OP NUMBER)))"
    );
}

#[test]
fn left_assoc_sub() {
    assert_eq!(
        expr_shape("1 - 2 - 3"),
        "(EXPR (BINARY_EXPR (BINARY_EXPR NUMBER OP NUMBER) OP NUMBER))"
    );
}

#[test]
fn right_assoc_pow() {
    assert_eq!(
        expr_shape("2 ** 3 ** 2"),
        "(EXPR (BINARY_EXPR NUMBER OP (BINARY_EXPR NUMBER OP NUMBER)))"
    );
}

#[test]
fn unary_var() {
    assert_eq!(
        expr_shape("-$x"),
        "(EXPR (UNARY_EXPR OP (VAR_SUBST DOLLAR VAR_NAME)))"
    );
}

#[test]
fn word_operator_eq() {
    assert_eq!(
        expr_shape("$a eq \"b\""),
        "(EXPR (BINARY_EXPR (VAR_SUBST DOLLAR VAR_NAME) OP (QUOTED_WORD QUOTE TEXT QUOTE)))"
    );
}

#[test]
fn in_braced_list() {
    assert_eq!(
        expr_shape("$x in {a b}"),
        "(EXPR (BINARY_EXPR (VAR_SUBST DOLLAR VAR_NAME) OP (BRACED_WORD L_BRACE BRACED_TEXT R_BRACE)))"
    );
}

#[test]
fn ternary() {
    assert_eq!(
        expr_shape("$c ? 1 : 2"),
        "(EXPR (TERNARY_EXPR (VAR_SUBST DOLLAR VAR_NAME) OP NUMBER OP NUMBER))"
    );
}

#[test]
fn func_call() {
    assert_eq!(
        expr_shape("max($a, [f])"),
        "(EXPR (FUNC_CALL IDENT L_PAREN (VAR_SUBST DOLLAR VAR_NAME) COMMA (CMD_SUBST L_BRACKET (SCRIPT (COMMAND (BARE_WORD TEXT))) R_BRACKET) R_PAREN))"
    );
}

#[test]
fn parens_and_logic() {
    assert_eq!(
        expr_shape("($a || $b) && !$c"),
        "(EXPR (BINARY_EXPR (PAREN_EXPR L_PAREN (BINARY_EXPR (VAR_SUBST DOLLAR VAR_NAME) OP (VAR_SUBST DOLLAR VAR_NAME)) R_PAREN) OP (UNARY_EXPR OP (VAR_SUBST DOLLAR VAR_NAME))))"
    );
}

#[test]
fn comparison_vs_logic() {
    assert_eq!(
        expr_shape("$a == 1 && $b < 2"),
        "(EXPR (BINARY_EXPR (BINARY_EXPR (VAR_SUBST DOLLAR VAR_NAME) OP NUMBER) OP (BINARY_EXPR (VAR_SUBST DOLLAR VAR_NAME) OP NUMBER)))"
    );
}

#[test]
fn number_forms() {
    assert_eq!(
        expr_shape("0x1F + 1.5e3 + 0b101 + .5"),
        "(EXPR (BINARY_EXPR (BINARY_EXPR (BINARY_EXPR NUMBER OP NUMBER) OP NUMBER) OP NUMBER))"
    );
}

#[test]
fn boolean_idents() {
    assert_eq!(
        expr_shape("true && off"),
        "(EXPR (BINARY_EXPR IDENT OP IDENT))"
    );
}

#[test]
fn multiline() {
    assert_eq!(
        expr_shape("$a &&\n    $b"),
        "(EXPR (BINARY_EXPR (VAR_SUBST DOLLAR VAR_NAME) OP (VAR_SUBST DOLLAR VAR_NAME)))"
    );
}

// Error rows: byte ranges, with Tcl 8.6's wording.

#[test]
fn missing_operand() {
    assert_eq!(expr_errs("expr {1 +}"), owned(&[("missing operand", 8, 9)]));
}

#[test]
fn missing_close_paren() {
    assert_eq!(
        expr_errs("expr {(1}"),
        owned(&[("unbalanced open paren", 6, 7)])
    );
}

#[test]
fn extra_tokens() {
    assert_eq!(
        expr_errs("expr {1 2}"),
        owned(&[("missing operator", 8, 9)])
    );
}

#[test]
fn ternary_missing_colon() {
    assert_eq!(
        expr_errs("expr {$c ? 1}"),
        owned(&[("missing operator \":\"", 9, 10)])
    );
}

#[test]
fn bad_char() {
    assert_eq!(
        expr_errs("expr {@}"),
        owned(&[("invalid character \"@\"", 6, 7)])
    );
}

#[test]
fn empty_expression() {
    assert_eq!(expr_errs("expr {}"), owned(&[("empty expression", 5, 7)]));
}

// ---------------------------------------------------------------------------
// Further Tcl 8.6 behaviour (tclsh-checked).
// ---------------------------------------------------------------------------

/// Inputs Tcl 8.6.14 accepts must parse with no errors at all.
#[test]
fn tcl_valid_expressions_have_no_errors() {
    for src in [
        "2eq 2",
        "1in{a}",
        "1 in{a}",
        "\"x\"in{x}",
        "$a eq1",
        "$a ne1",
        "1 eq 1eq 1",
        "0x1Fne 1",
        "\"a\"eq\"a\"",
        "{a}eq{a}",
        "$x ni {b c}",
        "abs (1)",
        "abs\n(1)",
        "rand()",
        "rand( )",
        "max(1 ? 2 : 3, 4)",
        "1 ? 2 ? 3 : 4 : 5",
        "1 ? (2) : 3",
        "- - - 1",
        "1 ++ 2",
        "1 ** - 2",
        "~1",
        "0o17 + 0X1f + 0B1",
        "1. + 1e5 + 1E-5 + 2.5e+3",
        "Inf",
        "${a} + 1",
        "\"$a\" + 1",
        "\"[set a]\"",
        "$a(1) + $b(x y)",
        "[f]",
        "1\x0b+\x0c2\r",
        "\t1 +\r\n 2\r\n",
        "$a &&\\\n    $b",
        "$a &&\\\r\n    $b",
    ] {
        let full = format!("expr {{{src}}}");
        assert_eq!(errs(&full, &TestClassifier, None), vec![], "{full:?}");
        assert_eq!(exprs(&full).len(), 1, "{full:?}");
    }
}

/// Tcl 8.6 rejects these (`invalid bareword "08"`, `invalid character
/// "_"`), but plume accepts any IDENT and does not check numeric validity:
/// false positives on working code are the anti-goal.
#[test]
fn lenient_operands_have_no_errors() {
    for src in ["08", "_x + a_1", "lt", "in"] {
        let full = format!("expr {{{src}}}");
        assert_eq!(errs(&full, &TestClassifier, None), vec![], "{full:?}");
    }
}

#[test]
fn unary_binds_tighter_than_pow() {
    // Tcl 8.6: `-2**2` is 4.
    assert_eq!(
        expr_shape("-2**2"),
        "(EXPR (BINARY_EXPR (UNARY_EXPR OP NUMBER) OP NUMBER))"
    );
}

/// `== != eq ne in ni` share one left-associative level, as in tclsh 8.6.14
/// (`"a" eq "a" == 1`, `2 in {2} eq 1` and `"b" in {b} == 1` are all 1),
/// not the man page's three groups.
#[test]
fn equality_family_is_one_left_assoc_level() {
    assert_eq!(
        expr_shape("$a eq \"x\" == $b"),
        "(EXPR (BINARY_EXPR (BINARY_EXPR (VAR_SUBST DOLLAR VAR_NAME) OP (QUOTED_WORD QUOTE TEXT QUOTE)) OP (VAR_SUBST DOLLAR VAR_NAME)))"
    );
    assert_eq!(
        expr_shape("2 in {2} eq 1"),
        "(EXPR (BINARY_EXPR (BINARY_EXPR NUMBER OP (BRACED_WORD L_BRACE BRACED_TEXT R_BRACE)) OP NUMBER))"
    );
    assert_eq!(
        expr_shape("1 == 1 ni {0} != 0"),
        "(EXPR (BINARY_EXPR (BINARY_EXPR (BINARY_EXPR NUMBER OP NUMBER) OP (BRACED_WORD L_BRACE BRACED_TEXT R_BRACE)) OP NUMBER))"
    );
}

/// `|` < `^` < `&` < equality, in tclsh (`1 | 2 ^ 3 & 4` is 3,
/// `6 & 3 ^ 1 | 8` is 11).
#[test]
fn bitwise_precedence() {
    assert_eq!(
        expr_shape("1 | 2 ^ 3 & 4"),
        "(EXPR (BINARY_EXPR NUMBER OP (BINARY_EXPR NUMBER OP (BINARY_EXPR NUMBER OP NUMBER))))"
    );
    assert_eq!(
        expr_shape("6 & 3 ^ 1 | 8"),
        "(EXPR (BINARY_EXPR (BINARY_EXPR (BINARY_EXPR NUMBER OP NUMBER) OP NUMBER) OP NUMBER))"
    );
    assert_eq!(
        expr_shape("1 & 2 == 2"),
        "(EXPR (BINARY_EXPR NUMBER OP (BINARY_EXPR NUMBER OP NUMBER)))"
    );
}

/// Equality < comparison < shift, in tclsh (`1 < 1 << 1`, `1 << 2 > 3` and
/// `1 == 2 < 3` are all 1).
#[test]
fn comparison_vs_shift_precedence() {
    assert_eq!(
        expr_shape("1 < 1 << 1"),
        "(EXPR (BINARY_EXPR NUMBER OP (BINARY_EXPR NUMBER OP NUMBER)))"
    );
    assert_eq!(
        expr_shape("1 << 2 > 3"),
        "(EXPR (BINARY_EXPR (BINARY_EXPR NUMBER OP NUMBER) OP NUMBER))"
    );
    assert_eq!(
        expr_shape("1 == 2 < 3"),
        "(EXPR (BINARY_EXPR NUMBER OP (BINARY_EXPR NUMBER OP NUMBER)))"
    );
}

#[test]
fn ternary_is_right_assoc_and_lowest() {
    assert_eq!(
        expr_shape("$a || $b ? 1 : $c ? 2 : 3"),
        "(EXPR (TERNARY_EXPR (BINARY_EXPR (VAR_SUBST DOLLAR VAR_NAME) OP (VAR_SUBST DOLLAR VAR_NAME)) OP NUMBER OP (TERNARY_EXPR (VAR_SUBST DOLLAR VAR_NAME) OP NUMBER OP NUMBER)))"
    );
}

#[test]
fn whitespace_and_continuations_are_tokens() {
    use SyntaxKind::*;
    let full = "expr {\t1 +\\\r\n  2\r\n}";
    let tokens: Vec<SyntaxKind> = exprs(full)[0]
        .descendants_with_tokens()
        .filter_map(SyntaxElement::into_token)
        .map(|t| t.kind())
        .collect();
    assert_eq!(
        tokens,
        vec![
            WHITESPACE,
            NUMBER,
            WHITESPACE,
            OP,
            CONTINUATION,
            NUMBER,
            WHITESPACE,
            NEWLINE
        ]
    );
}

#[test]
fn func_call_shapes() {
    assert_eq!(
        expr_shape("rand()"),
        "(EXPR (FUNC_CALL IDENT L_PAREN R_PAREN))"
    );
    assert_eq!(
        expr_shape("pow(2, abs(-1))"),
        "(EXPR (FUNC_CALL IDENT L_PAREN NUMBER COMMA (FUNC_CALL IDENT L_PAREN (UNARY_EXPR OP NUMBER) R_PAREN) R_PAREN))"
    );
}

/// Other errors, each worded as Tcl 8.6.14 words it.
#[test]
fn other_errors_use_tcl_wording() {
    let cases: &[(&str, &str, u32, u32)] = &[
        ("expr {1 )}", "unbalanced close paren", 8, 9),
        ("expr {)}", "unbalanced close paren", 6, 7),
        ("expr {max(1))}", "unbalanced close paren", 12, 13),
        ("expr {()}", "empty subexpression", 6, 8),
        ("expr {(}", "unbalanced open paren", 6, 7),
        ("expr {abs(}", "unbalanced open paren", 9, 10),
        ("expr {abs(1}", "unbalanced open paren", 9, 10),
        ("expr {max(1,)}", "missing function argument", 11, 12),
        ("expr {f(,1)}", "missing function argument", 7, 8),
        ("expr {abs(1,}", "missing function argument", 11, 12),
        ("expr {max(,)}", "missing function argument", 9, 10),
        // Between two commas Tcl says `missing operand`, at the second one.
        ("expr {f(1,,2)}", "missing operand", 10, 11),
        ("expr {max(1,,2)}", "missing operand", 12, 13),
        ("expr {max(1, ,2)}", "missing operand", 13, 14),
        ("expr {(,)}", "missing operand", 7, 8),
        ("expr {1 + * 2}", "missing operand", 8, 9),
        ("expr {* 2}", "missing operand", 6, 7),
        ("expr {-}", "missing operand", 6, 7),
        ("expr {1 ?: 2}", "missing operand", 8, 9),
        ("expr {1 ? 2 :}", "missing operand", 12, 13),
        ("expr {(1 ? 2 )}", "missing operator \":\"", 9, 10),
        ("expr {1 ? 2 , 3}", "missing operator \":\"", 8, 9),
        ("expr {1 ? 2 3}", "missing operator", 12, 13),
        ("expr {max(1 2)}", "missing operator", 12, 13),
        ("expr {abs(1)(2)}", "missing operator", 12, 13),
        (
            "expr {1:2}",
            "unexpected operator \":\" without preceding \"?\"",
            7,
            8,
        ),
        (
            "expr {1 ? 2 : 3 : 4}",
            "unexpected operator \":\" without preceding \"?\"",
            16,
            17,
        ),
        (
            "expr {(1,2)}",
            "unexpected \",\" outside function argument list",
            8,
            9,
        ),
        (
            "expr {1,2}",
            "unexpected \",\" outside function argument list",
            7,
            8,
        ),
        ("expr {$}", "invalid character \"$\"", 6, 7),
        ("expr {1 # c}", "invalid character \"#\"", 8, 9),
        ("expr {é}", "invalid character \"é\"", 6, 8),
        ("expr {1 + \\x}", "invalid character \"\\\"", 10, 11),
        ("expr {1 = 2}", "incomplete operator \"=\"", 8, 9),
        ("expr {1 !== 2}", "incomplete operator \"=\"", 10, 11),
        ("expr { }", "empty expression", 5, 8),
        ("expr {\\\n}", "empty expression", 5, 9),
    ];
    for &(src, message, start, end) in cases {
        assert_eq!(expr_errs(src), owned(&[(message, start, end)]), "{src:?}");
    }
}

/// Only the first expression error is reported; the rest of the interior
/// becomes one `ERROR` token.
#[test]
fn first_error_only_and_rest_is_error_token() {
    let src = "expr {1 2 @ ) (}";
    assert_eq!(expr_errs(src), owned(&[("missing operator", 8, 9)]));
    let node = &exprs(src)[0];
    assert_eq!(shape(node), "(EXPR NUMBER ERROR)");
    let error = node
        .children_with_tokens()
        .filter_map(SyntaxElement::into_token)
        .find(|t| t.kind() == SyntaxKind::ERROR)
        .expect("an ERROR token");
    assert_eq!(error.text(), "2 @ ) (");

    // An error inside a nested node: the ERROR stays inside that node.
    assert_eq!(
        shape(&exprs("expr {(1 + @) * 2}")[0]),
        "(EXPR (PAREN_EXPR L_PAREN (BINARY_EXPR NUMBER OP ERROR)))"
    );
}

/// Unclosed, empty, and cut-off expression words still hold exactly one
/// `EXPR`.
#[test]
fn exactly_one_expr_node() {
    assert_eq!(shape(&exprs("expr {}")[0]), "(EXPR)");
    assert_eq!(shape(&exprs("expr {")[0]), "(EXPR)");
    assert_eq!(
        shape(&exprs("expr {1 +")[0]),
        "(EXPR (BINARY_EXPR NUMBER OP))"
    );
    assert_eq!(
        errs("expr {1 +", &TestClassifier, None),
        owned(&[("missing close-brace", 5, 6), ("missing operand", 8, 9)])
    );
    assert_eq!(
        errs("expr {", &TestClassifier, None),
        owned(&[("missing close-brace", 5, 6), ("empty expression", 5, 6)])
    );
}

/// Script errors inside a command substitution stay `Script`; the
/// expression itself is fine.
#[test]
fn script_errors_in_cmd_subst_stay_script() {
    let src = "expr {[a \"b\"c] + 1}";
    assert_eq!(expr_errs(src), vec![]);
    assert_eq!(
        errs(src, &TestClassifier, Some(SyntaxErrorKind::Script)),
        owned(&[("extra characters after close-quote", 12, 13)])
    );
}

/// An unclosed quote, bracket, `${` or array index inside an expression is
/// a script error, the same as outside one: only mistakes in the
/// expression grammar itself are expression errors. The unclosed
/// substitution or word runs to the end of the interior and is the
/// expression's first error, so an enclosing paren is not also reported
/// (as in Tcl 8.6, which reports `missing )` for `($a(1 + (`).
#[test]
fn unclosed_substitutions_in_expressions_are_script_errors() {
    let cases: [(&str, &[_]); 7] = [
        ("expr {\"abc}", &[("missing \"", 6, 7)]),
        ("expr {($a(1 + (}", &[("missing )", 9, 10)]),
        ("expr {(\"abc}", &[("missing \"", 7, 8)]),
        ("expr {(1 + [f}", &[("missing close-bracket", 11, 12)]),
        (
            "expr {abs(${a",
            &[
                ("missing close-brace", 5, 6),
                ("missing close-brace for variable name", 10, 12),
            ],
        ),
        ("expr {[x}", &[("missing close-bracket", 6, 7)]),
        ("expr {$a(1}", &[("missing )", 8, 9)]),
    ];
    for (src, expected) in cases {
        assert_eq!(expr_errs(src), vec![], "{src}");
        assert_eq!(
            errs(src, &TestClassifier, Some(SyntaxErrorKind::Script)),
            owned(expected),
            "{src}"
        );
    }
}

/// Conditions of `if` and `while`, and an `expr` inside a command
/// substitution inside an expression, are all expressions.
#[test]
fn nested_expressions() {
    assert_eq!(exprs("while {$i < 3} {incr i}").len(), 1);
    assert_eq!(exprs("if {$a} {x} elseif {$b} {y}").len(), 2);
    let src = "expr {[expr {1 + 2}] * 3}";
    assert_eq!(
        shape(&exprs(src)[0]),
        "(EXPR (BINARY_EXPR (CMD_SUBST L_BRACKET (SCRIPT (COMMAND (BARE_WORD TEXT) (BRACED_WORD L_BRACE (EXPR (BINARY_EXPR NUMBER OP NUMBER)) R_BRACE))) R_BRACKET) OP NUMBER))"
    );
    assert_eq!(errs(src, &TestClassifier, None), vec![]);
}

/// Deep expressions never overflow the stack, neither while parsing nor
/// when the tree is dropped (rowan drops trees recursively, so the tree's
/// height must stay bounded too). Parens and function calls are openers;
/// unary operators and operator nodes are parsed iteratively but each counts
/// as one nesting level. The expression's own `{` is level 1.
#[test]
fn deep_expressions_do_not_overflow() {
    std::thread::spawn(|| {
        let n = MAX_DEPTH - 1; // levels left inside the `{`
        // (source, offset and length of the operator that is cut off)
        let cases = [
            (
                format!("expr {{{}1{}}}", "(".repeat(5000), ")".repeat(5000)),
                6 + n,
                1,
            ),
            (
                format!("expr {{{}1{}}}", "abs(".repeat(5000), ")".repeat(5000)),
                6 + 4 * n + 3,
                1,
            ),
            (format!("expr {{{}", "(".repeat(5000)), 6 + n, 1),
            (format!("expr {{{}1}}", "- ".repeat(5000)), 6 + 2 * n, 1),
            (format!("expr {{{}1}}", "!~-+".repeat(5000)), 6 + n, 1),
            (format!("expr {{{}}}", "- ".repeat(5000)), 6 + 2 * n, 1),
            // Left-associative: each `+` wraps the whole chain so far.
            (format!("expr {{1{}}}", " + 2".repeat(5000)), 8 + 4 * n, 1),
            (format!("expr {{1{}}}", " ** 2".repeat(5000)), 8 + 5 * n, 2),
            (
                format!("expr {{1{}}}", " ? 2 : 1".repeat(5000)),
                8 + 8 * n,
                1,
            ),
            (
                format!("expr {{1{}2{}}}", " ? 1".repeat(5000), " : 3".repeat(5000)),
                8 + 4 * n,
                1,
            ),
        ];
        for (src, at, len) in cases {
            let at = u32::try_from(at).unwrap();
            assert_eq!(
                errs(&src, &TestClassifier, Some(SyntaxErrorKind::Expr)),
                owned(&[("nesting too deep", at, at + len)]),
                "{}…",
                &src[..20]
            );
            assert_eq!(exprs(&src).len(), 1);
        }

        // Within the limit there is no error.
        for src in [
            format!("expr {{{}1{}}}", "(".repeat(n), ")".repeat(n)),
            format!("expr {{{}1}}", "-".repeat(n)),
            format!("expr {{1{}}}", " + 2".repeat(n)),
            format!("expr {{1{}}}", " ** 2".repeat(n)),
        ] {
            assert_eq!(errs(&src, &TestClassifier, None), vec![], "{}…", &src[..20]);
        }
    })
    .join()
    .expect("no stack overflow");
}

/// Operator nodes deepen the tree after the fact; a nested expression or
/// script inside the first operand still counts toward the limit.
#[test]
fn operator_chain_counts_nested_operands() {
    std::thread::spawn(|| {
        // `[expr {[expr {… 1 …} + 1 + …] + 1 + …}]`: every level adds a
        // bracket, a brace, and a chain of 100 `+`.
        let chain = " + 1".repeat(100);
        let mut src = "1".to_string();
        for _ in 0..50 {
            src = format!("[expr {{{src}{chain}}}]");
        }
        let src = format!("expr {{{src}}}");
        // Each expression whose first operand already reaches the limit
        // cuts off its own chain at its first `+`.
        let errors = errs(&src, &TestClassifier, None);
        assert_ne!(errors, []);
        assert!(
            errors.iter().all(|e| e.0 == "nesting too deep"),
            "{errors:?}"
        );
        let root = parse(&src, &TestClassifier).syntax_node();
        assert_eq!(root.to_string(), src);
        let height = root
            .descendants()
            .map(|n| n.ancestors().count())
            .max()
            .unwrap_or(0);
        assert!(height <= 4 * MAX_DEPTH, "tree height {height}");
    })
    .join()
    .expect("no stack overflow");
}

/// Expression-heavy source: operators, numbers, words, substitutions,
/// parens, commas, and all whitespace kinds, including CRLF.
const EXPR_SOURCE: &str =
    r#"(?:[ 0-9a-fxeEinq.$()\[\]{}"+\-*/%<>=!~&|^?:,@\\\n\r\t\x0b\x0c]|\*\*|&&|\|\||\r\n){0,200}"#;

proptest! {
    #[test]
    fn expr_heavy_body_is_lossless(body in EXPR_SOURCE) {
        let src = format!("expr {{{body}}}");
        let root = parse(&src, &TestClassifier).syntax_node();
        prop_assert_eq!(root.to_string(), src);
    }

    #[test]
    fn expr_body_is_lossless(body in TCL_SOURCE) {
        for src in [format!("expr {{{body}}}"), format!("while {{{body}}} {{x}}")] {
            let root = parse(&src, &TestClassifier).syntax_node();
            prop_assert_eq!(root.to_string(), src);
        }
    }
}

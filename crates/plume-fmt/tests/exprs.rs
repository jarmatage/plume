//! Formatting of expressions: the spacing between their atoms, their line
//! breaks, and the expressions left verbatim because they failed to parse.

mod common;

use common::{REGISTRY, check_fmt, format};
use plume_fmt::FormatOptions;
use plume_fmt::verify::check;
use proptest::prelude::*;
use proptest::test_runner::TestCaseError;

/// Expression-ish text: operator chars, word operators, numbers with
/// exponents and signs, names, substitutions, and the line breaks.
const EXPR_SOURCE: &str = r#"(?:[ a-z0-9eE.$+\-*/%<>=!&|^~?:(),\[\]{}"\n\t]|\\\n| eq | ne | in | ni |\*\*|&&|\|\||0x){0,40}"#;

#[test]
fn exprs_table() {
    let rows: &[(&str, &str)] = &[
        ("expr {$a+$b*2}", "expr {$a + $b * 2}\n"),
        ("expr { $a }", "expr {$a}\n"),
        ("expr {- $a}", "expr {-$a}\n"),
        ("expr {! ( $a||$b )}", "expr {!($a || $b)}\n"),
        ("expr {max( $a ,$b )}", "expr {max($a, $b)}\n"),
        ("expr {abs (-1)}", "expr {abs(-1)}\n"),
        ("expr {$a?$b:$c}", "expr {$a ? $b : $c}\n"),
        ("expr {$s  eq  \"x\"}", "expr {$s eq \"x\"}\n"),
        ("expr {$a in {a  b}}", "expr {$a in {a  b}}\n"),
        ("expr {1e+5- -1}", "expr {1e+5 - -1}\n"),
        (
            "expr {\"a  b\" eq [foo  x]}",
            "expr {\"a  b\" eq [foo x]}\n",
        ),
        (
            "if {$a &&\n$b} {\nx\n}\n",
            "if {$a &&\n    $b} {\n    x\n}\n",
        ),
        (
            "set x [expr {\n$a +\n  $b\n}]\n",
            "set x [expr {\n    $a +\n    $b\n}]\n",
        ),
        ("expr {$a +\\\n  $b}", "expr {$a + \\\n    $b}\n"),
        ("expr {$a\n\n\n+ $b}", "expr {$a\n    + $b}\n"),
        ("while {$i<3} {incr i}", "while {$i < 3} {incr i}\n"),
        ("expr $a+$b", "expr $a+$b\n"),
        ("expr {1 +  }", "expr {1 +  }\n"),
        // Review Focus 3: only the bad word stays verbatim.
        (
            "if {[expr {1 +}]>0} {\nx\n}\n",
            "if {[expr {1 +}] > 0} {\n    x\n}\n",
        ),
    ];
    for &(input, expected) in rows {
        check_fmt(input, expected);
    }
}

/// Ruling R6: a continuation right after the expression's `{` or right
/// before its `}` keeps its line break.
#[test]
fn expr_continuations_next_to_braces() {
    let rows: &[(&str, &str)] = &[
        (
            "if {\\\n    $a && $b\\\n} {\nx\n}\n",
            "if {\\\n    $a && $b \\\n} {\n    x\n}\n",
        ),
        ("expr {\\\n$a}", "expr {\\\n    $a}\n"),
        ("expr {$a \\\n}", "expr {$a \\\n}\n"),
        (
            "proc p {} {\nif {\\\n$a\\\n} {\nx\n}\n}\n",
            "proc p {} {\n    if {\\\n        $a \\\n    } {\n        x\n    }\n}\n",
        ),
        // A newline among the trivia wins over the continuation.
        ("expr {\\\n\n$a}", "expr {\n    $a}\n"),
        ("expr {$a \\\n\n}", "expr {$a\n}\n"),
    ];
    for &(input, expected) in rows {
        check_fmt(input, expected);
    }
}

/// Places where removing or adding a space could fuse or split atoms.
/// Every one either formats to the same tokens, or is an expression error
/// and so stays verbatim.
#[test]
fn fusion_hazards() {
    let rows: &[(&str, &str)] = &[
        // Two unary minuses: `--` is no operator, so they stay two.
        ("expr {- -1}", "expr {--1}\n"),
        ("expr {! !$a}", "expr {!!$a}\n"),
        // `-$b` after an operand is binary, so it gets its spaces.
        ("expr {$a -$b}", "expr {$a - $b}\n"),
        ("expr {$a<-1}", "expr {$a < -1}\n"),
        ("expr {2**-1}", "expr {2 ** -1}\n"),
        // Word operators always keep a space on each side, also where the
        // source had none (`2eq` is `2` then `eq`; `eq1` is `eq` then `1`).
        ("expr {2eq 2}", "expr {2 eq 2}\n"),
        ("expr {$x eq1}", "expr {$x eq 1}\n"),
        ("expr {$a ne$b}", "expr {$a ne $b}\n"),
        ("expr {\"a\"eq\"b\"}", "expr {\"a\" eq \"b\"}\n"),
        ("expr {1 in (1)}", "expr {1 in (1)}\n"),
        // In operand position a word operator is a function name.
        ("expr {in (1)}", "expr {in(1)}\n"),
        // Not one number: these are errors, so their spaces stay.
        ("expr {1 e5}", "expr {1 e5}\n"),
        ("expr {1e +5}", "expr {1e +5}\n"),
        // An operand before `(` is a missing operator, not an array index.
        ("expr {$a (1)}", "expr {$a (1)}\n"),
    ];
    for &(input, expected) in rows {
        check_fmt(input, expected);
    }
}

/// Parentheses, calls, ternaries and the operand words.
#[test]
fn more_exprs() {
    let rows: &[(&str, &str)] = &[
        ("expr {$a*( $b-1 )}", "expr {$a * ($b - 1)}\n"),
        ("expr {- (1)}", "expr {-(1)}\n"),
        ("expr {f ( )}", "expr {f()}\n"),
        ("expr {$a&&!$b}", "expr {$a && !$b}\n"),
        ("expr {$a?$b:$c?$d:$e}", "expr {$a ? $b : $c ? $d : $e}\n"),
        ("expr {$a(x)+1}", "expr {$a(x) + 1}\n"),
        ("expr {\t$a\t+\t1\t}", "expr {$a + 1}\n"),
        ("expr { {a  b} eq $x }", "expr {{a  b} eq $x}\n"),
        ("expr {\"[ foo  a ]\" eq $x}", "expr {\"[foo a]\" eq $x}\n"),
        ("expr {[expr { 1+1 }]*2}", "expr {[expr {1 + 1}] * 2}\n"),
    ];
    for &(input, expected) in rows {
        check_fmt(input, expected);
    }
}

/// Newlines and continuations: one line break at most between two atoms,
/// indented one level past the line holding the expression's `{`.
#[test]
fn multi_line_exprs() {
    let rows: &[(&str, &str)] = &[
        ("expr {\n$a}", "expr {\n    $a}\n"),
        ("expr {$a\n}", "expr {$a\n}\n"),
        ("expr {\\\n$a\\\n}", "expr {\\\n    $a \\\n}\n"),
        ("expr {$a \\\n\n+ $b}", "expr {$a\n    + $b}\n"),
        (
            "proc p {} {\nif {$a ||\n$b} {\nx\n}\n}\n",
            "proc p {} {\n    if {$a ||\n        $b} {\n        x\n    }\n}\n",
        ),
        (
            "set x [foo [expr {$a +\n$b}]]\n",
            "set x [foo [expr {$a +\n    $b}]]\n",
        ),
        (
            "if {$a &&\n[foo\nx]} {\ny\n}\n",
            "if {$a &&\n    [foo\n        x]} {\n    y\n}\n",
        ),
    ];
    for &(input, expected) in rows {
        check_fmt(input, expected);
    }
}

/// A failed expression keeps its own trivia, but command substitutions and
/// expressions inside it, and the rest of its command, are still formatted.
#[test]
fn failed_exprs() {
    let rows: &[(&str, &str)] = &[
        ("expr {  }", "expr {  }\n"),
        ("expr {(1 +  2}", "expr {(1 +  2}\n"),
        ("expr {1 + * 2}", "expr {1 + * 2}\n"),
        // `empty expression` is reported at the braced word, outside its
        // `EXPR`: it fails that `EXPR`, not the one around the word.
        ("if {[expr {  }]>0} {x}", "if {[expr {  }] > 0} {x}\n"),
        ("expr {[expr { 1+1 }] +}", "expr {[expr {1 + 1}] +}\n"),
        ("expr {[ foo  a ]  +}", "expr {[foo a]  +}\n"),
        (
            "if {$a  +} {\nx\n} else {\ny\n}\n",
            "if {$a  +} {\n    x\n} else {\n    y\n}\n",
        ),
    ];
    for &(input, expected) in rows {
        check_fmt(input, expected);
    }
}

/// Trivia between two tokens of a generated expression.
fn trivia() -> impl Strategy<Value = &'static str> {
    prop::sample::select(vec!["", "", " ", "  ", "\t", "\n", " \n\n ", "\\\n  "])
}

/// A valid expression: operands (including the word operators as names)
/// joined by unary, binary and ternary operators, parentheses and function
/// calls, with arbitrary trivia between its tokens.
fn valid_expr() -> impl Strategy<Value = String> {
    let operand = prop::sample::select(vec![
        "1", "0x1f", "1e+5", ".5", "1.", "08", "$a", "${a b}", "$a(x y)", "$a::b", "\"s  t\"",
        "{a  b}", "[f  x]", "true", "eq", "in",
    ])
    .prop_map(String::from);
    let unary = prop::sample::select(vec!["-", "+", "~", "!"]);
    let binary = prop::sample::select(vec![
        "+", "-", "*", "/", "%", "**", "<<", ">>", "<", ">", "<=", ">=", "==", "!=", "eq", "ne",
        "in", "ni", "&", "^", "|", "&&", "||",
    ]);
    let name = prop::sample::select(vec!["max", "abs", "eq", "in"]);
    operand.prop_recursive(4, 24, 3, move |e| {
        prop_oneof![
            (unary.clone(), trivia(), e.clone()).prop_map(|(o, t, e)| format!("{o}{t}{e}")),
            (e.clone(), trivia(), binary.clone(), trivia(), e.clone())
                .prop_map(|(a, t1, o, t2, b)| format!("{a}{t1}{o}{t2}{b}")),
            (
                e.clone(),
                trivia(),
                trivia(),
                e.clone(),
                trivia(),
                trivia(),
                e.clone()
            )
                .prop_map(|(a, t1, t2, b, t3, t4, c)| format!("{a}{t1}?{t2}{b}{t3}:{t4}{c}")),
            (trivia(), e.clone(), trivia()).prop_map(|(t1, e, t2)| format!("({t1}{e}{t2})")),
            (
                name.clone(),
                trivia(),
                prop::collection::vec((trivia(), e.clone(), trivia()), 0..3)
            )
                .prop_map(|(n, t, args)| {
                    let args: Vec<String> = args
                        .into_iter()
                        .map(|(a, e, b)| format!("{a}{e}{b}"))
                        .collect();
                    format!("{n}{t}({})", args.join(","))
                }),
        ]
    })
}

/// If `text` formats, the output passes [`check`], so no atoms fused or
/// split.
fn check_properties(text: &str) -> Result<(), TestCaseError> {
    if let Ok(out) = format(text, &REGISTRY, FormatOptions::default())
        && let Err(v) = check(text, &out, &REGISTRY, FormatOptions::default())
    {
        return Err(TestCaseError::fail(format!("{text:?}: {v}")));
    }
    Ok(())
}

proptest! {
    /// Arbitrary expression-ish text, and valid expressions with arbitrary
    /// trivia, as an `expr` argument, an `if` condition, and a nested one.
    #[test]
    fn expr_properties(src in prop_oneof![EXPR_SOURCE, valid_expr()]) {
        check_properties(&format!("expr {{{src}}}"))?;
        check_properties(&format!("expr {{\\\n{src} \\\n}}"))?;
        check_properties(&format!("if {{{src}}} {{\nx\n}}\n"))?;
        check_properties(&format!("proc p {{}} {{\nset y [f [expr {{{src}}}]]\n}}\n"))?;
    }
}

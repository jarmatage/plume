//! Shared helpers for the plume-syntax integration tests.
//!
//! Each test binary compiles this module separately and uses only some of
//! the helpers, so unused ones must not trip `dead_code` under `-D warnings`.
#![allow(dead_code)]

use std::cell::RefCell;
use std::fmt::Write;

use plume_syntax::{
    ArgClassifier, ArgKind, Dialect, SyntaxElement, SyntaxErrorKind, SyntaxKind, SyntaxNode,
    WordShape, parse,
};

/// The proptest strategy for arbitrary Tcl-ish source text: up to 300 units,
/// each a single char from the class or one of the multi-char openers `{*}`
/// and `${`. The class covers uppercase (the `\U` and hex `A-F` escape
/// paths), non-ASCII chars, `\v` and `\f`.
pub const TCL_SOURCE: &str =
    r#"(?:[ a-z0-9A-FUxé😀$\\\[\]{}"\;#\n\r\t\x0b\x0c()*:]|\{\*\}|\$\{){0,300}"#;

/// Render a tree in the `shape()` notation: nodes print as
/// `(KIND child child …)`, tokens as their bare `KIND` name, and
/// `WHITESPACE` / `NEWLINE` tokens are omitted.
pub fn shape(node: &SyntaxNode) -> String {
    let mut out = String::new();
    write_node(node, &mut out);
    out
}

fn write_node(node: &SyntaxNode, out: &mut String) {
    out.push('(');
    write!(out, "{:?}", node.kind()).unwrap();
    for child in node.children_with_tokens() {
        match child {
            SyntaxElement::Node(n) => {
                out.push(' ');
                write_node(&n, out);
            }
            SyntaxElement::Token(t) => {
                if matches!(t.kind(), SyntaxKind::WHITESPACE | SyntaxKind::NEWLINE) {
                    continue;
                }
                out.push(' ');
                write!(out, "{:?}", t.kind()).unwrap();
            }
        }
    }
    out.push(')');
}

/// Parse `src` with classifier `c` and return `(message, start, end)` for
/// each syntax error of the given `kind`, or for every error when `kind` is
/// `None`, in the order the parser reported them.
pub fn errs(
    src: &str,
    c: &dyn ArgClassifier,
    kind: Option<SyntaxErrorKind>,
) -> Vec<(String, u32, u32)> {
    parse(src, c)
        .errors()
        .iter()
        .filter(|e| kind.is_none_or(|k| e.kind == k))
        .map(|e| {
            (
                e.message.clone(),
                e.range.start().into(),
                e.range.end().into(),
            )
        })
        .collect()
}

/// A small classifier for tests, covering `proc`, `while`, `expr`,
/// `foreach`, `namespace eval` and `if`.
pub struct TestClassifier;
impl ArgClassifier for TestClassifier {
    fn classify(&self, dialect: Dialect, w: &[WordShape]) -> Vec<ArgKind> {
        use ArgKind::*;
        let lit = |i: usize| w.get(i).and_then(|s| s.literal.as_deref());
        let mut k = vec![Value; w.len()];
        match (lit(0), w.len()) {
            (Some("proc"), 4) => {
                k[2] = ParamList;
                k[3] = Script;
            }
            (Some("oo::define"), 3) => {
                k[2] = OoDefineScript;
            }
            (Some("oo::objdefine"), 3) => {
                k[2] = OoObjDefineScript;
            }
            (Some("method"), 4) if dialect == Dialect::OoDefine => {
                k[2] = ParamList;
                k[3] = Script;
            }
            (Some("apply"), n) if n >= 2 => {
                k[1] = Lambda;
            }
            (Some("switch"), 3) => {
                k[2] = SwitchArms;
            }
            (Some("while"), 3) => {
                k[1] = Expr;
                k[2] = Script;
            }
            (Some("expr"), 2) => {
                k[1] = Expr;
            }
            (Some("foreach"), 4) => {
                k[1] = List;
                k[3] = Script;
            }
            (Some("namespace"), 4) if lit(1) == Some("eval") => {
                k[3] = Script;
            }
            (Some("if"), n) if n >= 3 => {
                let mut i = 1;
                k[i] = Expr;
                i += 1;
                loop {
                    if lit(i) == Some("then") {
                        i += 1;
                    }
                    if i >= n {
                        break;
                    }
                    k[i] = Script;
                    i += 1;
                    match lit(i) {
                        Some("elseif") if i + 1 < n => {
                            k[i + 1] = Expr;
                            i += 2;
                        }
                        Some("else") if i + 1 < n => {
                            k[i + 1] = Script;
                            break;
                        }
                        _ => break,
                    }
                }
            }
            _ => {}
        }
        k
    }
}

/// Records the literals of every command it is asked about, and answers like
/// [`TestClassifier`].
#[derive(Default)]
pub struct RecordingClassifier {
    pub calls: RefCell<Vec<(Dialect, Vec<Option<String>>)>>,
}

impl ArgClassifier for RecordingClassifier {
    fn classify(&self, dialect: Dialect, w: &[WordShape]) -> Vec<ArgKind> {
        self.calls
            .borrow_mut()
            .push((dialect, w.iter().map(|s| s.literal.clone()).collect()));
        TestClassifier.classify(dialect, w)
    }
}

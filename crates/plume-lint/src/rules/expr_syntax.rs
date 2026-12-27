//! `expr-syntax`: malformed braced expressions.

use plume_analysis::Target;
use plume_syntax::{SyntaxElement, SyntaxErrorKind, SyntaxKind, SyntaxNode, SyntaxToken};

use super::expr_nodes::expr_nodes;
use super::literal_args::judged;
use crate::context::Ctx;

const RULE: &str = "expr-syntax";

pub(crate) fn run(cx: &mut Ctx) {
    let parse = &cx.parsed.parse;
    for e in parse.errors() {
        if e.kind == SyntaxErrorKind::Expr {
            cx.report(RULE, e.range, e.message.clone(), None);
        }
    }
    let model = cx.model;
    for (id, command) in model.commands.iter().enumerate() {
        if command.target != Target::Signature {
            continue;
        }
        let bad: Vec<SyntaxToken> = expr_nodes(command)
            .iter()
            .flat_map(SyntaxNode::children_with_tokens)
            .filter_map(SyntaxElement::into_token)
            .filter(|t| t.kind() == SyntaxKind::NUMBER && is_bad_octal(t.text()))
            .collect();
        if bad.is_empty() || !judged(cx, id) {
            continue;
        }
        for number in bad {
            cx.report(
                RULE,
                number.text_range(),
                format!("invalid octal number \"{}\"", number.text()),
                None,
            );
        }
    }
}

/// Whether `number` starts with `0` and has a digit that octal doesn't. Tcl
/// 8.6 takes it for a word, which an expression can't hold; the parser reads
/// it as the number it was meant to be.
fn is_bad_octal(number: &str) -> bool {
    number.starts_with('0')
        && number.bytes().all(|b| b.is_ascii_digit())
        && number.contains(['8', '9'])
}

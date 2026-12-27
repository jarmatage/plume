//! `redundant-expr`: `[expr {…}]` as an operand of an expression, which
//! the expression can hold directly.

use plume_syntax::{SyntaxElement, SyntaxErrorKind, SyntaxKind, SyntaxNode};

use super::expr_nodes::{calls, in_known_command, is_expr_node};
use crate::context::Ctx;
use crate::{Applicability, Edit, Fix};

const RULE: &str = "redundant-expr";

pub(crate) fn run(cx: &mut Ctx) {
    let substs: Vec<SyntaxNode> = cx
        .root
        .descendants()
        .filter(|n| n.kind() == SyntaxKind::CMD_SUBST)
        .filter(|n| n.parent().is_some_and(|p| is_expr_node(p.kind())))
        .collect();
    for subst in substs {
        if !in_known_command(cx, &subst) {
            continue;
        }
        let Some(inner) = only_expr_call(cx, &subst) else {
            continue;
        };
        let fix = fix(cx, &subst, &inner);
        cx.report(
            RULE,
            subst.text_range(),
            "[expr] inside an expression is redundant".to_owned(),
            fix,
        );
    }
}

/// The `COMMAND` of `subst`, when its script is that one call of `expr`
/// with an argument.
fn only_expr_call(cx: &Ctx, subst: &SyntaxNode) -> Option<SyntaxNode> {
    let script = subst.children().find(|n| n.kind() == SyntaxKind::SCRIPT)?;
    let mut commands = script
        .children()
        .filter(|n| n.kind() == SyntaxKind::COMMAND);
    let command = commands.next().filter(|_| commands.next().is_none())?;
    let id = cx.model.command_at(&command)?;
    let call = &cx.model.commands[id];
    (calls(call, "expr") && call.words.len() > 1 && call.shapes.iter().all(|s| !s.expanded))
        .then_some(command)
}

/// Replace `[expr {x}]` with `(x)`, when `expr` has the one braced argument
/// and the script has nothing else (a comment) to lose.
fn fix(cx: &Ctx, subst: &SyntaxNode, command: &SyntaxNode) -> Option<Fix> {
    let call = &cx.model.commands[cx.model.command_at(command)?];
    let [_, word] = call.words.as_slice() else {
        return None;
    };
    if word.kind() != SyntaxKind::BRACED_WORD {
        return None;
    }
    let script = command.parent()?;
    let only_layout = script.children_with_tokens().all(|e| match e {
        SyntaxElement::Node(n) => n == *command,
        SyntaxElement::Token(t) => matches!(t.kind(), SyntaxKind::WHITESPACE | SyntaxKind::NEWLINE),
    });
    let broken = cx
        .parsed
        .parse
        .errors()
        .iter()
        .any(|e| e.kind == SyntaxErrorKind::Expr && word.text_range().contains_range(e.range));
    let text = word.text().to_string();
    let interior = text.strip_prefix('{')?.strip_suffix('}')?;
    // A backslash is read differently inside the outer expression.
    if !only_layout || broken || interior.contains('\\') || interior.trim().is_empty() {
        return None;
    }
    Some(Fix {
        message: "Replace with parentheses".to_owned(),
        applicability: applicability(word),
        edits: vec![Edit {
            range: subst.text_range(),
            replacement: format!("({interior})"),
        }],
    })
}

/// Whether the parentheses give what `[expr]` gave. `expr` reads its result
/// as a number again (`0x10` becomes `16`), which an operator has done
/// already; a variable, a function or a ternary hands its operand on as it
/// was written, and so does `**` with an exponent of 1.
fn applicability(word: &SyntaxNode) -> Applicability {
    let mut node = word.descendants().find(|n| n.kind() == SyntaxKind::EXPR);
    while let Some(expr) = node {
        match expr.kind() {
            SyntaxKind::BINARY_EXPR if is_power(&expr) => break,
            SyntaxKind::BINARY_EXPR | SyntaxKind::UNARY_EXPR => return Applicability::Safe,
            SyntaxKind::EXPR | SyntaxKind::PAREN_EXPR => node = expr.first_child(),
            _ => break,
        }
    }
    Applicability::Unsafe
}

fn is_power(expr: &SyntaxNode) -> bool {
    expr.children_with_tokens()
        .filter_map(SyntaxElement::into_token)
        .any(|t| t.kind() == SyntaxKind::OP && t.text() == "**")
}

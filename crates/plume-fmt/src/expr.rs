//! Expressions: the spacing between their atoms, and their line breaks.
//!
//! An expression's *atoms* are the tokens directly under its expression
//! nodes, plus the operand words inside them (`VAR_SUBST`, `CMD_SUBST`,
//! `QUOTED_WORD`, `BRACED_WORD`), each one atom. The trivia between atoms is
//! regenerated; the atoms are printed by [`script::element`], so they are
//! copied verbatim except for the command substitutions in them.
//!
//! The tree is walked iteratively, so a deep operator chain needs no stack.

use std::collections::HashSet;

use plume_syntax::{
    SyntaxElement, SyntaxError, SyntaxErrorKind, SyntaxKind, SyntaxNode, SyntaxToken, TextRange,
    TextSize, WalkEvent,
};

use crate::printer::Printer;
use crate::script;

/// The `EXPR` nodes under `root` that failed to parse: for each expression
/// error, the innermost `EXPR` covering its start.
///
/// The exception is an `empty expression` error, which starts at the `{` of
/// its braced word, just outside the `EXPR`: it fails the `EXPR` after that
/// `{`, not one around the braced word.
pub(crate) fn failed(root: &SyntaxNode, errors: &[SyntaxError]) -> HashSet<SyntaxNode> {
    errors
        .iter()
        .filter(|e| e.kind == SyntaxErrorKind::Expr)
        .filter_map(|e| {
            let token = token_after(root, e.range.start())?;
            if token.kind() == SyntaxKind::L_BRACE
                && let Some(SyntaxElement::Node(node)) = token.next_sibling_or_token()
                && node.kind() == SyntaxKind::EXPR
            {
                return Some(node);
            }
            token
                .parent_ancestors()
                .find(|n| n.kind() == SyntaxKind::EXPR)
        })
        .collect()
}

/// The token that starts at `offset` or has it inside; the last one at the end.
/// Not by `token_at_offset`, which looks at every child of the root.
fn token_after(root: &SyntaxNode, offset: TextSize) -> Option<SyntaxToken> {
    let one = TextSize::from(1);
    let last = root.text_range().end().checked_sub(one)?;
    root.covering_element(TextRange::at(offset.min(last), one))
        .into_token()
}

/// What an atom is, for the spacing around it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Atom {
    /// The operator of a binary or ternary expression.
    Infix,
    /// The operator of a unary expression.
    Prefix,
    LParen,
    RParen,
    Comma,
    /// A number, an identifier or an operand word.
    Operand,
}

/// The strongest line break in the trivia between two atoms.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Break {
    /// None: only spaces, or no trivia at all.
    None,
    Continuation,
    Newline,
}

/// Print the expression `expr`, whose braced word's `{` was printed at
/// `opener_level`, up to (not including) the `}`.
///
/// Between two atoms, a source newline gives a newline and a continuation
/// gives ` \` and a newline, either one indented at `opener_level + 1`;
/// otherwise the spacing follows [`spaced`]. Before the first atom there is
/// nothing, or a newline at `opener_level + 1` if the source had one, or
/// else `\` and that newline if it had a continuation. After the last atom
/// there is nothing, or a newline at `opener_level` if the source had one,
/// or else ` \` and that newline if it had a continuation (Ruling R6).
///
/// A failed expression (see [`failed`]) keeps its own trivia verbatim; the
/// command substitutions in it are still formatted.
pub(crate) fn expr(p: &mut Printer, expr: &SyntaxNode, opener_level: usize) {
    let verbatim = p.is_failed(expr);
    let inner = opener_level + 1;
    let mut prev = None;
    let mut gap = Break::None;
    let mut walk = expr.preorder_with_tokens();
    while let Some(event) = walk.next() {
        let WalkEvent::Enter(element) = event else {
            continue;
        };
        let atom = match &element {
            SyntaxElement::Token(token) => match token.kind() {
                SyntaxKind::WHITESPACE | SyntaxKind::NEWLINE | SyntaxKind::CONTINUATION => {
                    if verbatim {
                        p.text(token.text());
                    } else {
                        gap = gap.max(match token.kind() {
                            SyntaxKind::NEWLINE => Break::Newline,
                            SyntaxKind::CONTINUATION => Break::Continuation,
                            _ => Break::None,
                        });
                    }
                    continue;
                }
                SyntaxKind::OP => match token.parent().map(|n| n.kind()) {
                    Some(SyntaxKind::BINARY_EXPR | SyntaxKind::TERNARY_EXPR) => Atom::Infix,
                    Some(SyntaxKind::UNARY_EXPR) => Atom::Prefix,
                    _ => Atom::Operand,
                },
                SyntaxKind::L_PAREN => Atom::LParen,
                SyntaxKind::R_PAREN => Atom::RParen,
                SyntaxKind::COMMA => Atom::Comma,
                _ => Atom::Operand,
            },
            SyntaxElement::Node(node) => {
                if is_expression_node(node.kind()) {
                    continue;
                }
                walk.skip_subtree();
                Atom::Operand
            }
        };
        if !verbatim {
            match (prev, gap) {
                (_, Break::Newline) => p.newline(inner),
                (None, Break::Continuation) => {
                    p.text("\\");
                    p.newline(inner);
                }
                (Some(_), Break::Continuation) => {
                    p.text(" \\");
                    p.newline(inner);
                }
                (Some(prev), _) if spaced(prev, atom) => p.text(" "),
                _ => {}
            }
        }
        script::element(p, &element);
        prev = Some(atom);
        gap = Break::None;
    }
    if !verbatim {
        match gap {
            Break::None => {}
            Break::Continuation => {
                p.text(" \\");
                p.newline(opener_level);
            }
            Break::Newline => p.newline(opener_level),
        }
    }
}

/// Whether one space goes between the atoms `prev` and `next` on one line:
/// on each side of an infix operator and after `,`, but not after `(`,
/// before `)` or `,`, after a prefix operator, or anywhere else.
fn spaced(prev: Atom, next: Atom) -> bool {
    match (prev, next) {
        (Atom::LParen, _) | (_, Atom::RParen | Atom::Comma) => false,
        (Atom::Infix | Atom::Comma, _) | (_, Atom::Infix) => true,
        _ => false,
    }
}

/// Whether a node of kind `kind` is an expression node, whose children are
/// atoms and trivia rather than one operand.
fn is_expression_node(kind: SyntaxKind) -> bool {
    matches!(
        kind,
        SyntaxKind::EXPR
            | SyntaxKind::BINARY_EXPR
            | SyntaxKind::UNARY_EXPR
            | SyntaxKind::TERNARY_EXPR
            | SyntaxKind::PAREN_EXPR
            | SyntaxKind::FUNC_CALL
    )
}

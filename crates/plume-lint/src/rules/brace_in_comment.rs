//! `brace-in-comment`: a comment in a braced body with unbalanced braces.
//! Tcl matches the braces of the body before it knows what is a comment, so
//! they still count.
//!
//! A block of consecutive comment lines whose braces balance together
//! (commented-out code) leaves the body's brace matching as it looks, so
//! only the comments of an unbalanced block are reported.

use plume_syntax::{SyntaxElement, SyntaxKind, SyntaxNode, SyntaxToken};

use crate::context::Ctx;

const RULE: &str = "brace-in-comment";

pub(crate) fn run(cx: &mut Ctx) {
    let bodies: Vec<SyntaxNode> = cx
        .root
        .descendants()
        .filter(|n| {
            n.kind() == SyntaxKind::SCRIPT
                && n.parent()
                    .is_some_and(|w| w.kind() == SyntaxKind::BRACED_WORD)
        })
        .collect();
    for body in bodies {
        for block in comment_blocks(&body) {
            if block.iter().map(|c| balance(c.text())).sum::<i64>() == 0 {
                continue;
            }
            for comment in block.iter().filter(|c| balance(c.text()) != 0) {
                cx.report(
                    RULE,
                    comment.text_range(),
                    "comment has an unbalanced brace, which Tcl still counts when matching braces"
                        .into(),
                    None,
                );
            }
        }
    }
}

/// The runs of comments of a script that only whitespace separates.
fn comment_blocks(script: &SyntaxNode) -> Vec<Vec<SyntaxToken>> {
    let mut blocks: Vec<Vec<SyntaxToken>> = Vec::new();
    let mut current: Vec<SyntaxToken> = Vec::new();
    for child in script.children_with_tokens() {
        match child {
            SyntaxElement::Token(t) if t.kind() == SyntaxKind::COMMENT => current.push(t),
            SyntaxElement::Token(t)
                if matches!(t.kind(), SyntaxKind::WHITESPACE | SyntaxKind::NEWLINE) => {}
            _ => {
                if !current.is_empty() {
                    blocks.push(std::mem::take(&mut current));
                }
            }
        }
    }
    if !current.is_empty() {
        blocks.push(current);
    }
    blocks
}

/// Unescaped `{` minus unescaped `}` in `text`.
fn balance(text: &str) -> i64 {
    let mut depth = 0;
    let mut escaped = false;
    for c in text.chars() {
        match c {
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            '{' => depth += 1,
            '}' => depth -= 1,
            _ => {}
        }
    }
    depth
}

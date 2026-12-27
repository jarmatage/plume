//! `trailing-whitespace`: spaces and tabs at the end of a line, where they
//! are layout (between words, commands and expression operands, or at the
//! end of a comment) rather than part of a value.

use plume_syntax::{SyntaxElement, SyntaxKind, SyntaxToken, TextRange, TextSize};

use crate::context::Ctx;
use crate::{Applicability, Edit, Fix};

const RULE: &str = "trailing-whitespace";

pub(crate) fn run(cx: &mut Ctx) {
    let tokens: Vec<SyntaxToken> = cx
        .root
        .descendants_with_tokens()
        .filter_map(SyntaxElement::into_token)
        .collect();
    for token in &tokens {
        match token.kind() {
            SyntaxKind::WHITESPACE if is_layout(token) && !after_escaped_space(token) => {
                whitespace(cx, token);
            }
            SyntaxKind::COMMENT if ends_line(token) => comment(cx, token),
            SyntaxKind::ESCAPE if escaped_space_ends_line(token) => escape(cx, token),
            _ => {}
        }
    }
}

/// Whitespace the tree owns as layout: between the commands of a script,
/// the words of a command, or the parts of an expression.
fn is_layout(token: &SyntaxToken) -> bool {
    token.parent().is_some_and(|p| {
        matches!(
            p.kind(),
            SyntaxKind::SCRIPT
                | SyntaxKind::COMMAND
                | SyntaxKind::EXPR
                | SyntaxKind::BINARY_EXPR
                | SyntaxKind::UNARY_EXPR
                | SyntaxKind::TERNARY_EXPR
                | SyntaxKind::PAREN_EXPR
                | SyntaxKind::FUNC_CALL
        )
    })
}

/// Whether a line break or the end of the text comes right after `token`.
fn ends_line(token: &SyntaxToken) -> bool {
    token
        .next_token()
        .is_none_or(|next| next.text().starts_with('\n'))
}

/// The length of the run of spaces and tabs at the end of `text`.
fn trailing_blank(text: &str) -> usize {
    text.len() - text.trim_end_matches([' ', '\t']).len()
}

fn whitespace(cx: &mut Ctx, token: &SyntaxToken) {
    let text = token.text();
    let start = token.text_range().start();
    let mut offset = 0;
    let mut lines = text.split('\n').peekable();
    while let Some(line) = lines.next() {
        let end = offset + line.len();
        let last = lines.peek().is_none();
        if !last || ends_line(token) {
            report(cx, start, end - trailing_blank(line), end, true);
        }
        offset = end + 1;
    }
}

fn comment(cx: &mut Ctx, token: &SyntaxToken) {
    let text = token.text();
    let blank = trailing_blank(text);
    let kept = &text[..text.len() - blank];
    // Removing whitespace after a backslash would make the comment run on
    // into the next line.
    let backslashes = kept.len() - kept.trim_end_matches('\\').len();
    let start = token.text_range().start();
    report(
        cx,
        start,
        kept.len(),
        text.len(),
        backslashes.is_multiple_of(2),
    );
}

/// `\ ` (or `\` and a tab) at the very end of a command word, followed by
/// nothing but blanks up to the line break.
fn escaped_space_ends_line(token: &SyntaxToken) -> bool {
    let in_word = token.parent().is_some_and(|word| {
        word.kind() == SyntaxKind::BARE_WORD
            && word
                .parent()
                .is_some_and(|c| c.kind() == SyntaxKind::COMMAND)
            && word.last_token().as_ref() == Some(token)
    });
    if !in_word || !matches!(token.text(), "\\ " | "\\\t") {
        return false;
    }
    match token.next_token() {
        Some(next) if next.kind() == SyntaxKind::WHITESPACE => {
            !next.text().contains('\n') && ends_line(&next)
        }
        _ => ends_line(token),
    }
}

/// Whether `token` is the blanks after an escaped space at a line's end,
/// which the escaped-space finding already covers.
fn after_escaped_space(token: &SyntaxToken) -> bool {
    token
        .prev_token()
        .is_some_and(|prev| prev.kind() == SyntaxKind::ESCAPE && escaped_space_ends_line(&prev))
}

fn escape(cx: &mut Ctx, token: &SyntaxToken) {
    cx.report(
        RULE,
        token.text_range(),
        "\"\\ \" at the end of a line is an escaped space, not a line continuation".into(),
        None,
    );
}

/// Report `start + from .. start + to` when it isn't empty.
fn report(cx: &mut Ctx, start: TextSize, from: usize, to: usize, fixable: bool) {
    if from == to {
        return;
    }
    let range = TextRange::new(start + offset(from), start + offset(to));
    let fix = fixable.then(|| Fix {
        message: "Remove trailing whitespace".into(),
        applicability: Applicability::Safe,
        edits: vec![Edit {
            range,
            replacement: String::new(),
        }],
    });
    cx.report(RULE, range, "trailing whitespace".into(), fix);
}

fn offset(n: usize) -> TextSize {
    TextSize::from(u32::try_from(n).unwrap_or(u32::MAX))
}

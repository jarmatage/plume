//! `string-compare-op`: `==` and `!=` against a string literal. They
//! compare as numbers whenever both sides look like numbers, which is a
//! surprise for strings; `eq` and `ne` always compare strings.

use plume_syntax::{SyntaxElement, SyntaxKind, SyntaxNode, SyntaxToken, word_literal};

use super::expr_nodes::in_known_command;
use crate::context::Ctx;

const RULE: &str = "string-compare-op";

pub(crate) fn run(cx: &mut Ctx) {
    let ops: Vec<SyntaxToken> = cx
        .root
        .descendants_with_tokens()
        .filter_map(SyntaxElement::into_token)
        .filter(|t| t.kind() == SyntaxKind::OP && matches!(t.text(), "==" | "!="))
        .collect();
    for op in ops {
        let Some(parent) = op.parent().filter(|p| p.kind() == SyntaxKind::BINARY_EXPR) else {
            continue;
        };
        let operands = [
            neighbor(op.prev_sibling_or_token(), Direction::Back),
            neighbor(op.next_sibling_or_token(), Direction::Forward),
        ];
        if !operands.iter().flatten().any(is_string_literal) || !in_known_command(cx, &parent) {
            continue;
        }
        let (written, better) = if op.text() == "==" {
            ("==", "eq")
        } else {
            ("!=", "ne")
        };
        cx.report(
            RULE,
            op.text_range(),
            format!("\"{written}\" compares as numbers when it can; use \"{better}\" for strings"),
            None,
        );
    }
}

#[derive(Clone, Copy)]
enum Direction {
    Back,
    Forward,
}

/// The first element from `start` on, in `direction`, that isn't layout, if
/// it is a node.
fn neighbor(start: Option<SyntaxElement>, direction: Direction) -> Option<SyntaxNode> {
    let mut current = start;
    while let Some(element) = current {
        if !matches!(
            element.kind(),
            SyntaxKind::WHITESPACE | SyntaxKind::NEWLINE | SyntaxKind::CONTINUATION
        ) {
            return element.into_node();
        }
        current = match direction {
            Direction::Back => element.prev_sibling_or_token(),
            Direction::Forward => element.next_sibling_or_token(),
        };
    }
    None
}

/// A quoted or braced operand with no substitutions whose text can't be a
/// number, so `==` compares it as a string.
fn is_string_literal(operand: &SyntaxNode) -> bool {
    matches!(
        operand.kind(),
        SyntaxKind::QUOTED_WORD | SyntaxKind::BRACED_WORD
    ) && word_literal(operand).is_some_and(|text| !text.contains('\\') && !is_number(&text))
}

/// Whether Tcl's `==` could read `text` as a number (checked against
/// tclsh 8.6.14): optional sign and surrounding whitespace around a decimal
/// integer or float (leading zeros included), a `0x`, `0o` or `0b` integer,
/// `Inf`, `Infinity`, or `NaN` in any case, the last also with a payload of at
/// most 13 hexadecimal digits (`nan(7ff)`, tclsh 8.6.17). Where unsure, it says yes.
fn is_number(text: &str) -> bool {
    let trimmed = text.trim_matches([' ', '\t', '\n', '\x0b', '\x0c', '\r']);
    let unsigned = trimmed.strip_prefix(['+', '-']).unwrap_or(trimmed);
    let lower = unsigned.to_ascii_lowercase();
    if matches!(lower.as_str(), "inf" | "infinity" | "nan") {
        return true;
    }
    if let Some(payload) = lower.strip_prefix("nan(").and_then(|t| t.strip_suffix(')')) {
        let space = |c: char| c.is_ascii_whitespace() || c == '\x0b';
        let digits = payload.chars().filter(|&c| !space(c)).count();
        return payload.chars().all(|c| space(c) || c.is_ascii_hexdigit())
            && (1..=13).contains(&digits);
    }
    for (prefix, radix) in [("0x", 16), ("0o", 8), ("0b", 2)] {
        if let Some(digits) = lower.strip_prefix(prefix) {
            return !digits.is_empty() && digits.chars().all(|c| c.is_digit(radix));
        }
    }
    is_decimal(&lower)
}

/// `digits[.digits][e[+-]digits]` with at least one digit before the `e`.
fn is_decimal(text: &str) -> bool {
    let (mantissa, exponent) = match text.split_once('e') {
        Some((m, e)) => (m, Some(e)),
        None => (text, None),
    };
    let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let digits = |s: &str| s.chars().all(|c| c.is_ascii_digit());
    let mantissa_ok =
        digits(whole) && digits(fraction) && (!whole.is_empty() || !fraction.is_empty());
    let exponent_ok = exponent.is_none_or(|e| {
        let e = e.strip_prefix(['+', '-']).unwrap_or(e);
        !e.is_empty() && digits(e)
    });
    mantissa_ok && exponent_ok
}

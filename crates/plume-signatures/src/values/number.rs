//! How Tcl 8.6 reads an integer, an index and a boolean.

use crate::handlers::literal_bool;

const SPACE: [char; 6] = [' ', '\t', '\n', '\x0b', '\x0c', '\r'];

/// Whether `text`, without white space around it, is an integer: an optional
/// sign and digits in the base that `0x`, `0o`, `0b` or a leading zero gives.
fn is_bare_integer(text: &str) -> bool {
    let digits = text.strip_prefix(['+', '-']).unwrap_or(text);
    let (radix, digits) = match digits.as_bytes() {
        [b'0', b'x' | b'X', ..] => (16, &digits[2..]),
        [b'0', b'o' | b'O', ..] => (8, &digits[2..]),
        [b'0', b'b' | b'B', ..] => (2, &digits[2..]),
        [b'0', _, ..] => (8, &digits[1..]),
        _ => (10, digits),
    };
    !digits.is_empty() && digits.chars().all(|c| c.is_digit(radix))
}

/// Whether Tcl reads `text` as an integer, of any size.
pub(crate) fn is_integer(text: &str) -> bool {
    is_bare_integer(text.trim_matches(SPACE))
}

pub(super) fn integer_error(text: &str) -> Option<String> {
    (!is_integer(text)).then(|| format!("expected integer but got \"{text}\""))
}

/// Whether the literal `text` can't be a number of any kind: it starts with a letter, and
/// not as an infinity or a NaN does.
#[must_use]
pub fn is_word(text: &str) -> bool {
    let text = text.trim_matches(SPACE).to_ascii_lowercase();
    text.starts_with(|c: char| c.is_ascii_alphabetic())
        && !text.starts_with("inf")
        && !text.starts_with("nan")
}

pub(super) fn boolean_error(text: &str) -> Option<String> {
    let number = text.trim_matches(SPACE).trim_start_matches(['+', '-']);
    let special = ["inf", "nan"]
        .iter()
        .any(|p| number.get(..3).is_some_and(|n| n.eq_ignore_ascii_case(p)));
    (literal_bool(Some(text)).is_none() && !special)
        .then(|| format!("expected boolean value but got \"{text}\""))
}

/// Whether Tcl reads `text` as an index: an integer, `end` or a prefix of
/// it, `end` and an offset, or two integers with a `+` or `-` between them.
/// White space may be around a number and nowhere else.
fn is_index(text: &str) -> bool {
    if is_integer(text) || (!text.is_empty() && "end".starts_with(text)) {
        return true;
    }
    if let Some(offset) = text.strip_prefix("end") {
        return offset.strip_prefix(['+', '-']).is_some_and(is_offset);
    }
    let text = text.trim_start_matches(SPACE);
    // The first operator that isn't the sign of the first number.
    text.char_indices()
        .skip(1)
        .find(|(_, c)| matches!(c, '+' | '-'))
        .is_some_and(|(at, _)| is_bare_integer(&text[..at]) && is_offset(&text[at + 1..]))
}

/// Whether `text` is an integer right after an operator.
fn is_offset(text: &str) -> bool {
    !text.starts_with(SPACE) && is_integer(text)
}

pub(super) fn index_error(text: &str) -> Option<String> {
    (!is_index(text)).then(|| {
        let octal = if looks_octal(text) {
            " (looks like invalid octal number)"
        } else {
            ""
        };
        format!("bad index \"{text}\": must be integer?[+-]integer? or end?[+-]integer?{octal}")
    })
}

/// Whether Tcl takes a word it rejected for a bad octal number: `08`.
fn looks_octal(text: &str) -> bool {
    let number = text
        .strip_prefix("end-")
        .unwrap_or(text)
        .trim_matches(SPACE);
    let digits = number.strip_prefix(['+', '-']).unwrap_or(number);
    digits.strip_prefix('0').is_some_and(|rest| {
        rest.strip_prefix(['o', 'O'])
            .unwrap_or(rest)
            .bytes()
            .all(|b| b.is_ascii_digit())
    })
}

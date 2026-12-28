//! Literal word values: what a word stands for when it involves no variable
//! or command substitution, as the classifier and later passes see it.

use crate::scan::{backslash, matching_brace, var_follows};
use crate::syntax_kind::{SyntaxKind, SyntaxNode};
use crate::words::source_text;

/// Apply Tcl backslash substitution to `s`: every backslash sequence becomes
/// the char it stands for, and a backslash-newline plus the spaces and tabs
/// after it becomes one space. `$` and `[` are left alone.
#[must_use]
pub fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while let Some(c) = s[i..].chars().next() {
        if c == '\\' {
            let b = backslash(&s[i..]);
            out.push(b.value);
            i += b.len;
        } else {
            out.push(c);
            i += c.len_utf8();
        }
    }
    out
}

/// The literal value of a word, given its full source text `raw` without
/// any `{*}` prefix.
///
/// - A braced word stands for its interior, with every backslash-newline
///   plus the spaces and tabs after it replaced by one space. Nothing else
///   is substituted. An unclosed brace runs to the end of `raw`.
/// - A quoted or bare word has no literal (`None`) when it contains an
///   unescaped `$` that starts a variable substitution, or an unescaped `[`.
///   Otherwise it stands for its backslash-substituted text, without the
///   quotes.
#[must_use]
pub fn raw_word_literal(raw: &str) -> Option<String> {
    if let Some(body) = raw.strip_prefix('{') {
        return Some(braced_literal(
            &body[..matching_brace(body).unwrap_or(body.len())],
        ));
    }
    let (quoted, body) = match raw.strip_prefix('"') {
        Some(body) => (true, body),
        None => (false, raw),
    };
    if !body.contains(['\\', '$', '[', '"']) {
        return Some(body.to_owned());
    }
    let mut out = String::with_capacity(body.len());
    let mut i = 0;
    while let Some(c) = body[i..].chars().next() {
        match c {
            '\\' => {
                let b = backslash(&body[i..]);
                out.push(b.value);
                i += b.len;
                continue;
            }
            '$' if var_follows(&body[i + 1..]) => return None,
            '[' => return None,
            '"' if quoted => break,
            _ => out.push(c),
        }
        i += c.len_utf8();
    }
    Some(out)
}

/// The literal value of a braced word with this `interior`.
pub(crate) fn braced_literal(interior: &str) -> String {
    let mut out = String::with_capacity(interior.len());
    let mut rest = interior;
    while let Some(at) = rest.find('\\') {
        let (before, sequence) = rest.split_at(at);
        out.push_str(before);
        let b = backslash(sequence);
        if b.continuation {
            out.push(' ');
        } else {
            out.push_str(&sequence[..b.len]);
        }
        rest = &sequence[b.len..];
    }
    out.push_str(rest);
    out
}

/// Whether `c` separates the elements of a Tcl list: space, tab, newline,
/// carriage return, vertical tab or form feed.
fn is_list_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0b' | '\x0c')
}

/// Split `text` as a Tcl list, the way `llength` and `lindex` see it.
///
/// Elements are separated by Tcl whitespace. A braced element is its
/// interior verbatim (backslash sequences, including backslash-newline, are
/// not substituted). A quoted element and a bare element are
/// backslash-substituted, so a backslash-newline in either becomes one
/// space. A brace or quote only opens an element at its start.
///
/// `None` for a malformed list: an unclosed brace or quote, or any char but
/// whitespace right after a closing brace or quote.
#[must_use]
pub fn split_list(text: &str) -> Option<Vec<String>> {
    read_list(text).ok()
}

/// Why a text isn't a Tcl list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ListError {
    /// A `{` that is never closed.
    OpenBrace,
    /// A `"` that is never closed.
    OpenQuote,
    /// Text right after a closing brace: at most 20 bytes of it, up to the
    /// next whitespace.
    AfterBrace(String),
    /// Text right after a closing quote.
    AfterQuote(String),
}

/// [`split_list`], with what is wrong with a malformed list.
///
/// # Errors
///
/// The first element that isn't well formed.
pub fn read_list(text: &str) -> Result<Vec<String>, ListError> {
    let mut elements = Vec::new();
    let mut i = 0;
    loop {
        i += text[i..]
            .find(|c| !is_list_space(c))
            .unwrap_or(text.len() - i);
        let rest = &text[i..];
        let Some(first) = rest.chars().next() else {
            return Ok(elements);
        };
        let (element, len) = match first {
            '{' => {
                let body = &rest[1..];
                let end = matching_brace(body).ok_or(ListError::OpenBrace)?;
                (body[..end].to_string(), end + 2)
            }
            '"' => {
                let body = &rest[1..];
                let mut j = 0;
                let end = loop {
                    match body[j..].chars().next().ok_or(ListError::OpenQuote)? {
                        '"' => break j,
                        '\\' => j += backslash(&body[j..]).len,
                        c => j += c.len_utf8(),
                    }
                };
                (unescape(&body[..end]), end + 2)
            }
            _ => {
                let mut j = 0;
                while let Some(c) = rest[j..].chars().next() {
                    if is_list_space(c) {
                        break;
                    }
                    j += if c == '\\' {
                        backslash(&rest[j..]).len
                    } else {
                        c.len_utf8()
                    };
                }
                (unescape(&rest[..j]), j)
            }
        };
        let after = &text[i + len..];
        if after.starts_with(|c| !is_list_space(c)) {
            // A bare element ends at whitespace, so this one was delimited.
            let end = after.find(is_list_space).unwrap_or(after.len());
            let shown = after[..after.floor_char_boundary(end.min(20))].to_owned();
            return Err(if first == '{' {
                ListError::AfterBrace(shown)
            } else {
                ListError::AfterQuote(shown)
            });
        }
        elements.push(element);
        i += len;
    }
}

/// The literal value of a `BARE_WORD`, `BRACED_WORD` or `QUOTED_WORD` node,
/// as [`raw_word_literal`] gives it for the node's source text. An expanded
/// word (one with an `EXPAND` prefix) has none.
///
/// It reads the source text, not the child tokens, so it also works on a
/// braced word whose interior was re-parsed as a nested script.
#[must_use]
pub fn word_literal(word: &SyntaxNode) -> Option<String> {
    if is_expanded(word) {
        return None;
    }
    raw_word_literal(&source_text(word))
}

/// Whether a word node starts with `{*}`.
pub(crate) fn is_expanded(word: &SyntaxNode) -> bool {
    word.first_child_or_token()
        .is_some_and(|first| first.kind() == SyntaxKind::EXPAND)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[track_caller]
    fn lit(raw: &str, expected: Option<&str>) {
        assert_eq!(raw_word_literal(raw).as_deref(), expected, "raw: {raw:?}");
    }

    #[test]
    fn bare() {
        lit("abc", Some("abc"));
    }

    #[test]
    fn quoted_escape() {
        lit("\"a\\tb\"", Some("a\tb"));
    }

    #[test]
    fn braced_continuation() {
        lit("{a\\\n   b}", Some("a b"));
    }

    #[test]
    fn braced_keeps_substitutions() {
        lit("{$x [y]}", Some("$x [y]"));
    }

    #[test]
    fn variable_has_no_literal() {
        lit("$x", None);
    }

    #[test]
    fn command_subst_has_no_literal() {
        lit("a[b]", None);
    }

    #[test]
    fn hex_escape() {
        lit("\\x41", Some("A"));
    }

    #[test]
    fn unicode_escape() {
        lit("\\u00e9", Some("é"));
    }

    #[test]
    fn trailing_dollar_is_literal() {
        lit("a$", Some("a$"));
    }

    #[test]
    fn quoted_continuation() {
        lit("\"a\\\n  b\"", Some("a b"));
    }

    #[test]
    fn escaped_dollar() {
        lit("\\$x", Some("$x"));
    }

    /// Edge cases checked against tclsh 8.6.14 (`subst`, and `source` of a
    /// CRLF file for the CRLF continuation).
    #[test]
    fn unescape_follows_tcl() {
        let cases = [
            ("\\0", "\0"),
            ("\\x", "x"),
            ("\\xg", "xg"),
            ("\\x414", "A4"),
            ("\\u", "u"),
            ("\\uZ", "uZ"),
            ("\\U", "U"),
            ("a\\", "a\\"),
            ("\\777", "?7"),
            ("\\477", "'7"),
            ("\\8", "8"),
            ("\\a\\b\\f\\n\\r\\t\\v", "\x07\x08\x0c\n\r\t\x0b"),
            ("a\\\n \t b", "a b"),
            ("a\\\r\n  \tb", "a b"),
            ("a\\\rb", "a\rb"),
            ("\\é$x[y]", "é$x[y]"),
        ];
        for (s, expected) in cases {
            assert_eq!(unescape(s), expected, "{s:?}");
        }
    }

    #[test]
    fn braced_crlf_continuation_and_escapes() {
        lit("{a\\\r\n   b}", Some("a b"));
        lit("{a\\\\\nb}", Some("a\\\\\nb"));
        lit("{\\x41\\}}", Some("\\x41\\}"));
    }

    #[test]
    fn unclosed_words_run_to_the_end() {
        lit("{a {b}", Some("a {b}"));
        lit("{a", Some("a"));
        lit("\"a\\\"", Some("a\""));
        lit("\"", Some(""));
    }

    #[test]
    fn quoted_dollar_and_bracket() {
        lit("\"a$\"", Some("a$"));
        lit("\"$(x)\"", None);
        lit("\"${x}\"", None);
        lit("\"a\\[b\"", Some("a[b"));
    }
}

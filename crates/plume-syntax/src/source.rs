//! Source text helpers.

use std::borrow::Cow;

/// Split a leading UTF-8 byte order mark (U+FEFF) off `text`. Returns
/// whether there was one, and the text without it. Tcl ignores a leading
/// BOM, and editors don't count it as a column.
#[must_use]
pub fn split_bom(text: &str) -> (bool, &str) {
    match text.strip_prefix('\u{feff}') {
        Some(rest) => (true, rest),
        None => (false, text),
    }
}

/// Split `text` where Tcl's `source` stops reading, before the first Ctrl-Z
/// (U+001A, its `-eofchar`): the script, and what is data to Tcl, often of the
/// script itself, with the Ctrl-Z.
#[must_use]
pub fn split_tail(text: &str) -> (&str, &str) {
    text.split_at(text.find('\u{1a}').unwrap_or(text.len()))
}

/// `text` as Tcl's `source` reads it: up to a Ctrl-Z ([`split_tail`]), and
/// with every `\r\n`, then every remaining lone `\r`, as `\n`
/// (`-translation auto`). This changes no runtime value. Text without a `\r`
/// is borrowed as is.
///
/// The checker and the formatter both parse this text, so they see the same
/// commands and report the same positions.
#[must_use]
pub fn as_sourced(text: &str) -> Cow<'_, str> {
    let (text, _) = split_tail(text);
    if text.contains('\r') {
        Cow::Owned(text.replace("\r\n", "\n").replace('\r', "\n"))
    } else {
        Cow::Borrowed(text)
    }
}

/// The first line ending of `text`: `\r\n`, `\r`, or `\n` (also when it has
/// none). A file is given this one for the line breaks written into it.
#[must_use]
pub fn first_line_ending(text: &str) -> &'static str {
    match text.find(['\r', '\n']) {
        Some(i) if text[i..].starts_with("\r\n") => "\r\n",
        Some(i) if text[i..].starts_with('\r') => "\r",
        _ => "\n",
    }
}

#[cfg(test)]
mod tests {
    use std::borrow::Cow;

    use super::{as_sourced, split_bom, split_tail};

    #[test]
    fn normalizes_crlf_then_lone_cr() {
        assert_eq!(as_sourced("a\r\nb\rc\n"), "a\nb\nc\n");
        assert_eq!(as_sourced("a\r\r\nb"), "a\n\nb");
        assert_eq!(as_sourced("a\n\r"), "a\n\n");
    }

    #[test]
    fn borrows_text_without_cr() {
        assert!(matches!(as_sourced("a\nb"), Cow::Borrowed("a\nb")));
        assert!(matches!(as_sourced(""), Cow::Borrowed("")));
    }

    #[test]
    fn stops_at_the_first_ctrl_z() {
        assert_eq!(split_tail("a\n\u{1a}b\u{1a}c"), ("a\n", "\u{1a}b\u{1a}c"));
        assert_eq!(split_tail("a\n"), ("a\n", ""));
        assert_eq!(as_sourced("a\r\n\u{1a}{\r\n"), "a\n");
    }

    #[test]
    fn splits_a_leading_bom() {
        assert_eq!(split_bom("\u{feff}set x 1"), (true, "set x 1"));
    }

    #[test]
    fn leaves_text_without_a_bom() {
        assert_eq!(split_bom("set"), (false, "set"));
        assert_eq!(split_bom(""), (false, ""));
    }
}

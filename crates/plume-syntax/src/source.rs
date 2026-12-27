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

/// `text` with its line endings read the way Tcl's `source` reads them
/// (`-translation auto`): every `\r\n`, then every remaining lone `\r`,
/// becomes `\n`. This changes no runtime value. Text without a `\r` is
/// borrowed as is.
///
/// The checker and the formatter both parse the normalized text, so they
/// see the same commands and report the same positions.
#[must_use]
pub fn normalize_line_endings(text: &str) -> Cow<'_, str> {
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

    use super::{normalize_line_endings, split_bom};

    #[test]
    fn normalizes_crlf_then_lone_cr() {
        assert_eq!(normalize_line_endings("a\r\nb\rc\n"), "a\nb\nc\n");
        assert_eq!(normalize_line_endings("a\r\r\nb"), "a\n\nb");
        assert_eq!(normalize_line_endings("a\n\r"), "a\n\n");
    }

    #[test]
    fn borrows_text_without_cr() {
        assert!(matches!(
            normalize_line_endings("a\nb"),
            Cow::Borrowed("a\nb")
        ));
        assert!(matches!(normalize_line_endings(""), Cow::Borrowed("")));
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

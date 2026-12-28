//! Lexical scanners shared by the parser and [`crate::literal`], so that Tcl
//! 8.6's backslash, brace and variable-name rules are written down once.

/// One backslash sequence, as scanned by [`backslash`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Backslash {
    /// Byte length of the sequence, including the backslash.
    pub(crate) len: usize,
    /// The char the sequence stands for. A continuation stands for one space.
    pub(crate) value: char,
    /// Whether the sequence is a backslash-newline continuation.
    pub(crate) continuation: bool,
}

/// Scan the backslash sequence at the start of `s`, which must start with
/// `\`. Follows Tcl 8.6:
/// - `\` + newline (or CRLF, see [`continuation_len`]) + spaces and tabs is a
///   continuation and stands for one space;
/// - `\a \b \f \n \r \t \v` are the usual control chars;
/// - `\` plus 1–3 octal digits; a third digit is taken only when the first is
///   `0`–`3`, so the value fits in a byte (`\477` is `\47` then `7`);
/// - `\x`, `\u`, `\U` plus at most 2, 4 or 8 hex digits, stopping before a
///   digit once the value read so far exceeds `0x10FFF`, so the value never
///   exceeds `0x10FFFF`; with no hex digit the sequence is just the letter;
/// - otherwise `\` plus the next char stands for that char, and a lone `\`
///   at the end of `s` stands for itself.
///
/// A `\u`/`\U` value in the surrogate range has no `char`, and becomes
/// U+FFFD.
pub(crate) fn backslash(s: &str) -> Backslash {
    debug_assert!(s.starts_with('\\'), "not a backslash sequence: {s:?}");
    if let Some(len) = continuation_len(s) {
        return Backslash {
            len,
            value: ' ',
            continuation: true,
        };
    }
    let escape = |len: usize, value: char| Backslash {
        len,
        value,
        continuation: false,
    };
    let after = s.get(1..).unwrap_or("");
    let Some(c) = after.chars().next() else {
        return escape(1, '\\');
    };
    let simple = |value: char| escape(2, value);
    match c {
        'a' => simple('\x07'),
        'b' => simple('\x08'),
        'f' => simple('\x0c'),
        'n' => simple('\n'),
        'r' => simple('\r'),
        't' => simple('\t'),
        'v' => simple('\x0b'),
        '0'..='7' => {
            let max = if c <= '3' { 3 } else { 2 };
            let (digits, value) = digits(after, 8, max);
            escape(1 + digits, char_from(value))
        }
        'x' | 'u' | 'U' => {
            let max = match c {
                'x' => 2,
                'u' => 4,
                _ => 8,
            };
            match digits(&after[1..], 16, max) {
                (0, _) => simple(c),
                (digits, value) => escape(2 + digits, char_from(value)),
            }
        }
        _ => escape(1 + c.len_utf8(), c),
    }
}

/// Read at most `max` digits of `radix` at the start of `s`; return how many
/// were read and their value. Stops before a digit once the value exceeds
/// `0x10FFF` (only reachable with `\U`).
fn digits(s: &str, radix: u32, max: usize) -> (usize, u32) {
    let mut value = 0u32;
    let mut count = 0;
    for c in s.chars().take(max) {
        let Some(digit) = c.to_digit(radix) else {
            break;
        };
        if value > 0x10FFF {
            break;
        }
        value = value * radix + digit;
        count += 1;
    }
    (count, value)
}

/// The char for a scanned code point, or U+FFFD for a surrogate.
fn char_from(value: u32) -> char {
    char::from_u32(value).unwrap_or(char::REPLACEMENT_CHARACTER)
}

/// Byte length of the backslash-newline continuation at the start of `s`
/// (a backslash, `\n` or `\r\n`, then any spaces and tabs), if there is one.
///
/// `\r\n` is accepted because Tcl reads script files with CRLF translated to
/// LF, so a backslash before a CRLF line ending continues the line.
pub(crate) fn continuation_len(s: &str) -> Option<usize> {
    let after = s
        .strip_prefix("\\\n")
        .or_else(|| s.strip_prefix("\\\r\n"))?;
    let ws = after.find(|c| c != ' ' && c != '\t').unwrap_or(after.len());
    Some(s.len() - after.len() + ws)
}

/// The byte offset in `s` (the text right after an opening `{`) of the `}`
/// that closes it, if any. Braces nest, and a backslash sequence is skipped
/// whole, so `\{` and `\}` do not count.
pub(crate) fn matching_brace(s: &str) -> Option<usize> {
    let mut depth = 1u32;
    let mut i = 0;
    // No byte of a longer character is one of these three.
    while let Some(&byte) = s.as_bytes().get(i) {
        match byte {
            b'\\' => {
                i += backslash(&s[i..]).len;
                continue;
            }
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// Whether the text after a `$` makes it a variable substitution: a name
/// char, `{` (a braced name), or `(` (an element of the array named by the
/// empty string, as Tcl allows). Otherwise the `$` is literal.
pub(crate) fn var_follows(after: &str) -> bool {
    after.starts_with(['{', '(']) || var_name_len(after) > 0
}

/// Byte length of the variable name at the start of `s`: the longest run of
/// ASCII letters, digits, `_`, and runs of two or more colons. A single `:`
/// ends the name.
pub(crate) fn var_name_len(s: &str) -> usize {
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b if b.is_ascii_alphanumeric() || b == b'_' => i += 1,
            b':' if bytes.get(i + 1) == Some(&b':') => {
                while bytes.get(i) == Some(&b':') {
                    i += 1;
                }
            }
            _ => break,
        }
    }
    i
}

#[cfg(test)]
mod tests {
    use super::*;

    #[track_caller]
    fn esc(s: &str, len: usize, value: char) {
        assert_eq!(
            backslash(s),
            Backslash {
                len,
                value,
                continuation: false
            },
            "{s:?}"
        );
    }

    /// Lengths and values checked against tclsh 8.6.14 (`subst`).
    #[test]
    fn escapes_follow_tcl() {
        esc("\\0", 2, '\0');
        esc("\\777", 3, '?');
        esc("\\477", 3, '\'');
        esc("\\3777", 4, '\u{ff}');
        esc("\\8", 2, '8');
        esc("\\x", 2, 'x');
        esc("\\xg", 2, 'x');
        esc("\\x414", 4, 'A');
        esc("\\u", 2, 'u');
        esc("\\uZ", 2, 'u');
        esc("\\u00e9", 6, 'é');
        esc("\\U", 2, 'U');
        esc("\\U1F600", 7, '😀');
        esc("\\U10FFFF", 8, '\u{10ffff}');
        esc("\\U110000", 7, '\u{11000}');
        esc("\\uD800", 6, char::REPLACEMENT_CHARACTER);
        esc("\\", 1, '\\');
        esc("\\a", 2, '\x07');
        esc("\\v", 2, '\x0b');
        esc("\\é", 3, 'é');
        esc("\\\r", 2, '\r');
    }

    #[test]
    fn continuations_stand_for_one_space() {
        for (s, len) in [("\\\n \t x", 5), ("\\\r\n  x", 5), ("\\\n", 2)] {
            assert_eq!(
                backslash(s),
                Backslash {
                    len,
                    value: ' ',
                    continuation: true
                },
                "{s:?}"
            );
        }
    }

    #[test]
    fn brace_matching_skips_escapes() {
        assert_eq!(matching_brace("a}"), Some(1));
        assert_eq!(matching_brace("{a}}"), Some(3));
        assert_eq!(matching_brace("\\}}"), Some(2));
        assert_eq!(matching_brace("{a}"), None);
        assert_eq!(matching_brace("\\"), None);
    }
}

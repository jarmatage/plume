//! Tcl list syntax, for braced words the classifier marks as
//! [`ArgKind::List`](crate::ArgKind::List) or
//! [`ArgKind::ParamList`](crate::ArgKind::ParamList).
//!
//! Elements are separated by list whitespace (space, `\t`, `\n`, `\r`,
//! `\v`, `\f`) and come in three forms, as in Tcl's own list parser:
//! - a braced element, `{…}`: its interior stays one raw `BRACED_TEXT`
//!   token, except for the top-level braced elements of a parameter list
//!   (the `{name default}` pairs), whose interior is a nested `LIST`;
//! - a quoted element, `"…"`;
//! - a bare element, which runs to the next list whitespace.
//!
//! Quoted and bare elements hold only `TEXT` and `ESCAPE` tokens: `$` and
//! `[` are literal in a list, and a backslash sequence (read by the shared
//! [`backslash`] scanner) never ends an element. The exception is a
//! backslash-newline continuation: Tcl turns it into a single space while
//! reading the braced word, before the list is parsed, so here it is
//! `CONTINUATION` trivia that separates elements (inside a quoted element it
//! is a `CONTINUATION` token, not an `ESCAPE`).
//!
//! On the first error the parser records it, emits the rest of the interior
//! as one `ERROR` token, and stops.

use super::{Parser, SyntaxErrorKind, is_tcl_space, text_range};
use crate::classify::Dialect;
use crate::scan::{backslash, continuation_len, matching_brace};
use crate::syntax_kind::SyntaxKind;

/// What the braced elements of a list body hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ListMode {
    /// A braced element stays one raw `BRACED_TEXT` token.
    Plain,
    /// A top-level braced element is a nested `LIST` (a parameter with its
    /// default value).
    Params,
    /// An `apply` lambda: a braced element 0 is a nested parameter `LIST`
    /// and a braced element 1 is a nested `SCRIPT`.
    Lambda,
    /// A `switch` arm list: a braced element at an odd index is a nested
    /// `SCRIPT`.
    Arms,
}

/// Whether `c` separates list elements.
fn is_list_space(c: char) -> bool {
    c == '\n' || is_tcl_space(c)
}

impl Parser<'_> {
    /// Parse the interior of a braced list word, up to `bound`, into the
    /// current `LIST` or `ARM_LIST` node. `mode` says which braced elements are
    /// re-parsed as nested nodes.
    /// Returns whether the whole interior parsed without error.
    pub(crate) fn parse_list_body(&mut self, bound: usize, mode: ListMode) -> bool {
        let mut index = 0;
        loop {
            self.list_trivia(bound);
            let Some(c) = self.peek(bound) else {
                return true;
            };
            let ok = match c {
                '{' => self.braced_element(bound, mode, index),
                '"' => self.quoted_element(bound),
                _ => {
                    self.bare_element(bound);
                    true
                }
            };
            index += 1;
            if !ok {
                if bound > self.pos {
                    self.token_to(SyntaxKind::ERROR, bound);
                }
                return false;
            }
        }
    }

    /// Emit the list whitespace at the current position: newlines one by
    /// one, other whitespace in runs, and each continuation as one token.
    fn list_trivia(&mut self, bound: usize) {
        loop {
            let rest = self.rest(bound);
            if let Some(len) = continuation_len(rest) {
                self.token(SyntaxKind::CONTINUATION, len);
                continue;
            }
            match rest.chars().next() {
                Some('\n') => self.token(SyntaxKind::NEWLINE, 1),
                Some(c) if is_tcl_space(c) => {
                    let len = rest.find(|c: char| !is_tcl_space(c)).unwrap_or(rest.len());
                    self.token(SyntaxKind::WHITESPACE, len);
                }
                _ => return,
            }
        }
    }

    /// Parse `{…}` at the current position. On a missing close-brace or
    /// trailing junk, records the error and returns `false` (the caller
    /// emits the `ERROR` token).
    fn braced_element(&mut self, bound: usize, mode: ListMode, index: usize) -> bool {
        let open = self.pos;
        let Some(close) = matching_brace(&self.rest(bound)[1..]) else {
            self.error(text_range(open, open + 1), "unmatched open brace in list");
            return false;
        };
        let inner_start = open + 1;
        let inner_end = inner_start + close;
        self.start(SyntaxKind::BRACED_WORD);
        self.token(SyntaxKind::L_BRACE, 1);
        let mut inner_ok = true;
        let nested_list = match (mode, index) {
            (ListMode::Lambda, 0) => Some(ListMode::Params),
            (ListMode::Params, _) => Some(ListMode::Plain),
            _ => None,
        };
        let script = matches!((mode, index), (ListMode::Lambda, 1))
            || (mode == ListMode::Arms && index % 2 == 1);
        if let Some(inner_mode) = nested_list {
            self.start(SyntaxKind::LIST);
            self.with_nested(text_range(open, inner_start), inner_end, |p| {
                inner_ok = p.parse_list_body(inner_end, inner_mode);
            });
            if self.pos < inner_end {
                self.token_to(SyntaxKind::ERROR, inner_end);
            }
            self.finish();
        } else if script {
            self.start(SyntaxKind::SCRIPT);
            // The body is ordinary Tcl even inside a definition script.
            let saved = std::mem::replace(&mut self.dialect, Dialect::Tcl);
            self.with_nested(text_range(open, inner_start), inner_end, |p| {
                p.with_error_kind(SyntaxErrorKind::Script, |p| {
                    p.parse_script_body(inner_end, false);
                });
            });
            self.dialect = saved;
            if self.pos < inner_end {
                self.token_to(SyntaxKind::ERROR, inner_end);
            }
            self.finish();
        } else if inner_end > inner_start {
            self.token_to(SyntaxKind::BRACED_TEXT, inner_end);
        }
        self.token(SyntaxKind::R_BRACE, 1);
        self.finish();
        inner_ok && self.after_element(bound, "braces")
    }

    /// Parse `"…"` at the current position. Returns `false` after recording
    /// an error, as [`Parser::braced_element`] does.
    fn quoted_element(&mut self, bound: usize) -> bool {
        let open = self.pos;
        let rest = self.rest(bound);
        let mut i = 1;
        let close = loop {
            match rest[i..].chars().next() {
                None => break None,
                Some('"') => break Some(i),
                Some('\\') => i += backslash(&rest[i..]).len,
                Some(c) => i += c.len_utf8(),
            }
        };
        let Some(close) = close else {
            self.error(text_range(open, open + 1), "unmatched open quote in list");
            return false;
        };
        self.start(SyntaxKind::QUOTED_WORD);
        self.token(SyntaxKind::QUOTE, 1);
        self.element_parts(open + close);
        self.token(SyntaxKind::QUOTE, 1);
        self.finish();
        self.after_element(bound, "quotes")
    }

    /// Parse a bare element: everything up to the next list whitespace or
    /// continuation.
    fn bare_element(&mut self, bound: usize) {
        let rest = self.rest(bound);
        let mut i = 0;
        while let Some(c) = rest[i..].chars().next() {
            if is_list_space(c) || continuation_len(&rest[i..]).is_some() {
                break;
            }
            i += if c == '\\' {
                backslash(&rest[i..]).len
            } else {
                c.len_utf8()
            };
        }
        self.start(SyntaxKind::BARE_WORD);
        self.element_parts(self.pos + i);
        self.finish();
    }

    /// Emit `self.pos..end` as `TEXT` runs, `ESCAPE` tokens and
    /// `CONTINUATION` tokens.
    fn element_parts(&mut self, end: usize) {
        let mut cur = self.pos;
        while cur < end {
            let rest = self.text.get(cur..end).unwrap_or("");
            let Some(c) = rest.chars().next() else { break };
            if c == '\\' {
                if cur > self.pos {
                    self.token_to(SyntaxKind::TEXT, cur);
                }
                if let Some(len) = continuation_len(rest) {
                    self.token(SyntaxKind::CONTINUATION, len);
                } else {
                    let len = backslash(rest).len;
                    self.token(SyntaxKind::ESCAPE, len);
                }
                cur = self.pos;
            } else {
                cur += c.len_utf8();
            }
        }
        if cur > self.pos {
            self.token_to(SyntaxKind::TEXT, cur);
        }
    }

    /// After a braced or quoted element, the next char must end the list or
    /// be list whitespace; otherwise records Tcl's error for the junk (which
    /// runs to the next whitespace) and returns `false`.
    fn after_element(&mut self, bound: usize, what: &str) -> bool {
        let rest = self.rest(bound);
        if rest.chars().next().is_none_or(is_list_space) || continuation_len(rest).is_some() {
            return true;
        }
        let len = rest
            .char_indices()
            .find(|&(i, c)| is_list_space(c) || continuation_len(&rest[i..]).is_some())
            .map_or(rest.len(), |(i, _)| i);
        let junk = &rest[..len];
        let message = format!("list element in {what} followed by \"{junk}\" instead of space");
        self.error(text_range(self.pos, self.pos + len), &message);
        false
    }
}

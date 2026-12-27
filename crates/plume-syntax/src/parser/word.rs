//! Words: bare, braced and quoted, with the optional `{*}` prefix, and the
//! substitutions (`$var`, `[script]`, backslash escapes) inside bare and
//! quoted words.

use super::script::{WordDelim, WordRecord};
use super::{Parser, ends_word, is_tcl_space, text_range};
use crate::classify::Dialect;
use crate::parser::SyntaxErrorKind;
use crate::scan::{backslash, continuation_len, matching_brace, var_follows, var_name_len};
use crate::syntax_kind::SyntaxKind;

/// Where a run of word parts stops.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PartsMode {
    /// A bare word: stops at whitespace, newline, `;`, a continuation, and
    /// (inside `[…]`) `]`.
    Bare { in_bracket: bool },
    /// The interior of a quoted word: stops at the closing `"`.
    Quoted,
    /// The interior of an array index: stops at the closing `)`.
    Index,
}

impl Parser<'_> {
    /// Parse one word into its own event buffer and return its record. The
    /// current position must be at the start of a word (not trivia and not a
    /// command end); at least one char is consumed.
    pub(crate) fn parse_word(&mut self, bound: usize, in_bracket: bool) -> WordRecord {
        let start = self.pos;
        let outer = std::mem::take(&mut self.events);

        let expanded = self.at_expand(bound, in_bracket);
        let after_prefix = if expanded { 3 } else { 0 };
        let first = self.rest(bound).get(after_prefix..).unwrap_or("");
        let delim = match first.chars().next() {
            Some('{') => WordDelim::Braced,
            Some('"') => WordDelim::Quoted,
            _ => WordDelim::Bare,
        };
        self.start(match delim {
            WordDelim::Bare => SyntaxKind::BARE_WORD,
            WordDelim::Braced => SyntaxKind::BRACED_WORD,
            WordDelim::Quoted => SyntaxKind::QUOTED_WORD,
        });
        if expanded {
            self.token(SyntaxKind::EXPAND, 3);
        }
        let interior = match delim {
            WordDelim::Bare => {
                self.word_parts(bound, PartsMode::Bare { in_bracket });
                None
            }
            WordDelim::Braced => Some(self.braced_body(bound)),
            WordDelim::Quoted => {
                self.quoted_body(bound);
                None
            }
        };
        self.finish();

        // A braced or quoted word must end right after its closer. If it does
        // not, report the first extra char; the command parser then starts a
        // new word there. (Without a closer the word ran to the bound.)
        if delim != WordDelim::Bare && !ends_word(self.rest(bound), in_bracket) {
            let len = self.peek(bound).map_or(1, char::len_utf8);
            let message = match delim {
                WordDelim::Quoted => "extra characters after close-quote",
                _ => "extra characters after close-brace",
            };
            self.error(text_range(self.pos, self.pos + len), message);
        }

        let events = std::mem::replace(&mut self.events, outer);
        WordRecord {
            events,
            delim,
            expanded,
            interior,
            range: text_range(start, self.pos),
        }
    }

    /// Whether the current position starts a `{*}` expansion prefix: `{*}`
    /// followed by a char that does not end the word (whitespace, newline,
    /// `;`, a continuation, the end of the bound, or `]` inside `[…]`).
    fn at_expand(&self, bound: usize, in_bracket: bool) -> bool {
        self.rest(bound)
            .strip_prefix("{*}")
            .is_some_and(|after| !ends_word(after, in_bracket))
    }

    /// Parse `{ … }` starting at `{`; return the interior range. Braces nest,
    /// and a backslash sequence is skipped whole (see [`matching_brace`]).
    /// The scan is iterative, so deep braces never recurse. Without a
    /// closing brace the word runs to the end of the bound.
    pub(crate) fn braced_body(&mut self, bound: usize) -> rowan::TextRange {
        let open = self.pos;
        self.token(SyntaxKind::L_BRACE, 1);
        let interior_start = self.pos;
        let rest = self.rest(bound);
        let close = matching_brace(rest);
        let interior_end = interior_start + close.unwrap_or(rest.len());
        if interior_end > interior_start {
            self.token_to(SyntaxKind::BRACED_TEXT, interior_end);
        }
        if close.is_some() {
            self.token(SyntaxKind::R_BRACE, 1);
        } else {
            self.missing_closer(text_range(open, interior_start), "missing close-brace");
        }
        text_range(interior_start, interior_end)
    }

    /// Parse `" … "` starting at the opening quote. Without a closing quote
    /// the word runs to the end of the bound. Returns whether it was closed.
    pub(crate) fn quoted_body(&mut self, bound: usize) -> bool {
        let open = self.pos;
        self.token(SyntaxKind::QUOTE, 1);
        self.word_parts(bound, PartsMode::Quoted);
        self.closer(bound, '"', SyntaxKind::QUOTE, open, "missing \"")
    }

    /// Emit the closer `close` as a `kind` token if it is next; otherwise
    /// report `message` at the one-char opener at `open`. Returns whether
    /// the closer was there.
    fn closer(
        &mut self,
        bound: usize,
        close: char,
        kind: SyntaxKind,
        open: usize,
        message: &str,
    ) -> bool {
        if self.peek(bound) == Some(close) {
            self.token(kind, 1);
            true
        } else {
            self.missing_closer(text_range(open, open + 1), message);
            false
        }
    }

    /// Parse the parts of a bare word, a quoted word's interior, or an array
    /// index, stopping where `mode` says. Adjacent literal chars merge into
    /// one `TEXT` token; `$`, `[` and backslashes start their own parts.
    ///
    /// The loop is position based: a pending literal run spans
    /// `self.pos..cur`, and is flushed as `TEXT` before any other part,
    /// because nested parts (a `[…]` script, an array index) move `self.pos`.
    fn word_parts(&mut self, bound: usize, mode: PartsMode) {
        let mut cur = self.pos;
        loop {
            let rest = self.text.get(cur..bound).unwrap_or("");
            let Some(c) = rest.chars().next() else { break };
            let continuation = continuation_len(rest);
            let stop = match mode {
                PartsMode::Bare { in_bracket } => {
                    is_tcl_space(c)
                        || c == '\n'
                        || c == ';'
                        || (c == ']' && in_bracket)
                        || continuation.is_some()
                }
                PartsMode::Quoted => c == '"',
                PartsMode::Index => c == ')',
            };
            if stop {
                break;
            }
            match c {
                '$' if var_follows(&rest[1..]) => {
                    self.flush_text(cur);
                    self.var_subst(bound);
                }
                '[' => {
                    self.flush_text(cur);
                    self.cmd_subst(bound);
                }
                '\\' => {
                    self.flush_text(cur);
                    // A continuation is only reachable inside quotes or an
                    // array index: it ends a bare word (see `stop`).
                    let b = backslash(rest);
                    let kind = if b.continuation {
                        SyntaxKind::CONTINUATION
                    } else {
                        SyntaxKind::ESCAPE
                    };
                    self.token(kind, b.len);
                }
                _ => {
                    cur += c.len_utf8();
                    continue;
                }
            }
            cur = self.pos;
        }
        self.flush_text(cur);
    }

    /// Emit the pending literal run `self.pos..end` as `TEXT`, if non-empty.
    fn flush_text(&mut self, end: usize) {
        if end > self.pos {
            self.token_to(SyntaxKind::TEXT, end);
        }
    }

    /// Parse a variable substitution starting at `$`. The caller has checked
    /// [`var_follows`], so this is a `$name`, `$name(index)`, `$(index)` or
    /// `${name}` form. Returns `false` when a `${` or `(` was left unclosed
    /// (the substitution then ran to the end of the bound).
    pub(crate) fn var_subst(&mut self, bound: usize) -> bool {
        let mut closed = true;
        let dollar = self.pos;
        self.start(SyntaxKind::VAR_SUBST);
        self.token(SyntaxKind::DOLLAR, 1);
        if self.at(bound, "{") {
            // `${name}`: everything up to the first `}` is the name, with no
            // substitution, escapes or nesting. Never followed by an index.
            self.token(SyntaxKind::L_BRACE, 1);
            let rest = self.rest(bound);
            let close = rest.find('}');
            let name_len = close.unwrap_or(rest.len());
            if name_len > 0 {
                self.token(SyntaxKind::VAR_NAME, name_len);
            }
            if close.is_some() {
                self.token(SyntaxKind::R_BRACE, 1);
            } else {
                closed = false;
                self.missing_closer(
                    text_range(dollar, dollar + 2),
                    "missing close-brace for variable name",
                );
            }
        } else {
            let name_len = var_name_len(self.rest(bound));
            if name_len > 0 {
                self.token(SyntaxKind::VAR_NAME, name_len);
            }
            if self.at(bound, "(") {
                closed = self.array_index(bound);
            }
        }
        self.finish();
        closed
    }

    /// Parse `( … )` after a variable name. The index runs to the first `)`
    /// not consumed by a nested substitution; whitespace, `;`, `"` and `]`
    /// inside it are literal (as in Tcl, so `$a(x y)` is one word). Without
    /// a closing paren it runs to the end of the bound. Returns whether it
    /// was closed.
    fn array_index(&mut self, bound: usize) -> bool {
        let open = self.pos;
        self.start(SyntaxKind::ARRAY_INDEX);
        self.token(SyntaxKind::L_PAREN, 1);
        self.with_nested(text_range(open, self.pos), bound, |p| {
            p.word_parts(bound, PartsMode::Index);
        });
        let closed = self.closer(bound, ')', SyntaxKind::R_PAREN, open, "missing )");
        self.finish();
        closed
    }

    /// Parse `[ … ]` starting at `[`: a nested script that ends at its own
    /// unquoted `]`. Without a closing bracket it runs to the end of the
    /// bound. Returns whether it was closed.
    pub(crate) fn cmd_subst(&mut self, bound: usize) -> bool {
        let open = self.pos;
        self.start(SyntaxKind::CMD_SUBST);
        self.token(SyntaxKind::L_BRACKET, 1);
        let saved = std::mem::replace(&mut self.dialect, Dialect::Tcl);
        self.with_nested(text_range(open, self.pos), bound, |p| {
            p.with_error_kind(SyntaxErrorKind::Script, |p| p.parse_script(bound, true));
        });
        self.dialect = saved;
        let closed = self.closer(
            bound,
            ']',
            SyntaxKind::R_BRACKET,
            open,
            "missing close-bracket",
        );
        self.finish();
        closed
    }
}

//! Scripts, commands, comments, separators, and the classification splice.
//!
//! A command is parsed in two steps:
//! 1. Its words are parsed one at a time, each into its own event buffer
//!    (a [`WordRecord`]), with the whitespace/continuations between them kept
//!    as [`Piece::Trivia`].
//! 2. When the command ends, the classifier is asked about the words, and
//!    [`Parser::splice_command`] writes `COMMAND` and its pieces into the
//!    enclosing event stream. [`Parser::splice_word`] is the single place
//!    where a classified word may be re-parsed in place.

use rowan::TextRange;

use super::list::ListMode;
use super::{Event, Parser, SyntaxErrorKind, is_tcl_space, text_range};
use crate::classify::{ArgKind, Dialect, WordShape};
use crate::literal::raw_word_literal;
use crate::saturate;
use crate::scan::continuation_len;
use crate::syntax_kind::SyntaxKind;

/// How a word is delimited.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WordDelim {
    Bare,
    Braced,
    Quoted,
}

/// A parsed word, held back until its command has been classified.
#[derive(Debug, Clone)]
pub(crate) struct WordRecord {
    /// The word's events, `Start(word kind)` … `Finish`.
    pub(crate) events: Vec<Event>,
    pub(crate) delim: WordDelim,
    /// Whether the word starts with the `{*}` prefix.
    pub(crate) expanded: bool,
    /// For a braced word, the byte range strictly between the braces (up to
    /// the end of the bound when the closing brace is missing).
    pub(crate) interior: Option<TextRange>,
    /// The whole word's byte range, including any `{*}` prefix.
    pub(crate) range: TextRange,
}

/// One element of a command, in source order.
#[derive(Debug, Clone)]
enum Piece {
    Word(WordRecord),
    /// Whitespace or a continuation between two words.
    Trivia(SyntaxKind, u32),
}

impl Parser<'_> {
    /// Parse a script up to `bound` as a `SCRIPT` node. With `in_bracket`,
    /// an unquoted `]` also ends the script (it is left for the caller).
    pub(crate) fn parse_script(&mut self, bound: usize, in_bracket: bool) {
        self.start(SyntaxKind::SCRIPT);
        self.parse_script_body(bound, in_bracket);
        self.finish();
    }

    /// Parse the contents of a script (without the `SCRIPT` node itself).
    pub(crate) fn parse_script_body(&mut self, bound: usize, in_bracket: bool) {
        while let Some(c) = self.peek(bound) {
            if let Some((kind, len)) = self.lex_trivia(bound) {
                self.events.push(Event::Token(kind, len));
                continue;
            }
            match c {
                '\n' => self.token(SyntaxKind::NEWLINE, 1),
                ';' => self.token(SyntaxKind::SEMICOLON, 1),
                ']' if in_bracket => break,
                '#' => self.comment(bound),
                '}' => {
                    // Tcl itself only fails later ("invalid command name"),
                    // but a `}` here almost always means a stray brace.
                    self.error(text_range(self.pos, self.pos + 1), "unbalanced close-brace");
                    self.parse_command(bound, in_bracket);
                }
                _ => self.parse_command(bound, in_bracket),
            }
        }
    }

    /// Lex one `WHITESPACE` run or `CONTINUATION` at the current position,
    /// advancing past it without emitting an event.
    fn lex_trivia(&mut self, bound: usize) -> Option<(SyntaxKind, u32)> {
        let rest = self.rest(bound);
        let (kind, len) = if rest.starts_with(is_tcl_space) {
            let len = rest.find(|c| !is_tcl_space(c)).unwrap_or(rest.len());
            (SyntaxKind::WHITESPACE, len)
        } else {
            (SyntaxKind::CONTINUATION, continuation_len(rest)?)
        };
        self.pos += len;
        Some((kind, saturate(len)))
    }

    /// A comment: from `#` up to (excluding) the next newline that is not
    /// escaped by a backslash, or the end of the bound.
    fn comment(&mut self, bound: usize) {
        let rest = self.rest(bound);
        let mut chars = rest.char_indices().peekable();
        let mut end = rest.len();
        while let Some((i, c)) = chars.next() {
            match c {
                '\n' => {
                    end = i;
                    break;
                }
                // A backslash escapes the next char (or a whole `\r\n`), so a
                // newline preceded by an odd number of backslashes does not
                // end the comment.
                '\\' => {
                    if let Some((_, '\r')) = chars.next() {
                        chars.next_if(|&(_, c)| c == '\n');
                    }
                }
                _ => {}
            }
        }
        self.token_to(SyntaxKind::COMMENT, self.pos + end);
    }

    /// Whether the current position ends a command: end of bound, newline,
    /// `;`, or (inside `[…]`) `]`.
    pub(crate) fn at_command_end(&self, bound: usize, in_bracket: bool) -> bool {
        match self.peek(bound) {
            None | Some('\n' | ';') => true,
            Some(']') => in_bracket,
            Some(_) => false,
        }
    }

    /// Parse one command. The current position is at the start of its first
    /// word (not trivia, not a separator, not a comment).
    fn parse_command(&mut self, bound: usize, in_bracket: bool) {
        let outer = std::mem::take(&mut self.events);
        let mut pieces = Vec::new();
        // Trivia after the most recent word; it belongs to the command only if
        // another word follows, otherwise to the enclosing script.
        let mut pending = Vec::new();
        loop {
            let start = self.pos;
            let word = self.parse_word(bound, in_bracket);
            debug_assert!(self.pos > start, "word made no progress");
            pieces.append(&mut pending);
            pieces.push(Piece::Word(word));
            while let Some((kind, len)) = self.lex_trivia(bound) {
                pending.push(Piece::Trivia(kind, len));
            }
            if self.at_command_end(bound, in_bracket) {
                break;
            }
        }
        self.events = outer;
        self.splice_command(pieces);
        for piece in pending {
            if let Piece::Trivia(kind, len) = piece {
                self.events.push(Event::Token(kind, len));
            }
        }
    }

    /// Classify the command's words and write `COMMAND` with its pieces into
    /// the current event stream.
    fn splice_command(&mut self, pieces: Vec<Piece>) {
        let shapes: Vec<WordShape> = pieces
            .iter()
            .filter_map(|piece| match piece {
                Piece::Word(word) => Some(WordShape {
                    literal: self.literal(word),
                    braced: word.delim == WordDelim::Braced,
                    expanded: word.expanded,
                }),
                Piece::Trivia(..) => None,
            })
            .collect();
        let kinds = self.classifier.classify(self.dialect, &shapes);

        self.start(SyntaxKind::COMMAND);
        let mut index = 0;
        for piece in pieces {
            match piece {
                Piece::Word(word) => {
                    let kind = kinds.get(index).copied().unwrap_or(ArgKind::Value);
                    self.splice_word(word, kind);
                    index += 1;
                }
                Piece::Trivia(kind, len) => self.events.push(Event::Token(kind, len)),
            }
        }
        self.finish();
    }

    /// The literal value of a word for the classifier: `None` for an
    /// expanded word, otherwise [`raw_word_literal`] of its source text.
    fn literal(&self, word: &WordRecord) -> Option<String> {
        if word.expanded {
            return None;
        }
        raw_word_literal(
            self.text
                .get(usize::from(word.range.start())..usize::from(word.range.end()))?,
        )
    }

    /// Write one classified word into the current event stream. This is the
    /// single place where a classified braced word is re-parsed in place: a
    /// braced, non-expanded word classified [`ArgKind::Script`] or
    /// [`ArgKind::Expr`], [`ArgKind::List`], [`ArgKind::ParamList`],
    /// [`ArgKind::Lambda`], [`ArgKind::SwitchArms`],
    /// [`ArgKind::OoDefineScript`] or [`ArgKind::OoObjDefineScript`] has its
    /// `BRACED_TEXT` replaced by a nested `SCRIPT`, `EXPR`, `LIST` or
    /// `ARM_LIST` node
    /// (also when the interior is empty or the close-brace is missing). Every
    /// other word is spliced unchanged.
    fn splice_word(&mut self, word: WordRecord, kind: ArgKind) {
        let (
            WordDelim::Braced,
            false,
            Some(interior),
            ArgKind::Script
            | ArgKind::Expr
            | ArgKind::List
            | ArgKind::ParamList
            | ArgKind::Lambda
            | ArgKind::SwitchArms
            | ArgKind::OoDefineScript
            | ArgKind::OoObjDefineScript
            | ArgKind::DeadScript
            | ArgKind::DeadExpr,
        ) = (word.delim, word.expanded, word.interior, kind)
        else {
            self.events.extend(word.events);
            return;
        };
        // A word that never runs is only read when it parses: otherwise it
        // stays the text it was, and its errors are dropped.
        let unread = matches!(kind, ArgKind::DeadScript | ArgKind::DeadExpr)
            .then(|| (word.events.clone(), self.events.len(), self.errors.len()));
        // The word's events are `Start(BRACED_WORD) L_BRACE [BRACED_TEXT]
        // [R_BRACE] Finish`: keep all but the BRACED_TEXT, and put the nested
        // node right after the L_BRACE.
        for event in word.events {
            match event {
                Event::Token(SyntaxKind::BRACED_TEXT, _) => {}
                Event::Token(SyntaxKind::L_BRACE, _) => {
                    self.events.push(event);
                    self.reparse_interior(kind, interior, word.range);
                }
                _ => self.events.push(event),
            }
        }
        // A mistake of the expression grammar leaves the word readable.
        if let Some((original, events, errors)) = unread
            && self.errors[errors..]
                .iter()
                .any(|e| e.kind != SyntaxErrorKind::Expr)
        {
            self.events.truncate(events);
            self.events.extend(original);
            self.errors.truncate(errors);
        }
    }

    /// Re-parse the interior of a braced word (spanning `word`) as a nested
    /// node, one nesting level deeper: `SCRIPT` for [`ArgKind::Script`],
    /// `EXPR` for [`ArgKind::Expr`], `LIST` for [`ArgKind::List`],
    /// [`ArgKind::ParamList`] and [`ArgKind::Lambda`], `ARM_LIST` for
    /// [`ArgKind::SwitchArms`]; the definition-script kinds give a `SCRIPT`
    /// whose commands are classified with their own [`Dialect`]. The node's errors are reported in its
    /// own sub-language. On a depth cut-off the node holds the interior as
    /// one `TEXT` token instead.
    ///
    /// The re-parse runs after the whole command was parsed, so the parser's
    /// position, dialect and cut-off marker (which only describes the current
    /// bound) are saved and restored around it.
    fn reparse_interior(&mut self, kind: ArgKind, interior: TextRange, word: TextRange) {
        let saved = (self.pos, self.cutoff_end, self.dialect);
        self.dialect = match kind {
            ArgKind::OoDefineScript => Dialect::OoDefine,
            ArgKind::OoObjDefineScript => Dialect::OoObjDefine,
            _ => Dialect::Tcl,
        };
        let start = usize::from(interior.start());
        let bound = usize::from(interior.end());
        self.pos = start;
        let kind = match kind {
            ArgKind::DeadScript => ArgKind::Script,
            ArgKind::DeadExpr => ArgKind::Expr,
            kind => kind,
        };
        let (node, error_kind) = match kind {
            ArgKind::Expr => (SyntaxKind::EXPR, SyntaxErrorKind::Expr),
            ArgKind::List | ArgKind::ParamList | ArgKind::Lambda => {
                (SyntaxKind::LIST, SyntaxErrorKind::List)
            }
            ArgKind::SwitchArms => (SyntaxKind::ARM_LIST, SyntaxErrorKind::List),
            _ => (SyntaxKind::SCRIPT, SyntaxErrorKind::Script),
        };
        self.start(node);
        self.with_nested(text_range(start - 1, start), bound, |p| {
            p.with_error_kind(error_kind, |p| match kind {
                ArgKind::Expr => p.parse_expr_body(bound, word),
                ArgKind::List => {
                    p.parse_list_body(bound, ListMode::Plain);
                }
                ArgKind::ParamList => {
                    p.parse_list_body(bound, ListMode::Params);
                }
                ArgKind::Lambda => {
                    p.parse_list_body(bound, ListMode::Lambda);
                }
                ArgKind::SwitchArms => {
                    p.parse_list_body(bound, ListMode::Arms);
                }
                _ => p.parse_script_body(bound, false),
            });
        });
        debug_assert_eq!(self.pos, bound, "nested {node:?} did not reach its bound");
        // Release-mode guard for losslessness: a sub-parser that stopped
        // short leaves the rest of the interior as one ERROR token.
        if self.pos < bound {
            self.token_to(SyntaxKind::ERROR, bound);
        }
        self.finish();
        (self.pos, self.cutoff_end, self.dialect) = saved;
    }
}

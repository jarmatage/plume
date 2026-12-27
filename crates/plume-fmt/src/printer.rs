//! The output buffer the formatter writes into.

use std::collections::HashSet;

use plume_syntax::{SyntaxNode, TextSize};

use crate::kept::Kept;

/// How many spaces one level is.
pub(crate) const INDENT: usize = 4;

/// The levels things were printed at, for [`crate::wrap`].
#[derive(Debug)]
pub(crate) struct Levels {
    /// The level each line starts at.
    lines: Vec<usize>,
    /// The offset and the level of each command, braced word and command
    /// substitution, by offset.
    marks: Vec<(usize, usize)>,
}

impl Default for Levels {
    /// The levels of an empty text, which has one line.
    fn default() -> Levels {
        Levels {
            lines: vec![0],
            marks: Vec::new(),
        }
    }
}

impl Levels {
    pub(crate) fn line_count(&self) -> usize {
        self.lines.len()
    }

    /// The level the 0-based line `number` starts at.
    pub(crate) fn of_line(&self, number: usize) -> Option<usize> {
        self.lines.get(number).copied()
    }

    /// The level of the command, braced word or command substitution that
    /// starts at `offset`.
    pub(crate) fn at(&self, offset: TextSize) -> Option<usize> {
        let i = self
            .marks
            .binary_search_by_key(&usize::from(offset), |&(at, _)| at)
            .ok()?;
        Some(self.marks[i].1)
    }
}

/// Formatted output plus the current line's indentation and level.
///
/// Indentation is written lazily, just before the first text on a line, so
/// a blank line or the end of the output never carries trailing spaces.
#[derive(Debug, Default)]
pub(crate) struct Printer {
    out: String,
    /// The indent level of the current line, decided when the line starts.
    /// Verbatim text containing `\n` leaves it unchanged: a line that starts
    /// inside verbatim text inherits the level of the line its token started
    /// on.
    indent: usize,
    /// The current line's level for an opener (`{` or `[`) printed now:
    /// `indent`, until a closer is printed on the line, which makes it the
    /// level of that closer's opener.
    level: usize,
    /// Whether the current line's indentation is still to be written.
    indent_pending: bool,
    /// The `EXPR` nodes whose own trivia is copied verbatim (see
    /// [`crate::expr::failed`]).
    failed_exprs: HashSet<SyntaxNode>,
    /// What is copied as written.
    pub(crate) kept: Kept,
    /// The output ends in kept text that ends the input, which gets no
    /// newline added.
    kept_to_end: bool,
    levels: Levels,
}

impl Printer {
    pub(crate) fn new(failed_exprs: HashSet<SyntaxNode>, kept: Kept) -> Printer {
        Printer {
            failed_exprs,
            kept,
            ..Printer::default()
        }
    }

    /// Whether the `EXPR` node `expr` failed to parse.
    pub(crate) fn is_failed(&self, expr: &SyntaxNode) -> bool {
        self.failed_exprs.contains(expr)
    }

    /// The current line's level for an opener or a command starting now.
    pub(crate) fn level(&self) -> usize {
        self.level
    }

    /// Write `text` as is.
    pub(crate) fn text(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        if self.indent_pending {
            self.indent_pending = false;
            for _ in 0..self.indent {
                self.out.push_str(&" ".repeat(INDENT));
            }
        }
        self.push(text, self.indent);
        self.kept_to_end = false;
    }

    /// Write `text`, part of a kept region: no indentation goes before it.
    pub(crate) fn raw(&mut self, text: &str) {
        self.indent_pending = false;
        self.push(text, self.indent);
    }

    /// Append `text`, whose own lines start at `level`.
    fn push(&mut self, text: &str, level: usize) {
        self.out.push_str(text);
        let lines = text.bytes().filter(|&b| b == b'\n');
        self.levels.lines.extend(lines.map(|_| level));
    }

    /// Note the level of what is printed next.
    pub(crate) fn mark(&mut self) {
        let indent = if self.indent_pending {
            self.indent * INDENT
        } else {
            0
        };
        self.levels
            .marks
            .push((self.out.len() + indent, self.level));
    }

    /// The line a kept region ended with is complete: what follows starts a
    /// line indented at `level`.
    pub(crate) fn start_line(&mut self, level: usize) {
        self.indent = level;
        self.level = level;
        self.indent_pending = true;
        if let Some(line) = self.levels.lines.last_mut() {
            *line = level;
        }
    }

    /// The last kept region ran to the end of its script.
    pub(crate) fn end_kept(&mut self) {
        self.indent_pending = false;
        self.kept_to_end = true;
    }

    /// Write the closer `text` of an opener printed at `opener_level`: a
    /// later opener on this line opens at that level.
    pub(crate) fn close(&mut self, text: &str, opener_level: usize) {
        self.text(text);
        self.level = opener_level;
    }

    /// End the current line and start one indented 4×`level` spaces.
    pub(crate) fn newline(&mut self, level: usize) {
        self.push("\n", level);
        self.indent = level;
        self.level = level;
        self.indent_pending = true;
    }

    /// The output and its levels. The output ends with exactly one `\n` unless it is
    /// empty.
    ///
    /// The exceptions are a kept region that ends the input, which stays as it
    /// was, and output ending in an unescaped backslash (a lone `\`
    /// at the very end of the input stands for itself): a `\n` after it would
    /// make a continuation and change the word's value, so none is added.
    pub(crate) fn finish(mut self) -> (String, Levels) {
        if !self.out.is_empty() && !self.kept_to_end && !ends_in_odd_backslashes(&self.out) {
            self.newline(0);
        }
        (self.out, self.levels)
    }
}

/// Whether `text` ends in an odd number of backslashes, so that its last
/// backslash escapes whatever comes next.
pub(crate) fn ends_in_odd_backslashes(text: &str) -> bool {
    text.bytes().rev().take_while(|&b| b == b'\\').count() % 2 == 1
}

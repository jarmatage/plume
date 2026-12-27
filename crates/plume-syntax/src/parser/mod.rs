//! Event-based Tcl parser.
//!
//! The parser never builds tree nodes directly. It appends [`Event`]s to a
//! buffer, and [`build_tree`] turns the final event stream into a rowan green
//! tree by slicing the source text by each token's byte length. Because the
//! stream is a flat list, a command's words can be parsed into their own
//! buffers first, classified, and only then spliced (possibly re-parsed) into
//! the main stream — see `script.rs`.
//!
//! Invariants every parse function upholds:
//! - Tokens are emitted in source order and cover the input exactly once
//!   (losslessness).
//! - Every loop consumes at least one whole `char` per iteration, and nothing
//!   is ever sliced off a char boundary (no panics on any input).
//! - Recursion only happens through constructs that call
//!   [`Parser::with_nested`] (command substitutions, array indexes, braced
//!   words re-parsed as nested scripts or expressions, and parentheses and
//!   function calls inside expressions), so nesting is bounded by
//!   [`MAX_DEPTH`] and deep input cannot overflow the stack.
//! - The tree's height is bounded too, because rowan drops trees
//!   recursively. Expression operator chains are parsed iteratively, but
//!   every operator node counts toward [`MAX_DEPTH`] (see `expr.rs`).

mod expr;
mod list;
mod script;
mod word;

use rowan::{GreenNode, GreenNodeBuilder, TextRange, TextSize};

use crate::classify::{ArgClassifier, Dialect};
use crate::scan::continuation_len;
use crate::syntax_kind::SyntaxKind;
use crate::{SyntaxNode, saturate};

/// The deepest nesting of command substitutions, array indexes and nested
/// scripts the parser descends into. One more level reports
/// `nesting too deep` and leaves the rest of the enclosing bound unparsed.
pub const MAX_DEPTH: usize = 256;

/// The result of parsing a Tcl source text.
#[derive(Debug, Clone)]
pub struct Parse {
    green: GreenNode,
    errors: Vec<SyntaxError>,
}

impl Parse {
    /// The root `SCRIPT` node of the lossless syntax tree.
    #[must_use]
    pub fn syntax_node(&self) -> SyntaxNode {
        SyntaxNode::new_root(self.green.clone())
    }

    /// Syntax errors found while parsing, in source order: sorted by start
    /// offset, then end offset, with ties kept in the order they were found.
    #[must_use]
    pub fn errors(&self) -> &[SyntaxError] {
        &self.errors
    }
}

/// A syntax error, located by byte range in the source text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyntaxError {
    /// The sub-language the error was found in.
    pub kind: SyntaxErrorKind,
    /// The bytes the error covers.
    pub range: TextRange,
    /// The message, in Tcl's own wording where Tcl has one.
    pub message: String,
}

/// Which sub-language a [`SyntaxError`] was found in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyntaxErrorKind {
    /// A script: commands, words and substitutions.
    Script,
    /// An expression.
    Expr,
    /// A list, a parameter list or a `switch` arm list.
    List,
}

/// Parse `text` as a Tcl script, using `classifier` to decide which command
/// arguments are nested scripts, expressions or lists.
pub fn parse(text: &str, classifier: &dyn ArgClassifier) -> Parse {
    let mut p = Parser::new(text, classifier);
    p.start(SyntaxKind::SCRIPT);
    p.parse_script_body(text.len(), false);
    // The top-level script loop only stops at the end of its bound, so this
    // never fires; it is a belt-and-braces guard for losslessness.
    if p.pos < text.len() {
        p.token_to(SyntaxKind::ERROR, text.len());
    }
    p.finish();
    let green = build_tree(text, &p.events);
    // Nested re-parses run after the rest of their command, so their errors
    // arrive out of order.
    let mut errors = p.errors;
    errors.sort_by_key(|e| (e.range.start(), e.range.end()));
    Parse { green, errors }
}

/// One step of the parse, replayed by [`build_tree`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Event {
    /// Open a node of the given kind.
    Start(SyntaxKind),
    /// A token of the given kind spanning the next `len` bytes of the text.
    Token(SyntaxKind, u32 /* byte len */),
    /// Close the most recently opened node.
    Finish,
}

/// Parser state shared by the script, command and word parsers.
pub(crate) struct Parser<'t> {
    pub(crate) text: &'t str,
    /// Current byte offset into `text`; always on a char boundary.
    pub(crate) pos: usize,
    /// The event sink currently being written. Commands and words swap in a
    /// fresh buffer while they are parsed (see `script.rs`).
    pub(crate) events: Vec<Event>,
    pub(crate) errors: Vec<SyntaxError>,
    pub(crate) classifier: &'t dyn ArgClassifier,
    /// The dialect of the script being parsed; commands are classified with
    /// it. Nested constructs set it and restore it afterwards.
    pub(crate) dialect: Dialect,
    /// Number of nested levels entered through [`Parser::with_nested`].
    pub(crate) depth: usize,
    /// The highest `depth` reached since the expression parser last reset
    /// it; the expression parser uses it to measure subtree heights.
    pub(crate) peak: usize,
    /// The sub-language errors are currently reported in (see
    /// [`Parser::with_error_kind`]).
    error_kind: SyntaxErrorKind,
    /// Where the most recent `nesting too deep` cut-off ended. A construct
    /// that ends here without its closer was cut short rather than left
    /// unclosed, so [`Parser::missing_closer`] does not report it.
    cutoff_end: Option<usize>,
}

impl<'t> Parser<'t> {
    fn new(text: &'t str, classifier: &'t dyn ArgClassifier) -> Self {
        Parser {
            text,
            pos: 0,
            events: Vec::new(),
            errors: Vec::new(),
            classifier,
            dialect: Dialect::Tcl,
            depth: 0,
            peak: 0,
            error_kind: SyntaxErrorKind::Script,
            cutoff_end: None,
        }
    }

    /// The unparsed text from the current position up to `bound`.
    pub(crate) fn rest(&self, bound: usize) -> &'t str {
        self.text.get(self.pos..bound).unwrap_or("")
    }

    /// The next char before `bound`, if any.
    pub(crate) fn peek(&self, bound: usize) -> Option<char> {
        self.rest(bound).chars().next()
    }

    /// Whether the text at the current position (before `bound`) starts
    /// with `s`.
    pub(crate) fn at(&self, bound: usize, s: &str) -> bool {
        self.rest(bound).starts_with(s)
    }

    /// Emit a token of `kind` covering `self.pos..end`, and move to `end`.
    pub(crate) fn token_to(&mut self, kind: SyntaxKind, end: usize) {
        debug_assert!(end > self.pos, "empty {kind:?} token at {}", self.pos);
        self.events
            .push(Event::Token(kind, saturate(end - self.pos)));
        self.pos = end;
    }

    /// Emit a token of `kind` covering the next `len` bytes.
    pub(crate) fn token(&mut self, kind: SyntaxKind, len: usize) {
        self.token_to(kind, self.pos + len);
    }

    pub(crate) fn start(&mut self, kind: SyntaxKind) {
        self.events.push(Event::Start(kind));
    }

    pub(crate) fn finish(&mut self) {
        self.events.push(Event::Finish);
    }

    /// Record a syntax error over `range`, in the current sub-language.
    pub(crate) fn error(&mut self, range: TextRange, message: &str) {
        self.errors.push(SyntaxError {
            kind: self.error_kind,
            range,
            message: message.to_string(),
        });
    }

    /// Run `f` with errors reported as `kind`: a nested script, expression
    /// or list reports its own errors in its own sub-language, also when it
    /// sits inside another one.
    pub(crate) fn with_error_kind(&mut self, kind: SyntaxErrorKind, f: impl FnOnce(&mut Self)) {
        let saved = std::mem::replace(&mut self.error_kind, kind);
        f(self);
        self.error_kind = saved;
    }

    /// Report that the construct opened at `opener` has no closer, unless it
    /// only lacks one because a `nesting too deep` cut-off inside it consumed
    /// the rest of the bound (its closer may well be there, unparsed).
    ///
    /// An unclosed quote, bracket or brace is a script error even inside an
    /// expression: only the expression grammar's own mistakes are `Expr`.
    pub(crate) fn missing_closer(&mut self, opener: TextRange, message: &str) {
        if self.cutoff_end != Some(self.pos) {
            let kind = match self.error_kind {
                SyntaxErrorKind::Expr => SyntaxErrorKind::Script,
                kind => kind,
            };
            self.with_error_kind(kind, |p| p.error(opener, message));
        }
    }

    /// Parse one more nesting level, for the construct opened at `opener`
    /// whose contents start at the current position and end by `bound`:
    /// run `contents` one level deeper.
    ///
    /// When the level would exceed [`MAX_DEPTH`], `contents` is not run:
    /// instead it reports `nesting too deep` at `opener` and emits the rest
    /// of the bound as one `TEXT` token (none if it is empty).
    pub(crate) fn with_nested(
        &mut self,
        opener: TextRange,
        bound: usize,
        contents: impl FnOnce(&mut Self),
    ) {
        if self.depth >= MAX_DEPTH {
            self.cut_off(opener, bound);
            return;
        }
        self.depth += 1;
        self.peak = self.peak.max(self.depth);
        contents(self);
        self.depth -= 1;
    }

    /// Report `nesting too deep` at `opener` and emit the rest of the bound
    /// as one `TEXT` token (none if it is empty).
    pub(crate) fn cut_off(&mut self, opener: TextRange, bound: usize) {
        self.error(opener, "nesting too deep");
        if bound > self.pos {
            self.token_to(SyntaxKind::TEXT, bound);
        }
        self.cutoff_end = Some(self.pos);
    }
}

/// The `TextRange` of byte offsets `start..end`.
pub(crate) fn text_range(start: usize, end: usize) -> TextRange {
    TextRange::new(TextSize::new(saturate(start)), TextSize::new(saturate(end)))
}

/// Whether `s` (the text right after a word, or after a `{*}` prefix) starts
/// at a point where a word may end: the end of the bound, whitespace, a
/// newline, `;`, a continuation, or `]` when inside a command substitution.
pub(crate) fn ends_word(s: &str, in_bracket: bool) -> bool {
    match s.chars().next() {
        None | Some('\n' | ';') => true,
        Some(']') => in_bracket,
        Some('\\') => continuation_len(s).is_some(),
        Some(c) => is_tcl_space(c),
    }
}

/// Tcl's word-separating whitespace (newline is handled separately).
pub(crate) fn is_tcl_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\r' | '\x0b' | '\x0c')
}

/// Replay `events` into a green tree, slicing `text` by token lengths.
fn build_tree(text: &str, events: &[Event]) -> GreenNode {
    let mut builder = GreenNodeBuilder::new();
    let mut offset = 0usize;
    for event in events {
        match *event {
            Event::Start(kind) => builder.start_node(kind.into()),
            Event::Token(kind, len) => {
                let end = offset + len as usize;
                debug_assert!(text.get(offset..end).is_some(), "bad token slice");
                builder.token(kind.into(), text.get(offset..end).unwrap_or(""));
                offset = end;
            }
            Event::Finish => builder.finish_node(),
        }
    }
    debug_assert_eq!(offset, text.len(), "events do not cover the text");
    builder.finish()
}

//! The expression sub-language (`expr`, and the conditions of `if`,
//! `while`, …): a Pratt parser over a small on-the-fly lexer.
//!
//! Precedence levels, lowest first: `?:` (right-associative), `||`, `&&`,
//! `|`, `^`, `&`, then `== != eq ne in ni` as ONE left-associative level,
//! `< > <= >=`, `<< >>`, `+ -`, `* / %`, `**` (right-associative), then the
//! unary `- + ~ !`.
//!
//! The equality family deliberately follows what Tcl 8.6.14 does rather
//! than the man page, which lists `eq ne`, `in ni` and `== !=` as separate
//! groups: in tclsh, `"a" eq "a" == 1`, `2 in {2} eq 1` and
//! `"b" in {b} == 1` are all 1, which only one shared left-associative
//! level gives.
//!
//! Operator chains are parsed iteratively, with an explicit stack of open
//! operator nodes. A binary or ternary node starts before its left operand,
//! which is already in the event stream when the operator is seen; instead
//! of inserting a `Start` event there, the parser records the position in
//! [`ExprCx::starts`] and [`materialize`] merges the starts in at the end.
//! Unary chains are iterative too, so only parentheses and function calls
//! recurse, through [`Parser::with_nested`].
//!
//! Depth. Rowan drops a tree recursively, so the tree's height must stay
//! bounded even where parsing is iterative. Every operator node counts as
//! one nesting level toward [`MAX_DEPTH`]:
//! - a unary operator, or the right operand of a binary operator or a `?`
//!   / `:` branch, sits one level deeper (`Parser::depth`);
//! - wrapping a left operand in a new binary or ternary node pushes
//!   everything in it one level deeper after the fact. Each stack frame
//!   tracks the deepest level used by its subtree ([`Frame::peak`],
//!   measured through `Parser::peak`), and the wrap is refused once that
//!   would pass [`MAX_DEPTH`].
//!
//! Past the limit the parser reports `nesting too deep` at the operator, and
//! the rest of the bound becomes one `TEXT` token, as with
//! [`Parser::with_nested`].
//!
//! On the first expression error the parser records it, emits the rest of
//! the interior as one `ERROR` token, and stops.

use rowan::TextRange;

use super::{Event, MAX_DEPTH, Parser, is_tcl_space, text_range};
use crate::scan::{continuation_len, var_follows};
use crate::syntax_kind::SyntaxKind;

/// The kind of the next lexeme.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Lex {
    /// The end of the expression's bound.
    End,
    Number,
    Ident,
    /// An operator: its `(left, right)` binding powers when it is binary,
    /// and whether it can be unary.
    Op {
        binary: Option<(u8, u8)>,
        unary: bool,
    },
    Question,
    Colon,
    LParen,
    RParen,
    Comma,
    /// A `$` that starts a variable substitution.
    Var,
    LBracket,
    Quote,
    LBrace,
    /// A char that starts no lexeme.
    Invalid(char),
}

/// The next lexeme: its kind, start offset and byte length.
#[derive(Debug, Clone, Copy)]
struct Lexeme {
    kind: Lex,
    start: usize,
    len: usize,
}

impl Lexeme {
    fn range(&self) -> TextRange {
        text_range(self.start, self.start + self.len)
    }
}

/// What precedes an operand, for the error reported when it is missing.
#[derive(Debug, Clone, Copy)]
enum Ctx {
    /// The start of the whole expression.
    Start,
    /// A unary or binary operator, `?` or `:`.
    Op(TextRange),
    /// The `(` of a parenthesized subexpression.
    Paren(TextRange),
    /// The `(` of a function call.
    FuncOpen(TextRange),
    /// A `,` between function arguments.
    FuncComma(TextRange),
}

/// State shared by one expression parse.
struct ExprCx {
    /// The end of the braced word's interior.
    bound: usize,
    /// Deferred `Start` events: (index in the expression's event buffer,
    /// node kind), in the order they were recorded.
    starts: Vec<(usize, SyntaxKind)>,
    /// Whether an error (or a depth cut-off) ended the parse.
    failed: bool,
}

/// How an open level of the operator stack is closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Close {
    /// The outermost level of [`Parser::expr`]; no node of its own.
    Top,
    /// The right operand of a binary operator.
    Binary,
    /// The branch between `?` (at the given range) and `:`.
    TernaryThen(TextRange),
    /// The branch after `:`.
    TernaryElse,
}

/// One level of the operator stack.
#[derive(Debug, Clone, Copy)]
struct Frame {
    /// Event index where the level's first operand starts: the start of any
    /// operator node that takes it as its left operand.
    cp: usize,
    /// Operators binding less tightly than this end the level.
    min_bp: u8,
    close: Close,
    /// The deepest nesting level used by the level's subtree so far.
    peak: usize,
}

/// Binding powers of a left-associative operator of precedence `p`.
const fn left(p: u8) -> (u8, u8) {
    (2 * p, 2 * p + 1)
}

/// Binding powers of a right-associative operator of precedence `p`.
const fn right(p: u8) -> (u8, u8) {
    (2 * p + 1, 2 * p)
}

/// Precedence of `== != eq ne in ni`: one shared level, as in tclsh 8.6.14.
const EQUALITY: u8 = 7;

/// Binding powers of `?` (precedence 1, right-associative).
const TERNARY: (u8, u8) = right(1);

impl Parser<'_> {
    /// Parse the interior of a braced word (spanning `word`) as an
    /// expression, up to `bound`, into the current `EXPR` node.
    pub(crate) fn parse_expr_body(&mut self, bound: usize, word: TextRange) {
        let outer = std::mem::take(&mut self.events);
        let mut cx = ExprCx {
            bound,
            starts: Vec::new(),
            failed: false,
        };
        if self.peek_lex(bound, false).kind == Lex::End {
            self.error(word, "empty expression");
        } else {
            self.expr(&mut cx, Ctx::Start);
            if !cx.failed {
                let next = self.peek_lex(bound, true);
                if next.kind != Lex::End {
                    self.operator_error(&mut cx, next);
                }
            }
        }
        self.eat_trivia(bound);
        let events = std::mem::replace(&mut self.events, outer);
        materialize(events, cx.starts, &mut self.events);
    }

    /// Parse one full expression (any operator may join it), stopping before
    /// the first lexeme that cannot continue it, which is left for the
    /// caller. `ctx` is what precedes its first operand. On return,
    /// `self.peak` covers the deepest level the expression used.
    fn expr(&mut self, cx: &mut ExprCx, mut ctx: Ctx) {
        let entry_peak = self.peak;
        let mut stack: Vec<Frame> = Vec::new();
        let mut cur = Frame {
            cp: 0,
            min_bp: 0,
            close: Close::Top,
            peak: self.depth,
        };
        'operand: loop {
            self.eat_trivia(cx.bound);
            cur.cp = self.events.len();
            self.peak = self.depth;
            self.operand(cx, ctx);
            cur.peak = self.peak;
            loop {
                if cx.failed {
                    break 'operand;
                }
                let next = self.peek_lex(cx.bound, true);
                let operator = match next.kind {
                    Lex::Op {
                        binary: Some(bp), ..
                    } => Some((bp, SyntaxKind::BINARY_EXPR)),
                    Lex::Question => Some((TERNARY, SyntaxKind::TERNARY_EXPR)),
                    _ => None,
                };
                if let Some(((left_bp, right_bp), node)) = operator
                    && left_bp >= cur.min_bp
                {
                    // The new node pushes its left operand one level
                    // deeper.
                    if cur.peak >= MAX_DEPTH {
                        self.cut_off(next.range(), cx.bound);
                        cx.failed = true;
                        break 'operand;
                    }
                    cur.peak += 1;
                    cx.starts.push((cur.cp, node));
                    self.eat_trivia(cx.bound);
                    self.token(SyntaxKind::OP, next.len);
                    let (min_bp, close) = if node == SyntaxKind::TERNARY_EXPR {
                        (0, Close::TernaryThen(next.range()))
                    } else {
                        (right_bp, Close::Binary)
                    };
                    stack.push(cur);
                    self.depth += 1;
                    cur = Frame {
                        cp: 0,
                        min_bp,
                        close,
                        peak: self.depth,
                    };
                    ctx = Ctx::Op(next.range());
                    continue 'operand;
                }
                match cur.close {
                    Close::Top => break 'operand,
                    Close::Binary | Close::TernaryElse => {
                        // Every non-top level has a parent; if not, the
                        // unwind below closes this one.
                        let Some(mut parent) = stack.pop() else {
                            break 'operand;
                        };
                        self.finish();
                        self.depth -= 1;
                        parent.peak = parent.peak.max(cur.peak);
                        cur = parent;
                    }
                    Close::TernaryThen(question) => match next.kind {
                        Lex::Colon => {
                            if let Some(parent) = stack.last_mut() {
                                parent.peak = parent.peak.max(cur.peak);
                            }
                            self.eat_trivia(cx.bound);
                            self.token(SyntaxKind::OP, next.len);
                            cur = Frame {
                                cp: 0,
                                min_bp: TERNARY.1,
                                close: Close::TernaryElse,
                                peak: self.depth,
                            };
                            ctx = Ctx::Op(next.range());
                            continue 'operand;
                        }
                        Lex::End | Lex::RParen | Lex::Comma => {
                            self.expr_fail(cx, question, "missing operator \":\"");
                        }
                        _ => self.operator_error(cx, next),
                    },
                }
            }
        }
        // Close every node still open (only after a failure), and report the
        // deepest level used.
        let mut peak = entry_peak;
        for frame in stack.iter().chain(std::iter::once(&cur)) {
            peak = peak.max(frame.peak);
            if frame.close != Close::Top {
                self.finish();
                self.depth -= 1;
            }
        }
        self.peak = peak;
    }

    /// Parse an operand: any unary operators, each one level deeper, then a
    /// primary.
    fn operand(&mut self, cx: &mut ExprCx, mut ctx: Ctx) {
        let mut unary = 0usize;
        loop {
            let next = self.peek_lex(cx.bound, false);
            if !matches!(next.kind, Lex::Op { unary: true, .. }) {
                break;
            }
            if self.depth >= MAX_DEPTH {
                self.cut_off(next.range(), cx.bound);
                cx.failed = true;
                break;
            }
            self.eat_trivia(cx.bound);
            self.start(SyntaxKind::UNARY_EXPR);
            self.token(SyntaxKind::OP, next.len);
            unary += 1;
            self.depth += 1;
            self.peak = self.peak.max(self.depth);
            ctx = Ctx::Op(next.range());
        }
        if !cx.failed {
            self.primary(cx, ctx);
        }
        for _ in 0..unary {
            self.finish();
        }
        self.depth -= unary;
    }

    /// Parse a number, identifier, function call, substitution, quoted or
    /// braced word, or parenthesized subexpression.
    fn primary(&mut self, cx: &mut ExprCx, ctx: Ctx) {
        let bound = cx.bound;
        let next = self.peek_lex(bound, false);
        match next.kind {
            Lex::Number => {
                self.eat_trivia(bound);
                self.token(SyntaxKind::NUMBER, next.len);
            }
            Lex::Ident => {
                self.eat_trivia(bound);
                let after = self.trivia_end(next.start + next.len, bound);
                if self
                    .text
                    .get(after..bound)
                    .is_some_and(|s| s.starts_with('('))
                {
                    self.func_call(cx, next.len);
                } else {
                    self.token(SyntaxKind::IDENT, next.len);
                }
            }
            // An unclosed substitution or word ran to the end of the bound
            // and reported its own error (or was cut off): that is the
            // expression's first error, so nothing more is reported.
            Lex::Var => {
                self.eat_trivia(bound);
                cx.failed |= !self.var_subst(bound);
            }
            Lex::LBracket => {
                self.eat_trivia(bound);
                cx.failed |= !self.cmd_subst(bound);
            }
            Lex::Quote => {
                self.eat_trivia(bound);
                self.start(SyntaxKind::QUOTED_WORD);
                cx.failed |= !self.quoted_body(bound);
                self.finish();
            }
            Lex::LBrace => {
                self.eat_trivia(bound);
                self.start(SyntaxKind::BRACED_WORD);
                let interior = self.braced_body(bound);
                cx.failed |= self.pos == usize::from(interior.end());
                self.finish();
            }
            Lex::LParen => {
                self.eat_trivia(bound);
                self.paren(cx, next.range());
            }
            Lex::Invalid(c) => self.expr_fail(cx, next.range(), &invalid_char(c)),
            _ => self.operand_error(cx, ctx, next),
        }
    }

    /// Parse `( … )` starting at the `(` at `open`, one nesting level deeper.
    fn paren(&mut self, cx: &mut ExprCx, open: TextRange) {
        self.start(SyntaxKind::PAREN_EXPR);
        self.token(SyntaxKind::L_PAREN, 1);
        let mut ran = false;
        self.with_nested(open, cx.bound, |p| {
            ran = true;
            p.expr(cx, Ctx::Paren(open));
            if cx.failed {
                return;
            }
            let next = p.peek_lex(cx.bound, true);
            match next.kind {
                Lex::RParen => {
                    p.eat_trivia(cx.bound);
                    p.token(SyntaxKind::R_PAREN, 1);
                }
                Lex::End => p.expr_fail(cx, open, "unbalanced open paren"),
                _ => p.operator_error(cx, next),
            }
        });
        // A depth cut-off already reported its error and covered the rest of
        // the bound.
        if !ran {
            cx.failed = true;
        }
        self.finish();
    }

    /// Parse a function call whose `name_len`-byte name is at the current
    /// position and is followed (after trivia) by `(`. The arguments are one
    /// nesting level deeper.
    fn func_call(&mut self, cx: &mut ExprCx, name_len: usize) {
        self.start(SyntaxKind::FUNC_CALL);
        self.token(SyntaxKind::IDENT, name_len);
        self.eat_trivia(cx.bound);
        let open = text_range(self.pos, self.pos + 1);
        self.token(SyntaxKind::L_PAREN, 1);
        let mut ran = false;
        self.with_nested(open, cx.bound, |p| {
            ran = true;
            p.func_args(cx, open);
        });
        if !ran {
            cx.failed = true;
        }
        self.finish();
    }

    /// Parse a function's comma-separated arguments and its `)`.
    fn func_args(&mut self, cx: &mut ExprCx, open: TextRange) {
        if self.peek_lex(cx.bound, false).kind == Lex::RParen {
            self.eat_trivia(cx.bound);
            self.token(SyntaxKind::R_PAREN, 1);
            return;
        }
        let mut ctx = Ctx::FuncOpen(open);
        loop {
            self.expr(cx, ctx);
            if cx.failed {
                return;
            }
            let next = self.peek_lex(cx.bound, true);
            match next.kind {
                Lex::Comma => {
                    self.eat_trivia(cx.bound);
                    self.token(SyntaxKind::COMMA, 1);
                    ctx = Ctx::FuncComma(next.range());
                }
                Lex::RParen => {
                    self.eat_trivia(cx.bound);
                    self.token(SyntaxKind::R_PAREN, 1);
                    return;
                }
                Lex::End => return self.expr_fail(cx, open, "unbalanced open paren"),
                _ => return self.operator_error(cx, next),
            }
        }
    }

    /// Report a missing operand: `next` (which starts no operand) is where
    /// one was expected, after `ctx`.
    fn operand_error(&mut self, cx: &mut ExprCx, ctx: Ctx, next: Lexeme) {
        let (range, message) = match (next.kind, ctx) {
            (Lex::End, Ctx::Paren(open) | Ctx::FuncOpen(open)) => (open, "unbalanced open paren"),
            // As in Tcl 8.6: a first argument missing before `,`, or a later
            // one missing before `)` or at the end, is a missing function
            // argument; one between two commas (`max(1,,2)`) is a missing
            // operand, at the second comma (the fallback arm below).
            (Lex::RParen | Lex::Comma, Ctx::FuncOpen(at))
            | (Lex::End | Lex::RParen, Ctx::FuncComma(at)) => (at, "missing function argument"),
            (Lex::RParen, Ctx::Paren(open)) => (
                text_range(usize::from(open.start()), next.start + 1),
                "empty subexpression",
            ),
            (Lex::RParen, Ctx::Start) => (next.range(), "unbalanced close paren"),
            (_, Ctx::Op(op)) => (op, "missing operand"),
            _ => (next.range(), "missing operand"),
        };
        self.expr_fail(cx, range, message);
    }

    /// Report `next`, found where an operator (or the end) was expected.
    fn operator_error(&mut self, cx: &mut ExprCx, next: Lexeme) {
        let message = match next.kind {
            Lex::RParen => "unbalanced close paren".to_string(),
            Lex::Colon => "unexpected operator \":\" without preceding \"?\"".to_string(),
            Lex::Comma => "unexpected \",\" outside function argument list".to_string(),
            Lex::Invalid(c) => invalid_char(c),
            _ => "missing operator".to_string(),
        };
        self.expr_fail(cx, next.range(), &message);
    }

    /// Record the expression's first error and end the parse: the rest of
    /// the interior (after any trivia) becomes one `ERROR` token.
    fn expr_fail(&mut self, cx: &mut ExprCx, range: TextRange, message: &str) {
        self.error(range, message);
        self.eat_trivia(cx.bound);
        if self.pos < cx.bound {
            self.token_to(SyntaxKind::ERROR, cx.bound);
        }
        cx.failed = true;
    }

    /// The next lexeme after any trivia, without consuming anything. With
    /// `operator`, the words `eq ne in ni` lex as operators.
    fn peek_lex(&self, bound: usize, operator: bool) -> Lexeme {
        let start = self.trivia_end(self.pos, bound);
        let (kind, len) = lex(self.text.get(start..bound).unwrap_or(""), operator);
        Lexeme { kind, start, len }
    }

    /// The offset after the trivia (whitespace, newlines, continuations)
    /// that starts at `from`.
    fn trivia_end(&self, from: usize, bound: usize) -> usize {
        let mut end = from;
        loop {
            let rest = self.text.get(end..bound).unwrap_or("");
            match rest.chars().next() {
                // All whitespace chars are ASCII, one byte each.
                Some(c) if c == '\n' || is_tcl_space(c) => end += 1,
                Some('\\') => match continuation_len(rest) {
                    Some(len) => end += len,
                    None => return end,
                },
                _ => return end,
            }
        }
    }

    /// Emit the trivia at the current position as `WHITESPACE`, `NEWLINE`
    /// and `CONTINUATION` tokens.
    fn eat_trivia(&mut self, bound: usize) {
        loop {
            let rest = self.rest(bound);
            match rest.chars().next() {
                Some('\n') => self.token(SyntaxKind::NEWLINE, 1),
                Some(c) if is_tcl_space(c) => {
                    let len = rest.find(|c| !is_tcl_space(c)).unwrap_or(rest.len());
                    self.token(SyntaxKind::WHITESPACE, len);
                }
                Some('\\') => match continuation_len(rest) {
                    Some(len) => self.token(SyntaxKind::CONTINUATION, len),
                    None => return,
                },
                _ => return,
            }
        }
    }
}

/// The error for a char that starts no lexeme, worded as Tcl 8.6 words it
/// (a lone `=` is the start of an `==` that was never finished).
fn invalid_char(c: char) -> String {
    if c == '=' {
        "incomplete operator \"=\"".to_string()
    } else {
        format!("invalid character \"{c}\"")
    }
}

/// Lex the lexeme at the start of `s` (which starts with no trivia); return
/// its kind and byte length (0 at the end). Multi-char operators match
/// first. With `operator`, `eq ne in ni` not followed by a letter are
/// operators (as in Tcl 8.6, so `$a eq1` is `$a eq 1`).
fn lex(s: &str, operator: bool) -> (Lex, usize) {
    let binary = |p: u8, len: usize| {
        (
            Lex::Op {
                binary: Some(left(p)),
                unary: false,
            },
            len,
        )
    };
    let Some(c) = s.chars().next() else {
        return (Lex::End, 0);
    };
    match s.get(..2).unwrap_or("") {
        "**" => {
            return (
                Lex::Op {
                    binary: Some(right(12)),
                    unary: false,
                },
                2,
            );
        }
        "<<" | ">>" => return binary(9, 2),
        "<=" | ">=" => return binary(8, 2),
        "==" | "!=" => return binary(EQUALITY, 2),
        "&&" => return binary(3, 2),
        "||" => return binary(2, 2),
        "eq" | "ne" | "in" | "ni" if operator => {
            let letter_follows = s[2..].starts_with(|c: char| c.is_ascii_alphabetic());
            if !letter_follows {
                return binary(EQUALITY, 2);
            }
        }
        _ => {}
    }
    let kind = match c {
        '*' | '/' | '%' => return binary(11, 1),
        '+' | '-' => Lex::Op {
            binary: Some(left(10)),
            unary: true,
        },
        '<' | '>' => return binary(8, 1),
        '&' => return binary(6, 1),
        '^' => return binary(5, 1),
        '|' => return binary(4, 1),
        '~' | '!' => Lex::Op {
            binary: None,
            unary: true,
        },
        '?' => Lex::Question,
        ':' => Lex::Colon,
        '(' => Lex::LParen,
        ')' => Lex::RParen,
        ',' => Lex::Comma,
        '[' => Lex::LBracket,
        '"' => Lex::Quote,
        '{' => Lex::LBrace,
        '$' if var_follows(&s[1..]) => Lex::Var,
        _ => {
            if let Some(len) = number_len(s) {
                return (Lex::Number, len);
            }
            if c.is_ascii_alphabetic() || c == '_' {
                let len = s
                    .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                    .unwrap_or(s.len());
                return (Lex::Ident, len);
            }
            return (Lex::Invalid(c), c.len_utf8());
        }
    };
    (kind, 1)
}

/// Byte length of the number at the start of `s`, if any: `0x`/`0o`/`0b`
/// plus at least one digit of that radix, or decimal digits with an
/// optional fraction (`1.`, `.5`, `1.5`) and exponent (`e`, an optional sign,
/// and at least one digit). Numeric validity (such as `08`) is not checked.
fn number_len(s: &str) -> Option<usize> {
    let b = s.as_bytes();
    let digits = |from: usize, radix: u32| {
        b.get(from..)
            .unwrap_or(&[])
            .iter()
            .take_while(|&&d| char::from(d).is_digit(radix))
            .count()
    };
    if b.first() == Some(&b'0') {
        let radix = match b.get(1) {
            Some(b'x' | b'X') => 16,
            Some(b'o' | b'O') => 8,
            Some(b'b' | b'B') => 2,
            _ => 0,
        };
        if radix != 0 {
            let count = digits(2, radix);
            if count > 0 {
                return Some(2 + count);
            }
        }
    }
    let int = digits(0, 10);
    let mut len = int;
    if b.get(len) == Some(&b'.') {
        let frac = digits(len + 1, 10);
        if int + frac > 0 {
            len += 1 + frac;
        }
    }
    if len == 0 {
        return None;
    }
    if matches!(b.get(len), Some(b'e' | b'E')) {
        let mut exp = len + 1;
        if matches!(b.get(exp), Some(b'+' | b'-')) {
            exp += 1;
        }
        let count = digits(exp, 10);
        if count > 0 {
            len = exp + count;
        }
    }
    Some(len)
}

/// Append `events` to `out`, opening the deferred `starts` in place: each
/// right before the event at its index. When several open at one index, a
/// later one wraps the earlier ones, so it opens first.
fn materialize(events: Vec<Event>, starts: Vec<(usize, SyntaxKind)>, out: &mut Vec<Event>) {
    let mut starts: Vec<(usize, usize, SyntaxKind)> = starts
        .into_iter()
        .enumerate()
        .map(|(seq, (at, kind))| (at, seq, kind))
        .collect();
    starts.sort_unstable_by_key(|&(at, seq, _)| (at, std::cmp::Reverse(seq)));
    out.reserve(events.len() + starts.len());
    let mut pending = starts.into_iter().peekable();
    for (i, event) in events.into_iter().enumerate() {
        while let Some((_, _, kind)) = pending.next_if(|&(at, _, _)| at == i) {
            out.push(Event::Start(kind));
        }
        out.push(event);
    }
    // Every deferred start precedes an operand that produced events.
    debug_assert!(pending.next().is_none(), "deferred start past the end");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers() {
        for (s, len) in [
            ("0x1F+", Some(4)),
            ("0x", Some(1)),
            ("0b102", Some(4)),
            ("0o17", Some(4)),
            ("1.5e3e", Some(5)),
            ("1.", Some(2)),
            (".5", Some(2)),
            (".", None),
            (".e1", None),
            ("1e+", Some(1)),
            ("1E-5", Some(4)),
            ("08", Some(2)),
            ("2eq", Some(1)),
            ("1.5.5", Some(3)),
            ("x", None),
        ] {
            assert_eq!(number_len(s), len, "{s:?}");
        }
    }

    #[test]
    fn word_operators_only_in_operator_position() {
        assert!(matches!(lex("eq 1", true), (Lex::Op { .. }, 2)));
        assert!(matches!(lex("eq1", true), (Lex::Op { .. }, 2)));
        assert_eq!(lex("eqx", true), (Lex::Ident, 3));
        assert_eq!(lex("eq 1", false), (Lex::Ident, 2));
        assert_eq!(lex("in(1)", false), (Lex::Ident, 2));
    }

    #[test]
    fn longest_operator_first() {
        assert_eq!(
            lex("**2", false).0,
            Lex::Op {
                binary: Some(right(12)),
                unary: false
            }
        );
        assert_eq!(lex("!=", false).1, 2);
        assert_eq!(
            lex("!x", false),
            (
                Lex::Op {
                    binary: None,
                    unary: true
                },
                1
            )
        );
        assert_eq!(lex("$ ", false), (Lex::Invalid('$'), 1));
        assert_eq!(lex("é", false), (Lex::Invalid('é'), 2));
    }
}

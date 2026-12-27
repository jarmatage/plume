//! Lines longer than the limit: where to break them.
//!
//! [`breaks`] finds the places in a formatted text, and [`crate::format`]
//! puts line breaks there and formats again, until no line has a break left
//! to make. The formatter keeps the breaks it is given, so formatting the
//! result again changes nothing.
//!
//! A line gets the breaks of the first rule that gives it any:
//!
//! 1. The outermost script bodies and arm lists that open and close on it
//!    are opened, one command or arm to a line.
//! 2. A command with two or more options and no script body is broken
//!    before each option.
//! 3. The line is filled: broken before the first word that crosses the
//!    limit if the word then fits on a line of its own, else inside it by
//!    rules 2 and 3, else before it if that shortens the line by an indent.
//!    An expression is broken before each `&&` and `||` of its outermost
//!    level, else inside the operand that crosses, else before that
//!    operand's operator. A function call is an operand that is broken
//!    inside only if it doesn't fit after its operator: before its `&&` and
//!    `||` if that is enough, else it is filled, broken after a `,` like a
//!    command between its words.
//!
//! Breaks are made only where they change no value and shorten the longest
//! piece. What is long but has no such place stays long: comments, strings,
//! braced data, scripts given to `after`, and lines under a `noqa`.

use std::collections::{HashMap, HashSet};

use plume_analysis::{calls_after, parse_source};
use plume_signatures::Registry;
use plume_syntax::{SyntaxElement, SyntaxKind, SyntaxNode, TextRange, TextSize};

use crate::expr;
use crate::kept::Kept;
use crate::printer::{INDENT, Levels};

/// The kind of a line break to make.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Break {
    /// A backslash-newline, between two words.
    Continuation,
    /// A newline, in an expression, a script or an arm list.
    Newline,
}

/// `text` with `breaks`, which are in order, put in.
pub(crate) fn insert(text: &str, breaks: &[(TextSize, Break)]) -> String {
    let mut out = String::with_capacity(text.len() + 2 * breaks.len());
    let mut done = 0;
    for &(at, kind) in breaks {
        let at = usize::from(at);
        out.push_str(&text[done..at]);
        out.push_str(match kind {
            Break::Continuation => "\\\n",
            Break::Newline => "\n",
        });
        done = at;
    }
    out.push_str(&text[done..]);
    out
}

/// The breaks to make in `text`, a formatted text whose lines and openers
/// have `levels`, in order: those of every line over `limit` chars.
pub(crate) fn breaks(
    text: &str,
    levels: &Levels,
    registry: &Registry,
    limit: usize,
) -> Vec<(TextSize, Break)> {
    // `line-length` counts chars, and leaves lines with a URL alone.
    let long =
        |line: &str| line.len() > limit && line.chars().count() > limit && !line.contains("://");
    if !text.split('\n').any(long) {
        return Vec::new();
    }
    let parsed = parse_source(text, registry).parse;
    let root = parsed.syntax_node();
    let mut cx = Cx {
        levels,
        limit,
        failed: expr::failed(&root, parsed.errors()),
        facts: HashMap::new(),
    };
    let kept = Kept::of(&root);
    let silenced = silenced(&root, text);
    let mut out = Vec::new();
    let mut start = 0;
    for (number, line) in text.split('\n').enumerate() {
        let range = TextRange::at(size(start), size(line.len()));
        // A region that ends a script ends just before the closer.
        let indent = line.len() - line.trim_start_matches([' ', '\t']).len();
        let first = TextRange::at(size(start + indent), size(1));
        start += line.len() + 1;
        if long(line)
            && !kept.covers(first)
            && !silenced.iter().any(|s| s.intersect(range).is_some())
            && let Some(level) = levels.of_line(number)
        {
            line_breaks(&mut cx, &root, line, range, level, &mut out);
        }
    }
    out
}

/// The lines a `noqa` comment covers: its own, and those of the command it
/// trails when all of that command's line breaks are continuations between
/// its words. A break there could bring a silenced finding back.
fn silenced(root: &SyntaxNode, text: &str) -> Vec<TextRange> {
    let holds_noqa = |text: &str| {
        text.as_bytes()
            .windows(4)
            .any(|w| w.eq_ignore_ascii_case(b"noqa"))
    };
    if !holds_noqa(text) {
        return Vec::new();
    }
    root.descendants_with_tokens()
        .filter_map(SyntaxElement::into_token)
        .filter(|t| t.kind() == SyntaxKind::COMMENT && holds_noqa(t.text()))
        .map(|comment| {
            let mut range = comment.text_range();
            if let Some(command) = trailed(&SyntaxElement::Token(comment)) {
                let within_words = command
                    .children()
                    .any(|word| word.text().contains_char('\n'));
                if !within_words {
                    range = range.cover(command.text_range());
                }
            }
            range
        })
        .collect()
}

/// The command that `comment` trails.
fn trailed(comment: &SyntaxElement) -> Option<SyntaxNode> {
    let mut before = comment.prev_sibling_or_token();
    while let Some(e) = &before
        && matches!(
            e.kind(),
            SyntaxKind::WHITESPACE | SyntaxKind::SEMICOLON | SyntaxKind::CONTINUATION
        )
    {
        before = e.prev_sibling_or_token();
    }
    before?
        .into_node()
        .filter(|n| n.kind() == SyntaxKind::COMMAND)
}

/// Adds the breaks of `line`, which is at `range` and starts at `level`.
fn line_breaks(
    cx: &mut Cx,
    root: &SyntaxNode,
    line: &str,
    range: TextRange,
    level: usize,
    out: &mut Vec<(TextSize, Break)>,
) {
    let first = range.start() + size(line.len() - line.trim_start_matches([' ', '\t']).len());
    // A comment at the end isn't counted: a break wouldn't shorten it.
    let mut end = range.end();
    // Not by `token_at_offset`, which looks at every child of the root.
    let char = line.chars().next_back().map_or(0, char::len_utf8);
    if let SyntaxElement::Token(last) = root.covering_element(TextRange::new(end - size(char), end))
        && last.kind() == SyntaxKind::COMMENT
    {
        let start = last.text_range().start();
        if start <= first {
            return;
        }
        end = trailed(&SyntaxElement::Token(last)).map_or(start, |c| c.text_range().end());
    }
    if end <= first {
        return;
    }
    let mut node = match root.covering_element(TextRange::new(first, end)) {
        SyntaxElement::Node(node) => node,
        SyntaxElement::Token(token) => match token.parent() {
            Some(node) => node,
            None => return,
        },
    };
    while !matches!(
        node.kind(),
        SyntaxKind::SCRIPT
            | SyntaxKind::COMMAND
            | SyntaxKind::ARM_LIST
            | SyntaxKind::EXPR
            | SyntaxKind::PAREN_EXPR
            | SyntaxKind::FUNC_CALL
    ) {
        match node.parent() {
            Some(parent) => node = parent,
            None => return,
        }
    }
    if !cx.is_open(&node) {
        return;
    }
    let mut line = Line {
        cx,
        first,
        columns: columns(line),
        range: TextRange::new(range.start(), end),
        base: 0,
        origin: 0,
        level,
        breaks: Vec::new(),
    };
    let until = Until { at: end, plus: 0 };
    if line.fits(until) {
        return;
    }
    if !line.open_bodies(&node, until) {
        line.node(&node, until);
    }
    // Inner breaks are found after the ones around them.
    line.breaks.sort_by_key(|&(at, _)| at);
    out.append(&mut line.breaks);
}

/// The number of chars before each byte of `line` and before its end, when
/// it isn't the byte's own position.
fn columns(line: &str) -> Option<Vec<usize>> {
    if line.is_ascii() {
        return None;
    }
    let mut columns = Vec::with_capacity(line.len() + 1);
    let mut count = 0;
    for c in line.chars() {
        columns.resize(columns.len() + c.len_utf8(), count);
        count += 1;
    }
    columns.push(count);
    Some(columns)
}

/// What is the same for every line.
struct Cx<'a> {
    levels: &'a Levels,
    limit: usize,
    failed: HashSet<SyntaxNode>,
    /// A command can go over many long lines.
    facts: HashMap<SyntaxNode, Facts>,
}

/// What of a command decides how it is broken.
#[derive(Debug, Clone, Copy)]
struct Facts {
    /// One of its words is a script body or an arm list. Such a body is
    /// indented from the line it opens on, so no break goes between words.
    body: bool,
    /// It has two or more options.
    options: bool,
}

impl Cx<'_> {
    fn facts(&mut self, command: &SyntaxNode) -> Facts {
        if let Some(&facts) = self.facts.get(command) {
            return facts;
        }
        let facts = Facts {
            body: command
                .children()
                .any(|word| matches!(inside(&word), Some(Inside::Items(_)))),
            options: command.children().filter(is_option).nth(1).is_some(),
        };
        self.facts.insert(command.clone(), facts);
        facts
    }

    /// Whether breaks can be made in `node`, as far as what is around it
    /// goes.
    fn is_open(&self, node: &SyntaxNode) -> bool {
        node.ancestors().all(|n| match n.kind() {
            SyntaxKind::BARE_WORD
            | SyntaxKind::BRACED_WORD
            | SyntaxKind::QUOTED_WORD
            | SyntaxKind::VAR_SUBST
            | SyntaxKind::LIST => self.inside(&n).is_some(),
            _ => true,
        })
    }

    /// What of `word` breaks can be made in.
    fn inside(&self, word: &SyntaxNode) -> Option<Inside> {
        inside(word).filter(|inside| match inside {
            Inside::Items(_) => !word.parent().is_some_and(|c| calls_after(&c)),
            Inside::Expr(expr) => !self.failed.contains(expr),
            Inside::Subst(_) => true,
        })
    }
}

/// The part of a word that is more than data.
enum Inside {
    /// The script of a command substitution that is the whole word.
    Subst(SyntaxNode),
    /// The script or the arm list of a braced word.
    Items(SyntaxNode),
    /// The expression of a braced word.
    Expr(SyntaxNode),
}

fn inside(word: &SyntaxNode) -> Option<Inside> {
    match word.kind() {
        SyntaxKind::BRACED_WORD => word.children().find_map(|child| match child.kind() {
            SyntaxKind::SCRIPT | SyntaxKind::ARM_LIST => Some(Inside::Items(child)),
            SyntaxKind::EXPR => Some(Inside::Expr(child)),
            _ => None,
        }),
        SyntaxKind::BARE_WORD => {
            let mut parts = word
                .children_with_tokens()
                .filter(|part| part.kind() != SyntaxKind::EXPAND);
            match (parts.next(), parts.next()) {
                (Some(SyntaxElement::Node(only)), None) => inside(&only),
                _ => None,
            }
        }
        SyntaxKind::CMD_SUBST => word
            .children()
            .find(|child| child.kind() == SyntaxKind::SCRIPT)
            .map(Inside::Subst),
        _ => None,
    }
}

/// Whether `word` is an option: `-` and a letter.
fn is_option(word: &SyntaxNode) -> bool {
    word.kind() == SyntaxKind::BARE_WORD
        && word
            .first_token()
            .is_some_and(|t| t.kind() == SyntaxKind::TEXT && starts_like_option(t.text()))
}

fn starts_like_option(text: &str) -> bool {
    text.strip_prefix('-')
        .is_some_and(|rest| rest.starts_with(char::is_alphabetic))
}

/// Up to where something has to fit: `at`, and `plus` more chars.
#[derive(Debug, Clone, Copy)]
struct Until {
    at: TextSize,
    plus: usize,
}

/// The ` \` that ends a continued line.
const CONTINUED: usize = 2;

/// How much shorter a line has to get for a word that fits on no line to
/// have one of its own: `puts "a long text"` would gain a single column.
const MOVED: usize = INDENT;

/// A part of an expression at one nesting level.
enum Part {
    /// An operator that can start a line, with whether it is an `&&` or `||`
    /// of the outermost level.
    Op(TextSize, bool),
    Operand(SyntaxElement),
}

/// A line being broken: the breaks made so far, and where they put what
/// comes after them.
struct Line<'a, 'b> {
    cx: &'a mut Cx<'b>,
    /// The line, without a comment at its end.
    range: TextRange,
    /// Where its text starts, after the indentation.
    first: TextSize,
    columns: Option<Vec<usize>>,
    /// The last break moved column `origin` of the line to column `base`.
    base: usize,
    origin: usize,
    /// What the printer's level would be here.
    level: usize,
    breaks: Vec<(TextSize, Break)>,
}

impl Line<'_, '_> {
    /// The column of `at`, on this line or past its end, in the text.
    fn column(&self, at: TextSize) -> usize {
        let i = usize::from(at.clamp(self.range.start(), self.range.end()) - self.range.start());
        match &self.columns {
            Some(columns) => columns[i],
            None => i,
        }
    }

    /// The column of `at` after the breaks made; `at` is after them.
    fn position(&self, at: TextSize) -> usize {
        (self.base + self.column(at)).saturating_sub(self.origin)
    }

    /// The length of the line that ends at `until`.
    fn length(&self, until: Until) -> usize {
        self.position(until.at) + until.plus
    }

    fn fits(&self, until: Until) -> bool {
        self.length(until) <= self.cx.limit
    }

    /// The length of a line indented at `level` that starts with what is at
    /// `at` and ends at `until`.
    fn moved(&self, at: TextSize, until: Until, level: usize) -> usize {
        level * INDENT + self.column(until.at) - self.column(at) + until.plus
    }

    /// Makes a break before `at`, which gives a line at `level`.
    fn break_at(&mut self, at: TextSize, kind: Break, level: usize) {
        self.breaks.push((at, kind));
        self.base = level * INDENT;
        self.origin = self.column(at);
        self.level = level;
    }

    /// Makes the breaks before each of `starts`, which give lines at
    /// `level`, if the longest piece is then shorter than the line up to
    /// `until`.
    fn break_all(&mut self, starts: &[TextSize], kind: Break, level: usize, until: Until) -> bool {
        if self.longest(starts, kind, level, until) >= Some(self.length(until)) {
            return false;
        }
        for &start in starts {
            self.break_at(start, kind, level);
        }
        !starts.is_empty()
    }

    /// The length of the longest piece that breaks before each of `starts`
    /// give, as in [`break_all`](Self::break_all). None without a start.
    fn longest(
        &self,
        starts: &[TextSize],
        kind: Break,
        level: usize,
        until: Until,
    ) -> Option<usize> {
        // The one space before each start becomes ` \`, or goes.
        let end = |at: TextSize| Until {
            at: at - TextSize::from(1),
            plus: match kind {
                Break::Continuation => CONTINUED,
                Break::Newline => 0,
            },
        };
        let (&first, &last) = starts.first().zip(starts.last())?;
        starts
            .windows(2)
            .map(|pair| self.moved(pair[0], end(pair[1]), level))
            .chain([self.length(end(first)), self.moved(last, until, level)])
            .max()
    }

    /// The elements of `node` that are on the line, at least in part.
    fn on_line(&self, node: &SyntaxNode) -> impl Iterator<Item = SyntaxElement> + use<> {
        let range = self.range;
        // A big script or command isn't gone through for each of its lines.
        let from = range.start().max(node.text_range().start());
        let first = node
            .child_or_token_at_range(TextRange::empty(from))
            .or_else(|| node.first_child_or_token());
        std::iter::successors(first, SyntaxElement::next_sibling_or_token)
            .skip_while(move |e| e.text_range().end() <= range.start())
            .take_while(move |e| e.text_range().start() < range.end())
    }

    fn nodes_on_line(&self, node: &SyntaxNode) -> Vec<SyntaxNode> {
        self.on_line(node)
            .filter_map(SyntaxElement::into_node)
            .collect()
    }

    /// The level of the opener or command `node`: what it is here, or what
    /// it was when it was printed on an earlier line.
    fn level_of(&self, node: &SyntaxNode) -> Option<usize> {
        let start = node.text_range().start();
        if start >= self.range.start() {
            Some(self.level)
        } else {
            self.cx.levels.at(start)
        }
    }

    /// Rule 1 for what `node` has on the line. Whether it gave breaks.
    fn open_bodies(&mut self, node: &SyntaxNode, until: Until) -> bool {
        let mut bodies = Vec::new();
        self.bodies(node, &mut bodies);
        let mut longest = 0;
        let mut breaks = Vec::new();
        // The start of the piece that the next body ends, and its level.
        let mut piece = None;
        for (word, items) in bodies {
            let Some(level) = self.cx.levels.at(word.text_range().start()) else {
                return false;
            };
            let end = |at| Until { at, plus: 0 };
            let (open, close) = (items.text_range().start(), items.text_range().end());
            longest = longest.max(match piece {
                None => self.length(end(open)),
                Some((start, level)) => self.moved(start, end(open), level),
            });
            // A script on one line has one command, a list of arms a
            // pattern and a body for each.
            let step = if items.kind() == SyntaxKind::ARM_LIST {
                2
            } else {
                usize::MAX
            };
            let mut starts: Vec<TextSize> = items
                .children()
                .step_by(step)
                .map(|item| item.text_range().start())
                .collect();
            starts.push(close);
            for pair in starts.windows(2) {
                longest = longest.max(self.moved(pair[0], end(pair[1]), level + 1));
            }
            breaks.extend(starts.into_iter().map(|at| (at, Break::Newline)));
            piece = Some((close, level));
        }
        let Some((start, level)) = piece else {
            return false;
        };
        longest = longest.max(self.moved(start, until, level));
        if longest >= self.length(until) {
            return false;
        }
        self.breaks = breaks;
        true
    }

    /// Adds the outermost script bodies and arm lists that `node` has open
    /// and close on the line, each with its braced word.
    fn bodies(&self, node: &SyntaxNode, out: &mut Vec<(SyntaxNode, SyntaxNode)>) {
        for child in self.nodes_on_line(node) {
            match self.cx.inside(&child) {
                Some(Inside::Items(items)) if self.range.contains_range(child.text_range()) => {
                    // A comment alone on its line could be a directive.
                    if items
                        .children_with_tokens()
                        .find(|e| e.kind() != SyntaxKind::WHITESPACE)
                        .is_some_and(|e| e.as_node().is_some())
                    {
                        out.push((child, items));
                    }
                }
                Some(Inside::Items(inner) | Inside::Subst(inner) | Inside::Expr(inner)) => {
                    self.bodies(&inner, out);
                }
                None => match child.kind() {
                    SyntaxKind::COMMAND
                    | SyntaxKind::BINARY_EXPR
                    | SyntaxKind::UNARY_EXPR
                    | SyntaxKind::TERNARY_EXPR
                    | SyntaxKind::PAREN_EXPR
                    | SyntaxKind::FUNC_CALL => self.bodies(&child, out),
                    _ => {}
                },
            }
        }
    }

    /// Rules 2 and 3 for what `node` has on the line.
    fn node(&mut self, node: &SyntaxNode, until: Until) {
        match node.kind() {
            SyntaxKind::COMMAND => self.command(node, until),
            SyntaxKind::SCRIPT | SyntaxKind::ARM_LIST => self.items(node, until),
            _ => {
                let word = node
                    .ancestors()
                    .find(|n| n.kind() == SyntaxKind::BRACED_WORD);
                if let Some(level) = word.and_then(|word| self.level_of(&word)) {
                    self.expr(node, level, until);
                }
            }
        }
    }

    /// The commands of a script or the arms of a `switch`: no break is made
    /// between two that share a line.
    fn items(&mut self, node: &SyntaxNode, until: Until) {
        for item in self.nodes_on_line(node) {
            if item.kind() == SyntaxKind::COMMAND {
                self.command(&item, until);
            } else {
                self.word(&item, until);
            }
        }
    }

    fn command(&mut self, command: &SyntaxNode, until: Until) {
        let Some(level) = self.level_of(command) else {
            return;
        };
        let facts = self.cx.facts(command);
        let words = self.nodes_on_line(command);
        if facts.body {
            self.words_around_a_body(&words, until);
            return;
        }
        if facts.options {
            let starts: Vec<TextSize> = words
                .iter()
                .skip(1)
                .filter(|word| is_option(word))
                .map(|word| word.text_range().start())
                .collect();
            if self.break_all(&starts, Break::Continuation, level + 1, until) {
                return;
            }
        }
        for (i, word) in words.iter().enumerate() {
            if self.fits(until) {
                return;
            }
            self.pass_closer(&words[..i]);
            let target = if i + 1 == words.len() {
                until
            } else {
                Until {
                    at: word.text_range().end(),
                    plus: CONTINUED,
                }
            };
            if self.fits(target) {
                continue;
            }
            let start = word.text_range().start();
            let movable = i > 0
                && !matches!(inside(word), Some(Inside::Expr(_)))
                && self.length(Until {
                    at: words[i - 1].text_range().end(),
                    plus: CONTINUED,
                }) < self.length(until);
            let fits = self.moved(start, target, level + 1) <= self.cx.limit;
            let broken = !(movable && fits) && self.word(word, target);
            let far = self.position(start) >= (level + 1) * INDENT + MOVED;
            if movable && !broken && (fits || far) {
                self.break_at(start, Break::Continuation, level + 1);
            }
        }
    }

    /// Takes over the level that the closer of a word leaves, when `passed`
    /// is just the word that was opened on an earlier line.
    fn pass_closer(&mut self, passed: &[SyntaxNode]) {
        if let [word] = passed
            && word.text_range().start() < self.range.start()
            && let Some(level) = self.cx.levels.at(word.text_range().start())
        {
            self.level = level;
        }
    }

    /// Breaks one word of a command with a script body: the one that crosses
    /// the limit, else the nearest one before it, else one after it.
    fn words_around_a_body(&mut self, words: &[SyntaxNode], until: Until) {
        let crossing = words
            .iter()
            .position(|word| self.position(word.text_range().end()) > self.cx.limit)
            .unwrap_or(words.len());
        let (before, after) = words.split_at(words.len().min(crossing + 1));
        for word in before.iter().rev().chain(after) {
            if word != &words[0] {
                self.pass_closer(&words[..1]);
            }
            if self.word(word, until) {
                return;
            }
        }
    }

    /// Breaks inside `word`, an operand or a word of a command, so that it
    /// fits up to `until`. Whether there was a break to make.
    fn word(&mut self, word: &SyntaxNode, until: Until) -> bool {
        let Some(level) = self.level_of(word) else {
            return false;
        };
        let made = self.breaks.len();
        match self.cx.inside(word) {
            Some(Inside::Subst(script)) => self.items(&script, until),
            // One on this line alone is left to rule 1.
            Some(Inside::Items(items)) if !self.range.contains_range(word.text_range()) => {
                self.items(&items, until);
            }
            Some(Inside::Expr(expr)) => {
                self.expr(&expr, level, until);
            }
            _ => {}
        }
        // The closer goes back to its opener's level.
        self.level = level;
        self.breaks.len() > made
    }

    /// Breaks an expression, or what a pair of parentheses in one holds;
    /// its braced word was opened at `level`. Whether there was a break to
    /// make.
    fn expr(&mut self, node: &SyntaxNode, level: usize, until: Until) -> bool {
        let mut parts = Vec::new();
        self.parts(node, true, &mut parts);
        if node.kind() == SyntaxKind::FUNC_CALL {
            let logical = self.logical(&parts);
            let enough = self
                .longest(&logical, Break::Newline, level + 1, until)
                .is_some_and(|longest| longest <= self.cx.limit);
            return if enough {
                self.break_all(&logical, Break::Newline, level + 1, until)
            } else {
                self.arguments(node, level, until)
            };
        }
        self.operands(&parts, level, until)
    }

    /// Fills the lines with the arguments of the function call `node`, each
    /// with the `,` after it. Whether there was a break to make.
    fn arguments(&mut self, node: &SyntaxNode, level: usize, until: Until) -> bool {
        let made = self.breaks.len();
        let children: Vec<SyntaxElement> = self.on_line(node).collect();
        let mut arguments = children
            .split_inclusive(|child| child.kind() == SyntaxKind::COMMA)
            .peekable();
        // The name and the `(` go with the first argument.
        let mut first = true;
        while let Some(argument) = arguments.next() {
            if self.fits(until) {
                break;
            }
            let target = match (arguments.peek(), argument.last()) {
                (Some(_), Some(comma)) => Until {
                    at: comma.text_range().end(),
                    plus: 0,
                },
                _ => until,
            };
            let start = argument
                .iter()
                .find(|child| !is_trivia(child.kind()))
                .map(|child| child.text_range().start())
                .filter(|start| !first && *start > self.first);
            first = false;
            if self.fits(target) {
                continue;
            }
            let moved = start.map(|start| (start, self.moved(start, target, level + 1)));
            if let Some((start, moved)) = moved
                && moved <= self.cx.limit
            {
                self.break_at(start, Break::Newline, level + 1);
                continue;
            }
            let mut parts = Vec::new();
            for child in argument {
                self.part(child.clone(), false, true, &mut parts);
            }
            if !self.operands(&parts, level, target)
                && let Some((start, moved)) = moved
                && moved < self.length(target)
            {
                self.break_at(start, Break::Newline, level + 1);
            }
        }
        self.breaks.len() > made
    }

    /// The `&&` and `||` of the outermost level among `parts` that a break
    /// can go before.
    fn logical(&self, parts: &[Part]) -> Vec<TextSize> {
        parts
            .iter()
            .filter_map(|part| match part {
                Part::Op(at, true) if *at > self.first => Some(*at),
                _ => None,
            })
            .collect()
    }

    /// Breaks an expression of `parts`, whose braced word was opened at
    /// `level`. Whether there was a break to make.
    fn operands(&mut self, parts: &[Part], level: usize, until: Until) -> bool {
        let made = self.breaks.len();
        let logical = self.logical(parts);
        if self.break_all(&logical, Break::Newline, level + 1, until) {
            return true;
        }
        // The last operator that a break can go before.
        let mut op = None;
        for (i, part) in parts.iter().enumerate() {
            if self.fits(until) {
                break;
            }
            let operand = match part {
                Part::Op(at, _) => {
                    op = Some(*at).filter(|at| *at > self.first);
                    continue;
                }
                Part::Operand(operand) => operand,
            };
            let next = parts[i + 1..].iter().find_map(|part| match part {
                Part::Op(at, _) => Some(*at),
                Part::Operand(_) => None,
            });
            let target = next.map_or(until, |at| Until {
                at: at - TextSize::from(1),
                plus: 0,
            });
            if self.fits(target) {
                continue;
            }
            if let SyntaxElement::Node(n) = operand
                && n.kind() == SyntaxKind::FUNC_CALL
                && let Some(at) = op
                && self.moved(at, target, level + 1) <= self.cx.limit
            {
                self.break_at(at, Break::Newline, level + 1);
                op = None;
                continue;
            }
            let broken = match operand {
                SyntaxElement::Node(n)
                    if matches!(n.kind(), SyntaxKind::PAREN_EXPR | SyntaxKind::FUNC_CALL) =>
                {
                    self.expr(n, level, target)
                }
                SyntaxElement::Node(n) => self.word(n, target),
                SyntaxElement::Token(_) => false,
            };
            if broken {
                op = None;
            } else if let Some(at) = op.take()
                && self.moved(at, target, level + 1) < self.length(target)
            {
                self.break_at(at, Break::Newline, level + 1);
            }
        }
        self.breaks.len() > made
    }

    /// Adds the operators and operands of `node` that are on the line,
    /// leaving parentheses closed. `outermost`: only `&&` and `||` are
    /// around `node`.
    fn parts(&self, node: &SyntaxNode, outermost: bool, out: &mut Vec<Part>) {
        let unary = node.kind() == SyntaxKind::UNARY_EXPR;
        for child in self.on_line(node) {
            self.part(child, unary, outermost, out);
        }
    }

    /// [`parts`](Self::parts) for one child of a node, which is a unary
    /// expression or not.
    fn part(&self, child: SyntaxElement, unary: bool, outermost: bool, out: &mut Vec<Part>) {
        match child.kind() {
            SyntaxKind::BINARY_EXPR | SyntaxKind::TERNARY_EXPR | SyntaxKind::UNARY_EXPR => {
                if let SyntaxElement::Node(child) = &child {
                    self.parts(child, outermost && is_logical(child), out);
                }
            }
            SyntaxKind::OP => {
                if !unary {
                    out.push(Part::Op(child.text_range().start(), outermost));
                }
            }
            SyntaxKind::L_PAREN | SyntaxKind::R_PAREN | SyntaxKind::COMMA => {}
            kind if is_trivia(kind) => {}
            _ => out.push(Part::Operand(child)),
        }
    }
}

/// Whether `kind` is what may stand between the atoms of an expression.
fn is_trivia(kind: SyntaxKind) -> bool {
    matches!(
        kind,
        SyntaxKind::WHITESPACE | SyntaxKind::NEWLINE | SyntaxKind::CONTINUATION
    )
}

/// Whether `node` is an `&&` or an `||`.
fn is_logical(node: &SyntaxNode) -> bool {
    node.kind() == SyntaxKind::BINARY_EXPR
        && node
            .children_with_tokens()
            .filter_map(SyntaxElement::into_token)
            .any(|t| t.kind() == SyntaxKind::OP && matches!(t.text(), "&&" | "||"))
}

fn size(n: usize) -> TextSize {
    TextSize::from(u32::try_from(n).unwrap_or(u32::MAX))
}

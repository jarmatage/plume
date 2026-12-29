//! Scripts, commands, separators, comments, and the nested scripts and
//! expressions of braced words and command substitutions.

use plume_syntax::{SyntaxElement, SyntaxKind, SyntaxNode};

use crate::arms;
use crate::expr;
use crate::printer::{Printer, ends_in_odd_backslashes};

/// Most `\n`s printed in a row between two items of the top-level script:
/// at most two blank lines.
const TOP_MAX_NEWLINES: usize = 3;

/// Most `\n`s printed in a row between two items of a nested script: at
/// most one blank line.
pub(crate) const BODY_MAX_NEWLINES: usize = 2;

/// Print the top-level `script`: its commands and comments at level 0, one
/// per line, keeping at most two blank lines between them.
pub(crate) fn top_level(p: &mut Printer, script: &SyntaxNode) {
    items(p, script, Items::Script, 0, TOP_MAX_NEWLINES, false);
}

/// What the items of a node are, which decides how two of them on one line
/// are separated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Items {
    /// The commands and comments of a `SCRIPT`: an item on the same line as
    /// the previous one goes on its own line, except a comment, which stays
    /// put as `cmd ;# comment`.
    Script,
    /// The elements of an `ARM_LIST`, printed by [`element`]: an element on
    /// the same line as the previous one follows it after one space, or
    /// after ` \` and a newline if a continuation separated them.
    Arms,
}

/// The line break, if any, in the trivia after the last item of a node.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Tail {
    /// None: the closer follows on the last item's line.
    None,
    /// Only a continuation, no `\n`.
    Continuation,
    /// At least one `\n`.
    Newline,
}

/// End the last item's line before the closer of an opener printed at
/// `opener_level`, as `tail` says: with a newline, or with ` \` and a
/// newline, either one indented at `opener_level`; or not at all.
pub(crate) fn close_line(p: &mut Printer, tail: Tail, opener_level: usize) {
    match tail {
        Tail::None => {}
        Tail::Continuation => {
            p.text(" \\");
            p.newline(opener_level);
        }
        Tail::Newline => p.newline(opener_level),
    }
}

/// Print what stays of `node`, the inside of a braced word whose `{` was
/// printed at `opener_level`, if it has no items: one line break if it has
/// any, else a space, or nothing if it is empty.
///
/// A blank script isn't an empty one to Tcl: an empty string deletes a
/// constructor, a destructor or a file handler, and a space is one that does
/// nothing.
pub(crate) fn blank(p: &mut Printer, node: &SyntaxNode, opener_level: usize) {
    let breaks = node
        .children_with_tokens()
        .any(|c| matches!(c.kind(), SyntaxKind::NEWLINE | SyntaxKind::CONTINUATION));
    if breaks {
        p.newline(opener_level);
    } else if !node.text_range().is_empty() {
        p.text(" ");
    }
}

/// Print the items of `node` (see [`Items`]) at `level`.
///
/// Whitespace, continuations and `;`s between items are dropped and the
/// separators regenerated from the `\n`s: up to `max_newlines` `\n`s in a
/// row are kept between items, and two items on one line are separated as
/// `kind` says. Before the first item, nothing is printed unless
/// `break_first`; then a `\n` there gives one newline, and a continuation
/// with no `\n` gives `\` and a newline, either one indented at `level`.
///
/// Returns the line break after the last item (see [`Tail`]), or `None` if
/// there are no items.
pub(crate) fn items(
    p: &mut Printer,
    node: &SyntaxNode,
    kind: Items,
    level: usize,
    max_newlines: usize,
    break_first: bool,
) -> Option<Tail> {
    // `None` before the first item.
    let mut newlines = None;
    let mut leading = false;
    let mut gap = Gap::None;
    // The end of the kept region being copied.
    let mut kept_until = None;
    for child in node.children_with_tokens() {
        if let Some(end) = kept_until {
            if child.text_range().start() < end {
                p.raw(&child.to_string());
                continue;
            }
            // The `on` comment's line follows.
            p.start_line(level);
            kept_until = None;
            newlines = None;
            leading = false;
            gap = Gap::None;
        }
        match child.kind() {
            SyntaxKind::WHITESPACE | SyntaxKind::SEMICOLON => gap = gap.max(Gap::Space),
            SyntaxKind::CONTINUATION => gap = Gap::Continuation,
            SyntaxKind::NEWLINE if let Some(end) = p.kept.region_end(child.text_range().end()) => {
                p.raw("\n");
                kept_until = Some(end);
            }
            SyntaxKind::NEWLINE => match &mut newlines {
                Some(n) => *n += 1,
                None => leading = true,
            },
            child_kind => {
                match (newlines, kind) {
                    (None, _) => {
                        if break_first && leading {
                            p.newline(level);
                        } else if break_first && gap == Gap::Continuation {
                            p.text("\\");
                            p.newline(level);
                        }
                    }
                    (Some(0), Items::Script) if child_kind == SyntaxKind::COMMENT => {
                        p.text(" ;");
                    }
                    (Some(0), Items::Arms) => separate(p, gap, level),
                    (Some(n), _) => {
                        for _ in 0..n.clamp(1, max_newlines) {
                            p.newline(level);
                        }
                    }
                }
                newlines = Some(0);
                gap = Gap::None;
                match kind {
                    Items::Script => item(p, &child),
                    Items::Arms => element(p, &child),
                }
            }
        }
    }
    if kept_until.is_some() {
        // The closer, if there is one, is where the region left it.
        p.end_kept();
        return Some(Tail::None);
    }
    newlines.map(|n| match (n, gap) {
        (0, Gap::Continuation) => Tail::Continuation,
        (0, _) => Tail::None,
        _ => Tail::Newline,
    })
}

/// Print a nested `script` whose opener was printed at `opener_level`, up
/// to (not including) its closer. Its items go at `opener_level + 1`.
///
/// - A script with no items stays blank between braces (see [`blank`]), and
///   prints nothing between brackets, giving `[]`.
/// - A one-line script (no `\n` of its own, outside its words) prints its
///   items with no padding, unless it holds several commands: then they go
///   one per line, between a `\n` after the opener and one before the
///   closer.
/// - A multi-line script keeps an item on the opener's line there, puts
///   every later one on its own line with at most one blank line between,
///   and puts the closer on its own line at `opener_level` if the source
///   had a `\n` before it.
/// - Either way (Ruling R6), a continuation right after the opener gives
///   `\` and a newline before the first item, and one right before the
///   closer gives ` \` and a newline before the closer, so neither line is
///   joined.
fn body(p: &mut Printer, script: &SyntaxNode, opener_level: usize) {
    if p.kept.is_script(script.text_range()) {
        p.text(&script.to_string());
        return;
    }
    let inner = opener_level + 1;
    let multi_line = script
        .children_with_tokens()
        .any(|c| c.kind() == SyntaxKind::NEWLINE);
    let several_commands = script
        .children()
        .filter(|c| c.kind() == SyntaxKind::COMMAND)
        .nth(1)
        .is_some();
    if !multi_line && several_commands {
        p.newline(inner);
        items(p, script, Items::Script, inner, BODY_MAX_NEWLINES, false);
        p.newline(opener_level);
    } else if let Some(tail) = items(p, script, Items::Script, inner, BODY_MAX_NEWLINES, true) {
        close_line(p, tail, opener_level);
    } else if script
        .parent()
        .is_some_and(|word| word.kind() == SyntaxKind::BRACED_WORD)
    {
        blank(p, script, opener_level);
    }
}

/// Print one item of a script: a command, a comment, or (only in input with
/// syntax errors, which is never formatted) anything else, verbatim.
fn item(p: &mut Printer, item: &SyntaxElement) {
    match item {
        SyntaxElement::Node(node) if node.kind() == SyntaxKind::COMMAND => command(p, node),
        SyntaxElement::Token(token) if token.kind() == SyntaxKind::COMMENT => {
            p.text(trim_comment(token.text()));
        }
        _ => p.text(&item.to_string()),
    }
}

/// The trivia between two words of a command.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Gap {
    /// Nothing: the words touch (only after a syntax error).
    None,
    Space,
    Continuation,
}

/// Print a command: its words (see [`element`]) separated by one space, or
/// by ` \`, a newline, and one more level than the command's first line
/// when the words were separated by a continuation.
fn command(p: &mut Printer, command: &SyntaxNode) {
    p.mark();
    let level = p.level();
    let mut first = true;
    let mut gap = Gap::None;
    for child in command.children_with_tokens() {
        match child.kind() {
            SyntaxKind::WHITESPACE => gap = gap.max(Gap::Space),
            SyntaxKind::CONTINUATION => gap = Gap::Continuation,
            _ => {
                if !first {
                    separate(p, gap, level + 1);
                }
                first = false;
                gap = Gap::None;
                element(p, &child);
            }
        }
    }
}

/// Print the separator for `gap` between two words or elements: nothing,
/// one space, or ` \`, a newline, and indentation at `continued_level`.
fn separate(p: &mut Printer, gap: Gap, continued_level: usize) {
    match gap {
        Gap::None => {}
        Gap::Space => p.text(" "),
        Gap::Continuation => {
            p.text(" \\");
            p.newline(continued_level);
        }
    }
}

/// Print a word or a part of one: tokens verbatim, except that braced
/// words and command substitutions are printed by [`delimited`], wherever
/// they are.
pub(crate) fn element(p: &mut Printer, element: &SyntaxElement) {
    match element {
        SyntaxElement::Token(token) => p.text(token.text()),
        SyntaxElement::Node(node) => match node.kind() {
            SyntaxKind::BRACED_WORD | SyntaxKind::CMD_SUBST => delimited(p, node),
            _ => {
                for child in node.children_with_tokens() {
                    self::element(p, &child);
                }
            }
        },
    }
}

/// Print a braced word or a command substitution. Its opener opens at the
/// current line's level: a nested script inside is printed by [`body`], an
/// expression by [`expr::expr`], a switch arm list by [`arms::arm_list`],
/// anything else by [`element`], and the closer resets the line's level to
/// the opener's.
///
/// A command substitution without a script (a nesting cut-off, which is a
/// syntax error and never formatted) is copied verbatim.
fn delimited(p: &mut Printer, node: &SyntaxNode) {
    if node.kind() == SyntaxKind::CMD_SUBST
        && !node.children().any(|c| c.kind() == SyntaxKind::SCRIPT)
    {
        p.text(&node.to_string());
        return;
    }
    p.mark();
    let level = p.level();
    for child in node.children_with_tokens() {
        match &child {
            SyntaxElement::Node(script) if script.kind() == SyntaxKind::SCRIPT => {
                body(p, script, level);
            }
            SyntaxElement::Node(node) if node.kind() == SyntaxKind::EXPR => {
                expr::expr(p, node, level);
            }
            SyntaxElement::Node(arms) if arms.kind() == SyntaxKind::ARM_LIST => {
                arms::arm_list(p, arms, level);
            }
            SyntaxElement::Token(token)
                if matches!(token.kind(), SyntaxKind::R_BRACE | SyntaxKind::R_BRACKET) =>
            {
                p.close(token.text(), level);
            }
            _ => element(p, &child),
        }
    }
}

/// A comment without its trailing spaces and tabs, except that a space or
/// tab escaped by a backslash (one preceded by an even number of further
/// backslashes) is kept.
fn trim_comment(text: &str) -> &str {
    let trimmed = text.trim_end_matches([' ', '\t']);
    if trimmed.len() < text.len() && ends_in_odd_backslashes(trimmed) {
        // The escaped char is a one-byte space or tab.
        &text[..=trimmed.len()]
    } else {
        trimmed
    }
}

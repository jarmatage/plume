//! `noqa` comments: `;# noqa`, `;# noqa: rule-a, rule-b`, and the file-wide
//! `# plume: noqa-file`.
//!
//! Directives are read only from `COMMENT` tokens: of the tree, and of the
//! braced words the analysis parsed as possible scripts. Text
//! in a string or in other braced data never suppresses anything.

use std::collections::HashMap;

use plume_analysis::{FileContext, PossibleScript, parse_source};
use plume_signatures::Registry;
use plume_syntax::{
    LineIndex, SyntaxElement, SyntaxKind, SyntaxNode, SyntaxToken, TextRange, TextSize,
};

use crate::context::Tokens;
use crate::rules::SYNTAX_ERROR;
use crate::{Applicability, Diagnostic, Edit, Fix, LintOptions, lint_in};

/// What a directive suppresses.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Cover {
    All,
    /// Lowercased names; unknown ones never match a finding.
    Rules(Vec<String>),
}

impl Cover {
    fn merge(&mut self, other: Cover) {
        match (&mut *self, other) {
            (Cover::All, _) => {}
            (_, Cover::All) => *self = Cover::All,
            (Cover::Rules(a), Cover::Rules(b)) => a.extend(b),
        }
    }

    fn covers(&self, rule: &str) -> bool {
        match self {
            Cover::All => true,
            // `misspelled-proc` was `unknown-command` in 0.1.0.
            Cover::Rules(rules) => rules
                .iter()
                .any(|r| r == rule || (r == "unknown-command" && rule == "misspelled-proc")),
        }
    }
}

/// The directives of one file.
pub(crate) struct Directives {
    index: LineIndex,
    /// By 0-based line.
    lines: HashMap<u32, Cover>,
    file: Option<Cover>,
}

impl Directives {
    /// The directives of a file with these `comments`, and of the possible
    /// scripts in it.
    pub(crate) fn new(
        comments: &[SyntaxToken],
        possible: &[PossibleScript],
        text: &str,
    ) -> Directives {
        let mut d = Directives {
            index: LineIndex::new(text),
            lines: HashMap::new(),
            file: None,
        };
        // Each comment with where the text of its tree starts in the file.
        let own = comments
            .iter()
            .map(|comment| (comment.clone(), TextSize::from(0)));
        let of_possible = possible.iter().flat_map(|p| {
            let comments = Tokens::of(&p.node, false).comments;
            comments.into_iter().map(|comment| (comment, p.offset))
        });
        for (comment, offset) in own.chain(of_possible) {
            let text = comment.text();
            if let Some(cover) = file_directive(text) {
                match &mut d.file {
                    Some(file) => file.merge(cover),
                    None => d.file = Some(cover),
                }
            }
            let Some(cover) = line_directive(text) else {
                continue;
            };
            let last = d.index.line_col(comment.text_range().start() + offset).line;
            let first = trailed_command_start(&comment)
                .map_or(last, |start| d.index.line_col(start + offset).line);
            for line in first..=last {
                match d.lines.get_mut(&line) {
                    Some(existing) => existing.merge(cover.clone()),
                    None => {
                        d.lines.insert(line, cover.clone());
                    }
                }
            }
        }
        d
    }

    /// Whether a directive suppresses a finding of `rule` at `range`.
    /// `syntax-error` is never suppressed.
    pub(crate) fn suppresses(&self, rule: &str, range: TextRange) -> bool {
        if rule == SYNTAX_ERROR {
            return false;
        }
        if self.file.as_ref().is_some_and(|f| f.covers(rule)) {
            return true;
        }
        let line = self.index.line_col(range.start()).line;
        self.lines.get(&line).is_some_and(|c| c.covers(rule))
    }
}

/// A fix that suppresses the finding `found[target]` with a `noqa` comment,
/// when one is certain to be a comment that covers it and to change no
/// other finding.
///
/// `found` is what [`lint_in`](crate::lint_in) gave for `text` with
/// `registry`, `options` and `context`; `text` has no BOM and normalized
/// line endings. The comment goes at the end of the line the finding
/// starts on, or extends the `noqa` comment already there. `None` for a
/// `syntax-error`, in a text that has one, and wherever the place cannot
/// be shown to work: the edited text is linted again, and the fix is given
/// only if the target is gone and nothing else changed: no other finding
/// is gone or new. A text with several commands on the line the comment
/// would end is refused too: `plume format` puts each on a line of its
/// own, and the comment would stay on the last.
#[must_use]
pub fn noqa_fix(
    text: &str,
    registry: &Registry,
    options: &LintOptions,
    context: &FileContext,
    found: &[Diagnostic],
    target: usize,
) -> Option<Fix> {
    let target_found = found.get(target)?;
    if found.iter().any(|d| d.rule == SYNTAX_ERROR) {
        return None;
    }
    let root = parse_source(text, registry).parse.syntax_node();
    let (at, insert) = place(&root, target_found.range.start(), target_found.rule)?;
    if commands_share_line(&root, text, at) {
        return None;
    }
    let mut edited = text.to_owned();
    edited.insert_str(usize::from(at), &insert);
    let inserted = TextSize::of(insert.as_str());
    let after = lint_in(&edited, registry, options, context);
    if !only_target_gone(found, target, &after, at, inserted) {
        return None;
    }
    Some(Fix {
        message: format!("Add \"# noqa: {}\"", target_found.rule),
        applicability: Applicability::Safe,
        edits: vec![Edit {
            range: TextRange::empty(at),
            replacement: insert,
        }],
    })
}

/// Where the comment goes for a finding that starts at `start`, and what
/// is inserted: at the first line break of a `SCRIPT` from there on, or
/// the end of the text when the last element of the file is the one the
/// comment would follow.
fn place(root: &SyntaxNode, start: TextSize, rule: &str) -> Option<(TextSize, String)> {
    let newline = root
        .descendants_with_tokens()
        .filter_map(SyntaxElement::into_token)
        .find(|t| {
            t.kind() == SyntaxKind::NEWLINE
                && t.text_range().start() >= start
                && t.parent().is_some_and(|p| p.kind() == SyntaxKind::SCRIPT)
        });
    let blank = |t: &SyntaxToken| t.kind() == SyntaxKind::WHITESPACE;
    let Some(newline) = newline else {
        // The last element of the file, blanks aside.
        let mut last = root.last_child_or_token()?;
        while last.kind() == SyntaxKind::WHITESPACE {
            last = last.prev_sibling_or_token()?;
        }
        return match last {
            SyntaxElement::Node(command) if command.kind() == SyntaxKind::COMMAND => {
                Some(after_command(&command, rule))
            }
            SyntaxElement::Token(token) => after_token(&token, rule),
            SyntaxElement::Node(_) => None,
        };
    };
    let mut prev = newline.prev_token()?;
    while blank(&prev) {
        prev = prev.prev_token()?;
    }
    if let Some(place) = after_token(&prev, rule) {
        return Some(place);
    }
    // The last element before the line break is a command.
    let mut sibling = newline.prev_sibling_or_token()?;
    while sibling.kind() == SyntaxKind::WHITESPACE {
        sibling = sibling.prev_sibling_or_token()?;
    }
    match sibling {
        SyntaxElement::Node(command) if command.kind() == SyntaxKind::COMMAND => {
            Some(after_command(&command, rule))
        }
        _ => None,
    }
}

/// A comment that follows a command.
fn after_command(command: &SyntaxNode, rule: &str) -> (TextSize, String) {
    (command.text_range().end(), format!(" ;# noqa: {rule}"))
}

/// A comment that follows `token`, when it is a `;`, a `{` or a `[`, or
/// extends `token`, when it is a comment.
fn after_token(token: &SyntaxToken, rule: &str) -> Option<(TextSize, String)> {
    let range = token.text_range();
    match token.kind() {
        SyntaxKind::SEMICOLON | SyntaxKind::L_BRACE | SyntaxKind::L_BRACKET => {
            Some((range.end(), format!("# noqa: {rule}")))
        }
        SyntaxKind::COMMENT => {
            let text = token.text();
            if let Some(end) = noqa_list_end(text) {
                let end = TextSize::try_from(end).ok()?;
                Some((range.start() + end, format!(", {rule}")))
            } else if line_directive(text).is_some() {
                // A directive with no list, which a second one can't extend.
                None
            } else {
                let kept = TextSize::of(text.trim_end_matches([' ', '\t']));
                Some((range.start() + kept, format!(" # noqa: {rule}")))
            }
        }
        _ => None,
    }
}

/// Whether a `;` that separates two commands lies on the line of `at`
/// before it: a trailing `;`, or one before a comment, separates nothing.
fn commands_share_line(root: &SyntaxNode, text: &str, at: TextSize) -> bool {
    let line_start = text[..usize::from(at)].rfind('\n').map_or(0, |i| i + 1);
    let line_start = TextSize::try_from(line_start).unwrap_or(at);
    root.descendants_with_tokens()
        .filter_map(SyntaxElement::into_token)
        .filter(|t| {
            t.kind() == SyntaxKind::SEMICOLON
                && t.text_range().start() >= line_start
                && t.text_range().end() <= at
        })
        .any(|semicolon| {
            let mut next = semicolon.next_token();
            while let Some(t) = &next
                && t.kind() == SyntaxKind::WHITESPACE
            {
                next = t.next_token();
            }
            next.is_some_and(|t| {
                !matches!(t.kind(), SyntaxKind::COMMENT | SyntaxKind::NEWLINE)
                    && t.text_range().start() < at
            })
        })
}

/// Whether `after`, the findings once `len` was inserted at `at`, are
/// `before` less the target and nothing else: each finding that stays has
/// its rule, message and range, moved when it lies after the insert.
fn only_target_gone(
    before: &[Diagnostic],
    target: usize,
    after: &[Diagnostic],
    at: TextSize,
    len: TextSize,
) -> bool {
    type Key = (&'static str, String, TextSize, TextSize);
    let mut remaining: Vec<Key> = after
        .iter()
        .map(|d| (d.rule, d.message.clone(), d.range.start(), d.range.end()))
        .collect();
    let moved = |d: &Diagnostic| -> Key {
        let (start, end) = (d.range.start(), d.range.end());
        let after_it = start >= at;
        (
            d.rule,
            d.message.clone(),
            if after_it { start + len } else { start },
            if after_it || end > at { end + len } else { end },
        )
    };
    // The others first: a twin of the target must not stand for it.
    let others = before
        .iter()
        .enumerate()
        .filter(|&(i, _)| i != target)
        .map(|(_, d)| d);
    for d in others {
        let key = moved(d);
        let Some(i) = remaining.iter().position(|k| *k == key) else {
            return false;
        };
        remaining.swap_remove(i);
    }
    let key = moved(&before[target]);
    remaining.iter().all(|k| *k != key) && remaining.is_empty()
}

/// Where the rule list of the first `noqa` directive in `comment` ends: the
/// offset after its last name. `None` when there is no directive or it has
/// no list.
fn noqa_list_end(comment: &str) -> Option<usize> {
    let lower = comment.to_ascii_lowercase();
    for (i, _) in lower.match_indices('#') {
        let rest = lower[i + 1..].trim_start();
        let Some(after) = rest.strip_prefix("noqa") else {
            continue;
        };
        if after.starts_with(is_name_char) {
            continue;
        }
        let list = after.trim_start().strip_prefix(':')?;
        let mut rest = list.trim_start();
        let mut end = None;
        while rest.starts_with(|c: char| c.is_ascii_alphabetic()) {
            let name = rest.find(|c| !is_name_char(c)).unwrap_or(rest.len());
            end = Some(lower.len() - rest.len() + name);
            rest = rest[name..].trim_start();
            rest = rest.strip_prefix(',').unwrap_or(rest).trim_start();
        }
        return end;
    }
    None
}

/// The start of the command a comment trails (`cmd ;# noqa`), when every
/// line break from there to the comment is a backslash continuation outside
/// braces and brackets, so the directive covers the command's every line.
fn trailed_command_start(comment: &SyntaxToken) -> Option<TextSize> {
    let mut prev = comment.prev_sibling_or_token();
    let skip = |e: &Option<SyntaxElement>| {
        e.as_ref()
            .is_some_and(|e| matches!(e.kind(), SyntaxKind::WHITESPACE | SyntaxKind::CONTINUATION))
    };
    while skip(&prev) {
        prev = prev.and_then(|e| e.prev_sibling_or_token());
    }
    let semicolon = prev.filter(|e| e.kind() == SyntaxKind::SEMICOLON)?;
    let mut prev = semicolon.prev_sibling_or_token();
    while skip(&prev) {
        prev = prev.and_then(|e| e.prev_sibling_or_token());
    }
    let SyntaxElement::Node(command) = prev? else {
        return None;
    };
    if command.kind() != SyntaxKind::COMMAND {
        return None;
    }
    // The command's own tokens, then the ones between it and the comment.
    let mut tokens: Vec<SyntaxToken> = command
        .descendants_with_tokens()
        .filter_map(SyntaxElement::into_token)
        .collect();
    let mut next = command.next_sibling_or_token();
    while let Some(SyntaxElement::Token(t)) = next {
        if t == *comment {
            break;
        }
        next = t.next_sibling_or_token();
        tokens.push(t);
    }
    // Tokens between the command and the comment are its siblings, so the
    // climb stops at the command's parent, not at the command.
    let parent = command.parent();
    let continued = tokens.iter().all(|t| {
        !t.text().contains('\n')
            || (t.kind() == SyntaxKind::CONTINUATION
                && !t
                    .parent_ancestors()
                    .take_while(|a| Some(a) != parent.as_ref())
                    .any(|a| matches!(a.kind(), SyntaxKind::BRACED_WORD | SyntaxKind::CMD_SUBST)))
    });
    continued.then(|| command.text_range().start())
}

/// The `# noqa` directive in a comment: `#`, optional whitespace, `noqa`
/// (any case), then optionally `:` and a comma-separated rule list.
fn line_directive(comment: &str) -> Option<Cover> {
    let lower = comment.to_ascii_lowercase();
    for (i, _) in lower.match_indices('#') {
        let rest = lower[i + 1..].trim_start();
        let Some(after) = rest.strip_prefix("noqa") else {
            continue;
        };
        if after.starts_with(is_name_char) {
            continue;
        }
        let names = match after.trim_start().strip_prefix(':') {
            Some(list) => rule_list(list),
            None => Vec::new(),
        };
        return Some(cover_of(names));
    }
    None
}

/// The `# plume: noqa-file` directive in a comment, with its optional rule
/// list separated by commas or spaces.
fn file_directive(comment: &str) -> Option<Cover> {
    let lower = comment.to_ascii_lowercase();
    for (i, _) in lower.match_indices('#') {
        let rest = lower[i + 1..].trim_start();
        let Some(rest) = rest.strip_prefix("plume:") else {
            continue;
        };
        let Some(after) = rest.trim_start().strip_prefix("noqa-file") else {
            continue;
        };
        if after.starts_with(is_name_char) {
            continue;
        }
        let after = after.trim_start();
        let list = after.strip_prefix(':').unwrap_or(after);
        return Some(cover_of(rule_list(list)));
    }
    None
}

fn cover_of(names: Vec<String>) -> Cover {
    if names.is_empty() {
        Cover::All
    } else {
        Cover::Rules(names)
    }
}

fn is_name_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '-' || c == '_'
}

/// The rule names at the start of `text`, separated by commas or
/// whitespace. A name starts with an ASCII letter; the list ends at the
/// first token that doesn't (`--`, `(`).
fn rule_list(text: &str) -> Vec<String> {
    let mut names = Vec::new();
    let mut rest = text.trim_start();
    while rest.starts_with(|c: char| c.is_ascii_alphabetic()) {
        let end = rest.find(|c| !is_name_char(c)).unwrap_or(rest.len());
        names.push(rest[..end].to_owned());
        rest = rest[end..].trim_start();
        rest = rest.strip_prefix(',').unwrap_or(rest).trim_start();
    }
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules(names: &[&str]) -> Cover {
        Cover::Rules(names.iter().map(ToString::to_string).collect())
    }

    #[test]
    fn line_directives() {
        assert_eq!(line_directive("# noqa"), Some(Cover::All));
        assert_eq!(line_directive("#noqa:a,b"), Some(rules(&["a", "b"])));
        assert_eq!(
            line_directive("# NOQA : a , b c"),
            Some(rules(&["a", "b", "c"]))
        );
        assert_eq!(line_directive("# note # noqa: a"), Some(rules(&["a"])));
        assert_eq!(line_directive("# noqa:"), Some(Cover::All));
        assert_eq!(line_directive("# noqanot"), None);
        assert_eq!(line_directive("# plume: noqa-file"), None);
        assert_eq!(line_directive("# no qa"), None);
        assert_eq!(line_directive("# noqa: a b"), Some(rules(&["a", "b"])));
        assert_eq!(line_directive("# noqa -- reason"), Some(Cover::All));
        assert_eq!(line_directive("# noqa: -- reason"), Some(Cover::All));
    }

    #[test]
    fn a_rule_list_ends_after_its_last_name() {
        assert_eq!(noqa_list_end("# noqa: a, b -- why"), Some(12));
        assert_eq!(noqa_list_end("#NOQA:A b"), Some(9));
        assert_eq!(noqa_list_end("# why # noqa: a"), Some(15));
        // No list, no directive, no name.
        assert_eq!(noqa_list_end("# noqa"), None);
        assert_eq!(noqa_list_end("# noqa:"), None);
        assert_eq!(noqa_list_end("# noqa: -- why"), None);
        assert_eq!(noqa_list_end("# why"), None);
        assert_eq!(noqa_list_end("# noqanot: a"), None);
    }

    #[test]
    fn file_directives() {
        assert_eq!(file_directive("# plume: noqa-file"), Some(Cover::All));
        assert_eq!(
            file_directive("#plume:noqa-file a b,c"),
            Some(rules(&["a", "b", "c"]))
        );
        assert_eq!(file_directive("# plume: noqa-file: a"), Some(rules(&["a"])));
        assert_eq!(
            file_directive("# plume: noqa-file -- legacy"),
            Some(Cover::All)
        );
        assert_eq!(file_directive("# noqa-file"), None);
        assert_eq!(file_directive("# plume: noqa-filex"), None);
    }
}

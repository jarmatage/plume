//! `comment-continuation`: a comment line that ends in a backslash, which
//! makes the next line part of the comment.
//!
//! Swallowing a line that is a comment itself or blank changes nothing, and
//! a swallowed line indented deeper than the comment's column is the rest of a
//! commented-out command (`##Log ... -\` and its continued arguments), so
//! neither is reported. Nor is the way a script run by `sh` starts `tclsh`: a
//! comment of the file's leading comment block that swallows an `exec` line.

use plume_syntax::{SyntaxElement, SyntaxKind, SyntaxToken, TextRange, TextSize};

use crate::context::Ctx;

const RULE: &str = "comment-continuation";

pub(crate) fn run(cx: &mut Ctx) {
    let comments: Vec<_> = cx
        .root
        .descendants_with_tokens()
        .filter_map(SyntaxElement::into_token)
        .filter(|t| t.kind() == SyntaxKind::COMMENT)
        .collect();
    for comment in comments {
        let text = comment.text();
        let start = usize::from(comment.text_range().start());
        let line_start = cx.text[..start].rfind('\n').map_or(0, |n| n + 1);
        let column = width(&cx.text[line_start..start]);
        let leading = in_leading_block(&comment);
        for (i, _) in text.match_indices('\n') {
            let before = &text[..i];
            let backslashes = before.len() - before.trim_end_matches('\\').len();
            if backslashes.is_multiple_of(2) {
                continue;
            }
            let rest = &text[i + 1..];
            let swallowed = &rest[..rest.find('\n').unwrap_or(rest.len())];
            let content = swallowed.trim_start_matches(is_blank);
            if content.is_empty() || content.starts_with('#') {
                continue;
            }
            if indent(swallowed) > column || (leading && is_exec(content)) {
                continue;
            }
            let at = TextSize::from(u32::try_from(start + i - 1).unwrap_or(u32::MAX));
            cx.report(
                RULE,
                TextRange::at(at, TextSize::from(1)),
                "comment ends in \"\\\", so the next line is part of the comment".into(),
                None,
            );
        }
    }
}

/// Whether only comments and blank lines come before `comment` in the file.
fn in_leading_block(comment: &SyntaxToken) -> bool {
    comment.parent().is_some_and(|p| p.parent().is_none())
        && std::iter::successors(comment.prev_sibling_or_token(), |e| {
            e.prev_sibling_or_token()
        })
        .all(|e| {
            matches!(
                e.kind(),
                SyntaxKind::COMMENT | SyntaxKind::WHITESPACE | SyntaxKind::NEWLINE
            )
        })
}

/// Whether the line `content` is a command `exec`.
fn is_exec(content: &str) -> bool {
    content
        .strip_prefix("exec")
        .is_some_and(|rest| rest.starts_with(is_blank))
}

fn is_blank(c: char) -> bool {
    matches!(c, ' ' | '\t')
}

/// The width of a line's leading blanks.
fn indent(line: &str) -> usize {
    width(&line[..line.len() - line.trim_start_matches(is_blank).len()])
}

/// The display width of `text`, with tab stops every 8 columns.
fn width(text: &str) -> usize {
    text.chars()
        .fold(0, |w, c| if c == '\t' { w / 8 * 8 + 8 } else { w + 1 })
}

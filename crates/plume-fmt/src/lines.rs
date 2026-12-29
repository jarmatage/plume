//! Formatting some of a text's lines.

use std::ops::{Range, RangeInclusive};

use plume_analysis::parse_source;
use plume_signatures::Registry;
use plume_syntax::{SyntaxKind, SyntaxNode, TextRange, TextSize, split_bom, split_tail};

use crate::formatted::Check;
use crate::{FormatError, FormatOptions, Formatted, format_text, starts_with_crlf};

/// Format the commands on `lines` of `text`, 0-based and ended by `\r\n`,
/// `\n` or a lone `\r`: the whole text, with only their lines changed, to
/// what [`format()`](crate::format()) gives for them.
///
/// What is formatted is the smallest run of whole commands and comments of
/// one script that covers the lines and shares none with anything else, in
/// `text` or once it is formatted. Blank lines around it stay, and so do the
/// line endings outside it. Blank lines alone change nothing, and all the
/// lines give what [`format()`](crate::format()) gives.
///
/// # Errors
///
/// `text` has a syntax error, also outside `lines`.
pub fn format_lines<'a>(
    text: &'a str,
    registry: &'a Registry,
    options: FormatOptions,
    lines: Range<u32>,
) -> Result<Formatted<'a>, FormatError> {
    let output = lines_text(text, registry, options, lines)?;
    Ok(Formatted::new(text, registry, output, Check::Content))
}

/// The text of [`format_lines`].
fn lines_text(
    text: &str,
    registry: &Registry,
    options: FormatOptions,
    lines: Range<u32>,
) -> Result<String, FormatError> {
    let (text, tail) = split_tail(text);
    let mut out = script_lines(text, registry, options, lines)?;
    out.push_str(tail);
    Ok(out)
}

/// [`lines_text`] of a text without a Ctrl-Z.
fn script_lines(
    text: &str,
    registry: &Registry,
    options: FormatOptions,
    lines: Range<u32>,
) -> Result<String, FormatError> {
    let formatted = format_text(text, registry, options)?;
    let (_, body) = split_bom(text);
    let before = Side::new(body, registry);
    let last = u32::try_from(before.starts.len() - 1).unwrap_or(u32::MAX);
    if lines.start == 0 && lines.end >= last {
        return Ok(formatted);
    }
    let Some(selected) = before.not_blank(lines) else {
        return Ok(text.to_owned());
    };
    let after = Side::new(split_bom(&formatted).1, registry);
    let (old, new) = match runs(&before, &after, selected) {
        Found::Lines(old, new) => (old, new),
        Found::Nothing => return Ok(text.to_owned()),
        Found::Mismatch => return Ok(formatted),
    };

    // The lines of the normalized text are those of `text`.
    let raw = line_starts(body);
    let bom = &text[..text.len() - body.len()];
    let mut out = String::with_capacity(text.len());
    out.push_str(bom);
    out.push_str(&body[..raw[*old.start()]]);
    let run = after.starts[*new.start()]..after.starts[*new.end() + 1];
    let run = &after.text[run];
    // As in `format`: past the start of a file U+FEFF is part of a word.
    if out.is_empty() && run.starts_with('\u{feff}') {
        out.push('\n');
    }
    if starts_with_crlf(body) {
        out.push_str(&run.replace('\n', "\r\n"));
    } else {
        out.push_str(run);
    }
    out.push_str(&body[raw[*old.end() + 1]..]);
    Ok(out)
}

/// What [`runs`] found.
enum Found {
    /// The lines of the run in the text and in its formatting.
    Lines(RangeInclusive<usize>, RangeInclusive<usize>),
    /// The lines hold only `;`s and continuations that belong to no item.
    Nothing,
    /// The two trees don't correspond, which is a bug: the whole formatting
    /// is for the check of its meaning to refuse.
    Mismatch,
}

/// The run of items that covers the lines `selected`.
fn runs(before: &Side, after: &Side, selected: RangeInclusive<usize>) -> Found {
    let range = before.content(selected.clone());
    let around = before.root.covering_element(range);
    let scripts = around
        .ancestors()
        .filter(|n| n.kind() == SyntaxKind::SCRIPT);
    for script in scripts {
        let nth = scripts_of(&before.root)
            .take_while(|s| *s != script)
            .count();
        let Some(output) = scripts_of(&after.root).nth(nth) else {
            return Found::Mismatch;
        };
        let (was, now) = (before.items(&script), after.items(&output));
        if was.len() != now.len() {
            return Found::Mismatch;
        }
        let touches = |item: &Item| item.start <= *selected.end() && item.end >= *selected.start();
        let (Some(mut first), Some(mut last)) =
            (was.iter().position(touches), was.iter().rposition(touches))
        else {
            return Found::Nothing;
        };
        // In either text, item `b` and the one before it can't be parted at
        // a line end.
        let joined = |b: usize| {
            !was[b].after_newline
                || was[b - 1].end == was[b].start
                || now[b - 1].end == now[b].start
        };
        while first > 0 && joined(first) {
            first -= 1;
        }
        while last + 1 < was.len() && joined(last + 1) {
            last += 1;
        }
        let old = was[first].start..=was[last].end;
        let new = now[first].start..=now[last].end;
        if before.is_whole(&script, &old) && after.is_whole(&output, &new) {
            return Found::Lines(old, new);
        }
    }
    Found::Nothing
}

/// The scripts of a tree in order.
fn scripts_of(root: &SyntaxNode) -> impl Iterator<Item = SyntaxNode> {
    root.descendants()
        .filter(|n| n.kind() == SyntaxKind::SCRIPT)
}

/// A command or comment of a script, with the `;`s and continuations around
/// it, whose line breaks end no line of the script.
struct Item {
    /// Its first line.
    start: usize,
    /// Its last line.
    end: usize,
    /// A newline is between it and the item before it.
    after_newline: bool,
}

/// A text with `\n` line endings, its lines and its tree.
struct Side {
    text: String,
    /// Where each line starts, and the end of the text.
    starts: Vec<usize>,
    root: SyntaxNode,
}

impl Side {
    fn new(text: &str, registry: &Registry) -> Side {
        let text = plume_syntax::as_sourced(text).into_owned();
        Side {
            starts: line_starts(&text),
            root: parse_source(&text, registry).parse.syntax_node(),
            text,
        }
    }

    /// The first and last of `lines` that aren't blank.
    fn not_blank(&self, lines: Range<u32>) -> Option<RangeInclusive<usize>> {
        let index = |n: u32| usize::try_from(n).unwrap_or(usize::MAX);
        let end = index(lines.end).min(self.starts.len() - 1);
        let mut found = (index(lines.start)..end).filter(|&line| {
            !self.text[self.starts[line]..self.starts[line + 1]]
                .trim()
                .is_empty()
        });
        let first = found.next()?;
        Some(first..=found.next_back().unwrap_or(first))
    }

    /// The range of `lines`, which aren't blank at either end, without the
    /// white space around them.
    fn content(&self, lines: RangeInclusive<usize>) -> TextRange {
        let start = self.starts[*lines.start()];
        let text = &self.text[start..self.starts[*lines.end() + 1]];
        let skipped = text.len() - text.trim_start().len();
        TextRange::at(size(start + skipped), size(text.trim().len()))
    }

    /// The lines of each command and comment of `script`.
    fn items(&self, script: &SyntaxNode) -> Vec<Item> {
        // The end of the text is on its last line.
        let starts = &self.starts[1..self.starts.len() - 1];
        let line = |at: TextSize| starts.partition_point(|&start| start <= usize::from(at));
        let mut items: Vec<Item> = Vec::new();
        let mut after_newline = false;
        // Where the `;`s and continuations before the next item start.
        let mut leading = None;
        for element in script.children_with_tokens() {
            let range = element.text_range();
            match element.kind() {
                SyntaxKind::WHITESPACE => {}
                SyntaxKind::NEWLINE => {
                    after_newline = true;
                    leading = None;
                }
                SyntaxKind::SEMICOLON | SyntaxKind::CONTINUATION => match items.last_mut() {
                    Some(item) if !after_newline => item.end = line(range.end()),
                    _ => {
                        leading.get_or_insert(line(range.start()));
                    }
                },
                _ => {
                    items.push(Item {
                        start: leading.take().unwrap_or_else(|| line(range.start())),
                        end: line(range.end()),
                        after_newline,
                    });
                    after_newline = false;
                }
            }
        }
        items
    }

    /// Whether `lines` hold nothing that is outside `script`.
    fn is_whole(&self, script: &SyntaxNode, lines: &RangeInclusive<usize>) -> bool {
        let range = script.text_range();
        // The line ending after the last line can belong to the script only.
        let end = self.starts[*lines.end() + 1];
        self.starts[*lines.start()] >= usize::from(range.start()) && end <= usize::from(range.end())
    }
}

/// Where each line of `text` starts, and the end of the text.
fn line_starts(text: &str) -> Vec<usize> {
    let bytes = text.as_bytes();
    let mut starts = vec![0];
    for (i, b) in bytes.iter().enumerate() {
        if *b == b'\n' || (*b == b'\r' && bytes.get(i + 1) != Some(&b'\n')) {
            starts.push(i + 1);
        }
    }
    if starts.last() != Some(&text.len()) || text.is_empty() {
        starts.push(text.len());
    }
    starts
}

fn size(n: usize) -> TextSize {
    TextSize::from(u32::try_from(n).unwrap_or(u32::MAX))
}

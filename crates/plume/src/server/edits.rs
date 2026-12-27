//! Text edits from a line diff.

use std::time::{Duration, Instant};

use lsp_types::{Position, Range, TextEdit};
use similar::{Algorithm, DiffTag, capture_diff_slices_deadline};

/// How long the diff of two texts may take: after it `similar` approximates
/// and the edits are cruder, but still turn the old text into the new.
pub const DIFF_TIMEOUT: Duration = Duration::from_millis(500);

/// The lines of `text` as LSP ends them: at `\r\n`, `\n` and a lone `\r`,
/// each keeping its terminator.
fn lines(text: &str) -> Vec<&str> {
    let bytes = text.as_bytes();
    let mut lines = Vec::new();
    let mut start = 0;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\r' if bytes.get(i + 1) == Some(&b'\n') => {
                lines.push(&text[start..i + 2]);
                i += 2;
                start = i;
            }
            b'\r' | b'\n' => {
                lines.push(&text[start..=i]);
                i += 1;
                start = i;
            }
            _ => i += 1,
        }
    }
    if start < text.len() {
        lines.push(&text[start..]);
    }
    lines
}

/// The position of the start of line `index` of `old`; past the last line
/// it is the end of the text, which is no line start when the last line has
/// no terminator.
fn line_start(old: &[&str], index: usize) -> Position {
    let line = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
    match old.get(index) {
        Some(_) => Position::new(line(index), 0),
        None => match old.last() {
            None => Position::new(0, 0),
            Some(last) if last.ends_with(['\r', '\n']) => Position::new(line(old.len()), 0),
            Some(last) => Position::new(
                line(old.len() - 1),
                u32::try_from(last.encode_utf16().count()).unwrap_or(u32::MAX),
            ),
        },
    }
}

/// The edits that make `old` into `new`: one for each run of changed lines
/// of a line diff, replacing whole lines. Equal texts give none.
pub fn line_edits(old: &str, new: &str) -> Vec<TextEdit> {
    if old == new {
        return Vec::new();
    }
    let (old_lines, new_lines) = (lines(old), lines(new));
    let deadline = Instant::now().checked_add(DIFF_TIMEOUT);
    let ops = capture_diff_slices_deadline(Algorithm::Myers, &old_lines, &new_lines, deadline);
    let mut edits = Vec::new();
    // The run of changed lines being collected: old and new line ranges.
    let mut run: Option<(usize, usize, usize, usize)> = None;
    let mut flush = |run: &mut Option<(usize, usize, usize, usize)>| {
        if let Some((old_start, old_end, new_start, new_end)) = run.take() {
            edits.push(TextEdit {
                range: Range::new(
                    line_start(&old_lines, old_start),
                    line_start(&old_lines, old_end),
                ),
                new_text: new_lines[new_start..new_end].concat(),
            });
        }
    };
    for op in ops {
        let (old_range, new_range) = (op.old_range(), op.new_range());
        if op.tag() == DiffTag::Equal {
            flush(&mut run);
        } else {
            let (old_start, new_start) =
                run.map_or((old_range.start, new_range.start), |r| (r.0, r.2));
            run = Some((old_start, old_range.end, new_start, new_range.end));
        }
    }
    flush(&mut run);
    edits
}

#[cfg(test)]
mod tests {
    use std::fmt::Write;

    use super::*;

    /// The byte offset of an LSP position in `text`.
    fn offset(text: &str, position: Position) -> usize {
        let mut starts = vec![0];
        let mut chars = text.char_indices().peekable();
        while let Some((i, c)) = chars.next() {
            match c {
                '\r' if chars.peek().is_some_and(|&(_, next)| next == '\n') => {}
                '\r' | '\n' => starts.push(i + 1),
                _ => {}
            }
        }
        let Some(&start) = starts.get(position.line as usize) else {
            panic!("line {} is past the end of {text:?}", position.line);
        };
        let mut units = 0;
        for (i, c) in text[start..].char_indices() {
            if units >= position.character {
                return start + i;
            }
            assert!(c != '\r' && c != '\n', "character past the end of its line");
            units += u32::try_from(c.len_utf16()).unwrap();
        }
        assert_eq!(
            units, position.character,
            "character past the end of {text:?}"
        );
        text.len()
    }

    fn apply(text: &str, edits: &[TextEdit]) -> String {
        let mut out = text.to_owned();
        let mut resolved: Vec<_> = edits
            .iter()
            .map(|e| {
                (
                    offset(text, e.range.start),
                    offset(text, e.range.end),
                    e.new_text.as_str(),
                )
            })
            .collect();
        resolved.sort_by_key(|r| r.0);
        for (start, end, new) in resolved.into_iter().rev() {
            out.replace_range(start..end, new);
        }
        out
    }

    #[test]
    fn edits_turn_the_old_text_into_the_new() {
        let rows: [(&str, &str); 14] = [
            ("a\nb\nc\n", "a\nB\nc\n"),
            ("set  a 1\r\nset b  2\r\n", "set a 1\r\nset b 2\r\n"),
            // Mixed endings made CRLF.
            ("a\r\nb\n", "a\r\nb\r\n"),
            // A lone `\r` made `\n`.
            ("a\rb\r", "a\nb\n"),
            ("\u{feff}set  a 1\n", "\u{feff}set a 1\n"),
            // No final newline, with an astral character on the last line.
            ("x 😀", "x 😀\n"),
            ("a\nx 😀 y", "a\nx 😀 z\n"),
            ("a\n", "a\nb\n"),
            ("a", "a\nb"),
            ("b\nc\n", "c\n"),
            ("", "a\n"),
            ("a\n", ""),
            ("a\nb\nc\nd\ne\n", "A\nb\nc\nd\nE\n"),
            ("a\n\n\nb\n", "a\n\nb\n"),
        ];
        for (old, new) in rows {
            let edits = line_edits(old, new);
            assert!(!edits.is_empty(), "{old:?}");
            assert_eq!(apply(old, &edits), new, "{old:?} -> {new:?}: {edits:?}");
        }
    }

    #[test]
    fn equal_texts_give_no_edit() {
        assert_eq!(line_edits("a\nb", "a\nb"), [] as [TextEdit; 0]);
        assert_eq!(line_edits("", ""), [] as [TextEdit; 0]);
    }

    #[test]
    fn each_run_of_changed_lines_is_one_edit_of_whole_lines() {
        let edits = line_edits("a\nb\nc\nd\ne\n", "A\nb\nc\nd\nE\n");
        let spans: Vec<_> = edits
            .iter()
            .map(|e| (e.range.start.line, e.range.end.line, e.new_text.as_str()))
            .collect();
        assert_eq!(spans, [(0, 1, "A\n"), (4, 5, "E\n")]);
        // A change of line endings alone is an edit.
        assert_eq!(line_edits("a\n", "a\r\n").len(), 1);
    }

    #[test]
    fn the_end_of_a_last_line_without_a_terminator_is_on_that_line() {
        let edits = line_edits("a\nx 😀", "a\nx 😀\n");
        assert_eq!(edits.len(), 1);
        assert_eq!(edits[0].range.start, Position::new(1, 0));
        assert_eq!(edits[0].range.end, Position::new(1, 4));
    }

    #[test]
    fn a_large_diff_still_gives_the_new_text() {
        let (mut old, mut new) = (String::new(), String::new());
        for i in 0..4_000 {
            let _ = writeln!(old, "set a{i} {i}");
            let _ = writeln!(new, "set a{} {i}", (i * 7919) % 4_000);
        }
        let edits = line_edits(&old, &new);
        assert_eq!(apply(&old, &edits), new);
    }
}

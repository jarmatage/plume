use rowan::TextSize;

use crate::saturate;

/// A 0-based line and column. `col` counts chars from the start of the line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LineCol {
    /// The line, from 0.
    pub line: u32,
    /// The column in chars, from 0.
    pub col: u32,
}

/// Maps byte offsets to line/column. Lines are split on `\n` only.
#[derive(Debug, Clone)]
pub struct LineIndex {
    line_starts: Vec<u32>,
    text: String,
}

impl LineIndex {
    /// Indexes the line starts of `text`.
    #[must_use]
    pub fn new(text: &str) -> LineIndex {
        let mut line_starts = vec![0];
        for (i, b) in text.bytes().enumerate() {
            if b == b'\n' {
                line_starts.push(saturate(i + 1));
            }
        }
        LineIndex {
            line_starts,
            text: text.to_owned(),
        }
    }

    /// The line and column of byte `offset`. An offset past the end of the
    /// text is taken as the end, and an offset inside a char counts that char.
    #[must_use]
    pub fn line_col(&self, offset: TextSize) -> LineCol {
        let off = u32::from(offset);
        let line = self.line_starts.partition_point(|&s| s <= off) - 1;
        let start = self.line_starts[line] as usize;
        let end = (off as usize).min(self.text.len());
        // Counts chars starting before `end`; never slices mid-char.
        let col = self.text[start..]
            .char_indices()
            .take_while(|&(i, _)| start + i < end)
            .count();
        LineCol {
            line: saturate(line),
            col: saturate(col),
        }
    }

    /// The line holding byte `offset`, without its `\n`. An offset past the
    /// end of the text is on the last line, and one inside a char is on that
    /// char's line.
    #[must_use]
    pub fn line(&self, offset: TextSize) -> &str {
        let off = u32::from(offset);
        let line = self.line_starts.partition_point(|&s| s <= off) - 1;
        let start = self.line_starts[line] as usize;
        let end = self
            .line_starts
            .get(line + 1)
            .map_or(self.text.len(), |&next| next as usize - 1);
        &self.text[start..end]
    }

    /// [`line_col`](Self::line_col) with `col` in UTF-16 code units, as the
    /// Language Server Protocol counts: a char outside the Basic
    /// Multilingual Plane is two.
    #[must_use]
    pub fn line_col_utf16(&self, offset: TextSize) -> LineCol {
        let off = u32::from(offset);
        let line = self.line_starts.partition_point(|&s| s <= off) - 1;
        let start = self.line_starts[line] as usize;
        let end = (off as usize).min(self.text.len());
        let col: usize = self.text[start..]
            .char_indices()
            .take_while(|&(i, _)| start + i < end)
            .map(|(_, c)| c.len_utf16())
            .sum();
        LineCol {
            line: saturate(line),
            col: saturate(col),
        }
    }

    /// The inverse of [`line_col_utf16`](Self::line_col_utf16): the byte
    /// offset of a position whose column counts UTF-16 code units, as a
    /// client sends it. A column past the end of its line is the end of the
    /// line (before its `\n`, and before a `\r` that ends it), a line past
    /// the last is the end of the text, and a column inside a surrogate pair
    /// is the start of that character.
    #[must_use]
    pub fn offset_utf16(&self, at: LineCol) -> TextSize {
        let end_of_text = TextSize::from(saturate(self.text.len()));
        let Some(&start) = usize::try_from(at.line)
            .ok()
            .and_then(|line| self.line_starts.get(line))
        else {
            return end_of_text;
        };
        let start = start as usize;
        let next = usize::try_from(at.line)
            .ok()
            .and_then(|line| self.line_starts.get(line + 1));
        // Up to, not including, the `\n` that ends the line.
        let mut end = next.map_or(self.text.len(), |&n| n as usize - 1);
        if self.text[start..end].ends_with('\r') {
            end -= 1;
        }
        let mut units = 0u32;
        for (i, c) in self.text[start..end].char_indices() {
            units = units.saturating_add(saturate(c.len_utf16()));
            // `at.col` is at the start of this character, or inside it.
            if at.col < units {
                return TextSize::from(saturate(start + i));
            }
        }
        TextSize::from(saturate(end))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offset_utf16_inverts_line_col_utf16() {
        let text = "a\né😀b c\n\nlast";
        let index = LineIndex::new(text);
        for (offset, _) in text.char_indices() {
            let offset = TextSize::from(saturate(offset));
            assert_eq!(
                index.offset_utf16(index.line_col_utf16(offset)),
                offset,
                "{offset:?}"
            );
        }
    }

    #[test]
    fn offset_utf16_clamps_to_the_line_and_the_text() {
        let index = LineIndex::new("ab\n😀x\nend");
        let at = |line: u32, col: u32| u32::from(index.offset_utf16(LineCol { line, col }));
        // Past the end of a line: its end, not the next line.
        assert_eq!(at(0, 9), 2);
        assert_eq!(at(1, 9), 8);
        // The last line has no `\n`, and a line past the end is the end.
        assert_eq!(at(2, 9), 12);
        assert_eq!(at(3, 0), 12);
        assert_eq!(at(99, 99), 12);
        // Inside a surrogate pair: the start of the character.
        assert_eq!(at(1, 0), 3);
        assert_eq!(at(1, 1), 3);
        assert_eq!(at(1, 2), 7);
        // An empty line, and the start of an empty text.
        assert_eq!(
            u32::from(LineIndex::new("a\n\nb").offset_utf16(LineCol { line: 1, col: 5 })),
            2
        );
        assert_eq!(
            u32::from(LineIndex::new("").offset_utf16(LineCol { line: 0, col: 3 })),
            0
        );
    }

    #[test]
    fn offset_utf16_stops_before_the_carriage_return_of_a_crlf_line() {
        let index = LineIndex::new("ab\r\ncd\r\n");
        let at = |line: u32, col: u32| u32::from(index.offset_utf16(LineCol { line, col }));
        assert_eq!(at(0, 2), 2);
        assert_eq!(at(0, 9), 2);
        assert_eq!(at(1, 1), 5);
        assert_eq!(at(1, 9), 6);
        // The empty last line.
        assert_eq!(at(2, 0), 8);
    }

    #[test]
    fn line_is_the_text_of_the_line_holding_the_offset() {
        let text = "ab\n\né😀 c\nlast";
        let index = LineIndex::new(text);
        let at = |n: u32| index.line(TextSize::from(n));
        assert_eq!(at(0), "ab");
        // The `\n` that ends a line is on that line.
        assert_eq!(at(2), "ab");
        // An empty line.
        assert_eq!(at(3), "");
        // Inside a char, and at the `\n` after a surrogate pair.
        assert_eq!(at(5), "é😀 c");
        assert_eq!(at(12), "é😀 c");
        assert_eq!(at(13), "last");
        // The end of the text, and past it.
        assert_eq!(at(17), "last");
        assert_eq!(at(500), "last");
        assert_eq!(LineIndex::new("").line(TextSize::from(0)), "");
        assert_eq!(LineIndex::new("a\n").line(TextSize::from(2)), "");
    }

    #[test]
    fn second_line() {
        assert_eq!(
            LineIndex::new("ab\ncd").line_col(4.into()),
            LineCol { line: 1, col: 1 }
        );
    }
    #[test]
    fn multibyte_counts_chars() {
        assert_eq!(
            LineIndex::new("é\nxé y").line_col(7.into()),
            LineCol { line: 1, col: 3 }
        );
    }
    #[test]
    fn crlf_line_start() {
        assert_eq!(
            LineIndex::new("a\r\nb").line_col(3.into()),
            LineCol { line: 1, col: 0 }
        );
    }
    #[test]
    fn end_of_text() {
        assert_eq!(
            LineIndex::new("ab").line_col(2.into()),
            LineCol { line: 0, col: 2 }
        );
    }
    #[test]
    fn utf16_counts_two_units_for_an_astral_char() {
        // `😀` is 4 bytes, 1 char and 2 UTF-16 units; `é` is 2 bytes and 1 unit.
        let index = LineIndex::new("a\né😀b c");
        let at = |offset: u32| index.line_col_utf16(offset.into());
        assert_eq!(at(2), LineCol { line: 1, col: 0 });
        assert_eq!(at(4), LineCol { line: 1, col: 1 });
        assert_eq!(at(8), LineCol { line: 1, col: 3 });
        assert_eq!(at(9), LineCol { line: 1, col: 4 });
        // Inside the astral char counts that char, as `line_col` does.
        assert_eq!(at(6), LineCol { line: 1, col: 3 });
        assert_eq!(index.line_col(6.into()), LineCol { line: 1, col: 2 });
        // Past the end is the end.
        assert_eq!(at(99), LineCol { line: 1, col: 6 });
    }
    #[test]
    fn utf16_is_line_col_on_ascii() {
        let index = LineIndex::new("ab\ncd\n");
        for offset in 0..=6u32 {
            assert_eq!(
                index.line_col_utf16(offset.into()),
                index.line_col(offset.into())
            );
        }
    }
    #[test]
    fn empty_text() {
        assert_eq!(
            LineIndex::new("").line_col(0.into()),
            LineCol { line: 0, col: 0 }
        );
    }
}

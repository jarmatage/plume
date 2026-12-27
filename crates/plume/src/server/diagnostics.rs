//! Findings as LSP diagnostics.

use lsp_types::{Diagnostic, DiagnosticSeverity, NumberOrString, Position, Range};
use plume_lint::Severity;
use plume_syntax::{LineCol, LineIndex, TextSize};

use crate::check::Linted;

/// The findings of a document as diagnostics, in `lint_in`'s order: the
/// rule name is the `code` and the `source` is `plume`.
pub fn to_lsp(linted: &Linted) -> Vec<Diagnostic> {
    linted
        .diagnostics
        .iter()
        .map(|found| diagnostic(linted, found))
        .collect()
}

/// The client's position of `offset`, an offset of the text `index` was
/// made from; `bom` is whether the client's text starts with a byte order
/// mark.
///
/// Positions are 0-based lines and UTF-16 code units. The line and the
/// place on it are those of the client's text although the offsets are
/// those of the text read as Tcl reads it: LSP ends a line at `\r\n`, `\n`
/// and `\r`, as that reading does. A byte order mark is one character of
/// line 0 for the client and none for plume.
pub fn position(index: &LineIndex, bom: bool, offset: TextSize) -> Position {
    let at = index.line_col_utf16(offset);
    let bom = u32::from(bom && at.line == 0);
    Position::new(at.line, at.col.saturating_add(bom))
}

/// The offset of the client's `position`, in the text `index` was made
/// from: the inverse of [`position`]. On line 0 of a text with a byte
/// order mark the client's first character is the mark itself, which is no
/// part of the text.
pub fn offset(index: &LineIndex, bom: bool, position: Position) -> TextSize {
    let col = if bom && position.line == 0 {
        position.character.saturating_sub(1)
    } else {
        position.character
    };
    index.offset_utf16(LineCol {
        line: position.line,
        col,
    })
}

/// A finding of `linted` as a diagnostic.
pub fn diagnostic(linted: &Linted, found: &plume_lint::Diagnostic) -> Diagnostic {
    Diagnostic {
        range: Range::new(
            position(&linted.index, linted.bom, found.range.start()),
            position(&linted.index, linted.bom, found.range.end()),
        ),
        severity: Some(match found.severity {
            Severity::Error => DiagnosticSeverity::ERROR,
            Severity::Warning => DiagnosticSeverity::WARNING,
        }),
        code: Some(NumberOrString::String(found.rule.to_owned())),
        source: Some("plume".to_owned()),
        message: found.message.clone(),
        ..Diagnostic::default()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use plume_lint::LintOptions;
    use plume_signatures::Registry;
    use plume_syntax::{LineIndex, TextRange, normalize_line_endings, split_bom};

    use super::*;

    /// `((line, character), (line, character))` of a range's start and end.
    type Span = ((u32, u32), (u32, u32));

    /// The LSP range of the first `needle` in `raw`, as `((line, character),
    /// (line, character))`, reading `raw` as `lint_source` does.
    fn range_of(raw: &str, needle: &str) -> Span {
        let (bom, text) = split_bom(raw);
        let text = normalize_line_endings(text);
        let start = text.find(needle).expect("the needle is in the text");
        let range = TextRange::new(
            TextSize::try_from(start).unwrap(),
            TextSize::try_from(start + needle.len()).unwrap(),
        );
        let linted = Linted {
            diagnostics: vec![plume_lint::Diagnostic {
                rule: "syntax-error",
                severity: Severity::Error,
                range,
                message: "a message".to_owned(),
                fix: None,
            }],
            index: LineIndex::new(&text),
            bom,
            eol: "\n",
            text: text.to_string(),
            registry: Arc::new(Registry::bundled()),
            options: LintOptions::default(),
        };
        let found = to_lsp(&linted);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].severity, Some(DiagnosticSeverity::ERROR));
        assert_eq!(
            found[0].code,
            Some(NumberOrString::String("syntax-error".to_owned()))
        );
        assert_eq!(found[0].source.as_deref(), Some("plume"));
        assert_eq!(found[0].message, "a message");
        let Range { start, end } = found[0].range;
        ((start.line, start.character), (end.line, end.character))
    }

    #[test]
    fn positions_are_the_clients() {
        let rows: &[(&str, &str, Span)] = &[
            ("set x 1\nputs $y\n", "$y", ((1, 5), (1, 7))),
            // An astral character before the range is two units.
            ("puts \"😀\" $y", "$y", ((0, 10), (0, 12))),
            // One inside the range too.
            ("puts 😀😀 z", "😀😀", ((0, 5), (0, 9))),
            // A character of the BMP is one, whatever its bytes.
            ("puts \"é€\" $y", "$y", ((0, 10), (0, 12))),
            // A BOM is a character of line 0, and of no other line.
            ("\u{feff}puts $y\n", "$y", ((0, 6), (0, 8))),
            ("\u{feff}set x 1\nputs $y\n", "$y", ((1, 5), (1, 7))),
            // CRLF and a lone CR end a line, for the client as for Tcl.
            ("set x 1\r\nputs $y\r\n", "$y", ((1, 5), (1, 7))),
            ("set x 1\rputs $y\r", "$y", ((1, 5), (1, 7))),
            ("a\r\n\rb\n\r\nputs $y", "$y", ((4, 5), (4, 7))),
            // A range over a line ending.
            ("a {\r\n} b", "{\n}", ((0, 2), (1, 1))),
        ];
        for (raw, needle, expected) in rows {
            assert_eq!(range_of(raw, needle), *expected, "{raw:?}");
        }
    }

    #[test]
    fn offsets_are_the_inverse_of_positions() {
        let rows: &[(&str, bool)] = &[
            ("set x 1\nputs $y\n", false),
            ("puts \"😀\" $y\nnext 😀 line", false),
            ("\nputs $y\n", true),
        ];
        for &(text, bom) in rows {
            let index = LineIndex::new(text);
            for (at, _) in text.char_indices() {
                let at = TextSize::try_from(at).unwrap();
                assert_eq!(
                    offset(&index, bom, position(&index, bom, at)),
                    at,
                    "{text:?}"
                );
            }
        }
        // The mark is column 0 of line 0 and maps to the start of the text.
        let index = LineIndex::new("ab\n");
        assert_eq!(offset(&index, true, Position::new(0, 0)), TextSize::from(0));
        assert_eq!(offset(&index, true, Position::new(0, 1)), TextSize::from(0));
        assert_eq!(offset(&index, true, Position::new(0, 2)), TextSize::from(1));
        // Another line is not shifted.
        assert_eq!(offset(&index, true, Position::new(1, 0)), TextSize::from(3));
    }

    #[test]
    fn a_warning_has_severity_2() {
        let linted = Linted {
            diagnostics: vec![plume_lint::Diagnostic {
                rule: "trailing-whitespace",
                severity: Severity::Warning,
                range: TextRange::new(0.into(), 1.into()),
                message: String::new(),
                fix: None,
            }],
            index: LineIndex::new(" "),
            bom: false,
            eol: "\n",
            text: " ".to_owned(),
            registry: Arc::new(Registry::bundled()),
            options: LintOptions::default(),
        };
        let found = to_lsp(&linted);
        assert_eq!(found[0].severity, Some(DiagnosticSeverity::WARNING));
        assert_eq!(serde_json::to_value(&found[0]).unwrap()["severity"], 2);
    }
}

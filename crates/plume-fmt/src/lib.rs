//! The Tcl formatter.
//!
//! Formatting regenerates only the *owned trivia* — `WHITESPACE`,
//! `NEWLINE`, `SEMICOLON` and `CONTINUATION` tokens directly under a
//! `SCRIPT`, `COMMAND`, expression node or `ARM_LIST` — and the indentation
//! of lines that start in it. Every other token is copied byte for byte, so
//! no string value ever changes. Text with a script or list syntax error is
//! refused rather than guessed at; an expression with a syntax error keeps
//! its own trivia.
//!
//! Some text is kept as written: the lines after a `# plume-format off`
//! comment, up to `# plume-format on` or the end of the script, and the
//! `after` scripts of a file that cancels one by its text.
//!
//! A line longer than [`FormatOptions::line_length`] is broken where that
//! changes no value.
//!
//! Line endings are read the way Tcl's `source` reads them (`-translation
//! auto`): `\r\n` and a lone `\r` are each one `\n`, also inside braced
//! words. The output uses `\r\n` throughout if the input's first line
//! ending was one, and `\n` otherwise.
//!
//! ```
//! let registry = plume_signatures::Registry::bundled();
//! let options = plume_fmt::FormatOptions::default();
//! let formatted = plume_fmt::format("if {$a} {\nputs  hi\n}\n", &registry, options)?;
//! let out = formatted.verified()?;
//! assert_eq!(out, "if {$a} {\n    puts hi\n}\n");
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

mod arms;
mod expr;
mod formatted;
mod kept;
mod lines;
mod printer;
mod script;
pub mod verify;
mod wrap;

use std::fmt;

use plume_analysis::parse_source;
use plume_signatures::Registry;
use plume_syntax::{LineIndex, SyntaxErrorKind, as_sourced, split_bom, split_tail};

pub use crate::formatted::Formatted;
pub use crate::lines::format_lines;

use crate::formatted::Check;
use crate::kept::Kept;
use crate::printer::{Levels, Printer};

/// What of the formatting can be set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FormatOptions {
    /// The length in chars that lines are wrapped at: the config's
    /// `line-length`.
    pub line_length: usize,
}

impl Default for FormatOptions {
    /// The config's default.
    fn default() -> FormatOptions {
        FormatOptions { line_length: 100 }
    }
}

/// Why a text could not be formatted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FormatError {
    /// The text has a script or list syntax error, at a 1-based line and
    /// column (in chars) of the text without its BOM.
    Syntax {
        /// The 1-based line of the error.
        line: u32,
        /// The 1-based column of the error, in chars.
        col: u32,
        /// The message, in Tcl's wording.
        message: String,
    },
}

impl fmt::Display for FormatError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FormatError::Syntax { line, col, message } => write!(f, "{line}:{col}: {message}"),
        }
    }
}

impl std::error::Error for FormatError {}

/// Format the Tcl source `text`, classifying command arguments with
/// `registry`. A leading BOM is kept, and the output uses CRLF line endings
/// if the first line of `text` ends in one. What follows a Ctrl-Z, where Tcl
/// stops reading, is kept. The text is had from the result with
/// [`Formatted::verified`]. A refusal's line and column are
/// counted with `\r\n` and lone `\r` both read as one line ending.
///
/// # Errors
///
/// `text` has a syntax error: the formatter refuses the file, and the error
/// holds the first one.
pub fn format<'a>(
    text: &'a str,
    registry: &'a Registry,
    options: FormatOptions,
) -> Result<Formatted<'a>, FormatError> {
    let output = format_text(text, registry, options)?;
    Ok(Formatted::new(text, registry, output, Check::Meaning))
}

/// The text of [`format()`].
fn format_text(
    text: &str,
    registry: &Registry,
    options: FormatOptions,
) -> Result<String, FormatError> {
    let (text, tail) = split_tail(text);
    let (bom, text) = split_bom(text);
    let crlf = starts_with_crlf(text);
    // No `\r` is left for the printer to put next to a `\n` it writes.
    let text = as_sourced(text);
    let (mut out, mut levels) = layout(&text, registry)?;
    loop {
        let breaks = wrap::breaks(&out, &levels, registry, options.line_length);
        if breaks.is_empty() {
            break;
        }
        // The layout keeps every break, so each round ends with more lines
        // than it began with, and there are only so many places for one.
        match layout(&wrap::insert(&out, &breaks), registry) {
            Ok((next, next_levels)) if next_levels.line_count() > levels.line_count() => {
                (out, levels) = (next, next_levels);
            }
            _ => break,
        }
    }
    // Past the start of a file U+FEFF is part of a word. If the trivia before
    // it is gone, a blank line keeps it from being read as the file's BOM.
    if !bom && out.starts_with('\u{feff}') {
        out.insert(0, '\n');
    }
    if crlf {
        out = out.replace('\n', "\r\n");
    }
    if bom {
        out.insert(0, '\u{feff}');
    }
    out.push_str(tail);
    Ok(out)
}

/// Whether the first line ending of `text` is `\r\n`. A lone `\r` is a line
/// ending too, so a first one means no CRLF.
fn starts_with_crlf(text: &str) -> bool {
    text.find(['\r', '\n'])
        .is_some_and(|i| text[i..].starts_with("\r\n"))
}

/// `text`, which has no BOM and only `\n` line endings, formatted with the
/// line breaks it has, and the levels of the result.
fn layout(text: &str, registry: &Registry) -> Result<(String, Levels), FormatError> {
    let parsed = parse_source(text, registry).parse;
    let first_error = parsed
        .errors()
        .iter()
        .find(|e| matches!(e.kind, SyntaxErrorKind::Script | SyntaxErrorKind::List));
    if let Some(e) = first_error {
        let pos = LineIndex::new(text).line_col(e.range.start());
        return Err(FormatError::Syntax {
            line: pos.line + 1,
            col: pos.col + 1,
            message: e.message.clone(),
        });
    }

    let root = parsed.syntax_node();
    let mut p = Printer::new(expr::failed(&root, parsed.errors()), Kept::of(&root));
    script::top_level(&mut p, &root);
    Ok(p.finish())
}

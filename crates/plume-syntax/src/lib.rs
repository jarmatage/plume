//! The lossless Tcl parser for plume.
//!
//! [`parse`] turns a source text into a [`rowan`] tree that reproduces every
//! byte of its input: commands, words, substitutions and, where an
//! [`ArgClassifier`] says a braced word is code, nested scripts, expressions
//! and lists. Syntax errors are collected in the [`Parse`], never raised, and
//! no input makes the parser panic.
//!
//! [`LineIndex`] maps byte offsets to lines and columns, and [`literal`]
//! gives the string value of a word when it is known statically.
//!
//! ```
//! let text = "puts {hello}\n";
//! let parse = plume_syntax::parse(text, &plume_syntax::NullClassifier);
//! assert_eq!(parse.syntax_node().to_string(), text);
//! assert!(parse.errors().is_empty());
//! ```

pub mod classify;
mod line_index;
pub mod literal;
mod parser;
mod scan;
pub mod source;
mod syntax_kind;
mod words;

pub use classify::{ArgClassifier, ArgKind, Dialect, NullClassifier, WordShape};
pub use line_index::{LineCol, LineIndex};
pub use literal::{ListError, raw_word_literal, read_list, split_list, unescape, word_literal};
pub use parser::{MAX_DEPTH, Parse, SyntaxError, SyntaxErrorKind, parse};
pub use rowan::{TextRange, TextSize, WalkEvent};
pub use source::{first_line_ending, normalize_line_endings, split_bom};
pub use syntax_kind::{SyntaxElement, SyntaxKind, SyntaxNode, SyntaxToken, TclLanguage};
pub use words::{command_words, each_child, source_text, word_shape, word_shape_of};

/// `n` as a `u32`, or `u32::MAX` when it does not fit: a text offset or
/// length. rowan's offsets are `u32`, so a text of 4 GiB or more has no
/// faithful positions anyway; saturating keeps the conversion from panicking.
pub(crate) fn saturate(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

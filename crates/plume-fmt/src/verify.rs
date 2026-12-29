//! The check that a formatting kept a text's meaning and layout.
//!
//! [`meaning`] is what nothing may break: an output keeps the input's BOM and
//! line-ending style and holds its words, comments and expressions.
//! [`Formatted::verified`](crate::Formatted::verified) asks it before it gives
//! out a formatting. [`check`] is the whole promise,
//! which the tests and the `format` fuzz target ask: that, and an output
//! formats to itself and keeps the input's line breaks.

use std::collections::HashSet;
use std::fmt;

use plume_analysis::parse_source;
use plume_signatures::Registry;
use plume_syntax::{SyntaxElement, SyntaxKind, SyntaxNode, SyntaxToken, WalkEvent, split_bom};

use crate::kept::Kept;
use crate::{FormatError, FormatOptions, expr, format_text};

/// The first way an output breaks the formatter's promise.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Violation {
    /// The output doesn't format.
    Refused(FormatError),
    /// The byte order mark is gone, or new.
    Bom,
    /// The output's line endings aren't all of the input's first one's
    /// style: `\r\n` if that is one, else `\n`.
    LineEndings,
    /// What follows a Ctrl-Z, where Tcl stops reading, differs.
    Tail,
    /// Formatting the output again changes it.
    NotIdempotent {
        /// The 1-based first line where the second formatting differs.
        line: u32,
    },
    /// The parse trees differ in something other than the trivia the
    /// formatter owns.
    Skeleton {
        /// The position of the first element that differs.
        index: usize,
        /// The input's element there: a token, or a node, whose text is left
        /// out but for a space that stands for that of a braced script.
        input: Option<(SyntaxKind, String)>,
        /// The output's element there.
        output: Option<(SyntaxKind, String)>,
    },
    /// A line break of the input is gone.
    LineBreak {
        /// The position of the token the break stood before, counting the
        /// tokens of the skeleton.
        index: usize,
        /// The kind of that token.
        kind: SyntaxKind,
    },
}

impl fmt::Display for Violation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Violation::Refused(e) => write!(f, "the output is refused: {e}"),
            Violation::Bom => write!(f, "the byte order mark is lost or new"),
            Violation::LineEndings => write!(f, "the line endings have another style"),
            Violation::Tail => write!(f, "the text after a Ctrl-Z differs"),
            Violation::NotIdempotent { line } => {
                write!(
                    f,
                    "formatting the output again changes it, first at line {line}"
                )
            }
            Violation::Skeleton {
                index,
                input,
                output,
            } => write!(
                f,
                "the skeletons differ at element {index}: {input:?} became {output:?}"
            ),
            Violation::LineBreak { index, kind } => {
                write!(f, "a line break is lost before token {index} ({kind:?})")
            }
        }
    }
}

impl std::error::Error for Violation {}

/// Check that `output` is a formatting of `input` that keeps the formatter's
/// promise, with command arguments classified by `registry` and wrapped as
/// `options` say: `output`
/// formats, to itself, and holds `input`'s [`meaning`] and line breaks. A
/// change of meaning is reported before a missing idempotence.
///
/// # Errors
///
/// The first [`Violation`] found.
pub fn check(
    input: &str,
    output: &str,
    registry: &Registry,
    options: FormatOptions,
) -> Result<(), Violation> {
    let again = format_text(output, registry, options).map_err(Violation::Refused)?;
    meaning(input, output, registry)?;
    check_line_breaks(input, output, registry)?;
    if again != output {
        let lines = output.split('\n').zip(again.split('\n'));
        let same = lines.take_while(|(a, b)| a == b).count();
        return Err(Violation::NotIdempotent {
            line: u32::try_from(same + 1).unwrap_or(u32::MAX),
        });
    }
    Ok(())
}

/// Check that `output` says what `input` says: its line endings have the
/// style of `input`'s first one, and it holds `input`'s [`content`].
///
/// # Errors
///
/// The first [`Violation`] found.
pub fn meaning(input: &str, output: &str, registry: &Registry) -> Result<(), Violation> {
    let (body, output_body) = (script(input).0, script(output).0);
    let ((bom, body), (output_bom, output_body)) = (split_bom(body), split_bom(output_body));
    let crlf = body
        .find(['\r', '\n'])
        .is_some_and(|i| body[i..].starts_with("\r\n"));
    if bom == output_bom && !endings_are(output_body, crlf) {
        return Err(Violation::LineEndings);
    }
    content(input, output, registry)
}

/// Check that `output` has the BOM of `input` and the same text after a
/// Ctrl-Z, and that its parse tree holds `input`'s, leaving out the trivia the formatter owns. This is what
/// [`format_lines`](crate::format_lines) keeps, which leaves line endings
/// alone outside its lines.
///
/// # Errors
///
/// The first [`Violation`] found.
pub fn content(input: &str, output: &str, registry: &Registry) -> Result<(), Violation> {
    if split_bom(input).0 != split_bom(output).0 {
        return Err(Violation::Bom);
    }
    if script(input).1 != script(output).1 {
        return Err(Violation::Tail);
    }
    let ((before, verbatim), (after, output_verbatim)) =
        (tree(input, registry), tree(output, registry));
    let mut before = elements(&before, &verbatim);
    let mut after = elements(&after, &output_verbatim);
    for index in 0.. {
        let (was, is) = (before.next(), after.next());
        if was.is_none() && is.is_none() {
            break;
        }
        if was.as_ref().map(shown) != is.as_ref().map(shown) {
            let owned = |e: &SyntaxElement| {
                let (kind, text) = shown(e);
                (kind, text.to_owned())
            };
            return Err(Violation::Skeleton {
                index,
                input: was.as_ref().map(owned),
                output: is.as_ref().map(owned),
            });
        }
    }
    Ok(())
}

/// Whether every line ending of `text` is `\r\n` (with `crlf`), else `\n`.
fn endings_are(text: &str, crlf: bool) -> bool {
    if !crlf {
        return !text.contains('\r');
    }
    let pairs = text.matches("\r\n").count();
    pairs == text.matches('\r').count() && pairs == text.matches('\n').count()
}

/// The elements of the tree at `root` that formatting must not change, in
/// pre-order: all but the owned trivia.
fn elements<'a>(
    root: &SyntaxNode,
    verbatim: &'a Verbatim,
) -> impl Iterator<Item = SyntaxElement> + 'a {
    root.preorder_with_tokens()
        .filter_map(|event| match event {
            WalkEvent::Enter(element) => Some(element),
            WalkEvent::Leave(_) => None,
        })
        .filter(move |element| match element {
            SyntaxElement::Node(_) => true,
            SyntaxElement::Token(t) => !is_owned_trivia(t, verbatim),
        })
}

/// What of `element` is compared: a node's kind, for a braced script also
/// whether it is empty, and a token's kind and text, a comment's without its
/// trailing spaces and tabs (by the formatter's rule, see [`trim_comment`]).
///
/// An empty script and a blank one differ to Tcl: the first deletes a
/// constructor or a handler.
fn shown(element: &SyntaxElement) -> (SyntaxKind, &str) {
    match element {
        SyntaxElement::Node(n)
            if n.kind() == SyntaxKind::SCRIPT
                && !n.text_range().is_empty()
                && n.parent()
                    .is_some_and(|word| word.kind() == SyntaxKind::BRACED_WORD) =>
        {
            (n.kind(), " ")
        }
        SyntaxElement::Node(n) => (n.kind(), ""),
        SyntaxElement::Token(t) => match t.kind() {
            SyntaxKind::COMMENT => (t.kind(), trim_comment(t.text())),
            _ => (t.kind(), t.text()),
        },
    }
}

/// The strongest line break in some owned trivia.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Break {
    None,
    Continuation,
    Newline,
}

/// The tree `format` reads `text` as, shadowed commands included, and what
/// of it the formatter leaves alone. The same BOM strip and line-ending
/// normalization as `format` come first.
fn tree(text: &str, registry: &Registry) -> (SyntaxNode, Verbatim) {
    let (_, text) = split_bom(text);
    let text = normalize(text);
    let parsed = parse_source(&text, registry).parse;
    let root = parsed.syntax_node();
    let verbatim = Verbatim {
        exprs: expr::failed(&root, parsed.errors()),
        kept: Kept::of(&root),
    };
    (root, verbatim)
}

/// The parts of a tree whose trivia the formatter doesn't own.
struct Verbatim {
    /// The expressions that failed to parse.
    exprs: HashSet<SyntaxNode>,
    kept: Kept,
}

/// `text`'s skeleton tokens (those of [`elements`]), each with the
/// strongest line break in the owned trivia between it and the previous
/// skeleton token.
fn line_breaks(text: &str, registry: &Registry) -> Vec<(SyntaxKind, Break)> {
    let (root, verbatim) = tree(text, registry);
    let mut out = Vec::new();
    let mut pending = Break::None;
    for token in root
        .descendants_with_tokens()
        .filter_map(SyntaxElement::into_token)
    {
        if is_owned_trivia(&token, &verbatim) {
            pending = pending.max(match token.kind() {
                SyntaxKind::NEWLINE => Break::Newline,
                SyntaxKind::CONTINUATION => Break::Continuation,
                _ => Break::None,
            });
        } else {
            out.push((token.kind(), pending));
            pending = Break::None;
        }
    }
    out
}

/// Check that formatting `input` to `output` joined no lines: wherever `input`
/// has a line break (a `\n` or a continuation in owned trivia) between two
/// skeleton tokens, `output` has one too.
///
/// Every other line break the formatter may drop is sanctioned elsewhere
/// and exempt here:
/// - between `[` and `]`: an empty command substitution is `[]`;
/// - a continuation (with no `\n`) before a comment: rule 6 makes that
///   comment `cmd ;# comment` on the command's line.
///
/// Blank-line caps and removals only shrink a run of `\n`s, never to
/// nothing, and a continuation at the end of the input has no token after
/// it, so those need no exemption. Breaks before the first token (leading
/// blank lines) are not checked.
///
/// `input` and `output` must have the same skeleton.
fn check_line_breaks(input: &str, output: &str, registry: &Registry) -> Result<(), Violation> {
    let (before, after) = (line_breaks(input, registry), line_breaks(output, registry));
    for (i, (&(kind, was), &(_, now))) in before.iter().zip(&after).enumerate() {
        // Leading blank lines and continuations of the input go.
        if i == 0 || was == Break::None || now != Break::None {
            continue;
        }
        let prev = before[i - 1].0;
        let empty = prev == SyntaxKind::L_BRACKET && kind == SyntaxKind::R_BRACKET;
        let comment = was == Break::Continuation && kind == SyntaxKind::COMMENT;
        if !empty && !comment {
            return Err(Violation::LineBreak { index: i, kind });
        }
    }
    Ok(())
}

/// Whether `token` is trivia the formatter regenerates: whitespace, line
/// breaks and `;`s of a script, a command, an arm list, or an expression that
/// parsed. A failed expression and kept text keep their own.
fn is_owned_trivia(token: &SyntaxToken, verbatim: &Verbatim) -> bool {
    use SyntaxKind::{
        ARM_LIST, BINARY_EXPR, COMMAND, CONTINUATION, EXPR, FUNC_CALL, NEWLINE, PAREN_EXPR, SCRIPT,
        SEMICOLON, TERNARY_EXPR, UNARY_EXPR, WHITESPACE,
    };
    if !matches!(
        token.kind(),
        WHITESPACE | NEWLINE | SEMICOLON | CONTINUATION
    ) || verbatim.kept.covers(token.text_range())
    {
        return false;
    }
    let Some(parent) = token.parent() else {
        return false;
    };
    match parent.kind() {
        SCRIPT | COMMAND | ARM_LIST => true,
        EXPR | BINARY_EXPR | UNARY_EXPR | TERNARY_EXPR | PAREN_EXPR | FUNC_CALL => !parent
            .ancestors()
            .find(|n| n.kind() == EXPR)
            .is_some_and(|e| verbatim.exprs.contains(&e)),
        _ => false,
    }
}

/// `text` up to the first Ctrl-Z, where Tcl's `source` stops, and the rest.
fn script(text: &str) -> (&str, Option<&str>) {
    match text.split_once('\u{1a}') {
        Some((script, rest)) => (script, Some(rest)),
        None => (text, None),
    }
}

/// `text` read like Tcl's `source` (the same as `format`): up to a Ctrl-Z, and
/// every `\r\n`, then every remaining `\r`, becomes `\n`.
///
/// This deliberately does not call `plume_syntax::as_sourced`,
/// which `format` uses: it is an independent oracle, so a bug there shows
/// up as a skeleton mismatch here.
fn normalize(text: &str) -> String {
    let (text, _) = script(text);
    text.replace("\r\n", "\n").replace('\r', "\n")
}

/// A comment without its trailing spaces and tabs, except that a space or
/// tab escaped by a backslash (one preceded by an even number of further
/// backslashes) is kept.
fn trim_comment(text: &str) -> &str {
    let trimmed = text.trim_end_matches([' ', '\t']);
    if trimmed.len() == text.len() {
        return text;
    }
    let backslashes = trimmed.bytes().rev().take_while(|&b| b == b'\\').count();
    if backslashes % 2 == 1 {
        &text[..=trimmed.len()]
    } else {
        trimmed
    }
}

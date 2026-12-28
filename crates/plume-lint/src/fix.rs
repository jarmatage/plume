//! Applying the fixes of a whole text, as `plume check --fix` and the
//! editor's `source.fixAll` do.

use std::collections::BTreeMap;

use plume_analysis::{Analyzed, FileContext};
use plume_signatures::Registry;
use plume_syntax::{
    SyntaxErrorKind, TextRange, TextSize, first_line_ending, normalize_line_endings, split_bom,
};

use crate::{Applicability, Diagnostic, Edit, LintOptions, lint_analyzed};

/// How often the fixed text is linted again for the fixes that had to wait.
const MAX_ROUNDS: usize = 10;

/// What [`fix_all`] made of a text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fixed {
    /// The text with the fixes applied.
    pub text: String,
    /// How many fixes were applied.
    pub applied: usize,
}

/// `source` with the safe fixes of its findings applied, the others too
/// with `unsafe_fixes`. It is linted again after each round, for the fixes
/// that overlapped or touched an applied one and those the edits made room
/// for. A text with a syntax error isn't touched, and a round that would add
/// one, to the script or to an expression, is dropped.
///
/// `source` is a whole file as it is on disk: its BOM and the line endings
/// outside the edits stay, and a line break of a replacement becomes the
/// file's first line ending.
#[must_use]
pub fn fix_all(
    source: &str,
    registry: &Registry,
    options: &LintOptions,
    context: &FileContext,
    unsafe_fixes: bool,
) -> Fixed {
    let text = normalize_line_endings(split_bom(source).1);
    let file = Analyzed::new(&text, registry);
    fix_all_analyzed(source, file, registry, options, context, unsafe_fixes)
}

/// [`fix_all`] of a source whose text, without its BOM and with normalized
/// line endings, is analyzed already, with the same registry.
#[must_use]
pub fn fix_all_analyzed(
    source: &str,
    mut file: Analyzed,
    registry: &Registry,
    options: &LintOptions,
    context: &FileContext,
    unsafe_fixes: bool,
) -> Fixed {
    let mut fixed = Fixed {
        text: source.to_owned(),
        applied: 0,
    };
    let eol = first_line_ending(split_bom(source).1);
    let mut errors = Errors::of(&file);
    if errors.script > 0 {
        return fixed;
    }
    for _ in 0..MAX_ROUNDS {
        let text = normalize_line_endings(split_bom(&fixed.text).1);
        let found = lint_analyzed(&text, &file, registry, options, context);
        let (mut edits, applied) = select(&found, unsafe_fixes);
        if applied == 0 {
            break;
        }
        let offsets = RawOffsets::new(&fixed.text);
        let mut next = String::with_capacity(fixed.text.len());
        let mut done = 0;
        edits.sort_by_key(|e| e.range.start());
        for edit in edits {
            let range = offsets.raw(edit.range);
            next.push_str(&fixed.text[done..range.start]);
            next.push_str(&edit.replacement.replace('\n', eol));
            done = range.end;
        }
        next.push_str(&fixed.text[done..]);
        file = Analyzed::new(&normalize_line_endings(split_bom(&next).1), registry);
        let after = Errors::of(&file);
        if after.script > errors.script || after.expr > errors.expr {
            break;
        }
        errors = after;
        fixed.text = next;
        fixed.applied += applied;
    }
    fixed
}

/// The edits of the fixes this round applies, and how many fixes they are:
/// in source order, each whose edits neither overlap nor touch those of an
/// earlier one.
fn select(found: &[Diagnostic], unsafe_fixes: bool) -> (Vec<&Edit>, usize) {
    let mut edits: Vec<&Edit> = Vec::new();
    // The end of each of `edits` by its start. They are apart, so of those
    // that start up to some place the last one also ends last.
    let mut taken: BTreeMap<TextSize, TextSize> = BTreeMap::new();
    let mut applied = 0;
    for fix in found.iter().filter_map(|d| d.fix.as_ref()) {
        if fix.applicability == Applicability::Unsafe && !unsafe_fixes {
            continue;
        }
        let meets = |e: &Edit| {
            taken
                .range(..=e.range.end())
                .next_back()
                .is_some_and(|(_, &end)| e.range.start() <= end)
        };
        if fix.edits.iter().any(meets) {
            continue;
        }
        taken.extend(fix.edits.iter().map(|e| (e.range.start(), e.range.end())));
        edits.extend(&fix.edits);
        applied += 1;
    }
    (edits, applied)
}

/// How many errors the parser finds in a text that runs.
struct Errors {
    script: usize,
    expr: usize,
}

impl Errors {
    fn of(file: &Analyzed) -> Errors {
        let Analyzed { parsed, model } = file;
        let mut errors = Errors { script: 0, expr: 0 };
        for e in parsed.parse.errors() {
            if model.never_runs(e.range) {
                continue;
            }
            match e.kind {
                SyntaxErrorKind::Expr => errors.expr += 1,
                SyntaxErrorKind::Script | SyntaxErrorKind::List => errors.script += 1,
            }
        }
        errors
    }
}

/// Where the offsets of a text without its BOM and with `\n` endings are in
/// the text itself.
struct RawOffsets {
    bom: usize,
    /// The normalized offset of each `\n` that was a `\r\n`, ascending.
    crlf: Vec<usize>,
}

impl RawOffsets {
    fn new(source: &str) -> RawOffsets {
        let body = split_bom(source).1;
        RawOffsets {
            bom: source.len() - body.len(),
            crlf: body
                .match_indices("\r\n")
                .enumerate()
                .map(|(before, (at, _))| at - before)
                .collect(),
        }
    }

    fn raw(&self, range: TextRange) -> std::ops::Range<usize> {
        let at = |offset: usize| self.bom + offset + self.crlf.partition_point(|&n| n < offset);
        at(usize::from(range.start()))..at(usize::from(range.end()))
    }
}

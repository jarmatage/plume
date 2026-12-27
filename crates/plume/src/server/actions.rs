//! Code actions: the quick fixes of the findings, and the one that applies
//! every safe fix.

use std::collections::HashMap;

use lsp_types::{
    CodeAction, CodeActionKind, CodeActionOrCommand, DocumentChanges, OneOf,
    OptionalVersionedTextDocumentIdentifier, Position, Range, TextDocumentEdit, TextEdit, Uri,
    WorkspaceEdit,
};

use plume_lint::{fix_all, noqa_fix};

use super::Checked;
use super::diagnostics::{diagnostic, position};
use super::edits::line_edits;
use crate::workers;

/// How many findings of one request are tried for a `noqa` action: each try
/// lints the document again, and a client may ask for all of it.
pub const NOQA_LIMIT: usize = 10;

/// The kind of the action that applies every safe fix.
pub const FIX_ALL: &str = "source.fixAll.plume";

/// Whether `only`, the kinds a client asks for, takes in `kind`: it names it
/// or a kind above it (`source` for `source.fixAll.plume`).
pub fn asks_for(only: &[CodeActionKind], kind: &str) -> bool {
    only.iter().any(|asked| {
        kind.strip_prefix(asked.as_str())
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
    })
}

/// The action that makes `text`, the document `checked` was linted from, into
/// what `plume check --fix` writes; none when there is nothing safe to fix.
pub fn fix_all_action(
    uri: &Uri,
    checked: &Checked,
    text: &str,
    versioned: bool,
) -> Option<CodeActionOrCommand> {
    let linted = &checked.linted;
    let fixed = fix_all(
        text,
        &linted.registry,
        &linted.options,
        &checked.context,
        false,
    );
    (fixed.applied > 0).then(|| {
        let edits = line_edits(text, &fixed.text);
        CodeActionOrCommand::CodeAction(CodeAction {
            title: "Fix all safe fixes".to_owned(),
            kind: Some(CodeActionKind::new(FIX_ALL)),
            edit: Some(workspace_edit(uri, checked.version, versioned, edits)),
            ..CodeAction::default()
        })
    })
}

/// Whether two ranges overlap or touch.
fn meets(a: Range, b: Range) -> bool {
    let key = |p: Position| (p.line, p.character);
    key(a.start) <= key(b.end) && key(b.start) <= key(a.end)
}

/// The quick fixes for the findings of `checked` that `range` overlaps or
/// touches: for each finding in `lint_in`'s order, its fix when it has one,
/// then the `noqa` comment that suppresses it when one is certain to work
/// (for the first [`NOQA_LIMIT`] findings).
///
/// The edit is a `documentChanges` of the version `checked` was linted at
/// when the client takes those (`versioned`), so a client that edited
/// meanwhile refuses the edit instead of applying it to other text, else
/// `changes`.
pub fn actions(
    uri: &Uri,
    checked: &Checked,
    range: Range,
    versioned: bool,
) -> Vec<CodeActionOrCommand> {
    let linted = &checked.linted;
    let in_range: Vec<_> = linted
        .diagnostics
        .iter()
        .enumerate()
        .map(|(target, found)| (target, found, diagnostic(linted, found)))
        .filter(|(_, _, shown)| meets(shown.range, range))
        .collect();
    // Each try lints the whole document, so they run side by side.
    let weights = vec![linted.text.len(); in_range.len().min(NOQA_LIMIT)];
    let mut noqas = workers::run(None, &weights, |at| {
        noqa_fix(
            &linted.text,
            &linted.registry,
            &linted.options,
            &checked.context,
            &linted.diagnostics,
            in_range[at].0,
        )
    })
    .into_iter();
    let mut actions = Vec::new();
    for (_, found, shown) in in_range {
        // The edits of a fix and of a `noqa` are cut from the text with
        // normalized line endings.
        let edits = |fix: &plume_lint::Fix| -> Vec<TextEdit> {
            fix.edits
                .iter()
                .map(|edit| TextEdit {
                    range: Range::new(
                        position(&linted.index, linted.bom, edit.range.start()),
                        position(&linted.index, linted.bom, edit.range.end()),
                    ),
                    new_text: if linted.eol == "\n" {
                        edit.replacement.clone()
                    } else {
                        edit.replacement.replace('\n', linted.eol)
                    },
                })
                .collect()
        };
        let mut action = |fix: &plume_lint::Fix, preferred: bool| {
            actions.push(CodeActionOrCommand::CodeAction(CodeAction {
                title: fix.message.clone(),
                kind: Some(CodeActionKind::QUICKFIX),
                diagnostics: Some(vec![shown.clone()]),
                edit: Some(workspace_edit(uri, checked.version, versioned, edits(fix))),
                is_preferred: preferred.then_some(true),
                ..CodeAction::default()
            }));
        };
        if let Some(fix) = &found.fix {
            action(fix, true);
        }
        if let Some(Some(fix)) = noqas.next() {
            action(&fix, false);
        }
    }
    actions
}

/// `edits` of the document at `uri`, as a `WorkspaceEdit`.
fn workspace_edit(uri: &Uri, version: i32, versioned: bool, edits: Vec<TextEdit>) -> WorkspaceEdit {
    if versioned {
        WorkspaceEdit {
            document_changes: Some(DocumentChanges::Edits(vec![TextDocumentEdit {
                text_document: OptionalVersionedTextDocumentIdentifier {
                    uri: uri.clone(),
                    version: Some(version),
                },
                edits: edits.into_iter().map(OneOf::Left).collect(),
            }])),
            ..WorkspaceEdit::default()
        }
    } else {
        WorkspaceEdit {
            changes: Some(HashMap::from([(uri.clone(), edits)])),
            ..WorkspaceEdit::default()
        }
    }
}

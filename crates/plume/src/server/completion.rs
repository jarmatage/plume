//! `textDocument/completion`: what the position of an open document may be
//! completed to, from the document's current text.
//!
//! The answer is read from the text as it is now and the workspace of the
//! last pass: it never waits for the pass an edit owes, so that typing is
//! never slower than the analysis of one file. A document no pass has seen
//! yet runs the pass first, for it has no workspace to read.

use std::path::PathBuf;
use std::sync::Arc;

use lsp_types::{
    CompletionItem, CompletionItemKind, CompletionList, CompletionParams, CompletionResponse,
    CompletionTextEdit, Documentation, TextEdit, Uri,
};
use plume_analysis::{CompletionKind, Navigation, analyze, parse_source};
use plume_lint::TCL_GLOBALS;
use plume_signatures::Registry;
use plume_syntax::{normalize_line_endings, split_bom};

use super::Server;
use super::diagnostics::offset;
use super::navigation::Indexed;
use crate::input::Inputs;

/// The most items a `textDocument/completion` answer holds.
pub const COMPLETION_LIMIT: usize = 1000;

/// An open document as it is now, for the requests that don't wait for the
/// pass an edit owes.
pub(super) struct Current {
    pub(super) path: Option<PathBuf>,
    /// The text as Tcl reads it, without a byte order mark.
    pub(super) text: String,
    pub(super) indexed: Indexed,
    pub(super) registry: Arc<Registry>,
}

/// The LSP kind of an item.
fn kind(kind: CompletionKind) -> CompletionItemKind {
    match kind {
        CompletionKind::Proc | CompletionKind::Command | CompletionKind::Subcommand => {
            CompletionItemKind::FUNCTION
        }
        CompletionKind::Class => CompletionItemKind::CLASS,
        CompletionKind::Object | CompletionKind::Variable => CompletionItemKind::VARIABLE,
        CompletionKind::Option => CompletionItemKind::PROPERTY,
        CompletionKind::Keyword => CompletionItemKind::KEYWORD,
        CompletionKind::Method => CompletionItemKind::METHOD,
        CompletionKind::Constructor => CompletionItemKind::CONSTRUCTOR,
        CompletionKind::File => CompletionItemKind::FILE,
        CompletionKind::Folder => CompletionItemKind::FOLDER,
        CompletionKind::Package => CompletionItemKind::MODULE,
    }
}

impl Server<'_> {
    /// The document at `uri` as it is now, after the owed pass if no pass
    /// has seen it, for it then has no workspace to read. `None` when it
    /// isn't open or its settings are broken.
    pub(super) fn current(&mut self, uri: &Uri) -> Option<Current> {
        self.documents.get(uri)?;
        if self.pass_due.is_some() && !self.checked.contains_key(uri.as_str()) {
            self.pass();
        }
        self.as_it_is(uri)
    }

    /// [`Server::current`] without a pass.
    pub(super) fn as_it_is(&mut self, uri: &Uri) -> Option<Current> {
        let document = self.documents.get(uri)?;
        let (path, raw) = (document.path.clone(), document.text.clone());
        let registry = self.registry_of(path.as_deref())?;
        let (_, text) = split_bom(&raw);
        Some(Current {
            path,
            text: normalize_line_endings(text).into_owned(),
            indexed: Indexed::of(&raw),
            registry,
        })
    }

    /// The completions at a position of an open document; `None` when the
    /// document isn't open, its settings are broken or nothing completes
    /// there.
    pub(super) fn completion(&mut self, params: CompletionParams) -> Option<CompletionResponse> {
        let position = params.text_document_position;
        let now = self.current(&position.text_document.uri)?;
        let known = match self.session() {
            Ok(session) => session
                .settings_for(
                    now.path
                        .as_deref()
                        .unwrap_or_else(|| Inputs::stdin_path(None)),
                )
                .map(|settings| settings.known_globals.clone())
                .unwrap_or_default(),
            Err(_) => Vec::new(),
        };
        let globals: Vec<String> = TCL_GLOBALS
            .iter()
            .map(|g| (*g).to_owned())
            .chain(known)
            .collect();
        let parsed = parse_source(&now.text, &now.registry);
        let model = analyze(&parsed, &now.registry);
        let navigation = Navigation {
            model: &model,
            registry: &now.registry,
            path: now.path.as_deref(),
            workspace: self.workspace.as_ref(),
        };
        let at = offset(&now.indexed.index, now.indexed.bom, position.position);
        let found = navigation.completions_at(at, &globals)?;
        let range = now.indexed.range(found.range);
        let is_incomplete = found.items.len() > COMPLETION_LIMIT;
        let items = found
            .items
            .into_iter()
            .take(COMPLETION_LIMIT)
            .map(|item| CompletionItem {
                sort_text: Some(format!("{}{}", item.rank, item.label)),
                kind: Some(kind(item.kind)),
                detail: item.detail,
                documentation: item.doc.map(Documentation::String),
                text_edit: Some(CompletionTextEdit::Edit(TextEdit::new(
                    range,
                    item.label.clone(),
                ))),
                label: item.label,
                ..CompletionItem::default()
            })
            .collect();
        Some(CompletionResponse::List(CompletionList {
            is_incomplete,
            items,
        }))
    }
}

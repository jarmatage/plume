//! Formatting an open document.

use std::path::Path;
use std::sync::Arc;

use lsp_types::{
    DocumentFormattingParams, DocumentRangeFormattingParams, MessageType, Range, TextEdit, Uri,
};
use plume_fmt::FormatOptions;
use plume_signatures::Registry;

use super::{Server, edits};
use crate::format::{Refusal, format_checked, format_lines_checked, style_for};
use crate::input::Inputs;

impl Server<'_> {
    /// What the document at `path` is formatted with; `None`, and
    /// the error shown once, when its config or signature files are broken.
    fn style_of(&mut self, path: Option<&Path>) -> Option<(Arc<Registry>, FormatOptions)> {
        // `plume format` with a broken user config is an error too.
        let style = match self.session() {
            Err(e) => Err(e),
            Ok(session) => style_for(session, path.unwrap_or_else(|| Inputs::stdin_path(None))),
        };
        match style {
            Ok(style) => Some(style),
            Err(e) => {
                self.show_once(MessageType::ERROR, e);
                None
            }
        }
    }

    /// The registry of [`Server::style_of`].
    pub(super) fn registry_of(&mut self, path: Option<&Path>) -> Option<Arc<Registry>> {
        self.style_of(path).map(|(registry, _)| registry)
    }

    /// The edits that format an open document as `plume format` would, by
    /// the settings of its path; none when it is already formatted. `None`
    /// (the client shows nothing) when the document isn't open, has a syntax
    /// error, which is already a diagnostic, or has a config or signature
    /// file that is broken, which is shown once. A formatting that would
    /// change the meaning gives `None` and its message, once.
    pub(super) fn formatting(&mut self, params: DocumentFormattingParams) -> Option<Vec<TextEdit>> {
        let DocumentFormattingParams { text_document, .. } = params;
        self.format_with(&text_document.uri, format_checked)
    }

    /// [`Server::formatting`] for the commands on the lines of a selection.
    pub(super) fn range_formatting(
        &mut self,
        params: DocumentRangeFormattingParams,
    ) -> Option<Vec<TextEdit>> {
        let DocumentRangeFormattingParams {
            text_document,
            range: Range { start, end },
            ..
        } = params;
        // A selection of whole lines ends at the start of the next one.
        let past = u32::from(end.character > 0 || end.line <= start.line);
        let lines = start.line..end.line.saturating_add(past);
        self.format_with(&text_document.uri, |text, registry, options| {
            format_lines_checked(text, registry, options, lines)
        })
    }

    fn format_with(
        &mut self,
        uri: &Uri,
        format: impl FnOnce(&str, &Registry, FormatOptions) -> Result<String, Refusal>,
    ) -> Option<Vec<TextEdit>> {
        let document = self.documents.get(uri)?;
        let (path, text) = (document.path.clone(), document.text.clone());
        let (registry, options) = self.style_of(path.as_deref())?;
        match format(&text, &registry, options) {
            Ok(formatted) => Some(edits::line_edits(&text, &formatted)),
            Err(Refusal::Syntax(_)) => None,
            Err(refusal @ Refusal::Meaning) => {
                let name = path.map_or_else(
                    || uri.as_str().to_owned(),
                    |path| path.display().to_string(),
                );
                self.show_once(MessageType::ERROR, refusal.message(&name));
                None
            }
        }
    }
}

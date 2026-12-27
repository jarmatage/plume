//! `textDocument/semanticTokens/full` and `/range`: the names and comments
//! of a document by kind, from its current text.
//!
//! A client that asks again when told to gets an answer at once, also for a
//! document no pass has seen: after a pass that may have changed what other
//! files give, it is told to.

use lsp_types::{
    SemanticToken, SemanticTokenModifier, SemanticTokenType, SemanticTokens,
    SemanticTokensFullOptions, SemanticTokensLegend, SemanticTokensOptions, SemanticTokensParams,
    SemanticTokensRangeParams, SemanticTokensRangeResult, SemanticTokensResult,
    SemanticTokensServerCapabilities, Uri, WorkDoneProgressOptions,
};
use plume_analysis::{Navigation, Token, TokenKind, analyze, parse_source};
use plume_syntax::TextRange;

use super::completion::Current;
use super::diagnostics::offset;
use super::{Server, TokenRefresh};

/// The place of a kind in [`legend`].
fn kind(kind: TokenKind) -> u32 {
    match kind {
        TokenKind::Namespace => 0,
        TokenKind::Class => 1,
        TokenKind::Parameter => 2,
        TokenKind::Variable => 3,
        TokenKind::Property => 4,
        TokenKind::Function => 5,
        TokenKind::Method => 6,
        TokenKind::Keyword => 7,
        TokenKind::Comment => 8,
    }
}

/// The token types, and the modifiers in the order of [`Token`]'s bits.
fn legend() -> SemanticTokensLegend {
    SemanticTokensLegend {
        token_types: vec![
            SemanticTokenType::NAMESPACE,
            SemanticTokenType::CLASS,
            SemanticTokenType::PARAMETER,
            SemanticTokenType::VARIABLE,
            SemanticTokenType::PROPERTY,
            SemanticTokenType::FUNCTION,
            SemanticTokenType::METHOD,
            SemanticTokenType::KEYWORD,
            SemanticTokenType::COMMENT,
        ],
        token_modifiers: vec![
            SemanticTokenModifier::DEFINITION,
            SemanticTokenModifier::MODIFICATION,
            SemanticTokenModifier::DEFAULT_LIBRARY,
        ],
    }
}

/// What `initialize` offers.
pub(super) fn capability() -> SemanticTokensServerCapabilities {
    SemanticTokensOptions {
        work_done_progress_options: WorkDoneProgressOptions::default(),
        legend: legend(),
        range: Some(true),
        full: Some(SemanticTokensFullOptions::Bool(true)),
    }
    .into()
}

/// `tokens` as the protocol sends them: each relative to the one before, in
/// lines and UTF-16 units.
fn encoded(now: &Current, tokens: &[Token]) -> Vec<SemanticToken> {
    let (mut line, mut start) = (0, 0);
    tokens
        .iter()
        .map(|token| {
            let range = now.indexed.range(token.range);
            let delta_line = range.start.line - line;
            let delta_start = if delta_line == 0 {
                range.start.character - start
            } else {
                range.start.character
            };
            (line, start) = (range.start.line, range.start.character);
            SemanticToken {
                delta_line,
                delta_start,
                length: range.end.character - range.start.character,
                token_type: kind(token.kind),
                token_modifiers_bitset: token.modifiers,
            }
        })
        .collect()
}

impl Server<'_> {
    pub(super) fn semantic_tokens(
        &mut self,
        params: SemanticTokensParams,
    ) -> Option<SemanticTokensResult> {
        let uri = params.text_document.uri;
        let now = self.tokens_document(&uri)?;
        Some(SemanticTokensResult::Tokens(self.tokens_of(&now, None)))
    }

    pub(super) fn semantic_tokens_range(
        &mut self,
        params: SemanticTokensRangeParams,
    ) -> Option<SemanticTokensRangeResult> {
        let SemanticTokensRangeParams {
            text_document,
            range,
            ..
        } = params;
        let now = self.tokens_document(&text_document.uri)?;
        let at = |position| offset(&now.indexed.index, now.indexed.bom, position);
        let (start, end) = (at(range.start), at(range.end));
        let range = TextRange::new(start.min(end), end);
        Some(SemanticTokensRangeResult::Tokens(
            self.tokens_of(&now, Some(range)),
        ))
    }

    /// The document at `uri`, after the owed pass only for a client that
    /// wouldn't ask again.
    fn tokens_document(&mut self, uri: &Uri) -> Option<Current> {
        if self.client.tokens == TokenRefresh::Supported {
            self.as_it_is(uri)
        } else {
            self.current(uri)
        }
    }

    fn tokens_of(&self, now: &Current, range: Option<TextRange>) -> SemanticTokens {
        let parsed = parse_source(&now.text, &now.registry);
        let model = analyze(&parsed, &now.registry);
        let navigation = Navigation {
            model: &model,
            registry: &now.registry,
            path: now.path.as_deref(),
            workspace: self.workspace.as_ref(),
        };
        SemanticTokens {
            result_id: None,
            data: encoded(now, &navigation.tokens(range)),
        }
    }
}

//! `unopened-quote`: a `"` in the middle of a bare word, which Tcl reads as
//! a literal character rather than the start of a quoted string.

use std::collections::BTreeMap;

use plume_signatures::{ArgType, Role};
use plume_syntax::{SyntaxKind, SyntaxNode, SyntaxToken, TextRange, TextSize};

use crate::context::Ctx;

const RULE: &str = "unopened-quote";

pub(crate) fn run(cx: &mut Ctx) {
    // The first quote of each word, by where the word starts.
    let mut first: BTreeMap<TextSize, (SyntaxNode, TextRange)> = BTreeMap::new();
    for text in &cx.tokens().quotes {
        let (Some(word), Some(quote)) = (word_of(text), quote_in(text)) else {
            continue;
        };
        let entry = first
            .entry(word.text_range().start())
            .or_insert((word, quote));
        if quote.start() < entry.1.start() {
            entry.1 = quote;
        }
    }
    for (word, quote) in first.into_values() {
        if word.kind() == SyntaxKind::BARE_WORD && is_no_expression(cx, &word) {
            cx.report(
                RULE,
                quote,
                "quote in the middle of a word is a literal character".into(),
                None,
            );
        }
    }
}

/// The word of a command that holds `text`, itself or in a part of the word
/// that isn't a command substitution, whose words are looked at themselves.
fn word_of(text: &SyntaxToken) -> Option<SyntaxNode> {
    text.parent_ancestors()
        .take_while(|node| node.kind() != SyntaxKind::SCRIPT)
        .find(|node| {
            node.parent()
                .is_some_and(|parent| parent.kind() == SyntaxKind::COMMAND)
        })
}

/// The first `"` of `text`.
fn quote_in(text: &SyntaxToken) -> Option<TextRange> {
    let at = u32::try_from(text.text().find('"')?).ok()?;
    let start = text.text_range().start() + TextSize::from(at);
    Some(TextRange::at(start, TextSize::from(1)))
}

/// Whether the word is one of a command of the file, not of text that never
/// runs, that isn't read as an expression, whose quotes are string delimiters.
fn is_no_expression(cx: &Ctx, word: &SyntaxNode) -> bool {
    let Some(command) = word.parent().and_then(|node| cx.model.command_at(&node)) else {
        return false;
    };
    let command = &cx.model.commands[command];
    let at = command.words.iter().position(|own| own == word);
    let role = at.and_then(|at| command.binding.as_ref()?.roles.get(at));
    !matches!(
        role,
        Some(Role::Arg(ArgType::Expr) | Role::OptionValue(ArgType::Expr))
    )
}

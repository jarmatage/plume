//! Helpers over the words of a `COMMAND` node.

use crate::classify::WordShape;
use rowan::{Language, NodeOrToken};

use crate::literal::{braced_literal, is_expanded, raw_word_literal};
use crate::syntax_kind::{SyntaxKind, SyntaxNode, TclLanguage};

/// The source text of a node: what `node.text().to_string()` gives, without a
/// cursor for each node and token under it, which is most of the time that
/// takes.
#[must_use]
pub fn source_text(node: &SyntaxNode) -> String {
    let green = node.green();
    let mut text = String::with_capacity(node.text_range().len().into());
    let mut open = vec![green.children()];
    while let Some(children) = open.last_mut() {
        match children.next() {
            Some(NodeOrToken::Node(node)) => open.push(node.children()),
            Some(NodeOrToken::Token(token)) => text.push_str(token.text()),
            None => {
                open.pop();
            }
        }
    }
    text
}

/// Calls `f` with the kind of each child of a node, in order, and with the text
/// of those that are tokens. For a walk that looks for a few tokens among all:
/// it makes no cursor for a child.
pub fn each_child(node: &SyntaxNode, mut f: impl FnMut(SyntaxKind, Option<&str>)) {
    for child in node.green().children() {
        let kind = TclLanguage::kind_from_raw(child.kind());
        f(kind, child.into_token().map(rowan::GreenTokenData::text));
    }
}

/// The `BARE_WORD`, `BRACED_WORD` and `QUOTED_WORD` children of a `COMMAND`
/// node, in order. Nested commands, comments and separators are not words.
#[must_use]
pub fn command_words(command: &SyntaxNode) -> Vec<SyntaxNode> {
    command
        .children()
        .filter(|n| {
            matches!(
                n.kind(),
                SyntaxKind::BARE_WORD | SyntaxKind::BRACED_WORD | SyntaxKind::QUOTED_WORD
            )
        })
        .collect()
}

/// The shape of a word node, as the parser hands it to an
/// [`ArgClassifier`](crate::ArgClassifier).
#[must_use]
pub fn word_shape(word: &SyntaxNode) -> WordShape {
    word_shape_of(word, &source_text(word))
}

/// [`word_shape`] of a word whose source text is `raw`: without the walk that
/// gathers it from the tokens, which for a script is the whole script.
#[must_use]
pub fn word_shape_of(word: &SyntaxNode, raw: &str) -> WordShape {
    let expanded = is_expanded(word);
    let braced = word.kind() == SyntaxKind::BRACED_WORD;
    // Where the word is closed, the parser has found the brace that does it.
    let interior = (braced && !expanded && ends_in_brace(word))
        .then(|| raw.strip_prefix('{')?.strip_suffix('}'))
        .flatten();
    WordShape {
        literal: match interior {
            _ if expanded => None,
            Some(interior) => Some(braced_literal(interior)),
            None => raw_word_literal(raw),
        },
        braced,
        expanded,
    }
}

fn ends_in_brace(word: &SyntaxNode) -> bool {
    word.last_child_or_token()
        .is_some_and(|last| last.kind() == SyntaxKind::R_BRACE)
}

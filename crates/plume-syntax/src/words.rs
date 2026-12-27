//! Helpers over the words of a `COMMAND` node.

use crate::classify::WordShape;
use crate::literal::word_literal;
use crate::syntax_kind::{SyntaxKind, SyntaxNode};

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
    WordShape {
        literal: word_literal(word),
        braced: word.kind() == SyntaxKind::BRACED_WORD,
        expanded: word
            .children_with_tokens()
            .any(|child| child.kind() == SyntaxKind::EXPAND),
    }
}

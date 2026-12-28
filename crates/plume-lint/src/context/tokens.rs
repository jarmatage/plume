//! The tokens and nodes that rules look for in the whole tree, found in one
//! walk for all of them.

use plume_syntax::{SyntaxElement, SyntaxKind, SyntaxNode, SyntaxToken, each_child};

use crate::rules::expr_nodes::is_expr_node;

/// What the rules that read the tree itself, not the model, start from. The
/// order within each list is the walk's, not that of the text.
#[derive(Debug, Default)]
pub(crate) struct Tokens {
    /// The comments.
    pub(crate) comments: Vec<SyntaxToken>,
    /// The operators `==` and `!=`.
    pub(crate) equals: Vec<SyntaxToken>,
    /// The texts with a `"`.
    pub(crate) quotes: Vec<SyntaxToken>,
    /// The command substitutions that are part of an expression.
    pub(crate) operands: Vec<SyntaxNode>,
    /// The braced scripts with a comment.
    pub(crate) commented: Vec<SyntaxNode>,
    /// The blanks and the escaped blanks that may end a line; none unless
    /// asked for, since they are many.
    pub(crate) blanks: Vec<SyntaxToken>,
}

impl Tokens {
    /// Those of the tree of `root`.
    pub(crate) fn of(root: &SyntaxNode, blanks: bool) -> Tokens {
        let mut found = Tokens::default();
        for node in root.descendants() {
            let parent = || node.parent().map(|parent| parent.kind());
            if node.kind() == SyntaxKind::CMD_SUBST && parent().is_some_and(is_expr_node) {
                found.operands.push(node.clone());
            }
            let comments = found.comments.len();
            if holds_some(&node, blanks) {
                let children = node.children_with_tokens();
                for token in children.filter_map(SyntaxElement::into_token) {
                    found.add(token, blanks);
                }
            }
            if found.comments.len() > comments
                && node.kind() == SyntaxKind::SCRIPT
                && parent() == Some(SyntaxKind::BRACED_WORD)
            {
                found.commented.push(node);
            }
        }
        found
    }

    fn add(&mut self, token: SyntaxToken, blanks: bool) {
        match token.kind() {
            SyntaxKind::COMMENT => self.comments.push(token),
            kind if is_equals(kind, token.text()) => self.equals.push(token),
            kind if has_quote(kind, token.text()) => self.quotes.push(token),
            SyntaxKind::WHITESPACE if blanks => self.blanks.push(token),
            kind if blanks && is_escaped_blank(kind, token.text()) => self.blanks.push(token),
            _ => {}
        }
    }
}

fn is_equals(kind: SyntaxKind, text: &str) -> bool {
    kind == SyntaxKind::OP && matches!(text, "==" | "!=")
}

fn has_quote(kind: SyntaxKind, text: &str) -> bool {
    kind == SyntaxKind::TEXT && text.contains('"')
}

fn is_escaped_blank(kind: SyntaxKind, text: &str) -> bool {
    kind == SyntaxKind::ESCAPE && matches!(text, "\\ " | "\\\t")
}

/// Whether a token right below `node` is one that [`Tokens`] has a list for;
/// of the blanks only those before a line break, before the end of the node, or
/// with a line break of their own count.
fn holds_some(node: &SyntaxNode, blanks: bool) -> bool {
    let mut some = false;
    // The child before is blanks.
    let mut after_blank = false;
    each_child(node, |kind, text| {
        let Some(text) = text else {
            // The first token of a word or a command is no line break.
            some |= after_blank && !is_word_or_command(kind);
            after_blank = false;
            return;
        };
        some |= kind == SyntaxKind::COMMENT || is_equals(kind, text) || has_quote(kind, text);
        if blanks {
            some |= after_blank && text.starts_with('\n');
            some |= is_escaped_blank(kind, text);
            after_blank = kind == SyntaxKind::WHITESPACE;
            some |= after_blank && text.contains('\n');
        }
    });
    some || after_blank
}

fn is_word_or_command(kind: SyntaxKind) -> bool {
    matches!(
        kind,
        SyntaxKind::COMMAND
            | SyntaxKind::BARE_WORD
            | SyntaxKind::BRACED_WORD
            | SyntaxKind::QUOTED_WORD
    )
}

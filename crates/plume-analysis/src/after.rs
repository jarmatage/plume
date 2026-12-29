//! The scripts of `after`, which `after cancel` finds by their text.

use std::collections::HashSet;

use plume_syntax::{SyntaxElement, SyntaxKind, SyntaxNode, TextRange, TextSize};

/// Whether `command` calls `after`.
#[must_use]
pub fn calls_after(command: &SyntaxNode) -> bool {
    command.kind() == SyntaxKind::COMMAND
        && command
            .children()
            .next()
            .is_some_and(|name| matches!(name.to_string().as_str(), "after" | "::after"))
}

/// The outermost scripts given to `after`, in order, that some `after cancel`
/// under `root` may name by their text: all when one is given a text, and when
/// one is given a computed word, which mostly is an id, those whose text is also
/// a value in the file. A change to one, even of its layout, can part it from
/// its `after cancel`.
#[must_use]
pub fn cancelled_scripts(root: &SyntaxNode) -> Vec<TextRange> {
    let mut scripts: Vec<TextRange> = Vec::new();
    let mut cancels = Cancels::ById;
    for command in root.descendants().filter(calls_after) {
        let words: Vec<SyntaxNode> = command.children().skip(1).collect();
        match words.split_first() {
            Some((word, args)) if is_cancel(&word.to_string()) => {
                cancels = cancels.max(cancelled_by(args));
            }
            Some((_, args)) => scripts.extend(
                args.iter()
                    .filter(|word| word.kind() == SyntaxKind::BRACED_WORD)
                    .flat_map(SyntaxNode::children)
                    .filter(|child| child.kind() == SyntaxKind::SCRIPT)
                    .map(|script| script.text_range()),
            ),
            None => {}
        }
    }
    if cancels == Cancels::Computed && !scripts.is_empty() {
        let values = values(root);
        scripts.retain(|&script| values.contains(&root.text().slice(script).to_string()));
    }
    if cancels > Cancels::ById {
        scripts.sort_by_key(|r| r.start());
        let mut end = TextSize::from(0);
        scripts.retain(|script| {
            let outermost = script.start() >= end;
            end = end.max(script.end());
            outermost
        });
        scripts
    } else {
        Vec::new()
    }
}

/// Whether `word` is `cancel`, which Tcl lets a script abbreviate.
fn is_cancel(word: &str) -> bool {
    !word.is_empty() && "cancel".starts_with(word)
}

/// What the `after cancel`s of a file are given, the most telling last.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Cancels {
    /// Ids.
    ById,
    /// A computed word: an id, or the text of a script.
    Computed,
    /// The text of a script.
    ByText,
}

/// What the arguments of `after cancel` are: several words, or one in braces or
/// quotes, are a script's text.
fn cancelled_by(args: &[SyntaxNode]) -> Cancels {
    let computed = |word: &SyntaxNode| {
        word.children()
            .any(|part| matches!(part.kind(), SyntaxKind::VAR_SUBST | SyntaxKind::CMD_SUBST))
    };
    match args {
        [] => Cancels::ById,
        [only] => match only.kind() {
            SyntaxKind::BRACED_WORD | SyntaxKind::QUOTED_WORD => Cancels::ByText,
            _ if computed(only) => Cancels::Computed,
            _ => Cancels::ById,
        },
        _ => Cancels::ByText,
    }
}

/// The texts between braces or quotes under `root` that are read as no code.
fn values(root: &SyntaxNode) -> HashSet<String> {
    let mut values = HashSet::new();
    for word in root.descendants() {
        let quoted = match word.kind() {
            SyntaxKind::BRACED_WORD => false,
            SyntaxKind::QUOTED_WORD => true,
            _ => continue,
        };
        let is_text = |part: SyntaxElement| part.kind() == SyntaxKind::BRACED_TEXT;
        if quoted || word.children_with_tokens().any(is_text) {
            let text = word.text().to_string();
            let inner = text.get(1..text.len().saturating_sub(1));
            values.extend(inner.map(str::to_owned));
        }
    }
    values
}

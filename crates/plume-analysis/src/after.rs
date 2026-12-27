//! The scripts of `after`, which `after cancel` finds by their text.

use plume_syntax::{SyntaxKind, SyntaxNode, TextRange, TextSize};

/// Whether `command` calls `after`.
#[must_use]
pub fn calls_after(command: &SyntaxNode) -> bool {
    command.kind() == SyntaxKind::COMMAND
        && command
            .children()
            .next()
            .is_some_and(|name| matches!(name.to_string().as_str(), "after" | "::after"))
}

/// The outermost scripts given to `after`, in order, when some `after cancel` under
/// `root` names a script by its text; none otherwise. A change to one, even
/// of its layout, can part it from its `after cancel`.
#[must_use]
pub fn cancelled_scripts(root: &SyntaxNode) -> Vec<TextRange> {
    let mut scripts: Vec<TextRange> = Vec::new();
    let mut cancels = false;
    for command in root.descendants().filter(calls_after) {
        let words: Vec<SyntaxNode> = command.children().skip(1).collect();
        match words.split_first() {
            Some((word, args)) if is_cancel(&word.to_string()) => cancels |= names_a_script(args),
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
    if cancels {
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

/// Whether the arguments of `after cancel` are a script's text rather than
/// an id: several words, or one in braces or quotes.
fn names_a_script(args: &[SyntaxNode]) -> bool {
    match args {
        [only] => matches!(
            only.kind(),
            SyntaxKind::BRACED_WORD | SyntaxKind::QUOTED_WORD
        ),
        _ => args.len() > 1,
    }
}

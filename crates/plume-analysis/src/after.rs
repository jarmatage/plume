//! The scripts of `after`, which `after cancel` finds by their text.

use std::collections::HashSet;
use std::ops::Range;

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
/// a value in the file, or an element of a list in one. A change to one, even of its layout, can part it from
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
        // Taken once: a slice of a node's text is found from its start.
        let file = root.text().to_string();
        let start = root.text_range().start();
        let text = |script: TextRange| &file[Range::<usize>::from(script - start)];
        let texts: HashSet<&str> = scripts.iter().map(|&script| text(script)).collect();
        let values = values(root, &texts);
        scripts.retain(|&script| values.contains(text(script)));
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

/// Those of `texts` that are between braces or quotes in what `root` reads as no
/// code, at any depth.
fn values(root: &SyntaxNode, texts: &HashSet<&str>) -> HashSet<String> {
    let lengths: HashSet<usize> = texts.iter().map(|text| text.len()).collect();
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
            // By length first: in deep braces, the texts together are far longer
            // than the word.
            let same = delimited(&text)
                .into_iter()
                .filter(|range| lengths.contains(&range.len()))
                .filter_map(|range| text.get(range))
                .filter(|&inner| texts.contains(inner));
            values.extend(same.map(str::to_owned));
        }
    }
    values
}

/// Where `text` has something between a pair of braces, or from one quote to the
/// next.
fn delimited(text: &str) -> Vec<Range<usize>> {
    let mut found = Vec::new();
    let mut open = Vec::new();
    let mut quote = None;
    let mut escaped = false;
    for (at, byte) in text.bytes().enumerate() {
        if escaped {
            escaped = false;
            continue;
        }
        match byte {
            b'\\' => escaped = true,
            b'{' => open.push(at + 1),
            b'}' => found.extend(open.pop().map(|start| start..at)),
            b'"' => found.extend(quote.replace(at + 1).map(|start| start..at)),
            _ => {}
        }
    }
    // A quoted word may have quotes inside, as those of `$a("b")`.
    if text.len() > 1 {
        found.push(1..text.len() - 1);
    }
    found
}

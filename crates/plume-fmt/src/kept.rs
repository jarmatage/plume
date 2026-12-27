//! What the formatter leaves as written: the lines from a
//! `# plume-format off` comment to the `on` of the same script or to that
//! script's end, and the `after` scripts of a file that cancels one by its
//! text.

use plume_analysis::cancelled_scripts;
use plume_syntax::{SyntaxElement, SyntaxKind, SyntaxNode, SyntaxToken, TextRange, TextSize};

/// The text of one tree that stays as it is.
#[derive(Debug, Default)]
pub(crate) struct Kept {
    /// From the line after an `off` comment to the start of its `on`'s line,
    /// or to the end of the script, by start.
    regions: Vec<TextRange>,
    /// The `after` scripts, by start.
    scripts: Vec<TextRange>,
    /// Both, with overlapping ones merged.
    all: Vec<TextRange>,
}

impl Kept {
    /// What the tree at `root` keeps.
    pub(crate) fn of(root: &SyntaxNode) -> Kept {
        let mut kept = Kept::default();
        for node in root.descendants() {
            if node.kind() == SyntaxKind::SCRIPT {
                regions(&node, &mut kept.regions);
            }
        }
        kept.scripts = cancelled_scripts(root);
        kept.regions.sort_by_key(|r| r.start());
        let mut all: Vec<TextRange> = kept.regions.iter().chain(&kept.scripts).copied().collect();
        all.sort_by_key(|r| r.start());
        for range in all {
            match kept.all.last_mut() {
                Some(last) if range.start() < last.end() => *last = last.cover(range),
                _ => kept.all.push(range),
            }
        }
        kept
    }

    /// The end of the region that starts at `offset`, where a script's line
    /// after an `off` comment starts.
    pub(crate) fn region_end(&self, offset: TextSize) -> Option<TextSize> {
        let at = self
            .regions
            .binary_search_by_key(&offset, |r| r.start())
            .ok()?;
        Some(self.regions[at].end())
    }

    /// Whether the script at `range` is kept whole.
    pub(crate) fn is_script(&self, range: TextRange) -> bool {
        self.scripts
            .binary_search_by_key(&range.start(), |r| r.start())
            .is_ok_and(|at| self.scripts[at] == range)
    }

    /// Whether all of `range` is kept.
    pub(crate) fn covers(&self, range: TextRange) -> bool {
        let after = self.all.partition_point(|r| r.start() <= range.start());
        after > 0 && self.all[after - 1].contains_range(range)
    }
}

/// Whether a comment turns formatting off or on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Directive {
    Off,
    On,
}

/// `# plume-format off` or `on`, with an optional `:` before the word and
/// any text after it, as a comment on a line of its own.
fn directive(comment: &SyntaxToken) -> Option<Directive> {
    let rest = comment
        .text()
        .strip_prefix('#')?
        .trim_start()
        .strip_prefix("plume-format")?;
    let word = rest.trim_start();
    let word = match word.strip_prefix(':') {
        Some(word) => word.trim_start(),
        // The words are apart.
        None if word.len() < rest.len() => word,
        None => return None,
    };
    // `off,` is `off` with text after it, `offf` and `off-hand` are not.
    let end = word
        .find(|c: char| !(c.is_alphanumeric() || c == '-' || c == '_'))
        .unwrap_or(word.len());
    let directive = match &word[..end] {
        "off" => Directive::Off,
        "on" => Directive::On,
        _ => return None,
    };
    let mut before = comment.prev_token();
    // The formatter drops a `;` or a continuation that nothing is before.
    while before.as_ref().is_some_and(|t| {
        matches!(
            t.kind(),
            SyntaxKind::WHITESPACE | SyntaxKind::SEMICOLON | SyntaxKind::CONTINUATION
        )
    }) {
        before = before.and_then(|t| t.prev_token());
    }
    before
        .is_none_or(|t| t.kind() == SyntaxKind::NEWLINE)
        .then_some(directive)
}

/// Adds the regions of `script`'s own directives to `out`.
fn regions(script: &SyntaxNode, out: &mut Vec<TextRange>) {
    // An `off` comment has been read; its region starts after its newline.
    let mut off = false;
    let mut start = None;
    // The end of the last newline: where a comment's line starts.
    let mut line = script.text_range().start();
    for element in script.children_with_tokens() {
        let SyntaxElement::Token(token) = element else {
            continue;
        };
        match token.kind() {
            SyntaxKind::NEWLINE => {
                line = token.text_range().end();
                if off && start.is_none() {
                    start = Some(line);
                }
            }
            SyntaxKind::COMMENT => match directive(&token) {
                Some(Directive::Off) => off = true,
                Some(Directive::On) => {
                    if let Some(start) = start.take() {
                        out.push(TextRange::new(start, line));
                    }
                    off = false;
                }
                None => {}
            },
            _ => {}
        }
    }
    if let Some(start) = start {
        out.push(TextRange::new(start, script.text_range().end()));
    }
}

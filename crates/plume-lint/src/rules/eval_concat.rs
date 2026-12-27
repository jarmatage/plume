//! `eval-concat`: `eval` or `uplevel` with several script words, which Tcl
//! joins into one string and reads again.

use plume_analysis::Target;
use plume_signatures::is_level;
use plume_syntax::{Dialect, SyntaxKind, SyntaxNode};

use super::script_words::{Written, is_list_call, written};
use crate::context::Ctx;

const RULE: &str = "eval-concat";

pub(crate) fn run(cx: &mut Ctx) {
    let model = cx.model;
    for command in &model.commands {
        let name = match command.name.as_deref() {
            Some(name)
                if command.target == Target::Signature && command.dialect == Dialect::Tcl =>
            {
                name.strip_prefix("::").unwrap_or(name)
            }
            _ => continue,
        };
        let args = command.shapes.get(1..).unwrap_or_default();
        // `eval a {*}$b` has already taken the step the message suggests, and
        // an expanded word hides how many words there are.
        if args.iter().any(|s| s.expanded) {
            continue;
        }
        // `eval [list cmd] $args`: the words are lists, and a concatenation
        // of lists is a list.
        let quoted = command.words.iter().skip(1).any(
            |word| matches!(written(word), Written::Single(subst) if is_list_call(model, &subst)),
        );
        if quoted {
            continue;
        }
        let scripts = match name {
            "eval" => args.len(),
            "uplevel" => match args.first() {
                Some(level) if level.literal.as_deref().is_some_and(is_level) => args.len() - 1,
                // `uplevel $a $b` is a level and a script, or two words.
                Some(first) if first.literal.is_none() && args.len() == 2 => 0,
                _ => args.len(),
            },
            _ => continue,
        };
        let Some(word) = command.words.first().filter(|_| scripts >= 2) else {
            continue;
        };
        // `uplevel 1 namespace current`: joining bare words changes none.
        let first = command.words.len() - scripts;
        if command.words[first..].iter().all(is_plain) {
            continue;
        }
        cx.report(
            RULE,
            word.text_range(),
            format!(
                "{name} concatenates its arguments into one script; use {{*}} or [list ...] instead"
            ),
            None,
        );
    }
}

/// Whether a word is bare text that Tcl reads the same again: nothing in it
/// is substituted, escaped or quoted.
fn is_plain(word: &SyntaxNode) -> bool {
    word.kind() == SyntaxKind::BARE_WORD
        && !word
            .text()
            .to_string()
            .contains(['$', '[', ']', '\\', '{', '}', '"', ';', '#'])
}

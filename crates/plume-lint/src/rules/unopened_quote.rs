//! `unopened-quote`: a `"` in the middle of a bare word, which Tcl reads as
//! a literal character rather than the start of a quoted string.

use plume_signatures::{ArgType, Role};
use plume_syntax::{SyntaxElement, SyntaxKind, TextRange, TextSize};

use crate::context::Ctx;

const RULE: &str = "unopened-quote";

pub(crate) fn run(cx: &mut Ctx) {
    let model = cx.model;
    for command in &model.commands {
        for (i, word) in command.words.iter().enumerate() {
            if word.kind() != SyntaxKind::BARE_WORD {
                continue;
            }
            // `expr` reads the quotes of an expression as string delimiters.
            let role = command.binding.as_ref().and_then(|b| b.roles.get(i));
            if matches!(
                role,
                Some(Role::Arg(ArgType::Expr) | Role::OptionValue(ArgType::Expr))
            ) {
                continue;
            }
            let quote = word
                .descendants_with_tokens()
                .filter_map(SyntaxElement::into_token)
                // A command substitution's words are looked at themselves.
                .filter(|t| {
                    t.kind() == SyntaxKind::TEXT
                        && t.parent_ancestors()
                            .take_while(|node| node != word)
                            .all(|node| node.kind() != SyntaxKind::SCRIPT)
                })
                .find_map(|t| {
                    let i = t.text().find('"')?;
                    let at = t.text_range().start() + TextSize::from(u32::try_from(i).ok()?);
                    Some(TextRange::at(at, TextSize::from(1)))
                });
            if let Some(range) = quote {
                cx.report(
                    RULE,
                    range,
                    "quote in the middle of a word is a literal character".into(),
                    None,
                );
            }
        }
    }
}

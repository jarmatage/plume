//! `dynamic-code`: a script that is only known at runtime, so plume can't
//! check it.

use plume_analysis::{Command, FileModel};
use plume_syntax::{SyntaxElement, SyntaxKind, SyntaxNode};

use super::script_words::{Written, is_list_call, script_words};
use crate::context::Ctx;

const RULE: &str = "dynamic-code";

pub(crate) fn run(cx: &mut Ctx) {
    let model = cx.model;
    for command in &model.commands {
        for script in script_words(command) {
            // Words that mix text and substitutions are `unbraced-body`'s.
            let Written::Single(subst) = &script.written else {
                continue;
            };
            if is_list_call(model, subst) || is_passed_in(model, command, subst) {
                continue;
            }
            cx.report(
                RULE,
                script.word.text_range(),
                "script is only known at runtime, so it can't be checked".to_owned(),
                None,
            );
        }
    }
}

/// `$body` where `body` is a parameter of the proc the call is in: a script
/// the caller hands in, checked where it is written.
fn is_passed_in(model: &FileModel, command: &Command, subst: &SyntaxNode) -> bool {
    if subst.kind() != SyntaxKind::VAR_SUBST
        || subst
            .children()
            .any(|n| n.kind() == SyntaxKind::ARRAY_INDEX)
        || !model.is_proc_like(command.scope)
    {
        return false;
    }
    let name = subst
        .children_with_tokens()
        .filter_map(SyntaxElement::into_token)
        .find(|t| t.kind() == SyntaxKind::VAR_NAME);
    let (Some(name), Some(params)) = (name, &model.scopes[command.scope].params) else {
        return false;
    };
    params.iter().any(|p| p.name == name.text())
}

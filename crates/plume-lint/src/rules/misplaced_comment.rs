//! `misplaced-comment`: a `#` word after a command's arguments, meant as a
//! comment, that makes a known command's argument count wrong.

use plume_analysis::{Command, Target};
use plume_signatures::{BindErrorKind, BindStatus};
use plume_syntax::SyntaxKind;

use crate::context::Ctx;

const RULE: &str = "misplaced-comment";

pub(crate) fn run(cx: &mut Ctx) {
    let model = cx.model;
    for command in &model.commands {
        if let Some(i) = comment_word(command) {
            cx.report(
                RULE,
                command.words[i].text_range(),
                "\"#\" starts an argument here, not a comment; use \";#\"".into(),
                None,
            );
        }
    }
}

/// The first bare word (after the command word) starting with `#` in a call
/// of a known command whose argument count is wrong at that word or before
/// it. `command-args` stays quiet for such a call.
pub(crate) fn comment_word(command: &Command) -> Option<usize> {
    if command.target != Target::Signature {
        return None;
    }
    let BindStatus::Error(error) = &command.binding.as_ref()?.status else {
        return None;
    };
    if error.kind != BindErrorKind::WrongArgs {
        return None;
    }
    let from = error.word.unwrap_or(0).max(1);
    (from..command.words.len()).find(|&i| {
        command.words[i].kind() == SyntaxKind::BARE_WORD
            && command.shapes[i]
                .literal
                .as_deref()
                .is_some_and(|l| l.starts_with('#'))
    })
}

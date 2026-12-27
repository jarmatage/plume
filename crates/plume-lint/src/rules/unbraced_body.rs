//! `unbraced-body`: a script argument in quotes, or mixing text and
//! substitutions, so the substitutions happen before the script runs.

use super::script_words::{Written, script_words};
use crate::context::Ctx;

const RULE: &str = "unbraced-body";

pub(crate) fn run(cx: &mut Ctx) {
    let model = cx.model;
    for command in &model.commands {
        for script in script_words(command) {
            if matches!(script.written, Written::Unbraced) {
                cx.report(
                    RULE,
                    script.word.text_range(),
                    "body is not braced, so its substitutions happen before it runs".to_owned(),
                    None,
                );
            }
        }
    }
}

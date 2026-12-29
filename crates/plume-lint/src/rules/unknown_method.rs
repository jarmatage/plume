//! `unknown-method`: a method call that no class of the object has, or an
//! unexported method called from outside the object.

use crate::context::{Call, Claim, Ctx};

const RULE: &str = "unknown-method";

pub(crate) fn run(cx: &mut Ctx) {
    let model = cx.model;
    for (id, command) in model.commands.iter().enumerate() {
        let Some(called) = cx.method_call(id) else {
            continue;
        };
        let Call::Method {
            classes,
            method,
            method_word,
            external,
            ..
        } = &called.call
        else {
            continue;
        };
        // An `unknown` method of its own takes any name.
        if classes.iter().any(|c| c.unknown_handler) {
            continue;
        }
        let (Some(first), Some(word)) = (classes.first(), command.words.get(*method_word)) else {
            continue;
        };
        let class = &first.name;
        let found: Vec<_> = classes
            .iter()
            .filter_map(|c| c.methods.get(method))
            .collect();
        let message = if found.is_empty() {
            format!("unknown method \"{method}\" for class \"{class}\"")
        } else if *external && !found.iter().any(|m| m.exported) {
            format!(
                "method \"{method}\" of class \"{class}\" isn't exported, so only \"my {method}\" can call it"
            )
        } else {
            continue;
        };
        let claim = Claim::MethodCall(&called);
        cx.report_if_sure(&claim, RULE, word.text_range(), || message, None);
    }
}

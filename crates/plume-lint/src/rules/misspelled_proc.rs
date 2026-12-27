//! `misspelled-proc`: a call of a name that nothing defines and that is a slip
//! of the keyboard away from a proc of the file or of one it sees. It has a
//! name of its own, so that it is on where `unknown-command`'s warnings are
//! not, which every command of a tool gives.
//!
//! A tool's command may be named almost like a proc, its wrapper for one. A
//! finding needs what one about a misspelled variable does: a name that is
//! nowhere else, whose other words are the proc's.

use super::near_miss::{MAX_NAME, is_name_char, misspelled_part, near_names};
use super::unknown_command::{OTHER_COMMANDS, What};
use crate::Severity;
use crate::context::Ctx;

pub(super) const RULE: &str = "misspelled-proc";

pub(crate) fn run(cx: &mut Ctx) {
    for unknown in &*cx.unknown_names() {
        if let What::Proc(meant) = &unknown.what {
            let name = &unknown.name;
            let message = format!("unknown command \"{name}\"; did you mean \"{meant}\"?");
            match unknown.doubt {
                Some(doubt) => {
                    cx.quiet(RULE, Severity::Warning, unknown.range, || message, doubt);
                }
                None => cx.report(RULE, unknown.range, message, None),
            }
        }
    }
}

/// The name of a proc that a call of `name`, which nothing defines, misspells;
/// `is_proc` tells whether a call of a name there would run a proc.
pub(super) fn meant(cx: &Ctx, name: &str, is_proc: impl Fn(&str) -> bool) -> Option<String> {
    let (namespace, last) = name.split_at(name.rfind("::").map_or(0, |at| at + 2));
    if last.len() > MAX_NAME
        || !last.chars().all(is_name_char)
        || OTHER_COMMANDS.contains(&last)
        || cx.context.called_elsewhere(last)
        // Most names are a tool's, and there more than once.
        || !cx.names().once(last)
    {
        return None;
    }
    near_names(last)
        .into_iter()
        .filter(|meant| {
            misspelled_part(last, meant).is_some_and(|part| cx.names().only_mention(last, part))
        })
        .map(|meant| format!("{namespace}{meant}"))
        .find(|meant| is_proc(meant))
}

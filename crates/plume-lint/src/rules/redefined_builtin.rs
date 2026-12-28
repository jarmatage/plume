//! `redefined-builtin`: an unconditional `proc` that takes the name of a
//! bundled command. A user signature file describes the project's own
//! procs, so the names only it adds aren't reported. A `proc` after a guard
//! that may return early is conditional too.

use std::collections::HashMap;

use plume_analysis::CommandId;

use super::renames::renamed_name;
use crate::context::{Claim, Ctx};

const RULE: &str = "redefined-builtin";

/// The bundled procs whose manual page tells applications to redefine them.
const HOOKS: &[&str] = &["msgcat::mcunknown"];

pub(crate) fn run(cx: &mut Ctx) {
    let model = cx.model;
    // The first literal `rename` of each command.
    let mut renamed: HashMap<String, CommandId> = HashMap::new();
    for (id, c) in model.commands.iter().enumerate() {
        if let Some(old) = renamed_name(c) {
            renamed.entry(old).or_insert(id);
        }
    }
    for (id, def) in model.procs.iter().enumerate() {
        let Some(qualified) = &def.qualified else {
            continue;
        };
        let name = qualified.strip_prefix("::").unwrap_or(qualified);
        if !cx.registry.is_bundled(name) || HOOKS.contains(&name) {
            continue;
        }
        let Some(command) = model.commands.get(def.command) else {
            continue;
        };
        // `rename exit __exit; proc exit ...` wraps the command, which is
        // gone by the time the proc is defined.
        if renamed.get(qualified).is_some_and(|&r| r < def.command) {
            continue;
        }
        let Some(word) = command.words.get(1) else {
            continue;
        };
        // `if {[info commands X] eq {}} {proc X ...}` redefines nothing, and
        // neither does `if {[info commands X] ne {}} return; proc X ...`.
        cx.report_if_sure(
            &Claim::BuiltinRedefinition(id),
            RULE,
            word.text_range(),
            || format!("proc redefines the known command \"{name}\""),
            None,
        );
    }
}

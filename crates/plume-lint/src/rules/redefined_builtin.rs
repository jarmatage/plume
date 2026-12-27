//! `redefined-builtin`: an unconditional `proc` that takes the name of a
//! bundled command. A user signature file describes the project's own
//! procs, so the names only it adds aren't reported. A `proc` after a guard
//! that may return early is conditional too.

use std::collections::HashMap;

use plume_analysis::{Command, CommandId, FileModel};

use super::renames::renamed_name;
use crate::context::Ctx;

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
    let may_end = model.commands.iter().position(|c| returns_early(model, c));
    for def in &model.procs {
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
        // `if {[info commands X] eq {}} {proc X ...}` redefines nothing, and
        // neither does `if {[info commands X] ne {}} return; proc X ...`.
        if command.conditional || may_end.is_some_and(|r| r < def.command) {
            continue;
        }
        // `rename exit __exit; proc exit ...` wraps the command, which is
        // gone by the time the proc is defined.
        if renamed.get(qualified).is_some_and(|&r| r < def.command) {
            continue;
        }
        let Some(word) = command.words.get(1) else {
            continue;
        };
        cx.report(
            RULE,
            word.text_range(),
            format!("proc redefines the known command \"{name}\""),
            None,
        );
    }
}

/// Whether the script of the file may end here: a `return` outside a proc
/// that only some runs reach. A bare `if ... return` has no command of its
/// own.
fn returns_early(model: &FileModel, c: &Command) -> bool {
    if c.placement.in_proc
        || c.placement.deferred
        || c.placement.foreign
        || model.never_runs(c.node.text_range())
    {
        return false;
    }
    // `catch` keeps a `return` from ending the file.
    if c.run_chain
        .iter()
        .any(|&id| is(model.commands[id].name.as_deref(), "catch"))
    {
        return false;
    }
    if is(c.name.as_deref(), "return") {
        return c.conditional && !fails(c);
    }
    is(c.name.as_deref(), "if")
        && c.binding.as_ref().is_some_and(|binding| {
            c.shapes
                .iter()
                .zip(&binding.roles)
                .skip(2)
                .any(|(s, role)| s.literal.as_deref() == Some("return") && !role.never_runs())
        })
}

/// Whether a `return` is `return -code error`, which fails the file as
/// `error` does: no guard against defining something twice.
fn fails(c: &Command) -> bool {
    c.shapes.windows(2).any(|w| {
        w[0].literal.as_deref() == Some("-code")
            && matches!(w[1].literal.as_deref(), Some("error" | "1"))
    })
}

fn is(word: Option<&str>, name: &str) -> bool {
    word.is_some_and(|w| w.trim_start_matches("::") == name)
}

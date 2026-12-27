//! `unknown-command`: a call of a name that nothing in the file, the bundled
//! signatures or the visible files of the workspace defines, a math function
//! of an expression included. A name that is all but a Tcl command's is an
//! error, from `standard` on; any other is a warning in `strict`.
//!
//! The rule goes quiet from the first command that may define commands it
//! can't see (a stop of [`command_facts`]): a `source`, `load` or unbundled
//! `package require` the workspace doesn't resolve
//! ([`FileContext::resolved_stops`]). A file with a `proc unknown`, or
//! that sees a file that makes the command set unknowable
//! ([`FileContext::commands_unknowable`]), is never checked.
//!
//! [`FileContext::resolved_stops`]: plume_analysis::FileContext::resolved_stops
//! [`FileContext::commands_unknowable`]: plume_analysis::FileContext::commands_unknowable

use std::collections::HashSet;

use plume_analysis::{
    Command, CommandFacts, FileModel, Target, command_facts, ensembles_own, is_shadowed, qualify,
    tail,
};
use plume_signatures::math_arity;
use plume_syntax::{Dialect, SyntaxKind, WordShape};

use super::expr_nodes::{Functions, expr_nodes, function_name};
use super::near_miss::{Slip, ends_alike, slip};
use crate::Severity;
use crate::context::Ctx;

const RULE: &str = "unknown-command";

/// The shortest name taken for a misspelled Tcl command, and the shortest
/// command it may misspell.
const MIN_NAME: usize = 4;

/// Real commands, and names a helper may well have, one slip away from a Tcl
/// command: of EDA tools and simulators, on-chip debuggers, Tk, Expect, later
/// versions of Tcl, Unix, and plain English.
const OTHER_COMMANDS: &[&str] = &[
    "alter", "care", "cast", "chain", "clan", "click", "cloak", "cloc", "clone", "coach", "diet",
    "duct", "edit", "emit", "even", "evil", "exist", "fill", "find", "fine", "fire", "five",
    "flash", "foment", "form", "goal", "into", "last", "lead", "leap", "least", "lest", "link",
    "lint", "lisp", "loop", "lost", "loud", "lseq", "oven", "pits", "plush", "real", "reed",
    "road", "slit", "span", "spit", "sting", "stitch", "strong", "swan", "swatch", "tall", "tide",
    "tile", "till", "tire", "toll", "track", "trade", "truce", "upload", "upset", "whale", "white",
    "wile",
];

pub(crate) fn run(cx: &mut Ctx) {
    let model = cx.model;
    let facts = Facts::new(model, command_facts(model));
    if facts.commands.unknown_handler || cx.context.commands_unknowable {
        return;
    }
    // The first command that may define commands plume can't see.
    let resolved = &cx.context.resolved_stops;
    let unknowable_from = facts
        .commands
        .stops
        .iter()
        .map(|(id, _)| *id)
        .find(|&id| !resolved.contains(&model.commands[id].node.text_range()));
    let mut functions = Functions::default();
    let mut asked = None;
    for (id, command) in model.commands.iter().enumerate() {
        if let Some(from) = unknowable_from {
            if id > from {
                break;
            }
            // A body runs when it is called, which may be after the stop.
            if model.is_proc_like(command.scope) {
                continue;
            }
        }
        if command.target == Target::Signature {
            unknown_functions(cx, command, &mut functions);
        }
        if command.dialect != Dialect::Tcl || command.target != Target::Unknown {
            continue;
        }
        let (Some(name), Some(word)) = (&command.name, command.words.first()) else {
            continue;
        };
        if facts.is_known(cx, command, name)
            || cx.workspace_knows(command, name)
            || cx.is_data(command)
        {
            continue;
        }
        let meant = misspelled(cx, name).filter(|_| {
            !asked
                .get_or_insert_with(|| asked_for(model))
                .contains(name.as_str())
        });
        match meant {
            Some(meant) => cx.report_with_severity(
                RULE,
                Severity::Error,
                word.text_range(),
                format!("unknown command \"{name}\"; did you mean \"{meant}\"?"),
                None,
            ),
            None => cx.report(
                RULE,
                word.text_range(),
                format!("unknown command \"{name}\""),
                None,
            ),
        }
    }
}

/// Reports the math functions the expressions of `command` call that Tcl
/// doesn't have and nothing visible defines.
fn unknown_functions(cx: &mut Ctx, command: &Command, functions: &mut Functions) {
    for call in expr_nodes(command) {
        if call.kind() != SyntaxKind::FUNC_CALL {
            continue;
        }
        let Some(name) = function_name(&call) else {
            continue;
        };
        if math_arity(name.text()).is_none()
            && cx
                .registry
                .get(&format!("tcl::mathfunc::{}", name.text()))
                .is_none()
            && !functions.may_define(cx, command, name.text())
            && !cx.replaced_signature(command)
            && !cx.is_data(command)
        {
            cx.report(
                RULE,
                name.text_range(),
                format!("unknown math function \"{}\"", name.text()),
                None,
            );
        }
    }
}

/// The built-in Tcl command that `name` misspells. Never a proc of the
/// project: a wrapper is often named almost like the command it wraps, and
/// for the same reason a name that is a built-in with another end (`putsx`,
/// `exec2`) misspells none.
fn misspelled<'c>(cx: &Ctx<'c>, name: &str) -> Option<&'c str> {
    let long = |name: &str| name.len() >= MIN_NAME;
    if !long(name) || OTHER_COMMANDS.contains(&name) {
        return None;
    }
    cx.registry
        .bundled_names()
        // Not `my` and `next`, nor the obsolete `case`; `auto_load` and
        // `tclLog` are rarely called.
        .filter(|c| {
            long(c)
                && c.bytes().all(|b| b.is_ascii_lowercase())
                && !matches!(*c, "case" | "nextto" | "self" | "next")
        })
        .filter(|command| {
            slip(name, command).is_some_and(|s| {
                s.of_letters()
                    && match s {
                        Slip::Swapped(..) | Slip::Dropped(_) => true,
                        Slip::Added(_) | Slip::Replaced(..) => ends_alike(name, command),
                    }
                    && !name.eq_ignore_ascii_case(command)
            })
        })
        // The set has no order.
        .min()
}

/// The names that the file asks `info commands` or `info procs` for: it
/// knows that the command may not be there.
fn asked_for(model: &FileModel) -> HashSet<&str> {
    let own = model.commands.iter().map(|c| (&c.path, &c.shapes));
    let possible = model.possible_commands.iter().map(|c| (&c.path, &c.shapes));
    own.chain(possible)
        .filter(|(path, _)| {
            matches!(path.as_slice(), [info, what] if info == "info" && (what == "commands" || what == "procs"))
        })
        .filter_map(|(_, shapes)| shapes.get(2).and_then(WordShape::value).map(tail))
        .collect()
}

/// What the file defines.
struct Facts<'m> {
    /// What it creates, where it stops being knowable, and whether it
    /// handles unknown commands.
    commands: CommandFacts,
    /// The qualified names of the file's procs, without a leading `::`.
    procs: HashSet<&'m str>,
    /// Their tails.
    proc_tails: HashSet<&'m str>,
}

impl<'m> Facts<'m> {
    fn new(model: &'m FileModel, commands: CommandFacts) -> Facts<'m> {
        let mut facts = Facts {
            commands,
            procs: HashSet::new(),
            proc_tails: HashSet::new(),
        };
        for q in model.procs.iter().filter_map(|p| p.qualified.as_deref()) {
            facts.procs.insert(strip_colons(q));
            facts.proc_tails.insert(tail(q));
        }
        facts
    }

    /// Whether a call of `name` is a call of something the file defines.
    fn is_known(&self, cx: &Ctx, command: &Command, name: &str) -> bool {
        // `for` in `::tcl::dict` is `dict for`, which plume doesn't bind.
        if ensembles_own(cx.registry, &command.namespace, name) {
            return true;
        }
        // A proc named like a bundled command.
        if is_shadowed(&cx.parsed.shadowed, command.dialect, name) {
            return true;
        }
        if self.commands.created.contains(tail(name)) {
            return true;
        }
        // A bundled command of the namespace the call runs in (`prefix` in
        // `::tcl`).
        if !command.namespace.is_empty()
            && cx
                .registry
                .get(&qualify(&command.namespace, name))
                .is_some()
        {
            return true;
        }
        // A proc the model couldn't pick (several with other parameters),
        // by the namespaces Tcl would look in.
        let written = strip_colons(name);
        if name.starts_with("::") {
            self.procs.contains(written)
        } else if command.namespace.is_empty() {
            self.proc_tails.contains(tail(written))
        } else {
            let local = qualify(&command.namespace, name);
            self.procs.contains(written) || self.procs.contains(strip_colons(&local))
        }
    }
}

fn strip_colons(name: &str) -> &str {
    name.strip_prefix("::").unwrap_or(name)
}

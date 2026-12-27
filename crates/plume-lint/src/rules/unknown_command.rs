//! `unknown-command`: a call of a name that nothing in the file, the bundled
//! signatures or the visible files of the workspace defines, a math function
//! of an expression included. A name that is all but a Tcl command's is
//! reported from `standard` on; any other is a warning in `strict`, but for a
//! misspelled proc of the project, which is `misspelled-proc`'s.
//!
//! The rule goes quiet from the first command that may define commands it
//! can't see (a stop of [`command_facts`]): a `source`, `load` or unbundled
//! `package require` the workspace doesn't resolve
//! ([`FileContext::resolved_stops`]). A file with a `proc unknown`, or
//! that sees a file that makes the command set unknowable
//! ([`FileContext::commands_unknowable`]), is never checked. Two mistakes show
//! after a stop too: the `else` or `elseif` of an `if` that ended on a line
//! above, an error, and a misspelled Tcl command, which is only a warning there.
//!
//! [`FileContext::resolved_stops`]: plume_analysis::FileContext::resolved_stops
//! [`FileContext::commands_unknowable`]: plume_analysis::FileContext::commands_unknowable

use std::collections::HashSet;

use plume_analysis::{
    Command, CommandFacts, CommandId, FileModel, Target, command_facts, ensembles_own, is_shadowed,
    qualify, tail,
};
use plume_signatures::math_arity;
use plume_syntax::{Dialect, SyntaxKind, SyntaxNode, TextRange, WordShape};

use super::expr_nodes::{Functions, expr_nodes, function_name};
use super::flow::Flow;
use super::misspelled_proc;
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
pub(super) const OTHER_COMMANDS: &[&str] = &[
    "alter", "care", "cast", "chain", "clan", "click", "cloak", "cloc", "clone", "coach", "diet",
    "duct", "edit", "emit", "even", "evil", "exist", "fill", "find", "fine", "fire", "five",
    "flash", "foment", "form", "goal", "into", "last", "lead", "leap", "least", "length", "lest",
    "link", "lint", "lisp", "loop", "lost", "loud", "lseq", "oven", "pits", "plush", "real",
    "reed", "road", "slit", "span", "spit", "sting", "stitch", "strong", "swan", "swatch", "tall",
    "tide", "tile", "till", "tire", "toll", "track", "trade", "truce", "upload", "upset", "whale",
    "white", "wile",
];

/// Names one slip away from `set` that are commands of Unix or may well be a
/// helper's or a tool's.
const NOT_SET: &[&str] = &[
    "sat", "sea", "sec", "sect", "sed", "see", "sel", "sent", "sep", "seq", "seta", "sets", "setx",
    "sit", "slet", "sta",
];

/// A command or math function that is called and that nothing defines.
pub(crate) struct Unknown {
    /// The name in the call.
    pub(super) range: TextRange,
    pub(super) name: String,
    pub(super) what: What,
}

/// What is known of an [`Unknown`] name.
pub(super) enum What {
    /// A math function.
    Function,
    /// The `else` or `elseif` of an `if` that ended on a line above.
    Stray,
    /// The built-in Tcl command it misspells.
    Builtin {
        meant: String,
        /// Whether plume sees every command that is defined by then.
        sure: bool,
    },
    /// The proc it misspells, which is [`misspelled_proc`]'s to report.
    Proc(String),
    /// Nothing.
    Other,
}

pub(crate) fn run(cx: &mut Ctx) {
    for Unknown { range, name, what } in &*cx.unknown_names() {
        let (severity, message) = match what {
            What::Function => (
                Severity::Warning,
                format!("unknown math function \"{name}\""),
            ),
            What::Stray => (
                Severity::Error,
                format!(
                    "unknown command \"{name}\"; it must be on the line of the \"}}\" that ends the \"if\" body"
                ),
            ),
            What::Builtin { meant, sure } => {
                let message = format!("unknown command \"{name}\"; did you mean \"{meant}\"?");
                if *sure {
                    (Severity::Error, message)
                } else {
                    cx.report_likely_error(RULE, *range, message);
                    continue;
                }
            }
            What::Proc(_) => continue,
            What::Other => (Severity::Warning, format!("unknown command \"{name}\"")),
        };
        cx.report_with_severity(RULE, severity, *range, message, None);
    }
}

/// The unknown names of the file, for [`Ctx::unknown_names`].
pub(crate) fn unknown_names(cx: &Ctx) -> Vec<Unknown> {
    let model = cx.model;
    let facts = Facts::new(model, command_facts(model));
    let handled = facts.commands.unknown_handler || cx.context.computes_command_names();
    // The first command that may define commands plume can't see.
    let resolved = &cx.context.resolved_stops;
    let unknowable_from = facts
        .commands
        .stops
        .iter()
        .map(|(id, _)| *id)
        .find(|&id| !resolved.contains(&model.commands[id].node.text_range()));
    let all = !facts.commands.unknown_handler && !cx.context.commands_unknowable;
    // Without that rule, a misspelled proc is any unknown command.
    let procs = cx.options.rules.contains(misspelled_proc::RULE);
    let flow = Flow { model };
    let mut functions = Functions::default();
    let mut asked = None;
    let mut strays = HashSet::new();
    let mut found = Vec::new();
    for (id, command) in model.commands.iter().enumerate() {
        // A body runs when it is called, which may be after the stop.
        let checked = all
            && unknowable_from.is_none_or(|from| id <= from && !model.is_proc_like(command.scope));
        if checked && command.target == Target::Signature {
            unknown_functions(cx, command, &mut functions, &mut found);
        }
        if command.dialect != Dialect::Tcl || command.target != Target::Unknown {
            continue;
        }
        let (Some(name), Some(word)) = (&command.name, command.words.first()) else {
            continue;
        };
        // No code plume can't see is likely to define an `else`.
        let stray = !handled && is_stray(model, command, name, &strays);
        // Nor one that is all but a Tcl command, or a proc of the project.
        if !(checked || stray)
            && (handled || !cx.names().once(tail(name)) || flow.caught_command(id))
        {
            continue;
        }
        if facts.is_known(cx, command, name)
            || cx.workspace_knows(command, name)
            || cx.is_data(command)
        {
            continue;
        }
        let mut asked_for = || {
            asked
                .get_or_insert_with(|| asked_for(model))
                .contains(tail(name))
        };
        let what = if stray {
            strays.insert(id);
            What::Stray
        } else if let Some(meant) = misspelled(cx, id, name) {
            if !asked_for() {
                What::Builtin {
                    meant: meant.to_owned(),
                    sure: checked,
                }
            } else if checked {
                What::Other
            } else {
                continue;
            }
        } else if procs
            && let Some(meant) =
                misspelled_proc::meant(cx, name, |meant| facts.is_proc(cx, command, meant))
            && !asked_for()
            // A command that a catch probes for, or that the proc wraps.
            && !flow.caught_command(id)
            && !in_proc(model, command, &meant)
        {
            What::Proc(meant)
        } else if checked {
            What::Other
        } else {
            continue;
        };
        found.push(Unknown {
            range: word.text_range(),
            name: name.clone(),
            what,
        });
    }
    found
}

/// Whether `command` is in the body of a proc called `name`, whatever its
/// namespace.
fn in_proc(model: &FileModel, command: &Command, name: &str) -> bool {
    let at = command.node.text_range().start();
    model.procs.iter().any(|p| {
        p.qualified
            .as_deref()
            .is_some_and(|q| tail(q) == tail(name))
            && model.commands[p.command].node.text_range().contains(at)
    })
}

/// Whether `command` starts with an `else` or `elseif` that belongs to an
/// `if`: the command before it in its script is one, or another such `else`
/// or `elseif`, one of `strays`.
fn is_stray(model: &FileModel, command: &Command, name: &str, strays: &HashSet<CommandId>) -> bool {
    matches!(name, "else" | "elseif")
        && std::iter::successors(command.node.prev_sibling(), SyntaxNode::prev_sibling)
            .find(|node| node.kind() == SyntaxKind::COMMAND)
            .and_then(|node| model.command_at(&node))
            .is_some_and(|before| {
                strays.contains(&before)
                    || (model.commands[before].target == Target::Signature
                        && model.commands[before].name.as_deref() == Some("if"))
            })
}

/// Adds the math functions the expressions of `command` call that Tcl
/// doesn't have and nothing visible defines.
fn unknown_functions(
    cx: &Ctx,
    command: &Command,
    functions: &mut Functions,
    found: &mut Vec<Unknown>,
) {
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
            found.push(Unknown {
                range: name.text_range(),
                name: name.text().to_owned(),
                what: What::Function,
            });
        }
    }
}

/// The built-in Tcl command that `name`, called by command `id`, misspells.
fn misspelled<'c>(cx: &Ctx<'c>, id: CommandId, name: &str) -> Option<&'c str> {
    misspelled_name(cx, name).or_else(|| misspells_set(cx, id, name).then_some("set"))
}

/// Whether `name` misspells `set`, which is too short to be told by its name
/// alone: command `id` gives a value to a variable that other commands of its
/// scope use.
fn misspells_set(cx: &Ctx, id: CommandId, name: &str) -> bool {
    let command = &cx.model.commands[id];
    let [_, variable, _] = command.shapes.as_slice() else {
        return false;
    };
    slip(name, "set").is_some_and(Slip::of_letters)
        && !name.eq_ignore_ascii_case("set")
        && !NOT_SET.contains(&name)
        // More than one use is a command's.
        && cx.names().once(name)
        && variable.value().is_some_and(|variable| {
            // An element's events have the name of its array.
            let variable = variable.split('(').next().unwrap_or(variable);
            cx.model
                .events
                .iter()
                .any(|e| e.command != id && e.scope == command.scope && e.name == variable)
        })
}

/// The built-in Tcl command that `name` alone tells. A wrapper is often named
/// almost like the command it wraps, so a name that is a built-in with another end (`putsx`,
/// `exec2`) misspells none.
fn misspelled_name<'c>(cx: &Ctx<'c>, name: &str) -> Option<&'c str> {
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

    /// Whether a call of `name` in the place of `command` would run a proc of
    /// the file or of one it sees.
    fn is_proc(&self, cx: &Ctx, command: &Command, name: &str) -> bool {
        (self.proc_tails.contains(tail(name)) && self.is_known(cx, command, name))
            || (cx.context.has_proc(tail(name)) && cx.workspace_knows(command, name))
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

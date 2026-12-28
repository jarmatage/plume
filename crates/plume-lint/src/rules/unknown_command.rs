//! `unknown-command`: a call of a name that nothing in the file, the bundled
//! signatures or the visible files of the workspace defines, a math function
//! of an expression included. A name that is all but a Tcl command's is
//! reported from `standard` on; any other is a warning in `strict`, but for a
//! misspelled proc of the project, which is `misspelled-proc`'s.
//!
//! The rule goes quiet from the first command that may define commands it
//! can't see, in a file that handles unknown commands, and in one that sees a
//! file which makes the command set unknowable (`context/commands.rs`). Two
//! mistakes show after such a command too: the `else` or `elseif` of an `if`
//! that ended on a line above, an error, and a misspelled Tcl command, which is
//! only a warning there.

use std::collections::{HashMap, HashSet};

use plume_analysis::{
    Command, CommandId, FileModel, Target, ensembles_own, is_shadowed, qualify, tail,
};
use plume_signatures::math_arity;
use plume_syntax::{Dialect, SyntaxKind, SyntaxNode, TextRange};

use super::expr_nodes::{expr_nodes, function_name};
use super::misspelled_proc;
use super::near_miss::{Slip, ends_alike, slip};
use crate::Severity;
use crate::context::{Claim, Ctx, Doubt};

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

/// A command or math function that is called and that nothing plume sees
/// defines.
pub(crate) struct Unknown {
    /// The name in the call.
    pub(super) range: TextRange,
    pub(super) name: String,
    pub(super) what: What,
    /// Why it isn't reported.
    pub(super) doubt: Option<Doubt>,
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
    for unknown in &*cx.unknown_names() {
        let (range, name) = (unknown.range, &unknown.name);
        let (severity, message) = match &unknown.what {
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
                if !sure {
                    match unknown.doubt {
                        Some(doubt) => cx.quiet_likely_error(RULE, range, || message, doubt),
                        None => cx.report_likely_error(RULE, range, message),
                    }
                    continue;
                }
                (Severity::Error, message)
            }
            What::Proc(_) => continue,
            What::Other => (Severity::Warning, format!("unknown command \"{name}\"")),
        };
        match unknown.doubt {
            Some(doubt) => cx.quiet(RULE, severity, range, || message, doubt),
            None => cx.report_with_severity(RULE, severity, range, message, None),
        }
    }
}

/// The unknown names of the file, for [`Ctx::unknown_names`]. One that isn't
/// reported is among them only if the reasons are asked for.
pub(crate) fn unknown_names(cx: &Ctx) -> Vec<Unknown> {
    let model = cx.model;
    let facts = Facts::new(cx);
    let mut strays = HashSet::new();
    let mut found = Found {
        names: Vec::new(),
        explains: cx.explains(),
    };
    for (id, command) in model.commands.iter().enumerate() {
        if command.target == Target::Signature {
            unknown_functions(cx, id, &mut found);
        }
        if command.dialect != Dialect::Tcl || command.target != Target::Unknown {
            continue;
        }
        let (Some(name), Some(word)) = (&command.name, command.words.first()) else {
            continue;
        };
        if facts.is_known(cx, command, name) || cx.workspace_knows(command, name) {
            continue;
        }
        let range = word.text_range();
        // No code plume can't see is likely to define an `else`.
        if is_stray(model, command, name, &strays) {
            strays.insert(id);
            let doubt = cx.sure(&Claim::StrayElse(id)).err();
            found.add(range, name, What::Stray, doubt);
            continue;
        }
        let doubt = cx.sure(&Claim::UnknownCommand(id)).err();
        // Most names that plume can't be sure of are a tool's, and there more
        // than once: only the others are compared with those it knows.
        let compared = doubt.is_none() || cx.names().once(tail(name));
        if compared && !cx.asks_for_command(tail(name)) {
            // Nor is it likely to define one that is all but a Tcl command, or
            // a proc of the project.
            if let Some(meant) = misspelled(cx, id, name) {
                let what = What::Builtin {
                    meant: meant.to_owned(),
                    sure: doubt.is_none(),
                };
                let doubt = doubt.and_then(|_| cx.sure(&Claim::MisspelledCommand(id)).err());
                found.add(range, name, what, doubt);
                continue;
            }
            // A proc may wrap the command that it is named after.
            if let Some(meant) = facts
                .misspelled_proc(cx, command, name)
                .filter(|meant| !facts.in_proc(cx, command, meant))
            {
                let unsure = cx.sure(&Claim::MisspelledCommand(id)).err();
                found.add(range, name, What::Proc(meant), unsure);
                if unsure.is_none() || doubt.is_some() {
                    continue;
                }
            }
        }
        found.add(range, name, What::Other, doubt);
    }
    found.names
}

/// Collects the [`Unknown`] names.
struct Found {
    names: Vec<Unknown>,
    explains: bool,
}

impl Found {
    fn add(&mut self, range: TextRange, name: &str, what: What, doubt: Option<Doubt>) {
        if doubt.is_none() || self.explains {
            self.names.push(Unknown {
                range,
                name: name.to_owned(),
                what,
                doubt,
            });
        }
    }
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

/// Adds the math functions the expressions of command `id` call that Tcl
/// doesn't have and nothing visible defines.
fn unknown_functions(cx: &Ctx, id: CommandId, found: &mut Found) {
    let command = &cx.model.commands[id];
    for call in expr_nodes(command) {
        if call.kind() != SyntaxKind::FUNC_CALL {
            continue;
        }
        let Some(name) = function_name(&call) else {
            continue;
        };
        let text = name.text();
        if math_arity(text).is_none()
            && cx.registry.get(&format!("tcl::mathfunc::{text}")).is_none()
            && !cx.defines_function(command, text)
        {
            let doubt = cx.sure(&Claim::UnknownFunction(id, text)).err();
            found.add(name.text_range(), text, What::Function, doubt);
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

/// What the file defines.
struct Facts<'m> {
    /// The qualified names of the file's procs, without a leading `::`.
    procs: HashSet<&'m str>,
    /// The `proc` commands that define them, by the tail of the name.
    proc_tails: HashMap<&'m str, Vec<CommandId>>,
}

impl<'m> Facts<'m> {
    fn new(cx: &Ctx<'m>) -> Facts<'m> {
        let mut facts = Facts {
            procs: HashSet::new(),
            proc_tails: HashMap::new(),
        };
        for proc in &cx.model.procs {
            if let Some(q) = proc.qualified.as_deref() {
                facts.procs.insert(strip_colons(q));
                facts
                    .proc_tails
                    .entry(tail(q))
                    .or_default()
                    .push(proc.command);
            }
        }
        facts
    }

    /// The proc that `name`, called by `command`, misspells, if the rule for
    /// those is on: without it, such a name is any unknown command. One that the
    /// call would run comes first, then any of the project, which plume may not
    /// see the file load.
    fn misspelled_proc(&self, cx: &Ctx, command: &Command, name: &str) -> Option<String> {
        if !cx.options.rules.contains(misspelled_proc::RULE) {
            return None;
        }
        let is_tail = |last: &str| self.proc_tails.contains_key(last) || cx.may_be_proc_tail(last);
        let near = misspelled_proc::meant(cx, name, is_tail);
        let seen = near.iter().find(|meant| self.is_proc(cx, command, meant));
        seen.or_else(|| near.iter().find(|meant| cx.is_unseen_proc(meant, name)))
            .cloned()
    }

    /// Whether `command` is in the body of a proc called `name`, whatever its
    /// namespace.
    fn in_proc(&self, cx: &Ctx, command: &Command, name: &str) -> bool {
        let at = command.node.text_range().start();
        let mut procs = self.proc_tails.get(tail(name)).into_iter().flatten();
        procs.any(|&p| cx.model.commands[p].node.text_range().contains(at))
    }

    /// Whether a call of `name` in the place of `command` would run a proc of
    /// the file or of one it sees.
    fn is_proc(&self, cx: &Ctx, command: &Command, name: &str) -> bool {
        (self.proc_tails.contains_key(tail(name)) && self.is_known(cx, command, name))
            || cx.is_proc_elsewhere(command, name)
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
        if cx.created_commands().contains(tail(name)) {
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
            self.proc_tails.contains_key(tail(written))
        } else {
            let local = qualify(&command.namespace, name);
            self.procs.contains(written) || self.procs.contains(strip_colons(&local))
        }
    }
}

fn strip_colons(name: &str) -> &str {
    name.strip_prefix("::").unwrap_or(name)
}

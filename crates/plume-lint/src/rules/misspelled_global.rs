//! The reads `$::name` whose name is a slip of the keyboard away from a
//! global that the file sets (`unknown-variable`'s warnings). A qualified name
//! makes no event of a scope, so [`misspelled_variable`] doesn't see it.
//!
//! [`misspelled_variable`]: super::misspelled_variable

use std::collections::HashMap;

use plume_analysis::{CommandId, VarShape};
use plume_signatures::{ArgType, Role, VarAccess};
use plume_syntax::{SyntaxKind, SyntaxNode, TextRange, TextSize};

use super::flow::Flow;
use super::misspelled_variable::{array, sets};
use super::near_miss::{MAX_NAME, is_name_char, misspelled_name, near_names};
use crate::context::Ctx;

/// A place where the file sets a global under a name written out.
struct Set {
    at: TextSize,
    command: CommandId,
    /// Whether it is an array; `None` when both fit.
    array: Option<bool>,
}

/// The misspelled reads: where each is, its name without the `::`, and the
/// global it means.
pub(super) fn misspelled(cx: &Ctx) -> Vec<(TextRange, String, String)> {
    if !cx.text.contains("$::") && !cx.text.contains("${::") {
        return Vec::new();
    }
    let flow = Flow { model: cx.model };
    let mut globals = None;
    let mut out = Vec::new();
    for read in cx.root.descendants() {
        if read.kind() != SyntaxKind::VAR_SUBST {
            continue;
        }
        let Some((name, element)) = global_name(&read) else {
            continue;
        };
        if name.len() > MAX_NAME
            || !cx.names().once(&name)
            || cx.context.global_named_elsewhere(&name)
        {
            continue;
        }
        let Some(id) = read
            .ancestors()
            .find(|n| n.kind() == SyntaxKind::COMMAND)
            .and_then(|command| cx.model.command_at(&command))
        else {
            continue;
        };
        let command = &cx.model.commands[id];
        if command.placement.foreign || cx.is_data(command) || flow.caught_command(id) {
            continue;
        }
        let start = read.text_range().start();
        let globals = globals.get_or_insert_with(|| set_globals(cx));
        let set_before = |sets: &Vec<Set>| {
            sets.iter().any(|set| {
                set.array.is_none_or(|array| array == element)
                    // A body may be called at any time.
                    && (set.at < start || cx.model.is_proc_like(command.scope))
                    // `set lib_file $::libfile` gives another's global a name.
                    && (!command.chain.contains(&set.command)
                        || flow.runs_script_at(set.command, start))
            })
        };
        let meant = near_names(&name).into_iter().find(|meant| {
            globals.get(meant).is_some_and(set_before)
                && misspelled_name(&name, meant)
                    .is_some_and(|part| cx.names().only_mention(&name, part))
        });
        if let Some(meant) = meant {
            out.push((read.text_range(), name, meant));
        }
    }
    out
}

/// The name that `$::name` or `${::name}` reads, without the `::`, and
/// whether it reads an element of an array.
fn global_name(read: &SyntaxNode) -> Option<(String, bool)> {
    let text = read.text().to_string();
    let text = text.strip_prefix('$')?;
    let (name, element) = match text.strip_prefix('{') {
        Some(braced) => (braced.strip_suffix('}')?, false),
        None => match text.split_once('(') {
            Some((name, _)) => (name, true),
            None => (text, false),
        },
    };
    let name = name.strip_prefix("::")?;
    (!name.is_empty() && name.chars().all(is_name_char)).then(|| (name.to_owned(), element))
}

/// Where the file sets each global: `set x` in global code, `set ::x`
/// anywhere.
fn set_globals(cx: &Ctx) -> HashMap<String, Vec<Set>> {
    let mut globals: HashMap<String, Vec<Set>> = HashMap::new();
    // Global code of a file sourced in a proc sets the proc's variables.
    if !cx.context.sourced_in_proc {
        for event in &cx.model.events {
            if event.scope == 0 && sets(cx, event) {
                globals.entry(event.name.clone()).or_default().push(Set {
                    at: event.range.start(),
                    command: event.command,
                    array: (event.shape != VarShape::Neutral).then(|| array(event.shape)),
                });
            }
        }
    }
    for (id, command) in cx.model.commands.iter().enumerate() {
        let Some(binding) = command
            .binding
            .as_ref()
            .filter(|_| !command.placement.foreign)
        else {
            continue;
        };
        for (at, role) in binding.roles.iter().enumerate() {
            let (Role::Arg(ArgType::Var(var)) | Role::OptionValue(ArgType::Var(var))) = role else {
                continue;
            };
            if !matches!(var.access, VarAccess::Write | VarAccess::ReadWrite) {
                continue;
            }
            let Some(name) = command.shapes[at]
                .value()
                .and_then(|name| name.strip_prefix("::"))
            else {
                continue;
            };
            let (name, element) = match name.split_once('(') {
                Some((name, _)) => (name, Some(true)),
                None if command.path.first().is_some_and(|c| c == "array") => (name, Some(true)),
                None => (name, Some(false)),
            };
            globals.entry(name.to_owned()).or_default().push(Set {
                at: command.words[at].text_range().start(),
                command: id,
                array: element,
            });
        }
    }
    globals
}

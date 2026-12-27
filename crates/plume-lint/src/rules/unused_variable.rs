//! `unused-variable`: a proc, method or lambda body assigns a variable it
//! never reads.

use std::collections::HashSet;

use plume_analysis::{
    Command, FileModel, ScopeId, Target, VarEventKind, is_identifier, var_name_parts,
};
use plume_signatures::{ArgType, Role};
use plume_syntax::{SyntaxKind, SyntaxNode, WordShape};

use super::var_names::{classes_by_name, declared, scope_names};
use crate::context::Ctx;

const RULE: &str = "unused-variable";

pub(crate) fn run(cx: &mut Ctx) {
    let model = cx.model;
    let classes = classes_by_name(model);
    // The bodies that call a command plume can't name.
    let possible = model.possible_commands.iter().filter(|c| {
        let name = c.shapes.first();
        name.is_some_and(|s| s.value().is_none())
    });
    let computed_calls: HashSet<_> = model
        .commands
        .iter()
        .filter(|c| c.target == Target::Dynamic)
        .chain(possible.filter_map(|c| model.commands.get(c.holder)))
        .map(|c| c.scope)
        .collect();
    for names in scope_names(model) {
        let s = names.scope;
        if !model.is_proc_like(s) || cx.dynamic_reads(s) {
            continue;
        }
        let declared = declared(cx, &classes, s);
        let results = result_variables(model, s);
        for (name, events) in &names.names {
            // A class variable outlives the method.
            if name.starts_with('_') || !is_identifier(name) || declared.may_declare(name) {
                continue;
            }
            // The command may be a proc that reads it with `upvar`.
            if computed_calls.contains(&s)
                && (model.linked_from_callers.contains(*name)
                    || cx.context.linked_from_callers(name))
            {
                continue;
            }
            if results.contains(*name) {
                continue;
            }
            let only_assigned = events
                .iter()
                .all(|e| e.kind == VarEventKind::Write { assignment: true });
            let Some(first) = events.first().filter(|_| only_assigned) else {
                continue;
            };
            cx.report(
                RULE,
                first.range,
                format!("variable \"{name}\" is set but never read"),
                None,
            );
        }
    }
}

/// The variables whose new value the body of scope `s` returns: those its last
/// command writes, or the last command of a branch of it, when it is an `if`, a
/// `switch` or a `try`.
fn result_variables(model: &FileModel, s: ScopeId) -> HashSet<String> {
    let mut results = HashSet::new();
    let mut bodies: Vec<SyntaxNode> = model
        .scopes
        .get(s)
        .map(|s| s.body.clone())
        .into_iter()
        .collect();
    while let Some(body) = bodies.pop() {
        let commands = body.children();
        let last = commands.filter(|n| n.kind() == SyntaxKind::COMMAND).last();
        let Some(command) = last.and_then(|n| model.command_at(&n)) else {
            continue;
        };
        let command = &model.commands[command];
        if command.target != Target::Signature {
            continue;
        }
        let path: Vec<&str> = command.path.iter().map(String::as_str).collect();
        // The word that names the variable whose new value it returns.
        let variable = match path.as_slice() {
            ["set" | "append" | "lappend" | "incr" | "lset"] => 1,
            ["dict", "set" | "unset" | "append" | "lappend" | "incr"] => 2,
            ["if" | "switch" | "try"] => {
                bodies.extend(branches(command));
                continue;
            }
            _ => continue,
        };
        let name = command.shapes.get(variable).and_then(WordShape::value);
        results.extend(name.and_then(var_name_parts).map(|(name, _)| name));
    }
    results
}

/// The scripts of an `if`, `switch` or `try` that may give its result: all but
/// the `finally` script.
fn branches(command: &Command) -> Vec<SyntaxNode> {
    let Some(binding) = &command.binding else {
        return Vec::new();
    };
    let script = |word: &SyntaxNode| word.children().find(|n| n.kind() == SyntaxKind::SCRIPT);
    let mut scripts = Vec::new();
    for (i, (word, role)) in command.words.iter().zip(&binding.roles).enumerate() {
        match role {
            Role::Arg(ArgType::Script(_)) => {
                let before = i.checked_sub(1).and_then(|i| command.shapes.get(i));
                let finally = before.and_then(WordShape::value) == Some("finally");
                if !(finally && command.path == ["try"]) {
                    scripts.extend(script(word));
                }
            }
            Role::Arg(ArgType::SwitchArms) => {
                let arms = word.children().find(|n| n.kind() == SyntaxKind::ARM_LIST);
                let words = arms.into_iter().flat_map(|arms| arms.children());
                scripts.extend(words.filter_map(|word| script(&word)));
            }
            _ => {}
        }
    }
    scripts
}

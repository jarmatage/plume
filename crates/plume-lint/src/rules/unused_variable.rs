//! `unused-variable`: a proc, method or lambda body assigns a variable it
//! never reads.

use std::collections::HashSet;

use plume_analysis::{
    Command, FileModel, ScopeId, Target, VarEventKind, is_identifier, var_name_parts,
};
use plume_signatures::{ArgType, Role};
use plume_syntax::{SyntaxKind, SyntaxNode, WordShape};

use crate::context::{Claim, Ctx, may_use};

const RULE: &str = "unused-variable";

pub(crate) fn run(cx: &mut Ctx) {
    let model = cx.model;
    for names in &*cx.scopes() {
        let s = names.scope;
        if !model.is_proc_like(s) {
            continue;
        }
        let declared = cx.declared(s);
        let mut results = None;
        for (name, variable) in &names.names {
            // A class variable outlives the method.
            if name.starts_with('_') || !is_identifier(name) || declared.declares(name) {
                continue;
            }
            let mut uses = variable.events.iter().filter(|e| !may_use(e)).peekable();
            let Some(first) = uses.peek().copied() else {
                continue;
            };
            let claim = Claim::UnusedVariable(s, name);
            if uses.all(|e| e.kind == VarEventKind::Write { assignment: true })
                && cx.worth_finding(&claim)
                && !results
                    .get_or_insert_with(|| result_variables(model, s))
                    .contains(*name)
            {
                let message = || format!("variable \"{name}\" is set but never read");
                cx.report_if_sure(&claim, RULE, first.range, message, None);
            }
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

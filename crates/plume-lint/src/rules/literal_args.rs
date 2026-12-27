//! What `command-args` says of the words themselves: a literal that Tcl
//! always rejects where it is (`incr n abc`, `string is integr $x`), and a
//! math function of an expression with too few or too many arguments.

use plume_analysis::{Command, CommandId, Target};
use plume_signatures::{ArgType, LiteralError, Role, literal_errors, math_arity};
use plume_syntax::{SyntaxKind, SyntaxNode, TextRange};

use super::expr_nodes::{Functions, expr_nodes, function_name};
use super::flow::Flow;
use super::{missing_dollar, suspicious_switch};
use crate::context::Ctx;

const RULE: &str = "command-args";

pub(super) fn run(cx: &mut Ctx) {
    let model = cx.model;
    let mut found: Vec<(TextRange, String)> = Vec::new();
    let mut functions = Functions::default();
    for (id, command) in model.commands.iter().enumerate() {
        if command.target != Target::Signature {
            continue;
        }
        let words = bad_literals(cx, command);
        let calls = bad_function_calls(cx, command, &mut functions);
        if (words.is_empty() && calls.is_empty()) || !judged(cx, id) {
            continue;
        }
        found.extend(words);
        found.extend(calls);
    }
    if found.is_empty() {
        return;
    }
    let elsewhere = missing_dollar::reported(cx);
    for (range, message) in found {
        if !elsewhere.contains(&range) {
            cx.report(RULE, range, message, None);
        }
    }
}

/// Whether an error in a word of command `id` is one of the script: the
/// command is the bundled one, it is code, and nothing catches its errors,
/// which a script may be after.
pub(super) fn judged(cx: &Ctx, id: CommandId) -> bool {
    let command = &cx.model.commands[id];
    let reconfigured = command.name.as_ref().is_some_and(|name| {
        let name = name.trim_start_matches("::");
        cx.model.reconfigured.contains(name) || cx.context.reconfigured(name)
    });
    !reconfigured
        && !cx.replaced_signature(command)
        && !cx.is_data(command)
        && !Flow { model: cx.model }.caught_command(id)
}

/// The literal words of `command` that Tcl rejects.
fn bad_literals(cx: &Ctx, command: &Command) -> Vec<(TextRange, String)> {
    let Some(binding) = &command.binding else {
        return Vec::new();
    };
    literal_errors(&command.shapes, binding)
        .into_iter()
        .filter_map(|LiteralError { word, message }| {
            let node = command.words.get(word)?;
            let range = if binding.roles[word] == Role::Arg(ArgType::SwitchArms) {
                suspicious_switch::extra_pattern(cx, node)?
            } else {
                node.text_range()
            };
            Some((range, message))
        })
        .collect()
}

/// The calls of bundled math functions in the expressions of `command` whose
/// argument count is wrong, unless a script may have replaced the function.
fn bad_function_calls(
    cx: &Ctx,
    command: &Command,
    functions: &mut Functions,
) -> Vec<(TextRange, String)> {
    let mut out = Vec::new();
    for call in expr_nodes(command) {
        if call.kind() != SyntaxKind::FUNC_CALL {
            continue;
        }
        let Some(name) = function_name(&call) else {
            continue;
        };
        let Some((min, max)) = math_arity(name.text()) else {
            continue;
        };
        let Some(given) = arguments(&call) else {
            continue;
        };
        let how = if given < min {
            "not enough"
        } else if max.is_some_and(|max| given > max) {
            "too many"
        } else {
            continue;
        };
        if !functions.may_define(cx, command, name.text()) {
            out.push((
                name.text_range(),
                format!("{how} arguments for math function \"{}\"", name.text()),
            ));
        }
    }
    out
}

/// How many arguments a `FUNC_CALL` gives; `None` for an unfinished one.
fn arguments(call: &SyntaxNode) -> Option<usize> {
    if call.last_token()?.kind() != SyntaxKind::R_PAREN {
        return None;
    }
    let mut commas = 0;
    let mut empty = true;
    for element in call.children_with_tokens().skip(1) {
        match element.kind() {
            SyntaxKind::COMMA => commas += 1,
            SyntaxKind::L_PAREN
            | SyntaxKind::R_PAREN
            | SyntaxKind::WHITESPACE
            | SyntaxKind::NEWLINE
            | SyntaxKind::CONTINUATION => {}
            _ => empty = false,
        }
    }
    Some(if empty { 0 } else { commas + 1 })
}

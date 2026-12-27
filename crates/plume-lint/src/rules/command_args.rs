//! `command-args`: a call of a known command, a proc of the file or a
//! proc of the workspace, or a method or constructor of a class of the
//! workspace, whose arguments can't be right. What the literal words
//! themselves get wrong is `literal_args`'s.

use plume_analysis::{Command, Ctor, Param, Resolved, Target, same_params, usage_text};
use plume_signatures::{BindErrorKind, BindStatus};

use super::literal_args;
use super::methods::{self, Call};
use super::misplaced_comment::comment_word;
use crate::context::Ctx;

const RULE: &str = "command-args";

pub(crate) fn run(cx: &mut Ctx) {
    let model = cx.model;
    for command in &model.commands {
        match command.target {
            // A visible proc of another file may replace it.
            Target::Signature if cx.replaced_signature(command) => {}
            Target::Signature => signature_call(cx, command),
            Target::Proc(id) => {
                // Every visible definition must agree, the file's own
                // included, and the one Tcl runs must be the
                // file's.
                if !matches!(
                    &*cx.workspace_proc(command),
                    Resolved::Nothing | Resolved::Proc { in_file: true, .. }
                ) {
                    continue;
                }
                let Some(params) = model.procs.get(id).and_then(|p| p.params.as_deref()) else {
                    continue;
                };
                proc_call(cx, command, params);
            }
            // A proc of another visible file, unless the call runs in
            // another interpreter or is data.
            Target::Unknown => {
                if let Resolved::Proc {
                    params: Some(params),
                    ..
                } = &*cx.workspace_proc(command)
                    && !command.placement.foreign
                    && !accepts(command, 1, params)
                    && !cx.is_data(command)
                {
                    proc_call(cx, command, params);
                }
            }
            Target::Dynamic => {}
        }
        if let Some(call) = methods::call(cx, command) {
            method_call(cx, command, &call);
        }
    }
    literal_args::run(cx);
}

/// A method call whose method every class that has it gives one params
/// list, or a constructor call with known params. A call
/// from outside the object of a method no class exports fails as `unknown
/// method` whatever its arguments, which `unknown-method` reports.
fn method_call(cx: &mut Ctx, command: &Command, call: &Call) {
    match call {
        Call::Method {
            classes,
            receiver,
            method,
            external,
            ..
        } => {
            let found: Vec<_> = classes
                .iter()
                .filter_map(|c| c.methods.get(method))
                .collect();
            if *external && !found.iter().any(|m| m.exported) {
                return;
            }
            let Some(params) = found.first().and_then(|m| m.params.as_deref()) else {
                return;
            };
            let agreed = found.iter().all(|m| {
                m.agreed
                    && m.params
                        .as_deref()
                        .is_some_and(|other| same_params(params, other))
            });
            if agreed {
                arity_call(cx, command, 2, &format!("{receiver} {method}"), params);
            }
        }
        Call::Construct {
            class,
            prefix,
            words,
        } => {
            if let Ctor::Params(Some(params)) = &class.constructor {
                arity_call(cx, command, *words, prefix, params);
            }
        }
    }
}

/// A bundled command whose binding found an error, unless the error is
/// `misplaced-comment`'s.
fn signature_call(cx: &mut Ctx, command: &Command) {
    let Some(binding) = &command.binding else {
        return;
    };
    let BindStatus::Error(error) = &binding.status else {
        return;
    };
    if comment_word(command).is_some() {
        return;
    }
    // A script may have given the ensemble the subcommand.
    if matches!(
        error.kind,
        BindErrorKind::UnknownSubcommand | BindErrorKind::AmbiguousSubcommand
    ) && error.word == Some(1)
        && let Some(name) = &command.name
    {
        let name = name.trim_start_matches("::");
        if cx.model.reconfigured.contains(name) || cx.context.reconfigured(name) {
            return;
        }
    }
    let Some(message) = cx
        .registry
        .error_message(command.dialect, &command.shapes, binding)
    else {
        return;
    };
    let Some(word) = command.words.get(error.word.unwrap_or(0)) else {
        return;
    };
    cx.report(RULE, word.text_range(), message, None);
}

/// A call of a proc defined in the file with too few or too many arguments.
fn proc_call(cx: &mut Ctx, command: &Command, params: &[Param]) {
    if let Some(name) = &command.name {
        arity_call(cx, command, 1, name, params);
    }
}

/// A call whose arguments after its first `skip` words are too few or too
/// many for `params`, reported with Tcl's usage: `prefix`, then the params.
fn arity_call(cx: &mut Ctx, command: &Command, skip: usize, prefix: &str, params: &[Param]) {
    let Some(word) = command.words.first() else {
        return;
    };
    if accepts(command, skip, params) {
        return;
    }
    let (usage, _) = usage_text(prefix, params);
    cx.report(
        RULE,
        word.text_range(),
        format!("wrong # args: should be \"{usage}\""),
        None,
    );
}

/// Whether `params` take the arguments after the first `skip` words, or may:
/// `{*}` gives any number of them.
fn accepts(command: &Command, skip: usize, params: &[Param]) -> bool {
    if command.shapes.iter().skip(1).any(|s| s.expanded) || command.words.len() < skip {
        return true;
    }
    let given = command.words.len() - skip;
    let (min, max) = arity(params);
    given >= min && max.is_none_or(|max| given <= max)
}

/// Whether `params[i]` is the final `args`, which takes the rest.
fn is_rest(params: &[Param], i: usize) -> bool {
    i + 1 == params.len() && params[i].name == "args"
}

/// The fewest and the most arguments `params` accept (`None`: no limit), as
/// Tcl enforces it: a default only makes its parameter optional when no
/// required parameter follows.
fn arity(params: &[Param]) -> (usize, Option<usize>) {
    let min = params
        .iter()
        .enumerate()
        .rev()
        .find(|(i, p)| p.default.is_none() && !is_rest(params, *i))
        .map_or(0, |(i, _)| i + 1);
    let max = (!params
        .last()
        .is_some_and(|_| is_rest(params, params.len() - 1)))
    .then_some(params.len());
    (min, max)
}

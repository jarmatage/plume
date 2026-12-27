//! `unknown-variable`: a proc, method or lambda body reads a variable that
//! nothing in it sets, links or declares; and, in a file the workspace
//! reaches, global or namespace code reads a variable that no visible file
//! defines. In any other file, global or namespace code, and a body in which
//! plume can't see every variable, reads a name that is all but one of its own:
//! a warning, from `standard` on.

use std::collections::HashMap;

use plume_analysis::{Guard, ScopeId, ScopeKind, Target, VarEvent, VarEventKind};
use plume_syntax::TextSize;

use super::flow::Flow;
use super::misspelled_global;
use super::misspelled_variable::{Near, meant};
use super::var_names::{Declared, ScopeNames, classes_by_name, declared, has_definer, scope_names};
use crate::context::Ctx;
use crate::{Severity, TCL_GLOBALS};

const RULE: &str = "unknown-variable";

/// The global variables Tk sets, which a script run by `wish` reads
/// without a `package require Tk`.
const TK_GLOBALS: &[&str] = &[
    "tk_library",
    "tk_patchLevel",
    "tk_strictMotif",
    "tk_version",
];

pub(crate) fn run(cx: &mut Ctx) {
    let model = cx.model;
    let classes = classes_by_name(model);
    let flow = Flow { model };
    let unknown_calls = first_unknown_calls(cx);
    for names in scope_names(model) {
        let s = names.scope;
        // Global and namespace code may read what other files set: it is
        // checked only against what the workspace shows.
        // Unknown params and methods of classes plume can't read are
        // dynamic.
        if !model.is_proc_like(s) {
            global_scope(cx, &flow, &names);
            continue;
        }
        let declared = declared(cx, &classes, s);
        if cx.dynamic_writes(s) {
            unseen_writes(cx, &flow, &names, &declared);
            continue;
        }
        let unknown_call = unknown_calls.get(&s);
        let mut near = None;
        for (name, events) in &names.names {
            if has_definer(&names, &declared, name) {
                if !declared.may_declare(name) {
                    after_unset(cx, &flow, name, events);
                }
                continue;
            }
            for event in events {
                if event.kind != VarEventKind::Read || tested(cx, event) {
                    continue;
                }
                // A test of a variable that nothing in the body sets shows that
                // a command before it does, and it may set others.
                let unseen = |name: &String| {
                    !has_definer(&names, &declared, name)
                        && !provided(cx, name)
                        && !name.contains("::")
                };
                let set_together = guards(cx, event).any(|g| {
                    unknown_call.is_some_and(|&at| at < g.range.start())
                        && g.tested.iter().flatten().any(unseen)
                });
                if set_together {
                    misspelled(cx, &flow, &names, &mut near, event);
                } else {
                    report(cx, event, name);
                }
            }
        }
    }
    for (range, name, meant) in misspelled_global::misspelled(cx) {
        if !provided(cx, &name) {
            cx.report_with_severity(
                RULE,
                Severity::Warning,
                range,
                format!("can't read \"::{name}\": no such variable; did you mean \"::{meant}\"?"),
                None,
            );
        }
    }
}

/// Reports the reads of the local variable `name`, whose events are `events`,
/// that come after an `unset` of it on every path: nothing after the `unset`
/// may set it, wherever a loop goes.
fn after_unset(cx: &mut Ctx, flow: &Flow, name: &str, events: &[&VarEvent]) {
    let Some(unset) = events
        .iter()
        // `array unset a x*` and `unset a(x)` leave the rest.
        .find(|e| {
            e.kind == VarEventKind::Unset
                && !cx.text[e.range].contains('(')
                && cx.model.commands[e.command].path == ["unset"]
        })
    else {
        return;
    };
    let after = unset.range.start();
    // The variable of another scope may be set there, and a trace or a command
    // that is given the name may set this one.
    let may_be_set = events.iter().any(|e| match e.kind {
        VarEventKind::Link | VarEventKind::Mention => true,
        VarEventKind::Read | VarEventKind::Exists | VarEventKind::Unset => false,
        VarEventKind::Write { .. } | VarEventKind::Param | VarEventKind::PossibleWrite => {
            e.range.start() > after
        }
    });
    if may_be_set || flow.caught(unset) {
        return;
    }
    for event in events {
        if event.kind == VarEventKind::Read
            && !event.guessed
            && event.range.start() > after
            && !flow.caught(event)
            && !guarded(cx, event)
            && flow.runs_before(unset, event)
        {
            cx.report(
                RULE,
                event.range,
                format!("can't read \"{name}\": no such variable; it is unset above"),
                None,
            );
        }
    }
}

/// Where each scope that asks `info exists` first calls a command that plume
/// knows nothing about.
fn first_unknown_calls(cx: &Ctx) -> HashMap<ScopeId, TextSize> {
    let mut first = HashMap::new();
    for command in &cx.model.commands {
        let unknown = match command.target {
            Target::Dynamic => true,
            Target::Unknown => command
                .name
                .as_deref()
                .is_none_or(|name| !cx.workspace_knows(command, name)),
            Target::Signature | Target::Proc(_) => false,
        };
        if !cx.model.scopes[command.scope].guarded.is_empty() && unknown {
            let start = command.node.text_range().start();
            let at = first.entry(command.scope).or_insert(start);
            *at = start.min(*at);
        }
    }
    first
}

/// A proc-like scope where variables may be created that plume can't see: a
/// read of a variable that nothing in it defines is a warning when the name is
/// one the scope has, [misspelled](meant).
fn unseen_writes(cx: &mut Ctx, flow: &Flow, names: &ScopeNames, declared: &Declared) {
    let mut near = None;
    for (name, events) in &names.names {
        if has_definer(names, declared, name) || provided(cx, name) {
            continue;
        }
        for event in events {
            misspelled(cx, flow, names, &mut near, event);
        }
    }
}

/// The global (scope 0) or namespace scope of `names`: a read of a variable that the scope doesn't define, and that Tcl or the settings
/// don't provide. It is an error when no visible file defines the variable,
/// which takes a file whose global facts the workspace knows
/// ([`FileContext::global_defined`]), and else a warning when the name is
/// one the file sets, [misspelled](meant).
/// The error leaves out every read in a command that asks `info exists`: a
/// tool may set several variables together.
///
/// [`FileContext::global_defined`]: plume_analysis::FileContext::global_defined
fn global_scope(cx: &mut Ctx, flow: &Flow, names: &ScopeNames) {
    let model = cx.model;
    let s = names.scope;
    let namespace = match &model.scopes[s].kind {
        ScopeKind::Global if s == 0 => "::",
        ScopeKind::Namespace(ns) if !ns.is_empty() => ns.as_str(),
        _ => return,
    };
    let dynamic = cx.dynamic_writes(s);
    let mut near = None;
    for (name, events) in &names.names {
        if has_definer(names, &Declared::Nothing, name) || provided(cx, name) {
            continue;
        }
        let unknown = !dynamic && !defined(cx, namespace, name);
        for event in events {
            if unknown && may_fail(cx, flow, event) && !guarded(cx, event) {
                report(cx, event, name);
            } else {
                misspelled(cx, flow, names, &mut near, event);
            }
        }
    }
}

/// Whether `event` is a read in this interpreter whose error nothing catches:
/// a child interpreter's variables are its own, and a read whose error is
/// caught is a probe.
fn may_fail(cx: &Ctx, flow: &Flow, event: &VarEvent) -> bool {
    let command = cx.model.commands.get(event.command);
    event.kind == VarEventKind::Read
        && !command.is_some_and(|c| c.placement.foreign)
        && !flow.caught(event)
}

/// Warns of `event` when it reads a variable of the scope of `names` under a
/// [misspelled](meant) name that nothing asks for.
fn misspelled<'n>(
    cx: &mut Ctx,
    flow: &Flow,
    names: &ScopeNames<'n>,
    near: &mut Option<Near<'n>>,
    event: &VarEvent,
) {
    if !may_fail(cx, flow, event) || tested(cx, event) {
        return;
    }
    let Some(meant) = meant(cx, names, near, event) else {
        return;
    };
    let name = &event.name;
    cx.report_with_severity(
        RULE,
        Severity::Warning,
        event.range,
        format!("can't read \"{name}\": no such variable; did you mean \"{meant}\"?"),
        None,
    );
}

/// Whether `name` is a variable that Tcl or Tk provides, or a
/// `known-globals` one.
fn provided(cx: &Ctx, name: &str) -> bool {
    let plain = name.strip_prefix("::").unwrap_or(name);
    TCL_GLOBALS.contains(&plain)
        || TK_GLOBALS.contains(&plain)
        || cx
            .options
            .known_globals
            .iter()
            .any(|g| g.trim_start_matches("::") == plain)
}

/// Whether a read of `name` in `namespace` (`::` at global scope) may find
/// a variable that a visible file defines (as `::name`, or as the
/// namespace's own in a namespace, where Tcl 8.6 looks for both), or a
/// variable of another namespace. Always, when the workspace doesn't know the
/// globals.
fn defined(cx: &Ctx, namespace: &str, name: &str) -> bool {
    let (plain, absolute) = match name.strip_prefix("::") {
        Some(rest) => (rest, true),
        None => (name, false),
    };
    if plain.is_empty() || plain.contains("::") {
        return true;
    }
    let context = cx.context;
    if context.global_defined(&format!("::{plain}")) != Some(false) {
        return true;
    }
    !absolute
        && namespace != "::"
        && context.global_defined(&format!("{namespace}::{plain}")) != Some(false)
}

/// Whether `event` is in a command whose expression calls `info exists`.
fn guarded(cx: &Ctx, event: &VarEvent) -> bool {
    guards(cx, event).next().is_some()
}

/// Whether one of those calls may ask for the variable of `event`.
fn tested(cx: &Ctx, event: &VarEvent) -> bool {
    guards(cx, event).any(|g| g.covers(&event.name))
}

/// The commands around `event` whose expression calls `info exists`.
fn guards<'c>(cx: &Ctx<'c>, event: &VarEvent) -> impl Iterator<Item = &'c Guard> {
    let start = event.range.start();
    cx.model.scopes[event.scope]
        .guarded
        .iter()
        .filter(move |g| g.range.start() <= start && start < g.range.end())
}

fn report(cx: &mut Ctx, event: &VarEvent, name: &str) {
    cx.report(
        RULE,
        event.range,
        format!("can't read \"{name}\": no such variable"),
        None,
    );
}

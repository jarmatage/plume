//! `unknown-variable`: a proc, method or lambda body reads a variable that
//! nothing in it sets, links or declares; and, in a file the workspace
//! reaches, global or namespace code reads a variable that no visible file
//! defines. In any other file, global or namespace code, and a body in which
//! plume can't see every variable, reads a name that is all but one of its own:
//! a warning, from `standard` on.

use plume_analysis::{Guard, ScopeKind, VarEvent, VarEventKind};

use super::flow::Flow;
use super::misspelled_variable::{Names, Near, meant};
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
    // The names in the file's text, gathered at their first use.
    let mut text = None;
    for names in scope_names(model) {
        let s = names.scope;
        // Global and namespace code may read what other files set: it is
        // checked only against what the workspace shows.
        // Unknown params and methods of classes plume can't read are
        // dynamic.
        if !model.is_proc_like(s) {
            global_scope(cx, &flow, &names, &mut text);
            continue;
        }
        let declared = declared(cx, &classes, s);
        if cx.dynamic_writes(s) {
            unseen_writes(cx, &flow, &names, &declared, &mut text);
            continue;
        }
        for (name, events) in &names.names {
            if has_definer(&names, &declared, name) {
                continue;
            }
            for event in events {
                if event.kind != VarEventKind::Read || tested(cx, event) {
                    continue;
                }
                report(cx, event, name);
            }
        }
    }
}

/// A proc-like scope where variables may be created that plume can't see: a
/// read of a variable that nothing in it defines is a warning when the name is
/// one the scope has, [misspelled](meant).
fn unseen_writes(
    cx: &mut Ctx,
    flow: &Flow,
    names: &ScopeNames,
    declared: &Declared,
    text: &mut Option<Names>,
) {
    let mut near = None;
    for (name, events) in &names.names {
        if has_definer(names, declared, name) || provided(cx, name) {
            continue;
        }
        for event in events {
            misspelled(cx, flow, names, &mut near, text, event);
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
fn global_scope(cx: &mut Ctx, flow: &Flow, names: &ScopeNames, text: &mut Option<Names>) {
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
                misspelled(cx, flow, names, &mut near, text, event);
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
    text: &mut Option<Names>,
    event: &VarEvent,
) {
    if !may_fail(cx, flow, event) || tested(cx, event) {
        return;
    }
    let Some(meant) = meant(cx, names, near, text, event) else {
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

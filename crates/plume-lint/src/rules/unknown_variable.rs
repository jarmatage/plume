//! `unknown-variable`: a proc, method or lambda body reads a variable that
//! nothing in it sets, links or declares; and, in a file the workspace
//! reaches, global or namespace code reads a variable that no visible file
//! defines. In any other file, global or namespace code, and a body in which
//! plume can't see every variable, reads a name that is all but one of its own:
//! a warning, from `standard` on.

use plume_analysis::{ScopeKind, VarEvent, VarEventKind};

use super::flow::Flow;
use super::misspelled_global;
use super::misspelled_variable::{Near, meant};
use crate::Severity;
use crate::context::{Claim, Ctx, ScopeNames, SetBy};

const RULE: &str = "unknown-variable";

pub(crate) fn run(cx: &mut Ctx) {
    let model = cx.model;
    let flow = Flow { model };
    for names in &*cx.scopes() {
        if model.is_proc_like(names.scope) {
            body(cx, &flow, names);
        } else {
            global_scope(cx, names);
        }
    }
    for (range, name, meant) in misspelled_global::misspelled(cx) {
        if !cx.provided(&name) {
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

/// The scope of a proc, method or lambda.
fn body<'n>(cx: &mut Ctx<'n>, flow: &Flow, names: &ScopeNames<'n>) {
    let declared = cx.declared(names.scope);
    let mut near = None;
    for (name, variable) in &names.names {
        if declared.declares(name) {
            continue;
        }
        if matches!(variable.set_by, SetBy::Something) {
            after_unset(cx, flow, name, &variable.events);
            continue;
        }
        for read in reads(&variable.events) {
            let sure = report(cx, &Claim::UnsetLocal(read), read);
            // A name that the scope may set isn't misspelled.
            if !sure && matches!(variable.set_by, SetBy::Nothing) && !declared.may_declare(name) {
                misspelled(cx, names, &mut near, read);
            }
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
    for read in reads(events).filter(|read| read.range.start() > unset.range.start()) {
        let claim = Claim::UnsetAbove(unset, read);
        if cx.worth_finding(&claim) && flow.runs_before(unset, read) {
            let message = || format!("can't read \"{name}\": no such variable; it is unset above");
            cx.report_if_sure(&claim, RULE, read.range, message, None);
        }
    }
}

/// The global (scope 0) or namespace scope of `names`, whose code may read what
/// other files set: a read of a variable that no visible file defines, and that
/// Tcl or the settings don't provide, is an error where the workspace shows
/// every such file, and else a warning when the name is one the file sets,
/// [misspelled](meant).
fn global_scope<'n>(cx: &mut Ctx<'n>, names: &ScopeNames<'n>) {
    let s = names.scope;
    match &cx.model.scopes[s].kind {
        ScopeKind::Global if s == 0 => {}
        ScopeKind::Namespace(ns) if !ns.is_empty() => {}
        _ => return,
    }
    let mut near = None;
    for (name, variable) in &names.names {
        if matches!(variable.set_by, SetBy::Something)
            || cx.provided(name)
            || cx.global_defined(s, name) == Some(true)
        {
            continue;
        }
        for read in reads(&variable.events) {
            let sure = report(cx, &Claim::UnsetGlobal(read), read);
            if !sure && matches!(variable.set_by, SetBy::Nothing) {
                misspelled(cx, names, &mut near, read);
            }
        }
    }
}

fn reads<'e>(events: &[&'e VarEvent]) -> impl Iterator<Item = &'e VarEvent> {
    let reads = events.iter().filter(|e| e.kind == VarEventKind::Read);
    reads.copied()
}

/// Warns of `read` when it reads a variable of the scope of `names` under a
/// [misspelled](meant) name.
fn misspelled<'n>(
    cx: &mut Ctx<'n>,
    names: &ScopeNames<'n>,
    near: &mut Option<Near<'n>>,
    read: &VarEvent,
) {
    let name = &read.name;
    if cx.provided(name) {
        return;
    }
    let Some(meant) = meant(cx, names, near, read) else {
        return;
    };
    let message = || format!("can't read \"{name}\": no such variable; did you mean \"{meant}\"?");
    match cx.sure(&Claim::MisspelledVariable(read)) {
        Ok(()) => {
            cx.report_with_severity(RULE, Severity::Warning, read.range, message(), None);
        }
        Err(doubt) => cx.quiet(RULE, Severity::Warning, read.range, message, doubt),
    }
}

/// Reports `read` if plume is sure of `claim`, and tells whether it is.
fn report(cx: &mut Ctx, claim: &Claim, read: &VarEvent) -> bool {
    let message = || format!("can't read \"{}\": no such variable", read.name);
    cx.report_if_sure(claim, RULE, read.range, message, None)
}

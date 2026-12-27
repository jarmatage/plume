//! `possibly-unset-variable` (off by default): a proc, method or lambda body
//! reads a variable that it sets somewhere, but not on every path to the
//! read.

use plume_analysis::{VarEvent, VarEventKind};

use super::flow::Flow;
use crate::context::{Claim, Ctx, SetBy};

const RULE: &str = "possibly-unset-variable";

pub(crate) fn run(cx: &mut Ctx) {
    let model = cx.model;
    let flow = Flow { model };
    for names in &*cx.scopes() {
        if !model.is_proc_like(names.scope) {
            continue;
        }
        let declared = cx.declared(names.scope);
        for (name, variable) in &names.names {
            // Without a definer it's `unknown-variable`'s; a class variable
            // is there when the method starts.
            if matches!(variable.set_by, SetBy::Nothing) || declared.declares(name) {
                continue;
            }
            let events = variable.events.iter().copied();
            let definers: Vec<&VarEvent> = events.clone().filter(|e| defines(e)).collect();
            for read in events.filter(|e| e.kind == VarEventKind::Read) {
                let claim = Claim::PossiblyUnset(read);
                if cx.worth_finding(&claim) && !definers.iter().any(|d| flow.dominates(d, read)) {
                    let message = || format!("\"{name}\" may be unset here");
                    cx.report_if_sure(&claim, RULE, read.range, message, None);
                }
            }
        }
    }
}

/// Whether an event gives its variable a value or a binding: a write, a
/// link, a parameter, or a possible write.
fn defines(event: &VarEvent) -> bool {
    matches!(
        event.kind,
        VarEventKind::Write { .. }
            | VarEventKind::Link
            | VarEventKind::Param
            | VarEventKind::PossibleWrite
    )
}

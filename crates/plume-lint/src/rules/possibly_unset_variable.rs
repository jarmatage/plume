//! `possibly-unset-variable` (off by default): a proc, method or lambda body
//! reads a variable that it sets somewhere, but not on every path to the
//! read.

use plume_analysis::{VarEvent, VarEventKind};

use super::flow::Flow;
use super::var_names::{classes_by_name, declared, defines, has_definer, scope_names};
use crate::context::Ctx;

const RULE: &str = "possibly-unset-variable";

pub(crate) fn run(cx: &mut Ctx) {
    let model = cx.model;
    let flow = Flow { model };
    let classes = classes_by_name(model);
    for names in scope_names(model) {
        let s = names.scope;
        let scope = &model.scopes[s];
        if !model.is_proc_like(s) || cx.dynamic_writes(s) {
            continue;
        }
        let declared = declared(cx, &classes, s);
        for (name, events) in &names.names {
            // Without a definer it's `unknown-variable`'s; a class variable
            // is there when the method starts.
            if !has_definer(&names, &declared, name) || declared.may_declare(name) {
                continue;
            }
            let definers: Vec<&VarEvent> = events.iter().copied().filter(|e| defines(e)).collect();
            for read in events {
                if read.kind != VarEventKind::Read {
                    continue;
                }
                let start = read.range.start();
                if scope
                    .guarded
                    .iter()
                    .any(|g| g.range.start() <= start && start < g.range.end())
                {
                    continue;
                }
                if flow.caught(read) || definers.iter().any(|d| flow.dominates(d, read)) {
                    continue;
                }
                cx.report(
                    RULE,
                    read.range,
                    format!("\"{name}\" may be unset here"),
                    None,
                );
            }
        }
    }
}

//! `unused-parameter`: a proc, method or lambda parameter its body never
//! uses.

use plume_analysis::VarEventKind;

use super::var_names::scope_names;
use crate::context::Ctx;

const RULE: &str = "unused-parameter";

pub(crate) fn run(cx: &mut Ctx) {
    let model = cx.model;
    for names in scope_names(model) {
        let s = names.scope;
        let scope = &model.scopes[s];
        if !model.is_proc_like(s) || cx.dynamic_reads(s) {
            continue;
        }
        let Some(params) = &scope.params else {
            continue;
        };
        for param in params {
            let name = param.name.as_str();
            if name == "args" || name.starts_with('_') {
                continue;
            }
            let used = names
                .events(name)
                .iter()
                .any(|e| e.kind != VarEventKind::Param);
            if used {
                continue;
            }
            cx.report(
                RULE,
                param.range,
                format!("parameter \"{name}\" is never used"),
                None,
            );
        }
    }
}

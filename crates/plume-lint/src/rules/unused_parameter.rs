//! `unused-parameter`: a proc, method or lambda parameter its body never
//! uses.

use plume_analysis::VarEventKind;

use crate::context::{Claim, Ctx, may_use};

const RULE: &str = "unused-parameter";

pub(crate) fn run(cx: &mut Ctx) {
    let model = cx.model;
    for names in &*cx.scopes() {
        let s = names.scope;
        let Some(params) = &model.scopes[s].params else {
            continue;
        };
        if !model.is_proc_like(s) {
            continue;
        }
        for param in params {
            let name = param.name.as_str();
            if name == "args" || name.starts_with('_') {
                continue;
            }
            let mut events = names.events(name).iter();
            if events.all(|e| e.kind == VarEventKind::Param || may_use(e)) {
                let claim = Claim::UnusedParameter(s, name);
                let message = || format!("parameter \"{name}\" is never used");
                cx.report_if_sure(&claim, RULE, param.range, message, None);
            }
        }
    }
}

//! `proc-redefined`: a proc defined a second time with other parameters.

use std::collections::HashMap;

use plume_analysis::{ProcDef, same_params};
use plume_syntax::LineIndex;

use super::renames::renamed_in;
use crate::context::{Claim, Ctx};

const RULE: &str = "proc-redefined";

pub(crate) fn run(cx: &mut Ctx) {
    let model = cx.model;
    let lines = LineIndex::new(cx.text);
    // The unconditional definitions seen so far, the first of each name.
    let mut first: HashMap<&str, &ProcDef> = HashMap::new();
    for (id, def) in model.procs.iter().enumerate() {
        let Some(qualified) = &def.qualified else {
            continue;
        };
        let Some(command) = model.commands.get(def.command) else {
            continue;
        };
        let claim = Claim::Redefinition(id);
        let sure = cx.sure(&claim).is_ok();
        if !sure && !cx.explains() {
            continue;
        }
        let Some(earlier) = first.get(qualified.as_str()).copied() else {
            if sure {
                first.insert(qualified, def);
            }
            continue;
        };
        // `rename p p_orig` between the definitions: the second wraps the
        // first (or replaces a command that is gone), and starts afresh.
        if renamed_in(model, earlier.command + 1..def.command, qualified) {
            if sure {
                first.insert(qualified, def);
            }
            continue;
        }
        let (Some(a), Some(b)) = (&earlier.params, &def.params) else {
            continue;
        };
        if same_params(a, b) {
            continue;
        }
        let (Some(word), Some(first_command)) =
            (command.words.get(1), model.commands.get(earlier.command))
        else {
            continue;
        };
        let line = lines.line_col(first_command.node.text_range().start()).line + 1;
        let name = qualified.strip_prefix("::").unwrap_or(qualified);
        cx.report_if_sure(
            &claim,
            RULE,
            word.text_range(),
            || format!("proc \"{name}\" is redefined with different parameters (first defined on line {line})"),
            None,
        );
    }
}

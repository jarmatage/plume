//! `array-scalar-mismatch`: a variable used both as an array and as a
//! scalar in one scope, with no `unset` that could separate the uses and no
//! link to a variable outside it.

use plume_analysis::{VarEvent, VarEventKind, VarShape};

use crate::context::Ctx;

const RULE: &str = "array-scalar-mismatch";

pub(crate) fn run(cx: &mut Ctx) {
    let model = cx.model;
    for names in &*cx.scopes() {
        for (name, variable) in &names.names {
            let events = &variable.events;
            // An `unset` may separate the uses, and a linked variable's
            // shape is decided outside the scope.
            if events
                .iter()
                .any(|e| matches!(e.kind, VarEventKind::Unset | VarEventKind::Link))
            {
                continue;
            }
            // The first use whose shape conflicts with an earlier one that
            // may run in the same pass (not in another branch of an `if` or
            // `switch`). Earlier uses are kept by shape, so each use is
            // compared only with those of the other shape.
            let mut earlier: [Vec<&VarEvent>; 2] = [Vec::new(), Vec::new()];
            let conflict = events
                .iter()
                .filter(|e| e.shape != VarShape::Neutral)
                .find(|e| {
                    let array = matches!(e.shape, VarShape::Element | VarShape::Array);
                    let found = earlier[usize::from(!array)]
                        .iter()
                        .any(|f| !model.exclusive(f, e));
                    earlier[usize::from(array)].push(*e);
                    found
                });
            let Some(conflict) = conflict else {
                continue;
            };
            cx.report(
                RULE,
                conflict.range,
                format!("variable \"{name}\" is used as both an array and a scalar"),
                None,
            );
        }
    }
}

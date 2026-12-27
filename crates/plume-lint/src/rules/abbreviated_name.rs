//! `abbreviated-name`: a subcommand or option written as a unique prefix of
//! its full name (`string len`, `lsort -incr`).

use plume_analysis::Target;

use crate::context::{Claim, Ctx};
use crate::{Applicability, Edit, Fix};

const RULE: &str = "abbreviated-name";

pub(crate) fn run(cx: &mut Ctx) {
    let model = cx.model;
    for (id, command) in model.commands.iter().enumerate() {
        let (Target::Signature, Some(binding)) = (&command.target, &command.binding) else {
            continue;
        };
        for (i, full) in cx
            .registry
            .abbreviations(command.dialect, &command.shapes, binding)
        {
            let (Some(word), Some(shape)) = (command.words.get(i), command.shapes.get(i)) else {
                continue;
            };
            let Some(written) = &shape.literal else {
                continue;
            };
            if shape.expanded {
                continue;
            }
            let range = word.text_range();
            let fix = Fix {
                message: format!("Replace with \"{full}\""),
                applicability: Applicability::Safe,
                edits: vec![Edit {
                    range,
                    replacement: full.clone(),
                }],
            };
            cx.report_if_sure(
                &Claim::Bundled(id),
                RULE,
                range,
                || format!("\"{written}\" is an abbreviation of \"{full}\""),
                Some(fix),
            );
        }
    }
}

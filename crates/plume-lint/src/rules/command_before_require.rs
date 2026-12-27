//! `command-before-require`: a load-time call of a package's proc before
//! the package is required.
//!
//! Only a call that runs once, unconditionally, while the file is sourced
//! is checked: at the top level or in a namespace body, outside procs,
//! callbacks, other interpreters and every other enclosing command. The proc it
//! runs must come from exactly one package that the index finds and that isn't
//! bundled or known (a tool may preload those), and be defined in no file of
//! its own. The finding needs evidence that the package is required later: by
//! the file itself after the call, or somewhere in the chains that reach the
//! file. Anything that may have required the package before the call silences
//! it: a chain that required it before entering the file, any `package require`
//! of it (or of a computed name) in the file before the call, code plume can't
//! read before the call (a `source` that reached no file, `eval $s`, `load`,
//! ...), and a `source` or `package require` before the call whose files
//! require it, belong to it, or run code plume can't read.

use plume_analysis::{BUNDLED_PACKAGES, KNOWN_PACKAGES, Resolved};
use plume_syntax::{LineIndex, TextRange};

use crate::context::Ctx;

const RULE: &str = "command-before-require";

pub(crate) fn run(cx: &mut Ctx) {
    let model = cx.model;
    let context = cx.context;
    let mut lines: Option<LineIndex> = None;
    for (id, command) in model.commands.iter().enumerate() {
        if !model.runs_at_load(id) || command.conditional {
            continue;
        }
        let (Some(name), Some(word)) = (&command.name, command.words.first()) else {
            continue;
        };
        let Resolved::Proc {
            packages,
            in_file: false,
            ..
        } = &*cx.workspace_proc(command)
        else {
            continue;
        };
        let [package] = packages.as_slice() else {
            continue;
        };
        if is_preloadable(package) || context.required_before.may_load(package) {
            continue;
        }
        let range = command.node.text_range();
        if may_be_loaded_before(cx, package, range) {
            continue;
        }
        let later = context
            .requires
            .iter()
            .filter(|r| r.load_time && !r.probe && r.name.as_ref() == Some(package))
            .map(|r| r.range.start())
            .filter(|&start| start >= range.end())
            .min();
        let message = match later {
            Some(start) => {
                let lines = lines.get_or_insert_with(|| LineIndex::new(cx.text));
                let line = lines.line_col(start).line + 1;
                format!(
                    "\"{name}\" is a command of package \"{package}\", which is required later (line {line})"
                )
            }
            None if context.required_in_chains.contains(package) => format!(
                "\"{name}\" is a command of package \"{package}\", which isn't required yet when this file is sourced"
            ),
            None => continue,
        };
        cx.report(RULE, word.text_range(), message, None);
    }
}

/// A package a tool may have loaded before any script runs: a bundled
/// one or a known extension.
fn is_preloadable(package: &str) -> bool {
    BUNDLED_PACKAGES.contains(&package)
        || KNOWN_PACKAGES.contains(&package)
        || package.starts_with("tdbc::")
}

/// Whether something in the file that starts before the command `range`
/// ends may have loaded `package`: a `package require` of it or of a
/// computed name, in any form (a probe, a proc body that may have run),
/// code plume can't read, and a `source` or `package
/// require` whose files may load it.
/// A command in the call's own words runs before it, and one that contains
/// the call starts before it.
fn may_be_loaded_before(cx: &Ctx, package: &str, range: TextRange) -> bool {
    let context = cx.context;
    let before = |r: TextRange| r.start() < range.end();
    context
        .requires
        .iter()
        .any(|r| before(r.range) && r.name.as_deref().is_none_or(|n| n == package))
        || context.dynamic_loads.iter().any(|&r| before(r))
        || context
            .required_by_edges
            .iter()
            .any(|(r, loads)| before(*r) && loads.may_load(package))
}

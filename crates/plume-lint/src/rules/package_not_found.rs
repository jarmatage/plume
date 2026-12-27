//! `package-not-found`: a `package require` that finds no package, or no
//! version of it, in the workspace or on the package path.
//!
//! The workspace decides: bundled and known packages,
//! probes, computed names and files that can see a computed `auto_path`
//! entry are never missing. A file checked on its own has no missing
//! packages.

use crate::context::Ctx;

const RULE: &str = "package-not-found";

pub(crate) fn run(cx: &mut Ctx) {
    for missing in &cx.context.missing_packages {
        cx.report(RULE, missing.range, missing.message.clone(), None);
    }
}

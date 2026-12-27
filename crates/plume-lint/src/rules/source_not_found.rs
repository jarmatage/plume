//! `source-not-found`: a `source` of a static absolute path, or a file a
//! `pkgIndex.tcl` names, that doesn't exist.
//!
//! The workspace decides: relative and computed
//! paths, and sources that are tried or may not run (every source in a
//! proc body among them) are never missing. A file checked on its own has
//! no missing sources.

use crate::context::Ctx;

const RULE: &str = "source-not-found";

pub(crate) fn run(cx: &mut Ctx) {
    for missing in &cx.context.missing_sources {
        cx.report(
            RULE,
            missing.range,
            format!("sourced file \"{}\" doesn't exist", missing.path),
            None,
        );
    }
}

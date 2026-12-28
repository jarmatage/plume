//! The parts of the analysis that only tests reach.
//!
//! No other crate's code needs these names: they are the stages between a
//! [`FileModel`](crate::FileModel) and a [`FileContext`](crate::FileContext)
//! (the file summary and the package index), the static evaluation of
//! words, and an in-memory [`WorkspaceHost`](crate::WorkspaceHost). They
//! are public so that the integration tests in `tests/` can check each
//! stage on its own, and they may change without notice.

use std::path::Path;

pub use crate::names::namespace_of;
pub use crate::paths::{StaticEnv, list_join, static_value};
pub use crate::shadow::shadow_by_full_walk;
pub use crate::summary::{
    Anchor, GlobalFacts, IfNeeded, Indirection, MethodBodies, MethodCalls, NamedCall, ProcSummary,
    Provide, Redefines, SourceEdge, SourcePlace, SourceTarget, StopFact, summarize,
};
pub use crate::workspace::{
    Lookup, MemoryHost, PackageEntry, PackageIndex, may_link, vcompare, vsatisfies,
};

use crate::{FileSummary, SummaryCache, Workspace};

/// How many worker threads the builds through `cache` started.
#[must_use]
pub fn workers_started(cache: &SummaryCache) -> usize {
    cache.workers_started()
}

/// How many proc and class tables navigation has had `workspace` build
/// since its last change.
#[must_use]
pub fn tables_built(workspace: &Workspace) -> usize {
    workspace.tables_built()
}

/// How many parses the build of `workspace` kept that nobody has taken.
#[must_use]
pub fn parses_kept(workspace: &Workspace) -> usize {
    workspace.parses_kept()
}

/// The summary `workspace` holds of a workspace or external file.
#[must_use]
pub fn summary_of<'a>(workspace: &'a Workspace, path: &Path) -> Option<&'a FileSummary> {
    workspace.summary(path)
}

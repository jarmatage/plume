//! Which scopes may write each global or namespace variable.

use std::collections::HashMap;

use crate::model::{FileModel, ScopeId, VarEventKind};
use crate::names::tail;

/// The scopes that write, link or may write a variable at global or
/// namespace scope, or by a qualified name, by the variable's tail, outside
/// other interpreters. Gathered once for the whole file: asked of
/// the events for each typed receiver, it took time in the square of them.
#[derive(Debug, Default)]
pub struct GlobalWriters<'m> {
    /// The first two scopes of each: enough to tell whether there is one
    /// other than a given one.
    by_tail: HashMap<&'m str, (ScopeId, Option<ScopeId>)>,
}

impl<'m> GlobalWriters<'m> {
    /// Those of `model`.
    #[must_use]
    pub fn of(model: &'m FileModel) -> GlobalWriters<'m> {
        let mut by_tail: HashMap<&str, (ScopeId, Option<ScopeId>)> = HashMap::new();
        for e in &model.events {
            let writes = !matches!(
                e.kind,
                VarEventKind::Read | VarEventKind::Mention | VarEventKind::Exists
            ) && (!model.is_proc_like(e.scope) || e.name.contains("::"))
                && model
                    .commands
                    .get(e.command)
                    .is_some_and(|c| !c.placement.foreign);
            if !writes {
                continue;
            }
            let base = e.name.split('(').next().unwrap_or(&e.name);
            let scopes = by_tail.entry(tail(base)).or_insert((e.scope, None));
            if scopes.0 != e.scope {
                scopes.1.get_or_insert(e.scope);
            }
        }
        GlobalWriters { by_tail }
    }

    /// Whether a scope other than `scope` may write a variable with the
    /// tail `name`.
    #[must_use]
    pub fn outside(&self, name: &str, scope: ScopeId) -> bool {
        self.by_tail
            .get(name)
            .is_some_and(|&(first, second)| first != scope || second.is_some())
    }
}

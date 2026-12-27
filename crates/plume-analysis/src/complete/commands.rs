//! What word 0 of a command may be completed to.

use plume_syntax::Dialect;

use super::{Completion, CompletionKind, Ctx, View, spellings, synopsis};
use crate::Navigation;
use crate::names::qualify;
use crate::navigate::param_list;
use crate::summary::ProcSummary;
use crate::workspace::ProcAt;

impl Navigation<'_> {
    /// The commands a call may run at word 0.
    pub(super) fn command_items(&self, view: &View<'_>, ctx: &Ctx, typed: &str) -> Vec<Completion> {
        let namespace = if ctx.namespace.is_empty() {
            "::"
        } else {
            ctx.namespace.as_str()
        };
        let mut out = Vec::new();
        let table = view.procs();
        let own = view.workspace.map(|(_, id)| id);
        for (file, summary) in view.summaries() {
            for (index, p) in summary.procs.iter().enumerate() {
                let at = ProcAt {
                    file: file.or(own),
                    index,
                };
                let label = spellings(namespace, &p.qualified).into_iter().find(|name| {
                    name.starts_with(typed) && table.definitions(namespace, name).contains(&at)
                });
                if let Some(label) = label {
                    out.push(proc_item(label, p, 0));
                }
            }
        }
        // The procs of the workspace's own files that nothing here sources.
        if let Some((workspace, id)) = view.workspace {
            for p in workspace.unseen_procs(id, view.more()) {
                let label = spellings(namespace, &p.qualified)
                    .into_iter()
                    .find(|name| name.starts_with(typed));
                if let Some(label) = label {
                    out.push(proc_item(label, p, 2));
                }
            }
        }
        let definitions = match ctx.dialect {
            Dialect::Tcl => None,
            Dialect::OoDefine => Some("oo::define::"),
            Dialect::OoObjDefine => Some("oo::objdefine::"),
        };
        for name in self.registry.names() {
            let Some(sig) = self.registry.get(name) else {
                continue;
            };
            let (label, rank) =
                if name.starts_with("oo::define::") || name.starts_with("oo::objdefine::") {
                    match definitions.and_then(|prefix| name.strip_prefix(prefix)) {
                        Some(tail) => (tail.to_owned(), 0),
                        None => continue,
                    }
                } else if typed.starts_with("::") {
                    (format!("::{name}"), 1)
                } else {
                    (name.to_owned(), 1)
                };
            if label.starts_with(typed) {
                out.push(Completion {
                    label,
                    kind: CompletionKind::Command,
                    detail: synopsis(sig),
                    doc: sig.summary.clone(),
                    rank,
                });
            }
        }
        for (_, summary) in view.summaries() {
            for class in summary.classes.iter().filter(|c| c.created) {
                let qualified = qualify("::", &class.name);
                if let Some(label) = spellings(namespace, &qualified)
                    .into_iter()
                    .find(|n| n.starts_with(typed))
                {
                    out.push(Completion {
                        label,
                        kind: CompletionKind::Class,
                        detail: Some(format!("class {qualified}")),
                        doc: class.doc.clone(),
                        rank: 1,
                    });
                }
            }
            for object in &summary.objects {
                let qualified = qualify("::", &object.name);
                let class = qualify(&object.class.namespace, &object.class.name);
                if let Some(label) = spellings(namespace, &qualified)
                    .into_iter()
                    .find(|n| n.starts_with(typed))
                {
                    out.push(Completion {
                        label,
                        kind: CompletionKind::Object,
                        detail: Some(format!("object of {class}")),
                        doc: None,
                        rank: 1,
                    });
                }
            }
        }
        out
    }
}

/// A proc as an item under `label`.
fn proc_item(label: String, p: &ProcSummary, rank: u8) -> Completion {
    Completion {
        label,
        kind: CompletionKind::Proc,
        detail: Some(match param_list(p.params.as_deref()) {
            Some(params) => format!("proc {} {{{params}}}", p.qualified),
            None => format!("proc {}", p.qualified),
        }),
        doc: p.doc.clone(),
        rank,
    }
}

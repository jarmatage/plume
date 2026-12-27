//! The methods a call of an object, a class or `my` may be completed to.

use std::collections::HashSet;

use plume_syntax::{Dialect, WordShape};

use super::{Completion, CompletionKind, View};
use crate::Navigation;
use crate::model::{ScopeKind, Target};
use crate::navigate::param_list;

/// What `self` takes, as its error message lists them.
const SELF_SUBCOMMANDS: [&str; 9] = [
    "call",
    "caller",
    "class",
    "filter",
    "method",
    "namespace",
    "next",
    "object",
    "target",
];

impl Navigation<'_> {
    /// The methods a call of `before[0]` may run as word 1: of `my`, of an
    /// object a typed receiver or a named object stands for, and of a class
    /// name.
    pub(super) fn method_items(
        &self,
        view: &View<'_>,
        command: Option<usize>,
        before: &[WordShape],
    ) -> Vec<Completion> {
        let model = self.model;
        let Some((id, c)) = command.and_then(|id| Some((id, model.commands.get(id)?))) else {
            return Vec::new();
        };
        if c.dialect != Dialect::Tcl {
            return Vec::new();
        }
        let literal = before[0].value();
        // `[self] m` calls the object from outside: the exported methods.
        if c.words
            .first()
            .is_some_and(|w| matches!(w.text().to_string().as_str(), "[self]" | "[self object]"))
        {
            return match model.scopes.get(c.scope).map(|s| &s.kind) {
                Some(ScopeKind::Method { class, .. }) => Self::methods_of(
                    view,
                    &class.as_deref().into_iter().collect::<Vec<_>>(),
                    false,
                ),
                _ => Vec::new(),
            };
        }
        let name = c.name.as_deref().map(|n| n.strip_prefix("::").unwrap_or(n));
        if c.target == Target::Signature && name == Some("my") {
            return match model.scopes.get(c.scope).map(|s| &s.kind) {
                Some(ScopeKind::Method { class, .. }) => Self::methods_of(
                    view,
                    &class.as_deref().into_iter().collect::<Vec<_>>(),
                    true,
                ),
                _ => Vec::new(),
            };
        }
        if let Some(receiver) = model.receiver_class(id) {
            return view
                .classes()
                .class(&receiver.namespace, &receiver.name)
                .map(|key| Self::methods_of(view, &[key.as_str()], false))
                .unwrap_or_default();
        }
        let Some(written) = literal.filter(|_| c.target == Target::Unknown) else {
            return Vec::new();
        };
        let table = view.classes();
        if let Some(key) = table.class(&c.namespace, written) {
            let class = format!("::{key}");
            let item = |label: &str, kind, detail: String| Completion {
                label: label.to_owned(),
                kind,
                detail: Some(detail),
                doc: None,
                rank: 0,
            };
            return vec![
                item(
                    "create",
                    CompletionKind::Constructor,
                    format!("{class} create name ?arg ...?"),
                ),
                item(
                    "new",
                    CompletionKind::Constructor,
                    format!("{class} new ?arg ...?"),
                ),
                item(
                    "destroy",
                    CompletionKind::Method,
                    format!("{class} destroy"),
                ),
            ];
        }
        let Some(object) = crate::build::class_key(&c.namespace, written) else {
            return Vec::new();
        };
        let classes = table.object_classes(&object);
        let mut out = Self::methods_of(
            view,
            &classes.iter().map(String::as_str).collect::<Vec<_>>(),
            false,
        );
        out.extend(Self::own_methods(view, &object));
        out
    }

    /// The subcommands of `self` in a method: the signature takes any word,
    /// so that a wrong one isn't a finding.
    pub(super) fn self_items(
        &self,
        command: Option<usize>,
        before: &[WordShape],
    ) -> Vec<Completion> {
        let name = before[0].value();
        let in_method = command
            .and_then(|id| self.model.commands.get(id))
            .and_then(|c| self.model.scopes.get(c.scope))
            .is_some_and(|s| matches!(s.kind, ScopeKind::Method { .. }));
        if !in_method || !matches!(name, Some("self" | "::self")) {
            return Vec::new();
        }
        SELF_SUBCOMMANDS
            .iter()
            .map(|label| Completion {
                label: (*label).to_owned(),
                kind: CompletionKind::Subcommand,
                detail: Some(format!("self {label}")),
                doc: None,
                rank: 0,
            })
            .collect()
    }

    /// The exported methods that `oo::objdefine` gave the object `object`.
    fn own_methods(view: &View<'_>, object: &str) -> Vec<Completion> {
        let records = view.classes().object_records(object).unwrap_or_default();
        records
            .into_iter()
            .filter_map(|at| view.object_methods(at))
            .filter(|record| record.object == object)
            .flat_map(|record| &record.methods)
            .filter(|m| m.name.starts_with(|c: char| c.is_lowercase()))
            .map(|m| Completion {
                label: m.name.clone(),
                kind: CompletionKind::Method,
                detail: Some(format!("::{object} method {}", m.name)),
                doc: m.doc.clone(),
                rank: 0,
            })
            .collect()
    }

    /// The methods of the objects of `classes`: those of each class's
    /// resolution order, the first definition of a name counting, then the
    /// methods every object has. `all` also offers the unexported ones.
    fn methods_of(view: &View<'_>, classes: &[&str], all: bool) -> Vec<Completion> {
        let table = view.classes();
        let mut out = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        let builtins = ["destroy", "eval", "unknown", "variable", "varname"];
        let mut exported_builtin: Vec<&str> = Vec::new();
        for key in classes {
            let info = table.view(key);
            for k in table.order(key) {
                for at in table.definitions(&k) {
                    let Some(def) = view.class_def(at) else {
                        continue;
                    };
                    for m in &def.methods {
                        let exported = info.methods.get(&m.name).is_some_and(|i| i.exported);
                        if (!all && !exported) || !seen.insert(m.name.clone()) {
                            continue;
                        }
                        let class = format!("::{k}");
                        let detail = if m.forward {
                            format!("{class} forward {}", m.name)
                        } else {
                            match param_list(m.params.as_deref()) {
                                Some(params) => format!("{class} method {} {{{params}}}", m.name),
                                None => format!("{class} method {}", m.name),
                            }
                        };
                        out.push(Completion {
                            label: m.name.clone(),
                            kind: CompletionKind::Method,
                            detail: Some(detail),
                            doc: m.doc.clone(),
                            rank: u8::from(k != *key),
                        });
                    }
                }
            }
            exported_builtin.extend(
                builtins
                    .into_iter()
                    .filter(|b| info.methods.get(*b).is_some_and(|i| i.exported)),
            );
        }
        for b in builtins {
            if (all || exported_builtin.contains(&b)) && seen.insert(b.to_owned()) {
                out.push(Completion {
                    label: b.to_owned(),
                    kind: CompletionKind::Method,
                    detail: Some(format!("::oo::object method {b}")),
                    doc: None,
                    rank: 2,
                });
            }
        }
        out
    }
}

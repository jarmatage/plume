//! The variables a position may be completed to.

use std::collections::{BTreeMap, BTreeSet};

use plume_syntax::TextSize;

use super::{Completion, CompletionKind, Spot, View, spellings};
use crate::Navigation;
use crate::model::{ScopeKind, VarEventKind};

/// What a name word is for.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Names {
    /// A `$name`, or a word that names a variable.
    Any,
    /// A word of `global`.
    Global,
    /// A word of `variable`.
    Namespace,
}

impl Navigation<'_> {
    /// The variables the cursor's scope reaches.
    pub(super) fn variable_items(
        &self,
        view: &View<'_>,
        spot: &Spot,
        offset: TextSize,
        globals: &[String],
        names: Names,
    ) -> Vec<Completion> {
        let scope = spot
            .ctx
            .scope
            .and_then(|id| self.model.scopes.get(id).map(|s| (id, &s.kind)));
        let mut out = Vec::new();
        if matches!(scope, Some((_, ScopeKind::Opaque))) {
            return out;
        }
        // `variable` in a method links a variable of the object.
        if names == Names::Namespace
            && let Some((
                _,
                ScopeKind::Method {
                    class: Some(key), ..
                },
            )) = scope
        {
            class_variables(view, key, &mut out);
            out.retain(|v| v.label != spot.typed);
            return out;
        }
        if names == Names::Any
            && let Some((id, kind)) = scope
        {
            self.scope_variables(view, id, kind, offset, &mut out);
        }
        let at_top = matches!(
            scope,
            Some((_, ScopeKind::Global | ScopeKind::Namespace(_)))
        );
        file_variables(
            view,
            spot,
            offset,
            scope.map(|(_, kind)| kind),
            names,
            &mut out,
        );
        configured_variables(globals, &spot.typed, at_top, names, &mut out);
        out
    }

    /// The variables of the scope `id` of `kind` that the cursor is in.
    fn scope_variables(
        &self,
        view: &View<'_>,
        id: usize,
        kind: &ScopeKind,
        offset: TextSize,
        out: &mut Vec<Completion>,
    ) {
        let model = self.model;
        let top = matches!(kind, ScopeKind::Global | ScopeKind::Namespace(_));
        let mut found: BTreeMap<&str, (u8, String)> = BTreeMap::new();
        for e in model.scope_events(id) {
            if e.range.contains_inclusive(offset) {
                continue;
            }
            let (priority, detail) = match e.kind {
                VarEventKind::Param => (0, "parameter".to_owned()),
                VarEventKind::Link => (1, self.linked_by(e.command)),
                VarEventKind::Write { .. } | VarEventKind::PossibleWrite => (2, "local".to_owned()),
                _ => continue,
            };
            if found
                .get(e.name.as_str())
                .is_none_or(|(p, _)| priority < *p)
            {
                found.insert(&e.name, (priority, detail));
            }
        }
        for (name, (_, detail)) in found {
            if top {
                let detail = match kind {
                    ScopeKind::Global => "global variable",
                    _ => "namespace variable",
                };
                out.push(variable(name.to_owned(), detail.to_owned(), 1));
            } else {
                out.push(variable(name.to_owned(), detail, 0));
            }
        }
        if let ScopeKind::Method {
            class: Some(key), ..
        } = kind
        {
            class_variables(view, key, out);
        }
    }

    /// `linked by global`, `linked by upvar`: what a link command is.
    fn linked_by(&self, command: usize) -> String {
        let Some(c) = self.model.commands.get(command) else {
            return "linked".to_owned();
        };
        let name = if c.path.is_empty() {
            c.name.clone().unwrap_or_default()
        } else {
            c.path.join(" ")
        };
        format!("linked by {name}")
    }
}

/// The variables that the definitions of class `key` declare.
fn class_variables(view: &View<'_>, key: &str, out: &mut Vec<Completion>) {
    for at in view.classes().definitions(key) {
        let Some(def) = view.class_def(at) else {
            continue;
        };
        for name in &def.variables {
            out.push(variable(
                name.clone(),
                format!("class variable of ::{key}"),
                0,
            ));
        }
    }
}

/// A completion of a variable name.
fn variable(label: String, detail: String, rank: u8) -> Completion {
    Completion {
        label,
        kind: CompletionKind::Variable,
        detail: Some(detail),
        doc: None,
        rank,
    }
}

/// The global and namespace variables the workspace's files set.
fn file_variables(
    view: &View<'_>,
    spot: &Spot,
    offset: TextSize,
    scope: Option<&ScopeKind>,
    names: Names,
    out: &mut Vec<Completion>,
) {
    let typed = spot.typed.as_str();
    let top_namespace = match scope {
        Some(ScopeKind::Namespace(ns)) if !ns.is_empty() && ns != "::" => Some(ns.as_str()),
        _ => None,
    };
    let at_top = matches!(scope, Some(ScopeKind::Global | ScopeKind::Namespace(_)));
    let namespace = match spot.ctx.namespace.as_str() {
        "" => "::",
        ns => ns,
    };
    let wanted_namespace = match names {
        Names::Namespace if namespace != "::" => Some(namespace),
        Names::Namespace => None,
        _ => top_namespace,
    };
    let mut defined: BTreeSet<&str> = BTreeSet::new();
    let own_sites = &view.summary().globals.sites;
    for (file, summary) in view.summaries() {
        for q in &summary.globals.defined {
            if q.starts_with('?') {
                continue;
            }
            // What only the name being typed sets doesn't exist yet.
            if file == view.workspace.map(|(_, id)| id)
                && own_sites.get(q).is_some_and(|r| {
                    !r.is_empty() && r.iter().all(|r| r.contains_inclusive(offset))
                })
            {
                continue;
            }
            defined.insert(q);
        }
    }
    for q in defined {
        let (home, name) = match q.rsplit_once("::") {
            Some((home, name)) => (home, name),
            None => ("", q),
        };
        let short = match names {
            Names::Global => home.is_empty(),
            Names::Namespace => wanted_namespace.map_or(home.is_empty(), |ns| home == ns),
            Names::Any => at_top && (home.is_empty() || Some(home) == top_namespace),
        };
        let mut candidates: Vec<String> = Vec::new();
        if short {
            candidates.push(name.to_owned());
        }
        if typed.contains("::") {
            candidates.extend(spellings(namespace, q));
        }
        // `global x` and `variable x` define the name they are typing.
        if let Some(label) = candidates
            .into_iter()
            .find(|c| c.starts_with(typed) && (names == Names::Any || c != typed))
        {
            let detail = if home.is_empty() {
                "global variable"
            } else {
                "namespace variable"
            };
            out.push(variable(label, detail.to_owned(), 1));
        }
    }
}

/// Tcl's own global variables, and the configured ones.
fn configured_variables(
    globals: &[String],
    typed: &str,
    at_top: bool,
    names: Names,
    out: &mut Vec<Completion>,
) {
    for g in globals {
        let mut candidates: Vec<String> = Vec::new();
        if (at_top && names == Names::Any) || names == Names::Global {
            candidates.push(g.clone());
        }
        if typed.starts_with("::") {
            candidates.push(format!("::{g}"));
        }
        if let Some(label) = candidates.into_iter().find(|c| c.starts_with(typed)) {
            out.push(variable(label, "global variable".to_owned(), 2));
        }
    }
}

//! The callers and callees of a proc.

use super::{Called, Callee, Caller};
use std::collections::{HashMap, HashSet};
use std::path::Path;

use plume_syntax::{SyntaxKind, SyntaxNode, TextRange, TextSize, command_words, word_shape};

use crate::model::ScopeKind;
use crate::navigate::{
    Facts, Member, MemberKind, MethodTarget, Navigation, Origin, ProcInfo, Referent, Site,
    changes_scope, param_list,
};
use crate::workspace::ProcAt;

/// `caller`, found in a file scanned on its own, as the file's path tells
/// it: a place with no path is in that file.
pub(super) fn in_file(caller: &Caller, path: Option<&Path>) -> Caller {
    let own = |site: &Site| Site {
        path: site.path.clone().or_else(|| path.map(Path::to_path_buf)),
        range: site.range,
    };
    match caller {
        Caller::Proc(p) => Caller::Proc(ProcInfo {
            site: own(&p.site),
            ..p.clone()
        }),
        Caller::Method(m) => Caller::Method(MethodTarget {
            site: own(&m.site),
            ..m.clone()
        }),
        Caller::File(_) => Caller::File(path.map(Path::to_path_buf)),
    }
}

impl Navigation<'_> {
    /// The scope of each command that defines a proc or a method, by the
    /// range of the command.
    pub(super) fn holders(&self) -> HashMap<TextRange, usize> {
        let mut holders = HashMap::new();
        for (id, scope) in self.model.scopes.iter().enumerate() {
            let command = match &scope.kind {
                ScopeKind::Proc(proc) => self
                    .model
                    .procs
                    .get(*proc)
                    .and_then(|p| self.model.commands.get(p.command))
                    .map(|c| c.node.text_range()),
                ScopeKind::Method { .. } => scope
                    .body
                    .ancestors()
                    .find(|a| a.kind() == SyntaxKind::COMMAND)
                    .map(|a| a.text_range()),
                _ => None,
            };
            if let Some(range) = command {
                holders.insert(range, id);
            }
        }
        holders
    }

    /// What the call word read as `origin` is made from: the innermost
    /// proc, method or constructor around it, else the file.
    pub(super) fn caller_of(
        &self,
        facts: &Facts<'_>,
        holders: &HashMap<TextRange, usize>,
        origin: &Origin,
    ) -> Caller {
        let command = match origin {
            Origin::Word { command, .. } => Some(*command),
            Origin::Script { holder, .. } => *holder,
            Origin::Variable(_) => None,
        };
        let Some(command) = command.and_then(|id| self.model.commands.get(id)) else {
            return Caller::File(None);
        };
        command
            .node
            .ancestors()
            .filter(|a| a.kind() == SyntaxKind::COMMAND)
            .filter_map(|a| holders.get(&a.text_range()).copied())
            .find_map(|scope| self.caller_in(facts, scope))
            .unwrap_or(Caller::File(None))
    }

    /// The proc or method whose body is scope `id`.
    fn caller_in(&self, facts: &Facts<'_>, id: usize) -> Option<Caller> {
        let scope = self.model.scopes.get(id)?;
        match &scope.kind {
            ScopeKind::Proc(proc) => {
                let command = self
                    .model
                    .commands
                    .get(self.model.procs.get(*proc)?.command)?;
                let word = command.words.get(1)?.text_range();
                let index = facts.own.iter().position(|p| p.range == word)?;
                Navigation::info(facts, ProcAt { file: None, index }).map(Caller::Proc)
            }
            ScopeKind::Method {
                class: Some(class), ..
            } => {
                let name = self.method_name(&scope.body)?;
                let command = scope
                    .body
                    .ancestors()
                    .find(|a| a.kind() == SyntaxKind::COMMAND)?;
                let command = self.model.commands.get(self.model.command_at(&command)?)?;
                // The name is the word before the parameters and the body.
                let at =
                    command
                        .words
                        .len()
                        .checked_sub(if name == "destructor" { 2 } else { 3 })?;
                Some(Caller::Method(MethodTarget {
                    class: format!("::{class}"),
                    member: Member {
                        kind: if name == "constructor" {
                            MemberKind::Constructor
                        } else {
                            MemberKind::Method
                        },
                        name,
                        params: param_list(scope.params.as_deref()),
                    },
                    doc: None,
                    site: Site {
                        path: None,
                        range: command.words.get(at)?.text_range(),
                    },
                }))
            }
            _ => None,
        }
    }

    /// The range of the body of the proc or method whose name word holds
    /// `offset`; empty for a `forward`.
    fn definition_body(&self, offset: TextSize) -> Option<TextRange> {
        let holds = |range: TextRange| range.contains_inclusive(offset);
        for p in &self.model.procs {
            let word = self
                .model
                .commands
                .get(p.command)?
                .words
                .get(1)?
                .text_range();
            if holds(word) {
                let scope = self.model.scopes.get(p.scope?)?;
                return Some(scope.body.text_range());
            }
        }
        for m in self.model.classes.iter().flat_map(|c| &c.methods) {
            if holds(m.word) {
                let body = self.model.scopes.iter().find(|s| {
                    matches!(s.kind, ScopeKind::Method { .. })
                        && s.body
                            .ancestors()
                            .find(|a| a.kind() == SyntaxKind::COMMAND)
                            .is_some_and(|a| a.text_range() == m.range)
                });
                return Some(body.map_or(TextRange::empty(m.range.end()), |s| s.body.text_range()));
            }
        }
        None
    }
}

impl Navigation<'_> {
    /// The procs and methods the body of the definition whose name word is
    /// at `offset` calls; `None` when no definition's name is there.
    #[must_use]
    pub fn calls_from(&self, offset: TextSize) -> Option<Vec<Callee>> {
        let body = self.definition_body(offset)?;
        let facts = self.facts();
        // The commands of nested definitions are the nested bodies'.
        let nested: HashSet<TextRange> = self
            .model
            .procs
            .iter()
            .filter_map(|p| self.model.commands.get(p.command))
            .map(|c| c.node.text_range())
            .chain(
                self.model
                    .classes
                    .iter()
                    .flat_map(|c| &c.methods)
                    .map(|m| m.range),
            )
            .collect();
        let inside = |node: &SyntaxNode, base: TextSize| {
            body.contains_range(node.text_range() + base)
                && !node.ancestors().skip(1).any(|a| {
                    nested.contains(&(a.text_range() + base))
                        && body.contains_range(a.text_range() + base)
                })
        };
        let mut calls: Vec<(TextRange, Called)> = Vec::new();
        for (id, c) in self.model.commands.iter().enumerate() {
            if c.placement.foreign || !inside(&c.node, TextSize::from(0)) {
                continue;
            }
            if let Some(word) = c.words.first()
                && let Some(named) = self.in_command(&facts, id, 0, word.text_range())
                && let Referent::Procs(procs) = named.referent
            {
                calls.extend(procs.into_iter().map(|p| (named.range, Called::Proc(p))));
            }
            if let Some(word) = c.words.get(1).map(SyntaxNode::text_range)
                && !self
                    .model
                    .classes
                    .iter()
                    .flat_map(|class| &class.methods)
                    .any(|m| m.word == word)
                && let Some(named) = self.in_command(&facts, id, 1, word)
                && let Referent::Methods(targets) = named.referent
            {
                calls.extend(
                    targets
                        .into_iter()
                        .map(|t| (named.range, Called::Method(t))),
                );
            }
        }
        for script in &self.model.possible_scripts {
            let Some(holder) = self.holder(script.offset).filter(|h| !h.placement.foreign) else {
                continue;
            };
            if !body.contains_range(holder.node.text_range())
                || holder.node.ancestors().skip(1).any(|a| {
                    nested.contains(&a.text_range()) && body.contains_range(a.text_range())
                })
            {
                continue;
            }
            for node in script.node.descendants() {
                if node.kind() != SyntaxKind::COMMAND || changes_scope(&node) {
                    continue;
                }
                let words = command_words(&node);
                let Some(first) = words.first() else { continue };
                let shape = word_shape(first);
                let (false, Some(name)) = (shape.expanded, shape.literal) else {
                    continue;
                };
                if let Some(Referent::Procs(procs)) =
                    self.call(&facts, &holder.namespace, &name, None)
                {
                    let range = first.text_range() + script.offset;
                    calls.extend(procs.into_iter().map(|p| (range, Called::Proc(p))));
                }
            }
        }
        Some(by_target(calls))
    }
}

/// The callees of `calls`, one for each definition called, with its calls in
/// source order.
fn by_target(mut calls: Vec<(TextRange, Called)>) -> Vec<Callee> {
    calls.sort_by_key(|(range, _)| range.start());
    let mut callees: Vec<Callee> = Vec::new();
    for (range, called) in calls {
        let same = |callee: &Callee| match (&callee.referent, &called) {
            (Referent::Procs(p), Called::Proc(q)) => p[0].site == q.site,
            (Referent::Methods(m), Called::Method(n)) => m[0].site == n.site,
            _ => false,
        };
        match callees.iter_mut().find(|callee| same(callee)) {
            Some(callee) => {
                if !callee.calls.contains(&range) {
                    callee.calls.push(range);
                }
            }
            None => callees.push(Callee {
                referent: match called {
                    Called::Proc(p) => Referent::Procs(vec![p]),
                    Called::Method(m) => Referent::Methods(vec![m]),
                },
                calls: vec![range],
            }),
        }
    }
    callees
}

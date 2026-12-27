//! The calls that proc and method bodies make, over which a workspace closes
//! the reach into callers' frames.

#[cfg(doc)]
use super::{FileSummary, ProcSummary};
use super::{MethodBodies, MethodCalls, NamedCall, is_bundled};
use std::collections::{BTreeMap, BTreeSet, HashMap};

use plume_signatures::Registry;
use plume_syntax::WordShape;

use crate::model::{Command, FileModel, NameRef, ProcId, ScopeKind, TailCall, Target, value_at};
use crate::names::tail;
use crate::vars::computes_argument;
use crate::workspace::canonical;

/// A call of a command plume doesn't bind, which may be a proc's or an
/// object's.
struct Call<'m> {
    /// The namespace it runs in.
    namespace: &'m str,
    shapes: &'m [WordShape],
    /// The class of the object its first word holds.
    receiver: Option<NameRef>,
}

impl Call<'_> {
    /// The call by the name it writes; `None` for a computed one.
    fn named(&self, registry: &Registry) -> Option<NamedCall> {
        let name = value_at(self.shapes, 0)?;
        Some(NamedCall {
            name: name.to_owned(),
            namespace: self.namespace.to_owned(),
            computes_argument: computes_argument(self.shapes),
            bundled: is_bundled(registry, name),
        })
    }
}

/// The calls of commands plume doesn't bind, each with the command that is or
/// holds it: the file's own, and those of possible scripts.
fn unbound_calls(model: &FileModel) -> impl Iterator<Item = (&Command, Call<'_>)> {
    let own = model
        .commands
        .iter()
        .enumerate()
        .filter(|(_, c)| c.target != Target::Signature)
        .map(|(id, c)| (c, c.shapes.as_slice(), model.receiver_class(id)));
    let possible = model
        .possible_commands
        .iter()
        .filter(|c| c.path.is_empty())
        .filter_map(|c| Some((model.commands.get(c.holder)?, c.shapes.as_slice(), None)));
    own.chain(possible)
        .filter(|(at, ..)| !at.placement.foreign)
        .map(|(at, shapes, receiver)| {
            let call = Call {
                namespace: &at.namespace,
                shapes,
                receiver,
            };
            (at, call)
        })
}

/// The [`unbound_calls`] that run in the scope of a proc body, with the
/// proc, and those of the bodies that open none.
fn proc_calls(model: &FileModel) -> impl Iterator<Item = (ProcId, Call<'_>)> {
    let scoped = unbound_calls(model).filter_map(|(at, call)| {
        match model.scopes.get(at.scope).map(|s| &s.kind) {
            Some(ScopeKind::Proc(p)) => Some((*p, call)),
            _ => None,
        }
    });
    let words = model.word_bodies.iter().filter(|c| c.path.is_empty());
    scoped.chain(words.map(|c| {
        let call = Call {
            namespace: &c.namespace,
            shapes: &c.shapes,
            receiver: None,
        };
        (c.proc, call)
    }))
}

/// [`ProcSummary::calls`] of each proc that has any.
pub(super) fn body_calls(
    model: &FileModel,
    registry: &Registry,
) -> HashMap<ProcId, BTreeSet<NamedCall>> {
    let mut calls: HashMap<ProcId, BTreeSet<NamedCall>> = HashMap::new();
    for (p, call) in proc_calls(model) {
        if let Some(call) = call.named(registry) {
            calls.entry(p).or_default().insert(call);
        }
    }
    calls
}

/// The tail of the name of proc `p`, when plume knows its namespace and it
/// isn't a child interpreter's.
fn proc_tail(model: &FileModel, p: ProcId) -> Option<String> {
    let def = model.procs.get(p)?;
    let own = model
        .commands
        .get(def.command)
        .is_some_and(|c| !c.placement.foreign);
    let qualified = canonical(def.qualified.as_deref().filter(|_| own)?);
    Some(tail(&qualified).to_owned())
}

/// [`FileSummary::tail_calls`].
pub(super) fn tail_calls(model: &FileModel) -> Vec<(String, TailCall)> {
    let calls = model.tail_calls.iter();
    calls
        .filter_map(|(p, call)| Some((proc_tail(model, *p)?, call.clone())))
        .collect()
}

/// [`FileSummary::method_calls`].
pub(super) fn method_calls(model: &FileModel) -> Vec<MethodCalls> {
    let mut by_proc: BTreeMap<ProcId, (BTreeSet<NameRef>, bool)> = BTreeMap::new();
    for (p, call) in proc_calls(model) {
        if value_at(call.shapes, 0).is_some() {
            continue;
        }
        if let Some(class) = call.receiver {
            by_proc.entry(p).or_default().0.insert(class);
        } else if may_call_method(call.shapes) {
            by_proc.entry(p).or_default().1 = true;
        }
    }
    by_proc
        .into_iter()
        .filter_map(|(p, (receivers, untyped))| {
            Some(MethodCalls {
                proc: proc_tail(model, p)?,
                receivers,
                untyped,
            })
        })
        .collect()
}

/// [`FileSummary::method_bodies`].
pub(super) fn method_bodies(model: &FileModel, registry: &Registry) -> Vec<MethodBodies> {
    // The class of the method body `at` is in, and whether that is its
    // constructor's.
    let body = |at: &Command| {
        let scope = model.scopes.get(at.scope)?;
        match &scope.kind {
            ScopeKind::Method { class, constructor } if !at.placement.foreign => {
                Some((class.as_deref().unwrap_or_default(), *constructor))
            }
            _ => None,
        }
    };
    let mut bodies: BTreeMap<(&str, bool), MethodBodies> = BTreeMap::new();
    for (at, call) in unbound_calls(model) {
        let Some(key) = body(at) else {
            continue;
        };
        let named = call.named(registry);
        let computed = named.is_none();
        if computed && call.receiver.is_none() && !may_call_method(call.shapes) {
            continue;
        }
        let of_class = bodies.entry(key).or_default();
        of_class.calls.extend(named);
        of_class.untyped |= computed && call.receiver.is_none();
        of_class.receivers.extend(call.receiver);
    }
    for (holder, call) in &model.method_tail_calls {
        if let Some(key) = model.commands.get(*holder).and_then(body) {
            let of_class = bodies.entry(key).or_default();
            of_class.tail_calls.push(call.clone());
        }
    }
    let own = model.commands.iter().filter(|c| c.path == ["my"]);
    for key in own.filter_map(body) {
        bodies.entry(key).or_default().own = true;
    }
    bodies
        .into_iter()
        .map(|((class, constructor), bodies)| MethodBodies {
            class: class.to_owned(),
            constructor,
            ..bodies
        })
        .collect()
}

/// Whether a call with a computed command word may call a method: it has a
/// word for the method's name, or an expanded one that may hold it.
fn may_call_method(shapes: &[WordShape]) -> bool {
    shapes.len() >= 2 || shapes.first().is_some_and(|s| s.expanded)
}

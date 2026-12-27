//! Which definitions of a method a word names.

use std::collections::{BTreeSet, HashMap, HashSet};

use plume_syntax::{Dialect, TextRange};

use super::{
    Facts, Member, MemberKind, MethodTarget, Navigation, Referent, Site, member_of, param_list,
};
use crate::build::class_key;
use crate::model::{Command, MethodDef, ScopeKind, Target, value_at};

/// The method names an object of each class may have, as far as asked.
pub(crate) type Reachable = HashMap<String, HashSet<String>>;

/// The command's name without a leading `::`.
fn command_name(c: &Command) -> Option<&str> {
    c.name.as_deref().map(|n| n.strip_prefix("::").unwrap_or(n))
}

/// Whether word 0 is `[self]` or `[self object]`, the object itself.
fn is_self(c: &Command) -> bool {
    c.words
        .first()
        .is_some_and(|w| matches!(w.text().to_string().as_str(), "[self]" | "[self object]"))
}

impl Navigation<'_> {
    /// The definitions of the method a word of command `id` names: the name
    /// of a `method` or `forward` definition, `m` of `my m`, of `$o m` with
    /// a typed receiver and of `obj m` of a named object.
    pub(crate) fn method_word(
        &self,
        facts: &Facts<'_>,
        id: usize,
        word: usize,
        range: TextRange,
    ) -> Option<Referent> {
        let c = &self.model.commands[id];
        // The name of a definition: that definition.
        if let Some(target) = self.method_definition(range) {
            return Some(Referent::Methods(vec![target]));
        }
        let literal = |i: usize| value_at(&c.shapes, i);
        if c.dialect != Dialect::Tcl || word != 1 {
            return None;
        }
        let table = facts.classes();
        let method = literal(1)?;
        if let Some(class) = self.own_class(c)
            && is_self(c)
        {
            // `[self] m` calls the object from outside: an unexported
            // method isn't there.
            let exported = table.view(&class).methods.get(method)?.exported;
            let targets = self.method_targets(facts, &[class], method);
            return (exported && !targets.is_empty()).then_some(Referent::Methods(targets));
        }
        let classes: Vec<String> = if c.target == Target::Signature && command_name(c) == Some("my")
        {
            vec![self.own_class(c)?]
        } else if let Some(receiver) = self.model.receiver_class(id) {
            // An `oo::objdefine` may have given the object a method of its
            // own that replaces the class's.
            if table.objdefined(None) {
                return None;
            }
            vec![table.class(&receiver.namespace, &receiver.name)?]
        } else {
            let written = literal(0)?;
            // `C new` and `C create o` run a constructor.
            if c.target == Target::Unknown
                && matches!(method, "new" | "create")
                && let Some(class) = table.class(&c.namespace, written)
            {
                return self.construction(facts, &class);
            }
            let object = class_key(&c.namespace, written)?;
            if table.objdefined(Some(&object)) {
                let own = self.object_targets(facts, &object, method)?;
                if !own.is_empty() {
                    return Some(Referent::Methods(own));
                }
            }
            table.object_classes(&object)
        };
        let targets = self.method_targets(facts, &classes, method);
        (!targets.is_empty()).then_some(Referent::Methods(targets))
    }

    /// Whether word 1 of command `id` names a method a call may run: what
    /// [`Navigation::method_word`] finds, without listing the definitions,
    /// so that asking it of every command of a file stays cheap.
    pub(crate) fn names_method(
        &self,
        facts: &Facts<'_>,
        id: usize,
        reachable: &mut Reachable,
    ) -> bool {
        let c = &self.model.commands[id];
        let Some(method) = value_at(&c.shapes, 1) else {
            return false;
        };
        if c.dialect != Dialect::Tcl {
            return false;
        }
        let table = facts.classes();
        if let Some(class) = self.own_class(c)
            && is_self(c)
        {
            return table
                .view(&class)
                .methods
                .get(method)
                .is_some_and(|m| m.exported)
                && self.reaches_method(facts, &class, method, reachable);
        }
        if c.target == Target::Signature && command_name(c) == Some("my") {
            return self
                .own_class(c)
                .is_some_and(|class| self.reaches_method(facts, &class, method, reachable));
        }
        if let Some(receiver) = self.model.receiver_class(id) {
            return !table.objdefined(None)
                && table
                    .class(&receiver.namespace, &receiver.name)
                    .is_some_and(|class| self.reaches_method(facts, &class, method, reachable));
        }
        let Some(object) = value_at(&c.shapes, 0).and_then(|w| class_key(&c.namespace, w)) else {
            return false;
        };
        if table.objdefined(Some(&object))
            && self
                .object_targets(facts, &object, method)
                .is_some_and(|own| !own.is_empty())
        {
            return true;
        }
        table
            .object_classes(&object)
            .iter()
            .any(|class| self.reaches_method(facts, class, method, reachable))
    }

    /// Whether an object of `class` or of a visible subclass has a method
    /// `method`; `reachable` keeps each class's names.
    fn reaches_method(
        &self,
        facts: &Facts<'_>,
        class: &str,
        method: &str,
        reachable: &mut Reachable,
    ) -> bool {
        if let Some(names) = reachable.get(class) {
            return names.contains(method);
        }
        let table = facts.classes();
        let mut classes: BTreeSet<String> = BTreeSet::new();
        for start in std::iter::once(class.to_owned()).chain(table.subclasses(class)) {
            classes.extend(table.order(&start));
        }
        let names: HashSet<String> = classes
            .iter()
            .flat_map(|k| table.definitions(k))
            .filter_map(|at| self.class_def(facts, at))
            .flat_map(|(_, def)| def.methods.iter().map(|m| m.name.clone()))
            .collect();
        let found = names.contains(method);
        reachable.insert(class.to_owned(), names);
        found
    }

    /// The definition whose name word is `range`, of a class or of an
    /// object.
    pub(crate) fn method_definition(&self, range: TextRange) -> Option<MethodTarget> {
        let target = |class: &str, m: &MethodDef| MethodTarget {
            class: format!("::{class}"),
            member: member_of(m),
            doc: m.doc.clone(),
            site: Site {
                path: None,
                range: m.word,
            },
        };
        let classes = self.model.classes.iter().map(|c| (&c.name, &c.methods));
        let objects = self
            .model
            .object_methods
            .iter()
            .map(|o| (&o.object, &o.methods));
        classes.chain(objects).find_map(|(name, methods)| {
            let m = methods.iter().find(|m| m.word == range)?;
            Some(target(name, m))
        })
    }

    /// The class of the method whose body holds command `c`.
    fn own_class(&self, c: &Command) -> Option<String> {
        match &self.model.scopes.get(c.scope)?.kind {
            ScopeKind::Method { class, .. } => class.clone(),
            _ => None,
        }
    }

    /// The methods the `oo::objdefine` records give `object` under `method`;
    /// `None` when one of them may do more than add methods, or is of
    /// another object with its tail, or when there is no record to say what
    /// was done to it.
    fn object_targets(
        &self,
        facts: &Facts<'_>,
        object: &str,
        method: &str,
    ) -> Option<Vec<MethodTarget>> {
        let records = facts.classes().object_records(object)?;
        if records.is_empty() {
            return None;
        }
        let mut out = Vec::new();
        for at in records {
            let (path, record) = match (at.file, facts.workspace) {
                (Some(file), Some((workspace, own))) if file != own || !facts.is_current() => {
                    let (path, record) = workspace.object_methods_at(at)?;
                    ((file != own).then(|| path.to_path_buf()), record)
                }
                _ => (None, self.model.object_methods.get(at.index)?),
            };
            if record.opaque || record.object != object {
                return None;
            }
            out.extend(
                record
                    .methods
                    .iter()
                    .filter(|m| m.name == method)
                    .map(|m| MethodTarget {
                        class: format!("::{object}"),
                        member: member_of(m),
                        doc: m.doc.clone(),
                        site: Site {
                            path: path.clone(),
                            range: m.word,
                        },
                    }),
            );
        }
        Some(out)
    }

    /// The constructor `class new` runs: the first of its resolution order,
    /// else the class itself.
    fn construction(&self, facts: &Facts<'_>, class: &str) -> Option<Referent> {
        let targets = facts
            .classes()
            .order(class)
            .into_iter()
            .map(|k| self.constructors_of(facts, &k))
            .find(|targets| !targets.is_empty());
        targets.map(Referent::Methods)
    }

    /// The constructor definitions of `class`, when it has one.
    fn constructors_of(&self, facts: &Facts<'_>, class: &str) -> Vec<MethodTarget> {
        let mut out = Vec::new();
        for at in facts.classes().definitions(class) {
            let Some((path, def)) = self.class_def(facts, at) else {
                continue;
            };
            if !def.constructor.exists() {
                continue;
            }
            for (range, doc) in &def.constructors_at {
                out.push(MethodTarget {
                    class: format!("::{class}"),
                    member: Member {
                        kind: MemberKind::Constructor,
                        name: "constructor".to_owned(),
                        params: param_list(def.constructor.params()),
                    },
                    doc: doc.clone(),
                    site: Site {
                        path: path.clone(),
                        range: *range,
                    },
                });
            }
        }
        out
    }

    /// What `next` or `nextto CLASS` at word 0 of `c` runs, in a method of
    /// a class.
    pub(crate) fn chain_word(
        &self,
        facts: &Facts<'_>,
        c: &Command,
        word: usize,
    ) -> Option<Referent> {
        if word != 0 || c.dialect != Dialect::Tcl || c.target != Target::Signature {
            return None;
        }
        let name = command_name(c)?;
        if !matches!(name, "next" | "nextto") {
            return None;
        }
        let class = self.own_class(c)?;
        let body = &self.model.scopes.get(c.scope)?.body;
        let method = self.method_name(body)?;
        let table = facts.classes();
        let defined_by = |k: &str| -> Vec<MethodTarget> {
            if method == "constructor" {
                self.constructors_of(facts, k)
            } else {
                self.methods_named(facts, k, &method)
            }
        };
        let targets = if name == "nextto" {
            defined_by(&table.class(&c.namespace, value_at(&c.shapes, 1)?)?)
        } else {
            // The class of the object may be any subclass, each with its
            // own order.
            let mut starts = vec![class.clone()];
            starts.extend(table.subclasses(&class));
            let mut out: Vec<MethodTarget> = Vec::new();
            let mut used: Vec<String> = Vec::new();
            for start in starts {
                let order = table.order(&start);
                let after = order.iter().position(|k| *k == class).map(|at| at + 1);
                let found = after.and_then(|at| {
                    order[at..].iter().find_map(|k| {
                        let targets = defined_by(k);
                        (!targets.is_empty()).then_some((k.clone(), targets))
                    })
                });
                if let Some((k, targets)) = found
                    && !used.contains(&k)
                {
                    used.push(k);
                    out.extend(targets);
                }
            }
            out
        };
        (!targets.is_empty()).then_some(Referent::Methods(targets))
    }

    /// The definitions of `method` that `class` itself makes.
    fn methods_named(&self, facts: &Facts<'_>, class: &str, method: &str) -> Vec<MethodTarget> {
        let mut targets = Vec::new();
        for at in facts.classes().definitions(class) {
            let Some((path, def)) = self.class_def(facts, at) else {
                continue;
            };
            for m in def.methods.iter().filter(|m| m.name == method) {
                targets.push(MethodTarget {
                    class: format!("::{class}"),
                    member: member_of(m),
                    doc: m.doc.clone(),
                    site: Site {
                        path: path.clone(),
                        range: m.word,
                    },
                });
            }
        }
        targets
    }

    /// The definitions of the method `method` a call on an object of any of
    /// `classes` may run: those of the first class of each class's
    /// resolution order that defines it, then those of the first class of
    /// each visible subclass's order that defines it, when it is another.
    fn method_targets(
        &self,
        facts: &Facts<'_>,
        classes: &[String],
        method: &str,
    ) -> Vec<MethodTarget> {
        let table = facts.classes();
        let defined_by = |class: &str| self.methods_named(facts, class, method);
        let mut out: Vec<MethodTarget> = Vec::new();
        let mut used: Vec<String> = Vec::new();
        for class in classes {
            let mut hierarchy = vec![class.clone()];
            hierarchy.extend(table.subclasses(class));
            for start in hierarchy {
                let first = table.order(&start).into_iter().find_map(|k| {
                    let targets = defined_by(&k);
                    (!targets.is_empty()).then_some((k, targets))
                });
                if let Some((k, targets)) = first
                    && !used.contains(&k)
                {
                    used.push(k);
                    out.extend(targets);
                }
            }
        }
        out
    }
}

//! The `TclOO` classes and definitions of the model.

use super::params::normalize_namespace;
use super::{Builder, Facts, Unresolved, runs_scripts};
use std::collections::HashMap;

use plume_signatures::{ArgType, BindStatus, Role};
use plume_syntax::{Dialect, SyntaxKind, SyntaxNode, TextRange, WordShape};

use crate::model::{ClassDef, CommandId, MethodDef, ObjectMethods, Target, value_at};
use crate::names::qualify;
use crate::oo;
use crate::summary::doc_comment;

/// A class name written in `namespace`, as the model keys it: fully
/// qualified, leading `::` stripped (a global `C` is `"C"`, `C` written in
/// `::ns` is `"ns::C"`). `None` for a relative name in an unknown namespace.
pub(crate) fn class_key(namespace: &str, literal: &str) -> Option<String> {
    let qualified = if literal.starts_with("::") {
        literal.to_owned()
    } else if namespace.is_empty() {
        return None;
    } else {
        qualify(namespace, literal)
    };
    let key = normalize_namespace(&qualified)
        .trim_start_matches("::")
        .to_owned();
    (!key.is_empty()).then_some(key)
}

impl Builder<'_> {
    /// The `TclOO` definition command a command runs (`oo::define C method
    /// ...`, or `method ...` in a definition script), by its full name, and
    /// whether it goes through `self` (so it defines the class object, not
    /// the class).
    pub(super) fn oo_definition(
        &self,
        dialect: Dialect,
        sig: &str,
        shapes: &[WordShape],
        roles: &[Role],
    ) -> Option<(String, bool)> {
        const SELF: &str = "oo::define::self";
        let (mut current, mut prefix) = match (dialect, sig) {
            (Dialect::Tcl, "oo::define") => (None, "oo::define::"),
            (Dialect::Tcl, "oo::objdefine") => (None, "oo::objdefine::"),
            (Dialect::Tcl, _) => return None,
            (_, SELF) => (Some(SELF.to_owned()), "oo::objdefine::"),
            (_, _) => return Some((sig.to_owned(), false)),
        };
        let mut via_self = current.as_deref() == Some(SELF);
        for (i, role) in roles.iter().enumerate().skip(1) {
            if *role != Role::Subcommand {
                continue;
            }
            let resolved = self.definition_name(prefix, shapes[i].literal.as_deref()?)?;
            if resolved == SELF {
                via_self = true;
                prefix = "oo::objdefine::";
            }
            current = Some(resolved);
        }
        Some((current?, via_self))
    }

    /// The full name of the definition command `word` names among those
    /// under `prefix`: an exact name, else the only one it abbreviates.
    fn definition_name(&self, prefix: &str, word: &str) -> Option<String> {
        let exact = format!("{prefix}{word}");
        if self.registry.get(&exact).is_some() {
            return Some(exact);
        }
        let mut matches = self.registry.names().filter(|name| {
            name.strip_prefix(prefix)
                .is_some_and(|rest| !rest.contains("::") && rest.starts_with(word))
        });
        let first = matches.next()?;
        matches.next().is_none().then(|| first.to_owned())
    }

    /// Record the classes a command creates or defines and the variables it
    /// declares for them.
    pub(super) fn classes_of(&mut self, f: &Facts) {
        self.created_or_defined(f);
        self.unnamed_definitions(f);
        self.unread_definition_scripts(f);
        self.object_definition(f);
        match &f.definition {
            Some((_, true)) => self.self_definition(f),
            Some((definition, false)) => self.class_definition(definition, f),
            None => {}
        }
    }

    /// Record the class an `oo::class create` makes and the one an
    /// `oo::define` names.
    fn created_or_defined(&mut self, f: &Facts) {
        let complete = f.binding.status == BindStatus::Complete;
        // A create or define command whose binding stopped may run any
        // definition.
        if f.ctx.dialect == Dialect::Tcl
            && f.sig.as_deref() == Some("oo::class")
            && f.literal(1) == Some("create")
            && let Some(name) = f.literal(2)
            && let Some(key) = class_key(&f.ctx.namespace, name)
        {
            let created = complete && f.role(1) == Some(&Role::Subcommand);
            let doc = doc_comment(&self.commands[f.id].node);
            let entry = self.class_entry(&key, created);
            if created {
                if entry.created_at.is_empty() {
                    entry.doc = doc;
                }
                if let Some(word) = f.words.get(2) {
                    entry.created_at.push(word.text_range());
                }
                let when = self.runs(f.id);
                self.constructors.create(&key, f.id, when);
            }
            if !complete {
                let entry = self.class_entry(&key, false);
                entry.dynamic.variables = true;
                oo::unreadable(entry);
            }
        }
        if f.ctx.dialect == Dialect::Tcl
            && f.sig.as_deref() == Some("oo::define")
            && let Some(name) = f.literal(1)
            && let Some(key) = class_key(&f.ctx.namespace, name)
        {
            let entry = self.class_entry(&key, false);
            entry.dynamic.variables |= !complete;
            if !complete {
                oo::unreadable(entry);
            }
        }
    }

    /// The record of what `oo::objdefine` gives `object`, written in
    /// `namespace`.
    fn object_entry(&mut self, namespace: &str, object: &str) -> Option<&mut ObjectMethods> {
        let key = class_key(namespace, object)?;
        let at = self.object_methods.iter().position(|o| o.object == key);
        let at = at.unwrap_or_else(|| {
            self.object_methods.push(ObjectMethods {
                object: key,
                methods: Vec::new(),
                opaque: false,
            });
            self.object_methods.len() - 1
        });
        self.object_methods.get_mut(at)
    }

    /// The namespace the `oo::objdefine` command `id` is written in and the
    /// object it names. `reading` is the command being read, whose words
    /// aren't in the model yet.
    fn objdefine_words(&self, id: CommandId, reading: Option<&Facts>) -> Option<(String, String)> {
        let (namespace, shapes) = match reading {
            Some(f) if f.id == id => (&f.ctx.namespace, f.shapes),
            _ => {
                let command = self.commands.get(id)?;
                (&command.namespace, command.shapes.as_slice())
            }
        };
        Some((namespace.clone(), value_at(shapes, 1)?.to_owned()))
    }

    /// Marks the object of the `oo::objdefine` command `id` as one whose
    /// definitions plume can't all read (`reading` as in
    /// [`Builder::objdefine_words`]).
    pub(super) fn opaque_object(&mut self, id: Option<CommandId>, reading: Option<&Facts>) {
        let Some((namespace, object)) = id.and_then(|id| self.objdefine_words(id, reading)) else {
            return;
        };
        if let Some(entry) = self.object_entry(&namespace, &object) {
            entry.opaque = true;
        }
    }

    /// Record what a definition of `oo::objdefine`, as a command or in its
    /// script, gives its object.
    fn object_definition(&mut self, f: &Facts) {
        let unread = f.binding.roles.iter().enumerate().any(|(i, role)| {
            *role == Role::Arg(ArgType::OoObjDefineScript)
                && !f.words[i]
                    .children()
                    .any(|n| n.kind() == SyntaxKind::SCRIPT)
        });
        let of_command = f.ctx.dialect == Dialect::Tcl && f.sig.as_deref() == Some("oo::objdefine");
        if of_command && (unread || f.binding.status != BindStatus::Complete) {
            self.opaque_object(Some(f.id), Some(f));
        }
        let owner = match f.ctx.dialect {
            _ if of_command => Some(f.id),
            Dialect::OoObjDefine => f.ctx.parent,
            _ => None,
        };
        let Some(owner) = owner else { return };
        let Some((definition, false)) = &f.definition else {
            // A command of the script that isn't a definition may run one.
            if f.ctx.dialect == Dialect::OoObjDefine
                && (f.definition.is_some() || runs_scripts(f.binding))
            {
                self.opaque_object(Some(owner), Some(f));
            }
            return;
        };
        let Some((namespace, object)) = self.objdefine_words(owner, Some(f)) else {
            return;
        };
        let start = f
            .binding
            .roles
            .iter()
            .rposition(|r| *r == Role::Subcommand)
            .unwrap_or(0)
            + 1;
        let method = match definition.as_str() {
            "oo::objdefine::method" | "oo::objdefine::forward" => {
                value_at(f.shapes, start).map(|name| {
                    let forward = definition == "oo::objdefine::forward";
                    let params = Self::param_list(f.words, f.shapes, f.binding);
                    MethodDef {
                        name: name.to_owned(),
                        params: if forward { None } else { params },
                        forward,
                        range: self.commands[f.id].node.text_range(),
                        word: f.words.get(start).map_or(
                            self.commands[f.id].node.text_range(),
                            SyntaxNode::text_range,
                        ),
                        doc: doc_comment(&self.commands[f.id].node),
                    }
                })
            }
            "oo::objdefine::export" | "oo::objdefine::unexport" | "oo::objdefine::variable" => {
                return;
            }
            _ => None,
        };
        let Some(entry) = self.object_entry(&namespace, &object) else {
            return;
        };
        match method {
            Some(method) => entry.methods.push(method),
            None => entry.opaque = true,
        }
    }

    /// Record what an `oo::define` or `oo::objdefine` may define without
    /// plume knowing on what.
    fn unnamed_definitions(&mut self, f: &Facts) {
        // A class word that isn't literal may be any class; a relative one
        // outside the global namespace may also be a global class (Tcl
        // looks a command up in the global namespace too).
        let declares = match &f.definition {
            Some((definition, via_self)) => !via_self && definition == "oo::define::variable",
            None => true,
        };
        if f.ctx.dialect == Dialect::Tcl && f.sig.as_deref() == Some("oo::define") {
            match value_at(f.shapes, 1) {
                None => self.unresolved_definitions.push(Unresolved {
                    relative: None,
                    key: None,
                    variables: declares,
                }),
                Some(name) if !name.starts_with("::") && f.ctx.namespace != "::" => {
                    let relative = normalize_namespace(name)
                        .trim_start_matches("::")
                        .to_owned();
                    self.unresolved_definitions.push(Unresolved {
                        relative: Some(relative),
                        key: class_key(&f.ctx.namespace, name),
                        variables: declares,
                    });
                }
                Some(_) => {}
            }
        }
        // The objects `oo::objdefine` defines.
        if f.ctx.dialect == Dialect::Tcl && f.sig.as_deref() == Some("oo::objdefine") {
            match oo::objdefine_object(f.shapes) {
                oo::ObjdefineObject::Literal(object) => {
                    self.objdefined.push(object.to_owned());
                    self.object_entry(&f.ctx.namespace, object);
                }
                oo::ObjdefineObject::Dynamic => self.dynamic_objdefine = true,
                oo::ObjdefineObject::Absent => {}
            }
        }
    }

    /// Record what the definition scripts that aren't read may declare.
    fn unread_definition_scripts(&mut self, f: &Facts) {
        for (i, role) in f.binding.roles.iter().enumerate() {
            if *role == Role::Arg(ArgType::OoDefineScript)
                && let Some(name) = definition_class(f, i)
            {
                // Only a braced script is read; any other may declare
                // anything.
                let unread = !f.words[i]
                    .children()
                    .any(|n| n.kind() == SyntaxKind::SCRIPT);
                let entry = self.class_entry(&name, false);
                entry.dynamic.variables |= unread;
                if unread {
                    oo::unreadable(entry);
                }
            }
        }
    }

    /// `oo::define C self …` defines the class object, as `oo::objdefine
    /// C …` does: its own `new` or `create` may be anything. A
    /// class plume can't name may be any class.
    fn self_definition(&mut self, f: &Facts) {
        let class = match f.ctx.dialect {
            Dialect::Tcl => value_at(f.shapes, 1).map(str::to_owned),
            _ => f.ctx.class.clone(),
        };
        match class {
            Some(class) => {
                if let Some(entry) = self.object_entry(&f.ctx.namespace, &class) {
                    entry.opaque = true;
                }
                self.objdefined.push(class);
            }
            None => self.dynamic_objdefine = true,
        }
    }

    /// Record what the definition command `definition` defines for its
    /// class.
    fn class_definition(&mut self, definition: &str, f: &Facts) {
        let class = match f.ctx.dialect {
            Dialect::Tcl => f
                .literal(1)
                .and_then(|name| class_key(&f.ctx.namespace, name)),
            _ => f.ctx.class.clone(),
        };
        let Some(class) = class else { return };
        // The definition command's arguments follow its word.
        let start = f
            .binding
            .roles
            .iter()
            .rposition(|r| *r == Role::Subcommand)
            .unwrap_or(0)
            + 1;
        if definition == "oo::define::variable" {
            self.declare_variables(&class, start, f);
        } else {
            self.define(&class, definition, start, f);
        }
    }

    /// Record the variables an `oo::define::variable` whose names start at
    /// word `start` declares for `class`.
    fn declare_variables(&mut self, class: &str, start: usize, f: &Facts) {
        let mut names: Vec<(String, TextRange)> = Vec::new();
        let mut dynamic = false;
        for i in start..f.shapes.len() {
            if !matches!(f.role(i), Some(Role::Arg(_))) {
                continue;
            }
            let Some(name) = value_at(f.shapes, i) else {
                dynamic = true;
                continue;
            };
            // A leading `-append`, `-set`, ... is a slot operation.
            if i == start && name.starts_with('-') {
                continue;
            }
            names.push((name.to_owned(), f.words[i].text_range()));
        }
        let entry = self.class_entry(class, false);
        entry
            .variables
            .extend(names.iter().map(|(name, _)| name.clone()));
        entry.variable_words.extend(names);
        entry.dynamic.variables |= dynamic;
    }

    /// Record the method, constructor, superclass, mixin and export
    /// definitions of `class`: the definition command `definition`, whose
    /// arguments start at word `start`.
    fn define(&mut self, class: &str, definition: &str, start: usize, f: &Facts) {
        if !definition.starts_with("oo::define::") {
            // A command of a definition script that isn't a definition runs
            // its own scripts in plain Tcl, where definitions are not seen.
            if f.ctx.dialect == Dialect::OoDefine && runs_scripts(f.binding) {
                oo::unreadable(self.class_entry(class, false));
            }
            return;
        }
        // A definition plume can't read has marked the class already.
        if f.binding.status != BindStatus::Complete {
            return;
        }
        let params = Self::param_list(f.words, f.shapes, f.binding);
        let range = self.commands[f.id].node.text_range();
        let doc = doc_comment(&self.commands[f.id].node);
        // The `oo::class create` or `oo::define` that runs the definition.
        let by = match f.ctx.dialect {
            Dialect::Tcl => f.id,
            _ => f.ctx.parent.unwrap_or(f.id),
        };
        let when = self.runs(by);
        let certain = when == oo::When::Always || self.constructors.only_created_by(class, by);
        let definition = oo::Definition {
            name: definition,
            shapes: f.shapes,
            start,
            namespace: &f.ctx.namespace,
            params,
            range,
            words: f.words,
            doc,
            certain,
        };
        if definition.name == "oo::define::constructor" {
            self.constructors.define(class, by, when, &definition);
            if let Some(word) = start.checked_sub(1).and_then(|i| f.words.get(i)) {
                let at = (word.text_range(), definition.doc.clone());
                self.class_entry(class, false).constructors_at.push(at);
            }
        }
        oo::record(self.class_entry(class, false), &definition);
    }

    /// When command `id` runs.
    fn runs(&self, id: CommandId) -> oo::When {
        let command = &self.commands[id];
        if command.placement.in_proc || command.placement.deferred {
            oo::When::Later
        } else if command.conditional {
            oo::When::Maybe
        } else {
            oo::When::Always
        }
    }

    /// Records the calls that may be an `oo::define` of any class.
    pub(super) fn computed_definitions(&mut self) {
        let calls = self.commands.iter();
        let definitions = calls
            .filter(|c| c.dialect == Dialect::Tcl && c.target == Target::Dynamic)
            .filter(|c| oo::may_define_class(&c.shapes))
            .map(|c| Unresolved {
                relative: None,
                key: None,
                variables: c.shapes[2]
                    .literal
                    .as_deref()
                    .is_some_and(|d| d.contains("variable")),
            });
        self.unresolved_definitions.extend(definitions);
    }

    /// Mark every class an unresolved definition may name as having dynamic
    /// variables (if the definition may declare them), methods and
    /// superclasses.
    pub(super) fn mark_unresolved_definitions(&mut self) {
        if self.unresolved_definitions.is_empty() {
            return;
        }
        // Each class by its full name and by every part after a `::`, so
        // a relative name finds the classes it may name in one lookup.
        let mut by_suffix: HashMap<&str, Vec<usize>> = HashMap::new();
        for (i, class) in self.classes.iter().enumerate() {
            let name = class.name.as_str();
            by_suffix.entry(name).or_default().push(i);
            let bytes = name.as_bytes();
            for at in 0..bytes.len().saturating_sub(1) {
                if bytes[at] == b':' && bytes[at + 1] == b':' {
                    by_suffix.entry(&name[at + 2..]).or_default().push(i);
                }
            }
        }
        let mut named = vec![false; self.classes.len()];
        let mut named_variables = vec![false; self.classes.len()];
        let count = named.len();
        for u in &self.unresolved_definitions {
            let mut mark = |i: usize| {
                named[i] = true;
                named_variables[i] |= u.variables;
            };
            match &u.relative {
                None => (0..count).for_each(&mut mark),
                Some(r) => {
                    for &i in by_suffix.get(r.as_str()).into_iter().flatten() {
                        if u.key.as_ref() != Some(&self.classes[i].name) {
                            mark(i);
                        }
                    }
                }
            }
        }
        for ((class, named), variables) in self.classes.iter_mut().zip(named).zip(named_variables) {
            class.dynamic.variables |= variables;
            if named {
                oo::unreadable(class);
            }
        }
    }

    /// The class named `name`, added if new; `created` marks it created.
    pub(super) fn class_entry(&mut self, name: &str, created: bool) -> &mut ClassDef {
        let i = if let Some(&i) = self.class_ids.get(name) {
            i
        } else {
            self.classes.push(ClassDef::new(name));
            self.class_ids
                .insert(name.to_owned(), self.classes.len() - 1);
            self.classes.len() - 1
        };
        let entry = &mut self.classes[i];
        entry.created |= created;
        entry
    }
}

/// The class a `TclOO` definition script in word `i` defines: the literal of
/// the nearest `Arg(Value)` word before it (`oo::define C {...}`,
/// `oo::class create C {...}`).
pub(super) fn definition_class(f: &Facts, i: usize) -> Option<String> {
    (0..i)
        .rev()
        .find(|&j| f.role(j) == Some(&Role::Arg(ArgType::Value)))
        .and_then(|j| f.literal(j))
        .and_then(|name| class_key(&f.ctx.namespace, name))
}

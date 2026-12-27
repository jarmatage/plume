//! How procs and methods reach into the frames of their callers.

use super::Events;
use super::names::{frames_up, param_value};
use std::collections::{BTreeMap, BTreeSet};

use plume_signatures::{ArgType, Level, SigBody, level};
use plume_syntax::{Dialect, SyntaxKind, SyntaxNode, WordShape, command_words, parse, word_shape};

use crate::model::{
    BodyCommand, Cause, Command, CommandId, Param, ProcDef, ProcId, ProcIndex, Reach, ScopeId,
    ScopeKind, TailCall, Target, VarEventKind, value_at,
};
use crate::names::{namespace_of, var_name_parts};
use crate::shadow::{Shadowed, is_shadowed};
use crate::vars::computes_argument;

/// What [`Events::reaching_calls`] finds.
pub(super) struct Reaches {
    /// [`FileModel::proc_reach`](crate::FileModel::proc_reach).
    pub(super) procs: Vec<Reach>,
    /// [`FileModel::tail_calls`](crate::FileModel::tail_calls).
    pub(super) tail_calls: Vec<(ProcId, TailCall)>,
    /// [`FileModel::method_tail_calls`](crate::FileModel::method_tail_calls).
    pub(super) method_tail_calls: Vec<(CommandId, TailCall)>,
}

/// A call of one of the file's procs.
struct ProcCall {
    /// The scope it runs in, and the command that makes it or holds the script
    /// that does; `None` in a body that opens no scope ([`BodyCommand`]).
    at: Option<(ScopeId, CommandId)>,
    /// The proc whose body makes it.
    caller: Option<ProcId>,
    callee: ProcId,
    computes_argument: bool,
}

impl Events<'_> {
    /// Calls of the file's procs that reach into the calling scope by
    /// names the call doesn't show make it abstain: `foreach v {Args
    /// statics} {upvar $v $v}`, `uplevel 1 {set x 1}`, or `upvar 1 $n v`
    /// called with a computed name. A name passed as a bare word is a
    /// possible write already, and a braced script a possible script.
    ///
    /// A lambda that reaches out at all makes the scope it's written in
    /// abstain: that's taken to be where it runs, and its arguments aren't
    /// followed.
    ///
    /// The commands of a possible script count as the scope's that holds
    /// it: its `upvar`s and `uplevel`s, and its calls of the file's procs.
    ///
    /// Returns each proc's reach, through the file's own calls, and the
    /// tail calls of proc and method bodies. `word_bodies` are the file's
    /// ([`Events::word_bodies`]).
    pub(super) fn reaching_calls(
        &mut self,
        owners: &[Option<CommandId>],
        word_bodies: &[BodyCommand],
    ) -> Reaches {
        let model = self.model;
        let mut reach = self.computed_bodies();
        let own = model.commands.iter().enumerate().map(|(id, c)| {
            let words = (c.words.as_slice(), c.shapes.as_slice());
            (c.scope, words, self.model.commands[id].path.as_slice(), id)
        });
        let possible = self.possible_commands.iter().map(|c| {
            let words = (c.words.as_slice(), c.shapes.as_slice());
            let scope = model.commands[c.holder].scope;
            (scope, words, c.path.as_slice(), c.holder)
        });
        let mut tails: Vec<(ProcId, TailCall)> = Vec::new();
        let mut method_tails: Vec<(CommandId, TailCall)> = Vec::new();
        let mut direct: Vec<(ScopeId, Reach)> = Vec::new();
        for (scope, (words, shapes), path, holder) in own.chain(possible) {
            let namespace = &model.commands[holder].namespace;
            match self.direct_reach(self.params_of(scope), words, shapes, path, namespace) {
                Direct::Nothing => {}
                Direct::Reach(up) => direct.push((scope, up)),
                Direct::Tail(call) => match model.scopes[scope].kind {
                    ScopeKind::Proc(p) => tails.push((p, call)),
                    ScopeKind::Method { .. } => method_tails.push((holder, call)),
                    // What it runs may be anything.
                    ScopeKind::Lambda => direct.push((scope, Reach::up(1))),
                    _ => {}
                },
            }
        }
        for c in word_bodies {
            let params = model.procs[c.proc].params.as_deref().unwrap_or_default();
            match self.direct_reach(params, &c.words, &c.shapes, &c.path, &c.namespace) {
                Direct::Nothing => {}
                Direct::Reach(up) => {
                    reach[c.proc].merge(up);
                }
                Direct::Tail(call) => tails.push((c.proc, call)),
            }
        }
        for (scope, up) in direct {
            match model.scopes[scope].kind {
                ScopeKind::Proc(p) => {
                    reach[p].merge(up);
                }
                ScopeKind::Lambda => {
                    let Some(owner) = owners.get(scope).copied().flatten() else {
                        continue;
                    };
                    let outer = model.commands[owner].scope;
                    self.dynamic(outer, true, true, Cause::Command(owner));
                    if let ScopeKind::Proc(p) = model.scopes[outer].kind {
                        reach[p].merge(Reach::up(up.through_call(false).levels));
                    }
                }
                _ => {}
            }
        }
        let calls = self.proc_calls(word_bodies);
        let procs = ProcIndex::new(&model.procs);
        let tail_targets: Vec<(ProcId, ProcId, bool)> = tails
            .iter()
            .filter_map(|(p, call)| {
                let q = procs.resolve(&call.namespace, &call.name)?;
                Some((*p, q, call.passes_params))
            })
            .collect();
        // A callee that reaches further than its caller reaches the
        // caller's callers.
        let mut changed = true;
        while changed {
            changed = false;
            for call in &calls {
                if let Some(p) = call.caller {
                    let up = reach[call.callee].through_call(call.computes_argument);
                    changed |= reach[p].merge(up);
                }
            }
            for &(p, q, passes_params) in &tail_targets {
                let up = reach[q].through_tail_call(passes_params);
                changed |= reach[p].merge(up);
            }
        }
        for call in calls {
            if let Some((scope, id)) = call.at
                && reach[call.callee].reaches(call.computes_argument)
            {
                self.dynamic(scope, true, true, Cause::Command(id));
            }
        }
        Reaches {
            procs: reach,
            tail_calls: tails,
            method_tail_calls: method_tails,
        }
    }

    /// The reach of each proc by its body word alone: a computed one may hold
    /// an `uplevel`, as the script of an `eval` may.
    fn computed_bodies(&self) -> Vec<Reach> {
        let reach_of = |def: &ProcDef| {
            let c = &self.model.commands[def.command];
            let computed = def.scope.is_none()
                && c.target == Target::Signature
                && c.path == ["proc"]
                && c.shapes.len() == 4
                && value_at(&c.shapes, 3).is_none();
            Reach::up(u8::from(computed))
        };
        self.model.procs.iter().map(reach_of).collect()
    }

    /// The commands of the proc bodies that are a literal word without
    /// braces ([`FileModel::word_bodies`](crate::FileModel::word_bodies)).
    pub(super) fn word_bodies(&self) -> Vec<BodyCommand> {
        let mut bodies = Vec::new();
        for (proc, def) in self.model.procs.iter().enumerate() {
            let c = &self.model.commands[def.command];
            let body = c
                .words
                .get(3)
                .filter(|w| w.kind() != SyntaxKind::BRACED_WORD);
            if def.scope.is_some() || body.is_none() || c.target != Target::Signature {
                continue;
            }
            let Some(text) = value_at(&c.shapes, 3) else {
                continue;
            };
            let namespace = def.qualified.as_deref().map(namespace_of);
            let classifier = Shadowed {
                registry: self.registry,
                shadow: self.shadow,
            };
            let script = parse(text, &classifier).syntax_node();
            for command in script
                .children()
                .filter(|n| n.kind() == SyntaxKind::COMMAND)
            {
                let words = command_words(&command);
                let shapes: Vec<WordShape> = words.iter().map(word_shape).collect();
                let path = value_at(&shapes, 0)
                    .filter(|name| !is_shadowed(self.shadow, Dialect::Tcl, name))
                    .and_then(|_| self.registry.bind(Dialect::Tcl, &shapes))
                    .map(|b| self.registry.command_path(Dialect::Tcl, &shapes, &b));
                bodies.push(BodyCommand {
                    proc,
                    namespace: namespace.clone().unwrap_or_default(),
                    words,
                    shapes,
                    path: path.unwrap_or_default(),
                });
            }
        }
        bodies
    }

    /// The known parameters of scope `s`.
    fn params_of(&self, s: ScopeId) -> &[Param] {
        self.model.scopes[s].params.as_deref().unwrap_or_default()
    }

    /// The calls of the file's procs. A command of a possible script calls
    /// the proc its name resolves to from the holder's namespace.
    fn proc_calls(&self, word_bodies: &[BodyCommand]) -> Vec<ProcCall> {
        let model = self.model;
        let of_scope = |id: CommandId, callee: ProcId, shapes: &[WordShape]| {
            let scope = model.commands[id].scope;
            ProcCall {
                at: Some((scope, id)),
                caller: match model.scopes[scope].kind {
                    ScopeKind::Proc(p) => Some(p),
                    _ => None,
                },
                callee,
                computes_argument: computes_argument(shapes),
            }
        };
        let mut calls: Vec<ProcCall> = model
            .commands
            .iter()
            .enumerate()
            .filter_map(|(id, c)| match c.target {
                Target::Proc(q) => Some(of_scope(id, q, &c.shapes)),
                _ => None,
            })
            .collect();
        let procs = ProcIndex::new(&model.procs);
        calls.extend(self.possible_commands.iter().filter_map(|c| {
            let name = value_at(&c.shapes, 0).filter(|_| c.path.is_empty())?;
            let q = procs.resolve(&model.commands[c.holder].namespace, name)?;
            Some(of_scope(c.holder, q, &c.shapes))
        }));
        calls.extend(word_bodies.iter().filter_map(|c| {
            let name = value_at(&c.shapes, 0).filter(|_| c.path.is_empty())?;
            Some(ProcCall {
                at: None,
                caller: Some(c.proc),
                callee: procs.resolve(&c.namespace, name)?,
                computes_argument: computes_argument(&c.shapes),
            })
        }));
        calls
    }

    /// The literal names the file's `upvar`s link from a caller's frame
    /// ([`FileModel::linked_from_callers`]), those of possible scripts
    /// included.
    pub(super) fn linked_from_callers(&self) -> BTreeSet<String> {
        let model = self.model;
        let own = model.commands.iter().enumerate().map(|(id, c)| {
            let words = (c.words.as_slice(), c.shapes.as_slice());
            (c.scope, words, self.model.commands[id].path.as_slice(), id)
        });
        let possible = self.possible_commands.iter().map(|c| {
            let words = (c.words.as_slice(), c.shapes.as_slice());
            let scope = model.commands[c.holder].scope;
            (scope, words, c.path.as_slice(), c.holder)
        });
        let mut names = BTreeSet::new();
        for (_, (words, shapes), path, _) in own.chain(possible) {
            // `upvar #0` links a global, not a caller's variable.
            if path != ["upvar"] || frames_up(shapes, true).0 == 0 {
                continue;
            }
            // `upvar ?level? other local ...`: the parity tells.
            let first = 1 + words.len().saturating_sub(1) % 2;
            let others = shapes.iter().skip(first).step_by(2);
            names.extend(
                others
                    .filter_map(|s| s.literal.as_deref())
                    .map(|name| name.split('(').next().unwrap_or(name).to_owned()),
            );
        }
        names
    }

    /// The classes with a method that reaches its caller, and those with a
    /// constructor that does, each with the most frames up one does
    /// ([`FileModel::reaching_methods`](crate::FileModel::reaching_methods)
    /// and `reaching_constructors`).
    pub(super) fn reaching_methods(&self) -> (BTreeMap<String, u8>, BTreeMap<String, u8>) {
        let model = self.model;
        let own = model
            .commands
            .iter()
            .enumerate()
            .map(|(id, c)| (id, c.words.as_slice(), &c.shapes, c.path.as_slice()));
        let possible = self
            .possible_commands
            .iter()
            .map(|c| (c.holder, c.words.as_slice(), &c.shapes, c.path.as_slice()));
        let mut reaching = BTreeMap::new();
        let mut constructors = BTreeMap::new();
        for (holder, words, shapes, path) in own.chain(possible) {
            let at = &model.commands[holder];
            // What an `eval` of literal words runs is read as the method's
            // own code, and `my` and `next` run methods of the same hierarchy.
            let tail = path == ["tailcall"]
                && !matches!(
                    shapes.get(1).and_then(|s| s.literal.as_deref()),
                    Some("my" | "next" | "nextto")
                );
            if at.placement.foreign
                || !(tail || matches!(path, [p] if p == "upvar" || p == "uplevel" || p == "eval"))
            {
                continue;
            }
            let (class, constructor) = match &model.scopes[at.scope].kind {
                ScopeKind::Method { class, constructor } => {
                    (class.clone().unwrap_or_default(), *constructor)
                }
                // A proc's own body is not a method's; anything else in a
                // body may be in a method's.
                ScopeKind::Proc(_) | ScopeKind::Global => continue,
                _ if at.placement.in_proc => (String::new(), false),
                _ => continue,
            };
            let params = self.params_of(at.scope);
            let levels = match self.direct_reach(params, words, shapes, path, &at.namespace) {
                Direct::Nothing => continue,
                Direct::Reach(up) => up.levels.max(1),
                Direct::Tail(_) => 1,
            };
            if constructor {
                let most = constructors.entry(class.clone()).or_insert(0);
                *most = levels.max(*most);
            }
            let most = reaching.entry(class).or_insert(0);
            *most = levels.max(*most);
        }
        (reaching, constructors)
    }

    /// The names a method body sets one frame up or more, and a proc body two
    /// or more, where they are literal
    /// ([`FileModel::set_in_callers`](crate::FileModel::set_in_callers)).
    pub(super) fn set_in_callers(&self, owners: &[Option<CommandId>]) -> BTreeSet<String> {
        let model = self.model;
        // The commands that set variables of callers.
        let sets = |id: CommandId| {
            let c = &model.commands[id];
            let (up, first) = match c.path.as_slice() {
                [p] if p == "upvar" || p == "uplevel" => frames_up(&c.shapes, p == "upvar"),
                _ => return None,
            };
            let from = match model.scopes[c.scope].kind {
                ScopeKind::Method { .. } => 1,
                ScopeKind::Proc(_) => 2,
                _ => return None,
            };
            (up >= from).then_some((c, first))
        };
        let mut names = BTreeSet::new();
        let mut add = |literal: Option<&str>| {
            names.extend(literal.and_then(var_name_parts).map(|(name, _)| name));
        };
        for (c, first) in (0..model.commands.len()).filter_map(sets) {
            if c.path == ["upvar"] {
                let others = c.shapes.iter().skip(first).step_by(2);
                others.for_each(|s| add(s.value()));
            } else {
                add(self.written_by_words(c, first));
            }
        }
        // What `uplevel 1 {...}` sets is in the scope its script opens.
        let callers: Vec<bool> = owners
            .iter()
            .map(|owner| owner.is_some_and(|id| sets(id).is_some()))
            .collect();
        for event in &self.found {
            let written = matches!(
                event.kind,
                VarEventKind::Write { .. } | VarEventKind::Link | VarEventKind::PossibleWrite
            );
            if written && callers.get(event.scope) == Some(&true) {
                names.insert(event.name.clone());
            }
        }
        names
    }

    /// The variable that the script words of the `uplevel` `c`, from word
    /// `first` on, set: `uplevel 1 set v 1` or `uplevel 1 [list set v 1]`.
    fn written_by_words<'c>(&'c self, c: &'c Command, first: usize) -> Option<&'c str> {
        let shapes = match c.words.get(first..)? {
            [word] => {
                let list = word
                    .children()
                    .find(|n| n.kind() == SyntaxKind::CMD_SUBST)?
                    .children()
                    .find(|n| n.kind() == SyntaxKind::SCRIPT)?
                    .children()
                    .find(|n| n.kind() == SyntaxKind::COMMAND)?;
                let list = &self.model.commands[self.model.command_at(&list)?];
                (list.path == ["list"]).then(|| list.shapes.get(1..))??
            }
            _ => c.shapes.get(first..)?,
        };
        match value_at(shapes, 0)?.trim_start_matches("::") {
            "set" | "append" | "lappend" | "incr" => value_at(shapes, 1),
            "array" | "dict" if value_at(shapes, 1) == Some("set") => value_at(shapes, 2),
            _ => None,
        }
    }

    /// How a command of a body with the parameters `params`, with these words
    /// and command path, reaches into the callers of the body's proc: an `upvar` or `uplevel` that
    /// leaves the scope, an `eval` of a script plume can't read, which may
    /// hold one, or a `tailcall`, which runs its command in the caller's
    /// frame.
    fn direct_reach(
        &self,
        params: &[Param],
        words: &[SyntaxNode],
        shapes: &[WordShape],
        path: &[String],
        namespace: &str,
    ) -> Direct {
        match path {
            [p] if p == "upvar" || p == "uplevel" => {
                let upvar = p == "upvar";
                let (up, first) = frames_up(shapes, upvar);
                if up == 0 {
                    return Direct::Nothing;
                }
                // `upvar`'s other variables, or `uplevel`'s script words.
                let step = if upvar { 2 } else { 1 };
                let named: Vec<&SyntaxNode> = words.iter().skip(first).step_by(step).collect();
                let by_param = up == 1
                    && !named.is_empty()
                    && (upvar || named.len() == 1)
                    && named.iter().all(|w| param_value(w, params));
                Direct::Reach(if by_param {
                    by_params(!upvar)
                } else {
                    Reach::up(up)
                })
            }
            [p] if p == "eval" => {
                if shapes.iter().all(|s| s.value().is_some()) {
                    Direct::Nothing
                } else {
                    Direct::Reach(eval_reach(words, params))
                }
            }
            [p] if p == "tailcall" => self.tail_reach(words, shapes, params, namespace),
            _ => Direct::Nothing,
        }
    }

    /// [`Events::direct_reach`] of a `tailcall`.
    fn tail_reach(
        &self,
        words: &[SyntaxNode],
        shapes: &[WordShape],
        params: &[Param],
        namespace: &str,
    ) -> Direct {
        let (Some(words), Some(shapes)) = (words.get(1..), shapes.get(1..)) else {
            return Direct::Nothing;
        };
        let Some(first) = shapes.first() else {
            return Direct::Nothing;
        };
        let computed = |s: &WordShape| s.value().is_none();
        let Some(name) = first.value() else {
            // The command it runs is in the call when parameters hold it.
            let passed = words
                .iter()
                .zip(shapes)
                .all(|(w, s)| !computed(s) || param_value(w, params));
            return Direct::Reach(if passed {
                by_params(true)
            } else {
                Reach::up(1)
            });
        };
        let bundled = self
            .registry
            .is_bundled(name.strip_prefix("::").unwrap_or(name))
            && !is_shadowed(self.shadow, Dialect::Tcl, name);
        if !bundled {
            return Direct::Tail(TailCall {
                name: name.to_owned(),
                namespace: namespace.to_owned(),
                passes_params: words.iter().skip(1).all(|w| param_value(w, params)),
            });
        }
        let Some(binding) = self.registry.bind(Dialect::Tcl, shapes) else {
            return Direct::Reach(Reach::up(1));
        };
        let path = self.registry.command_path(Dialect::Tcl, shapes, &binding);
        let path: Vec<&str> = path.iter().map(String::as_str).collect();
        match path.as_slice() {
            ["upvar" | "uplevel"] => {
                // One frame further than written, and the global one stays.
                let level = shapes
                    .get(1)
                    .and_then(|s| s.literal.as_deref())
                    .and_then(level);
                if level == Some(Level::Absolute(0)) {
                    return Direct::Nothing;
                }
                let (up, _) = frames_up(shapes, path == ["upvar"]);
                Direct::Reach(Reach::up(up.saturating_add(1)))
            }
            ["eval"] => Direct::Reach(eval_reach(words, params)),
            // Their signatures don't say that they run or read text there.
            ["source" | "subst"] => Direct::Reach(Reach::up(1)),
            path if self.uses_the_frame(path) => Direct::Reach(Reach::up(1)),
            _ => Direct::Nothing,
        }
    }

    /// Whether the bundled command at `path` may read or write variables of
    /// the frame it runs in, or run code there, as its signature says.
    fn uses_the_frame(&self, path: &[&str]) -> bool {
        let uses = |ty: &ArgType| {
            matches!(
                ty,
                ArgType::Script(_)
                    | ArgType::Expr
                    | ArgType::Var(_)
                    | ArgType::VarList(_)
                    | ArgType::Lambda
                    | ArgType::SwitchArms
            )
        };
        match self.signature(path).map(|s| &s.body) {
            Some(SigBody::Forms(forms)) => forms.iter().any(|form| {
                form.args.iter().any(|a| uses(&a.ty))
                    || form
                        .options
                        .iter()
                        .any(|o| o.value.as_ref().is_some_and(uses))
            }),
            _ => true,
        }
    }
}

/// What one command does to its callers' frames ([`Events::direct_reach`]).
enum Direct {
    Nothing,
    Reach(Reach),
    /// The reach of the command it runs in the caller's place.
    Tail(TailCall),
}

/// The reach of a proc that uses its parameters' values one frame up, as
/// scripts or only as names.
fn by_params(scripts: bool) -> Reach {
    Reach {
        levels: 0,
        by_args: true,
        by_script: scripts,
    }
}

/// The reach of an `eval` with these words.
fn eval_reach(words: &[SyntaxNode], params: &[Param]) -> Reach {
    match words {
        [_, script] if param_value(script, params) => by_params(true),
        _ => Reach::up(1),
    }
}

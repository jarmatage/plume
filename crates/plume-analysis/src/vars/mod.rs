//! Variable events, links, and the scope flags that make rules abstain.
//!
//! Every command of the file adds the events of its words to its own scope:
//! reads of `$name` substitutions, the variables its signature reads,
//! writes, links or names, possible writes for calls plume can't see into,
//! and mentions of names that may be used in ways plume can't follow. The
//! commands of `TclOO` definition scripts make none (the method bodies they
//! hold do).
//!
//! Commands that plume found in a script that turned out to be data passed
//! to one of the file's procs (see `resolve_targets` in `build/mod.rs`) only
//! mention and possibly write: the proc may run that script anywhere, or
//! never. A braced argument of a command plume can't see into is parsed as
//! such a script too (see [`Events::possible_script`]).

mod falls;
mod names;
mod possible;
mod reach;

use names::{
    Named, as_data, braced_names, data_commands, in_structure, links, list_is_literal, list_names,
    name_literal, subst_name, var_name, writes,
};
pub(crate) use names::{computes_argument, keyed_base, var_list_names};
use possible::{readable_arms, readable_script};
use std::collections::{BTreeSet, HashSet};

use plume_signatures::{
    ArgType, Arity, BindStatus, Binding, CommandSig, Registry, Role, ScriptContext, SigBody,
    VarAccess, VarRef,
};
use plume_syntax::{
    Dialect, SyntaxElement, SyntaxKind, SyntaxNode, TextRange, WalkEvent, WordShape,
};

use crate::build::never_run_text;
use crate::model::{
    Cause, CommandId, FileModel, Guard, PossibleCommand, PossibleScript, ScopeId, ScopeKind,
    Target, VarEvent, VarEventKind, VarShape,
};
use crate::names::{is_identifier, var_name_parts};
use crate::shadow::Shadow;

/// Commands whose writes assign a value the code is expected to read back.
const ASSIGNING: &[&[&str]] = &[
    &["set"],
    &["append"],
    &["lappend"],
    &["incr"],
    &["lset"],
    &["array", "set"],
    &["dict", "set"],
    &["dict", "unset"],
    &["dict", "append"],
    &["dict", "lappend"],
    &["dict", "incr"],
];

/// Commands that set their variables only when the input matches.
const MATCHING: &[&[&str]] = &[&["regexp"], &["scan"], &["binary", "scan"]];

/// Add the variable events, the dynamic flags and the guarded ranges to a
/// model whose commands, scopes and procs are built. `owners` holds, for
/// each scope, the command whose word opened it, and `parents`, for each
/// command, the one whose word holds its script, and whether that script is a
/// command substitution.
pub(crate) fn add_events(
    model: &mut FileModel,
    registry: &Registry,
    shadow: &Shadow,
    owners: &[Option<CommandId>],
    parents: &[(Option<CommandId>, bool)],
) {
    let mut cx = Events {
        model: &*model,
        registry,
        shadow,
        found: Vec::new(),
        qualified: Vec::new(),
        flags: vec![Flags::default(); model.scopes.len()],
        possible_scripts: Vec::new(),
        possible_commands: Vec::new(),
        reconfigured: BTreeSet::new(),
    };
    cx.params(owners);
    let data = data_commands(cx.model, parents);
    for (id, &is_data) in data.iter().enumerate() {
        let start = (cx.found.len(), cx.qualified.len());
        cx.command(id);
        if is_data {
            let own = cx.found[start.0..].iter_mut();
            for event in own.chain(&mut cx.qualified[start.1..]) {
                as_data(event);
            }
        }
    }
    cx.branch_writes();
    cx.scope_flags();
    let word_bodies = cx.word_bodies();
    let reaches = cx.reaching_calls(owners, &word_bodies);
    let (reaching_methods, reaching_constructors) = cx.reaching_methods();
    let set_in_callers = cx.set_in_callers(owners);
    let linked_from_callers = cx.linked_from_callers();
    let Events {
        found: mut events,
        mut qualified,
        flags,
        possible_scripts,
        possible_commands,
        reconfigured,
        ..
    } = cx;
    events.sort_by_key(|e| e.range.start());
    qualified.sort_by_key(|e| e.range.start());
    for (scope, f) in model.scopes.iter_mut().zip(flags) {
        scope.dynamic_writes = f.writes;
        scope.dynamic_reads = f.reads;
        scope.class_dependent |= f.class_dependent;
        scope.guarded = f.guarded;
    }
    model.events = events;
    model.qualified_events = qualified;
    model.possible_scripts = possible_scripts;
    model.possible_commands = possible_commands;
    model.reconfigured.extend(reconfigured);
    model.proc_reach = reaches.procs;
    model.tail_calls = reaches.tail_calls;
    model.method_tail_calls = reaches.method_tail_calls;
    model.word_bodies = word_bodies;
    model.reaching_methods = reaching_methods;
    model.reaching_constructors = reaching_constructors;
    model.set_in_callers = set_in_callers;
    model.linked_from_callers = linked_from_callers;
}

#[derive(Debug, Clone, Default)]
struct Flags {
    writes: Option<Cause>,
    reads: Option<Cause>,
    class_dependent: bool,
    guarded: Vec<Guard>,
}

/// A signature command's words, as [`Events::abstains`] reads them.
#[derive(Clone, Copy)]
struct Call<'x> {
    words: &'x [SyntaxNode],
    shapes: &'x [WordShape],
    binding: &'x Binding,
}

struct Events<'a> {
    model: &'a FileModel,
    registry: &'a Registry,
    shadow: &'a Shadow,
    found: Vec<VarEvent>,
    /// [`FileModel::qualified_events`].
    qualified: Vec<VarEvent>,
    flags: Vec<Flags>,
    /// Every script [`Events::parse_possible`] parsed.
    possible_scripts: Vec<PossibleScript>,
    /// The commands of those scripts ([`FileModel::possible_commands`]).
    possible_commands: Vec<PossibleCommand>,
    /// The ensembles the commands of those scripts reconfigure.
    reconfigured: BTreeSet<String>,
}

impl Events<'_> {
    fn push(
        &mut self,
        command: CommandId,
        name: String,
        kind: VarEventKind,
        shape: VarShape,
        range: TextRange,
    ) {
        self.push_full(command, name, kind, shape, range, true);
    }

    fn push_full(
        &mut self,
        command: CommandId,
        name: String,
        kind: VarEventKind,
        shape: VarShape,
        range: TextRange,
        definite: bool,
    ) {
        // No name of a scope has a `::`.
        let events = if name.starts_with("::") {
            &mut self.qualified
        } else {
            &mut self.found
        };
        events.push(VarEvent {
            scope: self.model.commands[command].scope,
            name,
            kind,
            shape,
            range,
            command,
            definite,
            guessed: false,
        });
    }

    /// [`Events::push`] for a word plume only guesses names a variable.
    fn push_guess(
        &mut self,
        command: CommandId,
        name: String,
        kind: VarEventKind,
        shape: VarShape,
        range: TextRange,
    ) {
        let start = (self.found.len(), self.qualified.len());
        self.push(command, name, kind, shape, range);
        let own = self.found[start.0..].iter_mut();
        for event in own.chain(&mut self.qualified[start.1..]) {
            event.guessed = true;
        }
    }

    fn dynamic(&mut self, scope: ScopeId, writes: bool, reads: bool, cause: Cause) {
        let f = &mut self.flags[scope];
        let first = |known: Option<Cause>| Some(known.map_or(cause, |known| known.min(cause)));
        if writes {
            f.writes = first(f.writes);
        }
        if reads {
            f.reads = first(f.reads);
        }
    }

    /// One `Param` event per parameter of each proc-like scope.
    fn params(&mut self, owners: &[Option<CommandId>]) {
        for (s, scope) in self.model.scopes.iter().enumerate() {
            if !self.model.is_proc_like(s) {
                continue;
            }
            let (Some(params), Some(owner)) = (&scope.params, owners.get(s).copied().flatten())
            else {
                continue;
            };
            for p in params {
                self.found.push(VarEvent {
                    scope: s,
                    name: p.name.clone(),
                    kind: VarEventKind::Param,
                    shape: VarShape::Neutral,
                    range: p.range,
                    command: owner,
                    definite: true,
                    guessed: false,
                });
            }
        }
    }

    fn command(&mut self, id: CommandId) {
        let model = self.model;
        let c = &model.commands[id];
        if c.dialect != Dialect::Tcl {
            return;
        }
        let path = &self.model.commands[id].path;
        let signature = c.target == Target::Signature;
        let binding = c
            .binding
            .as_ref()
            .filter(|b| b.status == BindStatus::Complete);
        for (i, word) in c.words.iter().enumerate() {
            if binding
                .and_then(|b| b.roles.get(i))
                .is_some_and(|role| never_run_text(word, role).is_some())
            {
                continue;
            }
            if !c.shapes[i].has_no_parts() {
                self.substitutions(id, word, signature);
            }
            if let Some(b) = binding {
                let role = b.roles.get(i).unwrap_or(&Role::Unbound);
                self.role(id, i, role, path);
            }
        }
        if binding.is_none() {
            self.possible_writes(id);
        }
        if signature {
            self.command_flags(id, path);
        }
    }

    /// The reads of the `$name` substitutions in a word, and the mentions of
    /// the `$name`s in its braced text. Nested scripts are commands of their
    /// own.
    fn substitutions(&mut self, id: CommandId, word: &SyntaxNode, signature: bool) {
        let mut walk = word.preorder_with_tokens();
        while let Some(event) = walk.next() {
            let WalkEvent::Enter(element) = event else {
                continue;
            };
            match element {
                SyntaxElement::Node(node) if node.kind() == SyntaxKind::SCRIPT => {
                    walk.skip_subtree();
                }
                SyntaxElement::Node(node) if node.kind() == SyntaxKind::VAR_SUBST => {
                    let Some((name, element)) = subst_name(&node) else {
                        continue;
                    };
                    // A command plume didn't bind has no expressions or
                    // lists: one the parser read anyway holds data.
                    let kind = if signature || !in_structure(&node, word) {
                        VarEventKind::Read
                    } else {
                        VarEventKind::Mention
                    };
                    let shape = match (kind, element) {
                        (VarEventKind::Mention, _) => VarShape::Neutral,
                        (_, true) => VarShape::Element,
                        (_, false) => VarShape::Scalar,
                    };
                    self.push(id, name, kind, shape, node.text_range());
                }
                SyntaxElement::Token(token) if token.kind() == SyntaxKind::BRACED_TEXT => {
                    for (name, range) in braced_names(token.text(), token.text_range().start()) {
                        self.push(id, name, VarEventKind::Mention, VarShape::Neutral, range);
                    }
                }
                _ => {}
            }
        }
    }

    /// The events of word `i` of a complete signature binding.
    fn role(&mut self, id: CommandId, i: usize, role: &Role, path: &[String]) {
        let c = &self.model.commands[id];
        let word = &c.words[i];
        let literal = c.shapes[i].literal.as_deref();
        let first = path.first().map(String::as_str);
        // `my variable a b` links; any other `my` or `next` call runs a
        // method that may set the caller's variables by name.
        if matches!(first, Some("my" | "next")) && i >= 1 {
            let declares = first == Some("my")
                && c.shapes.get(1).and_then(|s| s.literal.as_deref()) == Some("variable");
            if i == 1 && first == Some("my") {
                return;
            }
            if !declares {
                self.unseen_word(id, i);
            } else if let Some((name, false)) = literal.and_then(var_name_parts) {
                self.push(
                    id,
                    name,
                    VarEventKind::Link,
                    VarShape::Neutral,
                    word.text_range(),
                );
            }
            return;
        }
        match role {
            Role::Arg(ArgType::Var(r)) | Role::OptionValue(ArgType::Var(r)) => {
                self.var_word(id, i, *r, path);
            }
            Role::Arg(ArgType::VarList(_)) | Role::OptionValue(ArgType::VarList(_)) => {
                self.var_list_word(id, i);
            }
            role if role.is_data() => {
                if let Some(name) = name_literal(word, &c.shapes[i]).filter(|l| is_identifier(l)) {
                    self.push_guess(
                        id,
                        name.to_owned(),
                        VarEventKind::Mention,
                        VarShape::Neutral,
                        word.text_range(),
                    );
                }
            }
            _ => {}
        }
    }

    /// The event of a `Var` word.
    fn var_word(&mut self, id: CommandId, i: usize, r: VarRef, path: &[String]) {
        let c = &self.model.commands[id];
        let range = c.words[i].text_range();
        let path: Vec<&str> = path.iter().map(String::as_str).collect();
        let (name, element) = match var_name(&path, &c.words[i], &c.shapes[i]) {
            Named::Local(name, element) | Named::Qualified(name, element) => (name, element),
            // A dynamic name's flags are `abstains`'.
            Named::NotLocal | Named::Dynamic => return,
        };
        let links = links(&path);
        let assignment = ASSIGNING.contains(&path.as_slice());
        let definite = !MATCHING.contains(&path.as_slice());
        // The commands that fail on a scalar (`array exists`, `size`,
        // `names`, `get` and `unset` accept one).
        let array = matches!(
            path.as_slice(),
            [
                "array",
                "anymore" | "donesearch" | "nextelement" | "set" | "startsearch" | "statistics"
            ] | ["parray"]
                | ["file", "lstat" | "stat"]
        );
        let kinds: &[VarEventKind] = if links {
            &[VarEventKind::Link]
        } else if path == ["unset"] || (path == ["array", "unset"] && i + 1 == c.words.len()) {
            // `array unset a` without a pattern deletes the variable.
            &[VarEventKind::Unset]
        } else if path == ["info", "exists"] {
            &[VarEventKind::Exists]
        } else {
            match (r.access, r.creates) {
                (VarAccess::Read, _) => &[VarEventKind::Read],
                (VarAccess::Write, _) | (VarAccess::ReadWrite, true) => {
                    &[VarEventKind::Write { assignment: false }]
                }
                (VarAccess::ReadWrite, false) => &[
                    VarEventKind::Read,
                    VarEventKind::Write { assignment: false },
                ],
                (VarAccess::Name, true) => &[VarEventKind::Link],
                (VarAccess::Name, false) => &[VarEventKind::Mention],
            }
        };
        for &kind in kinds {
            let kind = match kind {
                VarEventKind::Write { .. } => VarEventKind::Write { assignment },
                other => other,
            };
            let shape = if array {
                VarShape::Array
            } else if matches!(
                kind,
                VarEventKind::Link
                    | VarEventKind::Unset
                    | VarEventKind::Exists
                    | VarEventKind::Mention
            ) {
                VarShape::Neutral
            } else if element {
                VarShape::Element
            } else {
                VarShape::Scalar
            };
            let definite = definite || !matches!(kind, VarEventKind::Write { .. });
            self.push_full(id, name.clone(), kind, shape, range, definite);
        }
        // `[incr n]` returns the value it assigns, so the code uses it.
        if assignment && self.result_used(&c.node) {
            self.push(id, name, VarEventKind::Mention, VarShape::Neutral, range);
        }
    }

    /// The writes of a `VarList` word: the first field of each element.
    fn var_list_word(&mut self, id: CommandId, i: usize) {
        let c = &self.model.commands[id];
        let Some(literal) = c.shapes[i].literal.as_deref() else {
            return;
        };
        for (name, element, range) in list_names(&c.words[i], literal) {
            let shape = if element {
                VarShape::Element
            } else {
                VarShape::Scalar
            };
            self.push_full(
                id,
                name,
                VarEventKind::Write { assignment: false },
                shape,
                range,
                false,
            );
        }
    }

    /// The flags and guarded ranges a signature command sets on its scope.
    fn command_flags(&mut self, id: CommandId, path: &[String]) {
        let model = self.model;
        let c = &model.commands[id];
        let Some(binding) = &c.binding else { return };
        let path: Vec<&str> = path.iter().map(String::as_str).collect();
        let call = Call {
            words: &c.words,
            shapes: &c.shapes,
            binding,
        };
        let (writes, reads) = self.abstains(&call, &path, model.is_proc_like(c.scope));
        self.dynamic(c.scope, writes, reads, Cause::Command(id));
        let asks: Vec<(Option<String>, TextRange)> = binding
            .roles
            .iter()
            .zip(c.words.iter().zip(&c.shapes))
            .filter(|(role, (_, shape))| {
                matches!(
                    role,
                    Role::Arg(ArgType::Expr) | Role::OptionValue(ArgType::Expr)
                ) && shape.literal.as_ref().is_none_or(|text| text.contains('['))
            })
            .flat_map(|(_, (word, _))| self.tested_names(word))
            .collect();
        if !asks.is_empty() {
            self.flags[c.scope].guarded.push(Guard {
                range: c.node.text_range(),
                asks,
            });
        }
    }

    /// The dynamic writes and reads a signature command at `path` makes
    /// possible in the scope it runs in (`proc_like` says whether that is a
    /// proc-like scope). The file's own commands and those of possible
    /// scripts share these rules.
    fn abstains(&self, call: &Call, path: &[&str], proc_like: bool) -> (bool, bool) {
        let Call {
            words,
            shapes,
            binding,
        } = *call;
        let complete = binding.status == BindStatus::Complete;
        // A script plume can read is one braced word bound as a script.
        let braced_script = binding.roles.iter().enumerate().any(|(i, r)| {
            matches!(r, Role::Arg(ArgType::Script(_))) && words[i].kind() == SyntaxKind::BRACED_WORD
        });
        let both = match path {
            ["eval" | "uplevel"] => !braced_script,
            ["info", "locals" | "vars"] | ["dict", "with"] => true,
            ["source"] => proc_like,
            ["array", "set"] => complete && !list_is_literal(shapes, &binding.roles),
            _ => false,
        };
        // A script run here that plume can't read may do anything, like
        // `eval`'s.
        let unread_script = binding
            .roles
            .iter()
            .enumerate()
            .any(|(i, role)| match role {
                Role::Arg(ArgType::Script(ScriptContext::Same))
                | Role::OptionValue(ArgType::Script(ScriptContext::Same)) => {
                    !readable_script(&words[i])
                }
                Role::Arg(ArgType::SwitchArms) | Role::OptionValue(ArgType::SwitchArms) => {
                    !readable_arms(&words[i])
                }
                _ => false,
            });
        // One run in a namespace has a frame of its own, but what it calls may
        // reach this one: `namespace eval ::ns "show_val x $num"`, where
        // `show_val` does `upvar $num`.
        let unread_script = unread_script
            || (proc_like
                && binding.roles.iter().enumerate().any(|(i, role)| {
                    *role == Role::Arg(ArgType::Script(ScriptContext::Namespace))
                        && !readable_script(&words[i])
                }));
        // A binding that stopped may not have seen a name or script.
        let hidden = !complete && self.unbound_may_hide(call, path);
        // opt's parsers set the caller's variables that a description
        // registered elsewhere names, and `tcl::OptProcArgGiven` reads the
        // caller's `Args` (safe.tcl).
        let opt_parser = matches!(path, ["tcl::OptKeyParse" | "tcl::OptParse"]);
        let unseen = both || unread_script || hidden;
        let mut writes = unseen || opt_parser;
        let mut reads = unseen || matches!(path, ["subst" | "tcl::OptProcArgGiven"]);
        // A variable name that isn't literal may be any variable. A link of
        // one may tie any local to a variable that outlives the scope, where
        // others read it.
        if complete {
            for (i, role) in binding.roles.iter().enumerate() {
                match role {
                    Role::Arg(ArgType::Var(r)) | Role::OptionValue(ArgType::Var(r))
                        if matches!(var_name(path, &words[i], &shapes[i]), Named::Dynamic) =>
                    {
                        writes |= self::writes(*r);
                        reads |= r.access == VarAccess::Read || links(path);
                    }
                    Role::Arg(ArgType::VarList(r)) | Role::OptionValue(ArgType::VarList(r))
                        if shapes[i].literal.is_none() =>
                    {
                        writes |= r.access != VarAccess::Read;
                        reads |= r.access == VarAccess::Read;
                    }
                    _ => {}
                }
            }
        }
        // `my variable $n` may link any name.
        if path == ["my"]
            && shapes.get(1).and_then(|s| s.literal.as_deref()) == Some("variable")
            && shapes.iter().skip(2).any(|s| s.literal.is_none())
        {
            writes = true;
        }
        (writes, reads)
    }

    /// Whether the words of a binding that stopped may hold a variable name
    /// or a script run here that plume didn't see: a word after the last
    /// subcommand that is expanded or isn't literal, where the signature
    /// has a `Var`, `VarList`, `Script(Same)` or `SwitchArms` position it
    /// may fill. The words before it fill the first positions of a form
    /// without options, so only such a position at or after it (or after an
    /// optional one) may be filled. `my variable {*}$names` links them;
    /// `after`'s scripts run at the global level.
    fn unbound_may_hide(&self, call: &Call, path: &[&str]) -> bool {
        let shapes = call.shapes;
        let start = call
            .binding
            .roles
            .iter()
            .rposition(|r| *r == Role::Subcommand)
            .map_or(1, |p| p + 1);
        let Some(first) = (start..shapes.len()).find(|&i| shapes[i].value().is_none()) else {
            return false;
        };
        match path.first() {
            Some(&"my") => {
                return first == 1
                    || shapes.get(1).and_then(|s| s.literal.as_deref()) == Some("variable");
            }
            Some(&"after") => return false,
            _ => {}
        }
        let Some(SigBody::Forms(forms)) = self.signature(path).map(|s| &s.body) else {
            return true;
        };
        let hides = |ty: &ArgType| {
            matches!(
                ty,
                ArgType::Var(_)
                    | ArgType::VarList(_)
                    | ArgType::Script(ScriptContext::Same)
                    | ArgType::SwitchArms
            )
        };
        let before = first - start;
        forms.iter().any(|form| {
            let hiding_options = form
                .options
                .iter()
                .any(|o| o.value.as_ref().is_some_and(hides));
            if !hiding_options && !form.args.iter().any(|a| hides(&a.ty)) {
                return false;
            }
            !form.options.is_empty()
                || form.end_of_options
                || form.args.iter().enumerate().any(|(p, arg)| {
                    (p < before && arg.arity != Arity::Required) || (hides(&arg.ty) && p >= before)
                })
        })
    }

    /// The signature a command path names.
    fn signature(&self, path: &[&str]) -> Option<&CommandSig> {
        let (first, rest) = path.split_first()?;
        let mut sig = self.registry.get(first)?;
        for name in rest {
            let SigBody::Subcommands(subs) = &sig.body else {
                return None;
            };
            sig = subs.iter().find(|s| s.name == *name)?;
        }
        Some(sig)
    }

    /// The variables that the `info exists` and `array exists` calls in the
    /// command substitutions of a word test; `None` for a computed name.
    fn tested_names(&self, word: &SyntaxNode) -> Vec<(Option<String>, TextRange)> {
        word.descendants()
            .filter(|n| n.kind() == SyntaxKind::CMD_SUBST)
            .flat_map(|s| {
                s.children()
                    .filter(|n| n.kind() == SyntaxKind::SCRIPT)
                    .collect::<Vec<_>>()
            })
            .flat_map(|s| {
                s.children()
                    .filter(|n| n.kind() == SyntaxKind::COMMAND)
                    .collect::<Vec<_>>()
            })
            .filter_map(|n| self.model.command_at(&n))
            .map(|id| &self.model.commands[id])
            .filter(|c| {
                c.target == Target::Signature
                    && (c.path == ["info", "exists"] || c.path == ["array", "exists"])
            })
            .map(|c| {
                let name = || {
                    let (word, shape) = (c.words.get(2)?, c.shapes.get(2)?);
                    let Some(name) = shape.value() else {
                        return keyed_base(word);
                    };
                    let name = name.strip_prefix("::").unwrap_or(name);
                    Some(name.split('(').next().unwrap_or(name).to_owned())
                };
                (name(), c.node.text_range())
            })
            .collect()
    }

    /// The flags every scope of a kind gets: a method of a class the file
    /// doesn't create or whose variable declarations plume can't read is
    /// `class_dependent` (another file may show its declarations); one of
    /// no class (`oo::objdefine`, `self method`) and a proc-like scope with
    /// unknown params get both dynamic flags.
    fn scope_flags(&mut self) {
        let model = self.model;
        // The classes whose every variable declaration plume reads.
        let readable: HashSet<&str> = model
            .classes
            .iter()
            .filter(|c| c.created && !c.dynamic.variables)
            .map(|c| c.name.as_str())
            .collect();
        for (s, scope) in model.scopes.iter().enumerate() {
            let unknown_params = model.is_proc_like(s) && scope.params.is_none();
            match &scope.kind {
                _ if unknown_params => self.dynamic(s, true, true, Cause::Params),
                ScopeKind::Method { class: None, .. } => {
                    self.dynamic(s, true, true, Cause::NoClass);
                }
                ScopeKind::Method {
                    class: Some(name), ..
                } if !readable.contains(name.as_str()) => {
                    self.flags[s].class_dependent = true;
                }
                _ => {}
            }
        }
    }
}

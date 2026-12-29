//! What a scope may hold, and whether a read may fail.

use std::collections::HashMap;

use plume_analysis::{Cause, CommandId, Guard, ScopeId, ScopeKind, Target, VarEvent, VarEventKind};
use plume_signatures::{ArgType, BindStatus, Role};
use plume_syntax::{TextRange, TextSize};

use super::scopes::{Declared, SetBy, Variable};
use super::{Ctx, Doubt};
use crate::TCL_GLOBALS;
use crate::rules::flow::Flow;

/// The global variables Tk sets, which a script run by `wish` reads
/// without a `package require Tk`.
const TK_GLOBALS: &[&str] = &[
    "tk_library",
    "tk_patchLevel",
    "tk_strictMotif",
    "tk_version",
];

impl<'a> Ctx<'a> {
    pub(super) fn unset_local(&self, read: &VarEvent) -> Result<(), Doubt> {
        self.sees_writes(read.scope)?;
        self.never_set(read)?;
        self.untested(read)?;
        self.set_alone(read)
    }

    pub(super) fn unset_global(&self, read: &VarEvent) -> Result<(), Doubt> {
        self.here(read.command)?;
        self.sees_writes(read.scope)?;
        if self.global_defined(read.scope, &read.name).is_none() {
            return Err(Doubt::GlobalsUnknown);
        }
        self.never_set(read)?;
        self.may_fail(read)?;
        self.unguarded(read)
    }

    pub(super) fn misspelled_variable(&self, read: &VarEvent) -> Result<(), Doubt> {
        // A global that the file names so is the same in every body.
        if let Some(name) = read.name.strip_prefix("::") {
            self.here(read.command)?;
            self.uncaught(read.command)?;
            self.code(read.command)?;
            if self.context.global_named_elsewhere(name) {
                return Err(Doubt::NamedElsewhere);
            }
            return Ok(());
        }
        self.here(read.command)?;
        self.may_fail(read)?;
        self.untested(read)?;
        let commands = &self.model.commands;
        // Every key of the dictionary is a variable, and most are read once.
        let mut chain = commands[read.command].chain.iter().copied();
        if let Some(with) = chain.find(|&c| commands[c].path == ["dict", "with"]) {
            return Err(Doubt::DictWith(with));
        }
        if self.model.is_proc_like(read.scope) {
            if self.context.may_be_set_in_callers(&read.name) {
                return Err(Doubt::SetInCallers);
            }
        } else if self.sourced_in_proc() {
            // The file's variables are those of a proc body.
            return Err(Doubt::SourcedInProc);
        }
        if self.context.global_named_elsewhere(&read.name) {
            return Err(Doubt::NamedElsewhere);
        }
        Ok(())
    }

    pub(super) fn unset_above(&self, unset: &VarEvent, read: &VarEvent) -> Result<(), Doubt> {
        self.sees_locals(read.scope)?;
        self.stays_unset(unset)?;
        self.left_alone(unset, read)?;
        self.may_fail(unset)?;
        self.may_fail(read)?;
        self.unguarded(read)
    }

    pub(super) fn possibly_unset(&self, read: &VarEvent) -> Result<(), Doubt> {
        self.sees_locals(read.scope)?;
        self.unguarded(read)?;
        self.may_fail(read)
    }

    pub(super) fn unused_variable(&self, s: ScopeId, name: &str) -> Result<(), Doubt> {
        self.sees_reads(s)?;
        self.sees_class(s)?;
        // The command may be a proc that reads it with `upvar`.
        if let Some(&call) = self.computed_calls().get(&s)
            && (self.model.linked_from_callers.contains(name)
                || self.context.linked_from_callers(name))
        {
            return Err(Doubt::LinkedByCallee(call));
        }
        self.unmentioned(s, name)
    }

    pub(super) fn unused_parameter(&self, s: ScopeId, name: &str) -> Result<(), Doubt> {
        self.sees_reads(s)?;
        self.unmentioned(s, name)
    }

    /// Whether plume sees every variable that scope `s` creates.
    fn sees_writes(&self, s: ScopeId) -> Result<(), Doubt> {
        self.sees(s, self.model.scopes[s].dynamic_writes)
    }

    /// Whether plume sees every variable that scope `s` reads.
    fn sees_reads(&self, s: ScopeId) -> Result<(), Doubt> {
        self.sees(s, self.model.scopes[s].dynamic_reads)
    }

    /// Whether neither `cause`, nor a call that reaches into scope `s`, nor
    /// the class of a method keeps plume from seeing its variables.
    fn sees(&self, s: ScopeId, cause: Option<Cause>) -> Result<(), Doubt> {
        let call = || self.reached().get(&s).map(|&id| Cause::Command(id));
        if let Some(cause) = cause.or_else(call) {
            return Err(Doubt::UnseenVariables(cause));
        }
        if self.model.scopes[s].class_dependent {
            self.sees_class(s)?;
        }
        Ok(())
    }

    /// Whether plume knows every variable that the class of scope `s`
    /// declares.
    fn sees_class(&self, s: ScopeId) -> Result<(), Doubt> {
        match *self.declared(s) {
            Declared::Unknown => Err(Doubt::ClassUnknown),
            Declared::Nothing | Declared::Variables(_) => Ok(()),
        }
    }

    /// Whether plume sees every variable that the body of scope `s` may have.
    fn sees_locals(&self, s: ScopeId) -> Result<(), Doubt> {
        self.sees_writes(s)?;
        self.sees_class(s)
    }

    /// Whether no command may set the variable that `read` reads, which none
    /// surely sets.
    fn never_set(&self, read: &VarEvent) -> Result<(), Doubt> {
        self.sees_class(read.scope)?;
        let scopes = self.scopes();
        match scopes[read.scope].names.get(read.name.as_str()) {
            Some(Variable {
                set_by: SetBy::Maybe(write),
                ..
            }) => Err(Doubt::PossiblySet(write.range)),
            _ => Ok(()),
        }
    }

    /// Whether nothing may set the variable of `unset` after it.
    fn stays_unset(&self, unset: &VarEvent) -> Result<(), Doubt> {
        // Each read after it asks.
        if let Some((asked, answer)) = self.set_again.get()
            && asked == unset.range
        {
            return answer.map_or(Ok(()), Err);
        }
        let after = unset.range.start();
        // The variable of another scope may be set there, and a trace or a
        // command that is given the name may set this one.
        let scopes = self.scopes();
        let events = scopes[unset.scope].events(&unset.name);
        let setter = events.iter().find(|e| match e.kind {
            VarEventKind::Link | VarEventKind::Mention => true,
            VarEventKind::Read | VarEventKind::Exists | VarEventKind::Unset => false,
            VarEventKind::Write { .. } | VarEventKind::Param | VarEventKind::PossibleWrite => {
                e.range.start() > after
            }
        });
        let doubt = setter.map(|e| Doubt::SetAgain(e.range));
        self.set_again.set(Some((unset.range, doubt)));
        doubt.map_or(Ok(()), Err)
    }

    /// Whether nothing names the variable `name` of scope `s` in a way that
    /// may read it.
    fn unmentioned(&self, s: ScopeId, name: &str) -> Result<(), Doubt> {
        let scopes = self.scopes();
        let mut events = scopes[s].events(name).iter();
        if let Some(mention) = events.find(|e| may_use(e)) {
            return Err(Doubt::MayBeRead(mention.range));
        }
        // SQL reads it there: `db eval {SELECT * FROM t WHERE id = :id}`.
        let body = self.model.scopes[s].body.text_range();
        let bound = self.bound_names.get_or_init(|| bound_names(self.text));
        let read = bound.get(name).and_then(|ranges| {
            let first = ranges.partition_point(|r| r.start() < body.start());
            let within = ranges.get(first).filter(|r| body.contains_range(**r));
            // A command may run SQL that is written elsewhere: `$stmt execute`.
            let runs = || !self.unknown_calls_of(s).is_empty();
            within.or_else(|| ranges.first().filter(|_| runs()))
        });
        read.map_or(Ok(()), |&range| Err(Doubt::MayBeRead(range)))
    }

    /// Whether nothing catches the error of `event`: a read whose error is
    /// caught is a probe.
    fn may_fail(&self, event: &VarEvent) -> Result<(), Doubt> {
        let chain = &self.model.commands[event.command].chain;
        let catcher = self.catcher_in(chain, event.range.start());
        catcher.map_or(Ok(()), |c| Err(Doubt::Caught(c)))
    }

    /// Whether `event` is in no command whose expression calls `info exists`:
    /// a tool may set several variables together.
    fn unguarded(&self, event: &VarEvent) -> Result<(), Doubt> {
        let guard = self.guards(event).next();
        guard.map_or(Ok(()), |g| Err(Doubt::Guarded(g.asks_for(&event.name))))
    }

    /// Whether none of those calls may ask for the variable of `event`.
    fn untested(&self, event: &VarEvent) -> Result<(), Doubt> {
        let guard = self.guards(event).find(|g| g.covers(&event.name));
        guard.map_or(Ok(()), |g| Err(Doubt::Tested(g.asks_for(&event.name))))
    }

    /// Whether no test around `read` shows that a command that has run by then
    /// sets variables: one of a variable that nothing in the body sets does, and
    /// the command may set others.
    fn set_alone(&self, read: &VarEvent) -> Result<(), Doubt> {
        let Some(&call) = self.unknown_calls_of(read.scope).first() else {
            return Ok(());
        };
        let start = self.start_of(call);
        let scopes = self.scopes();
        let declared = self.declared(read.scope);
        let unseen = |name: &str| {
            let names = &scopes[read.scope];
            matches!(names.set_by(name), SetBy::Nothing)
                && !declared.may_declare(name)
                && !self.provided(name)
                && !name.contains("::")
        };
        let mut asks = self.guards(read).flat_map(|g| &g.asks);
        let together = asks.any(|(name, ask)| {
            name.as_deref().is_some_and(unseen)
                && start < self.last_before(read.command, ask.start(), None)
        });
        if together {
            return Err(Doubt::SetTogether(call));
        }
        Ok(())
    }

    /// Whether no command that plume knows nothing about may run between
    /// `unset` and `read`: it may set the variable again.
    fn left_alone(&self, unset: &VarEvent, read: &VarEvent) -> Result<(), Doubt> {
        let calls = self.unknown_calls_of(read.scope);
        let from = unset.range.start();
        let next = calls.partition_point(|&call| self.start_of(call) < from);
        let Some(&call) = calls.get(next) else {
            return Ok(());
        };
        if self.start_of(call) < self.last_before(read.command, read.range.start(), Some(from)) {
            let range = self.model.commands[call].node.text_range();
            return Err(Doubt::SetAgain(range));
        }
        Ok(())
    }

    /// Where the code ends that may have run when `at`, a place in command `id`
    /// or in one around it, is reached: at `at`, or at the end of the outermost
    /// loop that comes back to it. A loop that comes back to `since` too doesn't
    /// count: what is asked is what runs after that.
    fn last_before(&self, id: CommandId, at: TextSize, since: Option<TextSize>) -> TextSize {
        let flow = Flow { model: self.model };
        let mut chain = self.model.commands[id].chain.iter();
        let outermost = chain
            .find(|&&c| flow.repeats(c, at) && since.is_none_or(|since| !flow.repeats(c, since)));
        outermost.map_or(at, |&c| self.model.commands[c].node.text_range().end())
    }

    /// The commands around `event` whose expression calls `info exists`.
    fn guards(&self, event: &VarEvent) -> impl Iterator<Item = &'a Guard> + use<'a> {
        let start = event.range.start();
        self.model.scopes[event.scope]
            .guarded
            .iter()
            .filter(move |g| g.range.start() <= start && start < g.range.end())
    }

    /// The commands in body `s` that plume knows nothing about, in source order.
    fn unknown_calls_of(&self, s: ScopeId) -> &[CommandId] {
        let calls = self.unknown_calls.get_or_init(|| {
            let mut calls: HashMap<ScopeId, Vec<CommandId>> = HashMap::new();
            for (id, command) in self.model.commands.iter().enumerate() {
                let unknown = match command.target {
                    Target::Dynamic => true,
                    Target::Unknown => command
                        .name
                        .as_deref()
                        .is_none_or(|name| !self.workspace_knows(command, name)),
                    Target::Signature | Target::Proc(_) => false,
                };
                if self.model.is_proc_like(command.scope) && unknown {
                    calls.entry(command.scope).or_default().push(id);
                }
            }
            for calls in calls.values_mut() {
                calls.sort_by_key(|&id| self.start_of(id));
            }
            calls
        });
        calls.get(&s).map_or(&[], Vec::as_slice)
    }

    /// The first call in each body of a command that plume can't name.
    fn computed_calls(&self) -> &HashMap<ScopeId, CommandId> {
        self.computed_calls.get_or_init(|| {
            let commands = &self.model.commands;
            let possible = self.model.possible_commands.iter().filter(|c| {
                let name = c.shapes.first();
                name.is_some_and(|s| s.value().is_none())
            });
            let own = commands.iter().enumerate();
            let own = own.filter(|(_, c)| c.target == Target::Dynamic);
            let mut calls = HashMap::new();
            for id in own.map(|(id, _)| id).chain(possible.map(|c| c.holder)) {
                calls.entry(commands[id].scope).or_insert(id);
            }
            calls
        })
    }

    fn start_of(&self, id: CommandId) -> TextSize {
        self.model.commands[id].node.text_range().start()
    }

    /// Whether `name` is a variable that Tcl or Tk provides, or a
    /// `known-globals` one.
    pub(crate) fn provided(&self, name: &str) -> bool {
        let plain = name.strip_prefix("::").unwrap_or(name);
        let known = &self.options.known_globals;
        TCL_GLOBALS.contains(&plain)
            || TK_GLOBALS.contains(&plain)
            || known.iter().any(|g| g.trim_start_matches("::") == plain)
    }

    /// Whether a read of `name` in the global or namespace scope `s` finds a
    /// variable that a visible file defines (as `::name`, or as the
    /// namespace's own in a namespace, where Tcl 8.6 looks for both), or a
    /// variable of another namespace. `None` when plume can't see all of
    /// them.
    pub(crate) fn global_defined(&self, s: ScopeId, name: &str) -> Option<bool> {
        let (plain, absolute) = match name.strip_prefix("::") {
            Some(rest) => (rest, true),
            None => (name, false),
        };
        if plain.is_empty() || plain.contains("::") {
            return Some(true);
        }
        let global = self.context.global_defined(&format!("::{plain}"))?;
        match &self.model.scopes[s].kind {
            ScopeKind::Namespace(ns) if !global && !absolute => {
                self.context.global_defined(&format!("{ns}::{plain}"))
            }
            _ => Some(global),
        }
    }

    /// Whether plume sees a file set the variable that a read of `name` in
    /// the global or namespace scope `s` finds, though it may not see all that
    /// do: then nothing is wrong with the read.
    pub(crate) fn global_seen(&self, s: ScopeId, name: &str) -> bool {
        // The file's globals are then variables of the proc.
        if self.sourced_in_proc() {
            return false;
        }
        let plain = name.strip_prefix("::").unwrap_or(name);
        let of_namespace = || match &self.model.scopes[s].kind {
            ScopeKind::Namespace(ns) if plain.len() == name.len() => {
                self.context.global_seen(&format!("{ns}::{plain}"))
            }
            _ => false,
        };
        self.context.global_seen(&format!("::{plain}")) || of_namespace()
    }

    /// Whether a proc sources the file, whose global code then sets variables of
    /// the proc.
    pub(crate) fn sourced_in_proc(&self) -> bool {
        self.context.sourced_in_proc
    }

    /// Whether `event` gives its variable a value under a name written out, in
    /// this interpreter. In a body a parameter and any link do too: the body
    /// means the variable, whether or not it is set by then.
    pub(crate) fn sets(&self, event: &VarEvent) -> bool {
        let command = &self.model.commands[event.command];
        let written = !event.guessed && !event.range.is_empty() && !command.placement.foreign;
        // `variable name value`, whose event is a link.
        let declares = || {
            let word = command
                .words
                .iter()
                .position(|w| w.text_range() == event.range);
            command.path == ["variable"] && word.is_some_and(|i| i + 1 < command.words.len())
        };
        written
            && match event.kind {
                VarEventKind::Write { .. } | VarEventKind::Param => true,
                VarEventKind::Link => self.model.is_proc_like(event.scope) || declares(),
                _ => false,
            }
    }

    /// What keeps plume from seeing every variable of a scope.
    pub(super) fn why_unseen(&self, cause: Cause) -> String {
        let id = match cause {
            Cause::Params => return "plume can't read the parameters of this body".to_owned(),
            Cause::NoClass => return "plume can't name the class of this method".to_owned(),
            Cause::Command(id) => id,
        };
        let command = &self.model.commands[id];
        let line = self.line_of(id);
        if command.target != Target::Signature {
            let called = self.called(id);
            return format!("line {line} calls {called}, which may use any variable here");
        }
        let path: Vec<&str> = command.path.iter().map(String::as_str).collect();
        let roles = command.binding.iter().flat_map(|b| &b.roles);
        let computed_name = roles.zip(&command.shapes).any(|(role, shape)| {
            let (Role::Arg(arg) | Role::OptionValue(arg)) = role else {
                return false;
            };
            matches!(arg, ArgType::Var(_) | ArgType::VarList(_)) && shape.literal.is_none()
        });
        let stopped = || {
            let binding = command.binding.as_ref();
            binding.is_some_and(|b| b.status == BindStatus::Dynamic)
        };
        let does = match path.as_slice() {
            ["eval" | "uplevel"] => "runs a script that plume can't read",
            ["source"] => "sources a file here",
            ["dict", "with"] => "sets a variable for each key of a dictionary",
            ["info", _] => "asks for the names of the variables",
            ["array", "set"] => "sets an array to a list that plume can't read",
            ["subst"] => "substitutes a text that plume can't read",
            _ if computed_name => "names a variable that plume can't read",
            // Any of them may be a variable's name or a script.
            _ if stopped() => {
                let called = self.called(id);
                return format!("line {line} gives {called} words that plume can't read");
            }
            _ => "runs a script that plume can't read",
        };
        format!("line {line} {does}")
    }

    /// The command that catches the errors of command `id` as those of a read
    /// are, also one outside the script that a `namespace eval`,
    /// `uplevel` or the like around `id` runs.
    pub(super) fn catcher(&self, id: CommandId) -> Option<CommandId> {
        let command = self.model.commands.get(id)?;
        self.catcher_in(&command.run_chain, command.node.text_range().start())
    }

    /// The command of `chain`, the last one aside, that catches the errors
    /// of what is at `offset`: a `catch`, or a `try` with an `on error` or
    /// `trap` handler.
    fn catcher_in(&self, chain: &[CommandId], offset: TextSize) -> Option<CommandId> {
        let flow = Flow { model: self.model };
        let outer = &chain[..chain.len().saturating_sub(1)];
        outer.iter().copied().find(|&c| {
            let Some(i) = flow.word_at(c, offset) else {
                return false;
            };
            if !matches!(flow.role(c, i), Some(Role::Arg(ArgType::Script(_)))) {
                return false;
            }
            let shapes = &self.model.commands[c].shapes;
            let literal = |k: usize| shapes.get(k).and_then(|s| s.literal.as_deref());
            match flow.path(c) {
                [p] if p == "catch" => true,
                [p] if p == "try" => {
                    i == 1
                        && (2..shapes.len()).any(|k| {
                            literal(k) == Some("trap")
                                || (literal(k) == Some("on")
                                    && matches!(literal(k + 1), Some("error" | "1")))
                        })
                }
                _ => false,
            }
        })
    }
}

/// Where `text` has a `:name` or an `@name`, which bind the Tcl variable of the
/// name in the SQL of `tdbc` and `sqlite3`, by name and in order. One right after
/// a word, a bracket or another `:` is none: `$host:port`, `ns::name`. The letter
/// of an escape is no word: `\n:name`.
fn bound_names(text: &str) -> HashMap<&str, Vec<TextRange>> {
    let is_name = |b: &u8| b.is_ascii_alphanumeric() || *b == b'_';
    let bytes = text.as_bytes();
    let mut names: HashMap<&str, Vec<TextRange>> = HashMap::new();
    for (at, _) in text.match_indices([':', '@']) {
        let back = |n: usize| at.checked_sub(n).and_then(|i| bytes.get(i));
        let escape = back(2) == Some(&b'\\');
        if back(1).is_some_and(|b| (is_name(b) && !escape) || b":@$)]}".contains(b)) {
            continue;
        }
        let name = at + 1..at + 1 + bytes[at + 1..].iter().take_while(|b| is_name(b)).count();
        if let (Ok(start), Ok(end)) = (u32::try_from(at), u32::try_from(name.end))
            && !name.is_empty()
        {
            let range = TextRange::new(start.into(), end.into());
            names.entry(&text[name]).or_default().push(range);
        }
    }
    names
}

/// Whether `event` only shows that something may use its variable: a name in
/// data, or a word of a command that plume can't see into.
pub(crate) fn may_use(event: &VarEvent) -> bool {
    matches!(
        event.kind,
        VarEventKind::Mention | VarEventKind::PossibleWrite
    )
}

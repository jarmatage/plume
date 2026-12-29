//! What a command runs, and whether it runs at all.

use std::collections::{BTreeSet, HashSet};

use plume_analysis::{
    Command, CommandFacts, CommandId, FileContext, Membership, Resolved, Stop, Target,
    command_facts, redefined_commands, tail,
};
use plume_syntax::{SyntaxKind, TextRange, WordShape};

use super::doubt::Doubt;
use super::{Ctx, call_namespace};

impl Ctx<'_> {
    pub(super) fn bundled(&self, id: CommandId) -> Result<(), Doubt> {
        if self.replaced_signature(&self.model.commands[id]) {
            return Err(Doubt::Replaced(id));
        }
        Ok(())
    }

    pub(super) fn subcommand(&self, id: CommandId) -> Result<(), Doubt> {
        // A script may have given the ensemble the subcommand.
        let reconfigured = self.model.commands[id].name.as_ref().is_some_and(|name| {
            let name = name.trim_start_matches("::");
            self.model.reconfigured.contains(name) || self.context.reconfigured(name)
        });
        if reconfigured {
            return Err(Doubt::Reconfigured(id));
        }
        self.bundled(id)
    }

    pub(super) fn argument(&self, id: CommandId) -> Result<(), Doubt> {
        self.subcommand(id)?;
        self.code(id)?;
        self.uncaught(id)
    }

    pub(super) fn function_call(&self, id: CommandId, name: &str) -> Result<(), Doubt> {
        self.argument(id)?;
        if self.may_define_function(&self.model.commands[id], name) {
            return Err(Doubt::FunctionDefined);
        }
        Ok(())
    }

    /// Whether the proc that command `id` calls is the one plume took for it: a
    /// proc of the file, or the only one of the other files.
    pub(super) fn proc_call(&self, id: CommandId) -> Result<(), Doubt> {
        let command = &self.model.commands[id];
        if command.target == Target::Unknown {
            self.here(id)?;
            return self.code(id);
        }
        // Every visible definition must agree, the file's own
        // included, and the one Tcl runs must be the file's.
        match &*self.workspace_proc(command) {
            Resolved::Nothing | Resolved::Proc { in_file: true, .. } => Ok(()),
            _ => Err(Doubt::OtherDefinition),
        }
    }

    pub(super) fn unknown_function(&self, id: CommandId, name: &str) -> Result<(), Doubt> {
        if self.may_define_function(&self.model.commands[id], name) {
            return Err(Doubt::FunctionDefined);
        }
        self.bundled(id)?;
        self.code(id)?;
        self.commands_known(id)
    }

    pub(super) fn unknown_command(&self, id: CommandId) -> Result<(), Doubt> {
        self.commands_known(id)?;
        self.code(id)
    }

    pub(super) fn misspelled_command(&self, id: CommandId) -> Result<(), Doubt> {
        self.unhandled()?;
        self.uncaught(id)?;
        self.code(id)
    }

    pub(super) fn stray_else(&self, id: CommandId) -> Result<(), Doubt> {
        self.unhandled()?;
        self.code(id)
    }

    /// Whether nothing makes every command valid, in the file or in one that
    /// it sees.
    pub(super) fn unhandled(&self) -> Result<(), Doubt> {
        if let Some(handler) = self.command_facts().unknown_handler {
            return Err(Doubt::UnknownHandler(Some(handler)));
        }
        if self.context.computes_command_names() {
            return Err(Doubt::UnknownHandler(None));
        }
        Ok(())
    }

    /// Whether plume sees every command that is defined when command `id` runs.
    fn commands_known(&self, id: CommandId) -> Result<(), Doubt> {
        self.unhandled()?;
        if self.context.commands_unknowable {
            return Err(Doubt::CommandsUnknowable);
        }
        match self.first_stop() {
            // A body runs when it is called, which may be after the stop.
            Some(stop) if id > stop || self.model.is_proc_like(self.model.commands[id].scope) => {
                Err(Doubt::AfterStop(id, stop))
            }
            _ => Ok(()),
        }
    }

    /// The first command that may define commands plume can't see.
    fn first_stop(&self) -> Option<CommandId> {
        *self.first_stop.get_or_init(|| {
            let resolved = &self.context.resolved_stops;
            let mut stops = self.command_facts().stops.iter().map(|(stop, _)| *stop);
            stops.find(|&stop| {
                let range = self.model.commands[stop].node.text_range();
                !resolved.contains(&range)
            })
        })
    }

    /// What the command `stop` does that may define the command `id` calls.
    pub(super) fn why_stopped(&self, id: CommandId, stop: CommandId) -> String {
        let stops = &self.command_facts().stops;
        let kind = stops.iter().find(|(at, _)| *at == stop).map(|(_, s)| s);
        let does = match kind {
            Some(Stop::Source) | None => "sources a file that plume can't follow".to_owned(),
            Some(Stop::Load) => "loads a binary library".to_owned(),
            Some(Stop::Require(Some(name))) => {
                format!("requires the package \"{name}\", which plume can't read")
            }
            Some(Stop::Require(None)) => "requires a package that plume can't name".to_owned(),
            Some(Stop::Import) => "imports commands that plume can't see".to_owned(),
            Some(Stop::Alias) => "gives a name to a command that plume can't see".to_owned(),
            Some(Stop::AutoLoad) => "loads commands that plume can't see".to_owned(),
        };
        let later = if stop > id {
            ", and the body around this may run after it"
        } else {
            ""
        };
        format!("line {} {does}{later}", self.line_of(stop))
    }

    pub(super) fn command_facts(&self) -> &CommandFacts {
        self.commands.get_or_init(|| command_facts(self.model))
    }

    /// The last parts of the names of the commands that the file creates,
    /// other than by a `proc` whose namespace plume knows.
    pub(crate) fn created_commands(&self) -> &BTreeSet<String> {
        &self.command_facts().created
    }

    /// Whether the file asks `info commands` or `info procs` for a command
    /// with the tail `name`: it knows that the command may not be there.
    pub(crate) fn asks_for_command(&self, name: &str) -> bool {
        let model = self.model;
        let names = self.asked_for.get_or_init(|| {
            let own = model.commands.iter().map(|c| (&c.path, &c.shapes));
            let possible = model.possible_commands.iter().map(|c| (&c.path, &c.shapes));
            own.chain(possible)
                .filter(|(path, _)| {
                    matches!(path.as_slice(), [info, what] if info == "info" && (what == "commands" || what == "procs"))
                })
                .filter_map(|(_, shapes)| shapes.get(2).and_then(WordShape::value).map(tail))
                .collect()
        });
        names.contains(name)
    }

    /// Whether nothing catches the errors of command `id`.
    pub(super) fn uncaught(&self, id: CommandId) -> Result<(), Doubt> {
        self.catcher(id).map_or(Ok(()), |c| Err(Doubt::Caught(c)))
    }

    /// Whether command `id` is code and not data.
    pub(super) fn code(&self, id: CommandId) -> Result<(), Doubt> {
        let holder = self.data_of(&self.model.commands[id]);
        holder.map_or(Ok(()), |holder| Err(Doubt::Data(holder)))
    }

    /// Whether the file, or one it sees, defines the math function `name`
    /// that an expression of `command` calls. `foo(1)` runs
    /// `tcl::mathfunc::foo` in the namespace of the expression or the global
    /// one.
    pub(crate) fn defines_function(&self, command: &Command, name: &str) -> bool {
        let model = self.model;
        // The last parts of the names of the procs and other commands it makes.
        let defined = self.functions.get_or_init(|| {
            let own = model.procs.iter().filter_map(|p| p.name.as_deref());
            let possible = model
                .possible_commands
                .iter()
                .filter(|c| c.path == ["proc"])
                .filter_map(|c| c.shapes.get(1)?.literal.as_deref());
            let mut names: HashSet<String> =
                own.chain(possible).map(|n| tail(n).to_owned()).collect();
            names.extend(self.created_commands().iter().cloned());
            names
        });
        defined.contains(name) || self.workspace_knows(command, &format!("tcl::mathfunc::{name}"))
    }

    /// Whether something may define the math function `name` that an expression
    /// of `command` calls, though nothing need show it.
    fn may_define_function(&self, command: &Command, name: &str) -> bool {
        let full = format!("tcl::mathfunc::{name}");
        self.defines_function(command, name)
            || self.computed_command_names()
            || self
                .context
                .may_be_proc(call_namespace(command, &full), &full)
            || self.context.may_be_unseen_proc(&full)
            || self.context.may_be_renamed(&full)
    }

    /// Whether a call of `name` in the place of `command` runs a proc of another
    /// file.
    pub(crate) fn is_proc_elsewhere(&self, command: &Command, name: &str) -> bool {
        self.context.has_proc(tail(name)) && self.workspace_knows(command, name)
    }

    /// Whether [`Ctx::is_proc_elsewhere`] or [`Ctx::is_unseen_proc`] may say yes
    /// of a name with the last part `tail`.
    pub(crate) fn may_be_proc_tail(&self, tail: &str) -> bool {
        self.context.has_proc(tail) || self.context.has_project_tail(tail)
    }

    /// Whether a file of the project that this one may not see defines the
    /// proc `meant`, and none a command that `name` may stand for, whatever its
    /// namespace: a `code` of one namespace is no slip for the `core` of another.
    pub(crate) fn is_unseen_proc(&self, meant: &str, name: &str) -> bool {
        self.context.is_project_proc(meant) && !self.context.has_project_tail(tail(name))
    }

    /// Whether a call of `name` by `command` may run a command that
    /// another visible file defines
    /// ([`FileContext::knows_command`](plume_analysis::FileContext::knows_command)).
    pub(crate) fn workspace_knows(&self, command: &Command, name: &str) -> bool {
        let namespace = call_namespace(command, name);
        if self.context.membership != Membership::Outside {
            return self.context.knows_command(namespace, name);
        }
        // The file's own `namespace path`s and imports still count.
        self.own_commands
            .get_or_init(|| FileContext::of_own_calls(self.parsed, self.model, self.registry))
            .knows_command(namespace, name)
    }

    /// Whether `command` calls a bundled command that may be another one: a
    /// visible proc of the workspace may replace it
    /// ([`Ctx::replaced_by_proc`]), or a `rename`, `interp alias` or
    /// `namespace import` gives its name to another command, in the file, in a
    /// visible one, or in one that code plume can't read may load
    /// ([`FileContext::may_be_renamed`](plume_analysis::FileContext::may_be_renamed)).
    /// Its signature still parses it, but its arguments are the other
    /// command's.
    fn replaced_signature(&self, command: &Command) -> bool {
        if command.target != Target::Signature {
            return false;
        }
        let renamed = || {
            command.name.as_deref().is_some_and(|name| {
                let name = name.strip_prefix("::").unwrap_or(name);
                self.context.may_be_renamed(name) || self.renames(name)
            })
        };
        self.replaced_by_proc(command) || renamed()
    }

    /// Whether the file itself gives the name of the bundled command `name` to
    /// another one, other than by a `proc`.
    fn renames(&self, name: &str) -> bool {
        let own = || redefined_commands(self.model, self.registry);
        self.renamed.get_or_init(own).contains(name)
    }

    /// Whether `command` calls a bundled command that a visible proc of the
    /// workspace may replace: some other file's proc has its name, or the
    /// visible definitions disagree, or a file that
    /// code plume can't read may load has one
    /// ([`FileContext::may_be_unseen_proc`](plume_analysis::FileContext::may_be_unseen_proc)).
    fn replaced_by_proc(&self, command: &Command) -> bool {
        if command.target != Target::Signature {
            return false;
        }
        match &*self.workspace_proc(command) {
            Resolved::Proc { in_file: true, .. } => false,
            Resolved::Nothing => command.name.as_deref().is_some_and(|name| {
                self.context
                    .may_be_unseen_proc(name.strip_prefix("::").unwrap_or(name))
            }),
            _ => true,
        }
    }

    /// What may have replaced the bundled command that command `id` calls.
    pub(super) fn why_replaced(&self, id: CommandId) -> String {
        let command = &self.model.commands[id];
        let written = command.name.as_deref().unwrap_or_default();
        if self.replaced_by_proc(command) {
            return format!("a proc of another file may replace \"{written}\"");
        }
        let name = written.strip_prefix("::").unwrap_or(written);
        if !self.renames(name) {
            return format!("another file may give the name \"{written}\" to another command");
        }
        match self.renaming(tail(name)) {
            Some(range) => format!(
                "line {} may give the name \"{written}\" to another command",
                self.line(range)
            ),
            None => format!("the file may give the name \"{written}\" to another command"),
        }
    }

    /// The first command of the file that may give the name `last` to another
    /// command, or that holds a script which does.
    fn renaming(&self, last: &str) -> Option<TextRange> {
        let model = self.model;
        let gives = |path: &[String], shapes: &[WordShape]| {
            let path: Vec<&str> = path.iter().map(String::as_str).collect();
            let import = matches!(path.as_slice(), ["namespace", "import"]);
            (import || matches!(path.as_slice(), ["rename" | "proc"] | ["interp", "alias"]))
                && shapes
                    .iter()
                    .filter_map(WordShape::value)
                    .map(tail)
                    .any(|word| word == last || (import && word.contains('*')))
        };
        let own = model.commands.iter().map(|c| (&c.path, &c.shapes, c));
        let possible = model.possible_commands.iter();
        let possible = possible.map(|c| (&c.path, &c.shapes, &model.commands[c.holder]));
        own.chain(possible)
            .find(|(path, shapes, _)| gives(path, shapes))
            .map(|(_, _, command)| command.node.text_range())
    }

    /// The command that `command` is data of: a call of a proc (or of another
    /// command that isn't a bundled one) in whose braced word the parser read a
    /// script, or a bundled command that a visible proc may replace
    /// ([`Ctx::replaced_by_proc`]), outside command substitutions. What an
    /// alias or a renamed command gets is still read as the bundled command's:
    /// one that stands in for `proc` or `if` runs its scripts too.
    fn data_of(&self, command: &Command) -> Option<CommandId> {
        let model = self.model;
        let passed = command.node.ancestors().skip(1).find_map(|script| {
            let word = script
                .parent()
                .filter(|_| script.kind() == SyntaxKind::SCRIPT)?;
            let holder = word
                .parent()
                .filter(|_| word.kind() == SyntaxKind::BRACED_WORD)?;
            model
                .command_at(&holder)
                .filter(|&c| model.commands[c].target != Target::Signature)
        });
        if passed.is_some() {
            return passed;
        }
        // A command substitution runs now, whoever gets its result.
        let mut in_subst = false;
        for node in command.node.ancestors().skip(1) {
            match node.kind() {
                SyntaxKind::CMD_SUBST => in_subst = true,
                SyntaxKind::COMMAND => {
                    let holder = model
                        .command_at(&node)
                        .filter(|&c| !in_subst && self.replaced_by_proc(&model.commands[c]));
                    if holder.is_some() {
                        return holder;
                    }
                    in_subst = false;
                }
                _ => {}
            }
        }
        None
    }
}

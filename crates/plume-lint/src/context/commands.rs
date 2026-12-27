//! What a command runs, and whether it runs at all.

use std::collections::HashSet;

use plume_analysis::{
    Command, CommandId, Resolved, Target, command_facts, redefined_commands, tail,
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
        self.catcher(id).map_or(Ok(()), |c| Err(Doubt::Caught(c)))
    }

    pub(super) fn function_call(&self, id: CommandId, name: &str) -> Result<(), Doubt> {
        self.argument(id)?;
        if self.may_define_function(&self.model.commands[id], name) {
            return Err(Doubt::FunctionDefined);
        }
        Ok(())
    }

    /// Whether command `id` is code and not data.
    fn code(&self, id: CommandId) -> Result<(), Doubt> {
        let holder = self.data_of(&self.model.commands[id]);
        holder.map_or(Ok(()), |holder| Err(Doubt::Data(holder)))
    }

    /// Whether the file, or one it sees, may define the math function `name`
    /// that an expression of `command` calls. `foo(1)` runs
    /// `tcl::mathfunc::foo` in the namespace of the expression or the global
    /// one.
    pub(crate) fn may_define_function(&self, command: &Command, name: &str) -> bool {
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
            names.extend(command_facts(model).created);
            names
        });
        let full = format!("tcl::mathfunc::{name}");
        defined.contains(name)
            || self.computed_command_names()
            || self.workspace_knows(command, &full)
            || self
                .context
                .may_be_proc(call_namespace(command, &full), &full)
            || self.context.may_be_unseen_proc(&full)
            || self.context.may_be_renamed(&full)
    }

    /// Whether a call of `name` by `command` may run a command that
    /// another visible file defines
    /// ([`FileContext::knows_command`](plume_analysis::FileContext::knows_command)).
    pub(crate) fn workspace_knows(&self, command: &Command, name: &str) -> bool {
        self.context
            .knows_command(call_namespace(command, name), name)
    }

    /// Whether `command` calls a bundled command that may be another one: a
    /// visible proc of the workspace may replace it
    /// ([`Ctx::replaced_by_proc`]), or a `rename`, `interp alias` or
    /// `namespace import` gives its name to another command, in the file, in a
    /// visible one, or in one that code plume can't read may load
    /// ([`FileContext::may_be_renamed`](plume_analysis::FileContext::may_be_renamed)).
    /// Its signature still parses it, but its arguments are the other
    /// command's.
    pub(crate) fn replaced_signature(&self, command: &Command) -> bool {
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

    /// Whether `command` is in a script that is data passed to a proc, not
    /// code ([`Ctx::data_of`]).
    pub(crate) fn is_data(&self, command: &Command) -> bool {
        self.data_of(command).is_some()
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

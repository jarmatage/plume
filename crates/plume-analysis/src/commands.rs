//! The command-set facts of a file: the commands it creates by means other
//! than `proc`, whether it handles unknown commands, and the commands after
//! which the set of defined commands is no longer knowable from the file
//! alone (the `unknown-command` scan, which records every stop).

use std::collections::BTreeSet;

use plume_signatures::{ArgType, Binding, Role};
use plume_syntax::WordShape;
use serde::{Deserialize, Serialize};

use crate::model::{Command, CommandId, FileModel, PossibleCommand, Target};
use crate::names::tail;
use crate::workspace::BUNDLED_PACKAGES;

/// What kind of command may define commands plume can't see.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Stop {
    /// `source`.
    Source,
    /// `load`.
    Load,
    /// A `package require` of a package that isn't bundled, with its name
    /// when literal; also a `package` call whose subcommand is computed.
    Require(Option<String>),
    /// `namespace import`, or a `namespace` call whose subcommand is
    /// computed.
    Import,
    /// `interp alias` to a computed target, or an `interp` call whose
    /// subcommand is computed.
    Alias,
    /// `auto_load`.
    AutoLoad,
}

/// What a file says about its command set.
#[derive(Debug, Clone)]
pub struct CommandFacts {
    /// The last `::` component of every name something creates other than
    /// a proc whose namespace plume knows: an object, a class, a renamed or
    /// aliased command, a coroutine, an ensemble.
    pub created: BTreeSet<String>,
    /// The commands that may define commands plume can't see, in source
    /// order.
    pub stops: Vec<(CommandId, Stop)>,
    /// A `proc unknown` or `namespace unknown` makes every call valid, and
    /// what makes a command under a computed name (`proc`, `rename`, `interp
    /// alias`, `C create $n`, `oo::copy`, ...) defines commands at a time and
    /// place plume can't see. Those of possible scripts count too, as the
    /// command that holds the script. The first such command.
    pub unknown_handler: Option<CommandId>,
}

/// The command-set facts of a file.
#[must_use]
pub fn command_facts(model: &FileModel) -> CommandFacts {
    command_facts_of(model, &|_| true)
}

/// The command-set facts of the commands of a file that `include` accepts
/// (a proc by its `proc` command).
pub(crate) fn command_facts_of(
    model: &FileModel,
    include: &dyn Fn(CommandId) -> bool,
) -> CommandFacts {
    let mut facts = CommandFacts {
        created: BTreeSet::new(),
        stops: Vec::new(),
        unknown_handler: model
            .procs
            .iter()
            .filter(|p| p.name.as_deref().is_some_and(|n| tail(n) == "unknown"))
            .map(|p| p.command)
            .find(|&id| include(id)),
    };
    for def in model.procs.iter().filter(|def| include(def.command)) {
        // A proc in a namespace plume can't name is known by its tail.
        if def.qualified.is_none()
            && let Some(name) = &def.name
        {
            facts.created.insert(tail(name).to_owned());
        }
    }
    for (id, command) in model.commands.iter().enumerate() {
        if include(id) {
            facts.scan(id, command);
        }
    }
    let possible = model.possible_commands.iter();
    for c in possible.filter(|c| include(c.holder) && may_handle_unknown(c)) {
        facts.handle_unknown(c.holder);
    }
    facts
}

/// Whether a command of a possible script sets
/// [`CommandFacts::unknown_handler`]. It has to have the words that define
/// something: braced data may begin like any command.
fn may_handle_unknown(c: &PossibleCommand) -> bool {
    let path: Vec<&str> = c.path.iter().map(String::as_str).collect();
    let computed = |i: usize| c.shapes.get(i).is_some_and(|s| s.value().is_none());
    let words = c.shapes.len();
    if made_names(&path, &c.shapes, None)
        .iter()
        .any(|s| s.value().is_none())
    {
        return true;
    }
    match path.as_slice() {
        ["proc"] if words == 4 => {
            let name = c.shapes.get(1).and_then(|s| s.literal.as_deref());
            computed(1) || name.is_some_and(|n| tail(n) == "unknown")
        }
        ["rename"] if words == 3 => computed(2),
        ["interp", "alias"] if words >= 6 => computed(3),
        ["namespace", "unknown"] => words > 2,
        _ => false,
    }
}

impl CommandFacts {
    fn scan(&mut self, id: CommandId, command: &Command) {
        let binding = command
            .binding
            .as_ref()
            .filter(|_| command.target == Target::Signature);
        let path: Vec<&str> = command.path.iter().map(String::as_str).collect();
        for name in made_names(&path, &command.shapes, binding) {
            if name.value().is_some() {
                self.create(Some(name));
            } else {
                self.handle_unknown(id);
            }
        }
        match path.as_slice() {
            ["source"] => self.stop(id, Stop::Source),
            ["load"] => self.stop(id, Stop::Load),
            ["auto_load"] => self.stop(id, Stop::AutoLoad),
            // The subcommand is computed: it may be `import`, `require` or
            // `alias`.
            ["namespace"] | ["namespace", "import"] => self.stop(id, Stop::Import),
            ["package"] => self.stop(id, Stop::Require(None)),
            ["interp"] => self.stop(id, Stop::Alias),
            ["proc"] => {
                if command.shapes.get(1).is_none_or(|s| s.value().is_none()) {
                    self.handle_unknown(id);
                }
            }
            ["namespace", "unknown"] => self.handle_unknown(id),
            // Inside `namespace eval NS` it makes `NS` a command.
            ["namespace", "ensemble", "create"]
                if !command.namespace.is_empty() && command.namespace != "::" =>
            {
                self.created.insert(tail(&command.namespace).to_owned());
            }
            ["rename"] => match command.shapes.get(2) {
                Some(new) if new.value().is_some() => self.create(Some(new)),
                _ => self.handle_unknown(id),
            },
            ["interp", "alias"] => match command.shapes.get(3) {
                Some(alias) if alias.value().is_some() => {
                    self.create(Some(alias));
                    // A computed target may be a command of any origin.
                    if command.shapes.get(5).is_some_and(|t| t.value().is_none()) {
                        self.stop(id, Stop::Alias);
                    }
                }
                _ => self.handle_unknown(id),
            },
            ["package", "require"] => {
                let name = required_package(command);
                if !name
                    .as_deref()
                    .is_some_and(|n| BUNDLED_PACKAGES.contains(&n))
                {
                    self.stop(id, Stop::Require(name));
                }
            }
            _ => {}
        }
    }

    fn handle_unknown(&mut self, id: CommandId) {
        let first = self.unknown_handler.map_or(id, |first| first.min(id));
        self.unknown_handler = Some(first);
    }

    fn stop(&mut self, id: CommandId, stop: Stop) {
        self.stops.push((id, stop));
    }

    fn create(&mut self, name: Option<&WordShape>) {
        if let Some(name) = name
            .filter(|s| s.value().is_some())
            .and_then(|s| s.literal.as_deref())
        {
            self.created.insert(tail(name).to_owned());
        }
    }
}

/// The words that name the commands a command makes, other than by `proc`,
/// `rename` and `interp alias`: `path` is its registry path, empty when no
/// signature binds it, and `binding` its binding, when there is one at hand.
fn made_names<'s>(
    path: &[&str],
    shapes: &'s [WordShape],
    binding: Option<&Binding>,
) -> Vec<&'s WordShape> {
    let after = |k: usize| shapes.get(k + 1);
    let is = |s: &WordShape, word: &str| s.value() == Some(word);
    match path {
        ["oo::copy"] => after(1).into_iter().collect(),
        ["coroutine" | "tcl::OptProc"] => after(0).into_iter().collect(),
        // `interp create ?-safe? ?--? ?path?`
        ["interp", "create"] => shapes
            .iter()
            .skip(2)
            .skip_while(|s| is(s, "-safe"))
            .skip_while(|s| is(s, "--"))
            .take(1)
            .collect(),
        // `safe::interpCreate ?child? ?option value …?`
        ["safe::interpCreate"] => after(0)
            .filter(|s| !s.literal.as_deref().is_some_and(|l| l.starts_with('-')))
            .into_iter()
            .collect(),
        ["namespace", "ensemble", "create"] => (0..shapes.len())
            .filter(|&k| is(&shapes[k], "-command"))
            .filter_map(after)
            .collect(),
        // `X create NAME`, of a class X; `dict create a 1` makes a value.
        _ => (1..shapes.len())
            .filter(|&k| is(&shapes[k], "create"))
            .filter(|&k| match path {
                [] | ["oo::class" | "oo::object", ..] => true,
                _ => {
                    let subcommand =
                        binding.and_then(|b| b.roles.get(k)) == Some(&Role::Subcommand);
                    !subcommand && after(k).is_some_and(|s| s.value().is_some())
                }
            })
            .filter_map(after)
            .collect(),
    }
}

/// The literal package name of a `package require`; `None` when it isn't
/// literal.
pub(crate) fn required_package(command: &Command) -> Option<String> {
    let binding = command.binding.as_ref()?;
    binding
        .roles
        .iter()
        .position(|r| matches!(r, Role::Arg(ArgType::PackageName)))
        .and_then(|i| command.shapes.get(i))
        .filter(|s| s.value().is_some())
        .and_then(|s| s.literal.clone())
}

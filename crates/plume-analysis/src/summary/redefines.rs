//! The bundled commands whose names a file gives other commands, by other
//! means than a `proc` too.

use super::{ProcSummary, is_bundled};
use std::collections::BTreeSet;

use plume_signatures::Registry;
use plume_syntax::WordShape;
use serde::{Deserialize, Serialize};

use crate::model::{FileModel, value_at};
use crate::names::{namespace_of, qualify, string_match, tail};
use crate::workspace::canonical;

/// The bundled commands that a file may give another meaning.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Redefines {
    /// The names, without a leading `::`, that it gives procs of its own.
    pub procs: BTreeSet<String>,
    /// Those that it gives other commands by `rename`, `interp alias` or a
    /// `namespace import` of the name, or by a `proc` of a possible script.
    pub others: BTreeSet<String>,
    /// The qualified patterns of its `namespace import -force` commands at
    /// global level: each may give a bundled command's name to a proc of that
    /// namespace, which another file may define.
    pub imports: BTreeSet<String>,
    /// The qualified names of its procs in other namespaces that have a
    /// bundled command's tail, which such an import may bring.
    pub namesakes: BTreeSet<String>,
}

/// The bundled commands that a set of files may give another meaning.
#[derive(Debug, Clone, Default)]
pub(crate) struct Redefined {
    /// [`Redefines::procs`].
    pub(crate) by_proc: BTreeSet<String>,
    /// Those by other means.
    pub(crate) otherwise: BTreeSet<String>,
}

impl Redefined {
    /// What the files with these facts redefine together.
    pub(crate) fn by(files: &[&Redefines]) -> Redefined {
        let mut found = Redefined::default();
        for file in files {
            found.by_proc.extend(file.procs.iter().cloned());
            found.otherwise.extend(file.others.iter().cloned());
        }
        for pattern in files.iter().flat_map(|file| &file.imports) {
            let from = namespace_of(pattern);
            let brought = files
                .iter()
                .flat_map(|file| &file.namesakes)
                .filter(|name| namespace_of(name) == from)
                .map(|name| tail(name))
                .filter(|name| string_match(tail(pattern), name));
            found.otherwise.extend(brought.map(str::to_owned));
        }
        found
    }
}

/// [`FileSummary::redefines`](super::FileSummary::redefines) of a file with
/// the procs `procs`.
pub(super) fn redefines(
    model: &FileModel,
    registry: &Registry,
    procs: &[ProcSummary],
) -> Redefines {
    let mut found = Redefines::default();
    for proc in procs {
        let qualified = canonical(&proc.qualified);
        if is_bundled(registry, &qualified) {
            found
                .procs
                .insert(qualified.trim_start_matches("::").to_owned());
        } else if is_bundled(registry, tail(&qualified)) {
            found.namesakes.insert(qualified);
        }
    }
    found.add_replaced(model, registry);
    found
}

/// A command that may give a bundled command's name to another: its path and
/// its words.
type Words<'m> = (&'m [String], &'m [WordShape]);

/// The commands of a file, those of possible scripts included, that may give
/// a name to another command, each with the namespace it runs in: `""` when
/// plume can't name it.
pub(super) fn may_replace(model: &FileModel) -> impl Iterator<Item = (Words<'_>, &str)> {
    // The file's own `proc`s are in `FileSummary::procs`.
    let own = model
        .commands
        .iter()
        .filter(|c| !c.placement.foreign && c.path != ["proc"])
        .map(|c| ((c.path.as_slice(), c.shapes.as_slice()), &*c.namespace));
    let possible = model.possible_commands.iter().filter_map(|c| {
        let holder = model.commands.get(c.holder)?;
        (!holder.placement.foreign)
            .then_some(((c.path.as_slice(), c.shapes.as_slice()), &*holder.namespace))
    });
    own.chain(possible)
        .filter(|((path, _), _)| match path.first() {
            Some(first) => matches!(first.as_str(), "rename" | "interp" | "namespace" | "proc"),
            None => false,
        })
}

impl Redefines {
    /// Adds what the commands of [`may_replace`] give another meaning. A
    /// `rename` that gives a command the name it had before an earlier `rename`
    /// of the file (`rename set _set; ...; rename _set set`) puts it back.
    fn add_replaced(&mut self, model: &FileModel, registry: &Registry) {
        // The names of each literal `rename`, qualified: from, to.
        let renamed = |(path, shapes): Words, namespace: &str| {
            let name = |i: usize| {
                let namespace = if namespace.is_empty() {
                    "::"
                } else {
                    namespace
                };
                let name = value_at(shapes, i).filter(|name| !name.is_empty())?;
                Some(canonical(&qualify(namespace, name)))
            };
            (path == ["rename"]).then(|| Some((name(1)?, name(2)?)))?
        };
        let mut earlier: BTreeSet<(String, String)> = BTreeSet::new();
        for (words, namespace) in may_replace(model) {
            if let Some((from, to)) = renamed(words, namespace) {
                let puts_back = earlier.contains(&(to.clone(), from.clone()));
                earlier.insert((from, to));
                if puts_back {
                    continue;
                }
            }
            self.add(registry, words, namespace);
        }
    }

    /// Adds what the command `words`, run in `namespace`, gives another
    /// meaning.
    ///
    /// `interp alias` makes its command from a relative name in the global
    /// namespace, wherever it runs; `rename` and `namespace import` in the
    /// one they run in (tclsh 8.6). An import without `-force` of a command
    /// that exists fails, so one that names a bundled command follows a
    /// `rename` of it.
    fn add(&mut self, registry: &Registry, (path, shapes): Words, namespace: &str) {
        let path: Vec<&str> = path.iter().map(String::as_str).collect();
        // Where plume can't name the namespace, it may be the global one.
        let namespace = if namespace.is_empty() {
            "::"
        } else {
            namespace
        };
        match path.as_slice() {
            ["rename"] if shapes.len() == 3 => self.name(registry, namespace, value_at(shapes, 2)),
            ["proc"] if shapes.len() == 4 => self.name(registry, namespace, value_at(shapes, 1)),
            // `interp alias {} NAME {} TARGET ...`; a computed path is taken
            // for a child's, whose commands are its own.
            ["interp", "alias"] if shapes.len() >= 6 && value_at(shapes, 2) == Some("") => {
                self.name(registry, "::", value_at(shapes, 3));
            }
            ["namespace", "import"] if namespace == "::" => {
                let force = value_at(shapes, 2) == Some("-force");
                let given = shapes.iter().skip(if force { 3 } else { 2 });
                for pattern in given.filter_map(WordShape::value) {
                    let name = tail(pattern);
                    if !name.contains(['*', '?', '[', '\\']) {
                        self.name(registry, "::", Some(name));
                    } else if force {
                        self.imports.insert(canonical(&qualify("::", pattern)));
                    }
                }
            }
            _ => {}
        }
    }

    /// Adds `name`, written in `namespace`, when it is a bundled command's.
    fn name(&mut self, registry: &Registry, namespace: &str, name: Option<&str>) {
        let Some(name) = name.filter(|name| !name.is_empty()) else {
            return;
        };
        let qualified = canonical(&qualify(namespace, name));
        if is_bundled(registry, &qualified) {
            self.others
                .insert(qualified.trim_start_matches("::").to_owned());
        }
    }
}

/// The bundled commands, without a leading `::`, that the file itself may give
/// another meaning by `rename`, `interp alias` or `namespace import`, or by a
/// `proc` in a script it passes to an unknown command.
#[must_use]
pub fn redefined_commands(model: &FileModel, registry: &Registry) -> BTreeSet<String> {
    // `redefines` of its procs would count one that a call runs before.
    let mut found = Redefines::default();
    found.add_replaced(model, registry);
    found.others
}

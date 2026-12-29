//! The command registry.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use plume_syntax::{Dialect, WordShape};

use crate::bind::bind_sig;
use crate::binding::{Binding, Role};

use crate::load::{SignatureError, parse_signatures};
use crate::model::CommandSig;

/// `(origin, text)` of every bundled signature file.
const BUNDLED: &[(&str, &str)] = &[
    ("bundled:core.toml", include_str!("../data/core.toml")),
    (
        "bundled:ensembles.toml",
        include_str!("../data/ensembles.toml"),
    ),
    ("bundled:tcloo.toml", include_str!("../data/tcloo.toml")),
    (
        "bundled:packages.toml",
        include_str!("../data/packages.toml"),
    ),
    ("bundled:math.toml", include_str!("../data/math.toml")),
];

/// The known command signatures, by name.
#[derive(Debug, Clone, Default)]
pub struct Registry {
    commands: HashMap<String, CommandSig>,
    /// The names the bundled data describes, whatever replaced them since.
    bundled: HashSet<String>,
    /// The namespaces of those names, by the last part.
    bundled_namespaces: HashMap<String, Vec<String>>,
    /// Whether `if` marks no arm as never run
    /// ([`Registry::reading_never_run`]).
    reads_never_run: bool,
}

impl Registry {
    /// A registry that knows no command.
    #[must_use]
    pub fn empty() -> Registry {
        Registry::default()
    }

    /// Every bundled data file.
    ///
    /// # Panics
    ///
    /// Only if the bundled data is invalid, which `tests/bundled.rs` rules
    /// out.
    #[must_use]
    pub fn bundled() -> Registry {
        let mut r = Registry::empty();
        for (origin, text) in BUNDLED {
            if let Err(e) = r.add_toml(text, origin) {
                panic!("invalid bundled signature data: {e}");
            }
        }
        r.bundled = r.commands.keys().cloned().collect();
        for name in &r.bundled {
            let (namespace, tail) = name.rsplit_once("::").unwrap_or(("", name));
            let namespaces = r.bundled_namespaces.entry(tail.to_owned()).or_default();
            namespaces.push(namespace.to_owned());
        }
        r
    }

    /// Adds the commands of one signature file given as text; `origin` names
    /// it in errors. All-or-nothing; a command with an existing name
    /// replaces it.
    ///
    /// # Errors
    ///
    /// The first problem [`parse_signatures`] finds; nothing is added then.
    pub fn add_toml(&mut self, text: &str, origin: &str) -> Result<(), SignatureError> {
        for sig in parse_signatures(text, origin)? {
            self.commands.insert(sig.name.clone(), sig);
        }
        Ok(())
    }

    /// Adds the commands of the signature file at `path`, as
    /// [`Registry::add_toml`] does.
    ///
    /// # Errors
    ///
    /// The file can't be read, or [`parse_signatures`] rejects its text.
    pub fn load_file(&mut self, path: &Path) -> Result<(), SignatureError> {
        let origin = path.display().to_string();
        let text = std::fs::read_to_string(path).map_err(|e| SignatureError {
            origin: origin.clone(),
            line: None,
            message: e.to_string(),
        })?;
        self.add_toml(&text, &origin)
    }

    /// This registry, except that `if` marks no arm as never run: a file
    /// parsed and analyzed with it reads such arms as code that may run,
    /// which navigation does for a position in one. Lint never gets it.
    #[must_use]
    pub fn reading_never_run(&self) -> Registry {
        Registry {
            reads_never_run: true,
            ..self.clone()
        }
    }

    /// Whether this is a registry of [`Registry::reading_never_run`].
    #[must_use]
    pub fn reads_never_run(&self) -> bool {
        self.reads_never_run
    }

    /// Looks up a command, ignoring one leading `::`.
    #[must_use]
    pub fn get(&self, name: &str) -> Option<&CommandSig> {
        self.commands.get(name.strip_prefix("::").unwrap_or(name))
    }

    /// Whether the bundled data describes a command (a built-in, or a
    /// command of a package that ships with Tcl), ignoring one leading `::`.
    #[must_use]
    pub fn is_bundled(&self, name: &str) -> bool {
        self.bundled
            .contains(name.strip_prefix("::").unwrap_or(name))
    }

    /// The namespaces with a bundled command called `tail`, the global one as
    /// an empty name: `msgcat` for `mcset`.
    #[must_use]
    pub fn bundled_namespaces(&self, tail: &str) -> &[String] {
        self.bundled_namespaces.get(tail).map_or(&[], Vec::as_slice)
    }

    /// The names of the bundled commands ([`Registry::is_bundled`]), in no
    /// particular order.
    pub fn bundled_names(&self) -> impl Iterator<Item = &str> {
        self.bundled.iter().map(String::as_str)
    }

    /// Looks up a command as a script of `dialect` sees it: in a `TclOO`
    /// definition script an unqualified name is a definition command first
    /// (`method` is `oo::define::method`), then an ordinary one.
    #[must_use]
    pub fn lookup(&self, dialect: Dialect, name: &str) -> Option<&CommandSig> {
        let prefix = match dialect {
            Dialect::Tcl => return self.get(name),
            Dialect::OoDefine => "oo::define::",
            Dialect::OoObjDefine => "oo::objdefine::",
        };
        if !name.contains("::")
            && let Some(sig) = self.get(&format!("{prefix}{name}"))
        {
            return Some(sig);
        }
        self.get(name)
    }

    /// Binds a whole command, command word included. `None` for an unknown
    /// command and for a command word that is expanded or not literal.
    #[must_use]
    pub fn bind(&self, dialect: Dialect, words: &[WordShape]) -> Option<Binding> {
        let word = words.first()?;
        if word.expanded {
            return None;
        }
        let sig = self.lookup(dialect, word.literal.as_deref()?)?;
        let mut roles = vec![Role::Unbound; words.len()];
        roles[0] = Role::Command;
        Some(bind_sig(self, dialect, sig, words, 1, roles))
    }

    /// The name of every command, in no particular order.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.commands.keys().map(String::as_str)
    }
}

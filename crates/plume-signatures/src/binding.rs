//! The result of binding a command's words to a signature.

use crate::model::ArgType;

/// What each word of a command is. `roles.len()` always equals the number of
/// words that were bound.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Binding {
    /// The role of each word, the command word first.
    pub roles: Vec<Role>,
    /// Whether every word was bound.
    pub status: BindStatus,
}

/// What one word of a bound command is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Role {
    /// The command name.
    Command,
    /// A subcommand name.
    Subcommand,
    /// A fixed word: `else` of an irregular command, or an argument of kind
    /// `keyword`.
    Keyword,
    /// An option name.
    Option,
    /// The value of the option before it.
    OptionValue(ArgType),
    /// The `--` that ends the options.
    EndOfOptions,
    /// A positional argument.
    Arg(ArgType),
    /// A word the binder gave no role: it stopped before it, or the call is
    /// in error.
    Unbound,
}

impl Role {
    /// Whether the word is one Tcl never runs: an arm or condition of `if`
    /// that a literal condition rules out. Its substitutions still happen
    /// when it isn't braced.
    #[must_use]
    pub fn never_runs(&self) -> bool {
        matches!(self, Role::Arg(ArgType::DeadScript | ArgType::DeadExpr))
    }

    /// Whether the word is plain data, or one the binder gave no role.
    #[must_use]
    pub fn is_data(&self) -> bool {
        match self {
            Role::Arg(ty) | Role::OptionValue(ty) => ty.is_value(),
            Role::Unbound => true,
            _ => false,
        }
    }
}

/// How a binding ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BindStatus {
    /// Every word has a role.
    Complete,
    /// A word the binder can't read statically stopped it. Nothing after the
    /// last subcommand is bound.
    Dynamic,
    /// The call matches no form of the signature.
    Error(BindError),
}

/// Why a call doesn't match its signature.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BindError {
    /// The kind of mismatch.
    pub kind: BindErrorKind,
    /// The offending word, or `None` when the error is about a missing one.
    pub word: Option<usize>,
}

/// The ways a call can fail to match its signature.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BindErrorKind {
    /// Too few or too many arguments.
    WrongArgs,
    /// A word that names none of the subcommands.
    UnknownSubcommand,
    /// A word that is a prefix of several subcommands.
    AmbiguousSubcommand,
    /// A word that names none of the options.
    UnknownOption,
    /// A word that is a prefix of several options.
    AmbiguousOption,
    /// An option that takes a value is the last word.
    MissingOptionValue,
    /// A required option was not given.
    MissingOption,
}

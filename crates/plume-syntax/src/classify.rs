//! Argument classification: deciding how each word of a command should be
//! interpreted (plain value, nested script, expression, list, …).
//!
//! The parser asks an [`ArgClassifier`] about every command once its words
//! are known, and uses the answer to decide which braced words are re-parsed
//! as nested syntax.

/// How a single command word should be interpreted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArgKind {
    /// An ordinary value; parsed as written.
    Value,
    /// A Tcl script (e.g. the body of `proc`, `if`, `foreach`).
    Script,
    /// An expression (e.g. the condition of `if`, the argument of `expr`).
    Expr,
    /// A Tcl list.
    List,
    /// A `proc`-style parameter list.
    ParamList,
    /// An `apply` lambda: a list of a parameter list, a body script and an
    /// optional namespace.
    Lambda,
    /// A `switch` arm list: alternating patterns and body scripts.
    SwitchArms,
    /// A `TclOO` definition script (e.g. the body of `oo::define`): a script
    /// whose commands are classified with [`Dialect::OoDefine`].
    OoDefineScript,
    /// A `TclOO` object definition script (e.g. the body of `oo::objdefine`):
    /// a script whose commands are classified with [`Dialect::OoObjDefine`].
    OoObjDefineScript,
    /// A script that never runs (an arm of `if` ruled out by a literal
    /// condition): read as [`ArgKind::Script`] when it parses, and left as
    /// text, with no error, when it doesn't.
    DeadScript,
    /// An expression that is never evaluated, read as [`ArgKind::Expr`] or
    /// left as text as [`ArgKind::DeadScript`] is.
    DeadExpr,
}

/// Which command table applies to the commands of a script.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Dialect {
    /// Ordinary Tcl: the top-level script, bodies, and `[…]` scripts.
    #[default]
    Tcl,
    /// Inside an `oo::define` / `oo::class create` definition script.
    OoDefine,
    /// Inside an `oo::objdefine` / `oo::object` definition script.
    OoObjDefine,
}

/// What the classifier gets to see about one word of a command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WordShape {
    /// The word's literal value, when it has one that is known statically.
    pub literal: Option<String>,
    /// Whether the word is delimited by braces.
    pub braced: bool,
    /// Whether the word carries the `{*}` expansion prefix.
    pub expanded: bool,
}

impl WordShape {
    /// The literal of a word that isn't expanded: what the command is given
    /// as this argument.
    #[must_use]
    pub fn value(&self) -> Option<&str> {
        if self.expanded {
            return None;
        }
        self.literal.as_deref()
    }

    /// Whether the word is only text: bare or quoted, with no substitution,
    /// so there is nothing in it to look for.
    #[must_use]
    pub fn has_no_parts(&self) -> bool {
        !self.braced && self.literal.is_some()
    }
}

/// Decides the [`ArgKind`] of each word in a command.
pub trait ArgClassifier {
    /// Classify `words` (the command name first) of a command that sits in a
    /// script of the given `dialect`. The returned `Vec` may be shorter than
    /// `words`; missing entries mean [`ArgKind::Value`].
    fn classify(&self, dialect: Dialect, words: &[WordShape]) -> Vec<ArgKind>;
}

/// A classifier that knows no commands: every word is a [`ArgKind::Value`].
#[derive(Debug, Clone, Copy, Default)]
pub struct NullClassifier;

impl ArgClassifier for NullClassifier {
    fn classify(&self, _dialect: Dialect, _words: &[WordShape]) -> Vec<ArgKind> {
        Vec::new()
    }
}

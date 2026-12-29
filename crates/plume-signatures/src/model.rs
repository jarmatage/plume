//! The signature model.

use std::sync::Arc;

/// The signature of a command or of one of its subcommands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandSig {
    /// The command name without a leading `::`, or the subcommand word.
    pub name: String,
    /// The usage line, for editor hover.
    pub synopsis: Option<String>,
    /// A one-line description, for editor hover.
    pub summary: Option<String>,
    /// A subcommand that matches only its full name, never a prefix.
    pub exact: bool,
    /// The subcommand a call binds as when it gives no subcommand word.
    pub default_subcommand: Option<String>,
    /// How the words after the name are bound.
    pub body: SigBody,
}

/// What follows a command name. A command with no body is
/// `Forms(vec![Form::default()])`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SigBody {
    /// Alternative argument lists; a call binds to the first one it matches.
    Forms(Vec<Form>),
    /// An ensemble: the next word names one of these.
    Subcommands(Vec<CommandSig>),
    /// A command too irregular for data, bound by Rust code.
    Handler(Handler),
}

/// One argument list of a command: its options, then its positional
/// arguments.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Form {
    /// The options the form accepts.
    pub options: Vec<OptionSpec>,
    /// Whether a `--` word ends the options.
    pub end_of_options: bool,
    /// How many of `args` come before the options.
    pub options_after: usize,
    /// The positional arguments, in order.
    pub args: Vec<Arg>,
}

/// An option of a [`Form`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OptionSpec {
    /// The option as written, with its leading `-`.
    pub name: String,
    /// The type of the word the option takes; `None` for a flag.
    pub value: Option<ArgType>,
    /// Whether a call must give the option.
    pub required: bool,
    /// Whether the option may be given more than once. Recorded only: the
    /// binder accepts a repeated option either way.
    pub repeatable: bool,
    /// Matches only its full name, never a prefix.
    pub exact: bool,
}

/// A positional argument of a [`Form`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Arg {
    /// The name shown in messages and hover.
    pub name: String,
    /// What the word is.
    pub ty: ArgType,
    /// How many words the argument takes.
    pub arity: Arity,
}

/// How many words an [`Arg`] takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Arity {
    /// Exactly one.
    Required,
    /// One or none.
    Optional,
    /// Any number, none included.
    Variadic,
}

/// What a word of a command is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArgType {
    /// Plain data.
    Value,
    /// Plain data that a literal can get wrong ([`crate::literal_errors`]).
    Literal(LiteralKind),
    /// A fixed word: a literal that isn't one of these makes the form not
    /// match. The binder gives such a word [`Role::Keyword`](crate::Role).
    Keyword(Arc<Choices>),
    /// A Tcl script, and where it runs.
    Script(ScriptContext),
    /// An `expr` expression.
    Expr,
    /// A variable name.
    Var(VarRef),
    /// A list of variable names, like `foreach`'s.
    VarList(VarRef),
    /// A `proc` parameter list.
    ParamList,
    /// An `apply` lambda: `{params body ?namespace?}`.
    Lambda,
    /// A braced `switch` list of patterns and bodies.
    SwitchArms,
    /// A `TclOO` class definition script.
    OoDefineScript,
    /// A `TclOO` object definition script.
    OoObjDefineScript,
    /// A package name.
    PackageName,
    /// A package version or version requirement.
    PackageVersion,
    /// A script that never runs: an arm of `if` that a literal condition
    /// rules out. Only the `if` handler gives it.
    DeadScript,
    /// A condition of `if` that is never evaluated, coming after one that is
    /// literally true. Only the `if` handler gives it.
    DeadExpr,
}

impl ArgType {
    /// Whether the word is plain data, whatever a literal must look like.
    #[must_use]
    pub fn is_value(&self) -> bool {
        matches!(self, ArgType::Value | ArgType::Literal(_))
    }
}

/// What a word of plain data must be for Tcl 8.6 to accept it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LiteralKind {
    /// An integer of any size.
    Integer,
    /// A list or string index: `3`, `end-1`, `1+2`.
    Index,
    /// An index, or a list of the indexes of nested lists.
    IndexList,
    /// A boolean word, a unique prefix of one, or a number.
    Boolean,
    /// A dictionary.
    Dict,
    /// A list with an even number of elements, like that of `array set`.
    EvenList,
    /// The mapping of `string map`, an even list with its own message.
    CharMap,
    /// One of a fixed set of words.
    Choice(Arc<Choices>),
    /// The access mode of `open`.
    AccessMode,
    /// The code of `return -code` and of an `on` handler of `try`.
    CompletionCode,
    /// The words of `return`: pairs of an option and a value, then an
    /// optional result.
    ReturnOptions,
    /// The options of `fconfigure`: pairs of a name and a value.
    ChannelOptions,
    /// The format string of `format`; the rest of the call are its values.
    FormatString,
    /// The format string of `scan`; the rest of the call are its variables.
    ScanFormat,
    /// A regular expression.
    Regexp,
    /// The name of an encoding.
    Encoding,
    /// The list of `lsort`, whose elements are what its options say.
    SortList,
}

/// The words an argument may be.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choices {
    /// What a message calls the argument: `bad NOUN "x": must be ...`.
    pub noun: String,
    /// The words, in the order a message lists them.
    pub words: Vec<String>,
    /// Whether a word must be written in full, not as a unique prefix.
    pub exact: bool,
}

/// What a command does with a variable it is given by name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VarRef {
    /// Whether the command reads or writes the variable.
    pub access: VarAccess,
    /// Whether the command can create the variable.
    pub creates: bool,
}

/// How a command uses a variable it is given by name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VarAccess {
    /// Reads it.
    Read,
    /// Sets it.
    Write,
    /// Reads and sets it, like `incr`.
    ReadWrite,
    /// Named but neither read nor written (like `info exists`).
    Name,
}

/// Where a script argument runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScriptContext {
    /// In the scope of the command, like the body of `if`.
    Same,
    /// At global level, like the script of `after`.
    Global,
    /// In a namespace, like the body of `namespace eval`.
    Namespace,
    /// In a new procedure scope, like the body of `proc`.
    Proc,
    /// In the scope that called the current procedure, like `uplevel 1`.
    Caller,
}

/// The Rust code that binds an irregular command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Handler {
    /// `if`, with its `then`, `elseif` and `else` keywords.
    If,
    /// `switch`, with inline arms or a braced arm list.
    Switch,
    /// `try`, with its `on`, `trap` and `finally` clauses.
    Try,
    /// `foreach`: pairs of a variable list and a list, then a body.
    Foreach,
    /// `lmap`, bound as `foreach` is.
    Lmap,
    /// `variable`: pairs of a name and a value, the last value optional.
    Variable,
    /// `upvar`: an optional level, then pairs of another scope's variable
    /// and a local one.
    Upvar,
    /// `namespace upvar`: a namespace, then pairs of its variable and a
    /// local one.
    NamespaceUpvar,
    /// `uplevel`: an optional level, then a script or its pieces.
    Uplevel,
    /// `dict update`: pairs of a key and a variable, then a body.
    DictUpdate,
    /// `dict filter`, whose `script` form takes variables and a body.
    DictFilter,
    /// `after`, whose subcommands share its position with a delay.
    After,
    /// `oo::define`: a class, then a definition script or one definition
    /// command inline.
    OoDefine,
    /// `oo::objdefine`: an object, then a definition script or one
    /// definition command inline.
    OoObjDefine,
    /// `self` in a class definition: an object definition script or one
    /// object definition command inline.
    OoDefineSelf,
}

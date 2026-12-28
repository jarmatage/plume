//! The semantic model of one file: its commands, scopes, procs, classes and
//! variable events, as every lint rule reads them.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use plume_signatures::{ArgType, Binding, Role};
use plume_syntax::{Dialect, SyntaxKind, SyntaxNode, TextRange, TextSize, WordShape};
use serde::{Deserialize, Serialize};

use crate::names::{qualify, tail};

/// An index into [`FileModel::commands`]: pre-order, so source order.
pub type CommandId = usize;
/// An index into [`FileModel::scopes`]; 0 is the file's global scope.
pub type ScopeId = usize;
/// An index into [`FileModel::procs`].
pub type ProcId = usize;

/// Everything single-file analysis knows about a file.
#[derive(Debug, Clone)]
pub struct FileModel {
    /// Every command of the file, in source order.
    pub commands: Vec<Command>,
    /// The variable scopes; the first is the file's global scope.
    pub scopes: Vec<Scope>,
    /// The `proc` definitions, in source order.
    pub procs: Vec<ProcDef>,
    /// The `TclOO` classes the file creates or defines, one entry per class.
    pub classes: Vec<ClassDef>,
    /// The objects `X create NAME …` makes, for a literal `X` other than
    /// `oo::class` and `oo::object`.
    pub objects: Vec<ObjectDef>,
    /// The object words of the literal `oo::objdefine` commands, as written,
    /// and the classes `oo::define … self …` defines the class object of
    /// (by key in a definition script).
    pub objdefined: Vec<String>,
    /// Some `oo::objdefine` names its object by a word that isn't literal
    /// (`oo::objdefine [self] ...`, `oo::objdefine $o ...`), or some
    /// `oo::define … self …` a class plume can't name.
    pub dynamic_objdefine: bool,
    /// What the literal `oo::objdefine` commands give their objects.
    pub object_methods: Vec<ObjectMethods>,
    /// The class of the object each command's word 0 names, for the commands
    /// [`FileModel::receiver_class`] answers for.
    pub(crate) receivers: HashMap<CommandId, NameRef>,
    /// The definitions that may declare variables for a class plume can't
    /// name, which may be a class of another file.
    pub unresolved_variables: Vec<UnresolvedClass>,
    /// Sorted by range start, then by push order. That is source order, not
    /// the order Tcl runs them in: in `set x [expr {$x + 1}]` the write of
    /// `x` comes before the read that runs first. Rules that need run order
    /// (dominance) must allow for it.
    pub events: Vec<VarEvent>,
    /// The events of names that start with `::`, which they keep: `$::x`,
    /// `${::x}` and the names that commands plume can see into are given. Their
    /// variables are in no scope of the file; [`VarEvent::scope`] is where the
    /// command runs. In source order.
    pub qualified_events: Vec<VarEvent>,
    /// The scripts parsed from braced words of commands plume can't see
    /// into, in the order they were parsed. `noqa` reads
    /// their comments.
    pub possible_scripts: Vec<PossibleScript>,
    /// Every command of those scripts, at any depth, with the commands of
    /// the scripts nested in their bundled commands; in the order they were
    /// walked. They are in no other list, and only facts that make plume
    /// abstain read them.
    pub possible_commands: Vec<PossibleCommand>,
    /// How each proc, by [`ProcId`], reaches into its callers' frames,
    /// through the file's own calls too.
    pub proc_reach: Vec<Reach>,
    /// The [`TailCall`]s in proc bodies, with the proc, those of possible
    /// scripts included.
    pub tail_calls: Vec<(ProcId, TailCall)>,
    /// The [`TailCall`]s in method bodies, with the command that is or holds
    /// each.
    pub method_tail_calls: Vec<(CommandId, TailCall)>,
    /// The commands of the proc bodies that are one literal word without
    /// braces (`proc w {} helper`), which open no scope: only the facts that
    /// make plume abstain read them.
    pub word_bodies: Vec<BodyCommand>,
    /// The classes with a method body that links names or runs code in its
    /// caller's frame ([`FileSummary::reaching_methods`]).
    ///
    /// [`FileSummary::reaching_methods`]: crate::FileSummary::reaching_methods
    pub reaching_methods: BTreeMap<String, u8>,
    /// The names some proc or lambda of the file links from a caller's frame
    /// with `upvar`, array indexes left off.
    pub linked_from_callers: BTreeSet<String>,
    /// The classes with a constructor that reaches its caller, as
    /// `reaching_methods`, which counts them too.
    pub reaching_constructors: BTreeMap<String, u8>,
    /// The variables that a method of the file sets one frame up or more
    /// under a literal name (`uplevel 1 {set v 1}`, `upvar 1 v x`), and those
    /// that a proc sets two or more up, which a method may call.
    pub set_in_callers: BTreeSet<String>,
    /// What is between the braces of each word Tcl never runs (an arm or
    /// condition of `if` that a literal condition rules out), in source
    /// order. Nothing in them is in the other lists, and no rule reports
    /// anything there.
    pub never_run: Vec<TextRange>,
    /// The ensembles, without a leading `::`, that a `namespace ensemble
    /// configure` may give other subcommands.
    pub reconfigured: BTreeSet<String>,
}

/// A command of a proc body that is one literal word without braces
/// ([`FileModel::word_bodies`]).
#[derive(Debug, Clone)]
pub struct BodyCommand {
    /// The proc.
    pub proc: ProcId,
    /// The namespace the body runs in.
    pub namespace: String,
    /// The words; their ranges are those of the parse of the body's text, not
    /// of the file.
    pub words: Vec<SyntaxNode>,
    /// What the parser's classifier saw of each word.
    pub shapes: Vec<WordShape>,
    /// As [`PossibleCommand::path`].
    pub path: Vec<String>,
}

/// How a proc reaches into the frames of its callers with `upvar` or
/// `uplevel`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reach {
    /// How many frames up it links or runs code by names or scripts the call
    /// doesn't show: 0 for none, [`u8::MAX`] for any number.
    pub levels: u8,
    /// One frame up, it links the names or runs the scripts its parameters
    /// hold, so a call that computes an argument may name any variable.
    pub by_args: bool,
    /// `by_args`, and some parameter is run as a script: a script a caller
    /// passes on may itself reach a frame further up. A name can't: `upvar 1
    /// $n v` links a variable of the calling frame alone.
    pub by_script: bool,
}

impl Reach {
    /// A reach of `levels` frames, by nothing a parameter holds.
    pub(crate) fn up(levels: u8) -> Reach {
        Reach {
            levels,
            ..Reach::default()
        }
    }

    /// Adds `other`; whether that changed anything.
    pub(crate) fn merge(&mut self, other: Reach) -> bool {
        let old = *self;
        self.levels = self.levels.max(other.levels);
        self.by_args |= other.by_args;
        self.by_script |= other.by_script;
        *self != old
    }

    /// How a caller reaches its own callers through a call of a proc with
    /// this reach: one frame less, or by its arguments, when the call
    /// computes one, if they are run as scripts.
    pub(crate) fn through_call(self, computes_argument: bool) -> Reach {
        let by_args = self.by_script && computes_argument;
        Reach {
            levels: match self.levels {
                u8::MAX => u8::MAX,
                levels => levels.saturating_sub(1),
            },
            by_args,
            by_script: by_args,
        }
    }

    /// [`Reach::through_call`] for a `tailcall`, which runs the proc in the
    /// caller's place: the whole reach. What it reaches by its arguments
    /// stays so when the call passes on nothing but its parameters'
    /// values; other arguments aren't in the caller's own call.
    pub(crate) fn through_tail_call(self, passes_params: bool) -> Reach {
        if self.by_args && !passes_params {
            return Reach::up(self.levels.max(1));
        }
        self
    }

    /// Whether a call of a proc with this reach may link names or run code
    /// in the frame it runs in.
    pub(crate) fn reaches(self, computes_argument: bool) -> bool {
        self.levels >= 1 || (self.by_args && computes_argument)
    }
}

/// A `tailcall NAME arg ...` with a literal name that isn't a bundled
/// command's.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct TailCall {
    /// The command name as written.
    pub name: String,
    /// The namespace the call runs in.
    pub namespace: String,
    /// Every argument is a parameter's value, or there is none.
    pub passes_params: bool,
}

/// An `oo::define` that may declare variables for a class plume can't
/// name: its class word isn't literal, or is relative in a namespace other
/// than the global one (where Tcl also finds a global class).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnresolvedClass {
    /// The relative class name written, without a leading `::`; `None`
    /// when it may be any class.
    pub relative: Option<String>,
    /// The class the definition is recorded for ([`ClassDef::name`]),
    /// which has its declarations itself.
    pub key: Option<String>,
}

/// A braced word's text parsed as a script it may be.
#[derive(Debug, Clone)]
pub struct PossibleScript {
    /// The root of the parse; its ranges start at 0.
    pub node: SyntaxNode,
    /// Where the parsed text starts in the file.
    pub offset: TextSize,
}

/// A command of a possible script ([`FileModel::possible_commands`]). It
/// may run in the scope of the command that holds the script, or anywhere
/// else, or never.
#[derive(Debug, Clone)]
pub struct PossibleCommand {
    /// The file's own command whose braced word holds the outermost script.
    pub holder: CommandId,
    /// The command, in the file.
    pub range: TextRange,
    /// The words, as [`Command::words`]; their ranges are those of the
    /// parse they come from, not of the file.
    pub words: Vec<SyntaxNode>,
    /// What the parser's classifier saw of each word.
    pub shapes: Vec<WordShape>,
    /// The registry's command path when it binds the command and no proc of
    /// the file shadows it; else empty.
    pub path: Vec<String>,
}

/// One `COMMAND` node of the file, anywhere in it.
#[derive(Debug, Clone)]
pub struct Command {
    /// The `COMMAND` node.
    pub node: SyntaxNode,
    /// The `BARE_WORD` / `BRACED_WORD` / `QUOTED_WORD` children.
    pub words: Vec<SyntaxNode>,
    /// What the parser's classifier saw of each word, in the order of `words`.
    pub shapes: Vec<WordShape>,
    /// The command table of the script the command is in.
    pub dialect: Dialect,
    /// The literal of word 0, as written.
    pub name: Option<String>,
    /// What the command calls.
    pub target: Target,
    /// `Some` iff `target` is [`Target::Signature`].
    pub binding: Option<Binding>,
    /// The [`Registry::command_path`](plume_signatures::Registry::command_path)
    /// of the binding; empty without one.
    pub path: Vec<String>,
    /// The variable scope the command runs in.
    pub scope: ScopeId,
    /// `"::"` or `"::a::b"`; `""` when unknowable (method bodies, ...).
    pub namespace: String,
    /// The enclosing commands in the same scope, outermost first, ending
    /// with this command. A `Script(Global)` script in scope 0 (`after 0
    /// {…}`, `uplevel #0 {…}` at the top level) continues the chain of its
    /// command, though it may run at another time.
    pub chain: Vec<CommandId>,
    /// The enclosing commands whose run includes this command's run,
    /// outermost first, ending with this command: like `chain`, but across
    /// the scopes of scripts that run right away (`namespace eval` and
    /// `inscope`, `uplevel`, `apply`, `interp eval`, ...). It starts afresh
    /// in a proc, method or lambda definition body and in a callback, whose
    /// errors the enclosing commands don't see.
    pub run_chain: Vec<CommandId>,
    /// Some enclosing command (in any scope) is not `namespace eval`.
    pub conditional: bool,
    /// When, and in which interpreter, the command runs.
    pub placement: Placement,
}

/// What the words and scopes around a command say about when, and in which
/// interpreter, it runs.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Placement {
    /// Some enclosing word is a callback, a `Script(Global)` word other
    /// than `uplevel #0` and `interp eval` (`after`, `fileevent`, `chan
    /// event`, `package ifneeded`, `trace` …): it runs at another time than
    /// the code around it.
    pub deferred: bool,
    /// Some enclosing word is the script of `interp eval PATH` with a path
    /// other than a literal `{}`: it runs in another interpreter.
    pub foreign: bool,
    /// Some enclosing scope is a proc, method or lambda body (through
    /// `namespace eval`, `uplevel #0`, ... in it too): it runs when the body
    /// does.
    pub in_proc: bool,
}

/// What a command calls.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// A registry signature; [`Command::binding`] holds the binding.
    Signature,
    /// A `proc` of this file.
    Proc(ProcId),
    /// A literal name plume knows nothing about (or a shadowed one).
    Unknown,
    /// A command word that isn't literal or is expanded.
    Dynamic,
}

/// A variable scope.
#[derive(Debug, Clone)]
pub struct Scope {
    /// What opened the scope.
    pub kind: ScopeKind,
    /// The `SCRIPT` (the file root for scope 0).
    pub body: SyntaxNode,
    /// `None`: unknown (e.g. `tcl::OptProc`); `Some(vec![])` for none.
    pub params: Option<Vec<Param>>,
    /// Why variables may be created that plume can't see.
    pub dynamic_writes: Option<Cause>,
    /// Why variables may be read that plume can't see.
    pub dynamic_reads: Option<Cause>,
    /// A method of a class this file doesn't create, or whose `variable`
    /// declarations it can't read: the class may declare any variable for
    /// it, which another file may show. Set instead of both
    /// dynamic flags; `plume-lint` reads it as both when the workspace
    /// doesn't know the class's declarations.
    pub class_dependent: bool,
    /// Commands whose expression calls `info exists` or `array exists`.
    pub guarded: Vec<Guard>,
}

/// Why plume can't see every variable of a scope: what holds for all of it
/// first, then its commands in source order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Cause {
    /// The parameters are computed.
    Params,
    /// A method of a class that plume can't name.
    NoClass,
    /// This command may set or read any variable, or a script that it holds.
    Command(CommandId),
}

/// A command whose expression calls `info exists` or `array exists`, so that
/// what it reads may be there only on some paths.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Guard {
    /// The whole command.
    pub range: TextRange,
    /// The variable that each of those calls asks for, an element as its array
    /// and without a leading `::`, and the call; `None` for a computed name,
    /// which may be any. There is at least one.
    pub asks: Vec<(Option<String>, TextRange)>,
}

impl Guard {
    /// Whether the command may test the variable `name`.
    #[must_use]
    pub fn covers(&self, name: &str) -> bool {
        let name = name.strip_prefix("::").unwrap_or(name);
        let mut asked = self.asks.iter().map(|(asked, _)| asked.as_deref());
        asked.any(|asked| asked.is_none_or(|asked| asked == name))
    }

    /// The variables it tests; `None` when it computes the name of one.
    #[must_use]
    pub fn tested(&self) -> Option<Vec<&str>> {
        self.asks.iter().map(|(name, _)| name.as_deref()).collect()
    }

    /// The call that asks for `name`, else one that may, else the first.
    #[must_use]
    pub fn asks_for(&self, name: &str) -> TextRange {
        let name = name.strip_prefix("::").unwrap_or(name);
        let of = |wanted: Option<&str>| {
            let mut asks = self.asks.iter();
            asks.find(|(asked, _)| asked.as_deref() == wanted)
        };
        let ask = of(Some(name)).or_else(|| of(None));
        ask.or(self.asks.first())
            .map_or(self.range, |(_, range)| *range)
    }
}

/// What a variable scope belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScopeKind {
    /// The top level of the file.
    Global,
    /// A `namespace eval` body; `""` when the namespace is unknowable.
    Namespace(String),
    /// The body of a `proc`.
    Proc(ProcId),
    /// The body of a method, constructor or destructor.
    Method {
        /// The class, keyed like [`ClassDef::name`]; `None` when plume can't
        /// name it.
        class: Option<String>,
        /// The body is the class's constructor.
        constructor: bool,
    },
    /// The body of an `apply` lambda, or of another command whose script runs
    /// in a frame of its own.
    Lambda,
    /// A script that runs somewhere plume can't see (`uplevel 1 {...}`).
    Opaque,
}

/// A `proc` definition.
#[derive(Debug, Clone)]
pub struct ProcDef {
    /// The name word's literal, as written.
    pub name: Option<String>,
    /// The fully qualified name; `None` when the name isn't literal or the
    /// namespace it is defined in is unknowable.
    pub qualified: Option<String>,
    /// The `proc` command.
    pub command: CommandId,
    /// `None` when the parameter list isn't literal or isn't valid.
    pub params: Option<Vec<Param>>,
    /// The body's scope; `None` when the body isn't a braced script.
    pub scope: Option<ScopeId>,
}

/// One formal parameter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Param {
    /// The parameter's name.
    pub name: String,
    /// The default value, for a `{name default}` parameter.
    pub default: Option<String>,
    /// The parameter's name in the source (the whole parameter list word
    /// when plume can't place it more precisely).
    pub range: TextRange,
}

/// A `TclOO` class the file defines or creates.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClassDef {
    /// The fully qualified class name, leading `::` stripped (`C`,
    /// `ns::C`).
    pub name: String,
    /// `oo::class create` of it appears in the file.
    pub created: bool,
    /// The names its definitions declare with `variable`.
    pub variables: Vec<String>,
    /// The words that declare them, in source order. Navigation reads
    /// them; the rules don't.
    pub variable_words: Vec<(String, TextRange)>,
    /// The name words of the file's `oo::class create` of it.
    pub created_at: Vec<TextRange>,
    /// The comment block above the first `oo::class create` of it.
    pub doc: Option<String>,
    /// What its definitions may change in ways plume can't see.
    pub dynamic: DynamicParts,
    /// The methods the file's definitions give it (`method`, `forward`),
    /// in source order. A destructor isn't one.
    pub methods: Vec<MethodDef>,
    /// The constructor its definitions leave it.
    pub constructor: Constructor,
    /// The `constructor` word of each definition that gives one, and the
    /// comment block above it. Navigation reads them.
    pub constructors_at: Vec<(TextRange, Option<String>)>,
    /// The classes its `superclass` definitions name.
    pub superclasses: Vec<NameRef>,
    /// The classes its `mixin` definitions name.
    pub mixins: Vec<NameRef>,
    /// The method names its `export` definitions name.
    pub exports: Vec<String>,
    /// The method names its `unexport` definitions name, without those that
    /// a later `method` or `forward` exports again and those of an
    /// `unexport` that may not run.
    pub unexports: Vec<String>,
    /// The words of `export`, `unexport`, `renamemethod`, `deletemethod`,
    /// `filter` and `forward ... my` that name a method. Rename reads them.
    pub method_words: Vec<(String, TextRange)>,
    /// Some definition may give, take or rename a method whose name plume
    /// can't read.
    pub unnamed_methods: bool,
}

/// The parts of a class that some definition in the file may change in ways
/// plume can't see.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DynamicParts {
    /// Some definition may declare variables plume can't see: a `variable`
    /// word that isn't literal or is expanded, a definition script or create
    /// body that isn't a braced literal, or a definition command whose
    /// binding isn't complete.
    pub variables: bool,
    /// Some definition may add, remove, rename or export methods plume can't
    /// see, or take calls of any of them: a method name or an
    /// `export`/`unexport` word that isn't literal or is expanded, any
    /// `deletemethod`, `renamemethod` or `filter`, or a
    /// definition plume can't read (see `variables`).
    pub methods: bool,
    /// Some definition may change its superclasses or mixins in ways plume
    /// can't see: a `superclass` or `mixin` word that isn't literal or is
    /// expanded, a slot operation other than `-append` and `-set`, or a
    /// definition plume can't read.
    pub supers: bool,
}

/// The constructor that a file's definitions leave a class.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Constructor {
    /// No definition gives it one.
    #[default]
    Absent,
    /// The last one's body is the empty string: Tcl deletes such a
    /// constructor (tclsh 8.6.14: `constructor {a} {}` accepts any
    /// arguments), so the class has none, but the definition may delete one
    /// that another file gives it.
    Empty,
    /// It has one whose params aren't a literal, valid list, or definitions
    /// that disagree may each be the last to run.
    Unreadable,
    /// It has one with these params.
    Params(Vec<Param>),
}

impl Constructor {
    /// Whether the class has a constructor.
    pub(crate) fn exists(&self) -> bool {
        matches!(self, Constructor::Unreadable | Constructor::Params(_))
    }

    /// The params of the constructor; `None` without one, or when they
    /// aren't known.
    pub(crate) fn params(&self) -> Option<&[Param]> {
        match self {
            Constructor::Params(params) => Some(params),
            _ => None,
        }
    }

    /// Whether both leave no constructor, which a deleted one is too, or one
    /// with the same params.
    pub(crate) fn agrees(&self, other: &Constructor) -> bool {
        self.exists() == other.exists() && same_optional_params(self.params(), other.params())
    }
}

impl ClassDef {
    /// A class with the name and nothing known about it.
    pub(crate) fn new(name: &str) -> ClassDef {
        ClassDef {
            name: name.to_owned(),
            created: false,
            variables: Vec::new(),
            variable_words: Vec::new(),
            created_at: Vec::new(),
            doc: None,
            dynamic: DynamicParts::default(),
            methods: Vec::new(),
            constructor: Constructor::Absent,
            constructors_at: Vec::new(),
            superclasses: Vec::new(),
            mixins: Vec::new(),
            exports: Vec::new(),
            unexports: Vec::new(),
            method_words: Vec::new(),
            unnamed_methods: false,
        }
    }
}

/// A name as written and the namespace it was written in (`""` when that is
/// unknowable).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct NameRef {
    /// The name as written.
    pub name: String,
    /// The namespace the name was written in: `"::"`, `"::a::b"`, or `""`.
    pub namespace: String,
}

/// What the file's `oo::objdefine` commands give an object.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ObjectMethods {
    /// Keyed like [`ClassDef::name`].
    pub object: String,
    /// The methods of `method` and `forward` definitions, in source order.
    pub methods: Vec<MethodDef>,
    /// Some definition may change its methods in a way that isn't only
    /// adding these: a definition other than `method`, `forward`,
    /// `export`, `unexport` and `variable`, a name that isn't literal, or
    /// a script plume can't read.
    pub opaque: bool,
}

/// A method a definition gives a class.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MethodDef {
    /// The method's name.
    pub name: String,
    /// `None` for a `forward`, or when the params aren't a literal, valid
    /// list.
    pub params: Option<Vec<Param>>,
    /// Whether a `forward` defines it.
    pub forward: bool,
    /// The definition command.
    pub range: TextRange,
    /// The name word.
    pub word: TextRange,
    /// The comment block above the definition command.
    pub doc: Option<String>,
}

/// An object made by `X create NAME …`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ObjectDef {
    /// Keyed like [`ClassDef::name`].
    pub name: String,
    /// `X`, with the namespace of the command.
    pub class: NameRef,
}

/// Something a command does with a variable.
#[derive(Debug, Clone)]
pub struct VarEvent {
    /// The scope the variable belongs to.
    pub scope: ScopeId,
    /// The variable's name, without an array index.
    pub name: String,
    /// What the command does with the variable.
    pub kind: VarEventKind,
    /// Whether the command uses it as a scalar or as an array.
    pub shape: VarShape,
    /// The word or substitution that names the variable; the empty range at
    /// the end of the command for a write that every branch of an `if`,
    /// `switch` or `try` makes.
    pub range: TextRange,
    /// The command that does it.
    pub command: CommandId,
    /// Whether the event surely happens when its command runs: `false` for a
    /// write that depends on the input, as the match variables of `regexp`
    /// and `scan` do.
    pub definite: bool,
    /// Whether plume only guesses that the word names a variable: a
    /// possible write of a bare word of a command plume can't see into, a
    /// mention of a value word, and what a script that may be data holds.
    /// Navigation reads it; the rules don't.
    pub guessed: bool,
}

/// What a command does with a variable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VarEventKind {
    /// Reads its value.
    Read,
    /// Sets it.
    Write {
        /// Whether the code is expected to read the value back, as after `set`
        /// or `incr`; `false` for a loop variable or a `catch` result.
        assignment: bool,
    },
    /// Makes the name refer to a variable of another scope (`global`, `upvar`,
    /// `variable`).
    Link,
    /// Receives it as a parameter of the scope.
    Param,
    /// May set it: a bare word passed to a command plume can't see into.
    PossibleWrite,
    /// Names it in a way plume can't follow: it may be read.
    Mention,
    /// Deletes it.
    Unset,
    /// Tests it with `info exists`.
    Exists,
}

/// How an event uses its variable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VarShape {
    /// As a scalar: `$x`, `set x 1`.
    Scalar,
    /// As one element of an array: `$x(i)`, `set x(i) 1`.
    Element,
    /// As a whole array: `array set x ...`, `parray x`.
    Array,
    /// In a way that fits a scalar and an array alike.
    Neutral,
}

/// The [`WordShape::value`] of word `i` of the words with these shapes.
pub(crate) fn value_at(shapes: &[WordShape], i: usize) -> Option<&str> {
    shapes.get(i).and_then(WordShape::value)
}

/// Whether two parameter lists have the same names and defaults, wherever
/// they are written.
#[must_use]
pub fn same_params(a: &[Param], b: &[Param]) -> bool {
    a.len() == b.len()
        && a.iter()
            .zip(b)
            .all(|(x, y)| x.name == y.name && x.default == y.default)
}

/// [`same_params`] of lists that may be unknown: two unknown ones are the
/// same, and an unknown one is no known one.
pub(crate) fn same_optional_params(a: Option<&[Param]>, b: Option<&[Param]>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => same_params(a, b),
        (a, b) => a.is_none() && b.is_none(),
    }
}

/// [`FileModel::resolve_proc`] over `procs`.
pub(crate) fn resolve_proc(procs: &[ProcDef], namespace: &str, name: &str) -> Option<ProcId> {
    ProcIndex::new(procs).resolve(namespace, name)
}

/// The procs of a file by qualified name and by tail, so resolving a call
/// costs no more than the procs it may name.
pub(crate) struct ProcIndex<'a> {
    procs: &'a [ProcDef],
    /// Each qualified name's procs, in definition order.
    qualified: HashMap<&'a str, Vec<ProcId>>,
    /// Each tail's procs (of the qualified name, else the written one).
    tails: HashMap<&'a str, Vec<ProcId>>,
}

impl<'a> ProcIndex<'a> {
    pub(crate) fn new(procs: &'a [ProcDef]) -> ProcIndex<'a> {
        let mut index = ProcIndex {
            procs,
            qualified: HashMap::new(),
            tails: HashMap::new(),
        };
        for (id, p) in procs.iter().enumerate() {
            if let Some(q) = p.qualified.as_deref() {
                index.qualified.entry(q).or_default().push(id);
            }
            if let Some(written) = p.qualified.as_deref().or(p.name.as_deref()) {
                index.tails.entry(tail(written)).or_default().push(id);
            }
        }
        index
    }

    /// See [`FileModel::resolve_proc`].
    pub(crate) fn resolve(&self, namespace: &str, name: &str) -> Option<ProcId> {
        // Most names are no proc's in any namespace. (`:b` in `::` is `:::b`,
        // whose tail is `b`.)
        if !name.starts_with(':') && !self.tails.contains_key(tail(name)) {
            return None;
        }
        let candidates = if name.starts_with("::") {
            vec![name.to_owned()]
        } else if namespace.is_empty() {
            // The call may run in any namespace: only a name every proc of
            // the file with that tail agrees is global resolves.
            let global = qualify("::", name);
            let ambiguous = self.tails.get(tail(name)).is_some_and(|ids| {
                ids.iter()
                    .any(|&p| self.procs[p].qualified.as_deref() != Some(global.as_str()))
            });
            if ambiguous {
                return None;
            }
            vec![global]
        } else {
            vec![qualify(namespace, name), qualify("::", name)]
        };
        for qualified in candidates {
            let Some((&first, others)) = self
                .qualified
                .get(qualified.as_str())
                .and_then(|ids| ids.split_first())
            else {
                continue;
            };
            let def = &self.procs[first];
            return others
                .iter()
                .all(|&other| {
                    same_optional_params(def.params.as_deref(), self.procs[other].params.as_deref())
                })
                .then_some(first);
        }
        None
    }
}

impl FileModel {
    /// Whether `range` is in text that never runs ([`FileModel::never_run`]).
    #[must_use]
    pub fn never_runs(&self, range: TextRange) -> bool {
        let after = self
            .never_run
            .partition_point(|dead| dead.start() <= range.start());
        after > 0 && self.never_run[after - 1].contains_range(range)
    }

    /// The events of scope `s`, in source order (see [`FileModel::events`]).
    pub fn scope_events(&self, s: ScopeId) -> impl Iterator<Item = &VarEvent> {
        self.events.iter().filter(move |e| e.scope == s)
    }

    /// Whether scope `s` is a proc, method or lambda body.
    #[must_use]
    pub fn is_proc_like(&self, s: ScopeId) -> bool {
        self.scopes.get(s).is_some_and(|scope| {
            matches!(
                scope.kind,
                ScopeKind::Proc(_) | ScopeKind::Method { .. } | ScopeKind::Lambda
            )
        })
    }

    /// Whether command `id` runs while the file is sourced (a load-time
    /// command): at the top level or in a namespace body, in
    /// no proc, method or lambda body, not in a callback and not in another
    /// interpreter.
    #[must_use]
    pub fn runs_at_load(&self, id: CommandId) -> bool {
        self.commands.get(id).is_some_and(|c| {
            !c.placement.deferred
                && !c.placement.foreign
                && !c.placement.in_proc
                && self
                    .scopes
                    .get(c.scope)
                    .is_some_and(|s| matches!(s.kind, ScopeKind::Global | ScopeKind::Namespace(_)))
        })
    }

    /// The proc of this file that a call of `name` in `namespace` runs: a
    /// name starting with `::` is exact; otherwise the namespace's own proc,
    /// else the global one. In an unknown namespace (`""`), a relative name
    /// resolves only when every proc of the file with its tail is the global
    /// `::name`. When several procs share the resolved name, the
    /// first one, but only if they all have the same params.
    #[must_use]
    pub fn resolve_proc(&self, namespace: &str, name: &str) -> Option<ProcId> {
        resolve_proc(&self.procs, namespace, name)
    }

    /// Whether two events of one scope can't both happen in one run of the
    /// innermost command they share: they are in different branches of an
    /// `if` (two bodies, or a body and a later condition) or in different
    /// arms of a `switch`. A loop around that command may still run both,
    /// one per pass.
    #[must_use]
    pub fn exclusive(&self, a: &VarEvent, b: &VarEvent) -> bool {
        let (Some(ca), Some(cb)) = (self.commands.get(a.command), self.commands.get(b.command))
        else {
            return false;
        };
        let shared = ca
            .chain
            .iter()
            .zip(&cb.chain)
            .take_while(|(x, y)| x == y)
            .last()
            .and_then(|(&id, _)| self.commands.get(id));
        let Some(shared) = shared else {
            return false;
        };
        match (branch(shared, a.range), branch(shared, b.range)) {
            (Some(Branch::Body(j)), Some(Branch::Body(k))) => j != k,
            (Some(Branch::Condition(j)), Some(Branch::Body(k)))
            | (Some(Branch::Body(k)), Some(Branch::Condition(j))) => j > k,
            _ => false,
        }
    }

    /// The class of the object command `id` calls through its variable
    /// (`$o m 1`), when plume knows it: word 0 is exactly one `$v` without
    /// an index, `v`'s scope has no dynamic writes, and every event of `v`
    /// there is a read, a mention, or an assignment `set v [X new ...]` /
    /// `set v [X create N ...]` with the same literal `X` and namespace each
    /// time, at least one of them.
    #[must_use]
    pub fn receiver_class(&self, id: CommandId) -> Option<NameRef> {
        self.receivers.get(&id).cloned()
    }

    /// The command whose `COMMAND` node is `node`.
    #[must_use]
    pub fn command_at(&self, node: &SyntaxNode) -> Option<CommandId> {
        // Commands are in pre-order, so their start offsets increase.
        let start = node.text_range().start();
        let i = self
            .commands
            .partition_point(|c| c.node.text_range().start() < start);
        (self.commands.get(i)?.node == *node).then_some(i)
    }
}

/// Where in an `if` or `switch` something is: the `k`th branch's condition
/// or body (an `if`'s `else` body and each `switch` arm are branches too).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Branch {
    Condition(usize),
    Body(usize),
}

/// The branch of `command`, an `if` or `switch`, that holds `range`; `None`
/// when it's in a word every run of the command reaches (`if`'s first
/// condition, `switch`'s string), or `command` is neither.
fn branch(command: &Command, range: TextRange) -> Option<Branch> {
    let binding = command.binding.as_ref()?;
    let name = command.name.as_deref()?;
    let name = name.strip_prefix("::").unwrap_or(name);
    if command.target != Target::Signature || !matches!(name, "if" | "switch") {
        return None;
    }
    // By where it starts: a write at the end of the command (see
    // `branch_writes` in `vars/falls.rs`) is in no body.
    let holds = |w: &SyntaxNode| w.text_range().contains(range.start());
    let mut k = 0;
    let mut has_body = false;
    for (word, role) in command.words.iter().zip(&binding.roles) {
        match role {
            Role::Arg(ArgType::Expr) if name == "if" => {
                k += 1;
                has_body = false;
                if holds(word) {
                    // The first condition runs every time.
                    return (k > 1).then_some(Branch::Condition(k));
                }
            }
            Role::Arg(ArgType::Script(_)) => {
                if has_body || name == "switch" {
                    k += 1;
                }
                has_body = true;
                if holds(word) {
                    return Some(Branch::Body(k));
                }
            }
            Role::Arg(ArgType::SwitchArms) if holds(word) => {
                let arms = word.children().find(|n| n.kind() == SyntaxKind::ARM_LIST)?;
                let elements = arms.children().filter(|n| {
                    matches!(
                        n.kind(),
                        SyntaxKind::BARE_WORD | SyntaxKind::BRACED_WORD | SyntaxKind::QUOTED_WORD
                    )
                });
                return elements
                    .skip(1)
                    .step_by(2)
                    .position(|body| holds(&body))
                    .map(Branch::Body);
            }
            _ => {}
        }
    }
    None
}

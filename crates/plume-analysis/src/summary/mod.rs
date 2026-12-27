//! The file summary: everything other files can see of one file, read from
//! its model without looking at any other file.
//!
//! [`summarize`] collects the procs a file defines, the packages it provides
//! and requires, the files it sources and that its `package ifneeded`
//! scripts load, its namespace exports, imports and paths, what it adds to
//! `auto_path`, the global variables it defines, its `TclOO` classes and
//! objects, and the facts about its command set ([`command_facts`]). The
//! workspace builds its graph and per-file contexts from these.

mod calls;
mod globals;
mod redefines;
mod statics;
mod unread;

use calls::{body_calls, method_bodies, method_calls, tail_calls};
pub(crate) use globals::{global_sites, unordered_writes};
use globals::{globals, names_global_frame};
pub(crate) use redefines::Redefined;
use redefines::redefines;
pub use redefines::{Redefines, redefined_commands};
use statics::Statics;
use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
pub use unread::runs_unread_code;
use unread::{Invoked, diverts_calls, may_run_unread_code, receiver_variable, retyped_in_file};

use plume_signatures::{ArgType, BindStatus, Registry, Role, VarAccess};
use plume_syntax::{Dialect, SyntaxElement, SyntaxKind, SyntaxNode, TextRange, split_list};
use serde::{Deserialize, Serialize};

use crate::commands::{CommandFacts, Stop, command_facts, command_facts_of, required_package};
#[cfg(doc)]
use crate::model::Placement;
use crate::model::{
    ClassDef, Command, CommandId, FileModel, NameRef, ObjectDef, ObjectMethods, Param, Reach,
    ScopeKind, TailCall, Target, UnresolvedClass, value_at,
};
use crate::names::{qualify, tail};
use crate::oo::{gives_define_a_name, may_define_class};
use crate::paths::normalize_path;
use crate::shadow::{Parsed, Shadow};
use crate::vars::computes_argument;
use crate::writers::GlobalWriters;

/// Everything other files can see of one file.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileSummary {
    /// The procs the file defines whose qualified names are known.
    pub procs: Vec<ProcSummary>,
    /// [`FileModel::classes`].
    pub classes: Vec<ClassDef>,
    /// [`FileModel::objects`].
    pub objects: Vec<ObjectDef>,
    /// [`FileModel::objdefined`].
    pub objdefined: Vec<String>,
    /// [`FileModel::dynamic_objdefine`].
    pub dynamic_objdefine: bool,
    /// [`FileModel::object_methods`].
    pub object_methods: Vec<ObjectMethods>,
    /// [`FileModel::unresolved_variables`].
    pub unresolved_variables: Vec<UnresolvedClass>,
    /// `(namespace, pattern)` of each literal `namespace export` pattern,
    /// the pattern qualified against the namespace.
    pub exports: Vec<(String, String)>,
    /// `(namespace, pattern)` of each literal `namespace import` pattern.
    pub imports: Vec<(String, String)>,
    /// `(namespace, qualified path)` of each literal `namespace path`.
    pub paths: Vec<(String, Vec<String>)>,
    /// The namespaces with a `namespace path` plume can't read: a computed
    /// list, or a `namespace` call whose subcommand is computed; `""` when
    /// the command is in a namespace plume can't name, which may be any.
    pub dynamic_paths: BTreeSet<String>,
    /// The namespaces with a `namespace export` plume can't read, as
    /// [`dynamic_paths`](Self::dynamic_paths).
    pub dynamic_exports: BTreeSet<String>,
    /// The namespaces with a `namespace import` plume can't read, as
    /// [`dynamic_paths`](Self::dynamic_paths).
    pub dynamic_imports: BTreeSet<String>,
    /// The `namespace import` commands whose pattern words are all literal
    /// and, qualified, name their namespace, with those patterns.
    pub literal_imports: Vec<(TextRange, Vec<String>)>,
    /// The `package provide` commands.
    pub provides: Vec<Provide>,
    /// The `package require` commands.
    pub requires: Vec<Require>,
    /// The `source` commands.
    pub sources: Vec<SourceEdge>,
    /// The `package ifneeded` commands with a literal name and version.
    pub ifneeded: Vec<IfNeeded>,
    /// The bundled commands the file may give another meaning.
    pub redefines: Redefines,
    /// The absolute directories added to `auto_path` (and the module path).
    pub auto_path: Vec<String>,
    /// Something may add to `auto_path` what plume can't see.
    pub dynamic_auto_path: bool,
    /// The tails of the commands made by create, rename, alias, coroutines
    /// and ensembles ([`CommandFacts::created`](crate::CommandFacts)).
    pub created: BTreeSet<String>,
    /// The tails of both names of every `rename` with literal words.
    pub renames: BTreeSet<String>,
    /// The tails of the literal names `interp alias` gives commands, and of
    /// those a `proc` of a possible script does.
    pub aliases: BTreeSet<String>,
    /// [`FileModel::reconfigured`].
    pub reconfigured: BTreeSet<String>,
    /// [`FileModel::linked_from_callers`].
    pub linked_from_callers: BTreeSet<String>,
    /// What the file does with global variables.
    pub globals: GlobalFacts,
    /// What the file's code may change about the names other code uses.
    pub indirection: Indirection,
    /// The commands after which the command set isn't knowable from this
    /// file alone, in source order.
    pub stops: Vec<StopFact>,
    /// The commands that may run code plume can't read, and so may load
    /// any package: a computed or expanded command name, a
    /// script word the parser didn't read as a script (`eval $s`, `uplevel
    /// #0 $s`, `namespace eval ns $body`), `load`, `auto_load`, and a
    /// `package`, `interp` or `namespace` call whose subcommand is
    /// computed; in source order, outside other interpreters. A `package
    /// ifneeded` isn't one: its script runs when the package is required.
    /// A `subst` that may run commands is one too.
    pub dynamic_loads: Vec<TextRange>,
    /// The `dynamic_loads` in a proc, method or lambda body, at any depth
    /// ([`Placement::in_proc`]): their code runs in the body's frame.
    pub dynamic_loads_in_proc: Vec<TextRange>,
    /// The `dynamic_loads` at global or namespace scope that call a method
    /// through a typed receiver ([`FileModel::receiver_class`]) no other
    /// scope of the file may write, with the receiver's class and the
    /// receiver variable's name: a call of a complete class runs a visible
    /// method body.
    pub receiver_calls: Vec<(TextRange, NameRef, String)>,
    /// The classes with a method body that links names or runs code in its
    /// caller's frame (an `upvar` or `uplevel` with a level other than
    /// `#0`, or a `tailcall`), by key, with the most frames up one reaches
    /// ([`u8::MAX`] for any number); `""` for such code in a method of a
    /// class plume can't name, or in a lambda or script nested in a body.
    pub reaching_methods: BTreeMap<String, u8>,
    /// The receivers' classes of the method calls through a typed receiver
    /// in a proc, method or lambda body.
    pub body_receiver_calls: Vec<NameRef>,
    /// The `dynamic_loads` that call a computed command name whose word 0
    /// isn't expanded (`$o m`, `[pick] x`, not `{*}$cmd`): as for
    /// `unknown-command`, plume reads such a call as a call of an object
    /// or a command, not as code that may define methods.
    pub computed_calls: Vec<TextRange>,
    /// The calls of a literal command name outside proc, method and lambda
    /// bodies, other than of a bundled command, outside other
    /// interpreters: a proc or method of another file there may reach into
    /// the global or namespace frame.
    pub top_calls: BTreeSet<NamedCall>,
    /// The `tailcall`s in proc bodies of a literal name that isn't a bundled
    /// command's, each with the tail of the proc's name.
    pub tail_calls: Vec<(String, TailCall)>,
    /// The procs that call a command through a computed name.
    pub method_calls: Vec<MethodCalls>,
    /// What the method bodies of each class call.
    pub method_bodies: Vec<MethodBodies>,
    /// The classes with a constructor that reaches its caller, as
    /// `reaching_methods`, which has them too.
    pub reaching_constructors: BTreeMap<String, u8>,
    /// [`FileModel::set_in_callers`].
    pub set_in_callers: BTreeSet<String>,
    /// Every word of a name's characters in the arguments of the file's
    /// `uplevel`, `upvar` and `tailcall` commands, those of possible scripts
    /// included: the names they set in a caller's frame are among them,
    /// unless the file computes them.
    pub words_for_callers: BTreeSet<String>,
}

/// Code of a file that may make a command name, a call or a class mean
/// something other than what is written.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Indirection {
    /// A `proc unknown`, a `namespace unknown`, or a proc, rename or alias
    /// with a computed name.
    pub unknown_handler: bool,
    /// The file has code that may make a call run code in a frame above
    /// its caller's, or run another command than the one it names: an `uplevel`
    /// or `upvar` whose level isn't `1`, `#0` or absent; `tailcall`,
    /// `coroutine` or `yieldto`; any `trace`, `rename`, `interp alias`,
    /// `namespace ensemble` or `namespace unknown`; or, in a proc, method or
    /// lambda body, code plume can't read ([`FileSummary::dynamic_loads`])
    /// other than a method call through a typed receiver.
    pub diverts_calls: bool,
    /// Some of the [`FileSummary::computed_calls`] has the words of an
    /// `oo::define` (`$cmd R variable x`), a possible script holds an
    /// `oo::define`, or the file gives `oo::define` another name: any class
    /// may have definitions plume doesn't read.
    pub computed_definition: bool,
}

/// The calls in one proc body of a computed command name that may be an
/// object's.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MethodCalls {
    /// The tail of the proc's name.
    pub proc: String,
    /// The classes of the typed receivers ([`FileModel::receiver_class`]).
    pub receivers: BTreeSet<NameRef>,
    /// Some receiver is one plume can't type (`$o m`, `{*}$cmd`).
    pub untyped: bool,
}

/// What the method bodies of one class call, which passes the reach of what
/// they call on to the methods' callers.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MethodBodies {
    /// The class, by key; `""` for one plume can't name.
    pub class: String,
    /// These are the constructor's calls alone; the class's other bodies have
    /// an entry of their own.
    pub constructor: bool,
    /// As [`ProcSummary::calls`].
    pub calls: BTreeSet<NamedCall>,
    /// The `tailcall`s of a literal name that isn't a bundled command's.
    pub tail_calls: Vec<TailCall>,
    /// As [`MethodCalls::receivers`].
    pub receivers: BTreeSet<NameRef>,
    /// As [`MethodCalls::untyped`].
    pub untyped: bool,
    /// Some body runs a method of its own object (`my m`).
    pub own: bool,
}

/// A call of a literal command name ([`FileSummary::top_calls`],
/// [`ProcSummary::calls`]).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct NamedCall {
    /// The command name as written.
    pub name: String,
    /// The namespace the call runs in.
    pub namespace: String,
    /// Some argument's value plume can't read (an expanded or computed
    /// word).
    pub computes_argument: bool,
    /// The name is a bundled command's, which a proc of the file with that
    /// tail hides in the parser: the call may still run the bundled one
    /// (`::info` beside a `proc ns::info`).
    pub bundled: bool,
}

/// A proc the file defines, by its qualified name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProcSummary {
    /// The fully qualified name.
    pub qualified: String,
    /// The parameters; `None` when the list isn't literal or isn't valid.
    pub params: Option<Vec<Param>>,
    /// The `#` comment lines directly above the `proc` command, each
    /// without `#` and one following space, joined with `\n`.
    pub doc: Option<String>,
    /// The name word.
    pub range: TextRange,
    /// The `proc` command is conditional ([`Command::conditional`]).
    pub conditional: bool,
    /// How the proc reaches into its callers' frames, through the file's
    /// own calls too.
    pub reach: Reach,
    /// The calls of a literal name the registry doesn't bind that the body
    /// makes in its own scope, those of its possible scripts included: a
    /// context closes the reach over them.
    pub calls: BTreeSet<NamedCall>,
}

/// A `package provide NAME VERSION`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Provide {
    /// The package name.
    pub name: String,
    /// `None` when the version word isn't literal.
    pub version: Option<String>,
}

/// A `package require`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Require {
    /// `None` when the name isn't literal.
    pub name: Option<String>,
    /// The requirement words; empty (any version) when some aren't literal.
    pub requirements: Vec<String>,
    /// Whether `-exact` is given.
    pub exact: bool,
    /// The command.
    pub range: TextRange,
    /// The package name word, where a missing package is reported; the
    /// command when no word is the name.
    pub word: TextRange,
    /// The command runs while the file is sourced
    /// ([`FileModel::runs_at_load`]).
    pub load_time: bool,
    /// The require is tried: it runs in a `catch` script, or in the body of
    /// a `try` that handles errors, through scripts that run right away.
    pub probe: bool,
}

/// A `source` command.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceEdge {
    /// The file the command reads.
    pub target: SourceTarget,
    /// The command.
    pub range: TextRange,
    /// The path word (the last word, after any options), where a missing
    /// file is reported; the command when it has no argument.
    pub word: TextRange,
    /// Where the command is.
    pub place: SourcePlace,
    /// The source is tried: it runs in a `catch` script, or in the body of
    /// a `try` that handles errors, as [`Require::probe`].
    pub probe: bool,
    /// The source may not run: some enclosing command is not `namespace
    /// eval` ([`Command::conditional`], as [`ProcSummary::conditional`]).
    pub conditional: bool,
}

/// Where a `source` is, which says when its file's code runs and in which
/// frame.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourcePlace {
    /// The command runs while the file is sourced
    /// ([`FileModel::runs_at_load`]).
    pub load_time: bool,
    /// The command is in a proc, method or lambda body, at any depth
    /// ([`Placement::in_proc`]).
    pub in_proc: bool,
    /// The command is in a namespace other than the global one (a
    /// `namespace eval` body, or one plume can't name): the file's
    /// top-level code runs there.
    pub in_namespace: bool,
}

/// The file a `source` reads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum SourceTarget {
    /// An absolute, lexically normalized path.
    Path {
        /// The path.
        path: String,
        /// What the path was built from.
        anchor: Anchor,
    },
    /// A static path relative to the working directory at run time.
    Relative(String),
    /// A path plume can't know.
    Dynamic,
}

/// What an absolute source path was built from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Anchor {
    /// Only literal text.
    Absolute,
    /// `info script`, directly or through a static variable.
    InfoScript,
    /// `$dir` in a `pkgIndex.tcl`.
    Dir,
}

/// A `package ifneeded NAME VERSION SCRIPT` with a literal name and
/// version.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IfNeeded {
    /// The package name.
    pub name: String,
    /// The version the script provides.
    pub version: String,
    /// The files the script's top-level `source` commands read.
    pub sources: Vec<SourceTarget>,
    /// The script may load code plume can't see.
    pub opaque: bool,
    /// The `package ifneeded` command is tried or may not run (a probe, as
    /// [`SourceEdge::probe`], or [`Command::conditional`]): its missing
    /// files aren't reported.
    pub optional: bool,
    /// The script word.
    pub range: TextRange,
}

/// The global and namespace variables a file defines.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GlobalFacts {
    /// Qualified names (`::a`, `::ns::v`); `?::n` for a variable of a
    /// namespace plume can't name.
    pub defined: BTreeSet<String>,
    /// The file may define global variables plume can't see.
    pub dynamic: bool,
    /// The names the top level reads unguarded that nothing in the file
    /// defines: they must come from the code that sources the file.
    pub env_reads: BTreeSet<String>,
    /// The qualified names of `defined` that something links or writes
    /// outside the global and namespace scopes' own events: `global`,
    /// `upvar #0`, a proc's `variable`, a qualified write.
    pub linked: BTreeSet<String>,
    /// The words, or list elements, that write or declare each qualified
    /// name, in source order (the writes, links and possible writes of the
    /// file). Navigation reads them; the rules don't.
    pub sites: BTreeMap<String, Vec<TextRange>>,
}

/// A command after which the command set isn't knowable from the file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StopFact {
    /// The command.
    pub range: TextRange,
    /// Why the command set isn't knowable after it.
    pub stop: Stop,
}

impl FileSummary {
    /// Whether the file has anything that adds to the file graph or the
    /// package search: a `source`, a `package require`, `provide` or
    /// `ifneeded`, or an `auto_path` addition.
    #[must_use]
    pub fn links(&self) -> bool {
        !self.sources.is_empty()
            || !self.requires.is_empty()
            || !self.provides.is_empty()
            || !self.ifneeded.is_empty()
            || !self.auto_path.is_empty()
            || self.dynamic_auto_path
    }
}

/// Summarize the file at `path` from its parse and model, where the project
/// promises the values `env` of environment variables.
#[must_use]
pub fn summarize(
    path: &Path,
    parsed: &Parsed,
    model: &FileModel,
    registry: &Registry,
    env: &BTreeMap<String, String>,
) -> FileSummary {
    summarize_with(path, &parsed.shadowed, model, registry, env)
}

/// [`summarize`] for a file whose shadowed names are `shadow`.
pub(crate) fn summarize_with(
    path: &Path,
    shadow: &Shadow,
    model: &FileModel,
    registry: &Registry,
    env: &BTreeMap<String, String>,
) -> FileSummary {
    // A child interpreter's commands are not this file's,
    // but its stops still count.
    let facts = command_facts(model);
    let own = command_facts_of(model, &|id| !model.commands[id].placement.foreign);
    let (mut globals, linked) = globals(model, registry);
    globals.sites = global_sites(model);
    let statics = Statics::new(path, shadow, model, &linked, env);
    let mut s = initial_summary(model, registry, facts, own.created, globals);
    let writers = OnceCell::new();
    for (id, c) in model.commands.iter().enumerate() {
        if c.placement.foreign {
            continue;
        }
        let path: Vec<&str> = c.path.iter().map(String::as_str).collect();
        top_call(&mut s, registry, c);
        let roles = c.binding.as_ref().filter(|_| c.target == Target::Signature);
        let invoked = Invoked {
            words: &c.words,
            shapes: &c.shapes,
            path: &path,
            roles: roles.map(|b| b.roles.as_slice()),
        };
        unread_code(&mut s, model, &writers, id, invoked);
        s.indirection.diverts_calls |= diverts_calls(&c.shapes, &path);
        s.indirection.computed_definition |= gives_define_a_name(&path, &c.shapes);
        command_fact(&mut s, model, registry, &statics, id, &path);
        if writes_auto_path(c, &path) {
            s.dynamic_auto_path = true;
        }
    }
    s.redefines = redefines(model, registry, &s.procs);
    possible_facts(model, registry, &mut s);
    s
}

/// The summary before its commands are read one by one: what the model and
/// the facts of all of them give.
fn initial_summary(
    model: &FileModel,
    registry: &Registry,
    facts: CommandFacts,
    created: BTreeSet<String>,
    globals: GlobalFacts,
) -> FileSummary {
    FileSummary {
        procs: procs(model, registry),
        classes: model.classes.clone(),
        objects: model.objects.clone(),
        objdefined: model.objdefined.clone(),
        dynamic_objdefine: model.dynamic_objdefine,
        object_methods: model.object_methods.clone(),
        unresolved_variables: model.unresolved_variables.clone(),
        exports: Vec::new(),
        imports: Vec::new(),
        paths: Vec::new(),
        dynamic_paths: BTreeSet::new(),
        dynamic_exports: BTreeSet::new(),
        dynamic_imports: BTreeSet::new(),
        literal_imports: Vec::new(),
        provides: Vec::new(),
        requires: Vec::new(),
        sources: Vec::new(),
        ifneeded: Vec::new(),
        redefines: Redefines::default(),
        auto_path: Vec::new(),
        dynamic_auto_path: false,
        created,
        renames: BTreeSet::new(),
        aliases: BTreeSet::new(),
        reconfigured: model.reconfigured.clone(),
        linked_from_callers: model.linked_from_callers.clone(),
        globals,
        indirection: Indirection {
            unknown_handler: facts.unknown_handler.is_some(),
            ..Indirection::default()
        },
        stops: facts
            .stops
            .into_iter()
            .map(|(id, stop)| StopFact {
                range: model.commands[id].node.text_range(),
                stop,
            })
            .collect(),
        dynamic_loads: Vec::new(),
        dynamic_loads_in_proc: Vec::new(),
        receiver_calls: Vec::new(),
        reaching_methods: model.reaching_methods.clone(),
        body_receiver_calls: Vec::new(),
        computed_calls: Vec::new(),
        top_calls: BTreeSet::new(),
        tail_calls: tail_calls(model),
        method_calls: method_calls(model),
        method_bodies: method_bodies(model, registry),
        reaching_constructors: model.reaching_constructors.clone(),
        set_in_callers: model.set_in_callers.clone(),
        words_for_callers: words_for_callers(model),
    }
}

/// [`FileSummary::words_for_callers`].
fn words_for_callers(model: &FileModel) -> BTreeSet<String> {
    let own = model.commands.iter().map(|c| (&c.words, &c.shapes));
    let possible = model
        .possible_commands
        .iter()
        .map(|c| (&c.words, &c.shapes));
    let bodies = model.word_bodies.iter().map(|c| (&c.words, &c.shapes));
    let mut found = BTreeSet::new();
    for (words, shapes) in own.chain(possible).chain(bodies) {
        let name = value_at(shapes, 0).map(|name| name.trim_start_matches("::"));
        if !matches!(name, Some("uplevel" | "upvar" | "tailcall")) {
            continue;
        }
        for word in &words[1..] {
            let text = word.text().to_string();
            let names = text.split(|c: char| !(c.is_alphanumeric() || c == '_'));
            found.extend(names.filter(|n| !n.is_empty()).map(str::to_owned));
        }
    }
    found
}

/// Record the call of a command outside proc bodies that may run a proc of
/// another file.
fn top_call(s: &mut FileSummary, registry: &Registry, c: &Command) {
    if !c.placement.in_proc
        && matches!(c.target, Target::Unknown | Target::Proc(_))
        && let Some(name) = &c.name
    {
        s.top_calls.insert(NamedCall {
            name: name.clone(),
            namespace: c.namespace.clone(),
            computes_argument: computes_argument(&c.shapes),
            bundled: is_bundled(registry, name),
        });
    }
}

/// Record what command `id`, invoked as `invoked`, may run that plume can't
/// read.
fn unread_code<'m>(
    s: &mut FileSummary,
    model: &'m FileModel,
    writers: &OnceCell<GlobalWriters<'m>>,
    id: CommandId,
    invoked: Invoked,
) {
    let c = &model.commands[id];
    if may_run_unread_code(c.target == Target::Dynamic, invoked) {
        s.dynamic_loads.push(c.node.text_range());
        if c.target == Target::Dynamic && !c.shapes.first().is_some_and(|w| w.expanded) {
            s.computed_calls.push(c.node.text_range());
            s.indirection.computed_definition |= may_define_class(&c.shapes);
        }
        if c.placement.in_proc {
            s.dynamic_loads_in_proc.push(c.node.text_range());
            match model.receiver_class(id) {
                Some(class) => s.body_receiver_calls.push(class),
                None => s.indirection.diverts_calls = true,
            }
        }
        if let Some(class) = model.receiver_class(id)
            && let Some(receiver) = receiver_variable(c)
            && !retyped_in_file(
                model,
                writers.get_or_init(|| GlobalWriters::of(model)),
                c.scope,
                &receiver,
            )
        {
            s.receiver_calls
                .push((c.node.text_range(), class, receiver));
        }
    }
}

/// Record what command `id`, whose path is `path`, provides, requires, loads,
/// exports, imports or renames.
fn command_fact(
    s: &mut FileSummary,
    model: &FileModel,
    registry: &Registry,
    statics: &Statics,
    id: CommandId,
    path: &[&str],
) {
    let c = &model.commands[id];
    match path {
        ["package", "provide"] if c.words.len() == 4 => {
            if let Some(name) = value_at(&c.shapes, 2) {
                s.provides.push(Provide {
                    name: name.to_owned(),
                    version: value_at(&c.shapes, 3).map(str::to_owned),
                });
            }
        }
        ["package", "require"] => s.requires.push(require(model, id)),
        ["package", "ifneeded"] => {
            if let Some(mut entry) = statics.ifneeded(model, registry, id) {
                entry.optional = c.conditional || is_probe(model, id);
                s.ifneeded.push(entry);
            }
        }
        ["source"] => s.sources.push(source_edge(model, statics, id)),
        ["namespace", sub @ ("export" | "import")] => {
            namespace_patterns(s, c, *sub == "export");
        }
        // `namespace path` alone is a query; any other form that isn't
        // one literal list may set a path plume can't see.
        ["namespace", "path"] if c.words.len() > 2 => {
            match value_at(&c.shapes, 2).and_then(split_list) {
                Some(items) if !c.namespace.is_empty() && c.words.len() == 3 => {
                    let qualified = items.iter().map(|p| qualify(&c.namespace, p)).collect();
                    s.paths.push((c.namespace.clone(), qualified));
                }
                _ => {
                    s.dynamic_paths.insert(c.namespace.clone());
                }
            }
        }
        // The subcommand is computed: it may be `path`, `export` or
        // `import`.
        ["namespace"] => {
            for dynamic in [
                &mut s.dynamic_paths,
                &mut s.dynamic_exports,
                &mut s.dynamic_imports,
            ] {
                dynamic.insert(c.namespace.clone());
            }
        }
        ["lappend"] if matches!(value_at(&c.shapes, 1), Some("auto_path" | "::auto_path")) => {
            // A plain `auto_path` in a proc is a local variable unless
            // it is linked.
            let global = value_at(&c.shapes, 1) == Some("::auto_path")
                || model
                    .scopes
                    .get(c.scope)
                    .is_some_and(|s| matches!(s.kind, ScopeKind::Global | ScopeKind::Namespace(_)));
            if global {
                statics.auto_path(model, id, s);
            } else {
                s.dynamic_auto_path = true;
            }
        }
        ["tcl::tm::path", "add"] => statics.auto_path(model, id, s),
        ["rename"] if c.words.len() == 3 => {
            if let (Some(old), Some(new)) = (value_at(&c.shapes, 1), value_at(&c.shapes, 2)) {
                for name in [old, new] {
                    insert_tail(&mut s.renames, name);
                }
            }
        }
        ["interp", "alias"] => {
            if let Some(alias) = value_at(&c.shapes, 3) {
                insert_tail(&mut s.aliases, alias);
            }
        }
        _ => {}
    }
}

/// The edge of the `source` command `id`.
fn source_edge(model: &FileModel, statics: &Statics, id: CommandId) -> SourceEdge {
    let c = &model.commands[id];
    let complete = c
        .binding
        .as_ref()
        .is_some_and(|b| b.status == BindStatus::Complete);
    let target = match c.words.last() {
        Some(word) if complete && c.words.len() >= 2 => {
            source_target(statics.value(model, id, word, true))
        }
        _ => SourceTarget::Dynamic,
    };
    let word = match c.words.last() {
        Some(word) if c.words.len() >= 2 => word.text_range(),
        _ => c.node.text_range(),
    };
    SourceEdge {
        target,
        range: c.node.text_range(),
        word,
        place: SourcePlace {
            load_time: model.runs_at_load(id),
            in_proc: c.placement.in_proc,
            in_namespace: c.namespace != "::",
        },
        probe: is_probe(model, id),
        conditional: c.conditional,
    }
}

/// Record the patterns of the `namespace export` (else `import`) command `c`.
fn namespace_patterns(s: &mut FileSummary, c: &Command, export: bool) {
    let (list, dynamic) = if export {
        (&mut s.exports, &mut s.dynamic_exports)
    } else {
        (&mut s.imports, &mut s.dynamic_imports)
    };
    let mut literal_patterns = true;
    // The qualified patterns, while each names its namespace.
    let mut qualified = Some(Vec::new());
    for i in 2..c.words.len() {
        if role(c, i) == Some(&Role::Option) {
            continue;
        }
        match value_at(&c.shapes, i) {
            Some(pattern) if !c.namespace.is_empty() => {
                let pattern = qualify(&c.namespace, pattern);
                if let Some(q) = &mut qualified {
                    q.push(pattern.clone());
                }
                list.push((c.namespace.clone(), pattern));
            }
            Some(pattern) if pattern.starts_with("::") => {
                if let Some(q) = &mut qualified {
                    q.push(pattern.to_owned());
                }
            }
            Some(_) => qualified = None,
            None => literal_patterns = false,
        }
    }
    // A namespace plume can't name may be any one.
    if c.namespace.is_empty() || !literal_patterns {
        dynamic.insert(c.namespace.clone());
    }
    if !export
        && literal_patterns
        && let Some(patterns) = qualified
    {
        s.literal_imports.push((c.node.text_range(), patterns));
    }
}

/// What the commands of possible scripts add to the summary: only facts
/// that make plume abstain. Such a command may run where its holder does,
/// so it counts as one of the holder's for the calls outside proc bodies,
/// the methods that reach their callers, the diverted calls and the code
/// plume can't read, which here is any `source`, `package require`, `load`
/// or `auto_load` too; and the names it renames, aliases or defines may be
/// other commands. It makes no edge, require, provide or proc.
fn possible_facts(model: &FileModel, registry: &Registry, s: &mut FileSummary) {
    for c in &model.possible_commands {
        let Some(holder) = model
            .commands
            .get(c.holder)
            .filter(|h| !h.placement.foreign)
        else {
            continue;
        };
        let path: Vec<&str> = c.path.iter().map(String::as_str).collect();
        let name = value_at(&c.shapes, 0);
        if !holder.placement.in_proc
            && path.is_empty()
            && let Some(name) = name
        {
            s.top_calls.insert(NamedCall {
                name: name.to_owned(),
                namespace: holder.namespace.clone(),
                computes_argument: computes_argument(&c.shapes),
                bundled: is_bundled(registry, name),
            });
        }
        let binding = (!path.is_empty())
            .then(|| registry.bind(Dialect::Tcl, &c.shapes))
            .flatten();
        let invoked = Invoked {
            words: &c.words,
            shapes: &c.shapes,
            path: &path,
            roles: binding.as_ref().map(|b| b.roles.as_slice()),
        };
        let unread = may_run_unread_code(name.is_none(), invoked);
        let loads = matches!(
            path.as_slice(),
            ["source" | "load" | "auto_load"] | ["package", "require"]
        );
        if unread || loads {
            s.dynamic_loads.push(c.range);
            if name.is_none() && !c.shapes.first().is_some_and(|w| w.expanded) {
                s.computed_calls.push(c.range);
                s.indirection.computed_definition |= may_define_class(&c.shapes);
            }
            if holder.placement.in_proc {
                s.dynamic_loads_in_proc.push(c.range);
                s.indirection.diverts_calls |= unread;
            }
        }
        s.indirection.diverts_calls |= diverts_calls(&c.shapes, &path);
        // The script may run `oo::define $c ...` on any class.
        s.indirection.computed_definition |=
            path.first() == Some(&"oo::define") || gives_define_a_name(&path, &c.shapes);
        let (names, words): (_, &[usize]) = match path.as_slice() {
            ["rename"] if c.shapes.len() == 3 => (&mut s.renames, &[1, 2]),
            ["interp", "alias"] if c.shapes.len() >= 6 => (&mut s.aliases, &[3]),
            ["proc"] if c.shapes.len() == 4 => (&mut s.aliases, &[1]),
            _ => continue,
        };
        for &i in words {
            if let Some(name) = value_at(&c.shapes, i) {
                insert_tail(names, name);
            }
        }
    }
    s.dynamic_loads.sort_by_key(|r| r.start());
}

/// Whether `name` is a bundled command's, with or without a leading `::`.
fn is_bundled(registry: &Registry, name: &str) -> bool {
    registry.is_bundled(name.strip_prefix("::").unwrap_or(name))
}

/// Adds the last `::` component of the command name `name` to `names`,
/// unless it is empty.
fn insert_tail(names: &mut BTreeSet<String>, name: &str) {
    let tail = tail(name);
    if !tail.is_empty() {
        names.insert(tail.to_owned());
    }
}

fn role(c: &Command, i: usize) -> Option<&Role> {
    c.binding.as_ref().and_then(|b| b.roles.get(i))
}

/// The procs with a qualified name, but a child interpreter's.
pub(crate) fn procs(model: &FileModel, registry: &Registry) -> Vec<ProcSummary> {
    let mut calls = body_calls(model, registry);
    model
        .procs
        .iter()
        .enumerate()
        .filter_map(|(id, def)| {
            let qualified = def.qualified.clone()?;
            let command = model
                .commands
                .get(def.command)
                .filter(|c| !c.placement.foreign)?;
            Some(ProcSummary {
                qualified,
                params: def.params.clone(),
                doc: doc_comment(&command.node),
                range: command.words.get(1)?.text_range(),
                conditional: command.conditional,
                reach: model.proc_reach.get(id).copied().unwrap_or_default(),
                calls: calls.remove(&id).unwrap_or_default(),
            })
        })
        .collect()
}

/// The block of `#` comment lines directly above `command` in its script,
/// with no blank line or code between them, when `command` starts its line.
pub(crate) fn doc_comment(command: &SyntaxNode) -> Option<String> {
    fn skip_whitespace(mut at: Option<SyntaxElement>) -> Option<SyntaxElement> {
        while let Some(e) = &at
            && e.kind() == SyntaxKind::WHITESPACE
        {
            at = e.prev_sibling_or_token();
        }
        at
    }
    let mut lines = Vec::new();
    let mut at = command.prev_sibling_or_token();
    loop {
        at = skip_whitespace(at);
        if at.as_ref().is_none_or(|e| e.kind() != SyntaxKind::NEWLINE) {
            break;
        }
        at = skip_whitespace(at.and_then(|e| e.prev_sibling_or_token()));
        let Some(comment) = at
            .as_ref()
            .and_then(|e| e.as_token())
            .filter(|t| t.kind() == SyntaxKind::COMMENT)
            .cloned()
        else {
            break;
        };
        // A comment after code on its line isn't part of the block.
        let before = skip_whitespace(comment.prev_sibling_or_token());
        if before
            .as_ref()
            .is_some_and(|e| e.kind() != SyntaxKind::NEWLINE)
        {
            break;
        }
        let text = comment.text().trim_end_matches('\r');
        let text = text.strip_prefix('#').unwrap_or(text);
        lines.push(text.strip_prefix(' ').unwrap_or(text).to_owned());
        at = before;
    }
    if lines.is_empty() {
        return None;
    }
    lines.reverse();
    Some(lines.join("\n"))
}

/// The `package require` command `id`.
fn require(model: &FileModel, id: CommandId) -> Require {
    let c = &model.commands[id];
    let roles: &[Role] = c.binding.as_ref().map_or(&[], |b| &b.roles);
    let complete = c
        .binding
        .as_ref()
        .is_some_and(|b| b.status == BindStatus::Complete);
    let exact = (0..c.words.len())
        .any(|i| role(c, i) == Some(&Role::Option) && value_at(&c.shapes, i) == Some("-exact"));
    let versions: Vec<Option<&str>> = roles
        .iter()
        .enumerate()
        .filter(|(_, r)| matches!(r, Role::Arg(ArgType::PackageVersion)))
        .map(|(i, _)| value_at(&c.shapes, i))
        .collect();
    let requirements = if complete && versions.iter().all(Option::is_some) {
        versions.into_iter().flatten().map(str::to_owned).collect()
    } else {
        Vec::new()
    };
    let word = roles
        .iter()
        .position(|r| matches!(r, Role::Arg(ArgType::PackageName)))
        .and_then(|i| c.words.get(i))
        .map_or(c.node.text_range(), SyntaxNode::text_range);
    Require {
        name: required_package(c),
        requirements,
        exact,
        range: c.node.text_range(),
        word,
        load_time: model.runs_at_load(id),
        probe: is_probe(model, id),
    }
}

/// Whether command `id` runs in the script of a `catch`, or in the body of
/// a `try` with an `on error` or `trap` handler, through scripts that run
/// right away ([`Command::run_chain`]).
fn is_probe(model: &FileModel, id: CommandId) -> bool {
    let c = &model.commands[id];
    let range = c.node.text_range();
    let enclosing = c.run_chain.split_last().map_or(&[][..], |(_, rest)| rest);
    enclosing.iter().any(|&outer| {
        let o = &model.commands[outer];
        let in_body = o
            .words
            .get(1)
            .is_some_and(|w| w.text_range().contains_range(range));
        match o.path.first().map(String::as_str) {
            Some("catch") if o.path.len() == 1 => in_body,
            Some("try") if o.path.len() == 1 => in_body && handles_errors(o),
            _ => false,
        }
    })
}

/// Whether a `try` has an `on error` (`on 1`) or a `trap` handler.
fn handles_errors(c: &Command) -> bool {
    (0..c.words.len()).any(|i| {
        role(c, i) == Some(&Role::Keyword)
            && match value_at(&c.shapes, i) {
                Some("trap") => true,
                Some("on") => matches!(value_at(&c.shapes, i + 1), Some("error" | "1")),
                _ => false,
            }
    })
}

/// Whether a command other than `lappend auto_path`/`lappend ::auto_path`
/// writes `auto_path`: a `set auto_path …`, `upvar #0
/// auto_path a`, `namespace upvar :: auto_path a`, ...
fn writes_auto_path(c: &Command, path: &[&str]) -> bool {
    let is_auto_path =
        |i: usize| matches!(value_at(&c.shapes, i), Some("auto_path" | "::auto_path"));
    if path == ["upvar"] && names_global_frame(&c.shapes) {
        return (2..c.words.len()).step_by(2).any(is_auto_path);
    }
    if path == ["namespace", "upvar"] {
        // `namespace upvar NS NAME LOCAL ...`: a computed NS may be `::`.
        let global = value_at(&c.shapes, 2).is_none_or(|ns| ns.trim_matches(':').is_empty());
        return (3..c.words.len()).step_by(2).any(|i| {
            value_at(&c.shapes, i) == Some("::auto_path")
                || (global && value_at(&c.shapes, i) == Some("auto_path"))
        });
    }
    if path == ["lappend"] {
        return false;
    }
    let Some(binding) = &c.binding else {
        return false;
    };
    binding.roles.iter().enumerate().any(|(i, r)| match r {
        Role::Arg(ArgType::Var(r)) | Role::OptionValue(ArgType::Var(r)) => {
            matches!(r.access, VarAccess::Write | VarAccess::ReadWrite) && is_auto_path(i)
        }
        Role::Arg(ArgType::VarList(_)) | Role::OptionValue(ArgType::VarList(_)) => {
            value_at(&c.shapes, i)
                .and_then(split_list)
                .is_some_and(|names| {
                    names
                        .iter()
                        .any(|n| matches!(n.as_str(), "auto_path" | "::auto_path"))
                })
        }
        _ => false,
    })
}

/// `name` without an array index: `a(x)` is `a`.
fn base_name(name: &str) -> &str {
    match name.find('(') {
        Some(open) if name.ends_with(')') => &name[..open],
        _ => name,
    }
}

/// `name` qualified against `namespace`; `?::name` for a relative name in a
/// namespace plume can't name.
fn qualified(namespace: &str, name: &str) -> String {
    let name = base_name(name);
    if name.starts_with("::") {
        name.to_owned()
    } else if namespace.is_empty() {
        format!("?::{name}")
    } else {
        qualify(namespace, name)
    }
}

/// The source target a path value gives.
fn source_target(value: Option<(String, Anchor)>) -> SourceTarget {
    match value {
        // Tcl reads a leading `~` as a home directory.
        Some((v, _)) if v.starts_with('~') => SourceTarget::Dynamic,
        Some((v, anchor)) if v.starts_with('/') => SourceTarget::Path {
            path: normalize_path(Path::new(&v)).to_string_lossy().into_owned(),
            anchor,
        },
        Some((v, _)) => SourceTarget::Relative(v),
        None => SourceTarget::Dynamic,
    }
}

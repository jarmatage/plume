//! File contexts: what one file sees of the workspace. A file sees every
//! proc, class, object and global of the files its roots reach, wherever in
//! load order they are defined; only package requires keep
//! their order.

mod calls;
mod classes;
mod loads;
mod seen;
mod tables;

use seen::Seen;

#[cfg(doc)]
use crate::model::ClassDef;
pub(crate) use classes::{ClassAt, ClassTable, ProcAt, ProcTable};
pub(super) use loads::LoadCache;
use loads::{
    Callers, index_calls, load_requires, own_dynamic_loads, required_before, required_by_edges,
};
use tables::{Names, Tables, Walk, verdict};

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;

use plume_signatures::Registry;
use plume_syntax::TextRange;

use crate::commands::Stop;
use crate::model::{FileModel, Param};
use crate::names::{namespace_of, tail};
use crate::shadow::Parsed;
use crate::summary::{FileSummary, Require, SourceTarget, summarize_with};
use crate::workspace::ProjectProcs;
use crate::workspace::graph::{EdgeKind, FileId, Graph, MissingPackage, MissingSource};
use crate::workspace::packages::Found;

/// What a command name resolves to among the visible procs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resolved {
    /// No visible proc.
    Nothing,
    /// Every visible definition of the proc it names agrees.
    Proc {
        /// The proc's parameters; `None` when they aren't known.
        params: Option<Vec<Param>>,
        /// The packages whose files reach every defining file without
        /// following requires, sorted.
        packages: Vec<String>,
        /// Some definition is in the file itself.
        in_file: bool,
    },
    /// Definitions disagree, or plume can't tell which proc runs.
    Ambiguous,
}

/// What may have been loaded: packages by name, or, after code plume can't
/// read, anything.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Loads {
    /// The names of the packages that may have been loaded.
    pub packages: BTreeSet<String>,
    /// Something plume can't read may have loaded any package: a computed
    /// `package require`, a `source` that reached no file, `eval $s`,
    /// `load`, ...
    pub anything: bool,
}

impl Loads {
    /// Whether `package` may have been loaded.
    #[must_use]
    pub fn may_load(&self, package: &str) -> bool {
        self.anything || self.packages.contains(package)
    }

    fn add(&mut self, other: &Loads) {
        self.anything |= other.anything;
        for package in &other.packages {
            self.add_package(package);
        }
    }

    fn add_package(&mut self, package: &str) {
        if !self.packages.contains(package) {
            self.packages.insert(package.to_owned());
        }
    }
}

/// A `TclOO` class as every visible file defines it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClassView {
    /// The class key ([`ClassDef::name`]).
    pub name: String,
    /// Every class of the hierarchy is visible, created somewhere visible,
    /// and readable, no visible file runs `oo::objdefine` on a computed
    /// object, and no visible file has code plume can't read that may
    /// define methods.
    pub complete: bool,
    /// The methods an instance has, by name: the first definition in
    /// method resolution order, then `oo::object`'s.
    pub methods: BTreeMap<String, MethodInfo>,
    /// What the constructor accepts.
    pub constructor: Ctor,
    /// The class's own `variable` declarations in every visible file, when
    /// they are all readable, the class is created somewhere visible, and no
    /// visible file has code plume can't read that may declare more.
    pub variables: Option<Vec<String>>,
    /// Every other visible class whose hierarchy contains this one, sorted.
    pub subclasses: Vec<String>,
    /// Some class of the hierarchy defines its own `unknown` method, which
    /// takes any method name (`oo::object`'s doesn't count).
    pub unknown_handler: bool,
    /// Some method of a class of the hierarchy, or of a class plume can't
    /// name, may link names or run code in its caller's frame.
    pub reaches_callers: bool,
}

/// One method of a [`ClassView`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MethodInfo {
    /// The method's parameters; `None` for a `forward`, or when they aren't
    /// known.
    pub params: Option<Vec<Param>>,
    /// Callable from outside the object.
    pub exported: bool,
    /// Every visible definition of the method in the class that gives it
    /// has the same params.
    pub agreed: bool,
}

/// What a class's constructor accepts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ctor {
    /// No constructor in a complete hierarchy: any arguments (tclsh).
    Any,
    /// The params of the first constructor in method resolution order.
    Params(Option<Vec<Param>>),
    /// Some class that may have a constructor isn't seen whole.
    Unknown,
}

/// A file's place in the workspace.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Membership {
    /// The file isn't one of a workspace's.
    Outside,
    /// The file is one of a workspace's, and no other file reaches it.
    Standalone,
    /// Another file of the workspace reaches the file.
    Reached,
}

/// What one file sees of the workspace.
#[derive(Debug, Clone)]
pub struct FileContext {
    /// Whether the file is a workspace's, and other files of it reach it.
    pub membership: Membership,
    /// Some `source` that reaches the file is in a proc body.
    pub sourced_in_proc: bool,
    /// The files the file's `source` commands and `ifneeded` scripts name that
    /// don't exist.
    pub missing_sources: Vec<MissingSource>,
    /// The file's `package require`s that find no package, or no version of
    /// it.
    pub missing_packages: Vec<MissingPackage>,
    /// What some chain may have loaded before it enters the file: by a
    /// `package require` in any form (a probe, or in a proc body that may
    /// have run) before the edge into the file, by code plume can't read
    /// there, or in a file that an earlier edge of the same file reaches.
    pub required_before: Loads,
    /// The packages a load-time, non-probe require names in any file the
    /// file's roots reach.
    pub required_in_chains: BTreeSet<String>,
    /// The file's stops that no longer stop: a `source` that reached a
    /// file or reads a static relative path, a `package
    /// require` of a bundled package or of one found and fully readable,
    /// and a `namespace import` with literal patterns.
    pub resolved_stops: Vec<TextRange>,
    /// Another visible file may define commands plume can't see.
    pub commands_unknowable: bool,
    /// The file's own `package require`s.
    pub requires: Vec<Require>,
    /// For each of the file's own edges (a `source` or `package require`
    /// command, or an `ifneeded` script word, by its range), what the files
    /// it reaches may load: what a `package require` in any form names
    /// there, the packages those files belong to, or anything after code
    /// plume can't read.
    pub required_by_edges: Vec<(TextRange, Loads)>,
    /// The file's own commands that may load packages plume can't name, in
    /// source order: code plume can't read (`eval $s`, `load`, a computed
    /// command name, ...), a `source` that reached no file, and a `package
    /// require` of a computed name or of a found package plume can't read.
    pub dynamic_loads: Vec<TextRange>,
    /// The file, `None` outside a workspace.
    own: Option<FileId>,
    tables: Arc<Tables>,
    globals: GlobalView,
    /// What the visible files define, whether or not that is all there is.
    defined: Arc<BTreeSet<String>>,
    /// The global that Tcl sets before it runs the file: `dir` for a
    /// `pkgIndex.tcl`.
    provided: Option<&'static str>,
    /// The visible files that define each global or namespace variable, by
    /// tail.
    definers: Arc<HashMap<String, Vec<FileId>>>,
    /// The visible files that read each global without defining it.
    readers: Arc<HashMap<String, Vec<FileId>>>,
    /// The tails of the globals the file itself links or writes by a
    /// qualified name or in a frame plume can't name.
    retyped: BTreeSet<String>,
    /// [`FileContext::computes_command_names`].
    computes_command_names: bool,
    /// The procs of the workspace's own files, seen or not.
    project_procs: Arc<ProjectProcs>,
}

/// What is known of the global and namespace variables.
#[derive(Debug, Clone)]
enum GlobalView {
    /// Some visible file may write globals plume can't see, or the file
    /// isn't run at the global level.
    Unknowable,
    /// The file sees no other: which globals are defined isn't asked.
    Unasked,
    /// Those the visible files define.
    Known(Globals),
}

#[derive(Debug, Clone)]
struct Globals {
    defined: Arc<BTreeSet<String>>,
    /// The names a root reads without setting them.
    env_reads: BTreeSet<String>,
}

impl FileContext {
    /// The context of a file outside a workspace: nothing resolves and
    /// nothing is known about globals.
    #[must_use]
    pub fn standalone() -> FileContext {
        FileContext {
            membership: Membership::Outside,
            sourced_in_proc: false,
            missing_sources: Vec::new(),
            missing_packages: Vec::new(),
            required_before: Loads::default(),
            required_in_chains: BTreeSet::new(),
            resolved_stops: Vec::new(),
            commands_unknowable: false,
            requires: Vec::new(),
            required_by_edges: Vec::new(),
            dynamic_loads: Vec::new(),
            own: None,
            tables: Arc::default(),
            globals: GlobalView::Unasked,
            defined: Arc::default(),
            provided: None,
            definers: Arc::default(),
            readers: Arc::default(),
            retyped: BTreeSet::new(),
            computes_command_names: false,
            project_procs: Arc::default(),
        }
    }

    /// [`FileContext::standalone`], with the names and the reach of the
    /// file's own procs, classes and objects: what
    /// [`FileContext::call_reaches`], [`FileContext::class`] and
    /// [`FileContext::methods_reach_callers`] say of the file's own calls.
    #[must_use]
    pub fn of_own_calls(parsed: &Parsed, model: &FileModel, registry: &Registry) -> FileContext {
        let own = summarize_with(
            Path::new(""),
            &parsed.shadowed,
            model,
            registry,
            &BTreeMap::new(),
        );
        let mut tables = Tables::default();
        tables.add_procs(&own, None, None);
        tables.add_classes(&own);
        tables.add_names();
        let mut callers = Callers::new();
        index_calls(&mut callers, 0, &own);
        tables.close_reach(&[&own], &[0], || &callers, false);
        FileContext {
            tables: Arc::new(tables),
            ..FileContext::standalone()
        }
    }

    /// This context in a workspace whose own files define `procs`.
    pub(super) fn with_project_procs(mut self, procs: &Arc<ProjectProcs>) -> FileContext {
        self.project_procs = Arc::clone(procs);
        self
    }

    /// Whether some file of the workspace, seen or not, defines a proc under
    /// the name `name`, as a call from the global namespace writes it: a
    /// relative name after a `namespace eval` doesn't count.
    #[must_use]
    pub fn is_project_proc(&self, name: &str) -> bool {
        self.project_procs.has(name)
    }

    /// Whether some file of the workspace, seen or not, defines a proc whose
    /// name ends in `tail`, in any namespace.
    #[must_use]
    pub fn has_project_tail(&self, tail: &str) -> bool {
        self.project_procs.has_tail(tail)
    }

    /// Whether the bundled command `name` (without a leading `::`) may be a
    /// proc here though no visible file defines one: a file of the workspace
    /// does, and the file sees code plume can't read, which may have loaded
    /// it.
    #[must_use]
    pub fn may_be_unseen_proc(&self, name: &str) -> bool {
        self.tables.redefined.by_proc.contains(name)
    }

    /// Whether the bundled command `name` (without a leading `::`) may be
    /// another command here by a `rename`, an `interp alias` or a `namespace
    /// import`: of a visible file, or of any of the workspace as for
    /// [`FileContext::may_be_unseen_proc`].
    #[must_use]
    pub fn may_be_renamed(&self, name: &str) -> bool {
        self.tables.redefined.otherwise.contains(name)
    }

    /// Whether a proc or lambda of a visible file links `name` from a
    /// caller's frame with `upvar`
    /// ([`FileModel::linked_from_callers`]).
    #[must_use]
    pub fn linked_from_callers(&self, name: &str) -> bool {
        self.tables.linked_from_callers.contains(name)
    }

    /// Whether a visible file may set or link the variable `name` in a
    /// caller's frame under that name: an `uplevel`, `upvar` or `tailcall` in
    /// it has the word. A name put together at run time isn't seen.
    #[must_use]
    pub fn may_be_set_in_callers(&self, name: &str) -> bool {
        self.tables.words_for_callers.contains(name)
    }

    /// Whether a visible file may give the bundled ensemble `name` (without
    /// a leading `::`) other subcommands
    /// ([`FileModel::reconfigured`](crate::FileModel::reconfigured)).
    #[must_use]
    pub fn reconfigured(&self, name: &str) -> bool {
        self.tables.reconfigured.contains(name)
    }

    /// The visible proc a call of `name` in `namespace` runs, as Tcl 8.6
    /// looks it up: a `::` name is exact; otherwise `ns::name`, then each
    /// `namespace path` entry, then `::name`. In an unknown namespace
    /// (`""`), a relative name resolves only when every visible proc with
    /// its tail is the global one. Literal imports are commands of the
    /// importing namespace; a computed path, export or import abstains, and
    /// so does a name whose tail a visible file creates by other means than
    /// `proc` or renames.
    #[must_use]
    pub fn resolve_command(&self, namespace: &str, name: &str) -> Resolved {
        let t = &self.tables;
        // Most calls are of commands no visible proc has the name of. (A name
        // that ends in a colon, or whose tail begins with one, has another
        // tail once it is qualified.)
        let last = tail(name);
        if !last.is_empty() && !last.starts_with(':') && !t.has_name(|n| &n.procs, last) {
            return Resolved::Nothing;
        }
        let other_proc = |q: &str| Names::other(&t.names.procs, q);
        let Some((candidates, dynamic_path)) = t.candidates(namespace, name, &other_proc) else {
            return Resolved::Ambiguous;
        };
        // A command made by other means than `proc` (an alias, object or
        // class, a proc of an unknown namespace) or a `rename` with the tail
        // may be what runs, at this candidate or an earlier one, or may
        // have replaced the proc.
        let remade = t.created.contains(tail(name)) || t.renames.contains(tail(name));
        for (i, qualified) in candidates.iter().enumerate() {
            let (definitions, maybe) = t.lookup(qualified, &mut Walk::default());
            if maybe {
                return Resolved::Ambiguous;
            }
            if !definitions.is_empty() {
                return if remade {
                    Resolved::Ambiguous
                } else {
                    verdict(&definitions, self.own)
                };
            }
            if i == 0 && dynamic_path && other_proc(qualified) {
                return Resolved::Ambiguous;
            }
        }
        Resolved::Nothing
    }

    /// Whether a call of `name` in `namespace` may run a command plume
    /// knows of: a visible proc, a created command with its tail, or a
    /// visible class or object with its tail.
    #[must_use]
    pub fn knows_command(&self, namespace: &str, name: &str) -> bool {
        let t = &self.tables;
        let tail = tail(name);
        self.resolve_command(namespace, name) != Resolved::Nothing
            || t.created.contains(tail)
            || t.names.classes.contains_key(tail)
            || t.names.objects.contains_key(tail)
    }

    /// Whether a visible file has a proc with the tail `name`.
    #[must_use]
    pub fn has_proc(&self, name: &str) -> bool {
        self.tables.names.procs.contains_key(name)
    }

    /// Whether another visible file calls a command with the tail `name` that
    /// no visible file has a proc for.
    #[must_use]
    pub fn called_elsewhere(&self, name: &str) -> bool {
        let file = self.tables.unknown_calls.get(name);
        file.is_some_and(|&file| file.is_none() || file != self.own)
    }

    /// Whether the global or namespace variable `qualified` (`::v`,
    /// `::ns::v`) is defined somewhere visible; `None` when that can't be
    /// known.
    #[must_use]
    pub fn global_defined(&self, qualified: &str) -> Option<bool> {
        let GlobalView::Known(globals) = &self.globals else {
            return None;
        };
        let tail = tail(qualified);
        Some(
            globals.defined.contains(qualified)
                || globals.defined.contains(&format!("?::{tail}"))
                || (namespace_of(qualified) == "::" && globals.env_reads.contains(tail)),
        )
    }

    /// Whether a visible file, or Tcl for a `pkgIndex.tcl`, defines the
    /// global or namespace variable `qualified`. It holds whether or not
    /// [`FileContext::global_defined`] can be known.
    #[must_use]
    pub fn global_seen(&self, qualified: &str) -> bool {
        self.defined.contains(qualified) || self.provided == Some(qualified)
    }

    /// The visible class a command word `name` in `namespace` names, with
    /// every visible file's definitions merged.
    #[must_use]
    pub fn class(&self, namespace: &str, name: &str) -> Option<ClassView> {
        let key = self.tables.find_class(namespace, name)?;
        Some(self.tables.cached_view(&key))
    }

    /// Whether a visible `oo::objdefine`, or `oo::define … self …`, names
    /// an object or class with `name`'s tail: its own methods may replace
    /// any.
    #[must_use]
    pub fn objdefined(&self, name: &str) -> bool {
        self.tables.objdefined.contains(tail(name))
    }

    /// Whether a visible `oo::objdefine` names something other than a
    /// visible class: an object that may be an instance of any class, with
    /// methods of its own.
    #[must_use]
    pub fn objects_objdefined(&self) -> bool {
        let names = &self.tables.names;
        self.tables
            .objdefined
            .iter()
            .any(|o| !names.classes.contains_key(o) || names.objects.contains_key(o))
    }

    /// Whether a call of `name` may run another command than the class or
    /// object of that name: a visible proc has its tail, or a visible
    /// `rename` or `interp alias` names it.
    #[must_use]
    pub fn may_be_other_command(&self, name: &str) -> bool {
        let tail = tail(name);
        let t = &self.tables;
        t.names.procs.contains_key(tail) || t.renames.contains(tail) || t.aliases.contains(tail)
    }

    /// Whether another visible file may give any command, an object's
    /// generated name included, a new meaning: it has a `proc`, `rename` or
    /// `interp alias` of a computed name, a `proc unknown` or a `namespace
    /// unknown`. The file's own are in
    /// [`command_facts`](crate::command_facts).
    #[must_use]
    pub fn computes_command_names(&self) -> bool {
        self.computes_command_names
    }

    /// Whether a call of `name` in `namespace`, in a proc, method or lambda
    /// body, may link names or run code in that body's frame: a visible proc
    /// with its tail reaches a frame up, by itself or through the procs it
    /// calls, or by the arguments the call computes (`computes_argument`
    /// says it computes one). For a class or object name, as a call outside
    /// proc bodies.
    #[must_use]
    pub fn call_reaches(&self, namespace: &str, name: &str, computes_argument: bool) -> bool {
        let t = &self.tables;
        t.reach
            .get(tail(name))
            .is_some_and(|r| r.reaches(computes_argument))
            || t.reaching_object(namespace, name)
    }

    /// Whether a call of the bundled command `name` in `namespace` may run
    /// another command: a visible proc one of the names it is looked up by
    /// finds, or a command made by other means with its tail.
    #[must_use]
    pub fn may_be_proc(&self, namespace: &str, name: &str) -> bool {
        self.tables.may_be_proc(namespace, name)
    }

    /// Whether some visible method, of any class, may link names or run
    /// code in its caller's frame.
    #[must_use]
    pub fn methods_reach_callers(&self) -> bool {
        !self.tables.reaching_methods.is_empty()
    }

    /// Whether a call of the method `method` on an object plume can't type
    /// may link names or run code in its caller's frame: a visible class
    /// whose hierarchy has a method that does has one of that name, or
    /// methods plume can't read. `new` may be a class's; `create` is a
    /// widget's too ([`FileContext::constructors_reach_callers`]).
    #[must_use]
    pub fn untyped_method_reaches(&self, method: &str) -> bool {
        let t = &self.tables;
        if t.reaching_methods.is_empty() {
            return false;
        }
        method == "new"
            || t.reaching_names()
                .is_none_or(|names| names.contains(method))
    }

    /// Whether some visible constructor, of any class, may link names or run
    /// code in its caller's frame.
    #[must_use]
    pub fn constructors_reach_callers(&self) -> bool {
        !self.tables.reaching_constructors.is_empty()
    }

    /// The variables plume knows some visible method may set in its caller's
    /// frame, by their literal names
    /// ([`FileModel::set_in_callers`]); not all of them.
    pub fn set_by_methods(&self) -> impl Iterator<Item = &str> {
        let reaching = self.methods_reach_callers();
        let names = self.tables.set_in_callers.iter();
        names.filter(move |_| reaching).map(String::as_str)
    }

    /// Whether a global or namespace variable with the tail `name` may be
    /// written outside the file's own global and namespace scopes: by
    /// another visible file, through a link or a qualified name in the
    /// file, or by code plume can't see.
    #[must_use]
    pub fn global_written_elsewhere(&self, name: &str) -> bool {
        let elsewhere = |files: &Vec<FileId>| files.iter().any(|&at| Some(at) != self.own);
        matches!(self.globals, GlobalView::Unknowable)
            || self.retyped.contains(name)
            || self.definers.get(name).is_some_and(elsewhere)
    }

    /// Whether another visible file defines, links or declares a global or
    /// namespace variable with the tail `name`, or reads such a global. It
    /// holds whether or not the globals are knowable.
    #[must_use]
    pub fn global_named_elsewhere(&self, name: &str) -> bool {
        [&self.definers, &self.readers]
            .into_iter()
            .filter_map(|files| files.get(name))
            .any(|files| files.iter().any(|&at| Some(at) != self.own))
    }

    /// The class key of the visible object `name` in `namespace` names,
    /// when every visible `create` of it agrees, and no visible file
    /// `oo::objdefine`s or renames it.
    #[must_use]
    pub fn object_class(&self, namespace: &str, name: &str) -> Option<String> {
        self.tables.object_class(namespace, name)
    }
}

/// The context of file `id` of `graph`, which stands alone and has no summary
/// there, given its summary: what [`file_context`] would give had the build
/// made it.
pub(crate) fn context_of_one(
    graph: &Graph,
    packages: &[BTreeSet<String>],
    cache: &LoadCache,
    id: FileId,
    summary: FileSummary,
) -> FileContext {
    let alone = Graph::of_one(graph.files[id].path.clone(), summary);
    let cache = cache.of_one(graph, &alone);
    file_context(&alone, &packages[id..=id], &cache, 0)
}

/// The context of file `id` of `graph`; `packages` are each file's
/// packages, and `cache` the workspace's [`LoadCache`].
pub(crate) fn file_context(
    graph: &Graph,
    packages: &[BTreeSet<String>],
    cache: &LoadCache,
    id: FileId,
) -> FileContext {
    let file = &graph.files[id];
    let path = &file.path;
    let roots = graph.root_ids(id);
    let standalone = graph.is_standalone(path);
    let sourced_in_proc = graph.sourced_in_proc(path);
    let seen = cache.seen.get(graph.visible_ids(id), |visible| {
        Seen::new(graph, packages, cache, visible)
    });
    let another = |files: &[FileId]| files.iter().any(|&at| at != id);
    let commands_unknowable = another(&seen.unreadable);
    let resolved_stops = file
        .summary
        .stops
        .iter()
        .zip(resolved(graph, id, &seen.proc_namespaces))
        .filter(|(_, ok)| *ok)
        .map(|(stop, _)| stop.range)
        .collect();
    let mut required_in_chains = BTreeSet::new();
    let mut in_chains = HashSet::new();
    for &root in &roots {
        in_chains.extend(graph.closure(root).iter().copied());
    }
    for at in in_chains {
        required_in_chains.extend(load_requires(graph, at, None));
    }
    // Code plume can't read, and a file whose top level runs in a
    // namespace, make global facts unknowable.
    let dynamic = seen.dynamic || graph.sourced_in_namespace(path);
    let globals = &file.summary.globals;
    let unnamed = globals.defined.iter().filter(|q| q.starts_with("?::"));
    let retyped = globals
        .linked
        .iter()
        .chain(unnamed)
        .map(|q| tail(q).to_owned())
        .collect();
    let globals = if sourced_in_proc || dynamic {
        GlobalView::Unknowable
    } else if standalone {
        GlobalView::Unasked
    } else {
        GlobalView::Known(Globals {
            defined: Arc::clone(&seen.defined),
            env_reads: roots
                .iter()
                .flat_map(|&at| graph.files[at].summary.globals.env_reads.iter().cloned())
                .collect(),
        })
    };
    FileContext {
        membership: if standalone {
            Membership::Standalone
        } else {
            Membership::Reached
        },
        sourced_in_proc,
        missing_sources: graph.missing_sources(path),
        missing_packages: graph.missing_packages(path),
        required_before: required_before(graph, packages, cache, id),
        required_in_chains,
        resolved_stops,
        commands_unknowable,
        requires: file.summary.requires.clone(),
        required_by_edges: required_by_edges(graph, packages, cache, id),
        dynamic_loads: own_dynamic_loads(graph, id),
        own: Some(id),
        tables: Arc::clone(&seen.tables),
        globals,
        defined: Arc::clone(&seen.defined),
        provided: path
            .file_name()
            .is_some_and(|n| n == "pkgIndex.tcl")
            .then_some("::dir"),
        definers: Arc::clone(&seen.definers),
        readers: Arc::clone(&seen.readers),
        retyped,
        computes_command_names: another(&seen.computing),
        project_procs: Arc::default(),
    }
}

/// Whether each stop of file `id` no longer stops, in order: a `source`
/// whose edge exists (or, in an `ifneeded` script, whose entry is readable
/// and reached all its files), a `source` of a static relative path outside
/// an `ifneeded` script, found or not, a
/// `package require` of a bundled package or of a found one whose entries
/// are all readable and whose files it reached, and a `namespace import`
/// with literal patterns that each import from a namespace with a visible
/// proc (one of `proc_namespaces`): an import from `::msgcat` or
/// `::tcl::mathop` brings commands plume can't see.
fn resolved(graph: &Graph, id: FileId, proc_namespaces: &HashSet<String>) -> Vec<bool> {
    let file = &graph.files[id];
    let summary = &file.summary;
    let has_edge = |kind: &dyn Fn(EdgeKind) -> bool, range: TextRange, to: Option<FileId>| {
        file.outgoing.iter().any(|&at| {
            let edge = &graph.edges[at];
            kind(edge.kind) && edge.range == range && to.is_none_or(|to| edge.to == to)
        })
    };
    let reaches = |kind: EdgeKind, range: TextRange, path: &Path| {
        graph
            .id(path)
            .is_some_and(|to| has_edge(&|k| k == kind, range, Some(to)))
    };
    summary
        .stops
        .iter()
        .map(|stop| match &stop.stop {
            Stop::Source => {
                let in_ifneeded = summary
                    .ifneeded
                    .iter()
                    .any(|entry| entry.range.contains_range(stop.range));
                let relative = summary.sources.iter().any(|edge| {
                    edge.range == stop.range && matches!(edge.target, SourceTarget::Relative(_))
                });
                has_edge(&|k| matches!(k, EdgeKind::Source { .. }), stop.range, None)
                    || (relative && !in_ifneeded)
                    || summary.ifneeded.iter().any(|entry| {
                        entry.range.contains_range(stop.range)
                            && !entry.opaque
                            && entry.sources.iter().all(|target| match target {
                                SourceTarget::Path { path, .. } => {
                                    reaches(EdgeKind::IfNeeded, entry.range, Path::new(path))
                                }
                                _ => false,
                            })
                    })
            }
            Stop::Require(_) => summary
                .requires
                .iter()
                .zip(&file.found)
                .find(|(require, _)| require.range == stop.range)
                .is_some_and(|(_, found)| match found {
                    Some(Found::Bundled) => true,
                    Some(Found::Files {
                        files,
                        opaque: false,
                        ..
                    }) => files
                        .iter()
                        .all(|f| reaches(EdgeKind::Require, stop.range, f)),
                    _ => false,
                }),
            Stop::Import => summary
                .literal_imports
                .iter()
                .find(|(range, _)| *range == stop.range)
                .is_some_and(|(_, patterns)| {
                    patterns
                        .iter()
                        .all(|p| proc_namespaces.contains(&namespace_of(&canonical(p))))
                }),
            Stop::Load | Stop::Alias | Stop::AutoLoad => false,
        })
        .collect()
}

/// `name` with each separator of two or more colons as `::` and no
/// trailing one, as Tcl reads a qualified name.
pub(crate) fn canonical(name: &str) -> String {
    let parts: Vec<&str> = name.split("::").filter(|p| !p.is_empty()).collect();
    format!("::{}", parts.join("::"))
}

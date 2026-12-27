//! What a word of a file names: the procs a call may run, the signature of a
//! bundled command, the files a `source` or `package require` reads. The
//! language server turns these facts into hover, go to definition and
//! symbols; they are paths, text ranges and structured data, so they are
//! tested without a server.

mod methods;
pub(crate) use methods::Reachable;
mod outline;
mod unreached;
mod words;

pub use outline::{Outline, OutlineKind, WorkspaceSymbol, outline};
use std::cell::OnceCell;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
pub(crate) use unreached::{Unreached, current_summary};
pub(crate) use words::{changes_scope, names_scope_changer};

use plume_signatures::{CommandSig, Registry, Role, SigBody};
use plume_syntax::{Dialect, SyntaxKind, SyntaxNode, TextRange, TextSize, WordShape};

use crate::bind::{Binder, Bound};
use crate::build::class_key;
use crate::model::{
    ClassDef, Command, MethodDef, NameRef, Param, ScopeId, ScopeKind, Target, VarEventKind,
    value_at,
};
use crate::paths::list_join;
use crate::summary::{FileSummary, ProcSummary, global_sites, procs};
use crate::workspace::{ClassAt, ClassTable, FileId, Found, ProcAt, ProcTable};
use crate::{FileModel, Workspace};

/// A place in a file: the file navigated when `path` is `None`, else the
/// file at `path`. The range is an offset range of that file's text read as
/// Tcl reads it (without a byte order mark, with `\n` line endings).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Site {
    /// The file; `None` for the file navigated.
    pub path: Option<PathBuf>,
    /// The place in the file.
    pub range: TextRange,
}

/// A proc a name may run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcInfo {
    /// The fully qualified name, `::ns::name`.
    pub qualified: String,
    /// The parameter list as Tcl lists it (`a {b 1} args`); `None` when
    /// plume can't read it.
    pub params: Option<String>,
    /// The comment block directly above the definition.
    pub doc: Option<String>,
    /// The definition's name word.
    pub site: Site,
}

/// What a word names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Referent {
    /// The procs a call may run, in the order the lookup finds them.
    Procs(Vec<ProcInfo>),
    /// A bundled command or subcommand.
    Signature {
        /// The full names of the command and its subcommands.
        path: Vec<String>,
        /// The synopsis, when the signature has one.
        synopsis: Option<String>,
        /// The summary, when the signature has one.
        summary: Option<String>,
    },
    /// The files a `source` reads.
    Source(Vec<PathBuf>),
    /// A package a `package require` finds.
    Package {
        /// The package name.
        name: String,
        /// Each satisfying version with its index file, in lookup order.
        versions: Vec<(String, PathBuf)>,
        /// The files that provide it.
        files: Vec<PathBuf>,
    },
    /// A variable.
    Variable(VariableInfo),
    /// A `TclOO` class.
    Class(ClassInfo),
    /// The definitions of a method a call may run.
    Methods(Vec<MethodTarget>),
}

/// A variable a word names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VariableInfo {
    /// The name: as written in its scope for a local, a parameter, a link
    /// and a class variable, qualified (`::x`, `::ns::x`) for a global or
    /// namespace variable.
    pub name: String,
    /// What kind of variable it is.
    pub kind: VariableKind,
    /// The places it is set, in the order the lookup finds them. For a
    /// parameter, the parameter.
    pub sites: Vec<Site>,
}

/// What kind of variable a word names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VariableKind {
    /// A local of a proc, method or lambda.
    Local {
        /// What owns it.
        owner: Owner,
    },
    /// A parameter.
    Param {
        /// What owns it.
        owner: Owner,
        /// The default value.
        default: Option<String>,
    },
    /// A local that `global`, `variable`, `upvar` or `namespace upvar`
    /// links to another variable.
    Linked {
        /// The command that links: `global`, `variable`, `upvar` or
        /// `namespace upvar`; `my variable` too.
        by: String,
        /// The qualified name it links to; `None` when plume can't know it.
        target: Option<String>,
        /// The link word, where the definition goes when nothing sets the
        /// target.
        link: Site,
    },
    /// A global or namespace variable.
    Global,
    /// A variable a class declares for its methods.
    Class {
        /// The class's key, `::C`.
        class: String,
    },
}

/// What owns a local variable or a parameter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Owner {
    /// A proc, by qualified name.
    Proc(String),
    /// A method, constructor or destructor.
    Method {
        /// The class's key, `::C`; `None` when plume can't name it.
        class: Option<String>,
        /// The method's name; `None` when plume can't name it.
        method: Option<String>,
    },
    /// A lambda.
    Lambda,
}

/// A `TclOO` class a word names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClassInfo {
    /// The key, `::C` or `::ns::C`.
    pub name: String,
    /// The comment block above the first `oo::class create` of it.
    pub doc: Option<String>,
    /// Its `superclass` references, `::key` when they name a visible class,
    /// else as written.
    pub superclasses: Vec<String>,
    /// Its `mixin` references, as the superclasses.
    pub mixins: Vec<String>,
    /// Its constructor and its own methods, in order, each name once.
    pub members: Vec<Member>,
    /// The name words of its `oo::class create`s.
    pub sites: Vec<Site>,
}

/// What kind of member a class definition gives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemberKind {
    /// A `constructor`.
    Constructor,
    /// A `method`.
    Method,
    /// A `forward`.
    Forward,
}

/// A constructor or method a class defines.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Member {
    /// What it is.
    pub kind: MemberKind,
    /// Its name; `constructor` for a constructor.
    pub name: String,
    /// The parameter list as in [`ProcInfo::params`]; `None` for a
    /// `forward` and when plume can't read it.
    pub params: Option<String>,
}

/// A definition of a method a call may run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MethodTarget {
    /// The key of the class that defines it, `::C`.
    pub class: String,
    /// The method.
    pub member: Member,
    /// The comment block above the definition.
    pub doc: Option<String>,
    /// The method's name word.
    pub site: Site,
}

/// A word and what it names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Named {
    /// The word.
    pub range: TextRange,
    /// What it names.
    pub referent: Referent,
}

impl Named {
    /// The places the word leads to: a proc's name word, or the start of
    /// each file of a `source` or a package.
    #[must_use]
    pub fn sites(&self) -> Vec<Site> {
        let start = |path: &PathBuf| Site {
            path: Some(path.clone()),
            range: TextRange::empty(0.into()),
        };
        match &self.referent {
            Referent::Procs(procs) => procs.iter().map(|p| p.site.clone()).collect(),
            Referent::Signature { .. } => Vec::new(),
            Referent::Source(files) | Referent::Package { files, .. } => {
                files.iter().map(start).collect()
            }
            Referent::Variable(v) => match &v.kind {
                VariableKind::Linked { link, .. } if v.sites.is_empty() => vec![link.clone()],
                _ => v.sites.clone(),
            },
            Referent::Class(c) => c.sites.clone(),
            Referent::Methods(methods) => methods.iter().map(|m| m.site.clone()).collect(),
        }
    }
}

/// A file as navigation reads it.
#[derive(Debug, Clone, Copy)]
pub struct Navigation<'a> {
    /// The file's model.
    pub model: &'a FileModel,
    /// The registry the file was parsed with.
    pub registry: &'a Registry,
    /// The file's path, when it is a file.
    pub path: Option<&'a Path>,
    /// The workspace the file is in.
    pub workspace: Option<&'a Workspace>,
}

/// The word a position is on: a word of a command of the model, or word 0
/// of a command in a script read from an unknown command's braced word.
enum Hit {
    Word {
        command: usize,
        word: usize,
    },
    Script {
        name: String,
        namespace: String,
        holder: Option<usize>,
    },
}

/// How a word was read: what the search needs to know of it.
pub(crate) enum Origin {
    /// A variable word or substitution.
    Variable(Occurrence),
    /// A word of a command of the model.
    Word {
        /// The command.
        command: usize,
        /// The word's index.
        word: usize,
    },
    /// Word 0 of a command of a script that may be data.
    Script {
        /// The name as written.
        name: String,
        /// The command of the model whose braced word holds the script.
        holder: Option<usize>,
    },
}

/// A word that names a variable, and where it is written.
pub(crate) struct Occurrence {
    /// The name as written, without an array index.
    pub(crate) name: String,
    /// The word, or the substitution.
    pub(crate) range: TextRange,
    /// The variable scope the word is in.
    pub(crate) scope: ScopeId,
    /// The namespace it is in; `""` when plume can't name it.
    pub(crate) namespace: String,
    /// The key of the class whose `variable` definition declares it.
    pub(crate) class: Option<String>,
}

/// The facts one request reads.
pub(crate) struct Facts<'a> {
    /// The file's model.
    model: &'a FileModel,
    /// The file's own procs, as its summary has them.
    pub(crate) own: Vec<ProcSummary>,
    /// Built when a word needs it: it reads every file the file sees.
    table: OnceCell<ProcTable>,
    /// The same for classes.
    classes: OnceCell<ClassTable>,
    /// The workspace and the file's id in it, when it is one of its files.
    pub(crate) workspace: Option<(&'a Workspace, FileId)>,
    /// The file's summary, where the workspace's isn't of this model: the
    /// model that reads the arms that never run.
    current: Option<FileSummary>,
}

impl Facts<'_> {
    /// Whether the document's definitions are those of `current`.
    pub(crate) fn is_current(&self) -> bool {
        self.current.is_some()
    }

    /// The classes the file sees.
    pub(crate) fn classes(&self) -> &ClassTable {
        self.classes.get_or_init(|| {
            let Some((workspace, id)) = self.workspace else {
                let mut table = ClassTable::of_classes(
                    &self.model.classes,
                    &self.model.objects,
                    &self.model.objdefined,
                    self.model.dynamic_objdefine,
                );
                table.add_object_methods(None, &self.model.object_methods);
                return table;
            };
            match &self.current {
                Some(own) => workspace.class_table_with(id, own),
                None => workspace.class_table(id),
            }
        })
    }

    /// The procs the file sees.
    pub(crate) fn table(&self) -> &ProcTable {
        self.table.get_or_init(|| match self.workspace {
            Some((workspace, id)) => match &self.current {
                Some(own) => workspace.proc_table_with(id, own),
                None => workspace.proc_table(id),
            },
            None => ProcTable::of_procs(&self.own),
        })
    }
}

impl Navigation<'_> {
    /// What the word at `offset` names; `None` for anything else.
    #[must_use]
    pub fn named_at(&self, offset: TextSize) -> Option<Named> {
        self.reading(offset, |read| read.named_in(offset))
    }

    /// [`Navigation::named_at`], by this model.
    fn named_in(&self, offset: TextSize) -> Option<Named> {
        let facts = self.facts();
        let (named, _) = self.named_origin(&facts, offset)?;
        // `source $::env(DIR)/lib.tcl` with a promised value: the file says
        // more than the variable, which the project's config sets.
        if let Referent::Variable(variable) = &named.referent
            && variable.name == "::env"
            && let Some((Hit::Word { .. }, range)) = self.hit(offset)
            && let Some(source @ Referent::Source(_)) = Navigation::workspace_word(&facts, range)
        {
            return Some(Named {
                range,
                referent: source,
            });
        }
        Some(named)
    }

    /// The facts of one request: build them once for as many words as the
    /// request asks about.
    pub(crate) fn facts(&self) -> Facts<'_> {
        let workspace = self
            .workspace
            .zip(self.path)
            .and_then(|(w, path)| Some((w, w.file_id(path)?)));
        Facts {
            model: self.model,
            table: OnceCell::new(),
            classes: OnceCell::new(),
            own: procs(self.model, self.registry),
            workspace,
            current: self
                .registry
                .reads_never_run()
                .then(|| current_summary(self)),
        }
    }

    /// [`Navigation::facts`] for a request that is answered from the text
    /// as it is now, not as the last pass saw it: the document's own procs
    /// and classes are those of this model.
    pub(crate) fn facts_now(&self) -> Facts<'_> {
        let mut facts = self.facts();
        if facts.workspace.is_some() && facts.current.is_none() {
            facts.current = Some(current_summary(self));
        }
        facts
    }

    /// What the word at `offset` names, and how it was read.
    pub(crate) fn named_origin(
        &self,
        facts: &Facts<'_>,
        offset: TextSize,
    ) -> Option<(Named, Origin)> {
        if let Some(occurrence) = self.variable_at(offset) {
            let referent = self.variable(facts, &occurrence)?;
            let named = Named {
                range: occurrence.range,
                referent,
            };
            return Some((named, Origin::Variable(occurrence)));
        }
        match self.hit(offset)? {
            (Hit::Word { command, word }, range) => {
                let named = self.in_command(facts, command, word, range)?;
                Some((named, Origin::Word { command, word }))
            }
            (
                Hit::Script {
                    name,
                    namespace,
                    holder,
                },
                range,
            ) => {
                let referent = self.call(facts, &namespace, &name, None)?;
                Some((Named { range, referent }, Origin::Script { name, holder }))
            }
        }
    }

    /// What the variable of `occurrence` is, and where it is set.
    pub(crate) fn variable(&self, facts: &Facts<'_>, occurrence: &Occurrence) -> Option<Referent> {
        if let Some(class) = &occurrence.class {
            return Some(Referent::Variable(self.class_variable(
                facts,
                class,
                &occurrence.name,
            )));
        }
        let binder = Binder::with_possible(self.model, &self.callbacks());
        let info = match binder.bind(
            occurrence.scope,
            &occurrence.namespace,
            &occurrence.name,
            &|class, name| facts.classes().declares(class, name),
        ) {
            Bound::Nothing => return None,
            Bound::Param(p) => VariableInfo {
                name: p.name.clone(),
                kind: VariableKind::Param {
                    owner: self.owner(occurrence.scope)?,
                    default: p.default.clone(),
                },
                sites: vec![Site {
                    path: None,
                    range: p.range,
                }],
            },
            Bound::Link(event, link) => {
                let sites = match &link.target {
                    Some(target) => self.places(facts, std::slice::from_ref(target)).1,
                    None => Vec::new(),
                };
                VariableInfo {
                    name: occurrence.name.clone(),
                    kind: VariableKind::Linked {
                        by: link.by.to_owned(),
                        target: link.target,
                        link: Site {
                            path: None,
                            range: event.range,
                        },
                    },
                    sites,
                }
            }
            Bound::Class(class) => self.class_variable(facts, &class, &occurrence.name),
            Bound::Local => VariableInfo {
                name: occurrence.name.clone(),
                kind: VariableKind::Local {
                    owner: self.owner(occurrence.scope)?,
                },
                sites: self.writes(occurrence.scope, &occurrence.name),
            },
            Bound::Global(candidates) => {
                let (name, sites) = self.places(facts, &candidates);
                VariableInfo {
                    name,
                    kind: VariableKind::Global,
                    sites,
                }
            }
        };
        Some(Referent::Variable(info))
    }

    /// The variable `name` that class `key` declares, with its `variable`
    /// declarations.
    fn class_variable(&self, facts: &Facts<'_>, key: &str, name: &str) -> VariableInfo {
        let mut sites = Vec::new();
        for at in facts.classes().definitions(key) {
            let Some((path, def)) = self.class_def(facts, at) else {
                continue;
            };
            for (declared, range) in &def.variable_words {
                if declared == name {
                    sites.push(Site {
                        path: path.clone(),
                        range: *range,
                    });
                }
            }
        }
        VariableInfo {
            name: name.to_owned(),
            kind: VariableKind::Class {
                class: format!("::{key}"),
            },
            sites,
        }
    }

    /// The class definition at `at` and the path of its file; `None` for
    /// the file navigated.
    pub(crate) fn class_def<'x>(
        &'x self,
        facts: &'x Facts<'_>,
        at: ClassAt,
    ) -> Option<(Option<PathBuf>, &'x ClassDef)> {
        match (at.file, facts.workspace) {
            (Some(file), Some((workspace, own))) if file != own || facts.current.is_none() => {
                let (path, def) = workspace.class_at(at)?;
                Some(((file != own).then(|| path.to_path_buf()), def))
            }
            _ => Some((None, self.model.classes.get(at.index)?)),
        }
    }

    /// Class `key`, from the definitions of the files the file sees. When
    /// none of them creates it, and `visible_only` isn't set, from the
    /// workspace's own files that do.
    fn class_info(&self, facts: &Facts<'_>, key: &str, visible_only: bool) -> Option<ClassInfo> {
        let visible: Vec<(Option<PathBuf>, &ClassDef)> = facts
            .classes()
            .definitions(key)
            .filter_map(|at| self.class_def(facts, at))
            .collect();
        let creates = |defs: &[(Option<PathBuf>, &ClassDef)]| {
            defs.iter().any(|(_, d)| !d.created_at.is_empty())
        };
        let defs = if creates(&visible) {
            visible
        } else {
            let own: Vec<(Option<PathBuf>, &ClassDef)> = match facts.workspace {
                Some((workspace, id)) if !visible_only => workspace
                    .own_class_creates(id, key)
                    .into_iter()
                    .map(|(path, def)| (Some(path.to_path_buf()), def))
                    .collect(),
                _ => Vec::new(),
            };
            if own.is_empty() { visible } else { own }
        };
        if defs.is_empty() {
            return None;
        }
        let table = facts.classes();
        let reference = |r: &NameRef| match table.class(&r.namespace, &r.name) {
            Some(class) => format!("::{class}"),
            None => r.name.clone(),
        };
        let mut superclasses: Vec<String> = Vec::new();
        let mut mixins: Vec<String> = Vec::new();
        let mut members: Vec<Member> = Vec::new();
        let mut sites: Vec<Site> = Vec::new();
        for (_, def) in &defs {
            for r in &def.superclasses {
                let r = reference(r);
                if !superclasses.contains(&r) {
                    superclasses.push(r);
                }
            }
            for r in &def.mixins {
                let r = reference(r);
                if !mixins.contains(&r) {
                    mixins.push(r);
                }
            }
        }
        if let Some((_, def)) = defs.iter().find(|(_, d)| d.constructor.exists()) {
            members.push(Member {
                kind: MemberKind::Constructor,
                name: "constructor".to_owned(),
                params: param_list(def.constructor.params()),
            });
        }
        for (path, def) in &defs {
            for m in &def.methods {
                if !members
                    .iter()
                    .any(|x| x.kind != MemberKind::Constructor && x.name == m.name)
                {
                    members.push(member_of(m));
                }
            }
            sites.extend(def.created_at.iter().map(|&range| Site {
                path: path.clone(),
                range,
            }));
        }
        let doc = defs
            .iter()
            .find(|(_, d)| !d.created_at.is_empty())
            .and_then(|(_, d)| d.doc.clone());
        Some(ClassInfo {
            name: format!("::{key}"),
            doc,
            superclasses,
            mixins,
            members,
            sites,
        })
    }

    /// The class a word of a command names: the class of `oo::class create`
    /// and `oo::define`, and what `superclass` and `mixin` list.
    fn class_word(&self, facts: &Facts<'_>, c: &Command, word: usize) -> Option<Referent> {
        let literal = |i: usize| value_at(&c.shapes, i);
        let name = c.name.as_deref()?;
        let name = name.strip_prefix("::").unwrap_or(name);
        let written = literal(word)?;
        let key = match (c.dialect, name) {
            (Dialect::Tcl, "oo::class") if word == 2 && literal(1) == Some("create") => {
                class_key(&c.namespace, written)?
            }
            (Dialect::Tcl, "oo::define") if word == 1 => class_key(&c.namespace, written)?,
            // The classes a `superclass` or `mixin` definition lists, as
            // `oo::define C superclass A` and in a definition script.
            (Dialect::Tcl, "oo::define")
                if word >= 3 && matches!(literal(2), Some("superclass" | "mixin")) =>
            {
                Navigation::referenced(facts, c, written)?
            }
            (Dialect::Tcl, "nextto") if word == 1 => Navigation::referenced(facts, c, written)?,
            (Dialect::OoDefine, "superclass" | "mixin") if word >= 1 => {
                Navigation::referenced(facts, c, written)?
            }
            _ => return None,
        };
        self.class_info(facts, &key, false).map(Referent::Class)
    }

    /// The key of the class a `superclass` or `mixin` word names: the
    /// visible class, else the one it would create. `None` for a slot
    /// operation (`-append`).
    fn referenced(facts: &Facts<'_>, c: &Command, written: &str) -> Option<String> {
        if written.starts_with('-') {
            return None;
        }
        facts
            .classes()
            .class(&c.namespace, written)
            .or_else(|| class_key(&c.namespace, written))
    }

    /// The writes of the local `name` of scope `scope`, in source order;
    /// when there are none, its possible writes.
    fn writes(&self, scope: ScopeId, name: &str) -> Vec<Site> {
        let events = || {
            self.model
                .scope_events(scope)
                .filter(|e| e.name == name && !e.range.is_empty())
        };
        let sites = |keep: &dyn Fn(VarEventKind) -> bool| -> Vec<Site> {
            events()
                .filter(|e| keep(e.kind))
                .map(|e| Site {
                    path: None,
                    range: e.range,
                })
                .collect()
        };
        let written = sites(&|k| matches!(k, VarEventKind::Write { .. }));
        if written.is_empty() {
            sites(&|k| k == VarEventKind::PossibleWrite)
        } else {
            written
        }
    }

    /// The places the first of `candidates` that something sets is set, and
    /// its name. Of the file itself, then of the other files it sees in
    /// path order; when none sets any, of the workspace's own files (a
    /// setup file the tool loads is connected by no `source`); else the
    /// first candidate and no place.
    fn places(&self, facts: &Facts<'_>, candidates: &[String]) -> (String, Vec<Site>) {
        let own: BTreeMap<String, Vec<TextRange>> = global_sites(self.model);
        let at = |path: Option<&PathBuf>, ranges: &[TextRange]| -> Vec<Site> {
            ranges
                .iter()
                .map(|&range| Site {
                    path: path.cloned(),
                    range,
                })
                .collect()
        };
        for name in candidates {
            let mut sites = own.get(name).map(|r| at(None, r)).unwrap_or_default();
            if let Some((workspace, id)) = facts.workspace {
                for (path, ranges) in workspace.global_sites_seen(id, name) {
                    sites.extend(at(Some(&path), &ranges));
                }
            }
            if !sites.is_empty() {
                return (name.clone(), sites);
            }
        }
        if let Some((workspace, id)) = facts.workspace {
            for name in candidates {
                let sites: Vec<Site> = workspace
                    .global_sites_own(id, name)
                    .into_iter()
                    .flat_map(|(path, ranges)| at(Some(&path), &ranges))
                    .collect();
                if !sites.is_empty() {
                    return (name.clone(), sites);
                }
            }
        }
        (candidates.first().cloned().unwrap_or_default(), Vec::new())
    }

    /// What owns the locals of scope `scope`.
    fn owner(&self, scope: ScopeId) -> Option<Owner> {
        let scope = self.model.scopes.get(scope)?;
        match &scope.kind {
            ScopeKind::Proc(id) => {
                let p = self.model.procs.get(*id)?;
                Some(Owner::Proc(p.qualified.clone().or_else(|| p.name.clone())?))
            }
            ScopeKind::Method { class, .. } => Some(Owner::Method {
                class: class.as_ref().map(|c| format!("::{c}")),
                method: self.method_name(&scope.body),
            }),
            ScopeKind::Lambda => Some(Owner::Lambda),
            _ => None,
        }
    }

    /// The name of the method, constructor or destructor whose body is
    /// `body`: `method NAME ARGS BODY`, `constructor ARGS BODY` or
    /// `destructor BODY`.
    pub(crate) fn method_name(&self, body: &SyntaxNode) -> Option<String> {
        let command = body.ancestors().find(|a| a.kind() == SyntaxKind::COMMAND)?;
        let c = self.model.commands.get(self.model.command_at(&command)?)?;
        let n = c.words.len();
        let literal = |back: usize| {
            c.shapes
                .get(n.checked_sub(back)?)
                .and_then(WordShape::value)
        };
        if literal(3) == Some("constructor") {
            Some("constructor".to_owned())
        } else if literal(2) == Some("destructor") {
            Some("destructor".to_owned())
        } else if literal(4) == Some("method") {
            literal(3).map(str::to_owned)
        } else {
            None
        }
    }

    pub(crate) fn in_command(
        &self,
        facts: &Facts,
        id: usize,
        word: usize,
        range: TextRange,
    ) -> Option<Named> {
        let c = &self.model.commands[id];
        let referent = if let Some(methods) = self.chain_word(facts, c, word) {
            methods
        } else if word == 0 {
            let shape = c.shapes.first()?;
            if shape.expanded {
                return None;
            }
            let name = shape.literal.as_deref()?;
            self.call(facts, &c.namespace, name, Some(id))?
        } else if let Some(methods) = self.method_word(facts, id, word, range) {
            methods
        } else if matches!(c.binding.as_ref()?.roles.get(word), Some(Role::Subcommand))
            && c.target == Target::Signature
        {
            self.command_signature(id)?
        } else if let Some(proc) = Navigation::proc_name(facts, self.model, id, word, range) {
            // The name word of a `proc` names that proc.
            Referent::Procs(vec![proc])
        } else if let Some(class) = self.class_word(facts, c, word) {
            class
        } else {
            Navigation::workspace_word(facts, range)?
        };
        Some(Named { range, referent })
    }

    /// The proc a `proc` command's name word `range` names.
    fn proc_name(
        facts: &Facts<'_>,
        model: &FileModel,
        id: usize,
        word: usize,
        range: TextRange,
    ) -> Option<ProcInfo> {
        if word != 1 || !model.procs.iter().any(|p| p.command == id) {
            return None;
        }
        let index = facts.own.iter().position(|p| p.range == range)?;
        Navigation::info(facts, ProcAt { file: None, index })
    }

    /// What the `source` path word or the `package require` name word
    /// `range` names, in a file of a workspace.
    fn workspace_word(facts: &Facts<'_>, range: TextRange) -> Option<Referent> {
        let (workspace, id) = facts.workspace?;
        let files = workspace.sourced_by(id, range);
        if !files.is_empty() {
            return Some(Referent::Source(files));
        }
        let (require, found) = workspace.required_by(id, range)?;
        let name = require.name.clone()?;
        match found {
            Found::Bundled | Found::Known => Some(Referent::Package {
                name,
                versions: Vec::new(),
                files: Vec::new(),
            }),
            Found::Files {
                files, versions, ..
            } if !(files.is_empty() && versions.is_empty()) => Some(Referent::Package {
                name,
                versions: versions.clone(),
                files: files.clone(),
            }),
            _ => None,
        }
    }

    /// What a call of `name` in `namespace` names: the procs it may run,
    /// else the bundled command's signature, else (when it binds none) the
    /// procs of the workspace's own files.
    pub(crate) fn call(
        &self,
        facts: &Facts<'_>,
        namespace: &str,
        name: &str,
        command: Option<usize>,
    ) -> Option<Referent> {
        let procs: Vec<ProcInfo> = facts
            .table()
            .definitions(namespace, name)
            .into_iter()
            .filter_map(|at| Navigation::info(facts, at))
            .collect();
        if !procs.is_empty() {
            return Some(Referent::Procs(procs));
        }
        // A name the registry knows binds a signature, also where the file
        // has a proc of another namespace with its tail, which the model
        // resolves conservatively: Tcl runs the global command.
        let dialect = command.map_or(Dialect::Tcl, |id| self.model.commands[id].dialect);
        if let Some(sig) = self.registry.lookup(dialect, name) {
            if let Some(id) = command
                && self.model.commands[id].binding.is_some()
                && self.model.commands[id].target == Target::Signature
            {
                return self.command_signature(id);
            }
            return Some(signature(&[sig]));
        }
        // `C new` and `C create o` of a class the file sees.
        let construction = command.is_some_and(|id| {
            matches!(
                self.model.commands[id].shapes.get(1),
                Some(s) if matches!(s.value(), Some("new" | "create"))
            )
        });
        if construction
            && let Some(key) = facts.classes().class(namespace, name)
            && let Some(info) = self.class_info(facts, &key, true)
        {
            return Some(Referent::Class(info));
        }
        // A procs file the tool loads is connected by no `source`.
        let (workspace, _) = facts.workspace?;
        let procs: Vec<ProcInfo> = workspace
            .own_procs_named(facts.table(), namespace, name)
            .into_iter()
            .filter_map(|at| Navigation::info(facts, at))
            .collect();
        if !procs.is_empty() {
            return Some(Referent::Procs(procs));
        }
        // A class file the tool loads, the same.
        let key = class_key(namespace, name)?;
        construction
            .then(|| self.class_info(facts, &key, false))
            .flatten()
            .map(Referent::Class)
    }

    /// The deepest signature of the call's command path that has a
    /// synopsis or a summary.
    fn command_signature(&self, id: usize) -> Option<Referent> {
        let c = &self.model.commands[id];
        c.binding.as_ref()?;
        let mut sig = self.registry.lookup(c.dialect, c.name.as_deref()?)?;
        let mut chain = vec![sig];
        for name in c.path.iter().skip(1) {
            let SigBody::Subcommands(subs) = &sig.body else {
                break;
            };
            let Some(next) = subs.iter().find(|s| s.name == *name) else {
                break;
            };
            sig = next;
            chain.push(sig);
        }
        while chain
            .last()
            .is_some_and(|s| s.synopsis.is_none() && s.summary.is_none())
        {
            chain.pop();
        }
        (!chain.is_empty()).then(|| signature(&chain))
    }

    /// The proc at `at`: in the file itself, or in another file of the
    /// workspace.
    pub(crate) fn info(facts: &Facts<'_>, at: ProcAt) -> Option<ProcInfo> {
        let (path, p) = match (at.file, facts.workspace) {
            (Some(file), Some((workspace, own))) if file != own || facts.current.is_none() => {
                let (path, p) = workspace.proc_at(at)?;
                ((file != own).then(|| path.to_path_buf()), p)
            }
            _ => (None, facts.own.get(at.index)?),
        };
        Some(ProcInfo {
            qualified: p.qualified.clone(),
            params: param_list(p.params.as_deref()),
            doc: p.doc.clone(),
            site: Site {
                path,
                range: p.range,
            },
        })
    }
}

/// A method definition as a class member.
pub(crate) fn member_of(m: &MethodDef) -> Member {
    Member {
        kind: if m.forward {
            MemberKind::Forward
        } else {
            MemberKind::Method
        },
        name: m.name.clone(),
        params: param_list(m.params.as_deref()),
    }
}

/// The referent of the signatures of a command and its subcommands, each
/// inside the one before.
fn signature(chain: &[&CommandSig]) -> Referent {
    let last = chain.last().copied();
    Referent::Signature {
        path: chain.iter().map(|s| s.name.clone()).collect(),
        synopsis: last.and_then(|s| s.synopsis.clone()),
        summary: last.and_then(|s| s.summary.clone()),
    }
}

/// A parameter list as Tcl lists it, `None` when plume can't read it.
pub(crate) fn param_list(params: Option<&[Param]>) -> Option<String> {
    let elements: Vec<String> = params?
        .iter()
        .map(|p| match &p.default {
            Some(default) => list_join(&[p.name.clone(), default.clone()]),
            None => p.name.clone(),
        })
        .collect();
    Some(list_join(&elements))
}

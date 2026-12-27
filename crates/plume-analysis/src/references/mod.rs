//! Where a name is used: the uses of a proc, a variable, a class or a
//! method across the workspace's own files, the calls a proc or method
//! makes and receives, and the edit that renames a name. They are paths and
//! text ranges, so they are tested without a server.

mod calls;
mod methods;
mod rename;
mod scan;

use calls::in_file;
use scan::FileScan;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use plume_syntax::{SyntaxKind, TextRange, TextSize};

use crate::FileModel;
use crate::model::VarEventKind;
use crate::names::tail;
use crate::navigate::{
    Facts, MemberKind, MethodTarget, Named, Navigation, Occurrence, Origin, ProcInfo, Referent,
    Site, Unreached, VariableKind,
};
use crate::workspace::SummaryCache;

/// What a use does with the name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UseKind {
    /// A proc's, method's or class's definition name word, a parameter, or
    /// a class `variable` word.
    Definition,
    /// Word 0 of a call, and `m` of `my m`, `$o m` and `obj m`.
    Call,
    /// A read of a variable.
    Read,
    /// A write of a variable.
    Write,
    /// Anything else: a link word, a class word, a `namespace export` word.
    Other,
}

/// What a call is made from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Caller {
    /// A proc.
    Proc(ProcInfo),
    /// A method, constructor or destructor.
    Method(MethodTarget),
    /// The top level of a file: the file at the path, `None` for the file
    /// searched from.
    File(Option<PathBuf>),
}

/// One use of a name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Use {
    /// The word or substitution that uses the name. The path is `None` for
    /// the file searched from.
    pub site: Site,
    /// The part of the word a rename replaces, in `site`'s file.
    pub name: TextRange,
    /// What the use does.
    pub kind: UseKind,
    /// What a `Call` is made from.
    pub caller: Option<Caller>,
}

/// The uses of the name at a position.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Uses {
    /// The word at the position.
    pub range: TextRange,
    /// What the word names.
    pub referent: Referent,
    /// Its uses, in path order, then source order. The path of the file
    /// searched from sorts as its own path would.
    pub uses: Vec<Use>,
    /// The places plume can't tell whether they name it.
    pub unproven: Vec<Site>,
}

/// A proc or method that a body calls, and where.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Callee {
    /// One proc or method definition.
    pub referent: Referent,
    /// The call words, in source order.
    pub calls: Vec<TextRange>,
}

/// One place a rename changes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edit {
    /// The file; `None` for the file renamed from.
    pub path: Option<PathBuf>,
    /// The name's range in that file.
    pub range: TextRange,
}

/// Why a name isn't renamed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// The word names something plume doesn't rename.
    NotRenamed,
    /// The new name isn't a valid name for it.
    InvalidName,
    /// A definition, or a place a global is set, is outside the
    /// workspace's own files.
    Outside(Vec<Site>),
    /// Nothing in the workspace sets the global.
    NotSet,
    /// These places may name it, and plume can't tell.
    Unproven(Vec<Site>),
    /// The body at this definition uses variables by names plume can't see.
    Dynamic(Site),
    /// The new name is used already, at the place; `None` for a bundled
    /// command.
    Taken(Option<Site>),
}

/// A place in a file of the search, by absolute path.
type Place = (Option<PathBuf>, u32, u32);

/// What a word refers to, in a way that is the same in every file.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Ident {
    /// The definitions the word may run: two words are the same name when
    /// their definitions meet.
    Defs(BTreeSet<Place>),
    /// A name that has no definition to be told by.
    Key(String),
}

/// What kind of name a search is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Family {
    Proc,
    Method,
    Class,
    Global,
    Local,
    ClassVariable,
}

/// The name a search is for.
struct Wanted {
    ident: Ident,
    /// The last `::` part of the name: what the text scan looks for.
    tail: String,
    family: Family,
}

/// One word of a file that names something, and what.
struct Found {
    /// The word or substitution.
    word: TextRange,
    /// The part of it that is the name, when plume can place it.
    name: Option<TextRange>,
    kind: UseKind,
    ident: Ident,
    caller: Option<Caller>,
    /// The qualified names of the procs a word of a proc names.
    names: Vec<String>,
    /// The variable scope a word of a variable is in.
    scope: Option<usize>,
    /// The namespace a call written without `::` looks its proc up in.
    lookup: Option<String>,
}

impl Wanted {
    /// Whether the name is a variable's: a `$` reads it.
    fn is_variable(&self) -> bool {
        matches!(
            self.family,
            Family::Global | Family::Local | Family::ClassVariable
        )
    }
}

/// What a search found: the word asked about, what it names, every file's
/// scan and the definitions its closure holds.
struct Search {
    named: Named,
    origin: Origin,
    wanted: Wanted,
    defs: BTreeSet<Place>,
    scans: Vec<(Option<PathBuf>, FileScan)>,
}

/// A proc or method a body calls.
enum Called {
    Proc(ProcInfo),
    Method(MethodTarget),
}

/// The place of `site`, in the file at `path` when the site has none.
fn place(path: Option<&Path>, site: &Site) -> Place {
    (
        site.path.clone().or_else(|| path.map(Path::to_path_buf)),
        u32::from(site.range.start()),
        u32::from(site.range.end()),
    )
}

/// What a referent is, for the search; `None` for what has no uses to find:
/// a signature, a `source` path, a package.
fn ident_of(
    model: &FileModel,
    referent: &Referent,
    origin: &Origin,
    path: Option<&Path>,
) -> Option<(Ident, Family)> {
    let defs = |sites: &mut dyn Iterator<Item = &Site>| -> BTreeSet<Place> {
        sites.map(|s| place(path, s)).collect()
    };
    match referent {
        Referent::Procs(procs) => Some((
            Ident::Defs(defs(&mut procs.iter().map(|p| &p.site))),
            Family::Proc,
        )),
        // A constructor has no name to search for.
        Referent::Methods(methods)
            if methods
                .iter()
                .any(|m| m.member.kind == MemberKind::Constructor) =>
        {
            None
        }
        Referent::Methods(methods) => Some((
            Ident::Defs(defs(&mut methods.iter().map(|m| &m.site))),
            Family::Method,
        )),
        Referent::Class(class) if class.sites.is_empty() => {
            Some((Ident::Key(format!("k:{}", class.name)), Family::Class))
        }
        Referent::Class(class) => Some((Ident::Defs(defs(&mut class.sites.iter())), Family::Class)),
        Referent::Variable(v) => {
            let Origin::Variable(occurrence) = origin else {
                return None;
            };
            let whose = path.map_or_else(String::new, |p| p.display().to_string());
            Some(match &v.kind {
                VariableKind::Global => (Ident::Key(format!("g:{}", v.name)), Family::Global),
                VariableKind::Linked {
                    by,
                    target: Some(target),
                    ..
                } if by == "global" || by == "variable" => {
                    (Ident::Key(format!("g:{target}")), Family::Global)
                }
                VariableKind::Class { class } => (
                    Ident::Key(format!("c:{class}:{}", v.name)),
                    Family::ClassVariable,
                ),
                _ => {
                    // By where its body is, which every model of the text
                    // agrees on; a scope's number is one model's own.
                    let body = model.scopes.get(occurrence.scope)?.body.text_range();
                    (
                        Ident::Key(format!("l:{whose}:{body:?}:{}", v.name)),
                        Family::Local,
                    )
                }
            })
        }
        Referent::Signature { .. } | Referent::Source(_) | Referent::Package { .. } => None,
    }
}

/// What a word is the tail of: the tail of the name the search looks for.
fn wanted(
    model: &FileModel,
    referent: &Referent,
    origin: &Origin,
    path: Option<&Path>,
) -> Option<Wanted> {
    let (ident, family) = ident_of(model, referent, origin, path)?;
    let tail = match referent {
        Referent::Procs(procs) => tail(&procs.first()?.qualified),
        Referent::Methods(methods) => &methods.first()?.member.name,
        Referent::Class(class) => tail(&class.name),
        Referent::Variable(v) => match &v.kind {
            VariableKind::Linked {
                target: Some(target),
                ..
            } if family == Family::Global => tail(target),
            _ => tail(&v.name),
        },
        _ => return None,
    };
    Some(Wanted {
        ident,
        tail: tail.to_owned(),
        family,
    })
}

impl Navigation<'_> {
    /// Whether the text at `offset` is in a comment.
    fn in_comment(&self, offset: TextSize) -> bool {
        let comment = |root: &plume_syntax::SyntaxNode, local: TextSize| {
            root.text_range().contains_inclusive(local)
                && root
                    .token_at_offset(local)
                    .right_biased()
                    .is_some_and(|t| t.kind() == SyntaxKind::COMMENT)
        };
        self.model
            .scopes
            .first()
            .is_some_and(|scope| comment(&scope.body, offset))
            || self.model.possible_scripts.iter().any(|script| {
                offset
                    .checked_sub(script.offset)
                    .is_some_and(|local| comment(&script.node, local))
            })
    }

    /// What kind of use the word named by `origin` is.
    fn use_kind(&self, named: &Named, origin: &Origin) -> UseKind {
        match (&named.referent, origin) {
            (Referent::Variable(_), Origin::Variable(occurrence)) => self.variable_kind(occurrence),
            (Referent::Procs(_), Origin::Word { command, word }) => {
                if *word == 1 && self.model.procs.iter().any(|p| p.command == *command) {
                    UseKind::Definition
                } else if *word == 0 {
                    UseKind::Call
                } else {
                    UseKind::Other
                }
            }
            (Referent::Methods(_), _) => {
                let defined = self
                    .model
                    .classes
                    .iter()
                    .any(|c| c.methods.iter().any(|m| m.word == named.range));
                if defined {
                    UseKind::Definition
                } else {
                    UseKind::Call
                }
            }
            (Referent::Class(_), Origin::Word { word, .. }) => {
                if self
                    .model
                    .classes
                    .iter()
                    .any(|c| c.created_at.contains(&named.range))
                {
                    UseKind::Definition
                } else if *word == 0 {
                    UseKind::Call
                } else {
                    UseKind::Other
                }
            }
            (_, Origin::Script { .. }) => UseKind::Call,
            _ => UseKind::Other,
        }
    }

    /// What a variable word does with its variable.
    fn variable_kind(&self, occurrence: &Occurrence) -> UseKind {
        if occurrence.class.is_some() {
            return UseKind::Definition;
        }
        let event = self
            .model
            .scope_events(occurrence.scope)
            .find(|e| e.name == occurrence.name && e.range.contains_range(occurrence.range));
        match event.map(|e| e.kind) {
            Some(VarEventKind::Param) => UseKind::Definition,
            Some(VarEventKind::Write { .. } | VarEventKind::Unset) => UseKind::Write,
            Some(VarEventKind::Read | VarEventKind::Exists | VarEventKind::Mention) => {
                UseKind::Read
            }
            Some(VarEventKind::Link | VarEventKind::PossibleWrite) | None => UseKind::Other,
        }
    }

    /// What the word at `offset` is, and the name a search for it looks for.
    fn target(&self, facts: &Facts<'_>, offset: TextSize) -> Option<(Named, Origin, Wanted)> {
        let (named, origin) = self.named_origin(facts, offset)?;
        let wanted = wanted(self.model, &named.referent, &origin, self.path)?;
        Some((named, origin, wanted))
    }

    /// Runs `f` with what the word at `offset` is, and the navigation that
    /// searches for it. A word in text that never runs is read by the second
    /// model; the search is this model's, which alone says what stands in
    /// the way of a rename, unless the word is a local of a proc that only
    /// the second model has.
    fn with_target<R>(
        &self,
        offset: TextSize,
        f: impl FnOnce(&Navigation<'_>, &Facts<'_>, (Named, Origin, Wanted)) -> R,
    ) -> Option<R> {
        if !self.model.never_runs(TextRange::empty(offset)) {
            let facts = self.facts();
            let target = self.target(&facts, offset)?;
            return Some(f(self, &facts, target));
        }
        let unreached = Unreached::of(self);
        let second = unreached.navigation(self);
        let second_facts = second.facts();
        let (named, mut origin, wanted) = second.target(&second_facts, offset)?;
        if wanted.family == Family::Local
            && let Origin::Variable(occurrence) = &mut origin
        {
            let body = second.model.scopes.get(occurrence.scope)?.body.text_range();
            let here = self
                .model
                .scopes
                .iter()
                .position(|s| s.body.text_range() == body);
            let Some(here) = here else {
                return Some(f(&second, &second_facts, (named, origin, wanted)));
            };
            occurrence.scope = here;
        }
        let facts = self.facts();
        Some(f(self, &facts, (named, origin, wanted)))
    }

    /// The whole search for a name.
    fn search(
        &self,
        facts: &Facts<'_>,
        target: (Named, Origin, Wanted),
        texts: Option<&SummaryCache>,
    ) -> Option<Search> {
        let (named, origin, wanted) = target;
        let text = self.model.scopes.first()?.body.text().to_string();
        let mut scans: Vec<(Option<PathBuf>, FileScan)> = vec![(
            self.path.map(Path::to_path_buf),
            self.scan(facts, &text, &wanted, self.path),
        )];
        // A local is one name of one file.
        let others = texts
            .zip(self.workspace)
            .filter(|_| wanted.family != Family::Local);
        if let Some((texts, workspace)) = others {
            for other in workspace.own_paths() {
                if Some(other.as_path()) == self.path {
                    continue;
                }
                if let Some(scan) = self.scan_other(texts, &other, &wanted) {
                    scans.push((Some(other), scan));
                }
            }
        }
        scans.sort_by(|a, b| a.0.cmp(&b.0));
        // The definitions a call may run that another call may run too.
        let mut defs = match &wanted.ident {
            Ident::Defs(sites) => sites.clone(),
            Ident::Key(_) => BTreeSet::new(),
        };
        loop {
            let before = defs.len();
            for f in scans.iter().flat_map(|(_, scan)| &scan.found) {
                if let Ident::Defs(sites) = &f.ident
                    && !sites.is_disjoint(&defs)
                {
                    defs.extend(sites.iter().cloned());
                }
            }
            if defs.len() == before {
                break;
            }
        }
        Some(Search {
            named,
            origin,
            wanted,
            defs,
            scans,
        })
    }

    /// The uses of a search and the places that can't be proven.
    fn collect(&self, facts: &Facts<'_>, search: &Search) -> (Vec<Use>, Vec<Site>) {
        let Search {
            named,
            origin,
            wanted,
            defs,
            scans,
        } = search;
        let ours = |ident: &Ident| match (ident, &wanted.ident) {
            (Ident::Defs(sites), Ident::Defs(_)) => !sites.is_disjoint(defs),
            (a, b) => a == b,
        };
        let mut unproven: Vec<Site> = Vec::new();
        let mut uses: Vec<Use> = Vec::new();
        for (file, scan) in scans {
            // The file searched from has no path in what it answers.
            let path = file.clone().filter(|p| Some(p.as_path()) != self.path);
            let site = |range: TextRange| Site {
                path: path.clone(),
                range,
            };
            let mut found: Vec<&Found> = scan.found.iter().filter(|f| ours(&f.ident)).collect();
            found.sort_by_key(|f| f.word.start());
            for f in found {
                match f.name {
                    Some(name) => uses.push(Use {
                        site: site(f.word),
                        name,
                        kind: f.kind,
                        caller: f.caller.as_ref().map(|c| in_file(c, path.as_deref())),
                    }),
                    None => unproven.push(site(f.word)),
                }
            }
            if matches!(
                wanted.family,
                Family::Proc | Family::Global | Family::Method
            ) {
                unproven.extend(scan.unresolved.iter().map(|&range| site(range)));
            }
        }
        if wanted.family == Family::Local
            && let (Origin::Variable(occurrence), Referent::Variable(v)) = (origin, &named.referent)
        {
            // In a callback `$name` may be a global of the same name.
            let callbacks = self.callbacks();
            uses.retain(|u| {
                let later = callbacks.iter().any(|c| c.contains_range(u.name));
                if later {
                    unproven.push(u.site.clone());
                }
                !later
            });
            unproven.extend(
                self.guessed(facts, occurrence.scope, &v.name)
                    .into_iter()
                    .map(|range| Site { path: None, range }),
            );
        }
        unproven.dedup();
        (uses, unproven)
    }

    /// The name a word was written as: what `name_range` looks for.
    fn written(&self, origin: &Origin) -> Option<String> {
        match origin {
            Origin::Variable(o) => Some(o.name.clone()),
            Origin::Word { command, word } => self
                .model
                .commands
                .get(*command)
                .and_then(|c| c.shapes.get(*word))
                .and_then(|s| s.literal.clone()),
            Origin::Script { name, .. } => Some(name.clone()),
        }
    }
}

impl Navigation<'_> {
    /// The uses of the name at `offset`: of a proc, variable, class or
    /// method. With `texts`, in every own file of the workspace the cache
    /// holds; without, in this document only. `None` for a word that names
    /// nothing, or a bundled command, a `source` path or a package.
    #[must_use]
    pub fn uses_at(&self, offset: TextSize, texts: Option<&SummaryCache>) -> Option<Uses> {
        self.with_target(offset, |navigation, facts, target| {
            let search = navigation.search(facts, target, texts)?;
            let (uses, unproven) = navigation.collect(facts, &search);
            Some(Uses {
                range: search.named.range,
                referent: search.named.referent,
                uses,
                unproven,
            })
        })?
    }
}

//! The proc and class tables, and the view of a class.

#[cfg(doc)]
use super::FileContext;
use super::calls::may_name;
#[cfg(doc)]
use super::tables::Definition;
use super::tables::{Tables, Walk};
use super::{ClassView, Ctor, MethodInfo, canonical};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use plume_syntax::TextRange;

use crate::model::{
    ClassDef, Constructor, NameRef, ObjectDef, ObjectMethods, Param, same_optional_params,
};
use crate::names::{qualify, tail};
use crate::summary::{FileSummary, ProcSummary};
use crate::workspace::graph::{FileId, Graph};

/// Where a proc is defined (see [`Definition::at`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ProcAt {
    /// The defining file of the graph; `None` for the file's own model.
    pub(crate) file: Option<FileId>,
    /// An index into that file's procs.
    pub(crate) index: usize,
}

/// The procs a command name may run, for navigation: the tables of
/// [`FileContext::resolve_command`] without its abstentions.
#[derive(Debug, Clone, Default)]
pub(crate) struct ProcTable {
    /// Those of one file, over those of the other files it sees; shared,
    /// so that laying one over another copies nothing.
    tables: Arc<Tables>,
}

impl ProcTable {
    /// The procs of a file outside a workspace: its own, by the walk
    /// without paths or imports.
    pub(crate) fn of_procs(procs: &[ProcSummary]) -> ProcTable {
        let mut tables = Tables::default();
        for (index, p) in procs.iter().enumerate() {
            tables.add_proc(p, ProcAt { file: None, index }, None);
        }
        ProcTable {
            tables: Arc::new(tables),
        }
    }

    /// The procs of the files `set`.
    pub(super) fn of_files(graph: &Graph, set: &[FileId]) -> ProcTable {
        let mut tables = Tables::default();
        for &at in set {
            tables.add_procs(&graph.files[at].summary, Some(at), None);
        }
        ProcTable {
            tables: Arc::new(tables),
        }
    }

    /// The procs of file `id`, whose summary is `own`, and those of
    /// `others`, the files it sees.
    pub(crate) fn over(id: FileId, own: &FileSummary, others: &ProcTable) -> ProcTable {
        let mut tables = Tables::default();
        tables.add_procs(own, Some(id), None);
        tables.below = Some(Arc::clone(&others.tables));
        ProcTable {
            tables: Arc::new(tables),
        }
    }

    /// The definitions a call of `name` in `namespace` may run, among the
    /// procs of the table, in the order Tcl looks them up. The first
    /// candidate with any definitions gives all of them, also where
    /// `resolve_command` abstains. In a namespace plume can't name, a
    /// relative name gives every proc with its tail, `::name` first.
    pub(crate) fn definitions(&self, namespace: &str, name: &str) -> Vec<ProcAt> {
        let t = &self.tables;
        if namespace.is_empty() && !name.starts_with("::") {
            let global = canonical(&qualify("::", name));
            let at = |qualified: &str| t.definitions_of(qualified).into_iter().map(|d| d.at);
            let mut out: Vec<ProcAt> = at(&global).collect();
            for qualified in t.names_with(|n| &n.procs, tail(name)) {
                if *qualified != global {
                    out.extend(at(qualified));
                }
            }
            return out;
        }
        for qualified in self.candidates(namespace, name) {
            let (found, _) = t.lookup(&qualified, &mut Walk::default());
            if !found.is_empty() {
                return found.into_iter().map(|d| d.at).collect();
            }
        }
        Vec::new()
    }

    /// The qualified names a call of `name` in `namespace` tries, in
    /// order; for a relative name in an unknown namespace, `::name`.
    pub(crate) fn candidates(&self, namespace: &str, name: &str) -> Vec<String> {
        let namespace = if namespace.is_empty() {
            "::"
        } else {
            namespace
        };
        self.tables
            .candidates(namespace, name, &|_| false)
            .map(|(candidates, _)| candidates)
            .unwrap_or_default()
    }
}

/// Where a class definition is: the defining file and the index of the
/// [`ClassDef`] in its summary, or, for the table of a file outside a
/// workspace, `file: None` and the index into the file's model.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ClassAt {
    /// The defining file of the graph; `None` for the file's own model.
    pub(crate) file: Option<FileId>,
    /// An index into that file's classes.
    pub(crate) index: usize,
}

/// The classes a name may be, for navigation: the tables of the method
/// checks without their abstentions (`complete`, `objdefine`, `rename`,
/// retyping, code that reaches its caller).
#[derive(Debug, Clone, Default)]
pub(crate) struct ClassTable {
    /// Those of one file, over `below`'s.
    tables: Arc<Tables>,
    /// Each class's definitions, by key, in the order of
    /// `tables.classes`.
    at: BTreeMap<String, Vec<ClassAt>>,
    /// Where each `oo::objdefine` record is, by the tail of its object; the
    /// index is one of [`FileSummary::object_methods`].
    objects_at: BTreeMap<String, Vec<ClassAt>>,
    /// The classes of the other files the file sees.
    below: Option<Arc<ClassTable>>,
}

impl ClassTable {
    /// The classes of a file outside a workspace.
    pub(crate) fn of_classes(
        classes: &[ClassDef],
        objects: &[ObjectDef],
        objdefined: &[String],
        dynamic_objdefine: bool,
    ) -> ClassTable {
        let mut table = ClassTable::default();
        let tables = Arc::make_mut(&mut table.tables);
        tables
            .objdefined
            .extend(objdefined.iter().map(|o| tail(o).to_owned()));
        tables.unknowable.objects = dynamic_objdefine;
        for (index, class) in classes.iter().enumerate() {
            table.add(class, ClassAt { file: None, index });
        }
        Arc::make_mut(&mut table.tables)
            .objects
            .extend(objects.iter().cloned());
        table.finish();
        table
    }

    /// The classes of the files `set`, in path order.
    pub(crate) fn of_files(graph: &Graph, set: &[FileId]) -> ClassTable {
        let mut files = set.to_vec();
        files.sort_by(|&a, &b| graph.files[a].path.cmp(&graph.files[b].path));
        let mut table = ClassTable::default();
        for at in files {
            table.add_summary(at, &graph.files[at].summary);
        }
        table.finish();
        table
    }

    /// The classes of file `id`, whose summary is `own`, first, then those
    /// of `others`, the files it sees.
    pub(crate) fn over(id: FileId, own: &FileSummary, others: Arc<ClassTable>) -> ClassTable {
        let mut table = ClassTable::default();
        table.add_summary(id, own);
        table.finish();
        Arc::make_mut(&mut table.tables).below = Some(Arc::clone(&others.tables));
        table.below = Some(others);
        table
    }

    /// Adds the `oo::objdefine` records of a file.
    pub(crate) fn add_object_methods(&mut self, file: Option<FileId>, records: &[ObjectMethods]) {
        for (index, record) in records.iter().enumerate() {
            self.objects_at
                .entry(tail(&record.object).to_owned())
                .or_default()
                .push(ClassAt { file, index });
        }
    }

    /// Where the records of the objects with the tail of `object` are;
    /// `None` where an `oo::objdefine` may be of any object.
    pub(crate) fn object_records(&self, object: &str) -> Option<Vec<ClassAt>> {
        if self.tables.layers().any(|layer| layer.unknowable.objects) {
            return None;
        }
        let name = tail(object);
        let below = self.below.as_ref().and_then(|b| b.objects_at.get(name));
        Some(
            self.objects_at
                .get(name)
                .into_iter()
                .chain(below)
                .flatten()
                .copied()
                .collect(),
        )
    }

    fn add_summary(&mut self, id: FileId, s: &FileSummary) {
        self.add_object_methods(Some(id), &s.object_methods);
        for (index, class) in s.classes.iter().enumerate() {
            let at = ClassAt {
                file: Some(id),
                index,
            };
            self.add(class, at);
        }
        let tables = Arc::make_mut(&mut self.tables);
        tables.objects.extend(s.objects.iter().cloned());
        tables
            .objdefined
            .extend(s.objdefined.iter().map(|o| tail(o).to_owned()));
        tables.unknowable.objects |= s.dynamic_objdefine;
    }

    /// Whether an `oo::objdefine` may give the object `object` a method of
    /// its own, which replaces its class's: one that names it, or one whose
    /// object is computed. With no `object` (a receiver typed by its
    /// variable), whether one names something other than a visible class
    /// or an object a visible `create` makes.
    pub(crate) fn objdefined(&self, object: Option<&str>) -> bool {
        let t = &self.tables;
        t.layers().any(|layer| layer.unknowable.objects)
            || match object {
                Some(object) => t.layers().any(|l| l.objdefined.contains(tail(object))),
                None => t
                    .layers()
                    .flat_map(|l| &l.objdefined)
                    .any(|o| !t.has_name(|n| &n.classes, o) || t.has_name(|n| &n.objects, o)),
            }
    }

    fn add(&mut self, class: &ClassDef, at: ClassAt) {
        Arc::make_mut(&mut self.tables)
            .classes
            .entry(class.name.clone())
            .or_default()
            .push(class.clone());
        self.at.entry(class.name.clone()).or_default().push(at);
    }

    fn finish(&mut self) {
        let t = Arc::make_mut(&mut self.tables);
        for key in t.classes.keys() {
            t.names
                .classes
                .entry(tail(key).to_owned())
                .or_default()
                .insert(format!("::{key}"));
        }
        for object in &t.objects {
            t.names
                .objects
                .entry(tail(&object.name).to_owned())
                .or_default()
                .insert(format!("::{}", object.name));
        }
    }

    /// The key of the visible class `name`, written in `namespace`, names.
    pub(crate) fn class(&self, namespace: &str, name: &str) -> Option<String> {
        let t = &self.tables;
        t.find(namespace, name, |n| &n.classes, &|_| false)
    }

    /// The definitions of class `key`, in table order.
    pub(crate) fn definitions(&self, key: &str) -> impl Iterator<Item = ClassAt> {
        let below = self.below.as_ref().and_then(|b| b.at.get(key));
        self.at.get(key).into_iter().chain(below).flatten().copied()
    }

    /// Class `key` and the classes of its hierarchy, in the order a method
    /// call looks them up.
    pub(crate) fn order(&self, key: &str) -> Vec<String> {
        self.tables.order(key).into_iter().flatten().collect()
    }

    /// Whether some superclass or mixin of the hierarchy of class `key`
    /// names no class of the table.
    pub(crate) fn unresolved(&self, key: &str) -> bool {
        self.tables.order(key).contains(&None)
    }

    /// Class `key` as the files of the table define it.
    pub(crate) fn view(&self, key: &str) -> ClassView {
        self.tables.view(key)
    }

    /// The visible classes whose hierarchy has class `key`, sorted.
    pub(crate) fn subclasses(&self, key: &str) -> Vec<String> {
        self.tables
            .subclass_map()
            .get(key)
            .cloned()
            .unwrap_or_default()
    }

    /// The classes of every visible `create` of the object `object` (a key
    /// as [`ObjectDef::name`]), each once, in table order.
    pub(crate) fn object_classes(&self, object: &str) -> Vec<String> {
        let mut classes: Vec<String> = Vec::new();
        let objects = self.tables.layers().flat_map(|l| &l.objects);
        for o in objects.filter(|o| o.name == object) {
            if let Some(class) = self.class(&o.class.namespace, &o.class.name)
                && !classes.contains(&class)
            {
                classes.push(class);
            }
        }
        classes
    }

    /// Whether a definition of class `key` declares the variable `name`.
    pub(crate) fn declares(&self, key: &str, name: &str) -> bool {
        self.tables
            .defs(key)
            .any(|d| d.variables.iter().any(|v| v == name))
    }
}

impl Tables {
    pub(super) fn find_class(&self, namespace: &str, name: &str) -> Option<String> {
        let other = |q: &str| self.other_name(|n| &n.classes, q);
        self.find(namespace, name, |n| &n.classes, &other)
    }

    /// The class a superclass or mixin reference names; `Err` when it names
    /// no visible class (except `oo::object`, the root).
    fn class_ref(&self, r: &NameRef) -> Result<Option<String>, ()> {
        if matches!(r.name.as_str(), "oo::object" | "::oo::object") {
            return Ok(None);
        }
        self.find_class(&r.namespace, &r.name).map(Some).ok_or(())
    }

    /// The method resolution order of class `key` as tclsh 8.6.14's `info
    /// class call` lists it: the mixins of every class of the hierarchy
    /// (each with its superclasses), then the class and its superclasses
    /// depth-first. `None` marks a reference to no visible class.
    pub(super) fn order(&self, key: &str) -> Vec<Option<String>> {
        let mut seen = HashSet::new();
        let mut classes = Vec::new();
        self.supers(key, &mut seen, &mut classes);
        let mut mixins: Vec<Option<String>> = Vec::new();
        let mut at = 0;
        // Mixins of mixins count too.
        while at < classes.len() + mixins.len() {
            let class = if at < classes.len() {
                classes[at].clone()
            } else {
                mixins[at - classes.len()].clone()
            };
            at += 1;
            let Some(class) = class else { continue };
            for r in self.defs(&class).flat_map(|d| &d.mixins) {
                match self.class_ref(r) {
                    Ok(Some(mixin)) => self.supers(&mixin, &mut seen, &mut mixins),
                    Ok(None) => {}
                    Err(()) => mixins.push(None),
                }
            }
        }
        mixins.extend(classes);
        mixins
    }

    /// Class `key` and its superclasses depth-first, skipping those in
    /// `seen`.
    fn supers(&self, key: &str, seen: &mut HashSet<String>, out: &mut Vec<Option<String>>) {
        if !seen.insert(key.to_owned()) {
            return;
        }
        out.push(Some(key.to_owned()));
        let refs: Vec<&NameRef> = self.defs(key).flat_map(|d| &d.superclasses).collect();
        for r in refs {
            match self.class_ref(r) {
                Ok(Some(class)) => self.supers(&class, seen, out),
                Ok(None) => {}
                Err(()) => out.push(None),
            }
        }
    }

    pub(super) fn defs(&self, key: &str) -> impl Iterator<Item = &ClassDef> {
        self.layers()
            .flat_map(move |layer| layer.classes.get(key).into_iter().flatten())
    }

    /// Whether every visible definition of class `key` is readable and some
    /// visible file creates it.
    fn whole(&self, key: &str) -> bool {
        self.defs(key).any(|d| d.created)
            && self
                .defs(key)
                .all(|d| !d.dynamic.methods && !d.dynamic.supers)
    }

    /// Whether an object of class `key` can be called with the method `name`,
    /// one that is exported unless a class unexports it, from outside
    /// (tclsh 8.6.17). The class nearest to the object that names the method
    /// decides, but each mixin and each of several superclasses is asked on
    /// its own, and one that shows the method is enough. `seen` holds the
    /// classes asked before.
    fn shows(&self, key: &str, name: &str, seen: &mut HashSet<String>) -> bool {
        if !seen.insert(key.to_owned()) {
            return false;
        }
        let mut any = |refs: &[&NameRef]| {
            refs.iter().any(|r| match self.class_ref(r) {
                Ok(Some(class)) => self.shows(&class, name, seen),
                // `oo::object` has `destroy`, and shows it.
                Ok(None) => name == "destroy",
                Err(()) => false,
            })
        };
        let mixins: Vec<&NameRef> = self.defs(key).flat_map(|d| &d.mixins).collect();
        if any(&mixins) {
            return true;
        }
        let mut hidden = false;
        for d in self.defs(key) {
            if d.unexports.iter().any(|e| e == name) {
                hidden = true;
            } else if d.methods.iter().any(|m| m.name == name) {
                // Another file's `unexport` may run before this definition.
                return true;
            }
        }
        if hidden {
            return false;
        }
        let supers: Vec<&NameRef> = self.defs(key).flat_map(|d| &d.superclasses).collect();
        if supers.is_empty() {
            // Its superclass is `oo::object`.
            return name == "destroy";
        }
        any(&supers)
    }

    /// The methods of the class `key`, whose hierarchy is `classes` in the
    /// order a call looks them up, and the ones every object has.
    fn methods_of(&self, key: &str, classes: &[&str]) -> BTreeMap<String, MethodInfo> {
        // tclsh 8.6 reads an `export` word as a name, not as a pattern.
        let exported_by = |name: &str| {
            classes
                .iter()
                .any(|&c| self.defs(c).any(|d| d.exports.iter().any(|e| e == name)))
        };
        let unexported_by = |name: &str| {
            classes
                .iter()
                .any(|&c| self.defs(c).any(|d| d.unexports.iter().any(|e| e == name)))
                && !self.shows(key, name, &mut HashSet::new())
        };
        let exported = |name: &str| {
            exported_by(name)
                || (name.starts_with(|c: char| c.is_ascii_lowercase()) && !unexported_by(name))
        };
        let mut methods = BTreeMap::new();
        for &class in classes {
            let mut own: BTreeMap<&str, MethodInfo> = BTreeMap::new();
            for method in self.defs(class).flat_map(|d| &d.methods) {
                match own.get_mut(method.name.as_str()) {
                    Some(info) => {
                        info.agreed &=
                            same_optional_params(info.params.as_deref(), method.params.as_deref());
                    }
                    None => {
                        own.insert(
                            &method.name,
                            MethodInfo {
                                params: method.params.clone(),
                                exported: exported(&method.name),
                                agreed: true,
                            },
                        );
                    }
                }
            }
            for (name, info) in own {
                methods.entry(name.to_owned()).or_insert(info);
            }
        }
        for (name, params) in object_methods() {
            methods.entry(name.to_owned()).or_insert(MethodInfo {
                params,
                exported: if name == "destroy" {
                    !unexported_by(name)
                } else {
                    exported_by(name)
                },
                agreed: true,
            });
        }
        methods
    }

    fn view(&self, key: &str) -> ClassView {
        let order = self.order(key);
        let classes: Vec<&str> = order.iter().flatten().map(String::as_str).collect();
        let complete = !self.unknowable.objects
            && !self.unknowable.methods
            && order
                .iter()
                .all(|c| c.as_deref().is_some_and(|c| self.whole(c)));
        let methods = self.methods_of(key, &classes);
        let mut constructor = if complete { Ctor::Any } else { Ctor::Unknown };
        for class in &order {
            let Some(class) = class.as_deref().filter(|c| self.whole(c)) else {
                constructor = Ctor::Unknown;
                break;
            };
            let given = || {
                self.defs(class)
                    .map(|d| &d.constructor)
                    .filter(|c| **c != Constructor::Absent)
            };
            // An empty body deletes the constructor: the walk passes it.
            if let Some(first) = given().find(|c| c.exists()) {
                // Definitions that disagree, or that may delete it: which
                // one runs depends on load order.
                let agreed = given().all(|c| first.agrees(c));
                constructor = Ctor::Params(if agreed {
                    first.params().map(<[Param]>::to_vec)
                } else {
                    None
                });
                break;
            }
        }
        let readable = !self.unknowable.methods
            && self.defs(key).any(|d| d.created)
            && self.defs(key).all(|d| !d.dynamic.variables)
            && !self.unresolved_variables.iter().any(|u| may_name(u, key));
        let variables = readable.then(|| {
            let mut variables: Vec<String> = Vec::new();
            for v in self.defs(key).flat_map(|d| &d.variables) {
                if !variables.contains(v) {
                    variables.push(v.clone());
                }
            }
            variables
        });
        let subclasses = self.subclass_map().get(key).cloned().unwrap_or_default();
        let unknown_handler = classes.iter().any(|&c| {
            self.defs(c)
                .any(|d| d.methods.iter().any(|m| m.name == "unknown"))
        });
        let reaches_callers = self.reaching_methods.contains_key("")
            || classes
                .iter()
                .any(|&c| self.reaching_methods.contains_key(c));
        ClassView {
            name: key.to_owned(),
            complete,
            methods,
            constructor,
            variables,
            subclasses,
            unknown_handler,
            reaches_callers,
        }
    }

    /// [`Tables::view`], built once per [`Tables`].
    pub(super) fn cached_view(&self, key: &str) -> ClassView {
        if let Some(view) = self
            .cache
            .views
            .lock()
            .ok()
            .and_then(|views| views.get(key).cloned())
        {
            return view;
        }
        let view = self.view(key);
        if let Ok(mut views) = self.cache.views.lock() {
            views.insert(key.to_owned(), view.clone());
        }
        view
    }

    /// Each visible class's subclasses (the other classes whose hierarchy
    /// contains it), sorted, by key; computed once.
    pub(super) fn subclass_map(&self) -> &HashMap<String, Vec<String>> {
        self.cache.subclasses.get_or_init(|| {
            let mut map: HashMap<String, Vec<String>> = HashMap::new();
            // Keys in order, so each list is sorted.
            let keys: BTreeSet<&String> = self.layers().flat_map(|l| l.classes.keys()).collect();
            for other in keys {
                for class in self.order(other).into_iter().flatten() {
                    let subclasses = map.entry(class).or_default();
                    if subclasses.last() != Some(other) {
                        subclasses.push(other.clone());
                    }
                }
            }
            for (class, subclasses) in &mut map {
                subclasses.retain(|s| s != class);
            }
            map
        })
    }
}

/// The methods every object has from `oo::object` (tclsh 8.6.14's `info
/// class methods oo::object -private`), with the params whose usage Tcl
/// reports; `eval` and `unknown` need one argument or more, which params
/// can't say.
fn object_methods() -> Vec<(&'static str, Option<Vec<Param>>)> {
    let params = |names: &[&str]| {
        Some(
            names
                .iter()
                .map(|n| Param {
                    name: (*n).to_owned(),
                    default: None,
                    range: TextRange::default(),
                })
                .collect(),
        )
    };
    vec![
        ("destroy", params(&[])),
        ("<cloned>", params(&["originObject"])),
        ("eval", None),
        ("unknown", None),
        ("variable", params(&["args"])),
        ("varname", params(&["varName"])),
    ]
}

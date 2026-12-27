//! The tables of names that a [`FileContext`] answers from.

#[cfg(doc)]
use super::FileContext;
use super::calls::may_define_unread;
use super::classes::ProcAt;
use super::loads::{Callers, LoadCache};
use super::{ClassView, Resolved, canonical};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock};

use crate::model::{
    ClassDef, NameRef, ObjectDef, Param, Reach, TailCall, UnresolvedClass, same_optional_params,
};
use crate::names::{namespace_of, qualify, string_match, tail};
use crate::summary::{FileSummary, MethodBodies, NamedCall, ProcSummary, Redefined};
use crate::workspace::graph::{FileId, Graph};

/// One visible definition of a proc.
#[derive(Debug, Clone)]
pub(super) struct Definition {
    params: Option<Vec<Param>>,
    /// The defining file's packages.
    packages: BTreeSet<String>,
    /// Where the definition is: the defining file and the index of its
    /// [`ProcSummary`](crate::summary::ProcSummary), or, for the tables of a
    /// file outside a workspace, `file: None` and the index of its
    /// [`ProcDef`](crate::model::ProcDef).
    pub(super) at: ProcAt,
}

/// The visible names, which depend on the set of visible files and not on
/// which of them is checked.
#[derive(Debug, Clone, Default)]
pub(super) struct Tables {
    /// Each proc's definitions, by qualified name.
    pub(super) procs: HashMap<String, Vec<Definition>>,
    /// The commands made by other means than `proc`, and procs of unknown
    /// namespaces, by tail.
    pub(super) created: BTreeSet<String>,
    /// Qualified class and object names (with `::`), and every name by
    /// tail.
    pub(super) names: Names,
    /// Each namespace's `namespace export` patterns, without namespace.
    exports: HashMap<String, Vec<String>>,
    /// Each namespace's qualified `namespace import` patterns.
    imports: HashMap<String, Vec<String>>,
    /// Each namespace's distinct literal `namespace path` lists.
    paths: HashMap<String, Vec<Vec<String>>>,
    dynamic_paths: BTreeSet<String>,
    dynamic_exports: BTreeSet<String>,
    dynamic_imports: BTreeSet<String>,
    /// Each class's definitions, by key.
    pub(super) classes: BTreeMap<String, Vec<ClassDef>>,
    pub(super) objects: Vec<ObjectDef>,
    /// The tails of the objects `oo::objdefine` names.
    pub(super) objdefined: BTreeSet<String>,
    /// The visible definitions that may declare variables for a class
    /// plume can't name.
    pub(super) unresolved_variables: Vec<UnresolvedClass>,
    pub(super) renames: BTreeSet<String>,
    pub(super) aliases: BTreeSet<String>,
    pub(super) reconfigured: BTreeSet<String>,
    /// [`FileContext::linked_from_callers`].
    pub(super) linked_from_callers: BTreeSet<String>,
    /// [`FileContext::may_be_set_in_callers`].
    pub(super) words_for_callers: BTreeSet<String>,
    /// The tails of the commands that visible files call and that no visible
    /// file has a proc for, with the file, `None` for several.
    pub(super) unknown_calls: HashMap<String, Option<FileId>>,
    /// What [`FileContext::may_be_unseen_proc`] and
    /// [`FileContext::may_be_renamed`] answer for.
    pub(super) redefined: Redefined,
    pub(super) unknowable: Unknowable,
    /// The classes with a method that reaches into its caller's frame, and
    /// how many frames up; `""` for one plume can't name.
    pub(super) reaching_methods: BTreeMap<String, u8>,
    /// Those with a constructor that does.
    pub(super) reaching_constructors: BTreeMap<String, u8>,
    /// [`FileContext::set_by_methods`].
    pub(super) set_in_callers: BTreeSet<String>,
    /// How the visible procs reach into their callers' frames, by tail,
    /// merged over every definition, and in a context closed
    /// over their calls.
    pub(super) reach: HashMap<String, Reach>,
    /// Some visible proc reaches two or more frames up, so a call of any
    /// proc or method of another file may reach its caller's caller.
    far_reach: bool,
    pub(super) cache: ClassCache,
    /// The tables of other files that these lie over, for navigation:
    /// what a name is looked up by is asked of every layer.
    pub(super) below: Option<Arc<Tables>>,
}

/// What code plume can't read may change, so that the tables don't tell.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Unknowable {
    /// Some visible file has code plume can't read that may define methods.
    pub(super) methods: bool,
    /// Some visible `oo::objdefine` names a computed object, so any object
    /// may have methods of its own.
    pub(super) objects: bool,
}

/// The class views of one [`Tables`], each built once.
#[derive(Debug, Default)]
pub(super) struct ClassCache {
    pub(super) views: Mutex<HashMap<String, ClassView>>,
    /// Each class's subclasses, sorted, by key.
    pub(super) subclasses: OnceLock<HashMap<String, Vec<String>>>,
    /// [`Tables::reaching_names`].
    reaching_names: OnceLock<Option<HashSet<String>>>,
}

/// A clone starts with an empty cache: it holds nothing but what the
/// tables give.
impl Clone for ClassCache {
    fn clone(&self) -> ClassCache {
        ClassCache::default()
    }
}

/// How many commands one [`Tables::lookup`] may visit before it gives up
/// and abstains: imports are followed along every path, which a contrived
/// import graph can make exponential.
const LOOKUP_STEPS: usize = 10_000;

/// The state of one [`Tables::lookup`]: the commands on the current import
/// path, and how many it visited.
#[derive(Default)]
pub(super) struct Walk {
    path: HashSet<String>,
    steps: usize,
}

/// Qualified names (with a leading `::`) by tail.
#[derive(Debug, Clone, Default)]
pub(super) struct Names {
    pub(super) procs: HashMap<String, BTreeSet<String>>,
    pub(super) classes: HashMap<String, BTreeSet<String>>,
    pub(super) objects: HashMap<String, BTreeSet<String>>,
}

/// Which of the [`Names`] is asked.
type OfNames = fn(&Names) -> &HashMap<String, BTreeSet<String>>;

impl Tables {
    /// These tables, then those below them.
    pub(super) fn layers(&self) -> impl Iterator<Item = &Tables> {
        std::iter::successors(Some(self), |t| t.below.as_deref())
    }

    /// The qualified names with the tail `name`, one layer after another.
    pub(super) fn names_with<'a>(
        &'a self,
        of: OfNames,
        name: &'a str,
    ) -> impl Iterator<Item = &'a String> {
        self.layers()
            .flat_map(move |t| of(&t.names).get(name).into_iter().flatten())
    }

    pub(super) fn has_name(&self, of: OfNames, name: &str) -> bool {
        self.layers().any(|t| of(&t.names).contains_key(name))
    }

    /// Whether there is a name with the tail of `qualified` other than it.
    pub(super) fn other_name(&self, of: OfNames, qualified: &str) -> bool {
        self.names_with(of, tail(qualified)).any(|q| q != qualified)
    }

    /// The definitions of the proc `qualified`, in the order of their
    /// files.
    pub(super) fn definitions_of(&self, qualified: &str) -> Vec<&Definition> {
        let mut out: Vec<&Definition> = self
            .layers()
            .flat_map(|t| t.procs.get(qualified).into_iter().flatten())
            .collect();
        if self.below.is_some() {
            out.sort_by_key(|d| d.at.file);
        }
        out
    }

    /// [`FileContext::object_class`].
    pub(super) fn object_class(&self, namespace: &str, name: &str) -> Option<String> {
        let t = self;
        let other = |q: &str| t.other_name(|n| &n.objects, q);
        let key = t.find(namespace, name, |n| &n.objects, &other)?;
        let tail = tail(&key);
        if t.objdefined.contains(tail) || t.renames.contains(tail) {
            return None;
        }
        let mut class: Option<String> = None;
        for object in t.objects.iter().filter(|o| o.name == key) {
            let this = t.find_class(&object.class.namespace, &object.class.name)?;
            if class.as_ref().is_some_and(|c| *c != this) {
                return None;
            }
            class = Some(this);
        }
        class
    }
}

/// The verdict of a name's visible definitions: they agree, or not. `own`
/// is the file checked, `None` outside a workspace.
pub(super) fn verdict(definitions: &[&Definition], own: Option<FileId>) -> Resolved {
    let Some((first, rest)) = definitions.split_first() else {
        return Resolved::Nothing;
    };
    if !rest
        .iter()
        .all(|d| same_optional_params(first.params.as_deref(), d.params.as_deref()))
    {
        return Resolved::Ambiguous;
    }
    let mut packages = first.packages.clone();
    for d in rest {
        packages.retain(|p| d.packages.contains(p));
    }
    Resolved::Proc {
        params: first.params.clone(),
        packages: packages.into_iter().collect(),
        in_file: definitions.iter().any(|d| d.at.file == own),
    }
}

impl Tables {
    pub(super) fn new(
        graph: &Graph,
        packages: &[BTreeSet<String>],
        cache: &LoadCache,
        visible: &[FileId],
    ) -> Tables {
        let mut t = Tables::default();
        let summaries: Vec<&FileSummary> =
            visible.iter().map(|&at| &graph.files[at].summary).collect();
        let auto_path_unknown = visible
            .iter()
            .any(|&at| graph.files[at].summary.dynamic_auto_path);
        for &at in visible {
            let s = &graph.files[at].summary;
            t.add_procs(s, Some(at), packages.get(at));
            t.add_classes(s);
            t.unresolved_variables
                .extend(s.unresolved_variables.iter().cloned());
            t.renames.extend(s.renames.iter().cloned());
            t.aliases.extend(s.aliases.iter().cloned());
            t.reconfigured.extend(s.reconfigured.iter().cloned());
            for name in &s.linked_from_callers {
                if !t.linked_from_callers.contains(name) {
                    t.linked_from_callers.insert(name.clone());
                }
            }
            for word in &s.words_for_callers {
                if !t.words_for_callers.contains(word) {
                    t.words_for_callers.insert(word.clone());
                }
            }
            t.unknowable.methods |= may_define_unread(graph, at, auto_path_unknown);
        }
        if t.unknowable.methods {
            t.redefined.clone_from(cache.redefined(graph));
        } else {
            let files = summaries.iter().map(|s| &s.redefines);
            t.redefined = Redefined::by(&files.collect::<Vec<_>>());
        }
        t.add_names();
        for (s, &at) in summaries.iter().zip(visible) {
            t.add_unknown_calls(s, at);
        }
        t.close_reach(&summaries, visible, || cache.callers(graph), true);
        t
    }

    /// Adds the calls of the summary `s` of file `at` to
    /// [`Tables::unknown_calls`], once every proc is known.
    fn add_unknown_calls(&mut self, s: &FileSummary, at: FileId) {
        let of_procs = s.procs.iter().flat_map(|p| &p.calls);
        for call in s.top_calls.iter().chain(of_procs) {
            let name = tail(&call.name);
            if call.bundled || self.names.procs.contains_key(name) {
                continue;
            }
            match self.unknown_calls.get_mut(name) {
                Some(file) if *file == Some(at) => {}
                Some(file) => *file = None,
                None => {
                    self.unknown_calls.insert(name.to_owned(), Some(at));
                }
            }
        }
    }

    /// Adds the classes and objects of the summary `s` of a visible file.
    pub(super) fn add_classes(&mut self, s: &FileSummary) {
        for class in &s.classes {
            self.classes
                .entry(class.name.clone())
                .or_default()
                .push(class.clone());
        }
        self.objects.extend(s.objects.iter().cloned());
        self.objdefined
            .extend(s.objdefined.iter().map(|o| tail(o).to_owned()));
        self.unknowable.objects |= s.dynamic_objdefine;
        for (class, &levels) in &s.reaching_methods {
            raise(&mut self.reaching_methods, class, levels);
        }
        for (class, &levels) in &s.reaching_constructors {
            raise(&mut self.reaching_constructors, class, levels);
        }
        for name in &s.set_in_callers {
            if !self.set_in_callers.contains(name) {
                self.set_in_callers.insert(name.clone());
            }
        }
    }

    /// Fills the class and object names of [`Tables::names`].
    pub(super) fn add_names(&mut self) {
        for key in self.classes.keys() {
            self.names
                .classes
                .entry(tail(key).to_owned())
                .or_default()
                .insert(format!("::{key}"));
        }
        for object in &self.objects {
            self.names
                .objects
                .entry(tail(&object.name).to_owned())
                .or_default()
                .insert(format!("::{}", object.name));
        }
    }

    /// Adds what the summary `s` of a visible file tells about procs: its
    /// procs, how they reach their callers, and the exports, imports and
    /// paths of its namespaces.
    pub(super) fn add_procs(
        &mut self,
        s: &FileSummary,
        file: Option<FileId>,
        packages: Option<&BTreeSet<String>>,
    ) {
        for (index, p) in s.procs.iter().enumerate() {
            self.add_proc(p, ProcAt { file, index }, packages);
        }
        self.created.extend(s.created.iter().cloned());
        for (ns, pattern) in &s.exports {
            self.exports
                .entry(ns.clone())
                .or_default()
                .push(tail(pattern).to_owned());
        }
        for (ns, pattern) in &s.imports {
            self.imports
                .entry(ns.clone())
                .or_default()
                .push(pattern.clone());
        }
        for (ns, path) in &s.paths {
            let paths = self.paths.entry(ns.clone()).or_default();
            if !paths.contains(path) {
                paths.push(path.clone());
            }
        }
        self.dynamic_paths.extend(s.dynamic_paths.iter().cloned());
        self.dynamic_exports
            .extend(s.dynamic_exports.iter().cloned());
        self.dynamic_imports
            .extend(s.dynamic_imports.iter().cloned());
    }

    pub(super) fn add_proc(
        &mut self,
        p: &ProcSummary,
        at: ProcAt,
        packages: Option<&BTreeSet<String>>,
    ) {
        let qualified = canonical(&p.qualified);
        let reach = self.reach.entry(tail(&qualified).to_owned()).or_default();
        reach.merge(p.reach);
        self.far_reach |= p.reach.levels >= 2;
        self.names
            .procs
            .entry(tail(&qualified).to_owned())
            .or_default()
            .insert(qualified.clone());
        self.procs.entry(qualified).or_default().push(Definition {
            params: p.params.clone(),
            packages: packages.cloned().unwrap_or_default(),
            at,
        });
    }

    /// Closes the reach over the calls of the procs of the `visible` files
    /// (sorted), whose summaries are `summaries`, by tail: what a callee
    /// passes on through a call ([`Reach::through_call`]) or a `tailcall`
    /// ([`Reach::through_tail_call`]), and what the methods a body may call
    /// do; and over those of the methods, which pass on what the procs and
    /// methods they call do. `callers` is asked only when some proc has a
    /// reach a call passes on. In a workspace a `tailcall` of a name nothing
    /// visible has may run anything.
    pub(super) fn close_reach<'a>(
        &mut self,
        summaries: &[&FileSummary],
        visible: &[FileId],
        callers: impl Fn() -> &'a Callers,
        in_workspace: bool,
    ) {
        self.close_procs(summaries, visible, &callers, in_workspace);
        // Each round raises some class, and none beyond the furthest reach.
        while self.raise_methods(summaries) {
            self.close_procs(summaries, visible, &callers, in_workspace);
        }
    }

    /// Raises the reach of the methods by that of the procs and methods they
    /// call; whether that changed any.
    fn raise_methods(&mut self, summaries: &[&FileSummary]) -> bool {
        // A call passes on one frame less than its callee reaches, and a
        // `tailcall` of one frame is in the summary.
        let far = self.most_method_levels() >= 2 || self.reach.values().any(|r| r.levels >= 2);
        if !far {
            return false;
        }
        let mut changed = false;
        for bodies in summaries.iter().flat_map(|s| &s.method_bodies) {
            let levels = self.levels_of_bodies(bodies);
            if levels == 0 {
                continue;
            }
            changed |= raise(&mut self.reaching_methods, &bodies.class, levels);
            if bodies.constructor {
                changed |= raise(&mut self.reaching_constructors, &bodies.class, levels);
            }
        }
        changed
    }

    /// How many frames above their callers' the calls of `bodies` reach.
    fn levels_of_bodies(&self, bodies: &MethodBodies) -> u8 {
        // What a call of the literal `name` reaches from the frame it is in.
        let named = |namespace: &str, name: &str| {
            let proc = self.reach.get(tail(name)).map_or(0, |r| r.levels);
            proc.max(self.object_levels(namespace, name).unwrap_or(0))
        };
        let calls = bodies.calls.iter().map(|call| {
            let levels = named(&call.namespace, &call.name);
            let other =
                levels >= 2 && call.bundled && !self.may_be_proc(&call.namespace, &call.name);
            if other { 0 } else { levels }
        });
        let receivers = bodies.receivers.iter().map(|class| {
            self.find_class(&class.namespace, &class.name)
                .map_or(self.most_method_levels(), |key| self.class_levels(&key))
        });
        let untyped = bodies.untyped.then(|| self.most_method_levels());
        // Only a constructor's own calls are apart from its class's.
        let own = (bodies.own && bodies.constructor).then(|| self.class_levels(&bodies.class));
        let called = calls.chain(receivers).chain(untyped).chain(own).max();
        let called = Reach::up(called.unwrap_or(0)).through_call(false).levels;
        let tails = bodies.tail_calls.iter();
        tails
            .map(|call| named(&call.namespace, &call.name))
            .fold(called, u8::max)
    }

    /// [`Tables::close_reach`] for the procs, with the methods' as it is.
    fn close_procs<'a>(
        &mut self,
        summaries: &[&FileSummary],
        visible: &[FileId],
        callers: &impl Fn() -> &'a Callers,
        in_workspace: bool,
    ) {
        // The tail calls, by the tail of the name called.
        let mut tails: HashMap<&str, Vec<(String, bool)>> = HashMap::new();
        let mut raised: Vec<(String, u8)> = Vec::new();
        for (caller, call) in summaries.iter().flat_map(|s| &s.tail_calls) {
            raised.push((caller.clone(), self.tail_call_levels(call, in_workspace)));
            tails
                .entry(tail(&call.name))
                .or_default()
                .push((caller.clone(), call.passes_params));
        }
        if self.most_method_levels() >= 2 {
            self.reach_of_methods(summaries, visible, callers(), &mut raised);
        }
        for (caller, levels) in raised {
            if let Some(reach) = self.reach.get_mut(&caller) {
                reach.merge(Reach::up(levels));
            }
        }
        let mut work: Vec<String> = self
            .reach
            .iter()
            .filter(|(name, reach)| {
                reach.levels >= 2
                    || reach.by_script
                    || (**reach != Reach::default() && tails.contains_key(name.as_str()))
            })
            .map(|(name, _)| name.clone())
            .collect();
        while let Some(callee) = work.pop() {
            let Some(&reach) = self.reach.get(&callee) else {
                continue;
            };
            let mut raise = |t: &mut Tables, caller: &str, up: Reach| {
                if let Some(old) = t.reach.get_mut(caller)
                    && old.merge(up)
                {
                    work.push(caller.to_owned());
                }
            };
            for (caller, passes_params) in tails.get(callee.as_str()).into_iter().flatten() {
                raise(self, caller, reach.through_tail_call(*passes_params));
            }
            if reach.levels < 2 && !reach.by_script {
                continue;
            }
            for call in callers().get(&callee).into_iter().flatten() {
                let up = reach.through_call(call.computes_argument);
                if up == Reach::default() || visible.binary_search(&call.file).is_err() {
                    continue;
                }
                if let Some(called) = &call.bundled
                    && !self.may_be_proc(&called.0, &called.1)
                {
                    continue;
                }
                raise(self, &call.name, up);
            }
        }
    }

    /// The frames a proc reaches by a `tailcall` of something other than a
    /// visible proc: what the methods of the class or object it names do,
    /// or one for a command plume knows nothing of.
    fn tail_call_levels(&self, call: &TailCall, in_workspace: bool) -> u8 {
        if let Some(levels) = self.object_levels(&call.namespace, &call.name) {
            return levels;
        }
        u8::from(in_workspace && !self.names.procs.contains_key(tail(&call.name)))
    }

    /// Adds to `raised` the procs that reach their callers through a method
    /// they may call, one that reaches two frames or more, and how far:
    /// those of a named object or class, or of a typed receiver, or for any
    /// other receiver those of every visible class.
    fn reach_of_methods(
        &self,
        summaries: &[&FileSummary],
        visible: &[FileId],
        callers: &Callers,
        raised: &mut Vec<(String, u8)>,
    ) {
        let most = self.most_method_levels();
        let mut raise = |proc: &str, levels: u8| {
            let up = Reach::up(levels).through_call(false).levels;
            if up > 0 {
                raised.push((proc.to_owned(), up));
            }
        };
        let mut of_receivers: HashMap<&NameRef, u8> = HashMap::new();
        for calls in summaries.iter().flat_map(|s| &s.method_calls) {
            let mut levels = if calls.untyped { most } else { 0 };
            for class in &calls.receivers {
                let of_class = of_receivers.entry(class).or_insert_with(|| {
                    self.find_class(&class.namespace, &class.name)
                        .map_or(most, |key| self.class_levels(&key))
                });
                levels = levels.max(*of_class);
            }
            raise(&calls.proc, levels);
        }
        let named = self.names.classes.keys().chain(self.names.objects.keys());
        let named: HashSet<&String> = named.collect();
        // The same name in the same namespace is the same object.
        let mut of_names: HashMap<(&str, &str), u8> = HashMap::new();
        for call in named.into_iter().filter_map(|n| callers.get(n)).flatten() {
            let Ok(at) = visible.binary_search(&call.file) else {
                continue;
            };
            let Some(called) = summaries[at]
                .procs
                .get(call.proc)
                .and_then(|p| p.calls.iter().nth(call.call))
            else {
                continue;
            };
            let levels = of_names
                .entry((&called.namespace, &called.name))
                .or_insert_with(|| {
                    self.object_levels(&called.namespace, &called.name)
                        .unwrap_or(0)
                });
            raise(&call.name, *levels);
        }
    }

    /// The most frames up any visible method reaches.
    fn most_method_levels(&self) -> u8 {
        self.reaching_methods.values().copied().max().unwrap_or(0)
    }

    /// The most frames up a method of the hierarchy of class `key`, or of a
    /// class plume can't name, reaches.
    fn class_levels(&self, key: &str) -> u8 {
        let of = |class: &str| self.reaching_methods.get(class).copied().unwrap_or(0);
        let hierarchy = self.order(key);
        let most = hierarchy.iter().flatten().map(|class| of(class)).max();
        most.unwrap_or(0).max(of(""))
    }

    /// [`Tables::class_levels`] of the visible class or object `called`
    /// names; the most of any class when plume can't tell which it is, or it
    /// has methods of its own. `None` when nothing visible has the name.
    fn object_levels(&self, namespace: &str, called: &str) -> Option<u8> {
        let name = tail(called);
        if !self.names.classes.contains_key(name) && !self.names.objects.contains_key(name) {
            return None;
        }
        let most = self.most_method_levels();
        if most == 0 || self.objdefined.contains(name) {
            return Some(most);
        }
        let class = self
            .find_class(namespace, called)
            .or_else(|| self.object_class(namespace, called));
        Some(class.map_or(most, |key| self.class_levels(&key)))
    }

    /// [`FileContext::may_be_proc`].
    pub(super) fn may_be_proc(&self, namespace: &str, name: &str) -> bool {
        let made = tail(name);
        if self.created.contains(made) || self.renames.contains(made) || self.aliases.contains(made)
        {
            return true;
        }
        let other = |q: &str| Names::other(&self.names.procs, q);
        let Some((candidates, dynamic_path)) = self.candidates(namespace, name, &other) else {
            return true;
        };
        candidates.iter().enumerate().any(|(i, qualified)| {
            let (definitions, maybe) = self.lookup(qualified, &mut Walk::default());
            maybe || !definitions.is_empty() || (i == 0 && dynamic_path && other(qualified))
        })
    }

    /// Whether `namespace`'s entry in `set` may be computed: it is there,
    /// or a namespace plume can't name has one.
    fn dynamic(&self, set: fn(&Tables) -> &BTreeSet<String>, namespace: &str) -> bool {
        self.layers()
            .any(|t| set(t).contains(namespace) || set(t).contains(""))
    }

    /// The qualified names a call of `name` in `namespace` tries, in order,
    /// and whether `namespace`'s path is unknown; `None` when the call is
    /// in an unknown namespace and `other` finds a name with its tail other
    /// than the global one.
    pub(super) fn candidates(
        &self,
        namespace: &str,
        name: &str,
        other: &dyn Fn(&str) -> bool,
    ) -> Option<(Vec<String>, bool)> {
        if name.starts_with("::") {
            return Some((vec![canonical(name)], false));
        }
        if namespace.is_empty() {
            let global = canonical(&qualify("::", name));
            return (!other(&global)).then(|| (vec![global], false));
        }
        let mut candidates = vec![canonical(&qualify(namespace, name))];
        let mut paths: Vec<&Vec<String>> = Vec::new();
        for path in self
            .layers()
            .flat_map(|t| t.paths.get(namespace).into_iter().flatten())
        {
            if !paths.contains(&path) {
                paths.push(path);
            }
        }
        if let [path] = paths[..] {
            candidates.extend(path.iter().map(|p| canonical(&qualify(p, name))));
        }
        candidates.push(canonical(&qualify("::", name)));
        let mut seen = HashSet::new();
        candidates.retain(|c| seen.insert(c.clone()));
        let dynamic = paths.len() > 1 || self.dynamic(|t| &t.dynamic_paths, namespace);
        Some((candidates, dynamic))
    }

    /// The definitions of the command `qualified`: its procs, and the
    /// commands a literal import brings into its namespace with its tail;
    /// and whether a computed import or export may bring another.
    pub(super) fn lookup<'a>(
        &'a self,
        qualified: &str,
        walk: &mut Walk,
    ) -> (Vec<&'a Definition>, bool) {
        // No visible proc has the name: nothing can bring one. An import
        // cycle ends on the path it repeats on; a walk too long to follow
        // may bring anything.
        if !self.has_name(|n| &n.procs, tail(qualified)) || walk.path.contains(qualified) {
            return (Vec::new(), false);
        }
        if walk.steps >= LOOKUP_STEPS {
            return (Vec::new(), true);
        }
        walk.steps += 1;
        walk.path.insert(qualified.to_owned());
        let namespace = namespace_of(qualified);
        let name = tail(qualified);
        let mut definitions = self.definitions_of(qualified);
        let mut maybe = self.dynamic(|t| &t.dynamic_imports, &namespace)
            && self.other_name(|n| &n.procs, qualified);
        for pattern in self
            .layers()
            .flat_map(|t| t.imports.get(&namespace).into_iter().flatten())
        {
            if !string_match(tail(pattern), name) {
                continue;
            }
            let from = namespace_of(pattern);
            let origin = canonical(&qualify(&from, name));
            let (found, origin_maybe) = self.lookup(&origin, walk);
            if found.is_empty() && !origin_maybe {
                continue;
            }
            let exported = self
                .layers()
                .flat_map(|t| t.exports.get(&from).into_iter().flatten())
                .any(|p| string_match(p, name));
            if exported {
                definitions.extend(found);
                maybe |= origin_maybe;
            } else if self.dynamic(|t| &t.dynamic_exports, &from) {
                maybe = true;
            }
        }
        walk.path.remove(qualified);
        (definitions, maybe)
    }

    /// The name in `names` (qualified, by tail) that `name` in `namespace`
    /// resolves to, without its leading `::`; `None` when there is none or
    /// plume can't tell which (a computed path or import, or an import
    /// that may bring another one).
    pub(super) fn find(
        &self,
        namespace: &str,
        name: &str,
        names: OfNames,
        other: &dyn Fn(&str) -> bool,
    ) -> Option<String> {
        let (candidates, dynamic_path) = self.candidates(namespace, name, other)?;
        let exists = |q: &str| self.names_with(names, tail(q)).any(|held| held == q);
        for (i, qualified) in candidates.iter().enumerate() {
            if exists(qualified) {
                return Some(qualified.trim_start_matches("::").to_owned());
            }
            // A command the namespace imports may be the one.
            let ns = namespace_of(qualified);
            let imported = self.dynamic(|t| &t.dynamic_imports, &ns)
                || self
                    .layers()
                    .flat_map(|t| t.imports.get(&ns).into_iter().flatten())
                    .any(|p| string_match(tail(p), tail(qualified)));
            if (imported || (i == 0 && dynamic_path)) && other(qualified) {
                return None;
            }
        }
        None
    }

    /// Whether `call`, outside proc bodies, may link names or run code in
    /// the frame it runs in through a proc or method of a visible file: a
    /// visible proc with its tail reaches one frame up by names or scripts the
    /// call doesn't show, or by its arguments when the call computes one, or
    /// some visible proc reaches two frames up (any proc may call it); or it
    /// names a visible class or object, some visible method reaches into its
    /// caller, and plume can't tell that none of the class's hierarchy does (an
    /// object or class with methods of its own, an object whose class it can't
    /// name).
    pub(super) fn reaching_call(&self, call: &NamedCall) -> bool {
        if call.bundled && !self.may_be_proc(&call.namespace, &call.name) {
            return false;
        }
        if let Some(reach) = self.reach.get(tail(&call.name))
            && (reach.reaches(call.computes_argument) || self.far_reach)
        {
            return true;
        }
        self.reaching_object(&call.namespace, &call.name)
    }

    /// [`Tables::reaching_call`] for the name of a visible class or object;
    /// `false` for any other.
    pub(super) fn reaching_object(&self, namespace: &str, called: &str) -> bool {
        let name = tail(called);
        let names = &self.names;
        if !names.classes.contains_key(name) && !names.objects.contains_key(name) {
            return false;
        }
        if self.far_reach {
            return true;
        }
        self.object_levels(namespace, called)
            .is_none_or(|levels| levels > 0)
    }

    /// The methods of the classes whose hierarchy has a method that reaches
    /// its caller, any of which may call it; `None` when plume can't list
    /// them. Computed once per context.
    pub(super) fn reaching_names(&self) -> Option<&HashSet<String>> {
        let names = self.cache.reaching_names.get_or_init(|| {
            let mut classes: HashSet<String> = HashSet::new();
            for class in self.reaching_methods.keys() {
                if class.is_empty() {
                    return None;
                }
                let subclasses = self.subclass_map().get(class).into_iter().flatten();
                for class in subclasses.chain([class]) {
                    classes.extend(self.order(class).into_iter().flatten());
                }
            }
            let defs = || classes.iter().flat_map(|c| self.defs(c));
            (!defs().any(|d| d.dynamic.methods)).then(|| {
                defs()
                    .flat_map(|d| d.methods.iter().map(|m| m.name.clone()))
                    .collect()
            })
        });
        names.as_ref()
    }
}

/// Raises the levels of `class` in `reaching` to `levels`; whether that
/// changed them.
fn raise(reaching: &mut BTreeMap<String, u8>, class: &str, levels: u8) -> bool {
    if let Some(most) = reaching.get_mut(class) {
        let raised = levels > *most;
        *most = levels.max(*most);
        return raised;
    }
    reaching.insert(class.to_owned(), levels);
    true
}

impl Names {
    /// Whether `names` has a name with the tail of `qualified` other than
    /// it.
    pub(super) fn other(names: &HashMap<String, BTreeSet<String>>, qualified: &str) -> bool {
        names
            .get(tail(qualified))
            .is_some_and(|set| set.iter().any(|q| q != qualified))
    }
}

//! What files load and require, shared by every context.

#[cfg(doc)]
use super::FileContext;
use super::classes::{ClassTable, ProcTable};
use super::seen::{Seen, SetCache};
use super::{Loads, canonical};
#[cfg(doc)]
use crate::summary::NamedCall;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::num::NonZeroUsize;
use std::sync::{Arc, OnceLock};

use plume_syntax::{TextRange, TextSize};

use crate::names::tail;
use crate::summary::{FileSummary, Redefined};
use crate::workspace::graph::{EdgeKind, FileId, Graph};
use crate::workspace::packages::Found;

/// The names of the load-time, non-probe requires of file `at`, those
/// that start before `before` when it is given.
pub(super) fn load_requires(graph: &Graph, at: FileId, before: Option<TextRange>) -> Vec<String> {
    graph.files[at]
        .summary
        .requires
        .iter()
        .filter(|r| r.load_time && !r.probe)
        .filter(|r| before.is_none_or(|before| r.range.start() < before.start()))
        .filter_map(|r| r.name.clone())
        .collect()
}

/// The edges of a [`Graph`] and what the files they reach may load,
/// computed once per file for every context of a workspace.
#[derive(Debug, Clone, Default)]
pub(crate) struct LoadCache {
    /// [`LoadCache::reached`], by file.
    reached: Vec<OnceLock<Loads>>,
    /// Each file's [`LoadCache::events`], each with what the events before
    /// it may load.
    prefixes: Vec<OnceLock<Vec<(TextSize, Loads)>>>,
    /// [`LoadCache::callers`].
    callers: OnceLock<Callers>,
    /// [`LoadCache::redefined`].
    redefined: OnceLock<Arc<Redefined>>,
    /// The tables of the visible sets asked for last.
    pub(super) seen: SetCache<Seen>,
    /// The procs of the sets of files navigation asked for last, and the
    /// classes: building them for each request took longer than the
    /// request.
    pub(super) procs: SetCache<ProcTable>,
    pub(super) classes: SetCache<ClassTable>,
}

/// How many sets of files navigation keeps the tables of: the documents a
/// user goes between, in trees of their own.
const NAVIGATION_SETS: NonZeroUsize = NonZeroUsize::MIN.saturating_add(3);

/// The calls proc bodies make, by the tail of the name called.
pub(super) type Callers = HashMap<String, Vec<Caller>>;

/// Adds the calls the proc bodies of file `file` make.
pub(super) fn index_calls(callers: &mut Callers, file: FileId, summary: &FileSummary) {
    for (proc, p) in summary.procs.iter().enumerate() {
        let qualified = canonical(&p.qualified);
        for (at, call) in p.calls.iter().enumerate() {
            callers
                .entry(tail(&call.name).to_owned())
                .or_default()
                .push(Caller {
                    file,
                    name: tail(&qualified).to_owned(),
                    proc,
                    call: at,
                    computes_argument: call.computes_argument,
                    bundled: call
                        .bundled
                        .then(|| Box::new((call.namespace.clone(), call.name.clone()))),
                });
        }
    }
}

/// A call of a [`Callers`] entry.
#[derive(Debug, Clone)]
pub(super) struct Caller {
    /// The file that defines the proc.
    pub(super) file: FileId,
    /// The tail of the proc's name.
    pub(super) name: String,
    /// The index of the proc in that file's summary.
    pub(super) proc: usize,
    /// The index of the call in the proc's calls.
    pub(super) call: usize,
    /// The call computes an argument.
    pub(super) computes_argument: bool,
    /// For the name of a bundled command ([`NamedCall::bundled`]), the
    /// call's namespace and that name.
    pub(super) bundled: Option<Box<(String, String)>>,
}

impl LoadCache {
    /// A cache for contexts that `threads` threads make.
    pub(crate) fn new(graph: &Graph, threads: NonZeroUsize) -> LoadCache {
        LoadCache {
            seen: SetCache::new(threads),
            procs: SetCache::new(NAVIGATION_SETS),
            classes: SetCache::new(NAVIGATION_SETS),
            reached: (0..graph.files.len()).map(|_| OnceLock::new()).collect(),
            prefixes: (0..graph.files.len()).map(|_| OnceLock::new()).collect(),
            callers: OnceLock::new(),
            redefined: OnceLock::new(),
        }
    }

    /// The bundled commands that some file redefines
    /// ([`FileSummary::redefines`]).
    pub(super) fn redefined(&self, graph: &Graph) -> &Arc<Redefined> {
        self.redefined.get_or_init(|| {
            let files = graph.files.iter().map(|file| &file.summary.redefines);
            Arc::new(Redefined::by(&files.collect::<Vec<_>>()))
        })
    }

    /// A cache for the one file of `alone`, which stands alone in the
    /// workspace of `graph`: what some file of that redefines counts for it.
    pub(super) fn of_one(&self, graph: &Graph, alone: &Graph) -> LoadCache {
        LoadCache {
            redefined: OnceLock::from(Arc::clone(self.redefined(graph))),
            ..LoadCache::new(alone, NonZeroUsize::MIN)
        }
    }

    /// Brings the cache up to date after the files `changed` of `graph` got
    /// new summaries, with the edges as they were. The index of callers is
    /// kept, with those files' calls replaced: building it again took a
    /// third of the language server's pass after an edit.
    pub(crate) fn patch(&mut self, graph: &Graph, changed: &HashSet<FileId>) {
        let callers = self.callers.take();
        *self = LoadCache::new(graph, self.seen.capacity());
        let Some(mut callers) = callers else {
            return;
        };
        // The closure of reach takes the callers of a name in any order.
        for of_name in callers.values_mut() {
            of_name.retain(|caller| !changed.contains(&caller.file));
        }
        for &file in changed {
            index_calls(&mut callers, file, &graph.files[file].summary);
        }
        self.callers = OnceLock::from(callers);
    }

    /// Who calls what from the proc bodies of every file, indexed once: a
    /// context that indexed its own visible files would pay for all their
    /// calls again.
    /// How many tables navigation has had built.
    pub(crate) fn tables_built(&self) -> usize {
        self.procs.built() + self.classes.built()
    }

    /// The procs of the files `set`.
    pub(crate) fn proc_table(&self, graph: &Graph, set: Vec<FileId>) -> Arc<ProcTable> {
        self.procs.get(set, |set| ProcTable::of_files(graph, set))
    }

    /// The classes of the files `set`.
    pub(crate) fn class_table(&self, graph: &Graph, set: Vec<FileId>) -> Arc<ClassTable> {
        self.classes
            .get(set, |set| ClassTable::of_files(graph, set))
    }

    pub(super) fn callers(&self, graph: &Graph) -> &Callers {
        self.callers.get_or_init(|| {
            let mut callers = Callers::new();
            for (file, node) in graph.files.iter().enumerate() {
                index_calls(&mut callers, file, &node.summary);
            }
            callers
        })
    }

    /// What may be loaded once file `to` has run: every file it reaches,
    /// itself included, and what each requires in any form or may load
    /// through code plume can't read, and the packages those files belong
    /// to.
    fn reached(&self, graph: &Graph, packages: &[BTreeSet<String>], to: FileId) -> &Loads {
        self.reached[to].get_or_init(|| {
            let mut loads = Loads::default();
            for &at in graph.closure(to) {
                loads.add(&own_loads(graph, at));
                for package in packages.get(at).into_iter().flatten() {
                    loads.add_package(package);
                }
            }
            loads
        })
    }

    /// What file `from` may have loaded before `start`: its requires and
    /// code plume can't read, and what its edges reach, that start before
    /// `start`.
    fn before(
        &self,
        graph: &Graph,
        packages: &[BTreeSet<String>],
        from: FileId,
        start: TextSize,
    ) -> &Loads {
        static NOTHING: OnceLock<Loads> = OnceLock::new();
        let prefixes = self.prefixes[from].get_or_init(|| {
            let mut events: Vec<(TextSize, Loads)> = own_events(graph, from);
            for &e in &graph.files[from].outgoing {
                let edge = &graph.edges[e];
                let reached = self.reached(graph, packages, edge.to).clone();
                events.push((edge.range.start(), reached));
            }
            events.sort_by_key(|(start, _)| *start);
            let mut prefixes = Vec::new();
            let mut so_far = Loads::default();
            for (i, (start, loads)) in events.iter().enumerate() {
                if i == 0 || events[i - 1].0 != *start {
                    prefixes.push((*start, so_far.clone()));
                }
                so_far.add(loads);
            }
            prefixes.push((TextSize::new(u32::MAX), so_far));
            prefixes
        });
        // The first prefix at or after `start` holds exactly the events
        // that start before it.
        let i = prefixes.partition_point(|(s, _)| *s < start);
        prefixes
            .get(i)
            .map_or_else(|| NOTHING.get_or_init(Loads::default), |(_, loads)| loads)
    }
}

/// The places in file `at` that may load packages by themselves, each by
/// its command range, and what they may load: every `package require` in
/// any form (probes, proc bodies and callbacks included), anything for a
/// computed name or a found package plume can't read, and anything for
/// code plume can't read ([`dynamic_loads`]).
fn own_events(graph: &Graph, at: FileId) -> Vec<(TextSize, Loads)> {
    let file = &graph.files[at];
    let mut events = Vec::new();
    for (i, require) in file.summary.requires.iter().enumerate() {
        let opaque = matches!(
            file.found.get(i),
            Some(Some(Found::Files { opaque: true, .. }))
        );
        let mut loads = Loads::default();
        match &require.name {
            Some(name) if !opaque => loads.add_package(name),
            _ => loads.anything = true,
        }
        events.push((require.range.start(), loads));
    }
    for range in dynamic_loads(graph, at) {
        let loads = Loads {
            packages: BTreeSet::new(),
            anything: true,
        };
        events.push((range.start(), loads));
    }
    events
}

/// Every [`own_events`] of file `at`, as one [`Loads`].
fn own_loads(graph: &Graph, at: FileId) -> Loads {
    let mut loads = Loads::default();
    for (_, event) in own_events(graph, at) {
        loads.add(&event);
    }
    loads
}

/// The commands of file `at` that may run code plume can't read
/// ([`FileSummary::dynamic_loads`](crate::FileSummary)), and its `source`
/// commands that reached no file: a computed path, or a relative or
/// absolute one that isn't there. A `source` in an
/// `ifneeded` script word is the ifneeded's.
pub(super) fn dynamic_loads(graph: &Graph, at: FileId) -> Vec<TextRange> {
    let file = &graph.files[at];
    let summary = &file.summary;
    let mut ranges = summary.dynamic_loads.clone();
    for source in &summary.sources {
        let in_ifneeded = summary
            .ifneeded
            .iter()
            .any(|entry| entry.range.contains_range(source.range));
        let reached = file.outgoing.iter().any(|&e| {
            let edge = &graph.edges[e];
            matches!(edge.kind, EdgeKind::Source { .. }) && edge.range == source.range
        });
        if !in_ifneeded && !reached {
            ranges.push(source.range);
        }
    }
    ranges.sort_by_key(|r| r.start());
    ranges
}

/// [`FileContext::required_by_edges`] of file `id`, in edge order.
pub(super) fn required_by_edges(
    graph: &Graph,
    packages: &[BTreeSet<String>],
    cache: &LoadCache,
    id: FileId,
) -> Vec<(TextRange, Loads)> {
    let mut by_range: Vec<(TextRange, Loads)> = Vec::new();
    for &e in &graph.files[id].outgoing {
        let edge = &graph.edges[e];
        let reached = cache.reached(graph, packages, edge.to);
        match by_range.iter_mut().find(|(range, _)| *range == edge.range) {
            Some((_, all)) => all.add(reached),
            None => by_range.push((edge.range, reached.clone())),
        }
    }
    by_range
}

/// [`FileContext::dynamic_loads`] of file `id`: [`dynamic_loads`], and the
/// `package require`s of a computed name or of a found package plume
/// can't read.
pub(super) fn own_dynamic_loads(graph: &Graph, id: FileId) -> Vec<TextRange> {
    let file = &graph.files[id];
    let mut ranges = dynamic_loads(graph, id);
    for (i, require) in file.summary.requires.iter().enumerate() {
        let opaque = matches!(
            file.found.get(i),
            Some(Some(Found::Files { opaque: true, .. }))
        );
        if require.name.is_none() || opaque {
            ranges.push(require.range);
        }
    }
    ranges.sort_by_key(|r| r.start());
    ranges
}

/// What some chain may have loaded before it enters file `id`: for each
/// edge into a file, what its source file may have loaded before the edge
/// ([`LoadCache::before`]: every require in any form, code plume can't
/// read, and what its earlier edges reach; everything but the edge itself
/// when the edge isn't load-time), the package the edge loads (a require
/// or an `ifneeded`), and what was loaded before that file; the least
/// fixed point over the files that reach `id`, so cycles end.
pub(super) fn required_before(
    graph: &Graph,
    packages: &[BTreeSet<String>],
    cache: &LoadCache,
    id: FileId,
) -> Loads {
    let ancestors = graph.ancestors(id);
    // What the edges into each ancestor add by themselves, and the files
    // they come from.
    let mut own: HashMap<FileId, (Loads, BTreeSet<FileId>)> = HashMap::new();
    for &at in &ancestors {
        for &e in &graph.files[at].incoming {
            let edge = &graph.edges[e];
            let from = &graph.files[edge.from].summary;
            // An edge that doesn't run while its file loads (a `source` in a
            // proc, an `ifneeded` script) may run after any of its requires.
            let load_time = match edge.kind {
                EdgeKind::Source { .. } => from
                    .sources
                    .iter()
                    .any(|e| e.range == edge.range && e.place.load_time),
                EdgeKind::Require => from
                    .requires
                    .iter()
                    .any(|r| r.range == edge.range && r.load_time),
                EdgeKind::IfNeeded => false,
            };
            let (loads, froms) = own.entry(at).or_default();
            froms.insert(edge.from);
            if load_time {
                loads.add(cache.before(graph, packages, edge.from, edge.range.start()));
            } else {
                loads.add(&own_loads(graph, edge.from));
                for &other in &graph.files[edge.from].outgoing {
                    if other != e {
                        loads.add(cache.reached(graph, packages, graph.edges[other].to));
                    }
                }
            }
            match edge.kind {
                EdgeKind::Require => {
                    for r in from.requires.iter().filter(|r| r.range == edge.range) {
                        if let Some(name) = &r.name {
                            loads.add_package(name);
                        }
                    }
                }
                EdgeKind::IfNeeded => {
                    for entry in from
                        .ifneeded
                        .iter()
                        .filter(|entry| entry.range == edge.range)
                    {
                        loads.add_package(&entry.name);
                    }
                }
                EdgeKind::Source { .. } => {}
            }
        }
    }
    let mut before: HashMap<FileId, Loads> = HashMap::new();
    // Files before the files they reach, so one pass settles an acyclic
    // chain and the second confirms it.
    let order = upstream_first(graph, id);
    loop {
        let mut changed = false;
        for &at in &order {
            let Some((loads, froms)) = own.get(&at) else {
                continue;
            };
            let mut set = loads.clone();
            for from in froms {
                if let Some(earlier) = before.get(from) {
                    set.add(earlier);
                }
            }
            if before.get(&at) != Some(&set) {
                before.insert(at, set);
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    before.remove(&id).unwrap_or_default()
}

/// The files that reach `id`, `id` included, each after the files that
/// reach it (except around a cycle): the post-order of a walk up the
/// incoming edges.
fn upstream_first(graph: &Graph, id: FileId) -> Vec<FileId> {
    let mut order = Vec::new();
    let mut seen = HashSet::from([id]);
    // Each file with the index of the next incoming edge to follow.
    let mut stack = vec![(id, 0)];
    while let Some((at, next)) = stack.pop() {
        match graph.files[at].incoming.get(next) {
            Some(&e) => {
                stack.push((at, next + 1));
                let from = graph.edges[e].from;
                if seen.insert(from) {
                    stack.push((from, 0));
                }
            }
            None => order.push(at),
        }
    }
    order
}

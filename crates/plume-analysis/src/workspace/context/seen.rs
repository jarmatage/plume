//! What a file context takes from the set of files it sees, built once for
//! all the files that see the same ones.

use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use super::calls::{TypedCalls, definers, readers, runs_unread_globally};
use super::loads::LoadCache;
use super::resolved;
use super::tables::Tables;
use crate::names::namespace_of;
use crate::workspace::graph::{FileId, Graph};

/// What depends only on the visible files.
#[derive(Debug)]
pub(super) struct Seen {
    pub(super) tables: Arc<Tables>,
    /// Some visible file runs code plume can't read that may set globals,
    /// or has a top level whose frame plume can't name.
    pub(super) dynamic: bool,
    /// The global and namespace variables the visible files define.
    pub(super) defined: Arc<BTreeSet<String>>,
    /// The visible files that define each, by tail.
    pub(super) definers: Arc<HashMap<String, Vec<FileId>>>,
    /// The visible files that read each global without defining it.
    pub(super) readers: Arc<HashMap<String, Vec<FileId>>>,
    /// The namespaces an import can bring a visible proc from.
    pub(super) proc_namespaces: HashSet<String>,
    /// The files that may define commands plume can't see.
    pub(super) unreadable: Vec<FileId>,
    /// The files that give commands computed names.
    pub(super) computing: Vec<FileId>,
}

impl Seen {
    pub(super) fn new(
        graph: &Graph,
        packages: &[BTreeSet<String>],
        cache: &LoadCache,
        visible: &[FileId],
    ) -> Seen {
        let tables = Tables::new(graph, packages, cache, visible);
        let proc_namespaces: HashSet<String> =
            tables.procs.keys().map(|q| namespace_of(q)).collect();
        let computes = |at: FileId| graph.files[at].summary.indirection.unknown_handler;
        let unreadable = visible
            .iter()
            .copied()
            .filter(|&at| computes(at) || resolved(graph, at, &proc_namespaces).contains(&false))
            .collect();
        let computing = visible.iter().copied().filter(|&at| computes(at)).collect();
        // A typed method call of a complete class runs a visible method
        // body, as a call of a visible proc does.
        let definers = definers(graph, visible);
        let typed = TypedCalls::new(graph, &tables, visible, &definers);
        let dynamic = visible.iter().any(|&at| {
            graph.files[at].summary.globals.dynamic || runs_unread_globally(graph, at, &typed)
        });
        let defined = visible
            .iter()
            .flat_map(|&at| graph.files[at].summary.globals.defined.iter().cloned())
            .collect();
        Seen {
            tables: Arc::new(tables),
            dynamic,
            defined: Arc::new(defined),
            definers: Arc::new(definers),
            readers: Arc::new(readers(graph, visible)),
            proc_namespaces,
            unreadable,
            computing,
        }
    }
}

/// A set of files, and what was built from it once some thread has.
type Slot<T> = (Vec<FileId>, Arc<OnceLock<Arc<T>>>);

/// What was built from the sets of files asked for last: each entry holds
/// every name of its files, so only a few are kept.
#[derive(Debug)]
pub(crate) struct SetCache<T> {
    sets: Mutex<VecDeque<Slot<T>>>,
    capacity: NonZeroUsize,
    /// How many entries were built.
    built: AtomicUsize,
}

impl<T> SetCache<T> {
    pub(super) fn new(capacity: NonZeroUsize) -> SetCache<T> {
        SetCache {
            sets: Mutex::default(),
            capacity,
            built: AtomicUsize::new(0),
        }
    }

    pub(super) fn capacity(&self) -> NonZeroUsize {
        self.capacity
    }

    pub(super) fn built(&self) -> usize {
        self.built.load(Ordering::Relaxed)
    }

    /// What `build` makes of the files `set` (sorted), built once however
    /// many threads ask for it at the same time.
    pub(super) fn get(&self, set: Vec<FileId>, build: impl FnOnce(&[FileId]) -> T) -> Arc<T> {
        let (slot, set) = {
            let mut sets = self.sets.lock().unwrap_or_else(PoisonError::into_inner);
            let held = sets.iter().position(|(held, _)| *held == set);
            let entry = match held.and_then(|at| sets.remove(at)) {
                Some(entry) => entry,
                None => (set, Arc::default()),
            };
            let slot = Arc::clone(&entry.1);
            let set = entry.0.clone();
            sets.push_front(entry);
            sets.truncate(self.capacity.get());
            (slot, set)
        };
        Arc::clone(slot.get_or_init(|| {
            self.built.fetch_add(1, Ordering::Relaxed);
            Arc::new(build(&set))
        }))
    }
}

/// An empty cache of the same size.
impl<T> Clone for SetCache<T> {
    fn clone(&self) -> SetCache<T> {
        SetCache::new(self.capacity)
    }
}

impl<T> Default for SetCache<T> {
    fn default() -> SetCache<T> {
        SetCache::new(NonZeroUsize::MIN)
    }
}

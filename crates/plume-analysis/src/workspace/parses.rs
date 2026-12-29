//! The parses a build of a workspace that is built once hands on to whoever
//! lints its files, so that they aren't parsed twice.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use plume_signatures::Registry;
use plume_syntax::source_text;

use crate::shadow::Parsed;

/// How much text the parses that are kept are of. A parse takes about eight
/// times that in memory, and all of them are held until the lint begins.
const KEPT_PARSES: usize = 3 << 20;

/// The parses of the checked files that a build made first, up to
/// [`KEPT_PARSES`].
#[derive(Debug)]
pub(crate) struct Parses {
    /// The files whose parses are wanted.
    checked: HashSet<PathBuf>,
    kept: Mutex<Kept>,
}

#[derive(Debug, Default)]
struct Kept {
    /// Each with the registry it was made with.
    parses: HashMap<PathBuf, (Arc<Registry>, Parsed)>,
    /// How much text they were made of, those included that are taken.
    text: usize,
}

impl Parses {
    /// Keeps parses of the files `checked` (normalized).
    pub(crate) fn of(checked: &[PathBuf]) -> Parses {
        Parses {
            checked: checked.iter().cloned().collect(),
            kept: Mutex::default(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Kept> {
        self.kept.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Keeps `parsed`, of the file at `path` with `length` bytes of text, if
    /// it is wanted and there is room.
    pub(super) fn keep(
        &self,
        path: &Path,
        length: usize,
        registry: &Arc<Registry>,
        parsed: Parsed,
    ) {
        if !self.checked.contains(path) {
            return;
        }
        let mut kept = self.lock();
        if kept.text.saturating_add(length) <= KEPT_PARSES {
            kept.text += length;
            let entry = (Arc::clone(registry), parsed);
            kept.parses.insert(path.to_owned(), entry);
        }
    }

    /// The parse kept of the file at `path` (normalized), which is no longer
    /// kept, if it is what `text` gives with `registry` (the same allocation).
    pub(super) fn take(&self, path: &Path, text: &str, registry: &Registry) -> Option<Parsed> {
        let (made_with, parsed) = self.lock().parses.remove(path)?;
        let same = std::ptr::eq(Arc::as_ptr(&made_with), registry)
            && source_text(&parsed.parse.syntax_node()) == text;
        same.then_some(parsed)
    }

    /// How many are kept.
    pub(crate) fn len(&self) -> usize {
        self.lock().parses.len()
    }
}

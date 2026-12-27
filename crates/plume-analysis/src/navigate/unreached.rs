//! Arms of `if` that a literal condition rules out. The file's model holds
//! nothing of them, so that lint can't report there; a position in one is
//! answered from a second model of the same text, in which every arm may
//! run.

use std::collections::BTreeMap;
use std::path::Path;

use plume_signatures::Registry;
use plume_syntax::{TextRange, TextSize};

use super::Navigation;
use crate::shadow::{Shadow, collect_shadow, parse_source};
use crate::summary::{FileSummary, summarize_with};
use crate::{FileModel, analyze};

/// The second model of a file, and the registry it was read with.
pub(crate) struct Unreached {
    registry: Registry,
    model: FileModel,
}

impl Unreached {
    /// The second model of the file `navigation` reads.
    pub(crate) fn of(navigation: &Navigation<'_>) -> Unreached {
        let text = navigation
            .model
            .scopes
            .first()
            .map(|s| s.body.text().to_string())
            .unwrap_or_default();
        let registry = navigation.registry.reading_never_run();
        let model = analyze(&parse_source(&text, &registry), &registry);
        Unreached { registry, model }
    }

    /// The navigation of the second model: the same file of the same
    /// workspace.
    pub(crate) fn navigation<'a>(&'a self, of: &Navigation<'a>) -> Navigation<'a> {
        Navigation {
            model: &self.model,
            registry: &self.registry,
            ..*of
        }
    }
}

/// The summary of the text `navigation` reads, for its procs and classes,
/// which no path decides.
pub(crate) fn current_summary(navigation: &Navigation<'_>) -> FileSummary {
    let shadow: Shadow = {
        let root = &navigation.model.scopes[0].body;
        collect_shadow(root, &root.text().to_string(), navigation.registry)
    };
    let path = navigation.path.unwrap_or(Path::new("untitled.tcl"));
    summarize_with(
        path,
        &shadow,
        navigation.model,
        navigation.registry,
        &BTreeMap::new(),
    )
}

impl Navigation<'_> {
    /// Runs `f` on the navigation that reads `offset`: this one, or in text
    /// that never runs the second model's.
    pub(crate) fn reading<R>(&self, offset: TextSize, f: impl FnOnce(&Navigation<'_>) -> R) -> R {
        if !self.model.never_runs(TextRange::empty(offset)) {
            return f(self);
        }
        let second = Unreached::of(self);
        f(&second.navigation(self))
    }
}

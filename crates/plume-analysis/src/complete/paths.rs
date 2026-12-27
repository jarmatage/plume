//! The packages a `package require` may name, and the paths of the
//! workspace's own files that a `source` may read. Nothing is listed from
//! the disk.

use std::path::{Path, PathBuf};

use plume_syntax::WordShape;

use super::{Completion, CompletionKind, Spot, View};
use crate::Navigation;
use crate::paths::normalize_path;
use crate::workspace::{BUNDLED_PACKAGES, KNOWN_PACKAGES};

/// The characters that a bare word can't hold as they are, so that a name
/// with one of them isn't offered.
const NEEDS_QUOTING: &[char] = &[' ', '\t', '$', '[', ']', '{', '}', '"', '\\', ';'];

/// The literal of word `i` of `before`.
fn literal(before: &[WordShape], i: usize) -> Option<&str> {
    before.get(i).and_then(WordShape::value)
}

impl Navigation<'_> {
    /// The paths and packages the word after `before` may be.
    pub(super) fn path_items(
        &self,
        view: &View<'_>,
        spot: &Spot,
        before: &[WordShape],
        command: Option<usize>,
    ) -> Vec<Completion> {
        let name = literal(before, 0).map(|n| n.strip_prefix("::").unwrap_or(n));
        match (name, literal(before, 1)) {
            (Some("package"), Some("require"))
                if before.len() == 2
                    || (before.len() == 3 && literal(before, 2) == Some("-exact")) =>
            {
                Self::package_items(view)
            }
            (Some("source"), encoding)
                if before.len() == 1 || (before.len() == 3 && encoding == Some("-encoding")) =>
            {
                self.source_items(view, &spot.typed)
            }
            (Some("file"), Some("join")) => self.join_items(view, spot, before, command),
            _ => Vec::new(),
        }
    }

    /// The packages the workspace has read of, Tcl's own and the common
    /// ones plume knows by name.
    fn package_items(view: &View<'_>) -> Vec<Completion> {
        let read = view
            .workspace
            .into_iter()
            .flat_map(|(workspace, _)| workspace.package_names());
        read.chain(BUNDLED_PACKAGES.iter().copied())
            .chain(KNOWN_PACKAGES.iter().copied())
            .filter(|name| !name.contains(NEEDS_QUOTING))
            .map(|name| Completion {
                label: name.to_owned(),
                kind: CompletionKind::Package,
                detail: None,
                doc: None,
                rank: 0,
            })
            .collect()
    }

    /// The next segment of a path `source` may read: beside the file first,
    /// where a relative path is looked for first, then at its workspace root.
    fn source_items(&self, view: &View<'_>, typed: &str) -> Vec<Completion> {
        let Some(path) = self.path else {
            return Vec::new();
        };
        let beside = path.parent();
        let root = view
            .workspace
            .and_then(|(workspace, _)| workspace.root_of_file(path));
        let mut out = Vec::new();
        for (rank, base) in (0..).zip(beside.into_iter().chain(root)) {
            out.extend(self.entries(view, base, typed, rank));
        }
        out
    }

    /// The next segment of `[file join [file dirname [info script]] ...]`.
    fn join_items(
        &self,
        view: &View<'_>,
        spot: &Spot,
        before: &[WordShape],
        command: Option<usize>,
    ) -> Vec<Completion> {
        let script_dir = command
            .and_then(|id| self.model.commands.get(id))
            .and_then(|c| c.words.get(2))
            .is_some_and(|w| w.text() == "[file dirname [info script]]");
        let Some(mut base) = self
            .path
            .and_then(Path::parent)
            .filter(|_| script_dir)
            .map(PathBuf::from)
        else {
            return Vec::new();
        };
        for i in 3..before.len() {
            let Some(segment) = literal(before, i) else {
                return Vec::new();
            };
            base.push(segment);
        }
        self.entries(view, &normalize_path(&base), &spot.typed, 0)
    }

    /// The files and directories that `typed`, a path relative to `base`,
    /// may go on with.
    fn entries(&self, view: &View<'_>, base: &Path, typed: &str, rank: u8) -> Vec<Completion> {
        let Some((workspace, _)) = view.workspace else {
            return Vec::new();
        };
        let dir = typed.rfind('/').map_or("", |at| &typed[..=at]);
        let from = normalize_path(&base.join(dir));
        workspace
            .own_files()
            .filter(|&file| Some(file) != self.path)
            .filter(|file| file.extension().is_some_and(|e| e == "tcl" || e == "tm"))
            .filter_map(|file| {
                let mut rest = file.strip_prefix(&from).ok()?.components();
                let segment = rest.next()?.as_os_str().to_str()?;
                if segment.contains(NEEDS_QUOTING) {
                    return None;
                }
                let (label, kind) = if rest.next().is_some() {
                    (format!("{dir}{segment}/"), CompletionKind::Folder)
                } else {
                    (format!("{dir}{segment}"), CompletionKind::File)
                };
                Some(Completion {
                    label,
                    kind,
                    detail: None,
                    doc: None,
                    rank,
                })
            })
            .collect()
    }
}

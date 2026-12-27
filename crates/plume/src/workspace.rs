//! The workspace of a `check` run: its roots, its files and its package
//! path.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ffi::OsStr;
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};

use plume_analysis::{SummaryCache, Updated, Workspace, WorkspaceOptions, normalize_path};
use plume_syntax::split_list;

use crate::cache::Store;
use crate::files::{Walk, collect_files};
use crate::host::{Answers, FsHost};
use crate::settings::Session;

/// The entries of `TCLLIBPATH`, read as a Tcl list (a path with a space is
/// braced), relative ones against `cwd`; a malformed list is ignored.
pub fn tcllibpath(value: Option<&OsStr>, cwd: &Path) -> Vec<PathBuf> {
    let Some(value) = value else {
        return Vec::new();
    };
    split_list(&value.to_string_lossy())
        .unwrap_or_default()
        .into_iter()
        .filter(|entry| !entry.is_empty())
        .map(|entry| normalize_path(&cwd.join(entry)))
        .collect()
}

/// What the settings of the checked files say their workspace is.
pub struct Layout {
    /// The checked files, absolute and normalized.
    pub checked: Vec<PathBuf>,
    /// The distinct [`Settings::root`](plume_config::Settings)s of the
    /// checked files: the project config's directory, else the cwd.
    pub roots: Vec<PathBuf>,
    /// `TCLLIBPATH`, then the `package-paths` of the roots' and checked
    /// files' settings.
    pub package_paths: Vec<PathBuf>,
    /// Those of `roots` whose settings turn the cache on.
    pub cached: Vec<PathBuf>,
    /// A warning for each project config among those settings whose `tclsh`
    /// was ignored, for the caller to show.
    pub warnings: Vec<String>,
}

impl Layout {
    /// The layout of the `checked` files (relative to the cwd or absolute),
    /// with the root of each of `folders` too.
    pub fn of(checked: &[PathBuf], folders: &[PathBuf], session: &mut Session) -> Layout {
        let checked: Vec<PathBuf> = checked
            .iter()
            .map(|file| normalize_path(&session.absolute(file)))
            .collect();
        let mut roots: Vec<PathBuf> = Vec::new();
        let mut checked_settings = Vec::new();
        for file in &checked {
            // A file whose config is broken reports that error when it is
            // checked.
            let Ok(s) = session.settings_for(file) else {
                continue;
            };
            if !roots.contains(&s.root) {
                roots.push(s.root.clone());
            }
            checked_settings.push(s);
        }
        for folder in folders {
            if let Ok(s) = session.settings_for_dir(folder)
                && !roots.contains(&s.root)
            {
                roots.push(s.root.clone());
            }
        }
        let mut settings = Vec::new();
        let mut cached = Vec::new();
        for root in &roots {
            if let Ok(s) = session.settings_for_dir(root) {
                if s.cache {
                    cached.push(root.clone());
                }
                settings.push(s);
            }
        }
        settings.extend(checked_settings);
        let mut warned: Vec<&Path> = Vec::new();
        let mut warnings = Vec::new();
        for config in settings.iter().filter_map(|s| s.ignored_tclsh.as_deref()) {
            if !warned.contains(&config) {
                warned.push(config);
                warnings.push(format!(
                    "{}: project.tclsh is ignored: a project config may name only tclsh or \
                     tclshX.Y on PATH, or an absolute path to one outside the project",
                    config.display()
                ));
            }
        }
        let mut package_paths =
            tcllibpath(std::env::var_os("TCLLIBPATH").as_deref(), session.cwd());
        for path in settings.iter().flat_map(|s| &s.package_paths) {
            let path = normalize_path(path);
            if !package_paths.contains(&path) {
                package_paths.push(path);
            }
        }
        Layout {
            checked,
            roots,
            package_paths,
            cached,
            warnings,
        }
    }
}

/// What the walks of the roots found, by absolute, normalized path.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Walked {
    /// The files to check.
    pub files: BTreeSet<PathBuf>,
    /// The files and directories a `.gitignore` left out.
    pub ignored: BTreeSet<PathBuf>,
}

impl Walked {
    /// Adds what the walk of one root found.
    pub fn add(&mut self, walk: Walk, session: &Session) {
        self.files.extend(
            walk.files
                .iter()
                .map(|f| normalize_path(&session.absolute(f))),
        );
        self.ignored.extend(walk.ignored);
    }
}

/// What [`build_workspace`] is given besides the layout.
pub struct Building<'a> {
    /// The text that replaces files', by absolute, normalized path.
    pub overlays: &'a BTreeMap<PathBuf, String>,
    /// The bytes of files that aren't read again, by the same kind of path.
    pub already_read: &'a HashMap<PathBuf, &'a [u8]>,
    /// Summarize only the files that can link and those the checked files see
    /// ([`WorkspaceOptions::checked`]), for a caller that asks about no other:
    /// the server's navigation reads every file.
    pub only_checked: bool,
    /// Where the summaries of files that didn't change since the last build
    /// through it are taken from. It keeps the text of every file read, so a
    /// run that builds one workspace gives none.
    pub cache: Option<&'a mut SummaryCache>,
    /// The summaries on disk.
    pub store: Option<&'a mut Store>,
    pub jobs: Option<NonZeroUsize>,
    /// Where what the build asks of the file system is noted.
    pub answers: Option<&'a mut Answers>,
}

/// The workspace of a [`Layout`]. Its files are every source file under the
/// roots, as `check` would collect them, and the checked files.
///
/// Returned with the workspace: what the walk of the roots found.
pub fn build_workspace(
    layout: &Layout,
    session: &mut Session,
    with: Building<'_>,
) -> (Workspace, Walked) {
    let mut walked = Walked::default();
    let mut unlisted = false;
    for root in &layout.roots {
        // Errors under a root are reported only for the files checked.
        let walk = collect_files(std::slice::from_ref(root), session);
        unlisted |= walk.unlisted;
        walked.add(walk, session);
    }
    let mut files: Vec<PathBuf> = walked.files.iter().cloned().collect();
    files.extend(layout.checked.iter().cloned());
    let options = WorkspaceOptions {
        roots: layout.roots.clone(),
        package_paths: layout.package_paths.clone(),
        checked: with.only_checked.then(|| layout.checked.clone()),
        jobs: with.jobs,
        ignored: walked.ignored.iter().cloned().collect(),
        unlisted,
    };
    let mut host = FsHost {
        session,
        overlays: with.overlays,
        already_read: with.already_read,
        roots: layout.roots.clone(),
        store: with.store,
        answers: with.answers,
    };
    let workspace = match with.cache {
        Some(cache) => Workspace::build_cached(&mut host, &files, &options, cache),
        None => Workspace::build(&mut host, &files, &options),
    };
    (workspace, walked)
}

/// Brings the workspace built for these `roots` up to date with the files at
/// `paths` (absolute and normalized), as [`Workspace::update`] does; `None`
/// when it has to be built again.
pub fn update_workspace(
    workspace: &mut Workspace,
    paths: &[PathBuf],
    roots: &[PathBuf],
    session: &mut Session,
    overlays: &BTreeMap<PathBuf, String>,
    cache: &mut SummaryCache,
    answers: &mut Answers,
) -> Option<Updated> {
    let mut host = FsHost {
        session,
        overlays,
        already_read: &HashMap::new(),
        roots: roots.to_vec(),
        store: None,
        answers: Some(answers),
    };
    workspace.update(&mut host, cache, paths)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tcllibpath_is_a_tcl_list() {
        let cwd = Path::new("/cwd");
        let paths = |value: &str| tcllibpath(Some(OsStr::new(value)), cwd);
        assert_eq!(
            paths("/a {/b c} d ../e"),
            [
                PathBuf::from("/a"),
                PathBuf::from("/b c"),
                PathBuf::from("/cwd/d"),
                PathBuf::from("/e")
            ]
        );
        assert_eq!(paths("{/a"), [] as [PathBuf; 0]);
        assert_eq!(paths(""), [] as [PathBuf; 0]);
        assert_eq!(tcllibpath(None, cwd), [] as [PathBuf; 0]);
    }
}

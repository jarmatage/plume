use std::collections::HashSet;
use std::path::{Path, PathBuf};

use plume_analysis::normalize_path;
use walkdir::WalkDir;

use crate::settings::Session;

/// What [`collect_files`] found.
#[derive(Debug, Default)]
pub struct Walk {
    /// The files to check, sorted.
    pub files: Vec<PathBuf>,
    /// Those of `files` that are symlinks a walk came to, not ones named on
    /// the command line. They are read, but never written through.
    pub links: HashSet<PathBuf>,
    /// The error messages.
    pub errors: Vec<String>,
    /// The files and directories a `.gitignore` left out, absolute.
    pub ignored: Vec<PathBuf>,
    /// A directory couldn't be listed.
    pub unlisted: bool,
}

/// Expand the given paths into the files to check, sorted by display path.
///
/// A file named on the command line is always included. Walking a directory
/// skips hidden entries, entries the settings of their directory exclude
/// (an excluded directory isn't entered), and files whose extension those
/// settings don't list, and unless those settings say otherwise entries a
/// `.gitignore` ignores. Only the entries below a directory named on the
/// command line are matched against `exclude` and `.gitignore`, so naming
/// an excluded or ignored directory walks it. A directory whose config is broken isn't entered;
/// its error is reported once. A file reached twice is kept once, under the
/// first path it was reached by that isn't a link of a walk.
pub fn collect_files(paths: &[PathBuf], session: &mut Session) -> Walk {
    let mut walking = Walking::new(paths.to_vec());
    while walking.step(session) {}
    walking.finish(session)
}

/// [`collect_files`] of the paths of a command line. With `force_exclude`,
/// those that [`is_left_out`] aren't taken, and neither is one it can't tell
/// for, which is an error.
pub fn collect_named(paths: &[PathBuf], force_exclude: bool, session: &mut Session) -> Walk {
    if !force_exclude {
        return collect_files(paths, session);
    }
    let mut errors = Vec::new();
    let mut kept = Vec::new();
    for path in paths {
        // One that isn't there is for `collect_files` to report.
        match is_left_out(path, path.is_dir(), session) {
            Ok(true) => {}
            Ok(false) => kept.push(path.clone()),
            Err(err) if errors.contains(&err) => {}
            Err(err) => errors.push(err),
        }
    }
    let mut walk = collect_files(&kept, session);
    walk.errors.retain(|err| !errors.contains(err));
    walk.errors.splice(0..0, errors);
    walk
}

/// Whether a walk that comes to `path` from outside doesn't take it, because
/// `exclude` or a `.gitignore` covers it or a directory it is in.
///
/// The walk starts at the root of the path's project or at the current
/// directory, whichever is further out: the config above a vendored project
/// says what that is, but not when plume runs inside it. For a path in
/// neither, it starts at the top of its repository.
///
/// # Errors
///
/// A config on the way is broken.
pub fn is_left_out(path: &Path, is_dir: bool, session: &mut Session) -> Result<bool, String> {
    let path = normalize_path(&session.absolute(path));
    let Some(parent) = path.parent() else {
        return Ok(false);
    };
    // A broken config here is an error only if the walk gets to it.
    let settings = session.settings_for_dir(parent).ok();
    let root = settings.map(|settings| normalize_path(&settings.root));
    let cwd = normalize_path(session.cwd());
    let start = root
        .into_iter()
        .chain([cwd])
        .filter(|dir| path.starts_with(dir))
        .min_by_key(|dir| dir.components().count())
        .or_else(|| session.gitignores().top(parent));
    let Some(start) = start else {
        return Ok(false);
    };
    let entries: Vec<&Path> = path.ancestors().take_while(|at| *at != start).collect();
    // From the outside in, as a walk: nothing below a directory that is left
    // out is taken back.
    for entry in entries.into_iter().rev() {
        let is_dir = is_dir || entry != path;
        let dir = entry.parent().unwrap_or(&start);
        let settings = session.settings_for_dir(dir)?;
        if settings.is_excluded_below(entry, is_dir, dir)
            || settings.respect_gitignore && session.gitignores().ignores_entry(entry, is_dir)
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// [`collect_files`] one entry at a time, so that the language server can
/// stop between two.
pub struct Walking {
    roots: std::vec::IntoIter<PathBuf>,
    /// The walk of a directory under way, and the directory, absolute.
    under: Option<(walkdir::IntoIter, PathBuf)>,
    /// The errors of configs met in the walk under way.
    config_errors: Vec<String>,
    /// The files among the paths.
    named: HashSet<PathBuf>,
    walk: Walk,
}

impl Walking {
    pub fn new(paths: Vec<PathBuf>) -> Walking {
        Walking {
            roots: paths.into_iter(),
            under: None,
            config_errors: Vec::new(),
            named: HashSet::new(),
            walk: Walk::default(),
        }
    }

    /// Reads one path or entry; `false` when there is none left.
    pub fn step(&mut self, session: &mut Session) -> bool {
        let Some((walker, top)) = &mut self.under else {
            return self.enter(session);
        };
        match walker.next() {
            Some(Ok(entry)) => {
                let skips = entry.depth() > 0
                    && !wanted(
                        &entry,
                        top,
                        session,
                        &mut self.walk.ignored,
                        &mut self.config_errors,
                    );
                if skips {
                    // Only of a directory: of a file it would skip the
                    // rest of the one the file is in.
                    if entry.file_type().is_dir() {
                        walker.skip_current_dir();
                    }
                } else if entry.path().is_file() {
                    if entry.depth() > 0 && entry.path_is_symlink() {
                        self.walk.links.insert(entry.path().to_owned());
                    }
                    self.walk.files.push(entry.into_path());
                }
            }
            Some(Err(err)) => {
                self.walk.unlisted |= err
                    .io_error()
                    .is_none_or(|e| e.kind() != std::io::ErrorKind::NotFound);
                self.walk.errors.push(err.to_string());
            }
            None => {
                self.under = None;
                for err in std::mem::take(&mut self.config_errors) {
                    if !self.walk.errors.contains(&err) {
                        self.walk.errors.push(err);
                    }
                }
            }
        }
        true
    }

    /// Takes the next of the paths.
    fn enter(&mut self, session: &mut Session) -> bool {
        let Some(root) = self.roots.next() else {
            return false;
        };
        if root.is_file() {
            self.named.insert(root.clone());
            self.walk.files.push(root);
        } else if root.is_dir() {
            let top = session.absolute(&root);
            let walker = WalkDir::new(root).sort_by_file_name().into_iter();
            self.under = Some((walker, top));
        } else {
            let error = format!("{}: No such file or directory", root.display());
            self.walk.errors.push(error);
        }
        true
    }

    /// What was found.
    pub fn finish(self, session: &Session) -> Walk {
        let mut walk = self.walk;
        walk.links.retain(|link| !self.named.contains(link));
        walk.files.sort_by_key(|file| walk.links.contains(file));
        let mut seen = HashSet::new();
        walk.files.retain(|f| {
            let key = std::fs::canonicalize(f).unwrap_or_else(|_| session.absolute(f));
            seen.insert(key)
        });
        walk.files.sort();
        walk
    }
}

/// Whether the walk of `top` takes `entry`, one below it.
fn wanted(
    entry: &walkdir::DirEntry,
    top: &Path,
    session: &mut Session,
    ignored: &mut Vec<PathBuf>,
    config_errors: &mut Vec<String>,
) -> bool {
    if entry.file_name().to_string_lossy().starts_with('.') {
        return false;
    }
    let dir = entry.path().parent().unwrap_or(Path::new("."));
    let settings = match session.settings_for_dir(dir) {
        Ok(settings) => settings,
        Err(err) => {
            if !config_errors.contains(&err) {
                config_errors.push(err);
            }
            return false;
        }
    };
    let path = session.absolute(entry.path());
    let is_dir = entry.path().is_dir();
    if settings.is_excluded_below(&path, is_dir, top) {
        return false;
    }
    if !is_dir && !settings.is_source_file(entry.path()) {
        return false;
    }
    if settings.respect_gitignore {
        let path = normalize_path(&path);
        // git takes a symlink for a file.
        let real_dir = entry.file_type().is_dir();
        if session.gitignores().ignores_entry(&path, real_dir) {
            ignored.push(path);
            return false;
        }
    }
    true
}

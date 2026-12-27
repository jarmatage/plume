//! The effective settings of one file: the user and project configs
//! merged, with their path patterns compiled.

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use globset::{Glob, GlobBuilder, GlobMatcher};
use ignore::gitignore::{Gitignore, GitignoreBuilder};
use plume_lint::Mode;

use crate::file::ConfigFile;

const DEFAULT_LINE_LENGTH: usize = 100;
const DEFAULT_TCLSH: &str = "tclsh";
const DEFAULT_EXTENSIONS: &[&str] = &["tcl", "tm", "sdc", "upf"];

/// The settings that apply to one file.
#[derive(Debug, Clone)]
pub struct Settings {
    /// The project config's directory, else the cwd (also for a
    /// `--config` file). `exclude` and `per-file-ignores` patterns are
    /// relative to it.
    pub root: PathBuf,
    /// The longest line `line-length` accepts, in chars.
    pub line_length: usize,
    /// The extensions of the files a directory argument collects, without
    /// leading dots.
    pub extensions: Vec<String>,
    /// Whether a directory argument skips what `.gitignore` files ignore.
    pub respect_gitignore: bool,
    /// The mode the rules start from.
    pub mode: Mode,
    /// Whether `check` keeps summaries on disk between runs.
    pub cache: bool,
    /// The rules turned on beside the mode's.
    pub select: Vec<String>,
    /// The rules turned off: `ignore` and `extend-ignore` together.
    pub ignore: Vec<String>,
    /// The directories searched for packages, absolute.
    pub package_paths: Vec<PathBuf>,
    /// The signature files to load, absolute.
    pub signatures: Vec<PathBuf>,
    /// The global variables the tool defines.
    pub known_globals: Vec<String>,
    /// `[project.env]`: the environment variables whose values the project
    /// promises, by name. A relative path is already absolute.
    pub env: Arc<BTreeMap<String, String>>,
    /// The Tcl interpreter asked for its default `auto_path`: a command
    /// looked up on `PATH`, or an absolute path; `None` when the config
    /// turns it off with `tclsh = ""`, or when a project config gave
    /// anything other than `tclsh` or `tclshX.Y`, or an absolute path to
    /// one outside the project.
    pub tclsh: Option<String>,
    /// The project config whose `tclsh` was neither `tclsh` nor `tclshX.Y`
    /// nor an absolute path to one outside the project (a relative path,
    /// another command, a path inside the project), which only the user
    /// config or a
    /// `--config` file may give: it was ignored, and no interpreter runs.
    /// [`Resolver`](crate::Resolver) sets it.
    pub ignored_tclsh: Option<PathBuf>,
    exclude: Gitignore,
    per_file_ignores: Vec<PerFileIgnore>,
}

#[derive(Debug, Clone)]
struct PerFileIgnore {
    glob: GlobMatcher,
    /// The pattern has no `/`, so it also matches a file name alone.
    by_name: bool,
    rules: Vec<String>,
}

impl Settings {
    /// Merge the user config and the project config (each key: the
    /// project's value, else the user's, else the default). `ignore` is the
    /// project's `ignore` and `extend-ignore` when the project sets
    /// `ignore`, else the user's `ignore` and `extend-ignore` plus the
    /// project's `extend-ignore`. `per-file-ignores` and `[project.env]` are
    /// replaced, not merged. Both files are taken as given: [`Resolver`](crate::Resolver)
    /// drops a discovered project config's `tclsh` first unless it is
    /// `tclsh` or `tclshX.Y`.
    #[must_use]
    pub fn merge(user: Option<&ConfigFile>, project: Option<&ConfigFile>, cwd: &Path) -> Settings {
        fn pick<T: Clone>(
            user: Option<&ConfigFile>,
            project: Option<&ConfigFile>,
            key: impl Fn(&ConfigFile) -> &Option<T>,
        ) -> Option<T> {
            project
                .and_then(|p| key(p).clone())
                .or_else(|| user.and_then(|u| key(u).clone()))
        }
        let root = normalize(&project.map_or_else(|| cwd.to_owned(), |p| p.base.clone()));
        let ignore = if let Some(mut ignore) = project.and_then(|p| p.ignore.clone()) {
            ignore.extend(project.into_iter().flat_map(|p| p.extend_ignore.clone()));
            ignore
        } else {
            let mut ignore = user.and_then(|u| u.ignore.clone()).unwrap_or_default();
            ignore.extend(user.into_iter().flat_map(|u| u.extend_ignore.clone()));
            ignore.extend(project.into_iter().flat_map(|p| p.extend_ignore.clone()));
            ignore
        };
        let exclude = pick(user, project, |c| &c.exclude).unwrap_or_default();
        let per_file = pick(user, project, |c| &c.per_file_ignores).unwrap_or_default();
        Settings {
            line_length: pick(user, project, |c| &c.line_length).unwrap_or(DEFAULT_LINE_LENGTH),
            extensions: pick(user, project, |c| &c.extensions)
                .unwrap_or_else(|| DEFAULT_EXTENSIONS.iter().map(ToString::to_string).collect()),
            respect_gitignore: pick(user, project, |c| &c.respect_gitignore).unwrap_or(true),
            mode: pick(user, project, |c| &c.mode).unwrap_or_default(),
            cache: pick(user, project, |c| &c.cache).unwrap_or(false),
            select: pick(user, project, |c| &c.select).unwrap_or_default(),
            ignore,
            package_paths: pick(user, project, |c| &c.package_paths).unwrap_or_default(),
            signatures: pick(user, project, |c| &c.signatures).unwrap_or_default(),
            known_globals: pick(user, project, |c| &c.known_globals).unwrap_or_default(),
            env: Arc::new(pick(user, project, |c| &c.env).unwrap_or_default()),
            tclsh: Some(
                pick(user, project, |c| &c.tclsh).unwrap_or_else(|| DEFAULT_TCLSH.to_owned()),
            )
            .filter(|t| !t.is_empty()),
            ignored_tclsh: None,
            exclude: exclude_matcher(&root, &exclude),
            per_file_ignores: per_file
                .into_iter()
                // `parse_config` rejects patterns that don't compile.
                .filter_map(|(pattern, rules)| {
                    Some(PerFileIgnore {
                        glob: per_file_glob(&pattern).ok()?.compile_matcher(),
                        by_name: !pattern.contains('/'),
                        rules,
                    })
                })
                .collect(),
            root,
        }
    }

    /// Whether `exclude` matches the absolute `path` or a directory it is
    /// in, with gitignore semantics. A path outside `root` is never
    /// excluded.
    #[must_use]
    pub fn is_excluded(&self, path: &Path, is_dir: bool) -> bool {
        self.is_excluded_below(path, is_dir, &self.root)
    }

    /// Like [`is_excluded`](Self::is_excluded), for an entry reached by
    /// walking the directory `top`: only the entry itself and the
    /// directories it is in strictly below `top` count, so a directory
    /// named on the command line is never excluded by its own name or by
    /// a directory above it.
    #[must_use]
    pub fn is_excluded_below(&self, path: &Path, is_dir: bool, top: &Path) -> bool {
        let path = normalize(path);
        let top = normalize(top);
        let mut is_dir = is_dir;
        // Like `matched_path_or_any_parents`: the nearest match wins.
        for entry in path.ancestors() {
            if entry == top {
                break;
            }
            let Ok(relative) = entry.strip_prefix(&self.root) else {
                break;
            };
            if relative.as_os_str().is_empty() {
                break;
            }
            match self.exclude.matched(relative, is_dir) {
                ignore::Match::None => is_dir = true,
                m => return m.is_ignore(),
            }
        }
        false
    }

    /// Whether `path` is a Tcl source file: its extension is one of
    /// `extensions`, or it is a `pkgIndex.tcl`.
    #[must_use]
    pub fn is_source_file(&self, path: &Path) -> bool {
        if path.file_name().is_some_and(|n| n == "pkgIndex.tcl") {
            return true;
        }
        path.extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| self.extensions.iter().any(|x| x == e))
    }

    /// The rules `per-file-ignores` turns off for the absolute `path`: its
    /// globs match the path relative to `root`, and a glob without `/` also
    /// matches the file name alone.
    pub fn ignored_for(&self, path: &Path) -> Vec<String> {
        let path = normalize(path);
        let relative = path.strip_prefix(&self.root).ok();
        let name = path.file_name().map(Path::new);
        let mut rules: Vec<String> = Vec::new();
        for entry in &self.per_file_ignores {
            let matches = relative.is_some_and(|r| entry.glob.is_match(r))
                || (entry.by_name && name.is_some_and(|n| entry.glob.is_match(n)));
            if matches {
                for rule in &entry.rules {
                    if !rules.contains(rule) {
                        rules.push(rule.clone());
                    }
                }
            }
        }
        rules
    }
}

fn exclude_matcher(root: &Path, patterns: &[String]) -> Gitignore {
    let mut builder = exclude_builder(root);
    for pattern in patterns {
        // `parse_config` rejects patterns gitignore can't read; were one to
        // get here, it would match nothing.
        let _ = builder.add_line(None, pattern);
    }
    builder.build().unwrap_or_else(|_| Gitignore::empty())
}

/// A gitignore builder for `exclude` patterns. An unclosed `[` is an error,
/// as in `per-file-ignores`, rather than a literal `[` (write `\[` for that).
fn exclude_builder(root: &Path) -> GitignoreBuilder {
    let mut builder = GitignoreBuilder::new(root);
    builder.allow_unclosed_class(false);
    builder
}

/// Why gitignore can't read the `exclude` pattern, if it can't.
pub(crate) fn exclude_pattern_error(pattern: &str) -> Option<String> {
    match exclude_builder(Path::new("/")).add_line(None, pattern) {
        Ok(_) => None,
        Err(ignore::Error::Glob { err, .. }) => Some(err),
        Err(e) => Some(e.to_string()),
    }
}

/// The glob of a `per-file-ignores` pattern. One leading `./` or `/` is
/// dropped (patterns are anchored at the root anyway), and a trailing `/`
/// matches everything below the directory, like `dir/**`.
pub(crate) fn per_file_glob(pattern: &str) -> Result<Glob, globset::Error> {
    let pattern = pattern
        .strip_prefix("./")
        .or_else(|| pattern.strip_prefix('/'))
        .unwrap_or(pattern);
    let pattern = match pattern.strip_suffix('/') {
        Some(dir) => format!("{dir}/**"),
        None => pattern.to_owned(),
    };
    GlobBuilder::new(&pattern).literal_separator(true).build()
}

/// `path` with `.` and `..` components folded away lexically.
pub(crate) fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push(component);
                }
            }
            other => out.push(other),
        }
    }
    out
}

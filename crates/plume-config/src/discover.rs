//! Finding the config files that govern a directory.

use std::collections::{BTreeMap, HashMap};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use crate::file::{ConfigError, ConfigFile, load_config, load_config_relative_to};
use crate::settings::{Settings, normalize};

const CONFIG_NAME: &str = "plume.toml";

/// The nearest `plume.toml` in `dir` or one of its ancestors.
#[must_use]
pub fn find_project_config(dir: &Path) -> Option<PathBuf> {
    dir.ancestors()
        .map(|d| d.join(CONFIG_NAME))
        .find(|p| p.is_file())
}

/// Where the user config lives: `$XDG_CONFIG_HOME/plume/plume.toml`, else
/// `$HOME/.config/plume/plume.toml`. An empty variable counts as unset, and
/// so does a relative `XDG_CONFIG_HOME` (XDG Base Directory spec). Whether
/// the file exists isn't checked.
#[must_use]
pub fn user_config_path(xdg_config_home: Option<&OsStr>, home: Option<&OsStr>) -> Option<PathBuf> {
    let set = |v: Option<&OsStr>| v.filter(|v| !v.is_empty()).map(PathBuf::from);
    let xdg = set(xdg_config_home).filter(|p| p.is_absolute());
    match (xdg, set(home)) {
        (Some(xdg), _) => Some(xdg.join("plume").join(CONFIG_NAME)),
        (None, Some(home)) => Some(home.join(".config").join("plume").join(CONFIG_NAME)),
        (None, None) => None,
    }
}

/// Whether `name` is `tclsh` or `tclshX.Y` (matches `^tclsh[0-9.]*$`).
fn is_tclsh_name(name: &str) -> bool {
    name.strip_prefix("tclsh")
        .is_some_and(|v| v.chars().all(|c| c.is_ascii_digit() || c == '.'))
}

/// A project config found by discovery may name the interpreter only as
/// `tclsh` or `tclshX.Y` (a name matching `^tclsh[0-9.]*$`) looked up on
/// `PATH`, as an absolute path whose last component is such a name and that
/// doesn't lie inside the config's own directory, or turn it off with `""`:
/// a cloned repository must not pick a program for `plume check` to run,
/// and many commands (`make`, `pytest`) run files of the directory they
/// start in. An absolute path inside the config's directory is refused
/// because CI checkouts have predictable locations, so a repository could
/// name a `tclsh` it ships itself; symlinks are resolved first. Any other
/// value is turned into `""`, no interpreter rather than the user's. Whether it was.
fn drop_tclsh_path(project: &mut ConfigFile) -> bool {
    let Some(value) = project.tclsh.as_deref() else {
        return false;
    };
    let ok = value.is_empty()
        || is_tclsh_name(value)
        || (Path::new(value).is_absolute()
            && Path::new(value)
                .file_name()
                .and_then(OsStr::to_str)
                .is_some_and(is_tclsh_name)
            && !inside_config_dir(Path::new(value), &project.path));
    if !ok {
        project.tclsh = Some(String::new());
    }
    !ok
}

/// Whether `target` (an absolute path) lies inside the directory of the
/// config file at `config`, after resolving symlinks as far as the paths
/// exist. A path that can't be resolved is compared as normalized text.
fn inside_config_dir(target: &Path, config: &Path) -> bool {
    let resolve = |p: &Path| {
        let p = normalize(p);
        // Resolve the longest existing prefix, then append the rest.
        let mut rest = Vec::new();
        let mut head = p.as_path();
        loop {
            if let Ok(real) = head.canonicalize() {
                return rest.iter().rev().fold(real, |acc, c| acc.join(c));
            }
            match (head.parent(), head.file_name()) {
                (Some(parent), Some(name)) => {
                    rest.push(name.to_owned());
                    head = parent;
                }
                _ => return p,
            }
        }
    };
    let Some(dir) = config.parent() else {
        return true;
    };
    resolve(target).starts_with(resolve(dir))
}

/// Settings per directory, with every config file loaded once.
#[derive(Debug)]
pub struct Resolver {
    cwd: PathBuf,
    user: Option<ConfigFile>,
    explicit: Option<ConfigFile>,
    /// The workspace folders, absolute and normalized.
    folders: Vec<PathBuf>,
    cache: HashMap<Governs, Result<Rc<Settings>, ConfigError>>,
    /// Every config read or looked for, with the text it had; `None` for
    /// one that wasn't there.
    read: BTreeMap<PathBuf, Option<String>>,
}

/// What decides the settings of a directory.
#[derive(Debug, PartialEq, Eq, Hash)]
enum Governs {
    /// The project config (or the explicit config) at this path.
    Config(PathBuf),
    /// No config: the settings of this root.
    Root(PathBuf),
}

impl Resolver {
    /// Load the user config at `user` (when the file exists) and the
    /// explicit config at `explicit` (which must exist). The explicit
    /// config's relative paths, and the root its patterns are anchored at,
    /// are the cwd rather than its own directory.
    ///
    /// # Errors
    ///
    /// Either file can't be read or isn't a valid config.
    pub fn new(
        cwd: PathBuf,
        user: Option<PathBuf>,
        explicit: Option<PathBuf>,
    ) -> Result<Resolver, ConfigError> {
        let mut read = BTreeMap::new();
        // Read before it is parsed: a change in between is one more to find.
        if let Some(path) = &user {
            read.insert(path.clone(), std::fs::read_to_string(path).ok());
        }
        let user = match user.filter(|p| p.is_file()) {
            Some(path) => Some(load_config(&path)?),
            None => None,
        };
        let explicit = match explicit {
            Some(path) => Some(load_config_relative_to(&cwd.join(path), &cwd)?),
            None => None,
        };
        Ok(Resolver {
            cwd,
            user,
            explicit,
            folders: Vec::new(),
            cache: HashMap::new(),
            read,
        })
    }

    /// Make `folders` (absolute, normalized) roots: a directory with no
    /// project config gets the innermost folder that holds it as the root
    /// of its settings, else the cwd. A project config still wins.
    #[must_use]
    pub fn with_folders(mut self, folders: Vec<PathBuf>) -> Resolver {
        self.folders = folders
            .into_iter()
            .map(|folder| normalize(&folder))
            .collect();
        self
    }

    /// Every config file read or looked for so far, with the text it had;
    /// `None` for one that wasn't there. A change to any of them may give
    /// other settings.
    #[must_use]
    pub fn read_files(&self) -> &BTreeMap<PathBuf, Option<String>> {
        &self.read
    }

    /// Notes the project configs looked for from `dir` upwards.
    fn note(&mut self, dir: &Path) {
        for at in dir.ancestors() {
            let path = at.join(CONFIG_NAME);
            let found = self
                .read
                .entry(path)
                .or_insert_with_key(|path| std::fs::read_to_string(path).ok());
            if found.is_some() {
                return;
            }
        }
    }

    /// The root of a directory with no project config: the innermost
    /// folder that holds it, else the cwd. `dir` is absolute and
    /// normalized.
    fn root_of(&self, dir: &Path) -> &Path {
        self.folders
            .iter()
            .filter(|folder| dir.starts_with(folder))
            .max_by_key(|folder| folder.components().count())
            .unwrap_or(&self.cwd)
    }

    /// The settings of the files in `dir` (relative to the cwd or
    /// absolute): the explicit config if there is one, else the nearest
    /// project config, on top of the user config. A nearest project
    /// config's `tclsh` is ignored unless it is `tclsh` or `tclshX.Y`.
    ///
    /// # Errors
    ///
    /// The nearest project config can't be read or isn't a valid config.
    pub fn settings_for(&mut self, dir: &Path) -> Result<Rc<Settings>, ConfigError> {
        if self.explicit.is_none() {
            let dir = normalize(&self.cwd.join(dir));
            self.note(&dir);
        }
        let user = self.user.as_ref();
        if let Some(explicit) = &self.explicit {
            let key = Governs::Config(explicit.path.clone());
            let cwd = &self.cwd;
            return self
                .cache
                .entry(key)
                .or_insert_with(|| Ok(Rc::new(Settings::merge(user, Some(explicit), cwd))))
                .clone();
        }
        let dir = normalize(&self.cwd.join(dir));
        let project = find_project_config(&dir);
        let root = self.root_of(&dir).to_owned();
        let key = match &project {
            Some(path) => Governs::Config(path.clone()),
            None => Governs::Root(root.clone()),
        };
        if let Some(cached) = self.cache.get(&key) {
            return cached.clone();
        }
        let settings = match &project {
            Some(path) => load_config(path).map(|mut p| {
                let ignored = drop_tclsh_path(&mut p);
                let mut settings = Settings::merge(user, Some(&p), &self.cwd);
                settings.ignored_tclsh = ignored.then(|| p.path.clone());
                Rc::new(settings)
            }),
            None => Ok(Rc::new(Settings::merge(user, None, &root))),
        };
        self.cache.insert(key, settings.clone());
        settings
    }
}

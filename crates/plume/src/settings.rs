//! Per-file settings: the config that governs each file, and the
//! signature registry its settings ask for.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use plume_analysis::normalize_path;
use plume_config::{Resolver, Settings, user_config_path};
use plume_signatures::{Registry, SignatureError};

use crate::cache::signatures_hash;
use crate::gitignore::Gitignores;
use crate::host::{INTERPRETER_RETRY, default_auto_path};
use crate::input::InputArgs;

/// Where the user config is, or would be, as the environment says.
pub fn user_config_file() -> Option<PathBuf> {
    user_config_path(
        std::env::var_os("XDG_CONFIG_HOME").as_deref(),
        std::env::var_os("HOME").as_deref(),
    )
}

/// Configuration state shared by every file of one run.
pub struct Session {
    /// The first workspace folder, else `process_cwd`.
    cwd: PathBuf,
    /// The directory the process runs in, which is the cwd when there is
    /// no folder.
    process_cwd: PathBuf,
    /// The workspace folders, absolute and normalized: the root of a file
    /// with no project config is the innermost one that holds it.
    folders: Vec<PathBuf>,
    /// The user config, which exists or doesn't; read again by
    /// [`Session::reload`].
    user: Option<PathBuf>,
    /// The `--config` file.
    explicit: Option<PathBuf>,
    resolver: Resolver,
    /// By signature file list: the config's, then `--signatures`. Shared
    /// as `Arc` so a workspace can hold them.
    registries: HashMap<Vec<PathBuf>, Loaded>,
    cli_signatures: Vec<PathBuf>,
    /// What each interpreter said when it was last asked for its
    /// `auto_path`, by its `tclsh` setting.
    auto_paths: HashMap<String, Asked>,
    /// The `.gitignore` files read; forgotten by [`Session::reload`].
    gitignores: Gitignores,
    /// The signature files of a list that didn't load, with their texts;
    /// forgotten by [`Session::reload`].
    failed: BTreeMap<PathBuf, Option<String>>,
}

/// What a [`Session`] read or looked for on disk.
#[derive(Debug, Default, Clone)]
pub struct Probes {
    /// Configs, `.gitignore` and signature files, with their texts; `None`
    /// for one that wasn't there.
    pub files: BTreeMap<PathBuf, Option<String>>,
    /// The `.git` entries, with whether they were there.
    pub exists: BTreeMap<PathBuf, bool>,
}

impl Probes {
    /// Adds what `other` has and this one doesn't: the older answer is the
    /// one something was built from.
    pub fn add(&mut self, other: Probes) {
        for (path, text) in other.files {
            self.files.entry(path).or_insert(text);
        }
        for (path, there) in other.exists {
            self.exists.entry(path).or_insert(there);
        }
    }
}

/// A registry and the text of the signature files it was loaded from.
struct Loaded {
    registry: Arc<Registry>,
    files: Vec<(PathBuf, String)>,
    /// [`signatures_hash`] of their texts.
    hash: u64,
}

/// An interpreter's answer.
struct Asked {
    /// Its `auto_path`; `None` when it failed.
    dirs: Option<Vec<PathBuf>>,
    at: Instant,
}

impl Session {
    /// Load the user config, the `--config` file if any, and the
    /// `--signatures` files: an error in any of them fails the whole run.
    pub fn new(input: &InputArgs) -> Result<Session, String> {
        let cwd = std::env::current_dir().map_err(|e| format!("current directory: {e}"))?;
        Session::in_dir(cwd, input)
    }

    /// [`Session::new`] with `cwd`, an absolute path, as the current
    /// directory: relative paths are read against it, and it is the root
    /// of a file with no project config. The language server's is its
    /// workspace folder, not the directory the process runs in.
    pub fn in_dir(cwd: PathBuf, input: &InputArgs) -> Result<Session, String> {
        Session::with_user(cwd, user_config_file(), input)
    }

    /// [`Session::in_dir`] with the user config at `user` (when the file
    /// exists) instead of the one the environment names.
    pub fn with_user(
        cwd: PathBuf,
        user: Option<PathBuf>,
        input: &InputArgs,
    ) -> Result<Session, String> {
        let resolver = Resolver::new(cwd.clone(), user.clone(), input.config.clone())
            .map_err(|e| e.to_string())?;
        let mut session = Session {
            process_cwd: std::env::current_dir().unwrap_or_else(|_| cwd.clone()),
            cwd,
            folders: Vec::new(),
            user,
            explicit: input.config.clone(),
            resolver,
            registries: HashMap::new(),
            cli_signatures: input.signatures.clone(),
            auto_paths: HashMap::new(),
            gitignores: Gitignores::default(),
            failed: BTreeMap::new(),
        };
        // The registry of settings without signature files; the configs'
        // own signature files load when a file asks for them.
        session.registry_for_files(Vec::new())?;
        Ok(session)
    }

    /// Read every config again, as a new `plume check` would: the user
    /// config and, as files are asked for, each project `plume.toml`. A
    /// registry is kept while the signature files it loaded hold the text
    /// they held, and the interpreters' answers are kept.
    ///
    /// # Errors
    ///
    /// The user config is broken; nothing changes then.
    pub fn reload(&mut self) -> Result<(), String> {
        let resolver = Resolver::new(self.cwd.clone(), self.user.clone(), self.explicit.clone())
            .map_err(|e| e.to_string())?
            .with_folders(self.folders.clone());
        self.resolver = resolver;
        self.gitignores = Gitignores::default();
        self.failed.clear();
        self.registries.retain(|_, loaded| {
            loaded
                .files
                .iter()
                .all(|(path, text)| std::fs::read_to_string(path).is_ok_and(|now| now == *text))
        });
        Ok(())
    }

    /// Make `folders` (absolute) the workspace folders: a file with no
    /// project config has the innermost one that holds it as its root, and
    /// the first is the cwd, else the process's directory. They are kept
    /// across [`Session::reload`]. The configs are read again now; a broken
    /// one is reported by the next reload.
    pub fn set_folders(&mut self, folders: &[PathBuf]) {
        self.cwd = folders.first().unwrap_or(&self.process_cwd).clone();
        self.folders = folders.iter().map(|f| normalize_path(f)).collect();
        let _ = self.reload();
    }

    /// What the `.gitignore` files ignore.
    pub fn gitignores(&mut self) -> &mut Gitignores {
        &mut self.gitignores
    }

    /// What the session read or looked for since the last reload, and the
    /// signature files of the registries it holds.
    pub fn probes(&self) -> Probes {
        let mut probes = Probes {
            files: self.failed.clone(),
            exists: self.gitignores.looked().clone(),
        };
        let loaded = self.registries.values().flat_map(|l| &l.files);
        probes
            .files
            .extend(loaded.map(|(path, text)| (path.clone(), Some(text.clone()))));
        probes.files.extend(self.resolver.read_files().clone());
        probes.files.extend(self.gitignores.read().clone());
        probes
    }

    /// The interpreters that failed and are due to be asked again at `now`.
    pub fn due_interpreters(&self, now: Instant) -> Vec<String> {
        let due = |asked: &Asked| {
            asked.dirs.is_none() && now.saturating_duration_since(asked.at) >= INTERPRETER_RETRY
        };
        self.auto_paths
            .iter()
            .filter(|(_, asked)| due(asked))
            .map(|(tclsh, _)| tclsh.clone())
            .collect()
    }

    /// Keeps what the interpreter `tclsh` answered at `at`.
    pub fn answered(&mut self, tclsh: String, dirs: Option<Vec<PathBuf>>, at: Instant) {
        self.auto_paths.insert(tclsh, Asked { dirs, at });
    }

    /// `path` (relative to the cwd or absolute) as an absolute path.
    pub fn absolute(&self, path: &Path) -> PathBuf {
        self.cwd.join(path)
    }

    /// The current directory.
    pub fn cwd(&self) -> &Path {
        &self.cwd
    }

    /// The settings of the files in `dir`.
    pub fn settings_for_dir(&mut self, dir: &Path) -> Result<Rc<Settings>, String> {
        let dir = if dir.as_os_str().is_empty() {
            Path::new(".")
        } else {
            dir
        };
        self.resolver.settings_for(dir).map_err(|e| e.to_string())
    }

    /// The settings of `file`, from its directory.
    pub fn settings_for(&mut self, file: &Path) -> Result<Rc<Settings>, String> {
        self.settings_for_dir(file.parent().unwrap_or(Path::new(".")))
    }

    /// The bundled signatures, then the config's `signatures`, then the
    /// `--signatures` files.
    pub fn registry_for(&mut self, settings: &Settings) -> Result<Arc<Registry>, String> {
        self.registry_for_files(settings.signatures.clone())
    }

    /// The registry of settings without signature files: the bundled
    /// signatures and the `--signatures` files, which [`Session::new`]
    /// loaded.
    pub fn base_registry(&mut self) -> Arc<Registry> {
        self.registry_for_files(Vec::new())
            .unwrap_or_else(|_| Arc::new(Registry::bundled()))
    }

    /// The [`signatures_hash`] of the files `registry` was loaded from, when
    /// it is one of this session's.
    pub fn signatures_of(&self, registry: &Arc<Registry>) -> Option<u64> {
        self.registries
            .values()
            .find(|loaded| Arc::ptr_eq(&loaded.registry, registry))
            .map(|loaded| loaded.hash)
    }

    /// The default `auto_path` of the interpreter `tclsh`, which is asked
    /// once per session: a server asks on every pass. One that failed (it
    /// isn't there, or took too long) gives nothing, and is asked again
    /// once [`INTERPRETER_RETRY`] has passed: a failure that is over (a
    /// cold network disk) must not hide the installed packages until the
    /// server restarts, and one that lasts must not cost its two seconds
    /// on every pass. A relative `tclsh` is read against the session's
    /// current directory.
    pub fn auto_path(&mut self, tclsh: &str) -> Vec<PathBuf> {
        self.auto_path_at(tclsh, Instant::now())
    }

    /// [`Session::auto_path`] when the time is `now`.
    pub fn auto_path_at(&mut self, tclsh: &str, now: Instant) -> Vec<PathBuf> {
        match self.auto_paths.get(tclsh) {
            Some(Asked {
                dirs: Some(dirs), ..
            }) => return dirs.clone(),
            Some(Asked { dirs: None, at })
                if now.saturating_duration_since(*at) < INTERPRETER_RETRY =>
            {
                return Vec::new();
            }
            _ => {}
        }
        let dirs = default_auto_path(tclsh, &self.cwd);
        let asked = Asked {
            dirs: dirs.clone(),
            at: now,
        };
        self.auto_paths.insert(tclsh.to_owned(), asked);
        dirs.unwrap_or_default()
    }

    /// The bundled signatures, then `files`, then the `--signatures` files.
    fn registry_for_files(&mut self, mut files: Vec<PathBuf>) -> Result<Arc<Registry>, String> {
        files.extend(self.cli_signatures.iter().cloned());
        if let Some(loaded) = self.registries.get(&files) {
            return Ok(loaded.registry.clone());
        }
        let mut registry = Registry::bundled();
        let mut texts = Vec::new();
        for file in &files {
            let origin = file.display().to_string();
            let added = std::fs::read_to_string(file)
                .map_err(|e| {
                    SignatureError {
                        origin: origin.clone(),
                        line: None,
                        message: e.to_string(),
                    }
                    .to_string()
                })
                .and_then(|text| {
                    registry
                        .add_toml(&text, &origin)
                        .map_err(|e| e.to_string())?;
                    Ok(text)
                });
            match added {
                Ok(text) => texts.push((file.clone(), text)),
                Err(e) => {
                    for file in &files {
                        let text = std::fs::read_to_string(file).ok();
                        self.failed.insert(file.clone(), text);
                    }
                    return Err(e);
                }
            }
        }
        let registry = Arc::new(registry);
        let hash = signatures_hash(texts.iter().map(|(_, text)| text.as_str()));
        self.registries.insert(
            files,
            Loaded {
                registry: registry.clone(),
                files: texts,
                hash,
            },
        );
        Ok(registry)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIG: &str = "[[command]]\nname = \"mycmd\"\nargs = [{ name = \"a\" }]\n";
    const SIG_TWO: &str =
        "[[command]]\nname = \"mycmd\"\nargs = [{ name = \"a\" }, { name = \"b\" }]\n";

    fn session(dir: &Path) -> Session {
        Session::with_user(dir.to_owned(), None, &InputArgs::default()).unwrap()
    }

    #[test]
    fn a_registry_is_kept_while_its_signature_files_are_unchanged() {
        let dir = tempfile::tempdir().unwrap();
        let sig = dir.path().join("sigs.toml");
        std::fs::write(&sig, SIG).unwrap();
        let mut session = session(dir.path());
        let first = session.registry_for_files(vec![sig.clone()]).unwrap();
        let base = session.base_registry();
        session.reload().unwrap();
        let again = session.registry_for_files(vec![sig.clone()]).unwrap();
        assert!(Arc::ptr_eq(&first, &again));
        assert!(Arc::ptr_eq(&base, &session.base_registry()));
        // A file with the same text written again is the same registry.
        std::fs::write(&sig, SIG).unwrap();
        session.reload().unwrap();
        let again = session.registry_for_files(vec![sig.clone()]).unwrap();
        assert!(Arc::ptr_eq(&first, &again));
        // A changed file gives a new one, which has the new text.
        std::fs::write(&sig, SIG_TWO).unwrap();
        session.reload().unwrap();
        let changed = session.registry_for_files(vec![sig.clone()]).unwrap();
        assert!(!Arc::ptr_eq(&first, &changed));
        assert_ne!(
            format!("{:?}", first.get("mycmd")),
            format!("{:?}", changed.get("mycmd"))
        );
        // And a file that is gone is an error, not a stale registry.
        std::fs::remove_file(&sig).unwrap();
        session.reload().unwrap();
        assert!(session.registry_for_files(vec![sig]).is_err());
    }

    #[test]
    fn a_changed_project_config_gives_new_settings_after_a_reload() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("plume.toml");
        std::fs::write(&config, "line-length = 50\n").unwrap();
        let mut session = session(dir.path());
        let file = dir.path().join("a.tcl");
        assert_eq!(session.settings_for(&file).unwrap().line_length, 50);
        // Not before the reload: a pass reads the config once.
        std::fs::write(&config, "line-length = 60\n").unwrap();
        assert_eq!(session.settings_for(&file).unwrap().line_length, 50);
        session.reload().unwrap();
        assert_eq!(session.settings_for(&file).unwrap().line_length, 60);
        // A broken one is an error for its files, and a repaired one is read.
        std::fs::write(&config, "line-lenght = 1\n").unwrap();
        session.reload().unwrap();
        assert!(session.settings_for(&file).is_err());
        std::fs::write(&config, "line-length = 70\n").unwrap();
        session.reload().unwrap();
        assert_eq!(session.settings_for(&file).unwrap().line_length, 70);
        // A deleted one gives the settings of no project config.
        std::fs::remove_file(&config).unwrap();
        session.reload().unwrap();
        assert_eq!(session.settings_for(&file).unwrap().line_length, 100);
    }

    #[test]
    fn a_broken_user_config_fails_the_reload_and_changes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let user = dir.path().join("user.toml");
        std::fs::write(&user, "line-length = 40\n").unwrap();
        let mut session = Session::with_user(
            dir.path().to_owned(),
            Some(user.clone()),
            &InputArgs::default(),
        )
        .unwrap();
        let file = dir.path().join("a.tcl");
        assert_eq!(session.settings_for(&file).unwrap().line_length, 40);
        std::fs::write(&user, "line-lenght = 1\n").unwrap();
        let error = session.reload().unwrap_err();
        assert!(error.contains("unknown key \"line-lenght\""), "{error}");
        assert_eq!(session.settings_for(&file).unwrap().line_length, 40);
        std::fs::write(&user, "line-length = 45\n").unwrap();
        session.reload().unwrap();
        assert_eq!(session.settings_for(&file).unwrap().line_length, 45);
    }
}

//! The workspace's view of the file system, and the one process plume
//! starts: the Tcl interpreter that reports its default `auto_path`.

use std::collections::{BTreeMap, HashMap};
use std::ffi::OsString;
use std::fs::{Metadata, ReadDir};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use plume_analysis::{FileSummary, Source, WorkspaceHost, normalize_path};
use plume_signatures::Registry;
use plume_syntax::split_list;
use walkdir::WalkDir;

use crate::cache::Store;
use crate::settings::Session;

/// How long the interpreter may take to report its `auto_path`.
const INTERPRETER_TIMEOUT: Duration = Duration::from_secs(2);

/// How long a session waits before it asks again an interpreter that
/// failed: the language server builds a workspace after every edit, and an
/// interpreter that hangs costs [`INTERPRETER_TIMEOUT`] each time.
pub const INTERPRETER_RETRY: Duration = Duration::from_secs(30);

/// The most output read from the interpreter: more is malformed.
const INTERPRETER_OUTPUT_CAP: u64 = 1 << 20;

/// A [`WorkspaceHost`] over the file system, with the text of some files
/// replaced (stdin with `--stdin-filename`; the open documents
/// of the language server).
pub struct FsHost<'a> {
    pub session: &'a mut Session,
    /// By absolute, normalized path, the text that replaces the file there,
    /// which need not exist.
    pub overlays: &'a BTreeMap<PathBuf, String>,
    /// By absolute, normalized path, the bytes `check` has read of the
    /// files it checks: they aren't read again, so that the workspace holds
    /// the text whose positions are reported.
    pub already_read: &'a HashMap<PathBuf, &'a [u8]>,
    /// The workspace roots, whose settings name the interpreters.
    pub roots: Vec<PathBuf>,
    /// The summaries on disk, for a run that keeps some.
    pub store: Option<&'a mut Store>,
    /// Where the answers about files and directories are noted, for the
    /// language server to ask again.
    pub answers: Option<&'a mut Answers>,
}

/// [`WorkspaceHost::files_below`] one entry at a time, so that the language
/// server can stop between two.
pub struct Descent {
    top: PathBuf,
    walker: Box<dyn Iterator<Item = walkdir::Result<walkdir::DirEntry>>>,
    files: Vec<PathBuf>,
    complete: bool,
}

impl Descent {
    pub fn new(top: &Path) -> Descent {
        let walker = WalkDir::new(top).into_iter().filter_entry(|entry| {
            entry.depth() == 0 || !entry.file_name().to_string_lossy().starts_with('.')
        });
        Descent {
            top: top.to_owned(),
            walker: Box::new(walker),
            files: Vec::new(),
            complete: true,
        }
    }

    /// Reads one entry; `false` when there is none left.
    pub fn step(&mut self) -> bool {
        match self.walker.next() {
            Some(Ok(entry)) if entry.path().is_file() => self.files.push(entry.into_path()),
            Some(Ok(_)) => {}
            // A path that isn't there holds nothing.
            Some(Err(error)) => self.complete &= error.io_error().is_some_and(absent),
            None => return false,
        }
        true
    }

    /// The files, with the open documents among them, and whether all of
    /// the tree could be listed.
    pub fn finish(mut self, overlays: &BTreeMap<PathBuf, String>) -> (Vec<PathBuf>, bool) {
        let open: Vec<PathBuf> = overlays
            .keys()
            .filter(|at| at.starts_with(&self.top) && !self.files.contains(at))
            .cloned()
            .collect();
        self.files.extend(open);
        self.files.sort();
        (self.files, self.complete)
    }
}

/// What a build asked about files and directories, and what it was told.
#[derive(Debug, Default, Clone)]
pub struct Answers(pub BTreeMap<(Question, PathBuf), Answer>);

/// What can be asked of a path.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Question {
    IsFile,
    List,
    Below,
    Real,
}

/// What a [`Question`] got.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    Is(bool),
    Listed(Option<Vec<PathBuf>>),
    Below(Vec<PathBuf>, bool),
    Real(Option<PathBuf>),
}

impl FsHost<'_> {
    fn overlay_text(&self, path: &Path) -> Option<&str> {
        self.overlays.get(path).map(String::as_str)
    }

    /// The answer to `question` about `path` as it is now.
    pub fn ask(&mut self, question: Question, path: &Path) -> Answer {
        match question {
            Question::IsFile => Answer::Is(
                self.overlay_text(path).is_some() || may_be_file(std::fs::metadata(path)),
            ),
            Question::List => Answer::Listed(self.listed(path)),
            Question::Below => {
                let (files, complete) = self.below(path);
                Answer::Below(files, complete)
            }
            Question::Real => Answer::Real(std::fs::canonicalize(path).ok()),
        }
    }

    /// Notes the answer to `question`; the first one for a path stays.
    fn note(&mut self, question: Question, path: &Path, answer: impl FnOnce() -> Answer) {
        if let Some(answers) = &mut self.answers {
            answers
                .0
                .entry((question, path.to_owned()))
                .or_insert_with(answer);
        }
    }

    /// [`WorkspaceHost::list_dir`].
    fn listed(&self, path: &Path) -> Option<Vec<PathBuf>> {
        let mut children = listing(std::fs::read_dir(path))?;
        for at in self.overlays.keys() {
            if at.parent() == Some(path) && !children.contains(at) {
                children.push(at.clone());
            }
        }
        children.sort();
        Some(children)
    }

    /// [`WorkspaceHost::files_below`].
    fn below(&self, path: &Path) -> (Vec<PathBuf>, bool) {
        let mut descent = Descent::new(path);
        while descent.step() {}
        descent.finish(self.overlays)
    }
}

impl WorkspaceHost for FsHost<'_> {
    fn read(&mut self, path: &Path) -> Option<String> {
        if let Some(text) = self.overlay_text(path) {
            return Some(text.to_owned());
        }
        if let Some(bytes) = self.already_read.get(path) {
            return Some(String::from_utf8_lossy(bytes).into_owned());
        }
        // A device or FIFO may be sourced, but reading one may never end:
        // it counts as existing but unreadable.
        if !std::fs::metadata(path).ok()?.is_file() {
            return None;
        }
        let bytes = std::fs::read(path).ok()?;
        Some(String::from_utf8_lossy(&bytes).into_owned())
    }

    fn is_file(&mut self, path: &Path) -> bool {
        let is = self.overlay_text(path).is_some() || may_be_file(std::fs::metadata(path));
        self.note(Question::IsFile, path, || Answer::Is(is));
        is
    }

    fn list_dir(&mut self, path: &Path) -> Option<Vec<PathBuf>> {
        let children = self.listed(path);
        self.note(Question::List, path, || Answer::Listed(children.clone()));
        children
    }

    fn files_below(&mut self, path: &Path) -> (Vec<PathBuf>, bool) {
        let (files, complete) = self.below(path);
        self.note(Question::Below, path, || {
            Answer::Below(files.clone(), complete)
        });
        (files, complete)
    }

    fn real_path(&mut self, path: &Path) -> Option<PathBuf> {
        let real = std::fs::canonicalize(path).ok();
        self.note(Question::Real, path, || Answer::Real(real.clone()));
        real
    }

    fn registry(&mut self, path: &Path) -> Arc<Registry> {
        let registry = self
            .session
            .settings_for(path)
            .and_then(|settings| self.session.registry_for(&settings));
        match registry {
            Ok(registry) => registry,
            Err(_) => self.session.base_registry(),
        }
    }

    /// The `[project.env]` of the file's settings; empty when its config is
    /// broken.
    fn env(&mut self, path: &Path) -> Arc<BTreeMap<String, String>> {
        self.session
            .settings_for(path)
            .map(|settings| Arc::clone(&settings.env))
            .unwrap_or_default()
    }

    /// The `auto_path` of each distinct interpreter the roots' settings
    /// name, run once each per session, in root order, concatenated.
    fn default_auto_path(&mut self) -> Vec<PathBuf> {
        let mut interpreters: Vec<String> = Vec::new();
        for root in &self.roots {
            let Ok(settings) = self.session.settings_for_dir(root) else {
                continue;
            };
            if let Some(tclsh) = &settings.tclsh
                && !interpreters.contains(tclsh)
            {
                interpreters.push(tclsh.clone());
            }
        }
        let cwd = self.session.cwd().to_owned();
        let mut dirs = Vec::new();
        for tclsh in &interpreters {
            dirs.extend(self.session.auto_path(tclsh));
        }
        dirs.iter()
            .map(|dir| normalize_path(&cwd.join(dir)))
            .collect()
    }

    /// The text of an overlay isn't the file's, and nothing is kept of it.
    fn stored(&mut self, source: &Source<'_>) -> Option<FileSummary> {
        let store = self.store.as_mut()?;
        if self.overlays.contains_key(source.path) {
            return None;
        }
        store.find(source, self.session.signatures_of(source.registry)?)
    }

    fn store(&mut self, source: &Source<'_>, summary: &FileSummary) {
        if let Some(store) = &mut self.store
            && !self.overlays.contains_key(source.path)
            && let Some(signatures) = self.session.signatures_of(source.registry)
        {
            store.keep(source, signatures, summary);
        }
    }
}

/// Whether the error says the path isn't there: it, or a directory on the
/// way, is missing, or a part of the way is a file.
fn absent(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
    )
}

/// Whether the path with this metadata may be a file Tcl can `source`: it
/// exists and isn't a directory (a device such as `/dev/null` or a FIFO
/// counts), or the file system can't say (a directory plume may not search,
/// a symlink loop), so it counts as existing but unreadable.
fn may_be_file(metadata: io::Result<Metadata>) -> bool {
    match metadata {
        Ok(metadata) => !metadata.is_dir(),
        Err(error) => !absent(&error),
    }
}

/// The paths of a directory's entries: empty when it isn't there, `None`
/// when it can't be listed, in full.
fn listing(entries: io::Result<ReadDir>) -> Option<Vec<PathBuf>> {
    match entries {
        Ok(entries) => entries
            .map(|entry| entry.map(|entry| entry.path()))
            .collect::<io::Result<_>>()
            .ok(),
        Err(error) if absent(&error) => Some(Vec::new()),
        Err(_) => None,
    }
}

/// The program `tclsh` names, found as the shell would: a value with a `/`
/// as given, from `cwd` (the session's, which is plume's own in the CLI),
/// else the first executable file of that name in a `PATH` directory. A
/// relative `PATH` entry (an empty one is `.`) is read from plume's own
/// current directory, as the system reads it for any program: in the
/// language server the session's is the folder the editor opened, and
/// opening a folder must not run the `tclsh` that lies in it. Looking it
/// up here keeps the search where it was before the interpreter got the
/// temp directory as its cwd: with `.` on `PATH`, `Command` would find a
/// `tclsh` planted in the (shared) temp directory.
fn find_program(tclsh: &str, cwd: &Path, path: Option<OsString>) -> Option<PathBuf> {
    if tclsh.is_empty() {
        return None;
    }
    if tclsh.contains('/') {
        return Some(cwd.join(tclsh));
    }
    // Elsewhere the search also tries extensions (`PATHEXT`): leave it to
    // the system.
    if !cfg!(unix) {
        return Some(PathBuf::from(tclsh));
    }
    // Without `PATH`, the system looks here.
    let path = path.unwrap_or_else(|| "/bin:/usr/bin".into());
    let here = std::env::current_dir().ok();
    std::env::split_paths(&path)
        .filter_map(|dir| {
            if dir.is_absolute() {
                Some(dir.join(tclsh))
            } else {
                Some(here.as_ref()?.join(dir).join(tclsh))
            }
        })
        .find(|candidate| is_executable(candidate))
}

/// Whether `path` is a file plume may run.
fn is_executable(path: &Path) -> bool {
    let Ok(metadata) = std::fs::metadata(path) else {
        return false;
    };
    #[cfg(unix)]
    let runnable = {
        use std::os::unix::fs::PermissionsExt;
        metadata.permissions().mode() & 0o111 != 0
    };
    #[cfg(not(unix))]
    let runnable = true;
    metadata.is_file() && runnable
}

/// The default `auto_path` of the interpreter `tclsh`, looked up from
/// `cwd`: it runs with no
/// arguments, in the system temp directory (so a command that reads files
/// of its cwd finds none of the repository's), and reads `puts $auto_path`
/// and `exit` from stdin (a non-interactive `tclsh` reads no `.tclshrc`),
/// for at most two seconds. Any failure (not found, a non-zero exit, a
/// timeout, more than 1 MiB of output, output that isn't a Tcl list) is
/// `None`, silently.
pub fn default_auto_path(tclsh: &str, cwd: &Path) -> Option<Vec<PathBuf>> {
    let program = find_program(tclsh, cwd, std::env::var_os("PATH"))?;
    let mut child = Command::new(program)
        .current_dir(std::env::temp_dir())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    // Dropping stdin closes it, so a reader that waits for the end of input
    // finishes too.
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(b"puts $auto_path\nexit\n");
    }
    // Read stdout aside, so a full pipe can't stall the interpreter, and
    // so a process that keeps the pipe open can't stall plume.
    let (sender, receiver) = mpsc::channel();
    // Past the cap the pipe closes, which stops a writer that never ends.
    if let Some(stdout) = child.stdout.take() {
        std::thread::spawn(move || {
            let mut out = Vec::new();
            let _ = stdout
                .take(INTERPRETER_OUTPUT_CAP + 1)
                .read_to_end(&mut out);
            let _ = sender.send(out);
        });
    }
    let deadline = Instant::now() + INTERPRETER_TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(5));
            }
            _ => break None,
        }
    };
    if !status.is_some_and(|s| s.success()) {
        let _ = child.kill();
        let _ = child.wait();
        return None;
    }
    let remaining = deadline.saturating_duration_since(Instant::now());
    let out = receiver
        .recv_timeout(remaining.max(Duration::from_millis(100)))
        .ok()?;
    if out.len() as u64 > INTERPRETER_OUTPUT_CAP {
        return None;
    }
    let dirs = split_list(String::from_utf8_lossy(&out).trim())?;
    Some(
        dirs.into_iter()
            .filter(|dir| !dir.is_empty())
            .map(PathBuf::from)
            .collect(),
    )
}

#[cfg(all(test, unix))]
#[path = "../tests/common/mod.rs"]
mod common;

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    use super::common::quoted;
    use super::*;

    /// An executable script at `dir/name`, and its path.
    #[cfg(unix)]
    fn script(dir: &Path, name: &str, text: &str) -> String {
        let path = dir.join(name);
        super::common::executable(&path, text);
        path.to_string_lossy().into_owned()
    }

    /// A session in `cwd` with no user config: the developer's own must
    /// not reach the tests.
    fn session_in(cwd: &Path) -> Session {
        Session::with_user(cwd.to_owned(), None, &crate::input::InputArgs::default()).unwrap()
    }

    /// A host over the file system with no overlay.
    fn with_host(f: impl FnOnce(&mut FsHost)) {
        let mut session = session_in(&std::env::current_dir().unwrap());
        let mut host = FsHost {
            session: &mut session,
            overlays: &BTreeMap::new(),
            already_read: &HashMap::new(),
            roots: Vec::new(),
            store: None,
            answers: None,
        };
        f(&mut host);
    }

    /// Only a path that is missing (or below a file) isn't a
    /// file; one the file system can't answer for (a directory plume may
    /// not search, a symlink loop) may be one.
    #[cfg(unix)]
    #[test]
    fn paths_plume_cannot_check_may_be_files() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        std::fs::write(d.join("f.tcl"), "").unwrap();
        std::os::unix::fs::symlink("loop", d.join("loop")).unwrap();
        with_host(|host| {
            assert!(host.is_file(&d.join("f.tcl")));
            assert!(!host.is_file(d));
            assert!(!host.is_file(&d.join("gone.tcl")));
            assert!(!host.is_file(&d.join("gone/x.tcl")));
            assert!(!host.is_file(&d.join("f.tcl/x.tcl")));
            assert!(host.is_file(&d.join("loop/x.tcl")));
            // Anything but a directory may be sourced: tclsh 8.6.14 runs
            // `source /dev/null`.
            assert!(host.is_file(Path::new("/dev/null")));
            assert_eq!(host.read(Path::new("/dev/null")), None);
        });
        let error = |kind| Err(std::io::Error::from(kind));
        assert!(may_be_file(error(std::io::ErrorKind::PermissionDenied)));
        assert!(!may_be_file(error(std::io::ErrorKind::NotFound)));
        assert!(!may_be_file(error(std::io::ErrorKind::NotADirectory)));
    }

    /// A directory plume can't list is `None`, not empty.
    #[cfg(unix)]
    #[test]
    fn directories_plume_cannot_list_are_not_empty() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        std::fs::write(d.join("f.tcl"), "").unwrap();
        std::os::unix::fs::symlink("loop", d.join("loop")).unwrap();
        with_host(|host| {
            assert_eq!(
                host.list_dir(d),
                Some(vec![d.join("f.tcl"), d.join("loop")])
            );
            assert_eq!(host.list_dir(&d.join("gone")), Some(Vec::new()));
            assert_eq!(host.list_dir(&d.join("f.tcl")), Some(Vec::new()));
            assert_eq!(host.list_dir(&d.join("loop")), None);
            assert_eq!(host.list_dir(&d.join("loop/sub")), None);
        });
        let error = |kind| Err(std::io::Error::from(kind));
        assert_eq!(listing(error(std::io::ErrorKind::PermissionDenied)), None);
        assert_eq!(
            listing(error(std::io::ErrorKind::NotFound)),
            Some(Vec::new())
        );
    }

    /// The `auto_path` of `tclsh`, looked up from the process's cwd; `None`
    /// when it fails.
    fn auto_path_of(tclsh: &str) -> Option<Vec<PathBuf>> {
        default_auto_path(tclsh, &std::env::current_dir().unwrap())
    }

    /// Every overlay replaces its file, and one that isn't on disk is
    /// listed in its directory beside the others.
    #[test]
    fn overlays_replace_and_add_files() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        std::fs::write(d.join("disk.tcl"), "disk").unwrap();
        std::fs::write(d.join("edited.tcl"), "saved").unwrap();
        let overlays: BTreeMap<PathBuf, String> = [
            (d.join("edited.tcl"), "unsaved".to_owned()),
            (d.join("new.tcl"), "new".to_owned()),
            (d.join("also-new.tcl"), "also".to_owned()),
        ]
        .into();
        let mut session = session_in(d);
        let mut host = FsHost {
            session: &mut session,
            overlays: &overlays,
            already_read: &HashMap::new(),
            roots: Vec::new(),
            store: None,
            answers: None,
        };
        assert_eq!(host.read(&d.join("disk.tcl")).as_deref(), Some("disk"));
        assert_eq!(host.read(&d.join("edited.tcl")).as_deref(), Some("unsaved"));
        assert_eq!(host.read(&d.join("new.tcl")).as_deref(), Some("new"));
        assert_eq!(host.read(&d.join("also-new.tcl")).as_deref(), Some("also"));
        assert_eq!(host.read(&d.join("gone.tcl")), None);
        assert!(host.is_file(&d.join("new.tcl")));
        assert!(host.is_file(&d.join("also-new.tcl")));
        assert!(host.is_file(&d.join("edited.tcl")));
        assert!(!host.is_file(&d.join("gone.tcl")));
        assert_eq!(
            host.list_dir(d),
            Some(vec![
                d.join("also-new.tcl"),
                d.join("disk.tcl"),
                d.join("edited.tcl"),
                d.join("new.tcl"),
            ])
        );
        // An overlay is listed only in its own directory.
        assert_eq!(host.list_dir(&d.join("sub")), Some(Vec::new()));
    }

    /// A file whose config or signature file is broken is read
    /// with the base registry, which has the signatures of the command line;
    /// a broken config gives no `[project.env]` either.
    #[test]
    fn a_broken_config_gives_the_base_registry() {
        let command = |name: &str| format!("[[command]]\nname = \"{name}\"\nargs = []\n");
        let project = |signatures: &str| {
            format!("[project]\nsignatures = [\"{signatures}\"]\nenv = {{ LIB = \"lib\" }}\n")
        };
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        for (name, text) in [
            ("cli.toml", command("cli_cmd")),
            ("good/plume.toml", project("sigs.toml")),
            ("good/sigs.toml", command("good_cmd")),
            ("config/plume.toml", project("sigs.toml") + "nonsense = 1\n"),
            ("config/sigs.toml", command("config_cmd")),
            ("syntax/plume.toml", project("sigs.toml")),
            ("syntax/sigs.toml", "[[command]\n".to_owned()),
            ("missing/plume.toml", project("sigs.toml")),
        ] {
            let path = d.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        let input = crate::input::InputArgs {
            signatures: vec![d.join("cli.toml")],
            ..Default::default()
        };
        let mut session = Session::with_user(d.to_owned(), None, &input).unwrap();
        let base = session.base_registry();
        assert!(base.get("cli_cmd").is_some());
        let mut host = FsHost {
            session: &mut session,
            overlays: &BTreeMap::new(),
            already_read: &HashMap::new(),
            roots: Vec::new(),
            store: None,
            answers: None,
        };
        let good = host.registry(&d.join("good/a.tcl"));
        assert!(good.get("good_cmd").is_some() && good.get("cli_cmd").is_some());
        for (broken, env) in [("config", 0), ("syntax", 1), ("missing", 1)] {
            let file = d.join(broken).join("a.tcl");
            assert!(Arc::ptr_eq(&host.registry(&file), &base), "{broken}");
            assert_eq!(host.env(&file).len(), env, "{broken}");
        }
        assert_eq!(host.env(&d.join("good/a.tcl")).len(), 1);
    }

    /// A session asks each interpreter once, however many workspaces it
    /// builds, and finds a relative `tclsh` from its own cwd.
    #[cfg(unix)]
    #[test]
    fn a_session_runs_an_interpreter_once() {
        let project = tempfile::tempdir().unwrap();
        let tools = tempfile::tempdir().unwrap();
        let count = tools.path().join("count");
        let text = format!(
            "#!/bin/sh\n[ \"$1\" = --probe ] && exit 0\necho run >> {}\necho /a\n",
            quoted(count.display())
        );
        let tclsh = script(tools.path(), "tclsh8.6", &text);
        std::fs::write(
            project.path().join("plume.toml"),
            format!("[project]\ntclsh = \"{tclsh}\"\n"),
        )
        .unwrap();
        let mut session = session_in(project.path());
        for _ in 0..2 {
            let mut host = FsHost {
                session: &mut session,
                overlays: &BTreeMap::new(),
                already_read: &HashMap::new(),
                roots: vec![project.path().to_owned()],
                store: None,
                answers: None,
            };
            assert_eq!(host.default_auto_path(), [PathBuf::from("/a")]);
        }
        assert_eq!(std::fs::read_to_string(&count).unwrap(), "run\n");

        // The session's cwd, not the process's, is where `./tclsh8.6` is.
        let mut session = session_in(tools.path());
        assert_eq!(session.auto_path("./tclsh8.6"), [PathBuf::from("/a")]);
        assert_eq!(session.auto_path("./tclsh8.6"), [PathBuf::from("/a")]);
        assert_eq!(std::fs::read_to_string(&count).unwrap(), "run\nrun\n");
    }

    /// An interpreter that failed is asked again, though not at once; one
    /// that answered is not.
    #[cfg(unix)]
    #[test]
    fn a_session_asks_a_failed_interpreter_again_later() {
        let tools = tempfile::tempdir().unwrap();
        let (count, failed) = (tools.path().join("count"), tools.path().join("failed"));
        // It fails the first time it is asked.
        let text = format!(
            "#!/bin/sh\n[ \"$1\" = --probe ] && exit 0\necho run >> {count}\n\
             [ -e {failed} ] || {{ : > {failed}; exit 1; }}\necho /a\n",
            count = quoted(count.display()),
            failed = quoted(failed.display())
        );
        let tclsh = script(tools.path(), "tclsh8.6", &text);
        let mut session = session_in(tools.path());
        let start = Instant::now();
        assert_eq!(session.auto_path_at(&tclsh, start), [] as [PathBuf; 0]);
        let soon = start + INTERPRETER_RETRY / 2;
        assert_eq!(session.auto_path_at(&tclsh, soon), [] as [PathBuf; 0]);
        assert_eq!(std::fs::read_to_string(&count).unwrap(), "run\n");
        let later = start + INTERPRETER_RETRY;
        assert_eq!(session.auto_path_at(&tclsh, later), [PathBuf::from("/a")]);
        let much_later = later + 10 * INTERPRETER_RETRY;
        assert_eq!(
            session.auto_path_at(&tclsh, much_later),
            [PathBuf::from("/a")]
        );
        assert_eq!(std::fs::read_to_string(&count).unwrap(), "run\nrun\n");
    }

    #[test]
    fn interpreters_that_fail_give_nothing() {
        assert_eq!(auto_path_of("/nonexistent/tclsh"), None);
        assert_eq!(auto_path_of(""), None);
        // A directory isn't an interpreter.
        assert_eq!(auto_path_of("/"), None);
    }

    #[cfg(unix)]
    #[test]
    fn interpreter_output_is_a_tcl_list() {
        let dir = tempfile::tempdir().unwrap();
        // The script must have read its whole input: plume closes stdin.
        let good = script(
            dir.path(),
            "good",
            "#!/bin/sh\n[ \"$1\" = --probe ] && exit 0\nin=$(cat)\n[ \"$in\" = \"$(printf 'puts $auto_path\\nexit')\" ] || exit 3\necho '{/a b} /c'\n",
        );
        assert_eq!(
            auto_path_of(&good),
            Some(vec![PathBuf::from("/a b"), PathBuf::from("/c")])
        );
        // No directory at all is an answer.
        let empty = script(dir.path(), "empty", "#!/bin/sh\nexit 0\n");
        assert_eq!(auto_path_of(&empty), Some(Vec::new()));
        let failing = script(dir.path(), "failing", "#!/bin/sh\necho /a\nexit 1\n");
        assert_eq!(auto_path_of(&failing), None);
        let malformed = script(dir.path(), "malformed", "#!/bin/sh\necho '{/a'\n");
        assert_eq!(auto_path_of(&malformed), None);
        // Output past 1 MiB is malformed, however it ends.
        let long = script(
            dir.path(),
            "long",
            "#!/bin/sh\n[ \"$1\" = --probe ] && exit 0\nhead -c 1048577 /dev/zero | tr '\\0' a\n",
        );
        assert_eq!(auto_path_of(&long), None);
        let endless = script(
            dir.path(),
            "endless",
            "#!/bin/sh\n[ \"$1\" = --probe ] && exit 0\nexec yes /a\n",
        );
        let start = Instant::now();
        assert_eq!(auto_path_of(&endless), None);
        assert!(start.elapsed() < Duration::from_secs(10));
        // Just under the cap is read.
        let near = script(
            dir.path(),
            "near",
            "#!/bin/sh\n[ \"$1\" = --probe ] && exit 0\nprintf /\nhead -c 1048574 /dev/zero | tr '\\0' a\necho\n",
        );
        assert_eq!(auto_path_of(&near).map(|dirs| dirs.len()), Some(1));
    }

    #[cfg(unix)]
    #[test]
    fn slow_interpreters_are_stopped() {
        let dir = tempfile::tempdir().unwrap();
        let slow = script(
            dir.path(),
            "slow",
            "#!/bin/sh\n[ \"$1\" = --probe ] && exit 0\nexec sleep 30\n",
        );
        let start = Instant::now();
        assert_eq!(auto_path_of(&slow), None);
        let took = start.elapsed();
        assert!(
            took >= INTERPRETER_TIMEOUT && took < Duration::from_secs(10),
            "{took:?}"
        );
    }

    /// A file that changes on disk once `check` has read it is summarized
    /// from the text that was read, which its findings are placed in.
    #[test]
    fn a_checked_file_is_not_read_again() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.tcl");
        std::fs::write(&file, "proc first {} {}\n").unwrap();
        let bytes = std::fs::read(&file).unwrap();
        std::fs::write(&file, "proc second {} {}\n").unwrap();
        let mut session = session_in(dir.path());
        let mut host = FsHost {
            session: &mut session,
            overlays: &BTreeMap::new(),
            already_read: &HashMap::from([(file.clone(), bytes.as_slice())]),
            roots: Vec::new(),
            store: None,
            answers: None,
        };
        assert_eq!(host.read(&file).as_deref(), Some("proc first {} {}\n"));
    }

    #[cfg(unix)]
    #[test]
    fn without_path_the_system_directories_are_searched() {
        let cwd = Path::new("/nowhere");
        let found = find_program("sh", cwd, None);
        assert_eq!(found, Some(PathBuf::from("/bin/sh")));
        // A `PATH` that is set is the only one searched.
        assert_eq!(find_program("sh", cwd, Some(OsString::new())), None);
    }
}

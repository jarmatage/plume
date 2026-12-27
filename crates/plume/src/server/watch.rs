//! Asking the client to watch the files a check read, and deciding which
//! of the changes it reports are worth a check.
//!
//! The server never polls: where the client lets it register
//! `workspace/didChangeWatchedFiles`, a change on disk owes a check as an
//! edit does.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::uri::file_uri;

/// The id of the registration, which the server keeps up to date.
const ID: &str = "plume/watch";

/// The extensions of the files a check collects when no settings say.
const DEFAULT_EXTENSIONS: [&str; 4] = ["tcl", "tm", "sdc", "upf"];

/// What the last check read and the client should watch.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Targets {
    /// The roots of the check, or the workspace folders before one.
    pub roots: Vec<PathBuf>,
    /// The extensions of the settings the check read; the defaults when
    /// none.
    pub extensions: Vec<String>,
    /// Where the user config is or would be.
    pub user_config: Option<PathBuf>,
    /// The signature files the settings of the check name, absolute.
    pub signatures: Vec<PathBuf>,
    /// The `.gitignore` files above the roots that count for them, or would.
    pub ignores: Vec<PathBuf>,
}

impl Targets {
    /// The pattern of the Tcl files: `**/{pkgIndex.tcl,*.tcl,...}`.
    fn sources(&self) -> String {
        let mut names = vec!["pkgIndex.tcl".to_owned()];
        if self.extensions.is_empty() {
            names.extend(DEFAULT_EXTENSIONS.iter().map(|ext| format!("*.{ext}")));
        } else {
            names.extend(self.extensions.iter().map(|ext| format!("*.{ext}")));
        }
        format!("**/{{{}}}", names.join(","))
    }

    /// The file system watchers, as `FileSystemWatcher`s. With `relative`
    /// patterns each root and each config or signature file has its own,
    /// based where it lies; without, only the patterns of the folders the
    /// client matches itself, so a file outside them waits for the next
    /// check.
    pub fn watchers(&self, relative: bool) -> Vec<Value> {
        let sources = self.sources();
        if !relative {
            return vec![
                json!({"globPattern": "**/plume.toml"}),
                json!({"globPattern": "**/.gitignore"}),
                json!({"globPattern": sources}),
            ];
        }
        let based = |base: &Path, pattern: &str| {
            file_uri(base)
                .map(|uri| json!({"globPattern": {"baseUri": uri.as_str(), "pattern": pattern}}))
        };
        let mut watchers = Vec::new();
        for root in &self.roots {
            watchers.extend(based(root, "**/plume.toml"));
            watchers.extend(based(root, "**/.gitignore"));
            watchers.extend(based(root, &sources));
        }
        let files = self
            .user_config
            .iter()
            .chain(&self.signatures)
            .chain(&self.ignores);
        for file in files {
            if let (Some(dir), Some(name)) = (file.parent(), file.file_name()) {
                watchers.extend(based(dir, &name.to_string_lossy()));
            }
        }
        watchers
    }
}

/// What the server has asked the client to watch.
#[derive(Debug)]
pub struct Watching {
    /// The client takes `RelativePattern`s.
    relative: bool,
    /// The watchers registered now; `None` before the first registration.
    registered: Option<Vec<Value>>,
}

impl Watching {
    /// For a client that can register watchers; `relative` says whether it
    /// takes relative patterns.
    pub fn new(relative: bool) -> Watching {
        Watching {
            relative,
            registered: None,
        }
    }

    /// The requests (method and params) that make the client watch
    /// `targets`: none when it already does, else an unregistration of the
    /// old list, if any, and the registration of the new.
    pub fn update(&mut self, targets: &Targets) -> Vec<(&'static str, Value)> {
        let watchers = targets.watchers(self.relative);
        if self.registered.as_ref() == Some(&watchers) {
            return Vec::new();
        }
        let mut requests = Vec::new();
        if self.registered.is_some() {
            requests.push((
                "client/unregisterCapability",
                json!({"unregisterations": [{"id": ID, "method": "workspace/didChangeWatchedFiles"}]}),
            ));
        }
        requests.push((
            "client/registerCapability",
            json!({"registrations": [{
                "id": ID,
                "method": "workspace/didChangeWatchedFiles",
                "registerOptions": {"watchers": watchers},
            }]}),
        ));
        self.registered = Some(watchers);
        requests
    }
}

/// What the server knows of a path the client reported as changed.
#[derive(Debug, Clone, Copy)]
pub enum Reported {
    /// A `plume.toml`, a `.gitignore`, the user config or a signature file, whether or not
    /// an open document has the path.
    Config,
    /// An open document has this path: the editor's text wins.
    Open,
    /// Any other file.
    Closed {
        /// The settings of its directory exclude it.
        excluded: bool,
        /// The last check read it.
        read: bool,
    },
}

impl Reported {
    /// What `path` is to a check that read `targets`; `open` says whether an
    /// open document has the path, `excluded` and `read` are those of
    /// [`Reported::Closed`].
    pub fn new(path: &Path, targets: &Targets, open: bool, excluded: bool, read: bool) -> Reported {
        if is_config(path, targets) {
            Reported::Config
        } else if open {
            Reported::Open
        } else {
            Reported::Closed { excluded, read }
        }
    }

    /// Whether the change owes a check. A config does: plume reads it from
    /// disk, whatever an editor holds open. Another file that is open
    /// doesn't, the editor's text wins; and an excluded file doesn't unless
    /// the check read it (it is a package index, or something a `source`
    /// named): tool runs write files into run directories that users
    /// exclude, and a stream of them must not run a check for nothing.
    pub fn counts(self) -> bool {
        match self {
            Reported::Config => true,
            Reported::Open => false,
            Reported::Closed { excluded, read } => read || !excluded,
        }
    }
}

/// Whether `path` is a config file the check reads: a project config or a
/// `.gitignore` by its name, the user config, or a signature file of
/// `targets`.
pub fn is_config(path: &Path, targets: &Targets) -> bool {
    path.file_name()
        .is_some_and(|name| name == "plume.toml" || name == ".gitignore")
        || targets.user_config.as_deref() == Some(path)
        || targets.signatures.iter().any(|file| file == path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn targets(roots: &[&str], extensions: &[&str], signatures: &[&str]) -> Targets {
        Targets {
            roots: roots.iter().map(PathBuf::from).collect(),
            extensions: extensions.iter().map(|e| (*e).to_owned()).collect(),
            user_config: Some(PathBuf::from("/home/u/.config/plume/plume.toml")),
            signatures: signatures.iter().map(PathBuf::from).collect(),
            ignores: Vec::new(),
        }
    }

    fn relative(base: &str, pattern: &str) -> Value {
        json!({"globPattern": {"baseUri": format!("file://{base}"), "pattern": pattern}})
    }

    #[test]
    fn with_relative_patterns_each_root_config_and_signature_file_has_its_own() {
        let t = targets(&["/w/a", "/w/b"], &[], &["/sigs/eda.toml"]);
        let all = "**/{pkgIndex.tcl,*.tcl,*.tm,*.sdc,*.upf}";
        assert_eq!(
            t.watchers(true),
            [
                relative("/w/a", "**/plume.toml"),
                relative("/w/a", "**/.gitignore"),
                relative("/w/a", all),
                relative("/w/b", "**/plume.toml"),
                relative("/w/b", "**/.gitignore"),
                relative("/w/b", all),
                relative("/home/u/.config/plume", "plume.toml"),
                relative("/sigs", "eda.toml"),
            ]
        );
    }

    #[test]
    fn without_relative_patterns_there_are_two_plain_globs() {
        let t = targets(&["/w/a", "/w/b"], &[], &["/sigs/eda.toml"]);
        assert_eq!(
            t.watchers(false),
            [
                json!({"globPattern": "**/plume.toml"}),
                json!({"globPattern": "**/.gitignore"}),
                json!({"globPattern": "**/{pkgIndex.tcl,*.tcl,*.tm,*.sdc,*.upf}"}),
            ]
        );
    }

    #[test]
    fn the_extensions_of_the_settings_are_the_ones_watched() {
        let t = targets(&["/w"], &["tcl", "flow"], &[]);
        assert_eq!(
            t.watchers(true)[2],
            relative("/w", "**/{pkgIndex.tcl,*.tcl,*.flow}")
        );
        // A path with a character to escape is a valid URI.
        let t = targets(&["/w x/é"], &[], &[]);
        assert_eq!(
            t.watchers(true)[0],
            json!({"globPattern": {"baseUri": "file:///w%20x/%C3%A9", "pattern": "**/plume.toml"}})
        );
    }

    #[test]
    fn the_registration_is_sent_again_only_when_the_list_changes() {
        let mut watching = Watching::new(true);
        let first = targets(&["/w"], &[], &[]);
        let sent = watching.update(&first);
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].0, "client/registerCapability");
        assert_eq!(sent[0].1["registrations"][0]["id"], "plume/watch");
        assert_eq!(
            sent[0].1["registrations"][0]["method"],
            "workspace/didChangeWatchedFiles"
        );
        // The same list, and one that differs only where the client can't
        // tell it (the signature files, for a client with no relative
        // patterns), send nothing.
        assert_eq!(watching.update(&first).len(), 0);
        let changed = targets(&["/w"], &["tcl"], &["/sigs/a.toml"]);
        let sent = watching.update(&changed);
        assert_eq!(
            sent.iter().map(|s| s.0).collect::<Vec<_>>(),
            ["client/unregisterCapability", "client/registerCapability"]
        );
        assert_eq!(
            sent[0].1,
            json!({"unregisterations": [{"id": "plume/watch", "method": "workspace/didChangeWatchedFiles"}]})
        );
        assert_eq!(watching.update(&changed).len(), 0);

        let mut plain = Watching::new(false);
        assert_eq!(plain.update(&first).len(), 1);
        assert_eq!(
            plain.update(&targets(&["/other"], &[], &["/s.toml"])).len(),
            0
        );
        assert_eq!(plain.update(&targets(&["/w"], &["flow"], &[])).len(), 2);
    }

    #[test]
    fn a_reported_change_counts_unless_the_editor_has_the_file_or_it_is_excluded_and_unread() {
        let t = targets(&["/w"], &[], &[]);
        let reported = |open, config, excluded, read| {
            let path = if config { "/w/plume.toml" } else { "/w/a.tcl" };
            Reported::new(Path::new(path), &t, open, excluded, read)
        };
        let table = [
            // (open, config, excluded, read) -> counts
            (reported(false, false, false, false), true),
            // An open document: the editor's text wins.
            (reported(true, false, false, false), false),
            // ...except a config, which plume reads from disk.
            (reported(true, true, false, true), true),
            // An excluded file nothing read: a tool's output.
            (reported(false, false, true, false), false),
            // An excluded file the check read, or one that is a config.
            (reported(false, false, true, true), true),
            (reported(false, true, true, false), true),
            (reported(false, true, false, false), true),
        ];
        for (change, expected) in table {
            assert_eq!(change.counts(), expected, "{change:?}");
        }
    }

    #[test]
    fn a_config_file_is_a_project_config_the_user_config_or_a_signature_file() {
        let t = targets(&["/w"], &[], &["/sigs/eda.toml"]);
        for (path, expected) in [
            ("/w/plume.toml", true),
            ("/w/deep/er/plume.toml", true),
            ("/w/deep/.gitignore", true),
            ("/home/u/.config/plume/plume.toml", true),
            ("/sigs/eda.toml", true),
            ("/w/a.tcl", false),
            ("/w/other.toml", false),
            ("/w/plume.toml.bak", false),
        ] {
            assert_eq!(is_config(Path::new(path), &t), expected, "{path}");
        }
    }
}

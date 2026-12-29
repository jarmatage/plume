//! A pass: the workspace of the open documents brought up to date, the
//! documents linted, and what changed told to the client.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::PathBuf;
use std::time::Instant;

use lsp_types::{Diagnostic, MessageType, ShowMessageParams, Uri};
use plume_analysis::{FileContext, Updated, normalize_path};
use plume_config::find_project_config;

use super::documents::Document;
use super::idle::{self, IdleRead, Slice, Snapshot};
use super::watch::Targets;
use super::{
    ANSWER_WAIT, Built, Checked, Owed, SLICE, Server, Shape, VERIFY_AFTER, diagnostics,
    must_be_full,
};
use crate::cache::Store;
use crate::check::{RuleArgs, lint_source};
use crate::host::Answers;
use crate::input::Inputs;
use crate::settings::{Probes, Session, user_config_file};
use crate::workspace::{Building, Layout, build_workspace, update_workspace};

/// What the client changed since the last pass, and what that pass linted:
/// the fields of [`Server`] of the same names.
struct Changes {
    /// [`Server::full`].
    asked: bool,
    changed: BTreeSet<PathBuf>,
    moved: BTreeSet<PathBuf>,
    edited: HashSet<String>,
    /// [`Server::checked`].
    last: HashMap<String, Checked>,
}

/// What a pass found, to be kept and told to the client.
#[derive(Default)]
struct Outcome {
    notices: Vec<(MessageType, String)>,
    results: Vec<(Uri, i32, Vec<Diagnostic>)>,
    /// What was linted, by URI.
    checked: HashMap<String, Checked>,
    /// What the client should watch; `None` when nothing was read.
    targets: Option<Targets>,
    /// The files of the open documents may see other things than before.
    refresh: bool,
}

impl Server<'_> {
    /// Runs a pass and arms the idle read that follows it.
    pub(super) fn pass(&mut self) {
        let owed_for = std::mem::take(&mut self.owed_for);
        self.run_pass();
        self.verify_due = match owed_for {
            Owed::Client => Some(Instant::now() + VERIFY_AFTER),
            Owed::IdleRead => None,
        };
    }

    /// Takes a slice of the read that follows a quiet time, and owes a pass
    /// for what it finds to be another.
    pub(super) fn verify(&mut self) {
        let Some(session) = &mut self.session else {
            // There was none to read with: a pass tries to make one.
            self.owe_idle_pass(idle::Changes {
                full: true,
                ..idle::Changes::default()
            });
            return;
        };
        let read = self.idle.get_or_insert_with(|| {
            let last = Snapshot {
                probes: &self.probes,
                answers: &self.answers,
                walk: self
                    .built
                    .as_ref()
                    .map(|built| (built.shape.roots.as_slice(), &built.walked)),
            };
            IdleRead::new(&last, session, &self.cache, self.documents.overlays())
        });
        match read.slice(session, &self.cache, SLICE) {
            Slice::Working => self.verify_due = Some(Instant::now()),
            Slice::Waiting => self.verify_due = Some(Instant::now() + ANSWER_WAIT),
            Slice::Done(changes) => {
                self.idle = None;
                self.verify_due = None;
                if changes != idle::Changes::default() {
                    self.owe_idle_pass(changes);
                }
            }
        }
    }

    /// Owes the pass that takes in what the idle read found, at once.
    fn owe_idle_pass(&mut self, changes: idle::Changes) {
        self.full |= changes.full;
        self.changed.extend(changes.changed);
        self.pass_due = Some(Instant::now());
        self.verify_due = None;
        self.owed_for = Owed::IdleRead;
    }

    /// Lints the open documents the pass is for, every one when it is full,
    /// and publishes for those whose version or diagnostics changed since
    /// they were last published, after showing the errors and warnings that
    /// weren't shown yet.
    fn run_pass(&mut self) {
        self.pass_due = None;
        self.idle = None;
        let mut since = Changes {
            asked: std::mem::take(&mut self.full),
            changed: std::mem::take(&mut self.changed),
            moved: std::mem::take(&mut self.moved),
            edited: std::mem::take(&mut self.edited),
            last: std::mem::take(&mut self.checked),
        };
        let mut found = Outcome::default();
        self.refresh_session();
        // A pass that reads everything replaces what was read before.
        let mut full_read = true;
        if let Some(e) = &self.broken {
            self.workspace = None;
            self.built = None;
            found.notices.push((MessageType::ERROR, e.clone()));
            for document in self.documents.iter() {
                found
                    .results
                    .push((document.uri.clone(), document.version, Vec::new()));
            }
        } else if let Some(mut session) = self.session.take() {
            let updated = self.refresh_workspace(&mut session, &mut since, &mut found);
            full_read = updated.is_none();
            // A document's own edit is asked about by the client itself.
            found.refresh = updated.as_ref().is_none_or(|u| {
                u.rebuilt
                    || u.redefined
                    || u.procs
                    || u.changed.iter().any(|changed| {
                        self.documents
                            .iter()
                            .any(|document| document.path.as_ref() != Some(changed))
                    })
            });
            self.lint_documents(&mut session, updated.as_ref(), &mut since, &mut found);
            found.targets = Some(self.read_targets(&mut session));
            self.session = Some(session);
        } else {
            self.workspace = None;
            self.built = None;
        }
        if full_read {
            self.probes = Probes::default();
        }
        if let Some(session) = &self.session {
            self.probes.add(session.probes());
        }
        self.report(found);
    }

    /// Whether `document` has a workspace. Without a folder the cwd is not a
    /// project: only a file under a `plume.toml` has one.
    fn in_workspace(&self, document: &Document) -> bool {
        let has_folder = !self.folders.is_empty();
        document
            .path
            .as_ref()
            .is_some_and(|path| has_folder || path.parent().and_then(find_project_config).is_some())
    }

    /// Brings the workspace of the open documents up to date: what an
    /// incremental pass did, `None` after a full one, which lints every
    /// document.
    fn refresh_workspace(
        &mut self,
        session: &mut Session,
        since: &mut Changes,
        found: &mut Outcome,
    ) -> Option<Updated> {
        let checked: Vec<PathBuf> = self
            .documents
            .iter()
            .filter(|document| self.in_workspace(document))
            .filter_map(|document| document.path.clone())
            .collect();
        // Once asked for the symbols of the folders, they are built whether
        // or not a document is open, so that opening one drops nothing.
        let folders = if self.folder_symbols {
            self.folders.clone()
        } else {
            Vec::new()
        };
        if checked.is_empty() && folders.is_empty() {
            self.workspace = None;
            self.built = None;
            return None;
        }
        let layout = Layout::of(&checked, &folders, session);
        let warnings = layout.warnings.iter().cloned();
        found
            .notices
            .extend(warnings.map(|w| (MessageType::WARNING, w)));
        let shape = Shape::of(&layout, session);
        let overlays = self.documents.overlays();
        let mut updated = None;
        if !must_be_full(since.asked, self.built.as_ref(), &since.moved, &shape)
            && let Some(workspace) = &mut self.workspace
        {
            // A document that is in no workspace, and that no file of this
            // one names, changes nothing in it.
            let paths: Vec<PathBuf> = std::mem::take(&mut since.changed)
                .into_iter()
                .filter(|path| self.cache.text(path).is_some() || layout.checked.contains(path))
                .collect();
            updated = update_workspace(
                workspace,
                &paths,
                &shape.roots,
                session,
                &overlays,
                &mut self.cache,
                &mut self.answers,
            );
        }
        if updated.is_none() {
            // The old workspace is not held while the new one is built.
            self.workspace = None;
            self.answers = Answers::default();
            let mut store = Store::open(&layout.cached);
            let with = Building {
                overlays: &overlays,
                already_read: &HashMap::new(),
                only_checked: false,
                cache: Some(&mut self.cache),
                store: store.as_mut(),
                jobs: None,
                answers: Some(&mut self.answers),
            };
            let (workspace, walked) = build_workspace(&layout, session, with);
            // It isn't held until the next full pass, which reads it again:
            // a `check` may write it before then.
            if let Some(store) = store {
                store.save();
            }
            self.workspace = Some(workspace);
            self.built = Some(Built { shape, walked });
        }
        updated
    }

    /// Lints the documents the pass is for, and keeps what the last one found
    /// in the others.
    fn lint_documents(
        &self,
        session: &mut Session,
        updated: Option<&Updated>,
        since: &mut Changes,
        found: &mut Outcome,
    ) {
        let changed: HashSet<&PathBuf> = updated.iter().flat_map(|u| &u.changed).collect();
        let every = updated.is_none_or(|u| u.rebuilt || u.redefined || u.procs);
        let rule_args = RuleArgs {
            mode: None,
            select: None,
            ignore: None,
        };
        for document in self.documents.iter() {
            let uri = document.uri.as_str();
            // A document whose text is the one linted, and that sees nothing
            // new, keeps what was found in it.
            let sees_a_change = || match (&self.workspace, &document.path) {
                (Some(workspace), Some(path)) if self.in_workspace(document) => {
                    !changed.is_empty()
                        && workspace.visible(path).iter().any(|p| changed.contains(p))
                }
                _ => false,
            };
            if !every
                && !since.edited.contains(uri)
                && !sees_a_change()
                && let Some(checked) = since.last.remove(uri)
            {
                found.checked.insert(uri.to_owned(), checked);
                continue;
            }
            let context = match (&self.workspace, &document.path) {
                (Some(workspace), Some(path)) if self.in_workspace(document) => {
                    workspace.context(path)
                }
                _ => FileContext::standalone(),
            };
            // A document that is no file has the settings of the cwd, as
            // stdin without `--stdin-filename` has.
            let path = document
                .path
                .as_deref()
                .unwrap_or_else(|| Inputs::stdin_path(None));
            let diagnostics = match lint_source(session, &rule_args, path, &document.text, &context)
            {
                Ok(linted) => {
                    let diagnostics = diagnostics::to_lsp(&linted);
                    found.checked.insert(
                        document.uri.as_str().to_owned(),
                        Checked {
                            version: document.version,
                            linted,
                            context: context.clone(),
                        },
                    );
                    diagnostics
                }
                // A config or signature file that is broken: not a
                // finding, so nothing is published for its files.
                Err(e) => {
                    found.notices.push((MessageType::ERROR, e));
                    Vec::new()
                }
            };
            found
                .results
                .push((document.uri.clone(), document.version, diagnostics));
        }
    }

    /// What this check read, for the client to watch: the roots of its
    /// documents, and the extensions and signature files of their settings.
    fn read_targets(&self, session: &mut Session) -> Targets {
        let mut read = Targets {
            user_config: user_config_file(),
            ..Targets::default()
        };
        // A folder whose symbols were asked for is read without a document.
        let folders = self.folder_symbols.then_some(&self.folders);
        let documents = self
            .documents
            .iter()
            .filter_map(|document| Some((document.path.clone()?, self.in_workspace(document))));
        let folders = folders.into_iter().flatten().map(|folder| {
            // A name in the folder has the folder's settings.
            (folder.join("plume.toml"), true)
        });
        for (path, in_workspace) in documents.chain(folders) {
            let root = match session.settings_for(&path) {
                Ok(settings) => {
                    for extension in &settings.extensions {
                        if !read.extensions.contains(extension) {
                            read.extensions.push(extension.clone());
                        }
                    }
                    for file in &settings.signatures {
                        // `../shared/s.toml` as the client reports it.
                        let file = normalize_path(file);
                        if !read.signatures.contains(&file) {
                            read.signatures.push(file);
                        }
                    }
                    Some(settings.root.clone())
                }
                // A broken config is still the one to watch.
                Err(_) => path
                    .parent()
                    .and_then(find_project_config)
                    .and_then(|config| config.parent().map(std::path::Path::to_owned)),
            };
            if in_workspace
                && let Some(root) = root
                && !read.roots.contains(&root)
            {
                // A repository's top above the root has `.gitignore` files
                // that count and that no root's watcher covers.
                if let Some(top) = session.gitignores().top(&root) {
                    let above = root.ancestors().skip(1);
                    read.ignores.extend(
                        above
                            .take_while(|dir| dir.starts_with(&top))
                            .map(|dir| dir.join(".gitignore")),
                    );
                }
                read.roots.push(root);
            }
        }
        if read.roots.is_empty() {
            read.roots.clone_from(&self.folders);
        }
        read
    }

    /// Keeps what the pass found, shows the messages that are new, publishes
    /// the diagnostics that changed and updates what the client watches.
    fn report(&mut self, found: Outcome) {
        if let Some(targets) = found.targets {
            self.targets = targets;
        }
        self.checked = found.checked;
        // The messages of this pass are those standing now: one that was
        // shown and is still there is not shown again, one that went and
        // came back is.
        let mut standing = HashSet::new();
        for (typ, message) in found.notices {
            if standing.insert(message.clone()) && !self.shown.contains(&message) {
                self.notify("window/showMessage", &ShowMessageParams { typ, message });
            }
        }
        self.shown = standing;
        for (uri, version, diagnostics) in found.results {
            let latest = (version, diagnostics);
            if self.published.get(uri.as_str()) != Some(&latest) {
                self.published
                    .insert(uri.as_str().to_owned(), latest.clone());
                self.publish(uri, Some(latest.0), latest.1);
            }
        }
        self.sync_watch();
        if found.refresh {
            self.refresh_tokens();
        }
    }
}

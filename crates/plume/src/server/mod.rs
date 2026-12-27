//! `plume server`: the language server, speaking LSP on stdin and stdout.
//!
//! It publishes, for every open document, the findings `plume check <the
//! open files>` would print for that file if the unsaved text of the open
//! documents were on disk and the command ran in the client's first
//! workspace folder.
//!
//! One thread reads the messages and runs the passes. A pass brings the
//! workspace of the open documents up to date and lints them; it is owed
//! after every change and runs once [`DEBOUNCE`] passes without another.
//! A full pass walks the roots and reads every file; an incremental one
//! reads the documents that changed and the files the client reported, and
//! lints the documents they matter to ([`must_be_full`] says which runs).
//! [`VERIFY_AFTER`] a pass with no change since, what it read is read again
//! in short slices, between the client's messages ([`idle`]), for the changes
//! on disk that nothing reported; a pass is owed only when one is found.
//! Nothing here may panic.

mod actions;
mod capabilities;
mod completion;
mod diagnostics;
mod documents;
mod edits;
mod formatting;
mod idle;
mod navigation;
mod pass;
mod references;
mod signature;
mod tokens;
mod transport;
mod uri;
mod watch;

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use lsp_server::{Connection, ErrorCode, Message, Notification, Request, Response};
use lsp_types::{
    CodeActionKind, CodeActionOrCommand, CodeActionParams, Diagnostic, DidChangeTextDocumentParams,
    DidChangeWatchedFilesParams, DidChangeWorkspaceFoldersParams, DidCloseTextDocumentParams,
    DidOpenTextDocumentParams, InitializeResult, MessageType, PublishDiagnosticsParams, ServerInfo,
    ShowMessageParams, Uri, WorkspaceFolder,
};
use plume_analysis::{FileContext, SummaryCache, Workspace, normalize_path};
use plume_signatures::Registry;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::check::Linted;
use crate::format::style_for;
use crate::host::Answers;
use crate::input::InputArgs;
use crate::report_error;
use crate::settings::{Probes, Session, user_config_file};
use crate::workspace::{Layout, Walked};
use documents::Documents;
use idle::IdleRead;
use watch::{Reported, Targets, Watching};

/// How long the server waits for another change before it runs the pass
/// a change owes: a burst of edits costs one pass.
pub const DEBOUNCE: Duration = Duration::from_millis(100);

/// How long after a pass, with no change since, every file is read again.
pub const VERIFY_AFTER: Duration = Duration::from_secs(2);

/// How long the idle read runs before it looks for a message.
const SLICE: Duration = Duration::from_millis(10);

/// How often the idle read looks for the answer of an interpreter.
const ANSWER_WAIT: Duration = Duration::from_millis(20);

/// Run `plume server`; returns the process exit code: 0 after `shutdown`
/// then `exit`, 1 when the input ends or `exit` comes without `shutdown`.
pub fn run_server() -> i32 {
    let (connection, transport) = transport::stdio();
    let code = serve(&connection);
    // The loop ends only after `exit` or the end of the input, so the
    // reader thread has ended; dropping the sender ends the writer.
    drop(connection);
    // The input also ends at a header that can't be read: nothing tells
    // where the next frame starts. The editor's log then says why the
    // server went away.
    if let Err(e) = transport.join() {
        report_error(&format!("the language client's messages: {e}"));
    }
    code
}

/// Answers the client until it says `exit` or goes away.
fn serve(connection: &Connection) -> i32 {
    let Some(mut server) = initialize(connection) else {
        return 1;
    };
    let mut shutting_down = false;
    loop {
        let message = match server.turn(shutting_down) {
            Turn::Message(message) => message,
            Turn::Again => continue,
            Turn::Gone => return 1,
        };
        let message = repaired(message);
        match message {
            Message::Request(request) if shutting_down => {
                refuse(connection, request, ErrorCode::InvalidRequest);
            }
            Message::Request(request) if request.method == "shutdown" => {
                shutting_down = true;
                send(connection, Response::new_ok(request.id, ()).into());
            }
            Message::Request(request) if request.method == "initialize" => {
                refuse(connection, request, ErrorCode::InvalidRequest);
            }
            Message::Request(request) => server.requested(request),
            Message::Notification(notification) if notification.method == "exit" => {
                return i32::from(!shutting_down);
            }
            Message::Notification(notification) if !shutting_down => server.notified(notification),
            // The server sends no request, so a response answers nothing.
            Message::Notification(_) | Message::Response(_) => {}
        }
    }
}

/// `message` with each URI of its params that isn't one percent-encoded
/// ([`uri::repair`]).
fn repaired(mut message: Message) -> Message {
    match &mut message {
        Message::Request(request) => uri::repair(&mut request.params),
        Message::Notification(notification) => uri::repair(&mut notification.params),
        Message::Response(_) => {}
    }
    message
}

/// Waits for `initialize` and answers it: a server in the workspace folder
/// the client named (the first of `workspaceFolders`, else `rootUri`, when
/// it is a `file` URI, else, with no `rootUri`, `rootPath`). `None` when the client left before initializing.
fn initialize(connection: &Connection) -> Option<Server<'_>> {
    loop {
        match connection.receiver.recv().ok()? {
            Message::Request(request) if request.method == "initialize" => {
                let mut folders: Vec<PathBuf> = request.params["workspaceFolders"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|folder| folder["uri"].as_str())
                    .filter_map(uri::file_path)
                    .collect();
                if folders.is_empty() {
                    let root_uri = request.params["rootUri"].as_str();
                    folders.extend(root_uri.and_then(uri::file_path));
                    // Clients from before `rootUri` send a path.
                    if root_uri.is_none() {
                        let root = request.params["rootPath"].as_str().map(Path::new);
                        folders.extend(root.filter(|p| p.is_absolute()).map(normalize_path));
                    }
                }
                // A client that takes `documentChanges` gets edits of the
                // version they were computed for.
                let versioned = request.params["capabilities"]["workspace"]["workspaceEdit"]["documentChanges"]
                    == true;
                // A client that nests gets `DocumentSymbol`s.
                let hierarchical = request.params["capabilities"]["textDocument"]["documentSymbol"]
                    ["hierarchicalDocumentSymbolSupport"]
                    == true;
                // A client that reads a parameter as offsets into its signature.
                let label_offsets = request.params["capabilities"]["textDocument"]["signatureHelp"]
                    ["signatureInformation"]["parameterInformation"]["labelOffsetSupport"]
                    == true;
                // A client that asks for its tokens again when told to.
                let tokens = if request.params["capabilities"]["workspace"]["semanticTokens"]["refreshSupport"]
                    == true
                {
                    TokenRefresh::Supported
                } else {
                    TokenRefresh::Unsupported
                };
                // A client that registers watchers is asked to watch.
                let watching = (request.params["capabilities"]["workspace"]
                    ["didChangeWatchedFiles"]["dynamicRegistration"]
                    == true)
                    .then(|| {
                        Watching::new(
                            request.params["capabilities"]["workspace"]["didChangeWatchedFiles"]
                                ["relativePatternSupport"]
                                == true,
                        )
                    });
                let result = InitializeResult {
                    capabilities: capabilities::capabilities(),
                    server_info: Some(ServerInfo {
                        name: "plume".to_owned(),
                        version: Some(env!("CARGO_PKG_VERSION").to_owned()),
                    }),
                };
                send(connection, Response::new_ok(request.id, result).into());
                let client = ClientSupport {
                    versioned,
                    hierarchical,
                    label_offsets,
                    tokens,
                };
                return Some(Server::new(connection, folders, client, watching));
            }
            Message::Request(request) => {
                refuse(connection, request, ErrorCode::ServerNotInitialized);
            }
            Message::Notification(notification) if notification.method == "exit" => return None,
            Message::Notification(_) | Message::Response(_) => {}
        }
    }
}

/// Sends a message; a client that went away is noticed by the next read.
fn send(connection: &Connection, message: Message) {
    let _ = connection.sender.send(message);
}

/// LSP's `RequestFailed`: the request was valid and the server declined it.
const REQUEST_FAILED: i32 = -32803;

/// Answers a request with an error.
fn refuse(connection: &Connection, request: Request, code: ErrorCode) {
    let message = match code {
        ErrorCode::MethodNotFound => format!("plume does not answer {}", request.method),
        ErrorCode::ServerNotInitialized => "the server is not initialized".to_owned(),
        _ => format!("{} is not valid now", request.method),
    };
    send(
        connection,
        Response::new_err(request.id, code as i32, message).into(),
    );
}

/// The params of a notification; `None` when they aren't what the method
/// takes.
fn params<P: DeserializeOwned>(notification: Notification) -> Option<P> {
    serde_json::from_value(notification.params).ok()
}

/// Whether the client asks for its tokens again when told to.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum TokenRefresh {
    #[default]
    Unsupported,
    Supported,
}

/// What the client says it reads of an answer.
#[derive(Debug, Clone, Copy, Default)]
struct ClientSupport {
    /// `documentChanges` in a `WorkspaceEdit`.
    versioned: bool,
    /// `DocumentSymbol`s, which nest.
    hierarchical: bool,
    /// A parameter as offsets into its signature.
    label_offsets: bool,
    /// `workspace/semanticTokens/refresh`.
    tokens: TokenRefresh,
}

/// The state of an initialized server.
struct Server<'a> {
    connection: &'a Connection,
    documents: Documents,
    /// The configuration of the run, read again at the start of every pass.
    /// `None` only while none could be made: the user config was broken
    /// from the start, or there is no current directory.
    session: Option<Session>,
    /// The error that governs every file now: a broken user config, or no
    /// session at all.
    broken: Option<String>,
    /// The workspace folders the client named, in order; the first is the
    /// session's cwd.
    folders: Vec<PathBuf>,
    /// The summaries of the files of the workspace.
    cache: SummaryCache,
    /// The workspace as the last pass left it; `None` when no document was
    /// in one.
    workspace: Option<Workspace>,
    /// What the last full pass built the workspace from.
    built: Option<Built>,
    /// A full pass was asked for.
    full: bool,
    /// `workspace/symbol` was asked: from then on the folders are part of
    /// the workspace, with or without an open document.
    folder_symbols: bool,
    /// The files of the documents opened, changed and closed since the last
    /// pass, and those the client reported.
    changed: BTreeSet<PathBuf>,
    /// Those of `changed` that were opened, closed or reported, which may
    /// not be files of the workspace.
    moved: BTreeSet<PathBuf>,
    /// The URIs of the documents opened or changed since the last pass.
    edited: HashSet<String>,
    /// When the pass that is owed is due: [`DEBOUNCE`] after the last
    /// time a document changed, opened or closed since the last pass.
    pass_due: Option<Instant>,
    /// When the idle read starts or goes on: [`VERIFY_AFTER`] the end of
    /// the last pass that no idle read asked for.
    verify_due: Option<Instant>,
    /// The idle read under way.
    idle: Option<IdleRead>,
    /// What the pass that is owed is owed for.
    owed_for: Owed,
    /// What the last full pass, and the ones since, read and looked for.
    probes: Probes,
    /// What their builds asked of the file system.
    answers: Answers,
    /// The version and the diagnostics last published for each open
    /// document, by URI.
    published: HashMap<String, (i32, Vec<Diagnostic>)>,
    /// The messages standing now: those the last pass found and those a
    /// request showed since. A message is sent when it isn't among them.
    shown: HashSet<String>,
    /// What the last pass linted, by URI, for the open documents it could.
    checked: HashMap<String, Checked>,
    /// What the client reads of an answer.
    client: ClientSupport,
    /// What the server asks the client to watch; `None` for a client that
    /// can't register watchers.
    watching: Option<Watching>,
    /// What the last check read that the client should watch.
    targets: Targets,
    /// The number of requests the server has sent.
    sent: u32,
}

/// What a workspace was built from, as far as an incremental pass depends on
/// it.
#[derive(Default)]
struct Shape {
    /// [`Layout::roots`].
    roots: Vec<PathBuf>,
    /// [`Layout::package_paths`].
    package_paths: Vec<PathBuf>,
    /// The interpreters the roots' settings name.
    interpreters: Vec<String>,
    /// The registries of the checked files, in any order.
    registries: Vec<Arc<Registry>>,
    /// The `[project.env]` of each checked file.
    envs: BTreeMap<PathBuf, Env>,
}

/// The environment variables a project promises
/// ([`Settings::env`](plume_config::Settings::env)).
type Env = Arc<BTreeMap<String, String>>;

impl Shape {
    fn of(layout: &Layout, session: &mut Session) -> Shape {
        let mut registries: Vec<Arc<Registry>> = Vec::new();
        let mut envs = BTreeMap::new();
        for file in &layout.checked {
            // As the workspace parses a file whose signatures are broken.
            let registry = style_for(session, file)
                .map_or_else(|_| session.base_registry(), |(registry, _)| registry);
            if !registries.iter().any(|held| Arc::ptr_eq(held, &registry)) {
                registries.push(registry);
            }
            let settings = session.settings_for(file);
            let env = settings.map(|s| Arc::clone(&s.env)).unwrap_or_default();
            envs.insert(file.clone(), env);
        }
        let mut interpreters = Vec::new();
        for root in &layout.roots {
            let tclsh = session.settings_for_dir(root).ok();
            if let Some(tclsh) = tclsh.and_then(|s| s.tclsh.clone())
                && !interpreters.contains(&tclsh)
            {
                interpreters.push(tclsh);
            }
        }
        Shape {
            interpreters,
            roots: layout.roots.clone(),
            package_paths: layout.package_paths.clone(),
            registries,
            envs,
        }
    }

    /// Whether `other` gives the workspace built from this: a registry is the same only
    /// when it is the same allocation, as the cache of summaries has it.
    /// A file that only `other` checks changes nothing when one checked
    /// before had its environment.
    fn is(&self, other: &Shape) -> bool {
        let holds = |all: &[Arc<Registry>], one| all.iter().any(|held| Arc::ptr_eq(held, one));
        self.roots == other.roots
            && self.package_paths == other.package_paths
            && self.interpreters == other.interpreters
            && self.registries.len() == other.registries.len()
            && self
                .registries
                .iter()
                .all(|registry| holds(&other.registries, registry))
            && other
                .envs
                .iter()
                .all(|(file, env)| match self.envs.get(file) {
                    Some(held) => held == env,
                    None => self.envs.values().any(|held| held == env),
                })
    }
}

/// The last full pass that built a workspace.
struct Built {
    shape: Shape,
    /// What the walk of the roots found.
    walked: Walked,
}

/// Whether a pass must be full: when one was `asked` for (the client
/// reported a config or signature file or changed the folders, a rename, or
/// the pass after a quiet time), when no workspace was built (the first pass,
/// or after a broken session), when a document was opened or closed or a file
/// reported that the walk didn't find (`moved`), or when the open documents'
/// settings give another workspace.
fn must_be_full(
    asked: bool,
    built: Option<&Built>,
    moved: &BTreeSet<PathBuf>,
    now: &Shape,
) -> bool {
    built.is_none_or(|built| asked || !moved.is_subset(&built.walked.files) || !built.shape.is(now))
}

/// What the pass that is owed is for, which says whether an idle read
/// follows it.
#[derive(Clone, Copy, Default)]
enum Owed {
    /// What the client did: an idle read follows.
    #[default]
    Client,
    /// What the idle read found: none follows, or a difference that no pass
    /// settles would run one after another.
    IdleRead,
}

/// What [`Server::turn`] gives.
enum Turn {
    Message(Message),
    /// Nothing for the caller: ask for the next turn.
    Again,
    /// The client went away.
    Gone,
}

/// A document as the last pass linted it.
struct Checked {
    /// The version of the text.
    version: i32,
    /// What the pass found in it.
    linted: Linted,
    /// What the file saw of its workspace, which `noqa_fix` lints with
    /// again.
    context: FileContext,
}

impl<'a> Server<'a> {
    /// A server whose session runs in the first of `folders`, else in the
    /// process's current directory.
    fn new(
        connection: &'a Connection,
        folders: Vec<PathBuf>,
        client: ClientSupport,
        watching: Option<Watching>,
    ) -> Server<'a> {
        let targets = Targets {
            roots: folders.clone(),
            user_config: user_config_file(),
            ..Targets::default()
        };
        let mut server = Server {
            connection,
            documents: Documents::default(),
            session: None,
            broken: None,
            folders,
            cache: SummaryCache::new(),
            workspace: None,
            built: None,
            full: false,
            folder_symbols: false,
            changed: BTreeSet::new(),
            moved: BTreeSet::new(),
            edited: HashSet::new(),
            pass_due: None,
            verify_due: None,
            idle: None,
            owed_for: Owed::Client,
            probes: Probes::default(),
            answers: Answers::default(),
            published: HashMap::new(),
            shown: HashSet::new(),
            checked: HashMap::new(),
            client,
            watching,
            targets,
            sent: 0,
        };
        server.refresh_session();
        server
    }

    /// The next thing to do: a message of the client, the pass that is owed
    /// once it is due, or a slice of the idle read, when no message is
    /// queued.
    fn turn(&mut self, shutting_down: bool) -> Turn {
        // While a pass is owed, or the last one is to be verified, the wait
        // is bounded, and the pass runs when it is due: a message that
        // changes no document doesn't put it off. A pass that is owed runs
        // first, and arms the verification again.
        let next = self
            .pass_due
            .map(|due| (due, false))
            .or_else(|| self.verify_due.map(|due| (due, true)));
        let connection = self.connection;
        let Some((due, idle)) = next.filter(|_| !shutting_down) else {
            return connection.receiver.recv().map_or(Turn::Gone, Turn::Message);
        };
        let wait = due.saturating_duration_since(Instant::now());
        if !wait.is_zero() {
            return match connection.receiver.recv_timeout(wait) {
                Ok(message) => Turn::Message(message),
                Err(e) if e.is_timeout() => Turn::Again,
                Err(_) => Turn::Gone,
            };
        }
        if idle {
            match connection.receiver.try_recv() {
                Ok(message) => return Turn::Message(message),
                Err(e) if e.is_empty() => self.verify(),
                Err(_) => return Turn::Gone,
            }
        } else {
            self.pass();
        }
        Turn::Again
    }

    /// A session for the first folder, else for the process's current
    /// directory.
    fn make_session(&self) -> Result<Session, String> {
        let cwd = match self.folders.first() {
            Some(folder) => Ok(folder.clone()),
            None => std::env::current_dir().map_err(|e| format!("current directory: {e}")),
        };
        let mut session = cwd.and_then(|cwd| Session::in_dir(cwd, &InputArgs::default()))?;
        session.set_folders(&self.folders);
        Ok(session)
    }

    /// Reads the config again, as a new `plume check` would, or makes the
    /// session if there is none yet. A broken user config is kept as the
    /// error that governs every file until a read finds it repaired.
    fn refresh_session(&mut self) {
        if let Some(session) = &mut self.session {
            self.broken = session.reload().err();
        } else {
            match self.make_session() {
                Ok(session) => {
                    self.session = Some(session);
                    self.broken = None;
                }
                Err(e) => self.broken = Some(e),
            }
        }
    }

    /// The session, or the error that governs every file.
    fn session(&mut self) -> Result<&mut Session, String> {
        match (&mut self.session, &self.broken) {
            (_, Some(e)) => Err(e.clone()),
            (Some(session), None) => Ok(session),
            (None, None) => Err("no session".to_owned()),
        }
    }

    /// A document changed: a pass is due once [`DEBOUNCE`] passes without
    /// another change.
    fn owe_pass(&mut self) {
        self.pass_due = Some(Instant::now() + DEBOUNCE);
        self.drop_idle_read();
    }

    /// Something changed: what the idle read compares is no longer what the
    /// server has, and the next pass is one to verify.
    fn drop_idle_read(&mut self) {
        self.idle = None;
        self.owed_for = Owed::Client;
    }

    /// Applies a notification; one the server doesn't know, or whose params
    /// don't parse, is ignored.
    fn notified(&mut self, notification: Notification) {
        match notification.method.as_str() {
            "textDocument/didOpen" => {
                let Some(DidOpenTextDocumentParams { text_document }) = params(notification) else {
                    return;
                };
                // A reopened document is published again.
                self.published.remove(text_document.uri.as_str());
                self.edited.insert(text_document.uri.as_str().to_owned());
                if let Some(path) = uri::file_path(text_document.uri.as_str()) {
                    self.changed.insert(path.clone());
                    self.moved.insert(path);
                }
                self.documents
                    .open(text_document.uri, text_document.version, text_document.text);
                self.owe_pass();
            }
            "textDocument/didChange" => {
                let Some(DidChangeTextDocumentParams {
                    text_document,
                    content_changes,
                }) = params(notification)
                else {
                    return;
                };
                if self
                    .documents
                    .change(&text_document.uri, text_document.version, content_changes)
                {
                    self.edited.insert(text_document.uri.as_str().to_owned());
                    self.changed
                        .extend(uri::file_path(text_document.uri.as_str()));
                    self.owe_pass();
                }
            }
            "initialized" => self.sync_watch(),
            "workspace/didChangeWatchedFiles" => {
                let Some(DidChangeWatchedFilesParams { changes }) = params(notification) else {
                    return;
                };
                let mut owes = false;
                for change in changes {
                    let Some(path) = uri::file_path(change.uri.as_str()) else {
                        continue;
                    };
                    if self.counts(&path) {
                        owes = true;
                        self.full |= watch::is_config(&path, &self.targets);
                        self.changed.insert(path.clone());
                        self.moved.insert(path);
                    }
                }
                // A change that counts owes a check, but doesn't move one
                // already owed: a stream of them must not starve it.
                if owes {
                    self.drop_idle_read();
                    if self.pass_due.is_none() {
                        self.pass_due = Some(Instant::now() + DEBOUNCE);
                    }
                }
            }
            "workspace/didChangeWorkspaceFolders" => {
                let Some(DidChangeWorkspaceFoldersParams { event }) = params(notification) else {
                    return;
                };
                let paths = |folders: Vec<WorkspaceFolder>| -> Vec<PathBuf> {
                    folders
                        .iter()
                        .filter_map(|folder| uri::file_path(folder.uri.as_str()))
                        .collect()
                };
                let removed = paths(event.removed);
                self.folders.retain(|folder| !removed.contains(folder));
                for folder in paths(event.added) {
                    if !self.folders.contains(&folder) {
                        self.folders.push(folder);
                    }
                }
                if let Some(session) = &mut self.session {
                    session.set_folders(&self.folders);
                }
                self.full = true;
                self.owe_pass();
            }
            "textDocument/didClose" => {
                let Some(DidCloseTextDocumentParams { text_document }) = params(notification)
                else {
                    return;
                };
                if self.documents.close(&text_document.uri) {
                    // The client keeps what was published until it is
                    // told otherwise, and the other documents see the
                    // file's text on disk again.
                    self.published.remove(text_document.uri.as_str());
                    self.checked.remove(text_document.uri.as_str());
                    if let Some(path) = uri::file_path(text_document.uri.as_str()) {
                        self.changed.insert(path.clone());
                        self.moved.insert(path);
                    }
                    self.publish(text_document.uri, None, Vec::new());
                    self.owe_pass();
                }
            }
            _ => {}
        }
    }

    /// Whether a change the client reported to the file at `path` owes a
    /// check.
    fn counts(&mut self, path: &Path) -> bool {
        let open = self
            .documents
            .iter()
            .any(|document| document.path.as_deref() == Some(path));
        let read = self.cache.text(path).is_some();
        // A broken config excludes nothing: the next check says so.
        let excluded = self
            .session()
            .and_then(|session| {
                let settings = session.settings_for(path)?;
                // An ignored index or module still provides its package.
                let provides = path.file_name().is_some_and(|name| name == "pkgIndex.tcl")
                    || path.extension().is_some_and(|ext| ext == "tm");
                Ok(settings.is_excluded(path, false)
                    || (!provides
                        && settings.respect_gitignore
                        && session.gitignores().ignores_below(path, &settings.root)))
            })
            .unwrap_or(false);
        Reported::new(path, &self.targets, open, excluded, read).counts()
    }

    /// Tells a client that can ask for its tokens again to do so.
    fn refresh_tokens(&mut self) {
        if self.client.tokens == TokenRefresh::Supported {
            self.ask("workspace/semanticTokens/refresh", Value::Null);
        }
    }

    /// Sends the client a request, whose answer nothing waits for.
    fn ask(&mut self, method: &str, params: Value) {
        self.sent += 1;
        let request = Request::new(
            lsp_server::RequestId::from(format!("plume-{}", self.sent)),
            method.to_owned(),
            params,
        );
        send(self.connection, request.into());
    }

    /// Asks the client to watch what the last check read, when that isn't
    /// what it watches already.
    fn sync_watch(&mut self) {
        let Some(watching) = &mut self.watching else {
            return;
        };
        for (method, params) in watching.update(&self.targets) {
            self.ask(method, params);
        }
    }

    /// Shows the client `message` unless it was shown before.
    fn show_once(&mut self, typ: MessageType, message: String) {
        if self.shown.insert(message.clone()) {
            self.notify("window/showMessage", &ShowMessageParams { typ, message });
        }
    }

    /// Answers a request the server implements; any other gets
    /// `MethodNotFound`.
    fn requested(&mut self, request: Request) {
        match request.method.as_str() {
            "textDocument/formatting" => self.answer(request, Server::formatting),
            "textDocument/rangeFormatting" => self.answer(request, Server::range_formatting),
            "textDocument/codeAction" => self.answer(request, Server::code_action),
            "textDocument/hover" => self.answer(request, Server::hover),
            "textDocument/definition" => self.answer(request, Server::definition),
            "textDocument/completion" => self.answer(request, Server::completion),
            "textDocument/signatureHelp" => self.answer(request, Server::signature_help),
            "textDocument/semanticTokens/full" => self.answer(request, Server::semantic_tokens),
            "textDocument/semanticTokens/range" => {
                self.answer(request, Server::semantic_tokens_range);
            }
            "textDocument/documentSymbol" => self.answer(request, Server::document_symbols),
            "workspace/symbol" => self.answer(request, Server::workspace_symbols),
            "textDocument/references" => self.answer(request, Server::references),
            "textDocument/documentHighlight" => self.answer(request, Server::highlight),
            "textDocument/prepareCallHierarchy" => {
                self.answer(request, Server::prepare_call_hierarchy);
            }
            "callHierarchy/incomingCalls" => self.answer(request, Server::incoming_calls),
            "callHierarchy/outgoingCalls" => self.answer(request, Server::outgoing_calls),
            "textDocument/prepareRename" => self.answer_or_refuse(request, Server::prepare_rename),
            "textDocument/rename" => self.answer_or_refuse(request, Server::rename),
            _ => refuse(self.connection, request, ErrorCode::MethodNotFound),
        }
    }

    /// Answers `request` with what `handler` makes of its params; params
    /// that aren't what the method takes get `InvalidParams`.
    fn answer<P: DeserializeOwned, R: serde::Serialize>(
        &mut self,
        request: Request,
        handler: impl FnOnce(&mut Self, P) -> R,
    ) {
        let response = match serde_json::from_value::<P>(request.params) {
            Ok(params) => {
                let result = handler(self, params);
                // The result is plain data, which always serializes.
                Response::new_ok(
                    request.id,
                    serde_json::to_value(result).unwrap_or(Value::Null),
                )
            }
            Err(e) => Response::new_err(
                request.id,
                ErrorCode::InvalidParams as i32,
                format!("the params of {}: {e}", request.method),
            ),
        };
        send(self.connection, response.into());
    }

    /// Answers `request` with what `handler` makes of its params; a handler
    /// that refuses gives `RequestFailed` with its reason.
    fn answer_or_refuse<P: DeserializeOwned, R: serde::Serialize>(
        &mut self,
        request: Request,
        handler: impl FnOnce(&mut Self, P) -> Result<R, String>,
    ) {
        let response = match serde_json::from_value::<P>(request.params) {
            Ok(params) => match handler(self, params) {
                Ok(result) => Response::new_ok(
                    request.id,
                    serde_json::to_value(result).unwrap_or(Value::Null),
                ),
                Err(reason) => Response::new_err(request.id, REQUEST_FAILED, reason),
            },
            Err(e) => Response::new_err(
                request.id,
                ErrorCode::InvalidParams as i32,
                format!("the params of {}: {e}", request.method),
            ),
        };
        send(self.connection, response.into());
    }

    /// The quick fixes for the findings `params.range` overlaps or touches,
    /// from the pass that is owed run first, so that every edit is for the
    /// text the client has. `None` when the document isn't open.
    fn code_action(&mut self, params: CodeActionParams) -> Option<Vec<CodeActionOrCommand>> {
        if self.pass_due.is_some() {
            self.pass();
        }
        let CodeActionParams {
            text_document,
            range,
            context,
            ..
        } = params;
        let document = self.documents.get(&text_document.uri)?;
        let (uri, versioned) = (&text_document.uri, self.client.versioned);
        // Without `only` a client wants the actions of a place, and fixing
        // the whole document takes several lint runs.
        let only = context.only.as_deref();
        let quick = only.is_none_or(|o| actions::asks_for(o, CodeActionKind::QUICKFIX.as_str()));
        let all = only.is_some_and(|o| actions::asks_for(o, actions::FIX_ALL));
        if !quick && !all {
            return Some(Vec::new());
        }
        let checked = self.checked.get(uri.as_str())?;
        let mut found = if quick {
            actions::actions(uri, checked, range, versioned)
        } else {
            Vec::new()
        };
        if all {
            found.extend(actions::fix_all_action(
                uri,
                checked,
                &document.text,
                versioned,
            ));
        }
        Some(found)
    }

    fn publish(&self, uri: Uri, version: Option<i32>, diagnostics: Vec<Diagnostic>) {
        self.notify(
            "textDocument/publishDiagnostics",
            &PublishDiagnosticsParams {
                uri,
                diagnostics,
                version,
            },
        );
    }

    fn notify(&self, method: &str, params: &impl serde::Serialize) {
        // These params are plain data, which always serializes.
        let params = serde_json::to_value(params).unwrap_or(Value::Null);
        send(
            self.connection,
            Notification::new(method.to_owned(), params).into(),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(all: &[&str]) -> BTreeSet<PathBuf> {
        all.iter().map(PathBuf::from).collect()
    }

    fn walked(files: &[&str]) -> Walked {
        Walked {
            files: paths(files),
            ignored: BTreeSet::new(),
        }
    }

    /// A server with nothing open, whose idle read is due.
    fn idle_server<'a>(connection: &'a Connection, folder: &Path) -> Server<'a> {
        std::fs::write(folder.join("plume.toml"), "").unwrap();
        let mut server = Server::new(
            connection,
            vec![folder.to_owned()],
            ClientSupport::default(),
            None,
        );
        server.probes = server.session.as_ref().map(Session::probes).unwrap();
        server.probes.exists = (0..3)
            .map(|i| (folder.join(i.to_string()), false))
            .collect();
        server.verify_due = Some(Instant::now());
        server
    }

    fn change() -> Notification {
        let document = serde_json::json!({
            "uri": "file:///w/a.tcl", "languageId": "tcl", "version": 1, "text": ""
        });
        Notification::new(
            "textDocument/didOpen".to_owned(),
            serde_json::json!({ "textDocument": document }),
        )
    }

    #[test]
    fn a_queued_message_is_taken_before_a_slice() {
        let dir = tempfile::tempdir().unwrap();
        let (connection, client) = Connection::memory();
        let mut server = idle_server(&connection, dir.path());
        client.sender.send(change().into()).unwrap();
        assert!(matches!(server.turn(false), Turn::Message(_)));
        assert!(server.idle.is_none());
        assert!(matches!(server.turn(false), Turn::Again));
        drop(client);
    }

    #[test]
    fn an_edit_between_two_slices_drops_the_read() {
        let dir = tempfile::tempdir().unwrap();
        let (connection, _client) = Connection::memory();
        let mut server = idle_server(&connection, dir.path());
        // A read that doesn't end in one slice.
        server.idle = Some(IdleRead::default());
        server.notified(change());
        assert!(server.idle.is_none() && server.pass_due.is_some());
    }

    #[test]
    fn a_pass_is_full_when_the_workspace_may_be_another() {
        let registry = Arc::new(Registry::bundled());
        let other = Arc::new(Registry::bundled());
        let shape = |roots: &[&str], packages: &[&str], registries: &[&Arc<Registry>]| Shape {
            interpreters: Vec::new(),
            roots: roots.iter().map(PathBuf::from).collect(),
            package_paths: packages.iter().map(PathBuf::from).collect(),
            registries: registries.iter().map(|r| Arc::clone(r)).collect(),
            envs: BTreeMap::new(),
        };
        let same = || shape(&["/w", "/x"], &["/p"], &[&registry, &other]);
        let built = Built {
            shape: same(),
            walked: walked(&["/w/a.tcl", "/w/b.tcl"]),
        };
        // (what, asked, moved, the shape now) -> full
        let table = [
            ("an edit", false, paths(&[]), same(), false),
            (
                "files of the walk opened, closed or reported",
                false,
                paths(&["/w/a.tcl", "/w/b.tcl"]),
                same(),
                false,
            ),
            (
                "the same registries in another order",
                false,
                paths(&[]),
                shape(&["/w", "/x"], &["/p"], &[&other, &registry]),
                false,
            ),
            ("asked for", true, paths(&[]), same(), true),
            (
                "a file the walk didn't find",
                false,
                paths(&["/w/a.tcl", "/w/new.tcl"]),
                same(),
                true,
            ),
            (
                "other roots",
                false,
                paths(&[]),
                shape(&["/w"], &["/p"], &[&registry, &other]),
                true,
            ),
            (
                "the roots in another order",
                false,
                paths(&[]),
                shape(&["/x", "/w"], &["/p"], &[&registry, &other]),
                true,
            ),
            (
                "other package paths",
                false,
                paths(&[]),
                shape(&["/w", "/x"], &[], &[&registry, &other]),
                true,
            ),
            (
                "a registry fewer",
                false,
                paths(&[]),
                shape(&["/w", "/x"], &["/p"], &[&registry]),
                true,
            ),
            (
                "another registry that says the same",
                false,
                paths(&[]),
                shape(
                    &["/w", "/x"],
                    &["/p"],
                    &[&registry, &Arc::new(Registry::bundled())],
                ),
                true,
            ),
        ];
        for (what, asked, moved, now, full) in table {
            assert_eq!(
                must_be_full(asked, Some(&built), &moved, &now),
                full,
                "{what}"
            );
        }
        // The first pass, and the one after a broken session.
        assert!(must_be_full(false, None, &paths(&[]), &same()));
    }

    /// The environments are compared by value, for each file.
    #[test]
    fn a_pass_is_full_when_an_environment_changed() {
        let shape = |envs: &[(&str, &str)]| Shape {
            envs: envs
                .iter()
                .map(|(file, dir)| {
                    let env = BTreeMap::from([("DIR".to_owned(), (*dir).to_owned())]);
                    (PathBuf::from(file), Arc::new(env))
                })
                .collect(),
            ..Shape::default()
        };
        let built = Built {
            shape: shape(&[("/w/a.tcl", "x"), ("/w/b.tcl", "y")]),
            walked: walked(&["/w/a.tcl", "/w/b.tcl", "/w/c.tcl"]),
        };
        for (envs, full) in [
            (&[("/w/a.tcl", "x"), ("/w/b.tcl", "y")][..], false),
            (&[("/w/a.tcl", "x"), ("/w/c.tcl", "y")], false),
            (&[("/w/a.tcl", "x")], false),
            (&[("/w/a.tcl", "y"), ("/w/b.tcl", "x")], true),
            (&[("/w/a.tcl", "x"), ("/w/c.tcl", "z")], true),
        ] {
            let now = shape(envs);
            assert_eq!(
                must_be_full(false, Some(&built), &paths(&[]), &now),
                full,
                "{envs:?}"
            );
        }
    }
}

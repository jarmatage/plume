//! `plume server`: a test client speaks LSP to the binary over stdio and
//! compares what it publishes with what `plume check --format json` prints.
//!
//! Every `plume` runs isolated from the developer's machine, as in
//! `cli_workspace.rs`: `XDG_CONFIG_HOME` and `HOME` point at an empty
//! directory, `PATH` is empty (no `tclsh` to find) and `TCLLIBPATH` is
//! unset.

mod common;

#[cfg(unix)]
use common::{executable, quoted};
use std::collections::{HashMap, VecDeque};
use std::fs;
use std::io::{BufReader, Read, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use lsp_server::{Message, Notification, Request, RequestId, Response};
use serde_json::{Value, json};

/// How long the client waits for a message before the test fails.
const TIMEOUT: Duration = Duration::from_secs(10);

/// A finding as `((start line, start character), (end line, end character),
/// rule, message)`, positions 0-based.
type Row = ((u64, u64), (u64, u64), String, String);

/// `((start line, start character), (end line, end character))`, 0-based.
type Span = ((u64, u64), (u64, u64));

/// A span as an LSP `Range`.
fn lsp_range(((l1, c1), (l2, c2)): Span) -> Value {
    json!({
        "start": {"line": l1, "character": c1},
        "end": {"line": l2, "character": c2},
    })
}

/// An LSP `Range` as a span.
fn span(range: &Value) -> Span {
    let at = |p: &Value| {
        (
            p["line"].as_u64().unwrap(),
            p["character"].as_u64().unwrap(),
        )
    };
    (at(&range["start"]), at(&range["end"]))
}

/// The byte offset of an LSP position in `text`: lines end at `\r\n`, `\n`
/// and `\r`, characters are UTF-16 units, and a character past the end of
/// its line is the line's end.
fn offset(text: &str, (line, character): (u64, u64)) -> usize {
    let mut starts = vec![0];
    let mut chars = text.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        match c {
            '\r' if chars.peek().is_some_and(|&(_, next)| next == '\n') => {}
            '\r' | '\n' => starts.push(i + 1),
            _ => {}
        }
    }
    let Some(&start) = starts.get(usize::try_from(line).unwrap()) else {
        return text.len();
    };
    let mut units = 0;
    for (i, c) in text[start..].char_indices() {
        if units >= character || c == '\r' || c == '\n' {
            return start + i;
        }
        units += u64::try_from(c.len_utf16()).unwrap();
    }
    text.len()
}

/// `text` with `edits` applied: a `TextEdit[]`, or a `WorkspaceEdit` of
/// one document in either shape (`changes` or `documentChanges`).
fn apply(text: &str, edits: &Value) -> String {
    let list = if let Some(list) = edits.as_array() {
        list.clone()
    } else if let Some(changes) = edits["changes"].as_object() {
        assert_eq!(changes.len(), 1, "{edits}");
        changes.values().next().unwrap().as_array().unwrap().clone()
    } else {
        let changes = edits["documentChanges"].as_array().unwrap();
        assert_eq!(changes.len(), 1, "{edits}");
        changes[0]["edits"].as_array().unwrap().clone()
    };
    let mut resolved: Vec<(usize, usize, &str)> = list
        .iter()
        .map(|edit| {
            let (start, end) = span(&edit["range"]);
            (
                offset(text, start),
                offset(text, end),
                edit["newText"].as_str().unwrap(),
            )
        })
        .collect();
    // Edits at one place apply in their order: the last is replaced first.
    resolved.sort_by_key(|&(start, _, _)| start);
    let mut out = text.to_owned();
    for (start, end, new) in resolved.into_iter().rev() {
        out.replace_range(start..end, new);
    }
    out
}

#[test]
fn the_test_client_applies_edits_as_lsp_says() {
    let edit = |range: Span, new: &str| json!({"range": lsp_range(range), "newText": new});
    // Line endings of every kind, an astral character, a line past the end.
    let text = "a\r\nb\rc😀d\ne";
    assert_eq!(
        apply(text, &json!([edit(((2, 3), (2, 4)), "D")])),
        "a\r\nb\rc😀D\ne"
    );
    assert_eq!(
        apply(text, &json!([edit(((0, 1), (1, 0)), "")])),
        "ab\rc😀d\ne"
    );
    assert_eq!(
        apply(text, &json!([edit(((0, 9), (0, 9)), "!")])),
        "a!\r\nb\rc😀d\ne"
    );
    assert_eq!(
        apply(text, &json!([edit(((4, 0), (4, 0)), "!")])),
        "a\r\nb\rc😀d\ne!"
    );
    // Two inserts at one place keep their order.
    let two = json!([edit(((3, 0), (3, 0)), "1"), edit(((3, 0), (3, 0)), "2")]);
    assert_eq!(apply(text, &two), "a\r\nb\rc😀d\n12e");
    // Both shapes of a workspace edit.
    let edits = json!([edit(((3, 0), (3, 1)), "E")]);
    let changes = json!({"changes": {"file:///a.tcl": edits}});
    let versioned = json!({"documentChanges": [{
        "textDocument": {"uri": "file:///a.tcl", "version": 1},
        "edits": edits,
    }]});
    assert_eq!(apply(text, &changes), "a\r\nb\rc😀d\nE");
    assert_eq!(apply(text, &versioned), "a\r\nb\rc😀d\nE");
}

/// What `plume format --stdin-filename <file> -` run in `dir` prints for
/// `text`, and its exit code.
fn cli_format(dir: &Path, file: &str, text: &str) -> (String, Option<i32>) {
    let home = tempfile::tempdir().unwrap();
    let mut child = plume(dir, home.path())
        .args(["format", "--stdin-filename", file, "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(text.as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    (
        String::from_utf8(output.stdout).unwrap(),
        output.status.code(),
    )
}

/// A fix of `plume check --format json`: its message, and each edit's span
/// (0-based, characters) and replacement.
type CliFix = (String, Vec<(Span, String)>);

/// The `fix` of each finding `plume check --format json <file>` prints when
/// run in `dir`, in the order of the findings.
fn cli_fixes(dir: &Path, file: &str) -> Vec<Option<CliFix>> {
    let home = tempfile::tempdir().unwrap();
    let output = plume(dir, home.path())
        .args(["check", "--format", "json", file])
        .output()
        .unwrap();
    let findings: Value = serde_json::from_slice(&output.stdout).unwrap();
    let at = |p: &Value| {
        (
            p["line"].as_u64().unwrap() - 1,
            p["column"].as_u64().unwrap() - 1,
        )
    };
    findings
        .as_array()
        .unwrap()
        .iter()
        .map(|finding| {
            let fix = finding.get("fix")?;
            let edits = fix["edits"]
                .as_array()
                .unwrap()
                .iter()
                .map(|edit| {
                    (
                        (at(&edit["range"]["start"]), at(&edit["range"]["end"])),
                        edit["replacement"].as_str().unwrap().to_owned(),
                    )
                })
                .collect();
            Some((fix["message"].as_str().unwrap().to_owned(), edits))
        })
        .collect()
}

/// A directory holding `files`, with no `plume.toml` above it.
fn setup(files: &[(&str, &str)]) -> tempfile::TempDir {
    // Canonical, as `plume` reports the paths below its cwd: a temp dir
    // behind a symlink would otherwise be spelled two ways.
    let temp = fs::canonicalize(std::env::temp_dir()).unwrap();
    let dir = tempfile::tempdir_in(temp).unwrap();
    // A stray `plume.toml` above the temp dir would govern every test.
    let stray = dir.path().ancestors().map(|a| a.join("plume.toml"));
    assert!(
        stray.clone().all(|p| !p.exists()),
        "{:?}",
        stray.collect::<Vec<_>>()
    );
    for (name, content) in files {
        let p = dir.path().join(name);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(p, content).unwrap();
    }
    dir
}

/// A `plume` command run in `dir`, isolated from the developer's machine.
fn plume(dir: &Path, home: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_plume"));
    command
        .current_dir(dir)
        .env("XDG_CONFIG_HOME", home)
        .env("XDG_CACHE_HOME", home.join("cache"))
        .env("HOME", home)
        .env("PATH", "")
        .env_remove("TCLLIBPATH");
    command
}

/// The findings `plume check --format json <file>` prints when run in
/// `dir`, positions made 0-based.
fn cli_json(dir: &Path, file: &str) -> Vec<Row> {
    cli_json_with(dir, tempfile::tempdir().unwrap().path(), file)
}

/// [`cli_json`] with `home` as the user's home and config directory.
fn cli_json_with(dir: &Path, home: &Path, file: &str) -> Vec<Row> {
    let output = plume(dir, home)
        .args(["check", "--format", "json", file])
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let findings: Value = serde_json::from_str(&stdout)
        .unwrap_or_else(|e| panic!("{e}: {stdout:?} {:?}", output.stderr));
    let position = |at: &Value| {
        (
            at["line"].as_u64().unwrap() - 1,
            at["column"].as_u64().unwrap() - 1,
        )
    };
    findings
        .as_array()
        .unwrap()
        .iter()
        .map(|finding| {
            (
                position(&finding["range"]["start"]),
                position(&finding["range"]["end"]),
                finding["rule"].as_str().unwrap().to_owned(),
                finding["message"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

/// What `plume check <file>` run in `dir` with `home` writes to stderr,
/// without the `plume: <kind>: ` each line starts with.
fn cli_stderr(dir: &Path, home: &Path, file: &str, kind: &str) -> Vec<String> {
    let output = plume(dir, home).args(["check", file]).output().unwrap();
    let prefix = format!("plume: {kind}: ");
    String::from_utf8_lossy(&output.stderr)
        .lines()
        .map(|line| {
            line.strip_prefix(&prefix)
                .unwrap_or_else(|| panic!("{line:?} is not {kind:?}"))
                .to_owned()
        })
        .collect()
}

/// The `file` URI of an absolute path, escaped as the server escapes the
/// URIs it makes: a temp directory's path may hold any character.
fn uri_of(path: &Path) -> String {
    let mut uri = String::from("file://");
    for &byte in path.to_str().unwrap().as_bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~/".contains(&byte) {
            uri.push(char::from(byte));
        } else {
            // Writing to a `String` cannot fail.
            let _ = std::fmt::Write::write_fmt(&mut uri, format_args!("%{byte:02X}"));
        }
    }
    uri
}

/// The rows of a `textDocument/publishDiagnostics` notification's params.
fn rows(params: &Value) -> Vec<Row> {
    let position = |at: &Value| {
        (
            at["line"].as_u64().unwrap(),
            at["character"].as_u64().unwrap(),
        )
    };
    params["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|diagnostic| {
            (
                position(&diagnostic["range"]["start"]),
                position(&diagnostic["range"]["end"]),
                diagnostic["code"].as_str().unwrap().to_owned(),
                diagnostic["message"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

/// A language client connected to a `plume server` process.
struct Client {
    child: Child,
    stdin: Option<ChildStdin>,
    /// The server's messages, read by a thread so that a wait can time out.
    incoming: Receiver<Message>,
    /// Messages read while waiting for another one, oldest first.
    backlog: VecDeque<Message>,
    next_id: i32,
    /// The last version sent of each open document, by URI.
    versions: HashMap<String, i32>,
    /// The `initialize` result.
    initialized: Value,
    _home: tempfile::TempDir,
}

impl Client {
    /// Starts a server in an empty directory of its own and initializes it
    /// with `folder` as the one workspace folder, or with none.
    fn start(folder: Option<&Path>) -> Client {
        Client::start_in(tempfile::tempdir().unwrap(), folder)
    }

    /// [`Client::start`] with `home` as the server's `HOME` and
    /// `XDG_CONFIG_HOME`; the server runs in its `cwd` directory.
    fn start_in(home: tempfile::TempDir, folder: Option<&Path>) -> Client {
        let folders = match folder {
            Some(folder) => json!([{"uri": uri_of(folder), "name": "folder"}]),
            None => Value::Null,
        };
        Client::start_with(
            home,
            json!({"processId": null, "rootUri": null, "capabilities": {}, "workspaceFolders": folders}),
        )
    }

    /// Starts a server and initializes it with `params`.
    fn start_with(home: tempfile::TempDir, params: Value) -> Client {
        Client::spawn_in(home).initialize(params)
    }

    /// [`Client::start`] in `folder` with the client's `capabilities`.
    fn start_with_capabilities(folder: &Path, capabilities: &Value) -> Client {
        Client::start_with(
            tempfile::tempdir().unwrap(),
            json!({"capabilities": capabilities,
                   "workspaceFolders": [{"uri": uri_of(folder), "name": "folder"}]}),
        )
    }

    /// Sends `initialize` with `params`, and `initialized`.
    fn initialize(mut self, params: Value) -> Client {
        let response = self.request("initialize", params);
        self.initialized = response.response_result.expect("an initialize result");
        self.notify("initialized", json!({}));
        self
    }

    /// Starts a server in an empty directory of its own, and says nothing
    /// to it yet.
    fn spawn() -> Client {
        Client::spawn_in(tempfile::tempdir().unwrap())
    }

    fn spawn_in(home: tempfile::TempDir) -> Client {
        Client::spawn_as(home, |_| {})
    }

    /// Starts a server in the `cwd` directory of `home`, as the command
    /// `adjust` has changed, and says nothing to it yet.
    fn spawn_as(home: tempfile::TempDir, adjust: impl FnOnce(&mut Command)) -> Client {
        let cwd = home.path().join("cwd");
        fs::create_dir_all(&cwd).unwrap();
        let mut command = plume(&cwd, home.path());
        command
            .arg("server")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
        adjust(&mut command);
        let mut child = command.spawn().unwrap();
        let stdin = child.stdin.take();
        let mut stdout = BufReader::new(child.stdout.take().unwrap());
        let (sender, incoming) = mpsc::channel();
        std::thread::spawn(move || {
            while let Ok(Some(message)) = Message::read(&mut stdout) {
                if sender.send(message).is_err() {
                    break;
                }
            }
        });
        Client {
            child,
            stdin,
            incoming,
            backlog: VecDeque::new(),
            next_id: 0,
            versions: HashMap::new(),
            initialized: Value::Null,
            _home: home,
        }
    }

    fn send(&mut self, message: &Message) {
        let stdin = self.stdin.as_mut().expect("the server's stdin is open");
        message.write(stdin).expect("the server reads its stdin");
    }

    fn notify(&mut self, method: &str, params: Value) {
        self.send(&Notification::new(method.to_owned(), params).into());
    }

    /// Sends a request and waits for its response.
    fn request(&mut self, method: &str, params: Value) -> Response {
        self.next_id += 1;
        let id = RequestId::from(self.next_id);
        self.send(&Request::new(id.clone(), method.to_owned(), params).into());
        let message = self.wait(
            &format!("the response to {method}"),
            |message| matches!(message, Message::Response(response) if response.id == id),
        );
        match message {
            Message::Response(response) => response,
            _ => unreachable!(),
        }
    }

    /// The oldest message that `wanted` accepts: one read earlier, else the
    /// next to arrive. The test fails after [`TIMEOUT`], or when the server
    /// exits first.
    fn wait(&mut self, what: &str, wanted: impl Fn(&Message) -> bool) -> Message {
        if let Some(at) = self.backlog.iter().position(&wanted) {
            return self.backlog.remove(at).unwrap();
        }
        loop {
            match self.incoming.recv_timeout(TIMEOUT) {
                Ok(message) if wanted(&message) => return message,
                Ok(message) => self.backlog.push_back(message),
                Err(e) => panic!("no {what} from the server: {e}"),
            }
        }
    }

    /// Opens the document at `path` with `text`, as version 1.
    fn open(&mut self, path: &Path, text: &str) {
        self.open_uri(&uri_of(path), text);
    }

    fn open_uri(&mut self, uri: &str, text: &str) {
        self.versions.insert(uri.to_owned(), 1);
        self.notify(
            "textDocument/didOpen",
            json!({"textDocument": {"uri": uri, "languageId": "tcl", "version": 1, "text": text}}),
        );
    }

    /// Replaces the whole text of the open document at `path`.
    fn change(&mut self, path: &Path, text: &str) {
        let uri = uri_of(path);
        let version = self.versions.get_mut(&uri).expect("an open document");
        *version += 1;
        let version = *version;
        self.notify(
            "textDocument/didChange",
            json!({
                "textDocument": {"uri": uri, "version": version},
                "contentChanges": [{"text": text}],
            }),
        );
    }

    /// Closes the open document at `path`.
    fn close(&mut self, path: &Path) {
        let uri = uri_of(path);
        self.versions.remove(&uri);
        self.notify(
            "textDocument/didClose",
            json!({"textDocument": {"uri": uri}}),
        );
    }

    /// The next request the server sends, with `method`.
    fn server_request(&mut self, method: &str) -> Request {
        let wanted =
            |message: &Message| matches!(message, Message::Request(r) if r.method == method);
        match self.wait(&format!("a {method} request"), wanted) {
            Message::Request(request) => request,
            _ => unreachable!(),
        }
    }

    /// Tells the server that `changes` (path, type: 1 created, 2 changed,
    /// 3 deleted) happened on disk.
    fn watched(&mut self, changes: &[(&Path, u8)]) {
        let changes: Vec<Value> = changes
            .iter()
            .map(|(path, typ)| json!({"uri": uri_of(path), "type": typ}))
            .collect();
        self.notify(
            "workspace/didChangeWatchedFiles",
            json!({"changes": changes}),
        );
    }

    /// The type and the text of the next `window/showMessage`.
    fn message(&mut self) -> (u64, String) {
        let wanted = |message: &Message| matches!(message, Message::Notification(n) if n.method == "window/showMessage");
        match self.wait("window/showMessage", wanted) {
            Message::Notification(notification) => (
                notification.params["type"].as_u64().unwrap(),
                notification.params["message"].as_str().unwrap().to_owned(),
            ),
            _ => unreachable!(),
        }
    }

    /// The params of the next `textDocument/publishDiagnostics` for `uri`.
    fn published(&mut self, uri: &str) -> Value {
        let wanted = |message: &Message| {
            matches!(message, Message::Notification(n)
                if n.method == "textDocument/publishDiagnostics" && n.params["uri"] == uri)
        };
        match self.wait(&format!("diagnostics for {uri}"), wanted) {
            Message::Notification(notification) => notification.params,
            _ => unreachable!(),
        }
    }

    /// The findings of the next publish for the document at `path`.
    fn diagnostics(&mut self, path: &Path) -> Vec<Row> {
        rows(&self.published(&uri_of(path)))
    }

    /// The result of `textDocument/formatting` for the document at `path`.
    fn format(&mut self, path: &Path) -> Value {
        let params = json!({
            "textDocument": {"uri": uri_of(path)},
            "options": {"tabSize": 4, "insertSpaces": true},
        });
        let response = self.request("textDocument/formatting", params);
        response
            .response_result
            .unwrap_or_else(|e| panic!("formatting failed: {e:?}"))
    }

    /// The result of `textDocument/rangeFormatting` for the document at
    /// `path`.
    fn format_range(&mut self, path: &Path, range: Span) -> Value {
        let params = json!({
            "textDocument": {"uri": uri_of(path)},
            "range": lsp_range(range),
            "options": {"tabSize": 4, "insertSpaces": true},
        });
        let response = self.request("textDocument/rangeFormatting", params);
        response
            .response_result
            .unwrap_or_else(|e| panic!("range formatting failed: {e:?}"))
    }

    /// The actions of the kinds in `only` for the first lines of the
    /// document at `path`.
    fn actions_of(&mut self, path: &Path, only: &Value) -> Vec<Value> {
        let params = json!({
            "textDocument": {"uri": uri_of(path)},
            "range": lsp_range(((0, 0), (9, 0))),
            "context": {"diagnostics": [], "only": only},
        });
        let response = self.request("textDocument/codeAction", params);
        let result = response.response_result.expect("an answer");
        result.as_array().expect("a list of actions").clone()
    }

    /// The code actions for `range` of the document at `path`.
    fn actions(&mut self, path: &Path, range: Span) -> Vec<Value> {
        let params = json!({
            "textDocument": {"uri": uri_of(path)},
            "range": lsp_range(range),
            "context": {"diagnostics": []},
        });
        let response = self.request("textDocument/codeAction", params);
        let result = response
            .response_result
            .unwrap_or_else(|e| panic!("codeAction failed: {e:?}"));
        match result {
            Value::Null => Vec::new(),
            Value::Array(actions) => actions,
            other => panic!("not a list of actions: {other}"),
        }
    }

    /// Runs the pass that a change or a report owes, by asking for the code
    /// actions of the open document at `path`: the server runs that pass
    /// before it answers, so what it publishes has come by the response. The
    /// pass after a quiet time, which would publish the same, is still
    /// `VERIFY_AFTER` off, however slow the machine.
    fn run_owed_pass(&mut self, path: &Path) {
        self.actions(path, ((0, 0), (0, 0)));
    }

    /// The result of `method` for the position of the document at `uri`.
    fn at(&mut self, method: &str, uri: &str, (line, character): (u64, u64)) -> Value {
        let params = json!({
            "textDocument": {"uri": uri},
            "position": {"line": line, "character": character},
        });
        let response = self.request(method, params);
        response
            .response_result
            .unwrap_or_else(|e| panic!("{method} failed: {e:?}"))
    }

    /// The result of `textDocument/hover` at a position of the document at
    /// `path`.
    fn hover(&mut self, path: &Path, position: (u64, u64)) -> Value {
        self.at("textDocument/hover", &uri_of(path), position)
    }

    /// The result of `textDocument/definition` at a position of the
    /// document at `path`.
    fn definition(&mut self, path: &Path, position: (u64, u64)) -> Value {
        self.at("textDocument/definition", &uri_of(path), position)
    }

    /// The result of `textDocument/documentSymbol` for the document at
    /// `uri`.
    fn document_symbols(&mut self, uri: &str) -> Value {
        let response = self.request(
            "textDocument/documentSymbol",
            json!({"textDocument": {"uri": uri}}),
        );
        response
            .response_result
            .unwrap_or_else(|e| panic!("documentSymbol failed: {e:?}"))
    }

    /// The result of `workspace/symbol` for `query`.
    fn workspace_symbols(&mut self, query: &str) -> Value {
        let response = self.request("workspace/symbol", json!({"query": query}));
        response
            .response_result
            .unwrap_or_else(|e| panic!("workspace/symbol failed: {e:?}"))
    }

    /// Sends `shutdown` and `exit`; the server's exit code.
    fn shutdown(&mut self) -> Option<i32> {
        let response = self.request("shutdown", Value::Null);
        assert!(response.response_result.is_ok(), "{response:?}");
        self.notify("exit", Value::Null);
        self.exit_code()
    }

    /// Closes the server's stdin and waits for it to exit.
    fn exit_code(&mut self) -> Option<i32> {
        self.stdin = None;
        self.child.wait().unwrap().code()
    }

    /// The methods of the notifications and requests no test waited for,
    /// once the server has exited.
    fn leftovers(&mut self) -> Vec<String> {
        while let Ok(message) = self.incoming.recv_timeout(TIMEOUT) {
            self.backlog.push_back(message);
        }
        self.backlog
            .drain(..)
            .map(|message| match message {
                Message::Request(request) => request.method,
                Message::Notification(notification) => notification.method,
                Message::Response(response) => format!("response {:?}", response.id),
            })
            .collect()
    }
}

impl Drop for Client {
    /// A failed test must not leave its server running.
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

const UNCLOSED: &str = "proc f {} {\n    puts hi\n";
const CLOSED: &str = "proc f {} {\n    puts hi\n}\n";

#[test]
fn an_open_document_gets_the_findings_of_check() {
    let dir = setup(&[("a.tcl", UNCLOSED)]);
    let a = dir.path().join("a.tcl");
    let expected = cli_json(dir.path(), "a.tcl");
    assert_eq!(
        expected,
        [(
            (0, 10),
            (0, 11),
            "syntax-error".to_owned(),
            "missing close-brace".to_owned()
        )]
    );
    let mut client = Client::start(Some(dir.path()));
    client.open(&a, UNCLOSED);
    let published = client.published(&uri_of(&a));
    assert_eq!(rows(&published), expected);
    assert_eq!(published["version"], 1);
    let diagnostic = &published["diagnostics"][0];
    assert_eq!(diagnostic["severity"], 1);
    assert_eq!(diagnostic["source"], "plume");
    assert_eq!(client.shutdown(), Some(0));
}

#[test]
fn a_change_that_fixes_the_file_publishes_an_empty_list() {
    let dir = setup(&[("a.tcl", UNCLOSED)]);
    let a = dir.path().join("a.tcl");
    let mut client = Client::start(Some(dir.path()));
    client.open(&a, UNCLOSED);
    assert_eq!(client.diagnostics(&a).len(), 1);
    client.change(&a, CLOSED);
    let published = client.published(&uri_of(&a));
    assert_eq!(rows(&published), []);
    assert_eq!(published["version"], 2);
    assert_eq!(client.shutdown(), Some(0));
}

#[test]
fn a_change_in_a_sourced_file_changes_the_diagnostics_of_its_caller() {
    let (main, one, two) = (
        "source b.tcl\nf 1\n",
        "proc f {x} {}\n",
        "proc f {x y} {}\n",
    );
    let dir = setup(&[("a.tcl", main), ("b.tcl", one)]);
    let (a, b) = (dir.path().join("a.tcl"), dir.path().join("b.tcl"));
    let mut client = Client::start(Some(dir.path()));
    client.open(&a, main);
    client.open(&b, one);
    assert_eq!(client.diagnostics(&a), []);
    assert_eq!(client.diagnostics(&b), []);
    // The unsaved text of `b.tcl` is what `a.tcl` sees.
    client.change(&b, two);
    let found = client.diagnostics(&a);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].2, "command-args");
    assert_eq!(found[0].3, "wrong # args: should be \"f x y\"");
    // And it is what the CLI reports once that text is saved.
    fs::write(&b, two).unwrap();
    assert_eq!(found, cli_json(dir.path(), "a.tcl"));
    assert_eq!(client.shutdown(), Some(0));
}

#[test]
fn a_rule_the_config_ignores_is_not_published() {
    let text = REDUNDANT;
    let plain = setup(&[("a.tcl", text)]);
    let configured = setup(&[
        ("a.tcl", text),
        ("plume.toml", "ignore = [\"redundant-expr\"]\n"),
    ]);
    for (dir, rules) in [(&plain, vec!["redundant-expr"]), (&configured, vec![])] {
        let a = dir.path().join("a.tcl");
        let expected = cli_json(dir.path(), "a.tcl");
        let found: Vec<&str> = expected.iter().map(|row| row.2.as_str()).collect();
        assert_eq!(found, rules);
        let mut client = Client::start(Some(dir.path()));
        client.open(&a, text);
        assert_eq!(client.diagnostics(&a), expected);
        assert_eq!(client.shutdown(), Some(0));
    }
}

#[test]
fn initialize_offers_sync_formatting_quick_fixes_navigation_references_completion_and_folders() {
    let mut client = Client::start(None);
    assert_eq!(
        client.initialized,
        json!({
            "capabilities": {
                "textDocumentSync": {"openClose": true, "change": 1},
                "documentFormattingProvider": true,
                "documentRangeFormattingProvider": true,
                "codeActionProvider": {"codeActionKinds": ["quickfix", "source.fixAll.plume"]},
                "hoverProvider": true,
                "definitionProvider": true,
                "documentSymbolProvider": true,
                "workspaceSymbolProvider": true,
                "referencesProvider": true,
                "documentHighlightProvider": true,
                "renameProvider": {"prepareProvider": true},
                "callHierarchyProvider": true,
                "completionProvider": {"triggerCharacters": ["$", ":", "-"]},
                "signatureHelpProvider": {"triggerCharacters": [" "]},
                "semanticTokensProvider": {
                    "legend": {
                        "tokenTypes": ["namespace", "class", "parameter", "variable",
                            "property", "function", "method", "keyword", "comment"],
                        "tokenModifiers": ["definition", "modification", "defaultLibrary"],
                    },
                    "range": true,
                    "full": true,
                },
                "workspace": {
                    "workspaceFolders": {"supported": true, "changeNotifications": true},
                },
            },
            "serverInfo": {"name": "plume", "version": env!("CARGO_PKG_VERSION")},
        })
    );
    assert_eq!(client.shutdown(), Some(0));
}

#[test]
fn the_server_exits_1_when_its_input_ends() {
    // Before `initialize`, after it, and after `shutdown` without `exit`.
    assert_eq!(Client::spawn().exit_code(), Some(1));
    assert_eq!(Client::start(None).exit_code(), Some(1));
    let mut client = Client::start(None);
    assert!(
        client
            .request("shutdown", Value::Null)
            .response_result
            .is_ok()
    );
    assert_eq!(client.exit_code(), Some(1));
}

#[test]
fn exit_without_shutdown_is_exit_code_1() {
    let mut client = Client::start(None);
    client.notify("exit", Value::Null);
    assert_eq!(client.exit_code(), Some(1));
    let mut client = Client::spawn();
    client.notify("exit", Value::Null);
    assert_eq!(client.exit_code(), Some(1));
}

/// The error code of a response.
fn error_code(response: &Response) -> Option<i32> {
    response.response_result.as_ref().err().map(|e| e.code)
}

#[test]
fn requests_the_server_does_not_answer_get_an_error() {
    let folding = json!({"textDocument": {"uri": "file:///a.tcl"}});
    // Before `initialize`: ServerNotInitialized.
    let mut client = Client::spawn();
    let response = client.request("textDocument/foldingRange", folding.clone());
    assert_eq!(error_code(&response), Some(-32002));
    let response = client.request("initialize", json!({"capabilities": {}}));
    assert!(response.response_result.is_ok(), "{response:?}");
    // After it: MethodNotFound, and InvalidRequest for a second `initialize`.
    let response = client.request("textDocument/foldingRange", folding.clone());
    assert_eq!(error_code(&response), Some(-32601));
    let response = client.request("initialize", json!({"capabilities": {}}));
    assert_eq!(error_code(&response), Some(-32600));
    // After `shutdown`: InvalidRequest.
    assert!(
        client
            .request("shutdown", Value::Null)
            .response_result
            .is_ok()
    );
    let response = client.request("textDocument/foldingRange", folding);
    assert_eq!(error_code(&response), Some(-32600));
    client.notify("exit", Value::Null);
    assert_eq!(client.exit_code(), Some(0));
}

#[test]
fn notifications_the_server_cannot_use_are_ignored() {
    let dir = setup(&[("a.tcl", UNCLOSED)]);
    let a = dir.path().join("a.tcl");
    let mut client = Client::start(Some(dir.path()));
    // An unknown method, params of the wrong shape, a URI that isn't one,
    // and a change of a document that isn't open.
    client.notify("workspace/didChangeConfiguration", json!({"settings": {}}));
    client.notify("$/setTrace", json!({"value": "off"}));
    client.notify("textDocument/didOpen", json!({"textDocument": 3}));
    client.notify("textDocument/didOpen", Value::Null);
    client.notify(
        "textDocument/didOpen",
        json!({"textDocument": {"uri": "not a uri", "languageId": "tcl", "version": 1, "text": "{"}}),
    );
    client.notify(
        "textDocument/didChange",
        json!({
            "textDocument": {"uri": uri_of(&dir.path().join("closed.tcl")), "version": 2},
            "contentChanges": [{"text": "{"}],
        }),
    );
    client.notify(
        "textDocument/didClose",
        json!({"textDocument": {"uri": uri_of(&dir.path().join("closed.tcl"))}}),
    );
    client.open(&a, UNCLOSED);
    assert_eq!(client.diagnostics(&a).len(), 1);
    // The server still answers, and published nothing else.
    assert_eq!(client.shutdown(), Some(0));
    assert_eq!(client.leftovers(), [] as [&str; 0]);
}

#[test]
fn positions_count_utf16_units_and_the_byte_order_mark() {
    // `😀` is one character for the CLI and two units for a client; the
    // BOM is no column for the CLI and one character of line 0 for a client.
    let text = "\u{feff}set s \"😀\"; proc f {} {\r\nset t \"😀\"; proc g {} {\r\n";
    let dir = setup(&[("a.tcl", text)]);
    let a = dir.path().join("a.tcl");
    let expected = cli_json(dir.path(), "a.tcl");
    let mut client = Client::start(Some(dir.path()));
    client.open(&a, text);
    let found = client.diagnostics(&a);
    let spans = |rows: &[Row]| -> Vec<((u64, u64), (u64, u64))> {
        rows.iter().map(|row| (row.0, row.1)).collect()
    };
    // On line 1 the first finding is before the `😀` and the second after it.
    assert_eq!(
        spans(&expected),
        [((0, 21), (0, 22)), ((1, 4), (1, 5)), ((1, 21), (1, 22))]
    );
    assert_eq!(
        spans(&found),
        [((0, 23), (0, 24)), ((1, 4), (1, 5)), ((1, 22), (1, 23))]
    );
    let text_of = |rows: &[Row]| -> Vec<(String, String)> {
        rows.iter()
            .map(|row| (row.2.clone(), row.3.clone()))
            .collect()
    };
    assert_eq!(text_of(&found), text_of(&expected));
    assert_eq!(client.shutdown(), Some(0));
}

#[test]
fn a_burst_of_changes_is_answered_once_with_the_last_version() {
    let dir = setup(&[("a.tcl", CLOSED)]);
    let a = dir.path().join("a.tcl");
    let mut client = Client::start(Some(dir.path()));
    client.open(&a, CLOSED);
    assert_eq!(client.published(&uri_of(&a))["version"], 1);
    for _ in 0..20 {
        client.change(&a, UNCLOSED);
        client.change(&a, CLOSED);
    }
    client.change(&a, UNCLOSED);
    // The 41 changes arrive inside the debounce, so one pass answers them
    // all; a machine that stalls mid-burst may add a pass or two.
    let mut passes = 0;
    let published = loop {
        let published = client.published(&uri_of(&a));
        passes += 1;
        if published["version"] == 42 {
            break published;
        }
    };
    assert!(passes <= 5, "{passes} passes for one burst");
    assert_eq!(rows(&published).len(), 1);
    // The same findings under a new version are published again.
    client.change(&a, UNCLOSED);
    let published = client.published(&uri_of(&a));
    assert_eq!(published["version"], 43);
    assert_eq!(rows(&published).len(), 1);
    assert_eq!(client.shutdown(), Some(0));
    assert_eq!(client.leftovers(), [] as [&str; 0]);
}

/// One finding, of a rule that is on by default and has a safe fix.
const REDUNDANT: &str = "set x [expr {[expr {1 + 2}] * 3}]\n";
const MAIN: &str = "source b.tcl\nf 1\n";
const TWO_PARAMS: &str = "proc f {x y} {}\n";

/// The rule names of `rows`.
fn rules(rows: &[Row]) -> Vec<&str> {
    rows.iter().map(|row| row.2.as_str()).collect()
}

#[test]
fn a_broken_project_config_is_shown_once_and_its_files_get_nothing() {
    let dir = setup(&[
        ("a.tcl", REDUNDANT),
        ("plume.toml", "ignore = [\"redundant-exp\"]\n"),
    ]);
    let a = dir.path().join("a.tcl");
    let home = tempfile::tempdir().unwrap();
    let errors = cli_stderr(dir.path(), home.path(), "a.tcl", "error");
    assert_eq!(errors.len(), 1);
    assert!(
        errors[0].ends_with(
            "plume.toml:1: unknown rule \"redundant-exp\" in ignore \
             (did you mean \"redundant-expr\"?)"
        ),
        "{errors:?}"
    );
    let mut client = Client::start(Some(dir.path()));
    client.open(&a, REDUNDANT);
    assert_eq!(client.message(), (1, errors[0].clone()));
    assert_eq!(client.diagnostics(&a), []);
    // A second pass says nothing again.
    client.change(&a, UNCLOSED);
    let published = client.published(&uri_of(&a));
    assert_eq!(
        (rows(&published), &published["version"]),
        (vec![], &json!(2))
    );
    assert_eq!(client.shutdown(), Some(0));
    assert_eq!(client.leftovers(), [] as [&str; 0]);
}

#[test]
fn a_broken_user_config_governs_every_document() {
    let dir = setup(&[("a.tcl", UNCLOSED), ("sub/b.tcl", UNCLOSED)]);
    let (a, b) = (dir.path().join("a.tcl"), dir.path().join("sub/b.tcl"));
    let home = tempfile::tempdir().unwrap();
    fs::create_dir(home.path().join("plume")).unwrap();
    fs::write(home.path().join("plume/plume.toml"), "line-lenght = 1\n").unwrap();
    let errors = cli_stderr(dir.path(), home.path(), "a.tcl", "error");
    assert_eq!(errors.len(), 1);
    assert!(
        errors[0].contains("unknown key \"line-lenght\""),
        "{errors:?}"
    );

    let mut client = Client::start_in(home, Some(dir.path()));
    client.open(&a, UNCLOSED);
    client.open(&b, UNCLOSED);
    client.open_uri("untitled:Untitled-1", UNCLOSED);
    assert_eq!(client.message(), (1, errors[0].clone()));
    assert_eq!(client.diagnostics(&a), []);
    assert_eq!(client.diagnostics(&b), []);
    assert_eq!(rows(&client.published("untitled:Untitled-1")), []);
    // The server keeps running, and says it once.
    client.change(&a, CLOSED);
    assert_eq!(client.published(&uri_of(&a))["version"], 2);
    assert_eq!(client.shutdown(), Some(0));
    assert_eq!(client.leftovers(), [] as [&str; 0]);
}

#[test]
fn an_ignored_tclsh_is_a_warning_shown_once() {
    let dir = setup(&[
        ("a.tcl", UNCLOSED),
        ("plume.toml", "[project]\ntclsh = \"make\"\n"),
    ]);
    let a = dir.path().join("a.tcl");
    let home = tempfile::tempdir().unwrap();
    let warnings = cli_stderr(dir.path(), home.path(), "a.tcl", "warning");
    assert_eq!(warnings.len(), 1);
    assert!(
        warnings[0].contains("project.tclsh is ignored"),
        "{warnings:?}"
    );
    let mut client = Client::start(Some(dir.path()));
    client.open(&a, UNCLOSED);
    assert_eq!(client.message(), (2, warnings[0].clone()));
    // A warning stops nothing.
    assert_eq!(rules(&client.diagnostics(&a)), ["syntax-error"]);
    client.change(&a, CLOSED);
    assert_eq!(client.diagnostics(&a), []);
    assert_eq!(client.shutdown(), Some(0));
    assert_eq!(client.leftovers(), [] as [&str; 0]);
}

#[test]
fn without_a_folder_only_a_file_under_a_config_has_a_workspace() {
    // With the folder, `a.tcl` sees the proc of the file it sources.
    let plain = setup(&[("a.tcl", MAIN), ("b.tcl", TWO_PARAMS)]);
    let a = plain.path().join("a.tcl");
    let mut client = Client::start(Some(plain.path()));
    client.open(&a, MAIN);
    assert_eq!(rules(&client.diagnostics(&a)), ["command-args"]);
    assert_eq!(client.shutdown(), Some(0));

    // Without one it is linted alone: plume doesn't walk the directory
    // the editor happened to start it in.
    let mut client = Client::start(None);
    client.open(&a, MAIN);
    assert_eq!(client.diagnostics(&a), []);
    // Its own findings are still there.
    client.change(&a, UNCLOSED);
    assert_eq!(rules(&client.diagnostics(&a)), ["syntax-error"]);

    // A `plume.toml` makes its directory the root, folder or not.
    let project = setup(&[("a.tcl", MAIN), ("b.tcl", TWO_PARAMS), ("plume.toml", "")]);
    let in_project = project.path().join("a.tcl");
    client.open(&in_project, MAIN);
    assert_eq!(rules(&client.diagnostics(&in_project)), ["command-args"]);
    assert_eq!(client.shutdown(), Some(0));
    assert_eq!(client.leftovers(), [] as [&str; 0]);
}

#[test]
fn a_document_that_is_no_file_is_linted_alone() {
    let mut client = Client::start(None);
    client.open_uri("untitled:Untitled-1", UNCLOSED);
    let published = client.published("untitled:Untitled-1");
    assert_eq!(rules(&rows(&published)), ["syntax-error"]);
    assert_eq!(published["uri"], "untitled:Untitled-1");
    assert_eq!(client.shutdown(), Some(0));
}

#[test]
fn an_excluded_file_that_is_open_gets_its_findings() {
    let dir = setup(&[
        ("gen/a.tcl", UNCLOSED),
        ("gen/notes.txt", UNCLOSED),
        ("plume.toml", "exclude = [\"gen/\"]\n"),
    ]);
    // `plume check` skips the directory and checks a file named in it.
    let home = tempfile::tempdir().unwrap();
    let all = plume(dir.path(), home.path())
        .arg("check")
        .output()
        .unwrap();
    assert_eq!(all.status.code(), Some(0), "{all:?}");
    let expected = cli_json(dir.path(), "gen/a.tcl");
    assert_eq!(rules(&expected), ["syntax-error"]);

    let mut client = Client::start(Some(dir.path()));
    let a = dir.path().join("gen/a.tcl");
    client.open(&a, UNCLOSED);
    assert_eq!(client.diagnostics(&a), expected);
    // So does a file whose extension isn't a source file's.
    let notes = dir.path().join("gen/notes.txt");
    client.open(&notes, UNCLOSED);
    assert_eq!(
        client.diagnostics(&notes),
        cli_json(dir.path(), "gen/notes.txt")
    );
    assert_eq!(client.shutdown(), Some(0));
}

#[test]
fn closing_a_document_gives_the_others_its_text_on_disk() {
    let dir = setup(&[("a.tcl", MAIN), ("b.tcl", "proc f {x} {}\n")]);
    let (a, b) = (dir.path().join("a.tcl"), dir.path().join("b.tcl"));
    let mut client = Client::start(Some(dir.path()));
    client.open(&a, MAIN);
    assert_eq!(client.diagnostics(&a), []);
    // Unsaved: `f` takes two arguments, and `b.tcl` has a finding of its own.
    let edited = format!("{TWO_PARAMS}{REDUNDANT}");
    client.open(&b, &edited);
    assert_eq!(rules(&client.diagnostics(&a)), ["command-args"]);
    assert_eq!(rules(&client.diagnostics(&b)), ["redundant-expr"]);
    // Closed without saving: the list of `b.tcl` is cleared, with no
    // version, and `a.tcl` sees the file on disk again.
    client.close(&b);
    let published = client.published(&uri_of(&b));
    assert_eq!(
        (rows(&published), &published["version"]),
        (vec![], &Value::Null)
    );
    assert_eq!(client.diagnostics(&a), []);
    // Reopened, it is published again.
    client.open(&b, &edited);
    assert_eq!(rules(&client.diagnostics(&b)), ["redundant-expr"]);
    assert_eq!(rules(&client.diagnostics(&a)), ["command-args"]);
    assert_eq!(client.shutdown(), Some(0));
    assert_eq!(client.leftovers(), [] as [&str; 0]);
}

#[test]
fn the_folder_not_the_directory_the_server_runs_in_decides_the_settings() {
    // The server's own directory has a config that ignores the rule.
    let ignoring = || {
        let home = tempfile::tempdir().unwrap();
        fs::create_dir(home.path().join("cwd")).unwrap();
        fs::write(
            home.path().join("cwd/plume.toml"),
            "ignore = [\"redundant-expr\"]\n",
        )
        .unwrap();
        home
    };
    let dir = setup(&[
        ("a.tcl", REDUNDANT),
        ("b.tcl", TWO_PARAMS),
        ("main.tcl", MAIN),
    ]);
    let (a, main) = (dir.path().join("a.tcl"), dir.path().join("main.tcl"));
    let mut client = Client::start_in(ignoring(), Some(dir.path()));
    client.open(&a, REDUNDANT);
    assert_eq!(client.diagnostics(&a), cli_json(dir.path(), "a.tcl"));
    assert_eq!(rules(&cli_json(dir.path(), "a.tcl")), ["redundant-expr"]);
    // The folder is the workspace root too: a relative `source` is found.
    client.open(&main, MAIN);
    assert_eq!(client.diagnostics(&main), cli_json(dir.path(), "main.tcl"));
    assert_eq!(rules(&cli_json(dir.path(), "main.tcl")), ["command-args"]);
    // A document that is no file has the folder's settings.
    client.open_uri("untitled:Untitled-1", REDUNDANT);
    let published = client.published("untitled:Untitled-1");
    assert_eq!(rules(&rows(&published)), ["redundant-expr"]);
    assert_eq!(client.shutdown(), Some(0));

    // With no folder the server's directory is the cwd, for that document.
    let mut client = Client::start_in(ignoring(), None);
    client.open_uri("untitled:Untitled-1", REDUNDANT);
    assert_eq!(rows(&client.published("untitled:Untitled-1")), []);
    assert_eq!(client.shutdown(), Some(0));
}

#[test]
fn the_first_folder_else_the_root_uri_is_the_folder() {
    // `a.tcl` has a workspace, and so a `command-args` finding, only when
    // its directory is the folder.
    let dir = setup(&[("a.tcl", MAIN), ("b.tcl", TWO_PARAMS)]);
    let other = setup(&[]);
    let a = dir.path().join("a.tcl");
    let (here, elsewhere) = (uri_of(dir.path()), uri_of(other.path()));
    let folder = |uri: &str| json!({"uri": uri, "name": "folder"});
    let rows: &[(Value, &[&str])] = &[
        (
            json!({"capabilities": {}, "workspaceFolders": [folder(&here), folder(&elsewhere)]}),
            &["command-args"],
        ),
        // The second folder is a root too: `a.tcl` lies in it and is checked
        // under it, and a file of it sees the proc it sources, as it does
        // under the first folder.
        (
            json!({"capabilities": {}, "workspaceFolders": [folder(&elsewhere), folder(&here)]}),
            &["command-args"],
        ),
        // The folders win over `rootUri`, which is used when there are none.
        (
            json!({"capabilities": {}, "rootUri": elsewhere, "workspaceFolders": [folder(&here)]}),
            &["command-args"],
        ),
        (
            json!({"capabilities": {}, "rootUri": here, "workspaceFolders": null}),
            &["command-args"],
        ),
        (
            json!({"capabilities": {}, "rootUri": here}),
            &["command-args"],
        ),
        // `rootPath` is for a client that sends neither.
        (
            json!({"capabilities": {}, "rootPath": dir.path(), "rootUri": null}),
            &["command-args"],
        ),
        (
            json!({"capabilities": {}, "rootPath": dir.path()}),
            &["command-args"],
        ),
        // A `rootUri` that is no file is one all the same.
        (
            json!({"capabilities": {}, "rootPath": dir.path(), "rootUri": "untitled:x"}),
            &[],
        ),
        (json!({"capabilities": {}, "rootPath": "."}), &[]),
        (json!({"capabilities": {}, "workspaceFolders": []}), &[]),
        // A folder that is no file is no folder.
        (json!({"capabilities": {}, "rootUri": "untitled:x"}), &[]),
        (json!({"capabilities": {}}), &[]),
    ];
    for (params, expected) in rows {
        let mut client = Client::start_with(tempfile::tempdir().unwrap(), params.clone());
        client.open(&a, MAIN);
        assert_eq!(rules(&client.diagnostics(&a)), *expected, "{params}");
        assert_eq!(client.shutdown(), Some(0));
    }
}

#[test]
fn noqa_comments_suppress_as_in_the_cli() {
    // Both lines have the finding; the comment suppresses the first.
    let text = "set x [expr {[expr {1 + 2}] * 3}] ;# noqa: redundant-expr\n\
        set y [expr {[expr {1 + 2}] * 3}]\n";
    let dir = setup(&[("a.tcl", text)]);
    let a = dir.path().join("a.tcl");
    let expected = cli_json(dir.path(), "a.tcl");
    assert_eq!(expected.len(), 1);
    assert_eq!(
        (expected[0].0.0, expected[0].2.as_str()),
        (1, "redundant-expr")
    );
    let mut client = Client::start(Some(dir.path()));
    client.open(&a, text);
    assert_eq!(client.diagnostics(&a), expected);
    assert_eq!(client.shutdown(), Some(0));
}

#[test]
fn the_open_documents_are_checked_together() {
    // `a.tcl` requires a package that lies in an excluded directory.
    let dir = setup(&[
        ("a.tcl", "package require foo\nfoo::f 1\n"),
        (
            "vendor/foo/pkgIndex.tcl",
            "package ifneeded foo 1.0 [list source [file join $dir foo.tcl]]\n",
        ),
        (
            "vendor/foo/foo.tcl",
            "package provide foo 1.0\nproc foo::f {x y} {}\n",
        ),
        ("plume.toml", "exclude = [\"vendor/\"]\n"),
    ]);
    let index_text = fs::read_to_string(dir.path().join("vendor/foo/pkgIndex.tcl")).unwrap();
    let alone = cli_json(dir.path(), "a.tcl");
    assert_eq!(rules(&alone), ["package-not-found"]);
    // Named beside it, the index is a file of the workspace.
    let home = tempfile::tempdir().unwrap();
    let together = plume(dir.path(), home.path())
        .args(["check", "a.tcl", "vendor/foo/pkgIndex.tcl"])
        .output()
        .unwrap();
    let together = String::from_utf8_lossy(&together.stdout).into_owned();
    assert!(together.contains("command-args"), "{together}");
    assert!(!together.contains("package-not-found"), "{together}");

    let (a, index) = (
        dir.path().join("a.tcl"),
        dir.path().join("vendor/foo/pkgIndex.tcl"),
    );
    let mut client = Client::start(Some(dir.path()));
    client.open(&a, "package require foo\nfoo::f 1\n");
    assert_eq!(client.diagnostics(&a), alone);
    // Opening the index, unchanged, is naming it beside `a.tcl`.
    client.open(&index, &index_text);
    assert_eq!(rules(&client.diagnostics(&a)), ["command-args"]);
    assert_eq!(client.diagnostics(&index), []);
    client.close(&index);
    assert_eq!(client.diagnostics(&index), []);
    assert_eq!(client.diagnostics(&a), alone);
    assert_eq!(client.shutdown(), Some(0));
    assert_eq!(client.leftovers(), [] as [&str; 0]);
}

#[test]
fn messages_that_change_no_document_do_not_delay_the_check() {
    let dir = setup(&[("a.tcl", UNCLOSED)]);
    let a = dir.path().join("a.tcl");
    let mut client = Client::start(Some(dir.path()));
    client.open(&a, UNCLOSED);
    // A request every 20 ms, for longer than any pass takes: each one
    // arrives inside the debounce of the last.
    let wanted = |message: &Message| matches!(message, Message::Notification(n) if n.method == "textDocument/publishDiagnostics");
    let start = Instant::now();
    let mut asked = 0;
    while !client.backlog.iter().any(wanted) {
        assert!(
            start.elapsed() < TIMEOUT / 2,
            "nothing published while {asked} requests were answered"
        );
        let response = client.request("textDocument/foldingRange", json!({}));
        assert_eq!(error_code(&response), Some(-32601));
        asked += 1;
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(rules(&client.diagnostics(&a)), ["syntax-error"]);
    assert_eq!(client.shutdown(), Some(0));
    assert_eq!(client.leftovers(), [] as [&str; 0]);
}

/// A server whose stderr the test reads.
fn listened_to() -> Client {
    Client::spawn_as(tempfile::tempdir().unwrap(), |command| {
        command.stderr(Stdio::piped());
    })
    .initialize(json!({"processId": null, "rootUri": null, "capabilities": {}}))
}

/// What the server, which has exited, wrote on stderr.
fn errors_of(client: &mut Client) -> String {
    let mut stderr = String::new();
    let mut pipe = client.child.stderr.take().unwrap();
    pipe.read_to_string(&mut stderr).unwrap();
    stderr
}

/// Sends `body` as one frame, whatever it is.
fn send_frame(client: &mut Client, body: &[u8]) {
    let stdin = client.stdin.as_mut().unwrap();
    write!(stdin, "Content-Length: {}\r\n\r\n", body.len()).unwrap();
    stdin.write_all(body).unwrap();
    stdin.flush().unwrap();
}

#[test]
fn a_frame_that_is_no_message_is_skipped() {
    let mut client = listened_to();
    let long = format!("[{}]", "1".repeat(5000));
    send_frame(&mut client, long.as_bytes());
    send_frame(&mut client, b"{\"jsonrpc\": \"2.0\", \"method\": \"\xff\"}");
    send_frame(&mut client, b"not json");
    // The server still answers.
    assert_eq!(client.shutdown(), Some(0));
    let stderr = errors_of(&mut client);
    let lines: Vec<&str> = stderr.lines().collect();
    assert_eq!(lines.len(), 3, "{stderr:?}");
    for line in lines {
        assert!(
            line.starts_with("plume: error: skipped a message"),
            "{line}"
        );
        // It doesn't repeat the whole message.
        assert!(line.len() < 1000, "{line}");
    }
}

#[test]
fn a_header_the_server_cannot_read_ends_it_with_an_error() {
    let mut client = listened_to();
    let stdin = client.stdin.as_mut().unwrap();
    stdin.write_all(b"Content-Length: many\r\n\r\n").unwrap();
    stdin.flush().unwrap();
    assert_eq!(client.exit_code(), Some(1));
    let stderr = errors_of(&mut client);
    assert!(stderr.starts_with("plume: error: "), "{stderr:?}");
    assert_eq!(stderr.lines().count(), 1, "{stderr:?}");
}

/// A client that leaves a space, a `[` or an `é` in a URI is answered under
/// the encoded form.
#[test]
fn a_uri_with_raw_characters_is_the_document() {
    let dir = setup(&[("a [1] é.tcl", "")]);
    let path = dir.path().join("a [1] é.tcl");
    let raw = format!("{}/a [1] é.tcl", uri_of(dir.path()));
    let mut client = Client::start(Some(dir.path()));
    client.open_uri(&raw, UNCLOSED);
    let encoded = uri_of(&path);
    let found = rows(&client.published(&encoded));
    assert_eq!(rules(&found), ["syntax-error"]);
    client.notify(
        "textDocument/didChange",
        json!({"textDocument": {"uri": raw, "version": 2}, "contentChanges": [{"text": CLOSED}]}),
    );
    assert_eq!(rows(&client.published(&encoded)), []);
    client.notify(
        "textDocument/didClose",
        json!({"textDocument": {"uri": raw}}),
    );
    assert_eq!(rows(&client.published(&encoded)), []);
    assert_eq!(client.shutdown(), Some(0));
}

/// An editor sends a lone surrogate of a document as it is. It reads as
/// U+FFFD, one UTF-16 unit, so the columns after it are right; a pair and an
/// escaped backslash are left alone.
#[test]
fn a_change_with_a_lone_surrogate_keeps_its_columns() {
    let dir = setup(&[("a.tcl", "")]);
    let a = dir.path().join("a.tcl");
    let mut client = Client::start(Some(dir.path()));
    let text =
        |surrogate: &str| format!("set s \"{surrogate}\u{1f600}\\ud800\"; string length $s b\n");
    client.open(&a, &text("\u{fffd}"));
    let expected = client.diagnostics(&a);
    assert_eq!(rules(&expected), ["command-args"]);
    client.change(&a, "set x 1\n");
    client.diagnostics(&a);

    // As JSON, with the surrogate escaped and the pair too.
    let sent = serde_json::to_string(&text("LONE")).unwrap();
    let sent = sent
        .replace("LONE", "\\ud800")
        .replace('\u{1f600}', "\\ud83d\\ude00");
    let body = format!(
        r#"{{"jsonrpc":"2.0","method":"textDocument/didChange","params":{{"textDocument":{{"uri":{},"version":3}},"contentChanges":[{{"text":{sent}}}]}}}}"#,
        json!(uri_of(&a))
    );
    send_frame(&mut client, body.as_bytes());
    assert_eq!(client.diagnostics(&a), expected);
    assert_eq!(client.shutdown(), Some(0));
}

/// With an empty entry on `PATH`, the `tclsh` that runs is the one in the
/// directory the server runs in, as for any program the editor starts: not
/// one in the folder the editor opened.
#[cfg(unix)]
#[test]
fn a_tclsh_in_the_workspace_folder_is_not_run() {
    // The package is outside the workspace: only an interpreter's
    // `auto_path` finds it.
    let dir = setup(&[
        ("project/a.tcl", "package require foo\n"),
        (
            "lib/foo/pkgIndex.tcl",
            "package ifneeded foo 1.0 [list source [file join $dir foo.tcl]]\n",
        ),
        ("lib/foo/foo.tcl", "package provide foo 1.0\n"),
    ]);
    let folder = dir.path().join("project");
    let ran = dir.path().join("ran");
    executable(
        &folder.join("tclsh"),
        &format!(
            "#!/bin/sh\n[ \"$1\" = --probe ] && exit 0\n: > {}\n",
            quoted(ran.display())
        ),
    );
    let home = tempfile::tempdir().unwrap();
    let cwd = home.path().join("cwd");
    fs::create_dir_all(&cwd).unwrap();
    executable(
        &cwd.join("tclsh"),
        &format!(
            "#!/bin/sh\n[ \"$1\" = --probe ] && exit 0\necho {}\n",
            quoted(format!("{{{}}}", dir.path().join("lib").display()))
        ),
    );
    let mut client = Client::spawn_as(home, |command| {
        command.env("PATH", ":/nonexistent");
    })
    .initialize(json!({
        "processId": null,
        "rootUri": uri_of(&folder),
        "capabilities": {},
    }));
    let a = folder.join("a.tcl");
    client.open(&a, "package require foo\n");
    assert_eq!(client.diagnostics(&a), []);
    assert!(!ran.exists(), "the folder's tclsh ran");
    assert_eq!(client.shutdown(), Some(0));
}

#[test]
fn formatting_gives_what_format_prints() {
    let texts = [
        "set  a 1\nset b  2\n",
        // CRLF, mixed endings made CRLF, a lone `\r` made `\n`.
        "set  a 1\r\nset b  2\r\n",
        "set  a 1\r\nset b  2\n",
        "set  a 1\rset b  2\r",
        // A missing final newline, also after an astral character.
        "set  a 1",
        "proc f {} {\nputs \"😀\"\n}\nset  s \"😀\"",
        // A byte order mark.
        "\u{feff}set  a 1\nset b  2\n",
        "if {1} {\nputs a\n      }\n",
    ];
    for text in texts {
        let dir = setup(&[("a.tcl", text)]);
        let a = dir.path().join("a.tcl");
        let (formatted, code) = cli_format(dir.path(), "a.tcl", text);
        assert_eq!(code, Some(0), "{text:?}");
        assert_ne!(formatted, text);
        let mut client = Client::start(Some(dir.path()));
        client.open(&a, text);
        let edits = client.format(&a);
        assert_eq!(apply(text, &edits), formatted, "{text:?}: {edits}");
        assert_eq!(client.shutdown(), Some(0));
    }
}

#[test]
fn formatting_wraps_at_the_line_length_of_the_config() {
    let text = "list aaaa bbbb cccc dddd eeee\n";
    let dir = setup(&[("a.tcl", text), ("plume.toml", "line-length = 20\n")]);
    let a = dir.path().join("a.tcl");
    let mut client = Client::start(Some(dir.path()));
    client.open(&a, text);
    let wrapped = "list aaaa bbbb \\\n    cccc dddd eeee\n";
    assert_eq!(apply(text, &client.format(&a)), wrapped);
    let (formatted, _) = cli_format(dir.path(), "a.tcl", text);
    assert_eq!(formatted, wrapped);
    assert_eq!(client.shutdown(), Some(0));
}

#[test]
fn formatting_a_selection_changes_its_commands_only() {
    let text = "set  a 1\r\nset  b 2\nset  c [list aaaa bbbb]\nset  d 4\n";
    let dir = setup(&[("a.tcl", text), ("plume.toml", "line-length = 20\n")]);
    let (a, b) = (dir.path().join("a.tcl"), dir.path().join("b.tcl"));
    let mut client = Client::start(Some(dir.path()));
    client.open(&a, text);
    let second = "set  a 1\r\nset b 2\r\nset  c [list aaaa bbbb]\nset  d 4\n";
    // A cursor, part of the line, and the line up to the start of the next.
    for range in [((1, 3), (1, 3)), ((1, 0), (1, 2)), ((1, 0), (2, 0))] {
        assert_eq!(apply(text, &client.format_range(&a, range)), second);
    }
    let two = "set  a 1\r\nset b 2\r\nset c \\\r\n    [list aaaa bbbb]\r\nset  d 4\n";
    let edits = client.format_range(&a, ((1, 0), (2, 1)));
    assert_eq!(apply(text, &edits), two);
    let all = client.format_range(&a, ((0, 0), (4, 0)));
    assert_eq!(all, client.format(&a));
    client.open(&b, UNCLOSED);
    assert_eq!(client.format_range(&b, ((0, 0), (1, 0))), Value::Null);
    assert_eq!(client.shutdown(), Some(0));
}

#[test]
fn formatting_a_formatted_document_gives_no_edit_and_a_syntax_error_none() {
    let dir = setup(&[]);
    let (a, b) = (dir.path().join("a.tcl"), dir.path().join("b.tcl"));
    assert_eq!(
        cli_format(dir.path(), "a.tcl", CLOSED),
        (CLOSED.to_owned(), Some(0))
    );
    assert_eq!(cli_format(dir.path(), "b.tcl", UNCLOSED).1, Some(2));
    let mut client = Client::start(Some(dir.path()));
    client.open(&a, CLOSED);
    client.open(&b, UNCLOSED);
    assert_eq!(client.format(&a), json!([]));
    assert_eq!(client.format(&b), Value::Null);
    // The syntax error is a diagnostic; formatting shows no message.
    assert_eq!(rules(&client.diagnostics(&b)), ["syntax-error"]);
    assert_eq!(client.shutdown(), Some(0));
    let left = client.leftovers();
    assert!(!left.iter().any(|m| m == "window/showMessage"), "{left:?}");
}

/// A config that turns on `abbreviated-name`, a rule with a fix that only
/// `strict` has.
const ABBREVIATED: (&str, &str) = (
    "plume.toml",
    "select = [\"abbreviated-name\", \"trailing-whitespace\"]\n",
);

/// [`ABBREVIATED`], and `line-length`.
const LONG: (&str, &str) = (
    "plume.toml",
    "select = [\"abbreviated-name\", \"line-length\"]\n",
);

/// Five rules with a fix, one finding of each.
const FIXABLE: &str = "set x 1   \n\
    set y [string len $x]\n\
    puts $y\n\
    if {[expr {$x + 1}] > 2} {puts y}\n\
    set z [expr $x + 1]\n\
    puts $z\n\
    proc p {l} {return [llength l]}\n";

/// The action titled `title` among `actions`.
#[track_caller]
fn titled<'a>(actions: &'a [Value], title: &str) -> &'a Value {
    actions
        .iter()
        .find(|action| action["title"] == title)
        .unwrap_or_else(|| panic!("no action {title:?} in {actions:#?}"))
}

#[test]
fn a_fix_is_a_quick_fix_with_the_edits_of_check() {
    let dir = setup(&[("a.tcl", FIXABLE), ABBREVIATED]);
    let a = dir.path().join("a.tcl");
    let expected = cli_json(dir.path(), "a.tcl");
    let fixes = cli_fixes(dir.path(), "a.tcl");
    assert_eq!(
        rules(&expected),
        [
            "trailing-whitespace",
            "abbreviated-name",
            "redundant-expr",
            "unbraced-expr",
            "missing-dollar"
        ]
    );
    let mut client = Client::start(Some(dir.path()));
    client.open(&a, FIXABLE);
    let published = client.published(&uri_of(&a));
    assert_eq!(rows(&published), expected);
    for (i, (row, fix)) in expected.iter().zip(&fixes).enumerate() {
        let (message, edits) = fix.clone().expect("each of these has a fix");
        let actions = client.actions(&a, (row.0, row.1));
        let action = titled(&actions, &message);
        assert_eq!(action["kind"], "quickfix");
        assert_eq!(action["isPreferred"], true);
        assert_eq!(action["diagnostics"], json!([published["diagnostics"][i]]));
        let lsp_edits = &action["edit"]["changes"][uri_of(&a)];
        let got: Vec<(Span, String)> = lsp_edits
            .as_array()
            .unwrap()
            .iter()
            .map(|e| (span(&e["range"]), e["newText"].as_str().unwrap().to_owned()))
            .collect();
        assert_eq!(got, edits, "{row:?}");
        // Applied, the finding is gone.
        let repaired = apply(FIXABLE, &action["edit"]);
        client.change(&a, &repaired);
        let after = client.diagnostics(&a);
        assert_eq!(after.len(), expected.len() - 1, "{repaired}");
        assert!(!rules(&after).contains(&row.2.as_str()), "{repaired}");
        client.change(&a, FIXABLE);
        assert_eq!(client.diagnostics(&a), expected);
    }
    assert_eq!(client.shutdown(), Some(0));
}

/// Whether an action is the `noqa` one.
fn is_noqa(action: &Value) -> bool {
    action["title"]
        .as_str()
        .is_some_and(|title| title.starts_with("Add \"# noqa: "))
}

#[test]
fn a_finding_without_a_fix_gets_no_fix_action() {
    let text = "proc p {} {puts $nope}\n";
    let dir = setup(&[("a.tcl", text)]);
    let a = dir.path().join("a.tcl");
    assert_eq!(cli_fixes(dir.path(), "a.tcl"), [None]);
    let mut client = Client::start(Some(dir.path()));
    client.open(&a, text);
    let found = client.diagnostics(&a);
    assert_eq!(rules(&found), ["unknown-variable"]);
    let actions = client.actions(&a, (found[0].0, found[0].1));
    assert!(actions.iter().all(is_noqa), "{actions:#?}");
    // Nor does a place without a finding.
    let clean = setup(&[("b.tcl", CLOSED)]);
    let b = clean.path().join("b.tcl");
    client.open(&b, CLOSED);
    assert_eq!(client.diagnostics(&b), []);
    assert_eq!(client.actions(&b, ((0, 0), (3, 0))), [] as [Value; 0]);
    assert_eq!(client.shutdown(), Some(0));
}

#[test]
fn a_code_action_right_after_a_change_is_for_the_changed_text() {
    let dir = setup(&[("a.tcl", CLOSED)]);
    let a = dir.path().join("a.tcl");
    let mut client = Client::start(Some(dir.path()));
    client.open(&a, CLOSED);
    assert_eq!(client.diagnostics(&a), []);
    // Asked at once, before the debounce has run the pass.
    client.change(&a, REDUNDANT);
    let actions = client.actions(&a, ((0, 0), (0, 20)));
    let action = titled(&actions, "Replace with parentheses");
    assert_eq!(
        apply(REDUNDANT, &action["edit"]),
        "set x [expr {(1 + 2) * 3}]\n"
    );
    assert_eq!(client.shutdown(), Some(0));
}

#[test]
fn a_noqa_action_suppresses_the_finding_and_nothing_else() {
    // Line 0 has a finding of its own, which must stay.
    let text = "set x 1   \nset y [string len $x]\nputs $y\n";
    let dir = setup(&[("a.tcl", text), ABBREVIATED]);
    let a = dir.path().join("a.tcl");
    let mut client = Client::start(Some(dir.path()));
    client.open(&a, text);
    let found = client.diagnostics(&a);
    assert_eq!(rules(&found), ["trailing-whitespace", "abbreviated-name"]);
    let actions = client.actions(&a, (found[1].0, found[1].1));
    let noqa = titled(&actions, "Add \"# noqa: abbreviated-name\"");
    assert_eq!(noqa["kind"], "quickfix");
    assert_ne!(noqa["isPreferred"], true);
    let suppressed = apply(text, &noqa["edit"]);
    assert_eq!(
        suppressed,
        "set x 1   \nset y [string len $x] ;# noqa: abbreviated-name\nputs $y\n"
    );
    client.change(&a, &suppressed);
    assert_eq!(client.diagnostics(&a), found[..1]);
    assert_eq!(client.shutdown(), Some(0));
}

#[test]
fn no_noqa_action_where_it_cannot_be_shown_to_work() {
    let texts = [
        // A one-line switch arm.
        "set x 1\nswitch $x {\n    a {string len abc}\n}\n",
        // A continuation inside brackets.
        "set x [string len \\\nabc]\nputs $x\n",
        // A line the comment would make too long for `line-length`.
        "set y [string len aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa]\n\
         puts $y\n",
        // A syntax error.
        UNCLOSED,
    ];
    for text in texts {
        let dir = setup(&[("a.tcl", text), LONG]);
        let a = dir.path().join("a.tcl");
        let mut client = Client::start(Some(dir.path()));
        client.open(&a, text);
        let found = client.diagnostics(&a);
        assert_eq!(found.len(), 1, "{text:?}");
        let actions = client.actions(&a, (found[0].0, found[0].1));
        assert!(!actions.iter().any(is_noqa), "{text:?}: {actions:#?}");
        assert_eq!(client.shutdown(), Some(0));
    }
}

#[test]
fn a_range_that_only_touches_a_finding_gets_its_fix() {
    let dir = setup(&[("a.tcl", REDUNDANT)]);
    let a = dir.path().join("a.tcl");
    let mut client = Client::start(Some(dir.path()));
    client.open(&a, REDUNDANT);
    let found = client.diagnostics(&a);
    assert_eq!(found[0].0, (0, 13));
    assert_eq!(found[0].1, (0, 27));
    // Ends where the finding starts, and starts where it ends.
    assert_eq!(client.actions(&a, ((0, 0), (0, 13))).len(), 2);
    assert_eq!(client.actions(&a, ((0, 27), (1, 0))).len(), 2);
    // A range that stops short of the finding gets none.
    assert_eq!(client.actions(&a, ((0, 0), (0, 12))).len(), 0);
    assert_eq!(client.shutdown(), Some(0));
}

#[test]
fn only_quickfix_actions_are_asked_for_by_kind() {
    let dir = setup(&[("a.tcl", REDUNDANT)]);
    let a = dir.path().join("a.tcl");
    let mut client = Client::start(Some(dir.path()));
    client.open(&a, REDUNDANT);
    client.diagnostics(&a);
    let mut ask = |only: Value| {
        let params = json!({
            "textDocument": {"uri": uri_of(&a)},
            "range": lsp_range(((0, 0), (1, 0))),
            "context": {"diagnostics": [], "only": only},
        });
        let result = client
            .request("textDocument/codeAction", params)
            .response_result
            .unwrap();
        result.as_array().unwrap().len()
    };
    // The fix and the `noqa`.
    assert_eq!(ask(json!(["quickfix"])), 2);
    assert_eq!(ask(json!(["refactor", "quickfix"])), 2);
    assert_eq!(ask(json!(["refactor"])), 0);
    // The one that applies every safe fix.
    assert_eq!(ask(json!(["source.fixAll"])), 1);
    assert_eq!(ask(json!([])), 0);
    assert_eq!(client.shutdown(), Some(0));
}

#[test]
fn a_client_that_takes_document_changes_gets_the_version_the_fix_is_for() {
    let dir = setup(&[("a.tcl", REDUNDANT)]);
    let a = dir.path().join("a.tcl");
    let folders = json!([{"uri": uri_of(dir.path()), "name": "folder"}]);
    let params = json!({
        "processId": null,
        "rootUri": null,
        "capabilities": {"workspace": {"workspaceEdit": {"documentChanges": true}}},
        "workspaceFolders": folders,
    });
    let mut client = Client::start_with(tempfile::tempdir().unwrap(), params);
    client.open(&a, REDUNDANT);
    client.diagnostics(&a);
    let actions = client.actions(&a, ((0, 0), (0, 20)));
    let edit = &actions[0]["edit"];
    assert!(edit.get("changes").is_none(), "{edit}");
    assert_eq!(
        edit["documentChanges"][0]["textDocument"]["uri"],
        uri_of(&a)
    );
    assert_eq!(edit["documentChanges"][0]["textDocument"]["version"], 1);
    assert_eq!(apply(REDUNDANT, edit), "set x [expr {(1 + 2) * 3}]\n");
    // A change moves the version the next action is for.
    client.change(&a, "set y [expr {[expr {1 + 2}] * 3}]\n");
    let actions = client.actions(&a, ((0, 0), (0, 20)));
    let edit = &actions[0]["edit"];
    assert_eq!(edit["documentChanges"][0]["textDocument"]["version"], 2);
    assert_eq!(
        apply("set y [expr {[expr {1 + 2}] * 3}]\n", edit),
        "set y [expr {(1 + 2) * 3}]\n"
    );
    assert_eq!(client.shutdown(), Some(0));
}

#[test]
fn a_fix_that_spans_lines_keeps_the_endings_of_a_crlf_document() {
    let text = "set x 1\r\nif {[expr {$x +\r\n    1}] > 2} {puts y}\r\n";
    let dir = setup(&[("a.tcl", text)]);
    let a = dir.path().join("a.tcl");
    let mut client = Client::start(Some(dir.path()));
    client.open(&a, text);
    let found = client.diagnostics(&a);
    assert_eq!(rules(&found), ["redundant-expr"]);
    let actions = client.actions(&a, (found[0].0, found[0].1));
    let fixed = apply(text, &actions[0]["edit"]);
    assert_eq!(fixed, "set x 1\r\nif {($x +\r\n    1) > 2} {puts y}\r\n");
    client.change(&a, &fixed);
    assert_eq!(client.diagnostics(&a), []);
    assert_eq!(client.shutdown(), Some(0));
}

#[test]
fn a_fix_that_spans_lines_gets_the_first_line_ending_of_the_document() {
    // A lone `\r` document, and one that starts with `\r\n` and goes on
    // with `\n`.
    let rows = [
        (
            "set x 1\rif {[expr {$x +\r    1}] > 2} {puts y}\r",
            "set x 1\rif {($x +\r    1) > 2} {puts y}\r",
        ),
        (
            "set x 1\r\nif {[expr {$x +\n    1}] > 2} {puts y}\n",
            "set x 1\r\nif {($x +\r\n    1) > 2} {puts y}\n",
        ),
    ];
    for (text, expected) in rows {
        let dir = setup(&[("a.tcl", text)]);
        let a = dir.path().join("a.tcl");
        let mut client = Client::start(Some(dir.path()));
        client.open(&a, text);
        let found = client.diagnostics(&a);
        assert_eq!(rules(&found), ["redundant-expr"], "{text:?}");
        let actions = client.actions(&a, (found[0].0, found[0].1));
        assert_eq!(apply(text, &actions[0]["edit"]), expected);
        assert_eq!(client.shutdown(), Some(0));
    }
}

#[test]
fn a_code_action_for_a_document_that_is_not_open_is_null() {
    let dir = setup(&[("a.tcl", REDUNDANT)]);
    let a = dir.path().join("a.tcl");
    let mut client = Client::start(Some(dir.path()));
    assert_eq!(client.actions(&a, ((0, 0), (1, 0))), [] as [Value; 0]);
    assert_eq!(client.format(&a), Value::Null);
    // Params that aren't a request are InvalidParams.
    let response = client.request("textDocument/codeAction", json!({"textDocument": 1}));
    assert_eq!(error_code(&response), Some(-32602));
    let response = client.request("textDocument/formatting", json!(null));
    assert_eq!(error_code(&response), Some(-32602));
    assert_eq!(client.shutdown(), Some(0));
}

#[test]
fn a_fix_comes_before_the_noqa_of_its_finding() {
    let text = "set x abc\nset y [string len $x]\nputs $y\n";
    let dir = setup(&[("a.tcl", text), ABBREVIATED]);
    let a = dir.path().join("a.tcl");
    let mut client = Client::start(Some(dir.path()));
    client.open(&a, text);
    let found = client.diagnostics(&a);
    assert_eq!(rules(&found), ["abbreviated-name"]);
    let (message, _) = cli_fixes(dir.path(), "a.tcl")[0].clone().unwrap();
    let actions = client.actions(&a, (found[0].0, found[0].1));
    let titles: Vec<&str> = actions
        .iter()
        .map(|action| action["title"].as_str().unwrap())
        .collect();
    assert_eq!(
        titles,
        [message.as_str(), "Add \"# noqa: abbreviated-name\""]
    );
    assert_eq!(actions[0]["isPreferred"], true);
    assert_ne!(actions[1]["isPreferred"], true);
    assert_eq!(actions[1]["diagnostics"], actions[0]["diagnostics"]);
    assert_eq!(client.shutdown(), Some(0));
}

#[test]
fn a_document_stays_formatted_after_a_noqa_action() {
    // Neither rule is on by default.
    let rows = [
        (
            "set x 1\nset y [string len $x]\nputs $y\n",
            "abbreviated-name",
            "set x 1\nset y [string len $x] ;# noqa: abbreviated-name\nputs $y\n",
        ),
        (
            "proc f {a} {\n    return 1\n}\n",
            "unused-parameter",
            "proc f {a} {# noqa: unused-parameter\n    return 1\n}\n",
        ),
    ];
    for (text, rule, expected) in rows {
        let dir = setup(&[
            ("a.tcl", text),
            (
                "plume.toml",
                "select = [\"abbreviated-name\", \"unused-parameter\"]\n",
            ),
        ]);
        let a = dir.path().join("a.tcl");
        assert_eq!(cli_format(dir.path(), "a.tcl", text).0, text);
        let mut client = Client::start(Some(dir.path()));
        client.open(&a, text);
        let found = client.diagnostics(&a);
        assert_eq!(rules(&found), [rule], "{text:?}");
        let actions = client.actions(&a, (found[0].0, found[0].1));
        let noqa = actions.iter().find(|action| is_noqa(action)).unwrap();
        let suppressed = apply(text, &noqa["edit"]);
        assert_eq!(suppressed, expected);
        client.change(&a, &suppressed);
        assert_eq!(client.diagnostics(&a), []);
        assert_eq!(client.format(&a), json!([]), "{suppressed:?}");
        assert_eq!(client.shutdown(), Some(0));
    }
}

#[test]
fn only_the_first_ten_findings_of_a_request_are_tried_for_a_noqa() {
    let text = "string len abc\n".repeat(12);
    let dir = setup(&[("a.tcl", &text), ABBREVIATED]);
    let a = dir.path().join("a.tcl");
    let mut client = Client::start(Some(dir.path()));
    client.open(&a, &text);
    let found = client.diagnostics(&a);
    assert_eq!(found.len(), 12);
    let actions = client.actions(&a, ((0, 0), (12, 0)));
    let fixes = actions.iter().filter(|action| !is_noqa(action)).count();
    assert_eq!(fixes, 12);
    // The `noqa` of each of the first ten, in order.
    let lines: Vec<u64> = actions
        .iter()
        .filter(|action| is_noqa(action))
        .map(|action| {
            let edits = &action["edit"]["changes"][uri_of(&a)];
            edits[0]["range"]["start"]["line"].as_u64().unwrap()
        })
        .collect();
    assert_eq!(lines, (0..10).collect::<Vec<u64>>());
    assert_eq!(client.shutdown(), Some(0));
}

#[test]
fn a_noqa_action_is_placed_by_the_clients_positions() {
    // CRLF, a BOM and an astral character before the comment.
    let texts = [
        "set x 1\r\nset y [string len $x]\r\nputs $y\r\n",
        "\u{feff}set x 1\nset y [string len $x]\nputs $y\n",
        "set x 1\nset y [string len $x]\nputs \"😀 $y\"\n",
        "set y [string len \"😀\"]\nputs $y\n",
    ];
    for text in texts {
        let dir = setup(&[("a.tcl", text), ABBREVIATED]);
        let a = dir.path().join("a.tcl");
        let mut client = Client::start(Some(dir.path()));
        client.open(&a, text);
        let found = client.diagnostics(&a);
        assert_eq!(rules(&found), ["abbreviated-name"], "{text:?}");
        let actions = client.actions(&a, (found[0].0, found[0].1));
        let noqa = actions.iter().find(|action| is_noqa(action)).unwrap();
        let suppressed = apply(text, &noqa["edit"]);
        assert_eq!(
            suppressed.replace(" ;# noqa: abbreviated-name", ""),
            text,
            "{suppressed:?}"
        );
        assert_ne!(suppressed, text);
        client.change(&a, &suppressed);
        assert_eq!(client.diagnostics(&a), [], "{suppressed:?}");
        assert_eq!(client.shutdown(), Some(0));
    }
}

#[test]
fn formatting_with_a_broken_config_is_null_and_the_message_is_shown_once() {
    let text = "set  a 1\n";
    let dir = setup(&[
        ("a.tcl", text),
        ("plume.toml", "ignore = [\"redundant-exp\"]\n"),
    ]);
    let a = dir.path().join("a.tcl");
    let home = tempfile::tempdir().unwrap();
    let errors = cli_stderr(dir.path(), home.path(), "a.tcl", "error");
    assert_eq!(errors.len(), 1);
    let mut client = Client::start(Some(dir.path()));
    // Asked before the pass that shows the same message.
    client.open(&a, text);
    assert_eq!(client.format(&a), Value::Null);
    assert_eq!(client.format(&a), Value::Null);
    assert_eq!(client.message(), (1, errors[0].clone()));
    assert_eq!(client.diagnostics(&a), []);
    assert_eq!(client.shutdown(), Some(0));
    assert_eq!(client.leftovers(), [] as [&str; 0]);
}

// --- lifecycle ---------------------------------------------------------

/// Writes `text` to `path` and, as the CLI sees the file now, the findings
/// `plume check` prints for `file` under `dir`.
fn saved(dir: &Path, home: &Path, file: &str, text: &str) -> Vec<Row> {
    fs::write(dir.join(file), text).unwrap();
    cli_json_with(dir, home, file)
}

#[test]
fn a_project_config_changed_on_disk_applies_at_the_next_edit() {
    let dir = setup(&[("a.tcl", REDUNDANT), ("plume.toml", "line-length = 100\n")]);
    let a = dir.path().join("a.tcl");
    let home = tempfile::tempdir().unwrap();
    let mut client = Client::start(Some(dir.path()));
    client.open(&a, REDUNDANT);
    assert_eq!(rules(&client.diagnostics(&a)), ["redundant-expr"]);
    // The config now ignores the rule; the next edit shows it.
    fs::write(
        dir.path().join("plume.toml"),
        "ignore = [\"redundant-expr\"]\n",
    )
    .unwrap();
    let edited = "set z [expr {[expr {1 + 2}] * 3}]\n";
    client.change(&a, edited);
    let found = client.diagnostics(&a);
    assert_eq!(found, saved(dir.path(), home.path(), "a.tcl", edited));
    assert_eq!(found, []);
    // And back.
    fs::write(dir.path().join("plume.toml"), "line-length = 100\n").unwrap();
    client.change(&a, REDUNDANT);
    let found = client.diagnostics(&a);
    assert_eq!(found, saved(dir.path(), home.path(), "a.tcl", REDUNDANT));
    assert_eq!(rules(&found), ["redundant-expr"]);
    assert_eq!(client.shutdown(), Some(0));
    assert_eq!(client.leftovers(), [] as [&str; 0]);
}

#[test]
fn a_project_config_broken_repaired_and_broken_again_shows_its_message_twice() {
    let dir = setup(&[("a.tcl", REDUNDANT), ("plume.toml", "")]);
    let a = dir.path().join("a.tcl");
    let config = dir.path().join("plume.toml");
    let broken = "ignore = [\"redundant-exp\"]\n";
    let home = tempfile::tempdir().unwrap();
    fs::write(&config, broken).unwrap();
    let errors = cli_stderr(dir.path(), home.path(), "a.tcl", "error");
    assert_eq!(errors.len(), 1);
    fs::write(&config, "").unwrap();
    let mut client = Client::start(Some(dir.path()));
    client.open(&a, REDUNDANT);
    assert_eq!(rules(&client.diagnostics(&a)), ["redundant-expr"]);
    for round in 0..2 {
        fs::write(&config, broken).unwrap();
        client.change(&a, "set z [expr {[expr {1 + 2}] * 3}]\n");
        assert_eq!(client.message(), (1, errors[0].clone()), "round {round}");
        assert_eq!(client.diagnostics(&a), []);
        // Still broken: nothing is said again.
        client.change(&a, REDUNDANT);
        assert_eq!(client.diagnostics(&a), []);
        // Repaired: the findings are back, and so is nothing else.
        fs::write(&config, "").unwrap();
        client.change(&a, "set z [expr {[expr {1 + 2}] * 3}]\n");
        let found = client.diagnostics(&a);
        assert_eq!(rules(&found), ["redundant-expr"]);
        assert_eq!(
            found,
            saved(
                dir.path(),
                home.path(),
                "a.tcl",
                "set z [expr {[expr {1 + 2}] * 3}]\n"
            )
        );
    }
    assert_eq!(client.shutdown(), Some(0));
    assert_eq!(client.leftovers(), [] as [&str; 0]);
}

#[test]
fn a_deleted_project_config_gives_the_folders_settings() {
    let dir = setup(&[
        ("a.tcl", REDUNDANT),
        ("plume.toml", "ignore = [\"redundant-expr\"]\n"),
    ]);
    let a = dir.path().join("a.tcl");
    let home = tempfile::tempdir().unwrap();
    let mut client = Client::start(Some(dir.path()));
    client.open(&a, REDUNDANT);
    assert_eq!(client.diagnostics(&a), []);
    fs::remove_file(dir.path().join("plume.toml")).unwrap();
    client.change(&a, "set z [expr {[expr {1 + 2}] * 3}]\n");
    let found = client.diagnostics(&a);
    assert_eq!(
        found,
        saved(
            dir.path(),
            home.path(),
            "a.tcl",
            "set z [expr {[expr {1 + 2}] * 3}]\n"
        )
    );
    assert_eq!(rules(&found), ["redundant-expr"]);
    assert_eq!(client.shutdown(), Some(0));
}

#[test]
fn a_changed_user_config_applies_at_the_next_edit_and_a_broken_one_is_shown() {
    let dir = setup(&[("a.tcl", REDUNDANT)]);
    let a = dir.path().join("a.tcl");
    let home = tempfile::tempdir().unwrap();
    let home_path = home.path().to_owned();
    let user = home_path.join("plume/plume.toml");
    fs::create_dir(home_path.join("plume")).unwrap();
    let mut client = Client::start_in(home, Some(dir.path()));
    client.open(&a, REDUNDANT);
    assert_eq!(rules(&client.diagnostics(&a)), ["redundant-expr"]);
    // A user config created during the run.
    fs::write(&user, "ignore = [\"redundant-expr\"]\n").unwrap();
    client.change(&a, "set z [expr {[expr {1 + 2}] * 3}]\n");
    let found = client.diagnostics(&a);
    assert_eq!(
        found,
        saved(
            dir.path(),
            &home_path,
            "a.tcl",
            "set z [expr {[expr {1 + 2}] * 3}]\n"
        )
    );
    assert_eq!(found, []);
    // Broken: shown, and the document gets nothing.
    fs::write(&user, "line-lenght = 1\n").unwrap();
    let errors = cli_stderr(dir.path(), &home_path, "a.tcl", "error");
    assert_eq!(errors.len(), 1);
    client.change(&a, REDUNDANT);
    assert_eq!(client.message(), (1, errors[0].clone()));
    assert_eq!(client.diagnostics(&a), []);
    // Repaired.
    fs::write(&user, "line-length = 100\n").unwrap();
    client.change(&a, "set z [expr {[expr {1 + 2}] * 3}]\n");
    assert_eq!(rules(&client.diagnostics(&a)), ["redundant-expr"]);
    assert_eq!(client.shutdown(), Some(0));
    assert_eq!(client.leftovers(), [] as [&str; 0]);
}

#[test]
fn a_user_config_broken_from_the_start_and_then_repaired_gives_findings() {
    let dir = setup(&[("a.tcl", REDUNDANT)]);
    let a = dir.path().join("a.tcl");
    let home = tempfile::tempdir().unwrap();
    let home_path = home.path().to_owned();
    fs::create_dir(home_path.join("plume")).unwrap();
    let user = home_path.join("plume/plume.toml");
    fs::write(&user, "line-lenght = 1\n").unwrap();
    let mut client = Client::start_in(home, Some(dir.path()));
    client.open(&a, REDUNDANT);
    assert_eq!(client.message().0, 1);
    assert_eq!(client.diagnostics(&a), []);
    fs::write(&user, "").unwrap();
    client.change(&a, "set z [expr {[expr {1 + 2}] * 3}]\n");
    assert_eq!(rules(&client.diagnostics(&a)), ["redundant-expr"]);
    assert_eq!(client.shutdown(), Some(0));
}

const SIGS: &str = "[[command]]\nname = \"mycmd\"\nargs = [{ name = \"a\" }]\n";
const SIGS_TWO: &str =
    "[[command]]\nname = \"mycmd\"\nargs = [{ name = \"a\" }, { name = \"b\" }]\n";

#[test]
fn a_signature_file_that_changes_a_commands_arguments_applies_at_the_next_edit() {
    let call = "mycmd 1 2\n";
    let dir = setup(&[
        ("a.tcl", call),
        ("s.toml", SIGS),
        ("plume.toml", "[project]\nsignatures = [\"s.toml\"]\n"),
    ]);
    let a = dir.path().join("a.tcl");
    let home = tempfile::tempdir().unwrap();
    let mut client = Client::start(Some(dir.path()));
    client.open(&a, call);
    assert_eq!(rules(&client.diagnostics(&a)), ["command-args"]);
    fs::write(dir.path().join("s.toml"), SIGS_TWO).unwrap();
    client.change(&a, "mycmd 1 [expr {[expr {1 + 2}] * 3}]\n");
    let found = client.diagnostics(&a);
    assert_eq!(rules(&found), ["redundant-expr"]);
    assert_eq!(
        found,
        saved(
            dir.path(),
            home.path(),
            "a.tcl",
            "mycmd 1 [expr {[expr {1 + 2}] * 3}]\n"
        )
    );
    assert_eq!(client.shutdown(), Some(0));
    assert_eq!(client.leftovers(), [] as [&str; 0]);
}

/// `initialize` params for a client that can register file watchers,
/// with `relative` patterns or without, and the `folders`.
fn watching(relative: bool, folders: &[&Path]) -> Value {
    let folders: Vec<Value> = folders
        .iter()
        .map(|f| json!({"uri": uri_of(f), "name": "folder"}))
        .collect();
    json!({
        "processId": null,
        "rootUri": null,
        "capabilities": {"workspace": {"didChangeWatchedFiles": {
            "dynamicRegistration": true,
            "relativePatternSupport": relative,
        }}},
        "workspaceFolders": folders,
    })
}

const SOURCES: &str = "**/{pkgIndex.tcl,*.tcl,*.tm,*.sdc,*.upf}";

#[test]
fn a_client_that_can_watch_files_is_asked_to_and_a_reported_config_change_rechecks() {
    let dir = setup(&[("a.tcl", REDUNDANT), ("plume.toml", "")]);
    let a = dir.path().join("a.tcl");
    let home = tempfile::tempdir().unwrap();
    let home_path = home.path().to_owned();
    let mut client = Client::start_with(home, watching(true, &[dir.path()]));
    let registration = client.server_request("client/registerCapability");
    let relative = |base: &Path, pattern: &str| json!({"globPattern": {"baseUri": uri_of(base), "pattern": pattern}});
    assert_eq!(
        registration.params,
        json!({"registrations": [{
            "id": "plume/watch",
            "method": "workspace/didChangeWatchedFiles",
            "registerOptions": {"watchers": [
                relative(dir.path(), "**/plume.toml"),
                relative(dir.path(), "**/.gitignore"),
                relative(dir.path(), SOURCES),
                relative(&home_path.join("plume"), "plume.toml"),
            ]},
        }]})
    );
    client.open(&a, REDUNDANT);
    assert_eq!(rules(&client.diagnostics(&a)), ["redundant-expr"]);
    // The config is saved, and the client says so: no edit.
    let config = dir.path().join("plume.toml");
    fs::write(&config, "ignore = [\"redundant-expr\"]\n").unwrap();
    client.watched(&[(&config, 2)]);
    let published = client.published(&uri_of(&a));
    assert_eq!(published["version"], 1);
    assert_eq!(rows(&published), []);
    assert_eq!(rows(&published), cli_json(dir.path(), "a.tcl"));
    // Deleted: the findings are back, again without an edit.
    fs::remove_file(&config).unwrap();
    client.watched(&[(&config, 3)]);
    let published = client.published(&uri_of(&a));
    assert_eq!(published["version"], 1);
    assert_eq!(rules(&rows(&published)), ["redundant-expr"]);
    // The registration stood: nothing was registered twice.
    assert_eq!(client.shutdown(), Some(0));
    assert_eq!(client.leftovers(), [] as [&str; 0]);
}

#[test]
fn the_watch_list_follows_the_signature_files_and_the_extensions_of_the_check() {
    let call = "mycmd 1 2\n";
    let dir = setup(&[
        ("a.tcl", call),
        ("s.toml", SIGS),
        (
            "plume.toml",
            "extensions = [\"tcl\", \"flow\"]\n[project]\nsignatures = [\"s.toml\"]\n",
        ),
    ]);
    let a = dir.path().join("a.tcl");
    let home = tempfile::tempdir().unwrap();
    let home_path = home.path().to_owned();
    let mut client = Client::start_with(home, watching(true, &[dir.path()]));
    // Before any check: the folder, the default extensions.
    let first = client.server_request("client/registerCapability");
    assert_eq!(
        first.params["registrations"][0]["registerOptions"]["watchers"][2]["globPattern"]["pattern"],
        SOURCES
    );
    client.open(&a, call);
    assert_eq!(rules(&client.diagnostics(&a)), ["command-args"]);
    // The check read the config: its extensions and its signature file.
    let gone = client.server_request("client/unregisterCapability");
    assert_eq!(
        gone.params,
        json!({"unregisterations": [{"id": "plume/watch", "method": "workspace/didChangeWatchedFiles"}]})
    );
    let again = client.server_request("client/registerCapability");
    let patterns: Vec<(String, String)> =
        again.params["registrations"][0]["registerOptions"]["watchers"]
            .as_array()
            .unwrap()
            .iter()
            .map(|w| {
                (
                    w["globPattern"]["baseUri"].as_str().unwrap().to_owned(),
                    w["globPattern"]["pattern"].as_str().unwrap().to_owned(),
                )
            })
            .collect();
    let base = uri_of(dir.path());
    assert_eq!(
        patterns,
        [
            (base.clone(), "**/plume.toml".to_owned()),
            (base.clone(), "**/.gitignore".to_owned()),
            (base.clone(), "**/{pkgIndex.tcl,*.tcl,*.flow}".to_owned()),
            (uri_of(&home_path.join("plume")), "plume.toml".to_owned()),
            (uri_of(dir.path()), "s.toml".to_owned()),
        ]
    );
    // A change to the signature file applies without an edit.
    let sigs = dir.path().join("s.toml");
    fs::write(&sigs, SIGS_TWO).unwrap();
    client.watched(&[(&sigs, 2)]);
    client.run_owed_pass(&a);
    assert!(published_within(&mut client, &a, Duration::ZERO));
    assert_eq!(client.diagnostics(&a), []);
    assert_eq!(client.shutdown(), Some(0));
    assert_eq!(client.leftovers(), [] as [&str; 0]);
}

#[test]
fn a_signature_file_named_with_dot_dot_is_watched_at_its_real_path() {
    let call = "mycmd 1 2\n";
    let dir = setup(&[
        ("proj/a.tcl", call),
        ("shared/s.toml", SIGS),
        (
            "proj/plume.toml",
            "[project]\nsignatures = [\"../shared/s.toml\"]\n",
        ),
    ]);
    let (proj, a) = (dir.path().join("proj"), dir.path().join("proj/a.tcl"));
    let mut client = Client::start_with(tempfile::tempdir().unwrap(), watching(true, &[&proj]));
    client.server_request("client/registerCapability");
    client.open(&a, call);
    assert_eq!(rules(&client.diagnostics(&a)), ["command-args"]);
    client.server_request("client/unregisterCapability");
    let again = client.server_request("client/registerCapability");
    let watchers = again.params["registrations"][0]["registerOptions"]["watchers"].to_string();
    assert!(
        watchers.contains(&format!(
            "\"baseUri\":\"{}\",\"pattern\":\"s.toml\"",
            uri_of(&dir.path().join("shared"))
        )),
        "{watchers}"
    );
    // The client reports the real path, and the check follows.
    let sigs = dir.path().join("shared/s.toml");
    fs::write(&sigs, SIGS_TWO).unwrap();
    client.watched(&[(&sigs, 2)]);
    client.run_owed_pass(&a);
    assert!(published_within(&mut client, &a, Duration::ZERO));
    assert_eq!(client.diagnostics(&a), []);
    assert_eq!(client.shutdown(), Some(0));
}

#[test]
fn a_client_without_relative_patterns_gets_plain_globs() {
    let dir = setup(&[]);
    let mut client =
        Client::start_with(tempfile::tempdir().unwrap(), watching(false, &[dir.path()]));
    let registration = client.server_request("client/registerCapability");
    assert_eq!(
        registration.params["registrations"][0]["registerOptions"],
        json!({"watchers": [
            {"globPattern": "**/plume.toml"}, {"globPattern": "**/.gitignore"},
            {"globPattern": SOURCES},
        ]})
    );
    assert_eq!(client.shutdown(), Some(0));
}

#[test]
fn a_client_that_cannot_register_watchers_is_asked_for_nothing() {
    let dir = setup(&[("a.tcl", CLOSED)]);
    let a = dir.path().join("a.tcl");
    let mut client = Client::start(Some(dir.path()));
    client.open(&a, CLOSED);
    assert_eq!(client.diagnostics(&a), []);
    assert_eq!(client.shutdown(), Some(0));
    assert_eq!(client.leftovers(), [] as [&str; 0]);
}

#[test]
fn a_sourced_file_changed_on_disk_and_reported_rechecks_its_caller_without_an_edit() {
    // A path the CLI knows, so that a missing file is a finding.
    let main = "source [file join [file dirname [info script]] b.tcl]\nf 1\n";
    let dir = setup(&[("a.tcl", main), ("b.tcl", "proc f {x} {}\n")]);
    let (a, b) = (dir.path().join("a.tcl"), dir.path().join("b.tcl"));
    let mut client =
        Client::start_with(tempfile::tempdir().unwrap(), watching(true, &[dir.path()]));
    client.open(&a, main);
    assert_eq!(client.diagnostics(&a), []);
    fs::write(&b, TWO_PARAMS).unwrap();
    client.watched(&[(&b, 2)]);
    let published = client.published(&uri_of(&a));
    assert_eq!(published["version"], 1);
    assert_eq!(rules(&rows(&published)), ["command-args"]);
    assert_eq!(rows(&published), cli_json(dir.path(), "a.tcl"));
    // Created and deleted files count too.
    fs::remove_file(&b).unwrap();
    client.watched(&[(&b, 3)]);
    let found = client.diagnostics(&a);
    assert!(rules(&found).contains(&"source-not-found"), "{found:?}");
    assert_eq!(found, cli_json(dir.path(), "a.tcl"));
    fs::write(&b, "proc f {x} {}\n").unwrap();
    client.watched(&[(&b, 1)]);
    assert_eq!(client.diagnostics(&a), []);
    assert_eq!(client.shutdown(), Some(0));
}

#[test]
fn reported_changes_every_20_ms_do_not_delay_the_check_the_document_owes() {
    let dir = setup(&[("a.tcl", UNCLOSED), ("b.tcl", "set b 1\n")]);
    let (a, b) = (dir.path().join("a.tcl"), dir.path().join("b.tcl"));
    let mut client =
        Client::start_with(tempfile::tempdir().unwrap(), watching(true, &[dir.path()]));
    client.open(&a, UNCLOSED);
    let wanted = |message: &Message| matches!(message, Message::Notification(n) if n.method == "textDocument/publishDiagnostics");
    let start = Instant::now();
    let mut sent = 0;
    while !client.backlog.iter().any(wanted) {
        assert!(
            start.elapsed() < TIMEOUT / 2,
            "nothing published while {sent} changes were reported"
        );
        client.watched(&[(&b, 2)]);
        sent += 1;
        if let Ok(message) = client.incoming.recv_timeout(Duration::from_millis(20)) {
            client.backlog.push_back(message);
        }
    }
    assert_eq!(rules(&client.diagnostics(&a)), ["syntax-error"]);
    assert_eq!(client.shutdown(), Some(0));
}

/// Longer than the server waits before it reads every file again.
const QUIET: Duration = Duration::from_secs(3);

#[test]
fn a_file_changed_on_disk_and_not_reported_shows_without_an_edit() {
    let main = "source [file join [file dirname [info script]] b.tcl]\nf 1\n";
    let dir = setup(&[("a.tcl", main), ("b.tcl", "proc f {x} {}\n")]);
    let (a, b) = (dir.path().join("a.tcl"), dir.path().join("b.tcl"));
    let mut client = Client::start(Some(dir.path()));
    client.open(&a, main);
    assert_eq!(client.diagnostics(&a), []);
    fs::write(&b, TWO_PARAMS).unwrap();
    let published = client.published(&uri_of(&a));
    assert_eq!(published["version"], 1);
    assert_eq!(rules(&rows(&published)), ["command-args"]);
    assert_eq!(rows(&published), cli_json(dir.path(), "a.tcl"));
    assert_eq!(client.shutdown(), Some(0));
    assert_eq!(client.leftovers(), [] as [&str; 0]);
}

/// What the pass after a quiet time finds when `change` is made on disk and
/// nothing reports it: the rules of the next publish for `a.tcl`, whose text
/// is `text`, after those of the first.
fn found_when_quiet(
    files: &[(&str, &str)],
    text: &str,
    change: impl FnOnce(&Path),
) -> (Vec<String>, Vec<String>) {
    let dir = setup(files);
    let a = dir.path().join("a.tcl");
    fs::write(&a, text).unwrap();
    let mut client = Client::start(Some(dir.path()));
    client.open(&a, text);
    let owned = |rows: &[Row]| rows.iter().map(|row| row.2.clone()).collect::<Vec<_>>();
    let before = owned(&client.diagnostics(&a));
    change(dir.path());
    let after = owned(&client.diagnostics(&a));
    assert_eq!(client.shutdown(), Some(0));
    (before, after)
}

#[test]
fn a_new_file_of_the_workspace_shows_without_an_edit() {
    // `f` is defined by a file that sources the document.
    let (before, after) = found_when_quiet(&[], "f 1\n", |dir| {
        fs::write(dir.join("b.tcl"), "proc f {x y} {}\nsource a.tcl\n").unwrap();
    });
    assert_eq!(before, [] as [&str; 0]);
    assert_eq!(after, ["command-args"]);
}

#[test]
fn a_new_package_index_in_a_package_root_shows_without_an_edit() {
    let files = [
        (
            "plume.toml",
            "exclude = [\"lib\"]\n[project]\npackage-paths = [\"lib\"]\n",
        ),
        ("lib/foo/foo.tcl", "package provide foo 1.0\n"),
    ];
    let (before, after) = found_when_quiet(&files, "package require foo\n", |dir| {
        let index = "package ifneeded foo 1.0 [list source [file join $dir foo.tcl]]\n";
        fs::write(dir.join("lib/foo/pkgIndex.tcl"), index).unwrap();
    });
    assert_eq!(before, ["package-not-found"]);
    assert_eq!(after, [] as [&str; 0]);
}

#[test]
fn a_missing_source_that_appears_shows_without_an_edit() {
    // Not a file of the walk: only the answer about its path changes.
    let text = "source [file join [file dirname [info script]] lib b.data]\n";
    let (before, after) = found_when_quiet(&[], text, |dir| {
        fs::create_dir(dir.join("lib")).unwrap();
        fs::write(dir.join("lib/b.data"), "").unwrap();
    });
    assert_eq!(before, ["source-not-found"]);
    assert_eq!(after, [] as [&str; 0]);
}

#[test]
fn a_config_written_on_disk_shows_without_an_edit() {
    let (before, after) = found_when_quiet(&[], REDUNDANT, |dir| {
        let config = "[lint]\nignore = [\"redundant-expr\"]\n";
        fs::write(dir.join("plume.toml"), config).unwrap();
    });
    assert_eq!(before, ["redundant-expr"]);
    assert_eq!(after, [] as [&str; 0]);
}

#[test]
fn a_gitignore_written_on_disk_shows_without_an_edit() {
    let files = [
        (".git/HEAD", ""),
        ("b.tcl", "proc f {x y} {}\nsource a.tcl\n"),
    ];
    let (before, after) = found_when_quiet(&files, "f 1\n", |dir| {
        fs::write(dir.join(".gitignore"), "b.tcl\n").unwrap();
    });
    assert_eq!(before, ["command-args"]);
    assert_eq!(after, [] as [&str; 0]);
}

/// An ignored file that had no package to give may come to give one.
#[test]
fn an_ignored_file_that_comes_to_declare_a_package_shows_without_an_edit() {
    let files = [
        (".git/HEAD", ""),
        (".gitignore", "gen/\n"),
        ("gen/register.tcl", "set x 1\n"),
        ("gen/f.tcl", "package provide foo 1.0\n"),
    ];
    let (before, after) = found_when_quiet(&files, "package require foo\n", |dir| {
        let index = "package ifneeded foo 1.0 [list source [file join [file dirname [info script]] f.tcl]]\n";
        fs::write(dir.join("gen/register.tcl"), index).unwrap();
    });
    assert_eq!(before, ["package-not-found"]);
    assert_eq!(after, [] as [&str; 0]);
}

#[test]
fn a_reported_new_index_in_an_ignored_directory_rechecks() {
    let main = "package require p\n";
    let dir = setup(&[
        (".git/HEAD", ""),
        (".gitignore", "build/\n"),
        ("main.tcl", main),
        ("build/p.tcl", "package provide p 1.0\n"),
    ]);
    let main_path = dir.path().join("main.tcl");
    let home = tempfile::tempdir().unwrap();
    let mut client = Client::start_with(home, watching(true, &[dir.path()]));
    client.open(&main_path, main);
    assert_eq!(
        rules(&client.diagnostics(&main_path)),
        ["package-not-found"]
    );
    let index = dir.path().join("build/pkgIndex.tcl");
    let text = "package ifneeded p 1.0 [list source [file join $dir p.tcl]]\n";
    fs::write(&index, text).unwrap();
    client.watched(&[(&index, 1)]);
    client.run_owed_pass(&main_path);
    assert!(published_within(&mut client, &main_path, Duration::ZERO));
    assert_eq!(client.diagnostics(&main_path), []);
    assert_eq!(client.shutdown(), Some(0));
}

/// An editor's watcher may report a deleted folder alone, without the
/// files that were in it.
#[test]
fn a_deleted_folder_reported_alone_gives_the_findings_of_check() {
    let main = "source [file join [file dirname [info script]] lib b.tcl]\nf 1\n";
    let dir = setup(&[("a.tcl", main), ("lib/b.tcl", "proc f {x} {}\n")]);
    let (a, lib) = (dir.path().join("a.tcl"), dir.path().join("lib"));
    let mut client =
        Client::start_with(tempfile::tempdir().unwrap(), watching(true, &[dir.path()]));
    client.open(&a, main);
    assert_eq!(client.diagnostics(&a), []);
    fs::remove_dir_all(&lib).unwrap();
    client.watched(&[(&lib, 3)]);
    client.run_owed_pass(&a);
    assert!(published_within(&mut client, &a, Duration::ZERO));
    let found = client.diagnostics(&a);
    assert!(rules(&found).contains(&"source-not-found"), "{found:?}");
    assert_eq!(found, cli_json(dir.path(), "a.tcl"));
    assert_eq!(client.shutdown(), Some(0));
}

#[test]
fn reading_every_file_again_publishes_and_shows_nothing_new() {
    let dir = setup(&[
        ("a.tcl", REDUNDANT),
        ("plume.toml", "[project]\ntclsh = \"make\"\n"),
    ]);
    let a = dir.path().join("a.tcl");
    let mut client = Client::start(Some(dir.path()));
    client.open(&a, REDUNDANT);
    assert_eq!(client.message().0, 2);
    assert_eq!(rules(&client.diagnostics(&a)), ["redundant-expr"]);
    std::thread::sleep(QUIET);
    assert_eq!(client.shutdown(), Some(0));
    assert_eq!(client.leftovers(), [] as [&str; 0]);
}

/// Whether a publish for `path` comes within `wait`.
fn published_within(client: &mut Client, path: &Path, wait: Duration) -> bool {
    let uri = uri_of(path);
    let wanted = |message: &Message| {
        matches!(message, Message::Notification(n)
            if n.method == "textDocument/publishDiagnostics" && n.params["uri"] == uri.as_str())
    };
    let end = Instant::now() + wait;
    while !client.backlog.iter().any(wanted) {
        let Some(left) = end.checked_duration_since(Instant::now()) else {
            return false;
        };
        let Ok(message) = client.incoming.recv_timeout(left) else {
            return false;
        };
        client.backlog.push_back(message);
    }
    true
}

#[test]
fn an_edit_reads_the_edited_document_and_no_other_file() {
    let main = "source [file join [file dirname [info script]] b.tcl]\nf 1\n";
    let dir = setup(&[("a.tcl", main), ("b.tcl", "proc f {x} {}\n")]);
    let (a, b) = (dir.path().join("a.tcl"), dir.path().join("b.tcl"));
    let mut client = Client::start(Some(dir.path()));
    client.open(&a, main);
    assert_eq!(client.diagnostics(&a), []);
    // Nothing reports the change, and the edit's pass doesn't look.
    fs::write(&b, TWO_PARAMS).unwrap();
    client.change(&a, &format!("{main}# edited\n"));
    let published = client.published(&uri_of(&a));
    assert_eq!(published["version"], 2);
    assert_eq!(rows(&published), []);
    // The pass after a quiet time does.
    let published = client.published(&uri_of(&a));
    assert_eq!(published["version"], 2);
    assert_eq!(rules(&rows(&published)), ["command-args"]);
    assert_eq!(client.shutdown(), Some(0));
}

#[test]
fn an_edit_lints_again_only_the_documents_that_see_it() {
    let dir = setup(&[
        ("a.tcl", REDUNDANT),
        ("c.tcl", REDUNDANT),
        ("plume.toml", ""),
    ]);
    let (a, c) = (dir.path().join("a.tcl"), dir.path().join("c.tcl"));
    let mut client = Client::start(Some(dir.path()));
    client.open(&a, REDUNDANT);
    client.open(&c, REDUNDANT);
    assert_eq!(rules(&client.diagnostics(&a)), ["redundant-expr"]);
    assert_eq!(rules(&client.diagnostics(&c)), ["redundant-expr"]);
    // Both files would show the new config, were both linted again.
    fs::write(
        dir.path().join("plume.toml"),
        "ignore = [\"redundant-expr\"]\n",
    )
    .unwrap();
    client.change(&a, "set z [expr {[expr {1 + 2}] * 3}]\n");
    client.run_owed_pass(&a);
    assert!(!published_within(&mut client, &c, Duration::ZERO));
    assert_eq!(client.diagnostics(&a), []);
    assert_eq!(client.diagnostics(&c), []);
    assert_eq!(client.shutdown(), Some(0));
}

/// Edits that add and remove what links the files, with a document the
/// workspace has no file of on disk.
#[test]
fn edits_that_change_what_links_give_the_findings_of_check() {
    let dir = setup(&[
        ("a.tcl", "f 1\n"),
        ("b.tcl", "proc f {x y} {}\n"),
        (
            "lib/pkgIndex.tcl",
            "package ifneeded foo 1.0 [list source [file join $dir foo.tcl]]\n",
        ),
        ("lib/foo.tcl", "proc foo::g {x} {}\n"),
    ]);
    let (a, new) = (dir.path().join("a.tcl"), dir.path().join("new.tcl"));
    let home = tempfile::tempdir().unwrap();
    let mut client = Client::start(Some(dir.path()));
    client.open(&a, "f 1\n");
    assert_eq!(client.diagnostics(&a), cli_json(dir.path(), "a.tcl"));
    let sources = "source [file join [file dirname [info script]] b.tcl]\nf 1\n";
    let requires = "package require foo\nfoo::g\n";
    let unfound = "package require bar\n";
    for text in [sources, requires, unfound, "f 1\n", sources] {
        client.change(&a, text);
        assert_eq!(
            client.diagnostics(&a),
            saved(dir.path(), home.path(), "a.tcl", text),
            "{text}"
        );
    }
    // A document that isn't saved yet, sourced by the first one.
    let uses = "source [file join [file dirname [info script]] new.tcl]\nh\n";
    client.open(&new, "proc h {x} {}\n");
    assert_eq!(client.diagnostics(&new), []);
    client.change(&a, uses);
    assert_eq!(rules(&client.diagnostics(&a)), ["command-args"]);
    client.change(&new, "proc h {} {}\n");
    assert_eq!(client.diagnostics(&a), []);
    client.close(&new);
    assert_eq!(rows(&client.published(&uri_of(&new))), []);
    let found = client.diagnostics(&a);
    assert_eq!(found, saved(dir.path(), home.path(), "a.tcl", uses));
    assert_eq!(rules(&found), ["source-not-found"]);
    assert_eq!(client.shutdown(), Some(0));
}

/// Two folders: `one`, which holds nothing, and `two`, which holds a script
/// in `src/` that sources `lib/b.tcl`, which only the root `two` finds.
fn two_folders() -> (
    tempfile::TempDir,
    std::path::PathBuf,
    std::path::PathBuf,
    std::path::PathBuf,
) {
    let dir = setup(&[
        ("one/keep", ""),
        ("two/src/a.tcl", "source lib/b.tcl\nf 1\n"),
        ("two/lib/b.tcl", TWO_PARAMS),
    ]);
    let (one, two) = (dir.path().join("one"), dir.path().join("two"));
    let a = two.join("src/a.tcl");
    (dir, one, two, a)
}

#[test]
fn a_file_of_the_second_folder_has_that_folder_as_its_root() {
    let (_dir, one, two, a) = two_folders();
    let expected = cli_json(&two, "src/a.tcl");
    assert_eq!(rules(&expected), ["command-args"]);
    // The first folder alone doesn't find the file `source` names.
    let mut client = Client::start(Some(&one));
    client.open(&a, "source lib/b.tcl\nf 1\n");
    assert_eq!(client.diagnostics(&a), []);
    assert_eq!(client.shutdown(), Some(0));
    let params = json!({
        "processId": null,
        "capabilities": {},
        "workspaceFolders": [
            {"uri": uri_of(&one), "name": "one"},
            {"uri": uri_of(&two), "name": "two"},
        ],
    });
    let mut client = Client::start_with(tempfile::tempdir().unwrap(), params);
    client.open(&a, "source lib/b.tcl\nf 1\n");
    assert_eq!(client.diagnostics(&a), expected);
    assert_eq!(client.shutdown(), Some(0));
}

#[test]
fn a_folder_added_while_the_server_runs_is_a_root_and_removing_it_takes_it_away() {
    let (_dir, one, two, a) = two_folders();
    let expected = cli_json(&two, "src/a.tcl");
    assert_eq!(rules(&expected), ["command-args"]);
    let mut client = Client::start(Some(&one));
    client.open(&a, "source lib/b.tcl\nf 1\n");
    assert_eq!(client.diagnostics(&a), []);
    let folder = |path: &Path| json!({"uri": uri_of(path), "name": "folder"});
    client.notify(
        "workspace/didChangeWorkspaceFolders",
        json!({"event": {"added": [folder(&two)], "removed": []}}),
    );
    let published = client.published(&uri_of(&a));
    assert_eq!(published["version"], 1);
    assert_eq!(rows(&published), expected);
    client.notify(
        "workspace/didChangeWorkspaceFolders",
        json!({"event": {"added": [], "removed": [folder(&two)]}}),
    );
    assert_eq!(client.diagnostics(&a), []);
    // Removing the first, which is the only one left, gives the no-folder
    // behaviour: a file in no project has no workspace.
    client.notify(
        "workspace/didChangeWorkspaceFolders",
        json!({"event": {"added": [], "removed": [folder(&one)]}}),
    );
    client.notify(
        "workspace/didChangeWorkspaceFolders",
        json!({"event": {"added": [folder(&two)], "removed": []}}),
    );
    assert_eq!(client.diagnostics(&a), expected);
    assert_eq!(client.shutdown(), Some(0));
}

#[test]
fn a_place_is_named_relative_to_the_folder_that_holds_it() {
    let dir = setup(&[
        ("one/keep", ""),
        (
            "two/src/a.tcl",
            "proc inner {} {}\nproc outer {} {}\nouter\n",
        ),
    ]);
    let (one, two) = (dir.path().join("one"), dir.path().join("two"));
    let a = two.join("src/a.tcl");
    let params = json!({
        "processId": null,
        "capabilities": {},
        "workspaceFolders": [
            {"uri": uri_of(&one), "name": "one"},
            {"uri": uri_of(&two), "name": "two"},
        ],
    });
    let mut client = Client::start_with(tempfile::tempdir().unwrap(), params);
    client.open(&a, "proc inner {} {}\nproc outer {} {}\nouter\n");
    assert_eq!(
        client.rename_error(&a, (2, 0), "inner"),
        "`inner` is already used at src/a.tcl:1"
    );
    assert_eq!(client.shutdown(), Some(0));
}

#[test]
fn plume_server_takes_stdio_and_no_other_option() {
    let mut client = Client::spawn_as(tempfile::tempdir().unwrap(), |command| {
        command.arg("--stdio");
    })
    .initialize(json!({"processId": null, "rootUri": null, "capabilities": {}}));
    assert_eq!(client.shutdown(), Some(0));
    let home = tempfile::tempdir().unwrap();
    let output = plume(home.path(), home.path())
        .args(["server", "--bogus"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
}

// --- navigation --------------------------------------------------------

/// A folder `work` with a project config whose package path is `../deps`,
/// a main script that sources `lib/a.tcl` and requires `foo`, and a procs
/// file nothing sources; and `deps/foo`, a package outside the folder.
const NAV_MAIN: &str = "source lib/a.tcl\npackage require foo\nhelper 1\nfoo::x 1 2\nstring len abc\nplace_it\nfrob 1\nputs hi\n";
const NAV_LIB: &str = "# Helps out.\n# Twice.\nproc helper {x {y 2} args} {}\n";
const NAV_PROCS: &str = "proc place_it {} {}\nnamespace eval flow {\n    proc run {n} {}\n}\n";
const NAV_FOO: &str = "# The x of foo.\nproc foo::x {a {b 1}} {}\n";

fn navigation_fixture() -> tempfile::TempDir {
    setup(&[
        (
            "work/plume.toml",
            "[project]\npackage-paths = [\"../deps\"]\n",
        ),
        ("work/main.tcl", NAV_MAIN),
        ("work/lib/a.tcl", NAV_LIB),
        ("work/procs.tcl", NAV_PROCS),
        (
            "deps/foo/pkgIndex.tcl",
            "package ifneeded foo 1.0 [list source [file join $dir foo.tcl]]\n",
        ),
        ("deps/foo/foo.tcl", NAV_FOO),
    ])
}

/// The markdown of a hover and its range, `None` for a `null` answer.
fn hovered(answer: &Value) -> Option<(String, Span)> {
    if answer.is_null() {
        return None;
    }
    assert_eq!(answer["contents"]["kind"], "markdown", "{answer}");
    Some((
        answer["contents"]["value"].as_str().unwrap().to_owned(),
        span(&answer["range"]),
    ))
}

/// The `(uri, span)` of each location of a definition answer, `None` for
/// `null`.
fn locations(answer: &Value) -> Option<Vec<(String, Span)>> {
    if answer.is_null() {
        return None;
    }
    Some(
        answer
            .as_array()
            .unwrap_or_else(|| panic!("not a list of locations: {answer}"))
            .iter()
            .map(|l| (l["uri"].as_str().unwrap().to_owned(), span(&l["range"])))
            .collect(),
    )
}

#[test]
fn hover_shows_a_procs_signature_and_doc_wherever_it_is_defined() {
    let dir = navigation_fixture();
    let work = dir.path().join("work");
    let main = work.join("main.tcl");
    let mut client = Client::start(Some(&work));
    client.open(&main, NAV_MAIN);
    // A proc of a sourced file, with its doc comment.
    assert_eq!(
        hovered(&client.hover(&main, (2, 1))),
        Some((
            "```tcl\nproc ::helper {x {y 2} args}\n```\n\n```text\nHelps out.\nTwice.\n```"
                .to_owned(),
            ((2, 0), (2, 6))
        ))
    );
    // A proc of a package outside the workspace, over the namespace-qualified
    // name word.
    assert_eq!(
        hovered(&client.hover(&main, (3, 4))),
        Some((
            "```tcl\nproc ::foo::x {a {b 1}}\n```\n\n```text\nThe x of foo.\n```".to_owned(),
            ((3, 0), (3, 6))
        ))
    );
    // A procs file nothing sources, and a proc without a doc comment.
    assert_eq!(
        hovered(&client.hover(&main, (5, 0))),
        Some((
            "```tcl\nproc ::place_it {}\n```".to_owned(),
            ((5, 0), (5, 8))
        ))
    );
    assert_eq!(client.shutdown(), Some(0));
}

#[test]
fn hover_shows_a_bundled_commands_synopsis_and_summary() {
    let dir = navigation_fixture();
    let work = dir.path().join("work");
    let main = work.join("main.tcl");
    let mut client = Client::start(Some(&work));
    client.open(&main, NAV_MAIN);
    let length = "```tcl\nstring length string\n```\n\nReturn the number of characters in a string";
    // Over the command word and over the subcommand word: the same.
    assert_eq!(
        hovered(&client.hover(&main, (4, 2))),
        Some((length.to_owned(), ((4, 0), (4, 6))))
    );
    assert_eq!(
        hovered(&client.hover(&main, (4, 8))),
        Some((length.to_owned(), ((4, 7), (4, 10))))
    );
    assert_eq!(
        hovered(&client.hover(&main, (7, 0))),
        Some((
            "```tcl\nputs ?-nonewline? ?channelId? string\n```\n\nWrite to a channel".to_owned(),
            ((7, 0), (7, 4))
        ))
    );
    assert_eq!(client.shutdown(), Some(0));
}

#[test]
fn hover_over_a_source_path_and_a_package_name_shows_the_files() {
    let dir = navigation_fixture();
    let work = dir.path().join("work");
    let main = work.join("main.tcl");
    let mut client = Client::start(Some(&work));
    client.open(&main, NAV_MAIN);
    assert_eq!(
        hovered(&client.hover(&main, (0, 9))),
        Some((
            format!("```text\n{}\n```", work.join("lib/a.tcl").display()),
            ((0, 7), (0, 16))
        ))
    );
    assert_eq!(
        hovered(&client.hover(&main, (1, 18))),
        Some((
            format!(
                "```text\nfoo 1.0 {}\n```",
                dir.path().join("deps/foo/pkgIndex.tcl").display()
            ),
            ((1, 16), (1, 19))
        ))
    );
    assert_eq!(client.shutdown(), Some(0));
}

#[test]
fn hover_over_an_unknown_command_or_an_argument_is_null_and_a_computed_name_is_a_variable() {
    let text = "frob 1\nset c puts\n$c hi\nputs hi\n";
    let dir = setup(&[("work/plume.toml", ""), ("work/a.tcl", text)]);
    let work = dir.path().join("work");
    let a = work.join("a.tcl");
    let mut client = Client::start(Some(&work));
    client.open(&a, text);
    for position in [(0, 1), (0, 5), (3, 6)] {
        assert_eq!(client.hover(&a, position), Value::Null, "{position:?}");
    }
    // A computed command word is the variable it reads.
    assert_eq!(
        hovered(&client.hover(&a, (2, 1))),
        Some((
            "global variable `::c`\n\n```tcl\nset c puts\n```".to_owned(),
            ((2, 0), (2, 2))
        ))
    );
    // A document that isn't open, and params that aren't a position.
    let closed = dir.path().join("work/closed.tcl");
    assert_eq!(client.hover(&closed, (0, 0)), Value::Null);
    let response = client.request("textDocument/hover", json!({"textDocument": {}}));
    assert_eq!(error_code(&response), Some(-32602));
    assert_eq!(client.shutdown(), Some(0));
}

#[test]
fn definition_gives_every_definition_a_call_may_run() {
    let dir = navigation_fixture();
    let work = dir.path().join("work");
    let main = work.join("main.tcl");
    let mut client = Client::start(Some(&work));
    client.open(&main, NAV_MAIN);
    let at = |path: &Path| uri_of(path);
    // A proc of a sourced file: its name word.
    assert_eq!(
        locations(&client.definition(&main, (2, 3))),
        Some(vec![(at(&work.join("lib/a.tcl")), ((2, 5), (2, 11)))])
    );
    // A proc of a package outside the workspace.
    assert_eq!(
        locations(&client.definition(&main, (3, 3))),
        Some(vec![(
            at(&dir.path().join("deps/foo/foo.tcl")),
            ((1, 5), (1, 11))
        )])
    );
    // No file it sees defines it: the workspace's procs of that name.
    assert_eq!(
        locations(&client.definition(&main, (5, 2))),
        Some(vec![(at(&work.join("procs.tcl")), ((0, 5), (0, 13)))])
    );
    // A bundled command and an unknown one give nothing.
    assert_eq!(client.definition(&main, (4, 1)), Value::Null);
    assert_eq!(client.definition(&main, (7, 1)), Value::Null);
    assert_eq!(client.definition(&main, (6, 1)), Value::Null);
    assert_eq!(client.shutdown(), Some(0));
}

#[test]
fn definition_on_a_source_path_and_a_package_name_gives_the_files() {
    let dir = navigation_fixture();
    let work = dir.path().join("work");
    let main = work.join("main.tcl");
    let mut client = Client::start(Some(&work));
    client.open(&main, NAV_MAIN);
    assert_eq!(
        locations(&client.definition(&main, (0, 10))),
        Some(vec![(uri_of(&work.join("lib/a.tcl")), ((0, 0), (0, 0)))])
    );
    assert_eq!(
        locations(&client.definition(&main, (1, 17))),
        Some(vec![(
            uri_of(&dir.path().join("deps/foo/foo.tcl")),
            ((0, 0), (0, 0))
        )])
    );
    assert_eq!(client.shutdown(), Some(0));
}

#[test]
fn a_location_in_an_open_document_has_its_uri_and_its_unsaved_text() {
    let dir = navigation_fixture();
    let work = dir.path().join("work");
    let main = work.join("main.tcl");
    let lib = work.join("lib/a.tcl");
    // The client's spelling of the URI, which is not the canonical one.
    let spelled = format!("{}/lib/%61.tcl", uri_of(&work));
    let unsaved = "\n\n# Moved.\nproc helper {} {}\n";
    let mut client = Client::start(Some(&work));
    client.open(&main, NAV_MAIN);
    client.open_uri(&spelled, unsaved);
    assert_eq!(
        locations(&client.definition(&main, (2, 1))),
        Some(vec![(spelled.clone(), ((3, 5), (3, 11)))])
    );
    let (markdown, _) = hovered(&client.hover(&main, (2, 1))).unwrap();
    assert_eq!(
        markdown,
        "```tcl\nproc ::helper {}\n```\n\n```text\nMoved.\n```"
    );
    // The saved file is what it was before.
    assert_eq!(fs::read_to_string(&lib).unwrap(), NAV_LIB);
    assert_eq!(client.shutdown(), Some(0));
}

#[test]
fn an_answer_right_after_a_change_is_for_the_changed_text() {
    let dir = setup(&[("work/plume.toml", ""), ("work/a.tcl", "")]);
    let work = dir.path().join("work");
    let a = work.join("a.tcl");
    let mut client = Client::start(Some(&work));
    client.open(&a, "proc one {} {}\none\n");
    assert_eq!(
        locations(&client.definition(&a, (1, 1))),
        Some(vec![(uri_of(&a), ((0, 5), (0, 8)))])
    );
    client.change(&a, "\n\nproc two {x} {}\n    two 1\n");
    assert_eq!(client.definition(&a, (1, 1)), Value::Null);
    assert_eq!(
        locations(&client.definition(&a, (3, 5))),
        Some(vec![(uri_of(&a), ((2, 5), (2, 8)))])
    );
    assert_eq!(
        hovered(&client.hover(&a, (3, 5))),
        Some(("```tcl\nproc ::two {x}\n```".to_owned(), ((3, 4), (3, 7))))
    );
    assert_eq!(client.shutdown(), Some(0));
}

#[test]
fn positions_count_astral_characters_and_the_byte_order_mark_as_diagnostics_do() {
    let dir = setup(&[("work/plume.toml", ""), ("work/a.tcl", "")]);
    let work = dir.path().join("work");
    let a = work.join("a.tcl");
    let mut client = Client::start(Some(&work));
    // `😀` is two units; the BOM is a character of line 0.
    client.open(&a, "\u{feff}proc helper {} {}\nset s \"😀\"; helper\r\n");
    assert_eq!(
        locations(&client.definition(&a, (1, 12))),
        Some(vec![(uri_of(&a), ((0, 6), (0, 12)))])
    );
    assert_eq!(
        hovered(&client.hover(&a, (1, 12))),
        Some((
            "```tcl\nproc ::helper {}\n```".to_owned(),
            ((1, 12), (1, 18))
        ))
    );
    // Inside the pair of units, the character; past the line's end, its end.
    assert!(hovered(&client.hover(&a, (1, 10))).is_none());
    assert!(hovered(&client.hover(&a, (1, 99))).is_some());
    // Line 0: the BOM is column 0, so `helper` starts at 6.
    assert!(hovered(&client.hover(&a, (0, 6))).is_some());
    assert_eq!(client.shutdown(), Some(0));
}

#[test]
fn without_a_workspace_navigation_works_within_the_document() {
    let text = "# Doc.\nproc helper {a} {}\nnamespace eval ns {\n    proc inner {} {}\n}\nhelper 1\nsource other.tcl\npackage require foo\n";
    let mut client = Client::start(None);
    let uri = "untitled:Untitled-1";
    client.open_uri(uri, text);
    assert_eq!(
        hovered(&client.at("textDocument/hover", uri, (5, 2))),
        Some((
            "```tcl\nproc ::helper {a}\n```\n\n```text\nDoc.\n```".to_owned(),
            ((5, 0), (5, 6))
        ))
    );
    assert_eq!(
        locations(&client.at("textDocument/definition", uri, (5, 2))),
        Some(vec![(uri.to_owned(), ((1, 5), (1, 11)))])
    );
    // `source` and `package require` navigate nowhere without a workspace.
    assert_eq!(
        client.at("textDocument/definition", uri, (6, 8)),
        Value::Null
    );
    assert_eq!(
        client.at("textDocument/definition", uri, (7, 17)),
        Value::Null
    );
    let symbols = client.document_symbols(uri);
    assert_eq!(symbols.as_array().unwrap().len(), 3);
    assert_eq!(client.workspace_symbols(""), json!([]));
    assert_eq!(client.shutdown(), Some(0));
}

/// The children of a `DocumentSymbol`.
fn children(symbol: &Value) -> Vec<Value> {
    symbol["children"].as_array().cloned().unwrap_or_default()
}

const NAV_OUTLINE: &str = "proc top {a {b 1}} {}\nnamespace eval outer {\n    namespace eval inner {\n        proc deep {} {}\n    }\n    proc mid args {}\n}\n";

#[test]
fn document_symbols_nest_as_written_for_a_hierarchical_client() {
    let dir = setup(&[("work/plume.toml", ""), ("work/a.tcl", "")]);
    let work = dir.path().join("work");
    let a = work.join("a.tcl");
    let mut client = Client::start_with(
        tempfile::tempdir().unwrap(),
        json!({
            "processId": null,
            "rootUri": uri_of(&work),
            "capabilities": {"textDocument": {"documentSymbol": {"hierarchicalDocumentSymbolSupport": true}}},
        }),
    );
    client.open(&a, NAV_OUTLINE);
    let symbols = client.document_symbols(&uri_of(&a));
    let symbols = symbols.as_array().unwrap();
    assert_eq!(symbols.len(), 2);
    let top = &symbols[0];
    assert_eq!(top["name"], "top");
    assert_eq!(top["kind"], 12);
    assert_eq!(top["detail"], "a {b 1}");
    assert_eq!(span(&top["range"]), ((0, 0), (0, 21)));
    assert_eq!(span(&top["selectionRange"]), ((0, 5), (0, 8)));
    let outer = &symbols[1];
    assert_eq!(outer["name"], "outer");
    assert_eq!(outer["kind"], 3);
    assert_eq!(span(&outer["range"]), ((1, 0), (6, 1)));
    assert_eq!(span(&outer["selectionRange"]), ((1, 15), (1, 20)));
    let inside = children(outer);
    assert_eq!(inside.len(), 2);
    assert_eq!(inside[0]["name"], "inner");
    assert_eq!(inside[1]["name"], "mid");
    let deep = children(&inside[0]);
    assert_eq!(deep.len(), 1);
    assert_eq!(deep[0]["name"], "deep");
    assert_eq!(span(&deep[0]["selectionRange"]), ((3, 13), (3, 17)));
    // The current text, with no pass in between.
    client.change(&a, "proc only {} {}\n");
    let symbols = client.document_symbols(&uri_of(&a));
    assert_eq!(symbols.as_array().unwrap().len(), 1);
    assert_eq!(symbols[0]["name"], "only");
    assert_eq!(client.shutdown(), Some(0));
}

#[test]
fn document_symbols_are_flat_for_a_client_that_cannot_nest() {
    let dir = setup(&[("work/plume.toml", ""), ("work/a.tcl", "")]);
    let work = dir.path().join("work");
    let a = work.join("a.tcl");
    let mut client = Client::start(Some(&work));
    client.open(&a, NAV_OUTLINE);
    let symbols = client.document_symbols(&uri_of(&a));
    let rows: Vec<(String, u64, Option<String>)> = symbols
        .as_array()
        .unwrap()
        .iter()
        .map(|s| {
            assert_eq!(s["location"]["uri"], uri_of(&a));
            (
                s["name"].as_str().unwrap().to_owned(),
                s["kind"].as_u64().unwrap(),
                s["containerName"].as_str().map(str::to_owned),
            )
        })
        .collect();
    // Depth first, with the parent's name.
    assert_eq!(
        rows,
        [
            ("top".to_owned(), 12, None),
            ("outer".to_owned(), 3, None),
            ("inner".to_owned(), 3, Some("outer".to_owned())),
            ("deep".to_owned(), 12, Some("inner".to_owned())),
            ("mid".to_owned(), 12, Some("outer".to_owned())),
        ]
    );
    assert_eq!(span(&symbols[0]["location"]["range"]), ((0, 0), (0, 21)));
    // A document that isn't open.
    assert_eq!(
        client.document_symbols(&uri_of(&work.join("none.tcl"))),
        Value::Null
    );
    assert_eq!(client.shutdown(), Some(0));
}

#[test]
fn workspace_symbols_list_the_procs_of_the_workspaces_own_files() {
    let dir = navigation_fixture();
    let work = dir.path().join("work");
    let main = work.join("main.tcl");
    let mut client = Client::start(Some(&work));
    client.open(&main, NAV_MAIN);
    let names = |client: &mut Client, query: &str| -> Vec<(String, u64, String)> {
        client
            .workspace_symbols(query)
            .as_array()
            .unwrap()
            .iter()
            .map(|s| {
                (
                    s["name"].as_str().unwrap().to_owned(),
                    s["kind"].as_u64().unwrap(),
                    s["location"]["uri"].as_str().unwrap().to_owned(),
                )
            })
            .collect()
    };
    let (a, procs) = (
        uri_of(&work.join("lib/a.tcl")),
        uri_of(&work.join("procs.tcl")),
    );
    // Every proc of the workspace's own files, by path then source order;
    // not the package's `foo::x` outside it.
    assert_eq!(
        names(&mut client, ""),
        [
            ("helper".to_owned(), 12, a.clone()),
            ("place_it".to_owned(), 12, procs.clone()),
            ("flow::run".to_owned(), 12, procs.clone()),
        ]
    );
    assert_eq!(names(&mut client, "HLP"), [("helper".to_owned(), 12, a)]);
    assert_eq!(
        names(&mut client, "fr"),
        [("flow::run".to_owned(), 12, procs)]
    );
    assert_eq!(names(&mut client, "x"), []);
    let found = client.workspace_symbols("flow");
    assert_eq!(span(&found[0]["location"]["range"]), ((2, 9), (2, 12)));
    assert_eq!(client.shutdown(), Some(0));
}

#[test]
fn symbols_with_a_broken_config_are_null_and_the_message_is_shown_once() {
    let text = "proc f {} {}\n";
    let dir = setup(&[
        ("a.tcl", text),
        ("plume.toml", "ignore = [\"redundant-exp\"]\n"),
    ]);
    let a = dir.path().join("a.tcl");
    let home = tempfile::tempdir().unwrap();
    let errors = cli_stderr(dir.path(), home.path(), "a.tcl", "error");
    assert_eq!(errors.len(), 1);
    let mut client = Client::start(Some(dir.path()));
    client.open(&a, text);
    assert_eq!(client.document_symbols(&uri_of(&a)), Value::Null);
    assert_eq!(client.document_symbols(&uri_of(&a)), Value::Null);
    // Nothing was linted: no hover and no definition.
    assert_eq!(client.hover(&a, (0, 6)), Value::Null);
    assert_eq!(client.definition(&a, (0, 6)), Value::Null);
    assert_eq!(client.message(), (1, errors[0].clone()));
    assert_eq!(client.diagnostics(&a), []);
    assert_eq!(client.shutdown(), Some(0));
    assert_eq!(client.leftovers(), [] as [&str; 0]);
}

#[test]
fn a_workspace_symbol_answer_holds_at_most_a_thousand_symbols() {
    let procs: Vec<String> = (0..1005)
        .map(|n| format!("proc p{n} {{}} {{}}\n"))
        .collect();
    let procs = procs.concat();
    let dir = setup(&[("work/plume.toml", ""), ("work/a.tcl", &procs)]);
    let work = dir.path().join("work");
    let a = work.join("a.tcl");
    let mut client = Client::start(Some(&work));
    client.open(&a, &procs);
    let found = client.workspace_symbols("");
    assert_eq!(found.as_array().unwrap().len(), 1000);
    assert_eq!(found[0]["name"], "p0");
    assert_eq!(found[999]["name"], "p999");
    assert_eq!(client.shutdown(), Some(0));
}

// --- navigation of variables and TclOO ---------------------------------

/// A folder `work` whose main script sets globals, sources a class file and
/// requires `geo`, a package on the project's package path that has a class
/// and a namespace variable; and `setup.tcl`, which nothing sources.
const VAR_MAIN: &str = "source lib/shapes.tcl\n\
package require geo\n\
set mode fast\n\
set mode slow\n\
proc run {n {limit 10}} {\n\
\x20   global mode flow_flag\n\
\x20   set total 0\n\
\x20   incr total $n\n\
\x20   puts \"$mode $total $limit\"\n\
\x20   set s [Circle new 2]\n\
\x20   $s area\n\
\x20   geo::Ring create r\n\
\x20   r area\n\
\x20   puts $geo::scale\n\
\x20   puts $flow_flag\n\
}\n";
const VAR_SETUP: &str = "set flow_flag 1\nset mode setup\n";
const VAR_SHAPES: &str = "# A shape.\n\
oo::class create Shape {\n\
\x20   variable name\n\
\x20   method area {} { return 0 }\n\
\x20   method describe {} {\n\
\x20       puts \"$name [my area]\"\n\
\x20   }\n\
}\n\
# A circle.\n\
oo::class create Circle {\n\
\x20   superclass Shape\n\
\x20   variable r\n\
\x20   constructor {radius} { set r $radius }\n\
\x20   method area {} { return [expr {3 * $r * $r}] }\n\
}\n";
const VAR_GEO: &str = "namespace eval geo {\n\
\x20   variable scale 2\n\
\x20   # A ring.\n\
\x20   oo::class create Ring {\n\
\x20       method area {} { return 1 }\n\
\x20   }\n\
}\n";

fn variable_fixture() -> tempfile::TempDir {
    setup(&[
        (
            "work/plume.toml",
            "[project]\npackage-paths = [\"../deps\"]\n",
        ),
        ("work/main.tcl", VAR_MAIN),
        ("work/setup.tcl", VAR_SETUP),
        ("work/lib/shapes.tcl", VAR_SHAPES),
        (
            "deps/geo/pkgIndex.tcl",
            "package ifneeded geo 1.0 [list source [file join $dir geo.tcl]]\n",
        ),
        ("deps/geo/geo.tcl", VAR_GEO),
    ])
}

/// The position of the `n`th (from 0) `needle` in `text`, moved `by`
/// characters to the right.
fn find(text: &str, needle: &str, n: usize, by: u64) -> (u64, u64) {
    let at = text
        .match_indices(needle)
        .nth(n)
        .unwrap_or_else(|| panic!("no {n}th {needle:?}"))
        .0;
    let line = text[..at].matches('\n').count() as u64;
    let start = text[..at].rfind('\n').map_or(0, |i| i + 1);
    (line, (at - start) as u64 + by)
}

/// The span of the `n`th `needle` of `text`.
fn word_at(text: &str, needle: &str, n: usize) -> Span {
    let (line, character) = find(text, needle, n, 0);
    ((line, character), (line, character + needle.len() as u64))
}

/// A client on the fixture with the main script and the class file open.
fn variable_client(dir: &tempfile::TempDir) -> (Client, std::path::PathBuf, std::path::PathBuf) {
    let work = dir.path().join("work");
    let (main, shapes) = (work.join("main.tcl"), work.join("lib/shapes.tcl"));
    let mut client = Client::start(Some(&work));
    client.open(&main, VAR_MAIN);
    client.open(&shapes, VAR_SHAPES);
    (client, main, shapes)
}

#[test]
fn hover_over_a_variable_names_it_and_shows_where_it_is_set() {
    let dir = variable_fixture();
    let (mut client, main, _) = variable_client(&dir);
    let line = |n: usize| VAR_MAIN.lines().nth(n).unwrap();
    assert_eq!(line(8), "    puts \"$mode $total $limit\"");
    // A parameter with its default.
    assert_eq!(
        hovered(&client.hover(&main, find(VAR_MAIN, "$limit", 0, 2))),
        Some((
            "parameter `limit` of proc `::run`, default `10`".to_owned(),
            word_at(VAR_MAIN, "$limit", 0)
        ))
    );
    // A local, with the line of each write.
    assert_eq!(
        hovered(&client.hover(&main, find(VAR_MAIN, "$total", 0, 2))),
        Some((
            "local variable `total` of proc `::run`\n\n```tcl\nset total 0\nincr total $n\n```"
                .to_owned(),
            word_at(VAR_MAIN, "$total", 0)
        ))
    );
    // The name word of a command is a variable word too.
    assert_eq!(
        hovered(&client.hover(&main, find(VAR_MAIN, "set total", 0, 5)))
            .unwrap()
            .0,
        "local variable `total` of proc `::run`\n\n```tcl\nset total 0\nincr total $n\n```"
    );
    // A link and what it links to, with the places the global is set.
    assert_eq!(
        hovered(&client.hover(&main, find(VAR_MAIN, "$mode", 0, 2))),
        Some((
            "`mode`, linked by `global` to `::mode`\n\n```tcl\nset mode fast\nset mode slow\n```"
                .to_owned(),
            word_at(VAR_MAIN, "$mode", 0)
        ))
    );
    // A global only the setup file sets, which nothing sources.
    assert_eq!(
        hovered(&client.hover(&main, find(VAR_MAIN, "$flow_flag", 0, 2)))
            .unwrap()
            .0,
        "`flow_flag`, linked by `global` to `::flow_flag`\n\n```tcl\nset flow_flag 1\n```"
    );
    // A namespace variable of a package.
    assert_eq!(
        hovered(&client.hover(&main, find(VAR_MAIN, "$geo::scale", 0, 2)))
            .unwrap()
            .0,
        "namespace variable `::geo::scale`\n\n```tcl\nvariable scale 2\n```"
    );
    assert_eq!(client.shutdown(), Some(0));
}

#[test]
fn hover_over_a_variable_nothing_names_is_null() {
    let dir = variable_fixture();
    let (mut client, main, _) = variable_client(&dir);
    // A value that is no variable, and a default value.
    assert_eq!(
        client.hover(&main, find(VAR_MAIN, "fast", 0, 1)),
        Value::Null
    );
    assert_eq!(client.hover(&main, find(VAR_MAIN, "10", 0, 1)), Value::Null);
    assert_eq!(client.shutdown(), Some(0));
}

#[test]
fn definition_of_a_variable_goes_where_it_is_declared_or_set() {
    let dir = variable_fixture();
    let (mut client, main, _) = variable_client(&dir);
    let work = dir.path().join("work");
    let here = uri_of(&main);
    // A parameter: the parameter.
    assert_eq!(
        locations(&client.definition(&main, find(VAR_MAIN, "$limit", 0, 2))),
        Some(vec![(here.clone(), word_at(VAR_MAIN, "limit", 0))])
    );
    // A local: every write in its scope, in source order.
    assert_eq!(
        locations(&client.definition(&main, find(VAR_MAIN, "$total", 0, 2))),
        Some(vec![
            (here.clone(), word_at(VAR_MAIN, "total", 0)),
            (here.clone(), word_at(VAR_MAIN, "total", 1)),
        ])
    );
    // A global the proc links: every place the files it sees set it.
    assert_eq!(
        locations(&client.definition(&main, find(VAR_MAIN, "$mode", 0, 2))),
        Some(vec![
            (here.clone(), word_at(VAR_MAIN, "mode", 0)),
            (here.clone(), word_at(VAR_MAIN, "mode", 1)),
        ])
    );
    // Only the setup file, which nothing sources, sets this one.
    assert_eq!(
        locations(&client.definition(&main, find(VAR_MAIN, "$flow_flag", 0, 2))),
        Some(vec![(
            uri_of(&work.join("setup.tcl")),
            word_at(VAR_SETUP, "flow_flag", 0)
        )])
    );
    // A namespace variable of a package file.
    assert_eq!(
        locations(&client.definition(&main, find(VAR_MAIN, "$geo::scale", 0, 2))),
        Some(vec![(
            uri_of(&dir.path().join("deps/geo/geo.tcl")),
            word_at(VAR_GEO, "scale", 0)
        )])
    );
    assert_eq!(client.shutdown(), Some(0));
}

#[test]
fn hover_and_definition_of_a_class_word() {
    let dir = variable_fixture();
    let (mut client, main, _) = variable_client(&dir);
    let work = dir.path().join("work");
    // `Circle new`: its superclass, constructor and methods, and its doc.
    assert_eq!(
        hovered(&client.hover(&main, find(VAR_MAIN, "Circle", 0, 2))),
        Some((
            "```tcl\noo::class create ::Circle {\n    superclass ::Shape\n    constructor {radius}\n    method area {}\n}\n```\n\n```text\nA circle.\n```"
                .to_owned(),
            word_at(VAR_MAIN, "Circle", 0)
        ))
    );
    assert_eq!(
        locations(&client.definition(&main, find(VAR_MAIN, "Circle", 0, 2))),
        Some(vec![(
            uri_of(&work.join("lib/shapes.tcl")),
            word_at(VAR_SHAPES, "Circle", 0)
        )])
    );
    // A class of a package, over a namespace-qualified word.
    assert_eq!(
        hovered(&client.hover(&main, find(VAR_MAIN, "geo::Ring", 0, 6)))
            .unwrap()
            .0,
        "```tcl\noo::class create ::geo::Ring {\n    method area {}\n}\n```\n\n```text\nA ring.\n```"
    );
    assert_eq!(
        locations(&client.definition(&main, find(VAR_MAIN, "geo::Ring", 0, 6))),
        Some(vec![(
            uri_of(&dir.path().join("deps/geo/geo.tcl")),
            word_at(VAR_GEO, "Ring", 0)
        )])
    );
    // A `superclass` word, in the class file.
    let shapes = work.join("lib/shapes.tcl");
    assert_eq!(
        hovered(&client.hover(&shapes, find(VAR_SHAPES, "superclass Shape", 0, 12)))
            .unwrap()
            .0,
        "```tcl\noo::class create ::Shape {\n    method area {}\n    method describe {}\n}\n```\n\n```text\nA shape.\n```"
    );
    assert_eq!(client.shutdown(), Some(0));
}

#[test]
fn hover_and_definition_of_a_method_word() {
    let dir = variable_fixture();
    let (mut client, main, shapes) = variable_client(&dir);
    let (here, lib) = (uri_of(&main), uri_of(&shapes));
    // `$s area` with `s` typed by `set s [Circle new 2]`.
    assert_eq!(
        hovered(&client.hover(&main, find(VAR_MAIN, "$s area", 0, 4))),
        Some((
            "```tcl\noo::define ::Circle method area {}\n```".to_owned(),
            word_at(VAR_MAIN, "area", 0)
        ))
    );
    assert_eq!(
        locations(&client.definition(&main, find(VAR_MAIN, "$s area", 0, 4))),
        Some(vec![(lib.clone(), word_at(VAR_SHAPES, "area", 2))])
    );
    // `r area` for the object `geo::Ring create r` makes: a package file.
    assert_eq!(
        hovered(&client.hover(&main, find(VAR_MAIN, "r area", 0, 3)))
            .unwrap()
            .0,
        "```tcl\noo::define ::geo::Ring method area {}\n```"
    );
    assert_eq!(
        locations(&client.definition(&main, find(VAR_MAIN, "r area", 0, 3))),
        Some(vec![(
            uri_of(&dir.path().join("deps/geo/geo.tcl")),
            word_at(VAR_GEO, "area", 0)
        )])
    );
    // `my area` in `Shape`: its own definition, then the override of the
    // subclass.
    assert_eq!(
        locations(&client.definition(&shapes, find(VAR_SHAPES, "my area", 0, 4))),
        Some(vec![
            (lib.clone(), word_at(VAR_SHAPES, "area", 0)),
            (lib.clone(), word_at(VAR_SHAPES, "area", 2)),
        ])
    );
    assert_eq!(
        hovered(&client.hover(&shapes, find(VAR_SHAPES, "my area", 0, 4)))
            .unwrap()
            .0,
        "```tcl\noo::define ::Shape method area {}\n```\n\n---\n\n```tcl\noo::define ::Circle method area {}\n```"
    );
    // The name word of a `method` definition.
    assert_eq!(
        hovered(&client.hover(&shapes, find(VAR_SHAPES, "method describe", 0, 9)))
            .unwrap()
            .0,
        "```tcl\noo::define ::Shape method describe {}\n```"
    );
    // A variable its class declares, in a method.
    assert_eq!(
        hovered(&client.hover(&shapes, find(VAR_SHAPES, "$name", 0, 2)))
            .unwrap()
            .0,
        "variable `name` of class `::Shape`\n\n```tcl\nvariable name\n```"
    );
    assert_eq!(
        locations(&client.definition(&shapes, find(VAR_SHAPES, "$name", 0, 2))),
        Some(vec![(lib, word_at(VAR_SHAPES, "name", 0))])
    );
    assert_ne!(here, uri_of(&shapes));
    assert_eq!(client.shutdown(), Some(0));
}

#[test]
fn document_symbols_list_classes_with_their_methods() {
    let dir = variable_fixture();
    let work = dir.path().join("work");
    let shapes = work.join("lib/shapes.tcl");
    let mut client = Client::start_with(
        tempfile::tempdir().unwrap(),
        json!({
            "processId": null,
            "rootUri": uri_of(&work),
            "capabilities": {"textDocument": {"documentSymbol": {"hierarchicalDocumentSymbolSupport": true}}},
        }),
    );
    client.open(&shapes, VAR_SHAPES);
    let symbols = client.document_symbols(&uri_of(&shapes));
    let symbols = symbols.as_array().unwrap();
    assert_eq!(symbols.len(), 2);
    let shape = &symbols[0];
    assert_eq!(shape["name"], "Shape");
    assert_eq!(shape["kind"], 5);
    assert_eq!(
        span(&shape["selectionRange"]),
        word_at(VAR_SHAPES, "Shape", 0)
    );
    let methods = children(shape);
    assert_eq!(methods.len(), 2);
    assert_eq!(methods[0]["name"], "area");
    assert_eq!(methods[0]["kind"], 6);
    assert_eq!(methods[0]["detail"], "");
    assert_eq!(methods[1]["name"], "describe");
    let circle = children(&symbols[1]);
    let names: Vec<(&str, u64)> = circle
        .iter()
        .map(|c| (c["name"].as_str().unwrap(), c["kind"].as_u64().unwrap()))
        .collect();
    assert_eq!(names, [("constructor", 9), ("area", 6)]);
    assert_eq!(circle[0]["detail"], "radius");
    assert_eq!(client.shutdown(), Some(0));
}

#[test]
fn workspace_symbols_list_classes_and_methods_beside_procs() {
    let dir = variable_fixture();
    let (mut client, _, _) = variable_client(&dir);
    let rows = |client: &mut Client, query: &str| -> Vec<(String, u64, Option<String>)> {
        client
            .workspace_symbols(query)
            .as_array()
            .unwrap()
            .iter()
            .map(|s| {
                (
                    s["name"].as_str().unwrap().to_owned(),
                    s["kind"].as_u64().unwrap(),
                    s["containerName"].as_str().map(str::to_owned),
                )
            })
            .collect()
    };
    let row = |name: &str, kind: u64, container: Option<&str>| {
        (name.to_owned(), kind, container.map(str::to_owned))
    };
    // Path order, then source order; the package's `geo::Ring` is outside
    // the workspace.
    assert_eq!(
        rows(&mut client, ""),
        [
            row("Shape", 5, None),
            row("area", 6, Some("Shape")),
            row("describe", 6, Some("Shape")),
            row("Circle", 5, None),
            row("area", 6, Some("Circle")),
            row("run", 12, None),
        ]
    );
    // A method matches by its name, a class by its qualified name.
    assert_eq!(
        rows(&mut client, "area"),
        [
            row("area", 6, Some("Shape")),
            row("area", 6, Some("Circle"))
        ]
    );
    assert_eq!(rows(&mut client, "circ"), [row("Circle", 5, None)]);
    assert_eq!(client.shutdown(), Some(0));
}

#[test]
fn variables_classes_and_methods_are_navigable_in_a_document_alone() {
    let text = "set g 1\nproc f {a} {\n    global g\n    set t $a\n    puts $g$t\n}\noo::class create K {\n    method m {} {}\n    method n {} {my m}\n}\n";
    let mut client = Client::start(None);
    let uri = "untitled:Untitled-1";
    client.open_uri(uri, text);
    let at = |client: &mut Client, needle: &str, n: usize, by: u64| {
        client.at("textDocument/hover", uri, find(text, needle, n, by))
    };
    assert_eq!(
        hovered(&at(&mut client, "$t", 0, 1)).unwrap().0,
        "local variable `t` of proc `::f`\n\n```tcl\nset t $a\n```"
    );
    assert_eq!(
        hovered(&at(&mut client, "$g", 0, 1)).unwrap().0,
        "`g`, linked by `global` to `::g`\n\n```tcl\nset g 1\n```"
    );
    assert_eq!(
        hovered(&at(&mut client, "my m", 0, 3)).unwrap().0,
        "```tcl\noo::define ::K method m {}\n```"
    );
    assert_eq!(
        hovered(&at(&mut client, "create K", 0, 7)).unwrap().0,
        "```tcl\noo::class create ::K {\n    method m {}\n    method n {}\n}\n```"
    );
    assert_eq!(client.shutdown(), Some(0));
}

#[test]
fn document_symbols_are_flat_with_the_class_as_container_for_a_client_that_cannot_nest() {
    let dir = variable_fixture();
    let work = dir.path().join("work");
    let shapes = work.join("lib/shapes.tcl");
    let mut client = Client::start(Some(&work));
    client.open(&shapes, VAR_SHAPES);
    let symbols = client.document_symbols(&uri_of(&shapes));
    let rows: Vec<(String, u64, Option<String>)> = symbols
        .as_array()
        .unwrap()
        .iter()
        .map(|s| {
            (
                s["name"].as_str().unwrap().to_owned(),
                s["kind"].as_u64().unwrap(),
                s["containerName"].as_str().map(str::to_owned),
            )
        })
        .collect();
    let row = |name: &str, kind: u64, container: Option<&str>| {
        (name.to_owned(), kind, container.map(str::to_owned))
    };
    assert_eq!(
        rows,
        [
            row("Shape", 5, None),
            row("area", 6, Some("Shape")),
            row("describe", 6, Some("Shape")),
            row("Circle", 5, None),
            row("constructor", 9, Some("Circle")),
            row("area", 6, Some("Circle")),
        ]
    );
    assert_eq!(client.shutdown(), Some(0));
}

#[test]
fn a_workspace_symbol_answer_holds_at_most_a_thousand_symbols_of_every_kind() {
    // 400 classes with two methods each, and 100 procs: 1,300 symbols.
    let classes: Vec<String> = (0..400)
        .map(|n| {
            format!(
                "oo::class create C{n} {{\n    method a {{}} {{}}\n    method b {{}} {{}}\n}}\n"
            )
        })
        .collect();
    let procs: Vec<String> = (0..100).map(|n| format!("proc p{n} {{}} {{}}\n")).collect();
    let text = classes.concat() + &procs.concat();
    let dir = setup(&[("work/plume.toml", ""), ("work/a.tcl", &text)]);
    let work = dir.path().join("work");
    let a = work.join("a.tcl");
    let mut client = Client::start(Some(&work));
    client.open(&a, &text);
    let found = client.workspace_symbols("");
    let found = found.as_array().unwrap();
    assert_eq!(found.len(), 1000);
    assert_eq!(found[0]["name"], "C0");
    assert_eq!(found[1]["name"], "a");
    assert_eq!(found[1]["containerName"], "C0");
    // 333 classes with their methods are 999 symbols; the 1,000th is the
    // next class, with no method after it.
    assert_eq!(found[998]["name"], "b");
    assert_eq!(found[998]["containerName"], "C332");
    assert_eq!(found[999]["name"], "C333");
    assert_eq!(client.shutdown(), Some(0));
}

// --- references, highlight, call hierarchy and rename --------------------

const REF_MAIN: &str =
    "source lib/a.tcl\npackage require foo\nset g 1\nhelper $g\nfoo::x 1 2\nputs \"done\"\n";
const REF_LIB: &str =
    "proc helper {x} {\n    global g\n    puts $g\n    inner $x\n}\nproc inner {y} { return $y }\n";
const REF_LOOSE: &str = "helper 2\nproc caller {} { helper 3; inner 1 }\nputs \"inner is next\"\n";
const REF_DYN: &str = "proc d {x} {\n    eval $script\n    puts $x\n}\n";
const REF_OO: &str = "oo::class create C {\n    method m {} {}\n}\n";
const REF_UNSET: &str = "puts $nothing_sets_it\n";
const REF_FOO: &str = "proc foo::x {a {b 1}} {}\n";

/// A folder `work` of a main script that sources `lib/a.tcl` and requires
/// `foo`, a file nothing sources, and files for each refusal; and
/// `deps/foo`, a package outside the folder.
fn references_fixture() -> tempfile::TempDir {
    setup(&[
        (
            "work/plume.toml",
            "[project]\npackage-paths = [\"../deps\"]\n",
        ),
        ("work/main.tcl", REF_MAIN),
        ("work/lib/a.tcl", REF_LIB),
        ("work/loose.tcl", REF_LOOSE),
        ("work/dyn.tcl", REF_DYN),
        ("work/oo.tcl", REF_OO),
        ("work/unset.tcl", REF_UNSET),
        (
            "deps/foo/pkgIndex.tcl",
            "package ifneeded foo 1.0 [list source [file join $dir foo.tcl]]\n",
        ),
        ("deps/foo/foo.tcl", REF_FOO),
    ])
}

/// A client in the folder `work` of [`references_fixture`] with `main.tcl`
/// open.
fn references_client(dir: &Path) -> Client {
    let work = dir.join("work");
    let mut client = Client::start(Some(&work));
    client.open(&work.join("main.tcl"), REF_MAIN);
    client
}

impl Client {
    /// The result of `textDocument/references`.
    fn references(&mut self, path: &Path, position: (u64, u64), declaration: bool) -> Value {
        let params = json!({
            "textDocument": {"uri": uri_of(path)},
            "position": {"line": position.0, "character": position.1},
            "context": {"includeDeclaration": declaration},
        });
        let response = self.request("textDocument/references", params);
        response
            .response_result
            .unwrap_or_else(|e| panic!("references failed: {e:?}"))
    }

    /// The result of `method` for the document at `path` and a position,
    /// or its error as `(code, message)`.
    fn try_at(
        &mut self,
        method: &str,
        path: &Path,
        position: (u64, u64),
        extra: &Value,
    ) -> Result<Value, (i32, String)> {
        let mut params = json!({
            "textDocument": {"uri": uri_of(path)},
            "position": {"line": position.0, "character": position.1},
        });
        for (key, value) in extra.as_object().into_iter().flatten() {
            params[key] = value.clone();
        }
        self.request(method, params)
            .response_result
            .map_err(|e| (e.code, e.message))
    }

    /// The error of a `textDocument/rename` to `new_name`.
    fn rename_error(&mut self, path: &Path, position: (u64, u64), new_name: &str) -> String {
        let answer = self.try_at(
            "textDocument/rename",
            path,
            position,
            &json!({"newName": new_name}),
        );
        match answer {
            Err((code, message)) => {
                assert_eq!(code, -32803, "{message}");
                message
            }
            Ok(edit) => panic!("renamed: {edit}"),
        }
    }
}

/// `(file name below `work`, span)` of each location of a references
/// answer.
fn places(answer: &Value) -> Vec<(String, Span)> {
    answer
        .as_array()
        .unwrap_or_else(|| panic!("not a list of locations: {answer}"))
        .iter()
        .map(|l| {
            let uri = l["uri"].as_str().unwrap();
            let name = uri.rsplit("/work/").next().unwrap().to_owned();
            (name, span(&l["range"]))
        })
        .collect()
}

fn at(name: &str, range: Span) -> (String, Span) {
    (name.to_owned(), range)
}

#[test]
fn references_give_every_use_in_the_workspace_in_path_order() {
    let dir = references_fixture();
    let main = dir.path().join("work/main.tcl");
    let mut client = references_client(dir.path());
    let all = [
        at("lib/a.tcl", ((0, 5), (0, 11))),
        at("loose.tcl", ((0, 0), (0, 6))),
        at("loose.tcl", ((1, 17), (1, 23))),
        at("main.tcl", ((3, 0), (3, 6))),
    ];
    assert_eq!(places(&client.references(&main, (3, 0), true)), all);
    // Without the declaration.
    assert_eq!(places(&client.references(&main, (3, 0), false)), all[1..]);
    // A variable's writes are references, a parameter is a declaration.
    assert_eq!(
        places(&client.references(&main, (3, 8), true)),
        [
            at("lib/a.tcl", ((1, 11), (1, 12))),
            at("lib/a.tcl", ((2, 10), (2, 11))),
            at("main.tcl", ((2, 4), (2, 5))),
            at("main.tcl", ((3, 8), (3, 9))),
        ]
    );
    assert_eq!(client.shutdown(), Some(0));
}

#[test]
fn references_of_a_package_proc_are_in_the_own_files_only() {
    let dir = references_fixture();
    let main = dir.path().join("work/main.tcl");
    let mut client = references_client(dir.path());
    assert_eq!(
        places(&client.references(&main, (4, 5), true)),
        [at("main.tcl", ((4, 5), (4, 6)))]
    );
    assert_eq!(client.shutdown(), Some(0));
}

#[test]
fn references_of_a_bundled_command_a_source_path_and_a_string_are_null() {
    let dir = references_fixture();
    let main = dir.path().join("work/main.tcl");
    let mut client = references_client(dir.path());
    for position in [(5, 0), (0, 9), (1, 17), (5, 6)] {
        assert_eq!(
            client.references(&main, position, true),
            Value::Null,
            "{position:?}"
        );
    }
    assert_eq!(client.shutdown(), Some(0));
}

#[test]
fn a_document_that_is_no_file_finds_its_references_within_itself() {
    let mut client = Client::start(None);
    client.open_uri("untitled:a", "proc f {} {}\nf\n");
    let answer = client.at_references("untitled:a", (1, 0));
    assert_eq!(
        answer,
        json!([
            {"uri": "untitled:a", "range": lsp_range(((0, 5), (0, 6)))},
            {"uri": "untitled:a", "range": lsp_range(((1, 0), (1, 1)))},
        ])
    );
    assert_eq!(client.shutdown(), Some(0));
}

impl Client {
    fn at_references(&mut self, uri: &str, position: (u64, u64)) -> Value {
        let params = json!({
            "textDocument": {"uri": uri},
            "position": {"line": position.0, "character": position.1},
            "context": {"includeDeclaration": true},
        });
        self.request("textDocument/references", params)
            .response_result
            .unwrap_or_else(|e| panic!("references failed: {e:?}"))
    }
}

#[test]
fn highlights_are_reads_writes_and_text_within_the_document() {
    let dir = references_fixture();
    let work = dir.path().join("work");
    let (main, lib) = (work.join("main.tcl"), work.join("lib/a.tcl"));
    let mut client = references_client(dir.path());
    client.open(&lib, REF_LIB);
    let highlight = |client: &mut Client, path: &Path, position: (u64, u64)| {
        client.at("textDocument/documentHighlight", &uri_of(path), position)
    };
    // A global in `main.tcl`: written, then read. Only this document.
    assert_eq!(
        highlight(&mut client, &main, (2, 4)),
        json!([
            {"range": lsp_range(((2, 4), (2, 5))), "kind": 3},
            {"range": lsp_range(((3, 8), (3, 9))), "kind": 2},
        ])
    );
    // In `lib/a.tcl` the link word is text and the substitution a read.
    assert_eq!(
        highlight(&mut client, &lib, (2, 10)),
        json!([
            {"range": lsp_range(((1, 11), (1, 12))), "kind": 1},
            {"range": lsp_range(((2, 10), (2, 11))), "kind": 2},
        ])
    );
    // A parameter and its read; a proc is text.
    assert_eq!(
        highlight(&mut client, &lib, (0, 13)),
        json!([
            {"range": lsp_range(((0, 13), (0, 14))), "kind": 1},
            {"range": lsp_range(((3, 11), (3, 12))), "kind": 2},
        ])
    );
    assert_eq!(
        highlight(&mut client, &lib, (0, 5)),
        json!([{"range": lsp_range(((0, 5), (0, 11))), "kind": 1}])
    );
    assert_eq!(highlight(&mut client, &main, (5, 0)), Value::Null);
    assert_eq!(client.shutdown(), Some(0));
}

/// A call hierarchy item as the server sends it.
fn item(uri: &str, name: &str, kind: u64, detail: Option<&str>, range: Span) -> Value {
    let mut item = json!({
        "name": name,
        "kind": kind,
        "uri": uri,
        "range": lsp_range(range),
        "selectionRange": lsp_range(range),
    });
    if let Some(detail) = detail {
        item["detail"] = json!(detail);
    }
    item
}

#[test]
fn call_hierarchy_gives_the_definition_its_callers_and_its_callees() {
    let dir = references_fixture();
    let work = dir.path().join("work");
    let main = work.join("main.tcl");
    let mut client = references_client(dir.path());
    let (lib, loose) = (
        uri_of(&work.join("lib/a.tcl")),
        uri_of(&work.join("loose.tcl")),
    );
    let helper = item(&lib, "helper", 12, Some("x"), ((0, 5), (0, 11)));
    // From a call and from the definition's name word, in a document that
    // is open.
    let prepared = client.at("textDocument/prepareCallHierarchy", &uri_of(&main), (3, 0));
    assert_eq!(prepared, json!([helper]));
    client.open(&work.join("lib/a.tcl"), REF_LIB);
    let prepared = client.at("textDocument/prepareCallHierarchy", &lib, (0, 7));
    assert_eq!(prepared, json!([helper]));
    // A bundled command is no item.
    let prepared = client.at("textDocument/prepareCallHierarchy", &uri_of(&main), (5, 0));
    assert_eq!(prepared, Value::Null);

    let incoming = client
        .request("callHierarchy/incomingCalls", json!({"item": helper}))
        .response_result
        .unwrap();
    assert_eq!(
        incoming,
        json!([
            {
                "from": item(&loose, "loose.tcl", 1, None, ((0, 0), (0, 0))),
                "fromRanges": [lsp_range(((0, 0), (0, 6)))],
            },
            {
                "from": item(&loose, "caller", 12, None, ((1, 5), (1, 11))),
                "fromRanges": [lsp_range(((1, 17), (1, 23)))],
            },
            {
                "from": item(&uri_of(&main), "main.tcl", 1, None, ((0, 0), (0, 0))),
                "fromRanges": [lsp_range(((3, 0), (3, 6)))],
            },
        ])
    );
    let outgoing = client
        .request("callHierarchy/outgoingCalls", json!({"item": helper}))
        .response_result
        .unwrap();
    assert_eq!(
        outgoing,
        json!([{
            "to": item(&lib, "inner", 12, Some("y"), ((5, 5), (5, 10))),
            "fromRanges": [lsp_range(((3, 4), (3, 9)))],
        }])
    );
    // An item no definition is at any more answers nothing.
    let stale = item(&lib, "helper", 12, Some("x"), ((0, 6), (0, 12)));
    for method in ["callHierarchy/incomingCalls", "callHierarchy/outgoingCalls"] {
        let answer = client
            .request(method, json!({"item": stale}))
            .response_result
            .unwrap();
        assert_eq!(answer, json!([]), "{method}");
    }
    assert_eq!(client.shutdown(), Some(0));
}

#[test]
fn prepare_rename_gives_the_name_or_the_refusal_for_a_kind_it_does_not_rename() {
    let dir = references_fixture();
    let work = dir.path().join("work");
    let main = work.join("main.tcl");
    let mut client = references_client(dir.path());
    let prepare = |client: &mut Client, path: &Path, position| {
        client.try_at("textDocument/prepareRename", path, position, &json!({}))
    };
    assert_eq!(
        prepare(&mut client, &main, (3, 0)),
        Ok(json!({"range": lsp_range(((3, 0), (3, 6))), "placeholder": "helper"}))
    );
    // The name of `foo::x` is its tail, `$g` is `g` without the dollar.
    assert_eq!(
        prepare(&mut client, &main, (4, 0)),
        Ok(json!({"range": lsp_range(((4, 5), (4, 6))), "placeholder": "x"}))
    );
    assert_eq!(
        prepare(&mut client, &main, (3, 7)),
        Ok(json!({"range": lsp_range(((3, 8), (3, 9))), "placeholder": "g"}))
    );
    // A word that names nothing.
    assert_eq!(prepare(&mut client, &main, (5, 6)), Ok(Value::Null));
    // A kind plume doesn't rename.
    let refused = (
        -32803,
        "plume renames only procs, methods and variables".to_owned(),
    );
    assert_eq!(prepare(&mut client, &main, (5, 0)), Err(refused.clone()));
    let oo = work.join("oo.tcl");
    client.open(&oo, REF_OO);
    assert_eq!(prepare(&mut client, &oo, (0, 17)), Err(refused));
    assert_eq!(
        prepare(&mut client, &oo, (1, 11)),
        Ok(json!({"range": lsp_range(((1, 11), (1, 12))), "placeholder": "m"}))
    );
    assert_eq!(client.shutdown(), Some(0));
}

/// A `TextEdit` of a rename.
fn text_edit(range: Span, new_text: &str) -> Value {
    json!({"range": lsp_range(range), "newText": new_text})
}

#[test]
fn a_rename_is_one_edit_of_every_use_with_plain_changes() {
    let dir = references_fixture();
    let work = dir.path().join("work");
    let main = work.join("main.tcl");
    let mut client = references_client(dir.path());
    let answer = client.try_at(
        "textDocument/rename",
        &main,
        (3, 0),
        &json!({"newName": "assist"}),
    );
    assert_eq!(
        answer,
        Ok(json!({"changes": {
            uri_of(&work.join("lib/a.tcl")): [text_edit(((0, 5), (0, 11)), "assist")],
            uri_of(&work.join("loose.tcl")): [
                text_edit(((0, 0), (0, 6)), "assist"),
                text_edit(((1, 17), (1, 23)), "assist"),
            ],
            uri_of(&main): [text_edit(((3, 0), (3, 6)), "assist")],
        }}))
    );
    assert_eq!(client.shutdown(), Some(0));
}

#[test]
fn a_client_that_takes_document_changes_gets_versions_for_open_documents() {
    let dir = references_fixture();
    let work = dir.path().join("work");
    let main = work.join("main.tcl");
    let mut client = Client::start_with(
        tempfile::tempdir().unwrap(),
        json!({
            "processId": null,
            "rootUri": null,
            "workspaceFolders": [{"uri": uri_of(&work), "name": "work"}],
            "capabilities": {"workspace": {"workspaceEdit": {"documentChanges": true}}},
        }),
    );
    client.open(&main, REF_MAIN);
    let answer = client.try_at(
        "textDocument/rename",
        &main,
        (3, 0),
        &json!({"newName": "assist"}),
    );
    assert_eq!(
        answer,
        Ok(json!({"documentChanges": [
            {
                "textDocument": {"uri": uri_of(&work.join("lib/a.tcl")), "version": null},
                "edits": [text_edit(((0, 5), (0, 11)), "assist")],
            },
            {
                "textDocument": {"uri": uri_of(&work.join("loose.tcl")), "version": null},
                "edits": [
                    text_edit(((0, 0), (0, 6)), "assist"),
                    text_edit(((1, 17), (1, 23)), "assist"),
                ],
            },
            {
                "textDocument": {"uri": uri_of(&main), "version": 1},
                "edits": [text_edit(((3, 0), (3, 6)), "assist")],
            },
        ]}))
    );
    assert_eq!(client.shutdown(), Some(0));
}

#[test]
fn a_rename_reads_the_text_of_the_open_documents_and_of_the_files_on_disk_now() {
    let dir = references_fixture();
    let work = dir.path().join("work");
    let main = work.join("main.tcl");
    let mut client = references_client(dir.path());
    // Neither change has had its pass yet when the rename arrives.
    client.change(&main, "source lib/a.tcl\nhelper 1\nhelper 2\n");
    fs::write(work.join("loose.tcl"), "helper 2\nhelper 5\n").unwrap();
    let answer = client
        .try_at(
            "textDocument/rename",
            &main,
            (1, 0),
            &json!({"newName": "assist"}),
        )
        .unwrap();
    assert_eq!(
        answer,
        json!({"changes": {
            uri_of(&work.join("lib/a.tcl")): [text_edit(((0, 5), (0, 11)), "assist")],
            uri_of(&work.join("loose.tcl")): [
                text_edit(((0, 0), (0, 6)), "assist"),
                text_edit(((1, 0), (1, 6)), "assist"),
            ],
            uri_of(&main): [
                text_edit(((1, 0), (1, 6)), "assist"),
                text_edit(((2, 0), (2, 6)), "assist"),
            ],
        }})
    );
    assert_eq!(client.shutdown(), Some(0));
}

#[test]
fn a_rename_reads_a_file_changed_on_disk_when_no_pass_is_owed() {
    let dir = references_fixture();
    let work = dir.path().join("work");
    let main = work.join("main.tcl");
    let mut client = references_client(dir.path());
    // A pass has run for the open document; the file then changes on disk.
    let _ = client.at("textDocument/prepareRename", &uri_of(&main), (3, 0));
    fs::write(work.join("loose.tcl"), "# helper 2\nhelper 5\n").unwrap();
    let answer = client
        .try_at(
            "textDocument/rename",
            &main,
            (3, 0),
            &json!({"newName": "assist"}),
        )
        .unwrap();
    assert_eq!(
        answer,
        json!({"changes": {
            uri_of(&work.join("lib/a.tcl")): [text_edit(((0, 5), (0, 11)), "assist")],
            uri_of(&work.join("loose.tcl")): [text_edit(((1, 0), (1, 6)), "assist")],
            uri_of(&main): [text_edit(((3, 0), (3, 6)), "assist")],
        }})
    );
    assert_eq!(client.shutdown(), Some(0));
}

#[test]
fn a_rename_is_refused_with_the_reason() {
    let dir = references_fixture();
    let work = dir.path().join("work");
    let (main, lib) = (work.join("main.tcl"), work.join("lib/a.tcl"));
    let mut client = references_client(dir.path());
    client.open(&lib, REF_LIB);
    let (dyn_tcl, oo, unset) = (
        work.join("dyn.tcl"),
        work.join("oo.tcl"),
        work.join("unset.tcl"),
    );
    for (path, text) in [(&dyn_tcl, REF_DYN), (&oo, REF_OO), (&unset, REF_UNSET)] {
        client.open(path, text);
    }
    assert_eq!(
        client.rename_error(&main, (3, 0), "a b"),
        "`a b` can't be a proc name: use letters, digits, `_`, `-` and `.`"
    );
    assert_eq!(
        client.rename_error(&lib, (2, 10), "a-b"),
        "`a-b` can't be a variable name: use ASCII letters, digits and `_`"
    );
    assert_eq!(
        client.rename_error(&main, (4, 0), "y"),
        format!(
            "`foo::x` is defined outside the workspace, at {}:1",
            dir.path().join("deps/foo/foo.tcl").display()
        )
    );
    assert_eq!(
        client.rename_error(&unset, (0, 7), "z"),
        "nothing in the workspace sets `nothing_sets_it`: the tool may"
    );
    assert_eq!(
        client.rename_error(&lib, (5, 6), "z"),
        "plume can't tell whether these name `inner`: loose.tcl:3"
    );
    assert_eq!(
        client.rename_error(&dyn_tcl, (0, 8), "z"),
        "the body at dyn.tcl:1 uses variables by names plume can't see"
    );
    assert_eq!(
        client.rename_error(&main, (3, 0), "puts"),
        "`puts` is already a bundled command"
    );
    assert_eq!(
        client.rename_error(&main, (3, 0), "inner"),
        "`inner` is already used at lib/a.tcl:6"
    );
    assert_eq!(
        client.rename_error(&oo, (0, 17), "D"),
        "plume renames only procs, methods and variables"
    );
    assert_eq!(
        client.rename_error(&oo, (1, 11), "destroy"),
        "`destroy` is a method every object or class has"
    );
    assert_eq!(
        client.rename_error(&oo, (1, 11), "M"),
        "`M` can't replace the method name `m`: use letters, digits, `_`, `-` and `.`, \
         and start with a lowercase letter only if `m` does"
    );
    assert_eq!(client.shutdown(), Some(0));
}

// --- completion -----------------------------------------------------------

impl Client {
    /// The result of `textDocument/completion` at a position of the document
    /// at `path`.
    fn completion(&mut self, path: &Path, position: (u64, u64)) -> Value {
        self.at("textDocument/completion", &uri_of(path), position)
    }
}

/// The labels of a completion answer, in order, and whether it is cut;
/// `None` for `null`.
fn completed(answer: &Value) -> Option<(Vec<String>, bool)> {
    if answer.is_null() {
        return None;
    }
    let labels = answer["items"]
        .as_array()
        .unwrap_or_else(|| panic!("not a completion list: {answer}"))
        .iter()
        .map(|i| i["label"].as_str().unwrap().to_owned())
        .collect();
    Some((labels, answer["isIncomplete"].as_bool().unwrap()))
}

#[test]
fn completion_right_after_a_change_sees_the_new_text_with_no_wait_for_diagnostics() {
    let dir = setup(&[("work/plume.toml", ""), ("work/a.tcl", "")]);
    let work = dir.path().join("work");
    let a = work.join("a.tcl");
    let mut client = Client::start(Some(&work));
    client.open(&a, "proc one {} {}\non");
    let (labels, cut) = completed(&client.completion(&a, (1, 2))).unwrap();
    assert_eq!((labels, cut), (vec!["one".to_owned()], false));
    // Nothing waited for the pass of this edit: the proc is in the answer.
    client.change(&a, "proc two {} {}\nproc tw {} {}\ntw");
    let (labels, _) = completed(&client.completion(&a, (2, 2))).unwrap();
    assert_eq!(labels, ["tw", "two"]);
    // And the one that is gone is not.
    client.change(&a, "proc two {} {}\non");
    let (labels, _) = completed(&client.completion(&a, (1, 2))).unwrap();
    assert!(labels.is_empty(), "{labels:?}");
    assert_eq!(client.shutdown(), Some(0));
}

#[test]
fn completion_in_a_document_no_pass_has_seen_runs_the_pass_first() {
    let dir = setup(&[
        ("work/plume.toml", ""),
        ("work/lib.tcl", "proc lib_proc {} {}\n"),
        ("work/a.tcl", ""),
    ]);
    let work = dir.path().join("work");
    let a = work.join("a.tcl");
    let mut client = Client::start(Some(&work));
    // No wait for diagnostics before the request.
    client.open(&a, "source lib.tcl\nlib_");
    let (labels, _) = completed(&client.completion(&a, (1, 4))).unwrap();
    assert_eq!(labels, ["lib_proc"]);
    assert_eq!(client.shutdown(), Some(0));
}

#[test]
fn completion_offers_the_procs_of_an_unsourced_file_last() {
    let dir = setup(&[
        ("work/plume.toml", ""),
        ("work/lib.tcl", "proc zz_seen {} {}\n"),
        (
            "work/procs.tcl",
            "proc zz_unseen {} {}\nproc aa_unseen {} {}\n",
        ),
        ("work/a.tcl", ""),
    ]);
    let work = dir.path().join("work");
    let a = work.join("a.tcl");
    let mut client = Client::start(Some(&work));
    client.open(&a, "source lib.tcl\nzz_");
    client.diagnostics(&a);
    let answer = client.completion(&a, (1, 3));
    let items = answer["items"].as_array().unwrap();
    let labels: Vec<&str> = items.iter().map(|i| i["label"].as_str().unwrap()).collect();
    assert_eq!(labels, ["zz_seen", "zz_unseen"]);
    // `sortText` carries the rank, the label after it.
    assert_eq!(items[0]["sortText"], "0zz_seen");
    assert_eq!(items[1]["sortText"], "2zz_unseen");
    assert_eq!(client.shutdown(), Some(0));
}

#[test]
fn a_completion_item_replaces_the_typed_part_and_carries_its_kind_detail_and_doc() {
    let dir = setup(&[("work/plume.toml", ""), ("work/a.tcl", "")]);
    let work = dir.path().join("work");
    let a = work.join("a.tcl");
    let mut client = Client::start(Some(&work));
    // A doc comment, and a name typed with text after the cursor.
    client.open(&a, "# Strips it.\nproc strip {a b} {}\n  str");
    let answer = client.completion(&a, (2, 5));
    let items = answer["items"].as_array().unwrap();
    assert_eq!(items[0]["label"], "strip");
    assert_eq!(items[0]["kind"], 3);
    assert_eq!(items[0]["detail"], "proc ::strip {a b}");
    assert_eq!(items[0]["documentation"], "Strips it.");
    assert_eq!(
        items[0]["textEdit"],
        json!({"range": lsp_range(((2, 2), (2, 5))), "newText": "strip"})
    );
    assert_eq!(items[1]["label"], "string");
    assert_eq!(items[1]["detail"], "string option arg ?arg ...?");
    // The cursor inside the word: the edit still ends at the cursor.
    client.change(&a, "  string");
    let answer = client.completion(&a, (0, 5));
    assert_eq!(
        answer["items"][0]["textEdit"],
        json!({"range": lsp_range(((0, 2), (0, 5))), "newText": "string"})
    );
    assert_eq!(client.shutdown(), Some(0));
}

#[test]
fn a_completion_answer_holds_at_most_a_thousand_items() {
    let procs: Vec<String> = (0..1100)
        .map(|n| format!("proc p{n} {{}} {{}}\n"))
        .collect();
    let procs = procs.concat();
    let dir = setup(&[("work/plume.toml", ""), ("work/a.tcl", &procs)]);
    let work = dir.path().join("work");
    let a = work.join("a.tcl");
    let mut client = Client::start(Some(&work));
    client.open(&a, &format!("{procs}p"));
    let (labels, cut) = completed(&client.completion(&a, (1100, 1))).unwrap();
    assert_eq!(labels.len(), 1000);
    assert!(cut);
    assert_eq!(labels[0], "p0");
    // A narrower prefix fits.
    client.change(&a, &format!("{procs}p109"));
    let (labels, cut) = completed(&client.completion(&a, (1100, 4))).unwrap();
    assert_eq!(
        labels,
        [
            "p109", "p1090", "p1091", "p1092", "p1093", "p1094", "p1095", "p1096", "p1097",
            "p1098", "p1099"
        ]
    );
    assert!(!cut);
    assert_eq!(client.shutdown(), Some(0));
}

#[test]
fn completion_offers_the_known_globals_of_the_config_and_tcls_own() {
    let dir = setup(&[
        (
            "work/plume.toml",
            "[project]\nknown-globals = [\"design_name\"]\n",
        ),
        ("work/a.tcl", ""),
    ]);
    let work = dir.path().join("work");
    let a = work.join("a.tcl");
    let mut client = Client::start(Some(&work));
    client.open(&a, "puts $de");
    let (labels, _) = completed(&client.completion(&a, (0, 8))).unwrap();
    assert_eq!(labels, ["design_name"]);
    client.change(&a, "puts $tcl_ver");
    let (labels, _) = completed(&client.completion(&a, (0, 13))).unwrap();
    assert_eq!(labels, ["tcl_version"]);
    assert_eq!(client.shutdown(), Some(0));
}

#[test]
fn completion_where_nothing_completes_is_null() {
    let dir = setup(&[("work/plume.toml", ""), ("work/a.tcl", "")]);
    let work = dir.path().join("work");
    let a = work.join("a.tcl");
    let mut client = Client::start(Some(&work));
    client.open(&a, "# str\nputs {str}\n");
    assert_eq!(client.completion(&a, (0, 5)), Value::Null);
    assert_eq!(client.completion(&a, (1, 9)), Value::Null);
    // A document that isn't open.
    let other = work.join("other.tcl");
    assert_eq!(client.completion(&other, (0, 0)), Value::Null);
    assert_eq!(client.shutdown(), Some(0));
}

/// A change of `[project.env]` moves what a `source` names, in the document
/// that is open and in the files it sees; and go to definition follows it.
#[test]
fn an_env_edit_reaches_an_open_document() {
    let main = "source $::env(SCRIPTS_DIR)/mid.tcl\nhelper 1\n";
    let config = |dir: &str| format!("[project.env]\nSCRIPTS_DIR = \"{dir}\"\n");
    let dir = setup(&[
        ("main.tcl", main),
        ("one/mid.tcl", "source $::env(SCRIPTS_DIR)/lib.tcl\n"),
        ("one/lib.tcl", "proc helper {a} {}\n"),
        ("two/mid.tcl", "source $::env(SCRIPTS_DIR)/lib.tcl\n"),
        ("two/lib.tcl", "proc helper {a b} {}\n"),
        ("plume.toml", &config("./one")),
    ]);
    let path = dir.path().join("main.tcl");
    let home = tempfile::tempdir().unwrap();
    let mut client = Client::start(Some(dir.path()));
    client.open(&path, main);
    assert_eq!(client.diagnostics(&path), []);
    assert_eq!(
        locations(&client.definition(&path, (0, 20))),
        Some(vec![(
            uri_of(&dir.path().join("one/mid.tcl")),
            ((0, 0), (0, 0))
        )])
    );
    fs::write(dir.path().join("plume.toml"), config("./two")).unwrap();
    let edited = format!("{main}# edited\n");
    client.change(&path, &edited);
    let found = client.diagnostics(&path);
    assert_eq!(found, saved(dir.path(), home.path(), "main.tcl", &edited));
    assert_eq!(rules(&found), ["command-args"]);
    assert_eq!(client.shutdown(), Some(0));
}

/// A file that redefines a bundled command counts for a document that
/// doesn't see it, when that document sees code plume can't read: an edit of
/// it checks the document again at once, whether it does so with a `proc` or
/// with another command.
#[test]
fn a_redefined_builtin_reaches_a_document_that_does_not_see_its_file() {
    for text in [
        "proc read {args} {}\n",
        "proc other {} {}\nrename read {}\nrename other read\n",
        "proc other {} {}\ninterp alias {} read {} other\n",
    ] {
        redefined_unseen(text);
    }
}

/// [`a_redefined_builtin_reaches_a_document_that_does_not_see_its_file`] for
/// one text of the file.
fn redefined_unseen(text: &str) {
    let main = "source $::env(OTHER)/io.tcl\nread\n";
    let dir = setup(&[
        ("plume.toml", ""),
        ("main.tcl", main),
        ("io.tcl", "proc other {} {}\n"),
    ]);
    let (path, io) = (dir.path().join("main.tcl"), dir.path().join("io.tcl"));
    let mut client = Client::start(Some(dir.path()));
    client.open(&path, main);
    assert_eq!(rules(&client.diagnostics(&path)), ["command-args"]);
    client.open(&io, "proc other {} {}\n");
    client.diagnostics(&io);
    client.change(&io, text);
    client.run_owed_pass(&io);
    assert!(published_within(&mut client, &path, Duration::ZERO));
    assert_eq!(client.diagnostics(&path), []);
    assert_eq!(client.shutdown(), Some(0));
}

/// The name of a proc counts for a document that doesn't see its file: an edit
/// of the name checks the document again at once.
#[test]
fn a_renamed_proc_reaches_a_document_that_does_not_see_its_file() {
    let main = "load_desing\n";
    let lib = "proc load_designs {} {}\n";
    let dir = setup(&[("plume.toml", ""), ("main.tcl", main), ("lib.tcl", lib)]);
    let (path, other) = (dir.path().join("main.tcl"), dir.path().join("lib.tcl"));
    let mut client = Client::start(Some(dir.path()));
    client.open(&path, main);
    assert_eq!(client.diagnostics(&path), []);
    client.open(&other, lib);
    client.diagnostics(&other);
    for (text, found) in [
        ("proc load_design {} {}\n", &["misspelled-proc"][..]),
        (lib, &[]),
    ] {
        client.change(&other, text);
        client.run_owed_pass(&other);
        assert!(published_within(&mut client, &path, Duration::ZERO));
        assert_eq!(rules(&client.diagnostics(&path)), found);
    }
    assert_eq!(client.shutdown(), Some(0));
}

/// A reported `.gitignore` change is a change of config: what it ignores
/// now is out of the workspace at the next pass, with no edit.
#[test]
fn a_reported_gitignore_change_rechecks() {
    let main = "package require runs\n";
    let dir = setup(&[
        (".git/HEAD", ""),
        ("main.tcl", main),
        (
            "out/a.tcl",
            "package provide runs 1.0\nsource [file join [file dirname [info script]] gone.tcl]\n",
        ),
    ]);
    let main_path = dir.path().join("main.tcl");
    let other = dir.path().join("out/a.tcl");
    let home = tempfile::tempdir().unwrap();
    let mut client = Client::start_with(home, watching(true, &[dir.path()]));
    client.open(&main_path, main);
    assert_eq!(
        rules(&client.diagnostics(&main_path)),
        ["package-not-found"]
    );
    // A package file in a directory that is then ignored still answers.
    let index = dir.path().join("out/pkgIndex.tcl");
    fs::write(
        &index,
        "package ifneeded runs 1.0 [list source [file join $dir a.tcl]]\n",
    )
    .unwrap();
    let ignore = dir.path().join(".gitignore");
    fs::write(&ignore, "out/\n").unwrap();
    client.watched(&[(&ignore, 1), (&index, 1)]);
    client.run_owed_pass(&main_path);
    assert_eq!(client.diagnostics(&main_path), []);
    assert_eq!(cli_json(dir.path(), "main.tcl"), []);
    // The ignored file itself is checked once it is open.
    let text = fs::read_to_string(&other).unwrap();
    client.open(&other, &text);
    assert_eq!(rules(&client.diagnostics(&other)), ["source-not-found"]);
    assert_eq!(client.shutdown(), Some(0));
}

// --- signature help -------------------------------------------------------

/// `label [active]` of a `textDocument/signatureHelp` answer: the parameter
/// given by offsets or by its text; `-` for `null`.
fn signature_shown(answer: &Value) -> String {
    if answer.is_null() {
        return "-".to_owned();
    }
    let signature = &answer["signatures"][0];
    let label = signature["label"].as_str().unwrap();
    let Some(parameter) = signature["parameters"].get(0) else {
        assert!(answer.get("activeParameter").is_none(), "{answer}");
        return label.to_owned();
    };
    assert_eq!(answer["activeParameter"], 0, "{answer}");
    let parameter = &parameter["label"];
    if let Some(text) = parameter.as_str() {
        return format!("{label} [{text}]");
    }
    let units: Vec<u16> = label.encode_utf16().collect();
    let at = |i: usize| usize::try_from(parameter[i].as_u64().unwrap()).unwrap();
    let text = String::from_utf16(&units[at(0)..at(1)]).unwrap();
    format!("{label} [{text}]")
}

impl Client {
    fn signature(&mut self, path: &Path, position: (u64, u64)) -> String {
        let answer = self.at("textDocument/signatureHelp", &uri_of(path), position);
        signature_shown(&answer)
    }
}

#[test]
fn signature_help_shows_the_call_around_the_cursor_from_the_current_text() {
    let dir = setup(&[
        ("work/plume.toml", ""),
        ("work/lib.tcl", "proc add {a b} {}\n"),
        ("work/a.tcl", ""),
    ]);
    let work = dir.path().join("work");
    let a = work.join("a.tcl");
    let mut client = Client::start_with_capabilities(
        &work,
        &json!({"textDocument": {"signatureHelp": {"signatureInformation":
            {"parameterInformation": {"labelOffsetSupport": true}}}}}),
    );
    // No wait for diagnostics: a document no pass has seen runs one first.
    client.open(&a, "source lib.tcl\nadd 1 ");
    assert_eq!(client.signature(&a, (1, 6)), "add a b [b]");
    // And an edit's pass isn't waited for.
    let text = "proc m {é z} {}\nm 1 \nstring range $s \nset x [lindex $l \nif 1 {\n    \n}\n";
    client.change(&a, text);
    assert_eq!(client.signature(&a, (1, 4)), "m é z [z]");
    assert_eq!(
        client.signature(&a, (2, 16)),
        "string range string first last [first]"
    );
    assert_eq!(
        client.signature(&a, (3, 17)),
        "lindex list ?index ...? [index]"
    );
    assert_eq!(client.signature(&a, (5, 4)), "-");
    assert_eq!(client.shutdown(), Some(0));
}

#[test]
fn signature_help_covers_methods_and_names_a_parameter_by_its_text() {
    let dir = setup(&[("work/plume.toml", ""), ("work/a.tcl", "")]);
    let work = dir.path().join("work");
    let a = work.join("a.tcl");
    let mut client = Client::start(Some(&work));
    let text = "oo::class create C {\n    constructor {x} {puts $x}\n    method m {y} {}\n}\nC create o \no m \n";
    client.open(&a, text);
    assert_eq!(client.signature(&a, (4, 11)), "C create o x [x]");
    assert_eq!(client.signature(&a, (5, 4)), "o m y [y]");
    assert_eq!(client.signature(&a, (0, 0)), "-");
    assert_eq!(client.shutdown(), Some(0));
}

// --- semantic tokens ------------------------------------------------------

/// A `semanticTokens` answer as `line:column+length type modifiers`, the
/// positions made absolute.
fn decoded(answer: &Value) -> Vec<String> {
    let (mut line, mut start) = (0, 0);
    let data: Vec<u64> = answer["data"]
        .as_array()
        .unwrap_or_else(|| panic!("no tokens: {answer}"))
        .iter()
        .map(|n| n.as_u64().unwrap())
        .collect();
    data.chunks(5)
        .map(|t| {
            line += t[0];
            start = if t[0] == 0 { start + t[1] } else { t[1] };
            format!("{line}:{start}+{} {} {}", t[2], t[3], t[4])
        })
        .collect()
}

impl Client {
    fn tokens(&mut self, path: &Path) -> Vec<String> {
        let params = json!({"textDocument": {"uri": uri_of(path)}});
        let response = self.request("textDocument/semanticTokens/full", params);
        decoded(&response.response_result.expect("tokens"))
    }
}

#[test]
fn semantic_tokens_count_utf16_units_after_a_bom_and_a_range_is_part_of_the_whole() {
    let dir = setup(&[("work/plume.toml", ""), ("work/a.tcl", "")]);
    let work = dir.path().join("work");
    let a = work.join("a.tcl");
    let mut client = Client::start(Some(&work));
    client.open(&a, "\u{feff}puts \"\u{1f600}$x\" ;# é\nset y 1\n");
    let all = client.tokens(&a);
    // The BOM is a unit of the first line, the face two.
    assert_eq!(
        all,
        [
            "0:1+4 5 4",
            "0:10+1 3 0",
            "0:14+3 8 0",
            "1:0+3 5 4",
            "1:4+1 3 2",
        ]
    );
    let range = json!({
        "textDocument": {"uri": uri_of(&a)},
        "range": {"start": {"line": 1, "character": 0}, "end": {"line": 2, "character": 0}},
    });
    let response = client.request("textDocument/semanticTokens/range", range);
    let part = decoded(&response.response_result.expect("tokens"));
    assert_eq!(part, all[3..]);
    // An edit's pass isn't waited for.
    client.change(&a, "proc p {} {}\np\n");
    assert_eq!(client.tokens(&a)[2], "1:0+1 5 0");
    assert_eq!(client.shutdown(), Some(0));
}

#[test]
fn a_client_that_can_refresh_tokens_is_told_after_a_pass_that_changed_another_file() {
    let dir = setup(&[
        ("work/plume.toml", ""),
        ("work/lib.tcl", ""),
        ("work/a.tcl", "source lib.tcl\nlater\n"),
    ]);
    let work = dir.path().join("work");
    let (a, lib) = (work.join("a.tcl"), work.join("lib.tcl"));
    let refresh = "workspace/semanticTokens/refresh";
    let mut client = Client::start_with_capabilities(
        &work,
        &json!({"workspace": {"semanticTokens": {"refreshSupport": true}}}),
    );
    client.open(&a, "source lib.tcl\nlater\n");
    // Answered before any pass, without the file it sources.
    assert_eq!(client.tokens(&a), ["0:0+6 5 4"]);
    client.server_request(refresh);
    client.open(&lib, "");
    client.change(&lib, "proc later {} {}\n");
    client.server_request(refresh);
    assert_eq!(client.tokens(&a), ["0:0+6 5 4", "1:0+5 5 0"]);
    assert_eq!(client.shutdown(), Some(0));

    let mut client = Client::start(Some(&work));
    client.open(&a, "source lib.tcl\nlater\n");
    client.diagnostics(&a);
    client.tokens(&a);
    assert!(
        !client.backlog.iter().any(
            |message| matches!(message, Message::Request(request) if request.method == refresh)
        )
    );
    assert_eq!(client.shutdown(), Some(0));
}

#[test]
fn workspace_symbols_answer_with_no_document_open_and_follow_the_disk() {
    let dir = setup(&[
        ("work/plume.toml", ""),
        ("work/lib.tcl", "proc on_disk {} {}\n"),
        ("work/a.tcl", ""),
        ("empty/notes.txt", ""),
    ]);
    let work = dir.path().join("work");
    let names = |client: &mut Client| -> Vec<String> {
        client
            .workspace_symbols("")
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["name"].as_str().unwrap().to_owned())
            .collect()
    };
    let mut client = Client::start(Some(&work));
    assert_eq!(names(&mut client), ["on_disk"]);
    // Opening a document keeps the folder, and closing the last one too.
    let a = work.join("a.tcl");
    client.open(&a, "proc typed {} {}\n");
    assert_eq!(names(&mut client), ["typed", "on_disk"]);
    client.close(&a);
    assert_eq!(names(&mut client), ["on_disk"]);
    // A new file the client reports.
    let new = work.join("new.tcl");
    fs::write(&new, "proc added {} {}\n").unwrap();
    client.watched(&[(&new, 1)]);
    assert_eq!(names(&mut client), ["on_disk", "added"]);
    assert_eq!(client.shutdown(), Some(0));

    let mut client = Client::start(Some(&dir.path().join("empty")));
    assert_eq!(names(&mut client), Vec::<String>::new());
    assert_eq!(client.shutdown(), Some(0));
    let mut client = Client::start(None);
    assert_eq!(names(&mut client), Vec::<String>::new());
    assert_eq!(client.shutdown(), Some(0));
}

#[test]
fn semantic_tokens_and_signature_help_do_not_wait_for_the_owed_check() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.tcl");
    let mut client = Client::start(Some(dir.path()));
    client.open(&path, "proc f {a} {}\n");
    client.diagnostics(&path);
    for (method, position) in [
        ("textDocument/semanticTokens/full", None),
        (
            "textDocument/signatureHelp",
            Some(json!({"line": 1, "character": 2})),
        ),
    ] {
        client.change(&path, "proc f {a} {}\nf \n");
        let mut params = json!({"textDocument": {"uri": uri_of(&path)}});
        if let Some(position) = position {
            params["position"] = position;
        }
        let response = client.request(method, params);
        response.response_result.expect("an answer");
        // The check the change owes runs after the answer.
        let checked = |message: &Message| {
            matches!(message, Message::Notification(n)
                if n.method == "textDocument/publishDiagnostics")
        };
        assert!(!client.backlog.iter().any(checked), "{method} waited");
        client.diagnostics(&path);
    }
    assert_eq!(client.shutdown(), Some(0));
}

/// What `plume check --fix` makes of `text` as `a.tcl` of `dir`.
fn cli_fixed(dir: &Path, text: &str) -> String {
    let home = tempfile::tempdir().unwrap();
    let mut child = plume(dir, home.path())
        .args(["check", "--fix", "--stdin-filename", "a.tcl", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(text.as_bytes())
        .unwrap();
    String::from_utf8(child.wait_with_output().unwrap().stdout).unwrap()
}

#[test]
fn fix_all_gives_what_check_fix_writes() {
    let texts = [
        FIXABLE,
        "\u{feff}set x 1  \r\nputs $x \ry \n",
        "set a 1\r\nif {[expr {$a +\n1}] > 2} {puts y}\n",
        "set s 😀 \nstring le abc",
    ];
    for text in texts {
        let dir = setup(&[("a.tcl", text), ABBREVIATED]);
        let a = dir.path().join("a.tcl");
        let expected = cli_fixed(dir.path(), text);
        assert_ne!(expected, text);
        let mut client = Client::start(Some(dir.path()));
        client.open(&a, text);
        for only in ["source", "source.fixAll", "source.fixAll.plume"] {
            let actions = client.actions_of(&a, &json!([only]));
            assert_eq!(actions.len(), 1, "{only}: {actions:#?}");
            assert_eq!(actions[0]["kind"], "source.fixAll.plume");
            assert_eq!(apply(text, &actions[0]["edit"]), expected, "{text:?}");
        }
        assert_eq!(client.shutdown(), Some(0));
    }
}

#[test]
fn fix_all_is_offered_only_when_asked_for_and_something_is_safe_to_fix() {
    let text = "set x [expr {[expr {1 + 2}] * 3}]\nset y [expr $x + 1]\nputs $y\n";
    let dir = setup(&[("a.tcl", text)]);
    let a = dir.path().join("a.tcl");
    let mut client = Client::start(Some(dir.path()));
    client.open(&a, text);
    let kinds = |actions: Vec<Value>| -> Vec<String> {
        actions
            .iter()
            .map(|action| action["kind"].as_str().unwrap().to_owned())
            .collect()
    };
    // The quick fixes, then the one for the whole document.
    let both = kinds(client.actions_of(&a, &json!(["source", "quickfix"])));
    let (all, quick) = both.split_last().unwrap();
    assert_eq!(all, "source.fixAll.plume");
    assert_eq!(quick, ["quickfix"; 4]);
    let quick = kinds(client.actions(&a, ((0, 0), (0, 20))));
    assert_eq!(quick, ["quickfix", "quickfix"]);
    for only in [
        json!(["quickfix"]),
        json!(["source.organizeImports"]),
        json!(["sourc"]),
    ] {
        let got = kinds(client.actions_of(&a, &only));
        assert!(!got.contains(&"source.fixAll.plume".to_owned()), "{only}");
    }
    // Only the unsafe fix is left.
    client.change(&a, "set x 1\nset y [expr $x + 1]\nputs $y\n");
    assert_eq!(
        client.actions_of(&a, &json!(["source.fixAll"])),
        [] as [Value; 0]
    );
    assert_eq!(client.shutdown(), Some(0));
}

#[test]
fn fix_all_is_an_edit_of_the_version_it_was_computed_for() {
    let dir = setup(&[("a.tcl", REDUNDANT)]);
    let a = dir.path().join("a.tcl");
    let capabilities = json!({"workspace": {"workspaceEdit": {"documentChanges": true}}});
    let mut client = Client::start_with_capabilities(dir.path(), &capabilities);
    client.open(&a, REDUNDANT);
    client.change(&a, "set y [expr {[expr {1 + 2}] * 3}]\n");
    let actions = client.actions_of(&a, &json!(["source.fixAll"]));
    let edit = &actions[0]["edit"];
    assert_eq!(edit["documentChanges"][0]["textDocument"]["version"], 2);
    assert_eq!(
        apply("set y [expr {[expr {1 + 2}] * 3}]\n", edit),
        "set y [expr {(1 + 2) * 3}]\n"
    );
    assert_eq!(client.shutdown(), Some(0));
}

/// The cache files in `cache`, each with its text and what tells the file from
/// one written anew.
fn caches(cache: &Path) -> Vec<(std::path::PathBuf, String, std::time::SystemTime)> {
    let Ok(entries) = fs::read_dir(cache.join("plume")) else {
        return Vec::new();
    };
    entries
        .map(|entry| entry.unwrap().path())
        .map(|path| {
            let text = fs::read_to_string(&path).unwrap();
            let written = fs::metadata(&path).unwrap().modified().unwrap();
            (path, text, written)
        })
        .collect()
}

#[test]
fn a_project_that_asks_for_it_has_a_cache_on_disk() {
    let main = "source lib.tcl\nf 1\n";
    let w = setup(&[
        ("plume.toml", ""),
        ("main.tcl", main),
        ("lib.tcl", "proc f {a b} {}\n"),
        ("far.tcl", "proc far {} {}\n"),
    ]);
    let homes = tempfile::tempdir().unwrap();
    let cache = homes.path().join("cache");
    let path = w.path().join("main.tcl");
    // What a server that starts with this text open finds in it.
    let found_in = |text: &str| {
        let mut client = Client::spawn_as(tempfile::tempdir().unwrap(), |command| {
            command.env("XDG_CACHE_HOME", &cache);
        })
        .initialize(json!({
            "capabilities": {},
            "workspaceFolders": [{"uri": uri_of(w.path()), "name": "w"}],
        }));
        client.open(&path, text);
        let found = client.diagnostics(&path);
        client.shutdown();
        found
    };
    let expected = found_in(main);
    assert_eq!(expected.len(), 1, "{expected:?}");
    assert_eq!(caches(&cache), []);

    fs::write(w.path().join("plume.toml"), "cache = true\n").unwrap();
    assert_eq!(found_in(main), expected);
    let cold = caches(&cache);
    let [(_, text, _)] = cold.as_slice() else {
        panic!("not one cache: {cold:?}");
    };
    assert!(text.contains("/lib.tcl") && text.contains("/far.tcl"));
    // A second server finds every summary there: it writes none.
    assert_eq!(found_in(main), expected);
    assert_eq!(caches(&cache), cold);

    // So does a check, which adds the file that was open.
    let check = || {
        let output = plume(w.path(), homes.path())
            .args(["check", "--format", "concise", "."])
            .output()
            .unwrap();
        String::from_utf8(output.stdout).unwrap()
    };
    let printed = check();
    let whole = caches(&cache);
    assert!(whole[0].1.contains("/main.tcl"));
    // A text that isn't saved counts, and is nowhere in the cache.
    assert_eq!(found_in("source lib.tcl\nproc unsaved {} {}\nf 1 2\n"), []);
    assert_eq!(caches(&cache), whole);
    assert_eq!(check(), printed);
    assert_eq!(caches(&cache), whole);
}

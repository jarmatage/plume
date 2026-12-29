//! Shared helpers for the plume-analysis integration tests: build the file
//! model of a source text with the bundled registry and render it in the
//! notations of the plan's "Analysis vocabulary".
//!
//! Each test binary compiles this module separately and uses only some of
//! the helpers, so unused ones must not trip `dead_code` under `-D warnings`.
#![allow(dead_code)]

use std::collections::BTreeMap;
use std::fmt::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};

use plume_analysis::testing::{Anchor, MemoryHost, SourceTarget, summarize};
use plume_analysis::{
    Constructor, FileModel, FileSummary, NameRef, Navigation, Param, ScopeKind, Site, Stop,
    SummaryCache, Target, VarEvent, VarEventKind, VarShape, Workspace, WorkspaceOptions, analyze,
    parse_source,
};
use plume_signatures::Registry;
use plume_syntax::{TextRange, TextSize};
use proptest::prelude::*;

pub static REGISTRY: LazyLock<Registry> = LazyLock::new(Registry::bundled);

/// The proptest strategy for arbitrary Tcl-ish source text (from
/// `crates/plume-syntax/tests/common/mod.rs`).
pub const TCL_SOURCE: &str =
    r#"(?:[ a-z0-9A-FUxé😀$\\\[\]{}"\;#\n\r\t\x0b\x0c()*:]|\{\*\}|\$\{){0,300}"#;

/// The file model of `src`, parsed and analyzed with the bundled registry.
pub fn model(src: &str) -> FileModel {
    let parsed = parse_source(src, &REGISTRY);
    analyze(&parsed, &REGISTRY)
}

/// The summary of `src` as the file at `path`.
pub fn summary(path: &str, src: &str) -> FileSummary {
    let parsed = parse_source(src, &REGISTRY);
    let m = analyze(&parsed, &REGISTRY);
    summarize(Path::new(path), &parsed, &m, &REGISTRY, &BTreeMap::new())
}

/// The flow script of the workspace [`W`].
pub const RUN: &str = "source [file join [file dirname [info script]] .. lib a.tcl]
source scripts/setup.tcl
package require foo
source $x
source [file join [file dirname [info script]] gone.tcl]
package require nosuch
package require foo 2.0
";

pub const FOO_INDEX: &str = "package ifneeded foo 1.0 [list source [file join $dir foo.tcl]]\n";

/// A workspace of a flow and the packages it loads.
pub const W: &[(&str, &str)] = &[
    ("/w/flow/run.tcl", RUN),
    ("/w/lib/a.tcl", "proc a {} {}\n"),
    ("/w/scripts/setup.tcl", "set s 1\n"),
    ("/w/foo/pkgIndex.tcl", FOO_INDEX),
    (
        "/w/foo/foo.tcl",
        "source [file join [file dirname [info script]] impl.tcl]\n",
    ),
    ("/w/foo/impl.tcl", "proc foo::x {} {}\n"),
    (
        "/w/orphan.tcl",
        "proc helper {} {source [file join [file dirname [info script]] none.tcl]}\n",
    ),
];

/// The workspace of `files` (`(path, text)`) with root `/w`: the files
/// under `/w/` are the workspace files, the others (under `/ext`, …) are
/// only reachable through `package_paths`, `auto_path` or a `source`.
pub fn ws(files: &[(&str, &str)], package_paths: &[&str]) -> Workspace {
    ws_in(&mut MemoryHost::new(files), files, package_paths)
}

/// [`ws`] over `host`, which must hold `files`, so a test can inspect what
/// the build read.
pub fn ws_in(host: &mut MemoryHost, files: &[(&str, &str)], package_paths: &[&str]) -> Workspace {
    let workspace_files: Vec<PathBuf> = files
        .iter()
        .filter(|(path, _)| path.starts_with("/w/"))
        .map(|(path, _)| PathBuf::from(path))
        .collect();
    let options = WorkspaceOptions {
        roots: vec![PathBuf::from("/w")],
        package_paths: package_paths.iter().map(PathBuf::from).collect(),
        checked: None,
        jobs: None,
        ignored: Vec::new(),
        unlisted: false,
    };
    Workspace::build(host, &workspace_files, &options)
}

/// A source target as `summary_lines` writes it: the path, `rel PATH` or
/// `dynamic`, then (with `anchors`) ` info` or ` dir` for those anchors.
fn target(t: &SourceTarget, anchors: bool) -> String {
    match t {
        SourceTarget::Path { path, anchor } if anchors => match anchor {
            Anchor::Absolute => path.clone(),
            Anchor::InfoScript => format!("{path} info"),
            Anchor::Dir => format!("{path} dir"),
        },
        SourceTarget::Path { path, .. } => path.clone(),
        SourceTarget::Relative(p) => format!("rel {p}"),
        SourceTarget::Dynamic => "dynamic".to_owned(),
    }
}

/// ` {text}` when the flag is `on`.
fn flag(on: bool, text: &str) -> String {
    if on {
        format!(" {text}")
    } else {
        String::new()
    }
}

/// The 1-based line of `at` in `src`.
fn line_of(src: &str, at: TextSize) -> usize {
    src[..usize::from(at)].matches('\n').count() + 1
}

/// One line per fact of the summary of `src` as the file at `path`, in
/// this order: `proc {qualified}({params}){ cond}{ doc="…"}`,
/// `provide {name}{ version}`, `require {name|$}{ reqs}{ exact}{ probe}{ load}`,
/// `source {target}{ info|dir}{ load}{ proc}{ probe}{ cond}`,
/// `ifneeded {name} {version} {targets…}{ opaque}{ optional}` (targets
/// without anchors),
/// `export {ns} {pattern}`, `import {ns} {pattern}`, `path {ns} {paths…}`,
/// `dynamic-{path,export,import} {ns}` (`?` for an unknown namespace),
/// `literal-import {line} {patterns…}`,
/// `auto_path {p}`, `auto_path dynamic`, `globals {names…}{ dynamic}{ env=a,b}`
/// (when any part is there), `created {names…}`, `stop {line} {kind}` and
/// `unknown-handler`.
pub fn summary_lines(path: &str, src: &str) -> Vec<String> {
    let s = summary(path, src);
    let mut out = Vec::new();
    proc_lines(&s, &mut out);
    load_lines(&s, &mut out);
    namespace_lines(&s, src, &mut out);
    other_lines(&s, src, &mut out);
    out
}

/// The `proc` lines.
fn proc_lines(s: &FileSummary, out: &mut Vec<String>) {
    for p in &s.procs {
        let doc = p
            .doc
            .as_ref()
            .map(|d| format!(" doc={d:?}"))
            .unwrap_or_default();
        out.push(format!(
            "proc {}({}){}{doc}",
            p.qualified,
            params(p.params.as_deref()),
            flag(p.conditional, "cond")
        ));
    }
}

/// The `provide`, `require`, `source` and `ifneeded` lines.
fn load_lines(s: &FileSummary, out: &mut Vec<String>) {
    for p in &s.provides {
        let version = p
            .version
            .as_ref()
            .map(|v| format!(" {v}"))
            .unwrap_or_default();
        out.push(format!("provide {}{version}", p.name));
    }
    for r in &s.requires {
        let mut line = format!("require {}", r.name.as_deref().unwrap_or("$"));
        for req in &r.requirements {
            line.push(' ');
            line.push_str(req);
        }
        line.push_str(&flag(r.exact, "exact"));
        line.push_str(&flag(r.probe, "probe"));
        line.push_str(&flag(r.load_time, "load"));
        out.push(line);
    }
    for e in &s.sources {
        out.push(format!(
            "source {}{}{}{}{}",
            target(&e.target, true),
            flag(e.place.load_time, "load"),
            flag(e.place.in_proc, "proc"),
            flag(e.probe, "probe"),
            flag(e.conditional, "cond")
        ));
    }
    for i in &s.ifneeded {
        let mut line = format!("ifneeded {} {}", i.name, i.version);
        for t in &i.sources {
            line.push(' ');
            line.push_str(&target(t, false));
        }
        line.push_str(&flag(i.opaque, "opaque"));
        line.push_str(&flag(i.optional, "optional"));
        out.push(line);
    }
}

/// The lines about namespaces and `auto_path`.
fn namespace_lines(s: &FileSummary, src: &str, out: &mut Vec<String>) {
    for (ns, pattern) in &s.exports {
        out.push(format!("export {ns} {pattern}"));
    }
    for (ns, pattern) in &s.imports {
        out.push(format!("import {ns} {pattern}"));
    }
    for (ns, paths) in &s.paths {
        out.push(format!("path {ns} {}", paths.join(" ")));
    }
    for (kind, set) in [
        ("path", &s.dynamic_paths),
        ("export", &s.dynamic_exports),
        ("import", &s.dynamic_imports),
    ] {
        for ns in set {
            let ns = if ns.is_empty() { "?" } else { ns };
            out.push(format!("dynamic-{kind} {ns}"));
        }
    }
    for (range, patterns) in &s.literal_imports {
        let mut line = format!("literal-import {}", line_of(src, range.start()));
        for p in patterns {
            line.push(' ');
            line.push_str(p);
        }
        out.push(line);
    }
    for p in &s.auto_path {
        out.push(format!("auto_path {p}"));
    }
    if s.dynamic_auto_path {
        out.push("auto_path dynamic".to_owned());
    }
}

/// The `globals`, `unresolved-variables`, `created`, `stop` and
/// `unknown-handler` lines.
fn other_lines(s: &FileSummary, src: &str, out: &mut Vec<String>) {
    let g = &s.globals;
    if !g.defined.is_empty() || g.dynamic || !g.env_reads.is_empty() {
        let mut line = "globals".to_owned();
        for name in &g.defined {
            line.push(' ');
            line.push_str(name);
        }
        line.push_str(&flag(g.dynamic, "dynamic"));
        if !g.env_reads.is_empty() {
            let names: Vec<&str> = g.env_reads.iter().map(String::as_str).collect();
            write!(line, " env={}", names.join(",")).unwrap();
        }
        out.push(line);
    }
    for u in &s.unresolved_variables {
        out.push(format!(
            "unresolved-variables {} {}",
            u.relative.as_deref().unwrap_or("*"),
            u.key.as_deref().unwrap_or("-")
        ));
    }
    if !s.created.is_empty() {
        let names: Vec<&str> = s.created.iter().map(String::as_str).collect();
        out.push(format!("created {}", names.join(" ")));
    }
    for stop in &s.stops {
        let kind = match stop.stop {
            Stop::Source => "source",
            Stop::Load => "load",
            Stop::Require(_) => "require",
            Stop::Import => "import",
            Stop::Alias => "alias",
            Stop::AutoLoad => "auto_load",
        };
        out.push(format!("stop {} {kind}", line_of(src, stop.range.start())));
    }
    if s.indirection.unknown_handler {
        out.push("unknown-handler".to_owned());
    }
}

/// The [`summary_lines`] whose first word is one of `kinds`.
pub fn lines(path: &str, src: &str, kinds: &[&str]) -> Vec<String> {
    summary_lines(path, src)
        .into_iter()
        .filter(|l| kinds.contains(&l.split(' ').next().unwrap_or("")))
        .collect()
}

/// One line per command: `"{name} {target} s{scope} {namespace}"`, plus
/// `" cond"` when the command is conditional.
pub fn commands(src: &str) -> Vec<String> {
    let m = model(src);
    m.commands
        .iter()
        .map(|c| {
            let name = c.name.as_deref().unwrap_or("$");
            let target = match &c.target {
                Target::Signature => "sig".to_owned(),
                Target::Proc(id) => {
                    format!("proc {}", m.procs[*id].qualified.as_deref().unwrap_or("?"))
                }
                Target::Unknown => "unknown".to_owned(),
                Target::Dynamic => "dynamic".to_owned(),
            };
            let cond = if c.conditional { " cond" } else { "" };
            format!("{name} {target} s{} {}{cond}", c.scope, c.namespace)
        })
        .collect()
}

fn params(p: Option<&[Param]>) -> String {
    match p {
        None => "?".to_owned(),
        Some(ps) => ps
            .iter()
            .map(|p| p.name.as_str())
            .collect::<Vec<_>>()
            .join(","),
    }
}

/// One line per class: the name, then the non-empty parts `created`,
/// `vars=a,b`, `super=B,C`, `mixin=M`, `ctor(a,b)` (`ctor(?)` for unknown
/// params, `ctor-deleted` for one with an empty body), each method as
/// `name(params)` plus `+` when its name starts with a lowercase letter
/// (else `-`; a forward's params are `?`), `export=X`, `unexport=Y`,
/// `dyn-methods`, `dyn-supers` and `dyn-vars`, separated by spaces.
pub fn classes(src: &str) -> Vec<String> {
    model(src)
        .classes
        .iter()
        .map(|c| {
            let mut parts = vec![c.name.clone()];
            if c.created {
                parts.push("created".to_owned());
            }
            if !c.variables.is_empty() {
                parts.push(format!("vars={}", c.variables.join(",")));
            }
            let refs = |refs: &[NameRef]| {
                refs.iter()
                    .map(|r| r.name.as_str())
                    .collect::<Vec<_>>()
                    .join(",")
            };
            if !c.superclasses.is_empty() {
                parts.push(format!("super={}", refs(&c.superclasses)));
            }
            if !c.mixins.is_empty() {
                parts.push(format!("mixin={}", refs(&c.mixins)));
            }
            match &c.constructor {
                Constructor::Absent => {}
                Constructor::Empty => parts.push("ctor-deleted".to_owned()),
                Constructor::Unreadable => parts.push("ctor(?)".to_owned()),
                Constructor::Params(p) => parts.push(format!("ctor({})", params(Some(p)))),
            }
            for m in &c.methods {
                let exported = m.name.chars().next().is_some_and(char::is_lowercase);
                parts.push(format!(
                    "{}({}){}",
                    m.name,
                    params(m.params.as_deref()),
                    if exported { '+' } else { '-' }
                ));
            }
            if !c.exports.is_empty() {
                parts.push(format!("export={}", c.exports.join(",")));
            }
            if !c.unexports.is_empty() {
                parts.push(format!("unexport={}", c.unexports.join(",")));
            }
            for (flag, text) in [
                (c.dynamic.methods, "dyn-methods"),
                (c.dynamic.supers, "dyn-supers"),
                (c.dynamic.variables, "dyn-vars"),
            ] {
                if flag {
                    parts.push(text.to_owned());
                }
            }
            parts.join(" ")
        })
        .collect()
}

/// `"{line} {name} {namespace}"` for each command whose
/// [`FileModel::receiver_class`] is known: the command's line (from 1) and
/// the class.
pub fn receivers(src: &str) -> Vec<String> {
    let m = model(src);
    (0..m.commands.len())
        .filter_map(|id| {
            let class = m.receiver_class(id)?;
            let start = usize::from(m.commands[id].node.text_range().start());
            let line = src[..start].matches('\n').count() + 1;
            Some(format!("{line} {} {}", class.name, class.namespace))
        })
        .collect()
}

/// One line per scope: `"{id} {kind}"`, then ` dw`, ` dr` and
/// ` guarded={n}` for the flags that are set.
pub fn scopes(src: &str) -> Vec<String> {
    let m = model(src);
    m.scopes
        .iter()
        .enumerate()
        .map(|(id, s)| {
            let kind = match &s.kind {
                ScopeKind::Global => "global".to_owned(),
                ScopeKind::Namespace(ns) => format!("namespace {ns}"),
                ScopeKind::Proc(p) => format!(
                    "proc {}({})",
                    m.procs[*p].qualified.as_deref().unwrap_or("?"),
                    params(s.params.as_deref())
                ),
                ScopeKind::Method { class, .. } => format!(
                    "method {}({})",
                    class.as_deref().unwrap_or("?"),
                    params(s.params.as_deref())
                ),
                ScopeKind::Lambda => format!("lambda({})", params(s.params.as_deref())),
                ScopeKind::Opaque => "opaque".to_owned(),
            };
            let mut line = format!("{id} {kind}");
            if s.dynamic_writes.is_some() {
                line.push_str(" dw");
            }
            if s.dynamic_reads.is_some() {
                line.push_str(" dr");
            }
            if s.class_dependent {
                line.push_str(" cd");
            }
            if !s.guarded.is_empty() {
                write!(line, " guarded={}", s.guarded.len()).unwrap();
            }
            line
        })
        .collect()
}

/// One line per variable event: `"{scope} {kind} {name}{shape}"`.
pub fn events(src: &str) -> Vec<String> {
    described(&model(src).events)
}

/// Events as [`events`] gives them.
pub fn described(events: &[VarEvent]) -> Vec<String> {
    events
        .iter()
        .map(|e| {
            let kind = match e.kind {
                VarEventKind::Read => "read",
                VarEventKind::Write { assignment: true } => "assign",
                VarEventKind::Write { assignment: false } => "write",
                VarEventKind::Link => "link",
                VarEventKind::Param => "param",
                VarEventKind::PossibleWrite => "maybe",
                VarEventKind::Mention => "mention",
                VarEventKind::Unset => "unset",
                VarEventKind::Exists => "exists",
            };
            let definite = if !e.definite && matches!(e.kind, VarEventKind::Write { .. }) {
                "?"
            } else {
                ""
            };
            let shape = match e.shape {
                VarShape::Scalar | VarShape::Neutral => "",
                VarShape::Element => "()",
                VarShape::Array => "(*)",
            };
            format!("{} {kind}{definite} {}{shape}", e.scope, e.name)
        })
        .collect()
}

/// The words and punctuation [`token_soup`] draws from: the commands,
/// options and shapes the analysis reads specially, so that random input
/// reaches it (a char-class regex almost never spells `proc` or
/// `switch -matchvar`).
pub const SOUP_TOKENS: &[&str] = &[
    "proc",
    "p",
    "q",
    "args",
    "{a b}",
    "{{a 1} b}",
    "{}",
    "return",
    "set",
    "unset",
    "incr",
    "append",
    "lappend",
    "lset",
    "array",
    "dict",
    "with",
    "update",
    "for",
    "map",
    "filter",
    "regexp",
    "regsub",
    "scan",
    "binary",
    "-->",
    "->",
    "m",
    "s1",
    "-nocase",
    "-all",
    "-inline",
    "-indices",
    "-start",
    "switch",
    "-matchvar",
    "-indexvar",
    "-regexp",
    "-glob",
    "-exact",
    "--",
    "default",
    "-",
    "try",
    "on",
    "trap",
    "error",
    "ok",
    "finally",
    "catch",
    "throw",
    "if",
    "elseif",
    "else",
    "then",
    "while",
    "foreach",
    "lmap",
    "break",
    "continue",
    "expr",
    "info",
    "exists",
    "upvar",
    "uplevel",
    "global",
    "variable",
    "#0",
    "1",
    "0",
    "2",
    "namespace",
    "eval",
    "ns",
    "::ns::p",
    "::",
    "upvar",
    "import",
    "oo::class",
    "oo::define",
    "oo::objdefine",
    "create",
    "C",
    "method",
    "constructor",
    "destructor",
    "my",
    "next",
    "self",
    "superclass",
    "mixin",
    "export",
    "forward",
    "deletemethod",
    "new",
    "-append",
    "oo::object",
    "apply",
    "list",
    "lindex",
    "llength",
    "lsort",
    "string",
    "length",
    "equal",
    "eq",
    "==",
    "&&",
    "||",
    "!",
    "?",
    ":",
    "+",
    "source",
    "package",
    "require",
    "rename",
    "interp",
    "alias",
    "after",
    "idle",
    "redirect",
    "-variable",
    "rpt",
    "foreach_in_collection",
    "c",
    "x",
    "y",
    "_y",
    "a(i)",
    "$x",
    "$y",
    "$a(i)",
    "${x}",
    "$args",
    "$",
    "{*}",
    "{",
    "}",
    "[",
    "]",
    "\"",
    "\\",
    "(",
    ")",
    ";",
    "#",
    "# noqa",
    "\\\n",
];

/// Separators between soup tokens.
const SOUP_SEPARATORS: &[&str] = &[" ", " ", " ", "", "\n", ";", "\t"];

/// Random sequences of [`SOUP_TOKENS`].
pub fn token_soup() -> impl Strategy<Value = String> {
    prop::collection::vec(
        (
            prop::sample::select(SOUP_TOKENS),
            prop::sample::select(SOUP_SEPARATORS),
        ),
        0..80,
    )
    .prop_map(|parts| {
        let mut soup = String::new();
        for (token, separator) in parts {
            soup.push_str(token);
            soup.push_str(separator);
        }
        soup
    })
}

/// Where a row's cursor is.
pub const CURSOR: char = '§';

/// A row's file at its cursor, and the workspace it is in.
pub struct Fixture {
    /// The path of the file with the cursor; `None` for a file of no
    /// workspace.
    pub path: Option<String>,
    /// The text of that file, without the cursor.
    pub text: String,
    /// Where the cursor was.
    pub at: TextSize,
    /// Every file of the workspace, the cursor file with its cursor
    /// removed; empty for a file of no workspace.
    pub files: Vec<(String, String)>,
    /// The workspace, built through the cache that holds the texts.
    pub workspace: Option<(Workspace, SummaryCache)>,
}

/// The text without the cursor, and where the cursor was.
pub fn split_cursor(marked: &str) -> (String, TextSize) {
    let at = marked.find(CURSOR).expect("a row has a cursor");
    let mut clean = marked.to_owned();
    clean.remove(at);
    (clean, TextSize::try_from(at).unwrap())
}

impl Fixture {
    /// A file of no workspace.
    pub fn alone(marked: &str) -> Fixture {
        let (text, at) = split_cursor(marked);
        Fixture {
            path: None,
            text,
            at,
            files: Vec::new(),
            workspace: None,
        }
    }

    /// The workspace of `files` (as [`ws`]), built through a cache; the one
    /// file with the cursor is searched from.
    pub fn in_workspace(files: &[(&str, &str)], package_paths: &[&str]) -> Fixture {
        let (path, marked) = files
            .iter()
            .find(|(_, text)| text.contains(CURSOR))
            .expect("a file has the cursor");
        let (text, at) = split_cursor(marked);
        let clean: Vec<(String, String)> = files
            .iter()
            .map(|(p, t)| {
                (
                    (*p).to_owned(),
                    if p == path {
                        text.clone()
                    } else {
                        (*t).to_owned()
                    },
                )
            })
            .collect();
        let borrowed: Vec<(&str, &str)> = clean
            .iter()
            .map(|(p, t)| (p.as_str(), t.as_str()))
            .collect();
        let registry = Arc::new(Registry::bundled());
        let mut host = MemoryHost::new(&borrowed).with_registry(registry);
        let workspace_files: Vec<PathBuf> = borrowed
            .iter()
            .filter(|(p, _)| p.starts_with("/w/"))
            .map(|(p, _)| PathBuf::from(p))
            .collect();
        let options = WorkspaceOptions {
            roots: vec![PathBuf::from("/w")],
            package_paths: package_paths.iter().map(PathBuf::from).collect(),
            checked: None,
            jobs: None,
            ignored: Vec::new(),
            unlisted: false,
        };
        let mut cache = SummaryCache::new();
        let workspace = Workspace::build_cached(&mut host, &workspace_files, &options, &mut cache);
        Fixture {
            path: Some((*path).to_owned()),
            text,
            at,
            files: clean,
            workspace: Some((workspace, cache)),
        }
    }

    /// Runs `f` on the navigation of the cursor file.
    pub fn nav<R>(&self, f: impl FnOnce(&Navigation<'_>, Option<&SummaryCache>) -> R) -> R {
        let model = model(&self.text);
        let navigation = Navigation {
            model: &model,
            registry: &REGISTRY,
            path: self.path.as_deref().map(Path::new),
            workspace: self.workspace.as_ref().map(|(w, _)| w),
        };
        f(&navigation, self.workspace.as_ref().map(|(_, c)| c))
    }

    /// A place as `path:line:text`, `-` for the cursor file.
    pub fn place(&self, path: Option<&Path>, range: TextRange) -> String {
        let (name, text) = match path {
            None => ("-".to_owned(), self.text.as_str()),
            Some(path) => (
                path.display().to_string(),
                self.files
                    .iter()
                    .find(|(p, _)| Path::new(p) == path)
                    .map_or("", |(_, t)| t.as_str()),
            ),
        };
        let start = usize::from(range.start());
        let end = usize::from(range.end());
        format!(
            "{name}:{}:{}",
            text[..start].matches('\n').count() + 1,
            &text[start..end]
        )
    }

    /// A [`Site`] as [`Fixture::place`] writes it.
    pub fn site(&self, site: &Site) -> String {
        self.place(site.path.as_deref(), site.range)
    }
}

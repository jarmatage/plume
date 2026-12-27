//! Hover and go to definition: what a word names, as markdown and as
//! locations.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use lsp_types::{
    DocumentSymbolParams, GotoDefinitionParams, GotoDefinitionResponse, Hover, HoverContents,
    HoverParams, Location, MarkupContent, MarkupKind, Position, Range, SymbolKind,
    TextDocumentPositionParams, Uri, WorkspaceSymbolParams,
};
use plume_analysis::{
    ClassInfo, Member, MemberKind, MethodTarget, Named, Navigation, Outline, OutlineKind, Owner,
    ProcInfo, Referent, Site, VariableInfo, VariableKind, analyze, outline, parse_source,
};
use plume_syntax::{LineIndex, normalize_line_endings, split_bom};
use serde::Serialize;

use super::diagnostics::{offset, position};
use super::uri::file_uri;
use super::{Checked, Server};

/// The most symbols a `workspace/symbol` answer holds.
pub const SYMBOL_LIMIT: usize = 1000;

/// `text` in a code fence of `language`, whose fence is longer than any run
/// of backticks inside, so that a doc comment can't end it.
fn fence(language: &str, text: &str) -> String {
    let mut longest = 0;
    let mut run = 0;
    for c in text.chars() {
        run = if c == '`' { run + 1 } else { 0 };
        longest = longest.max(run);
    }
    let ticks = "`".repeat(longest.max(2) + 1);
    format!("{ticks}{language}\n{text}\n{ticks}")
}

/// `text` as inline code, in a delimiter longer than any run of backticks
/// inside it.
fn inline(text: &str) -> String {
    let mut longest = 0;
    let mut run = 0;
    for c in text.chars() {
        run = if c == '`' { run + 1 } else { 0 };
        longest = longest.max(run);
    }
    let ticks = "`".repeat(longest + 1);
    if text.starts_with('`') || text.ends_with('`') {
        format!("{ticks} {text} {ticks}")
    } else {
        format!("{ticks}{text}{ticks}")
    }
}

/// How many lines of the places a variable is set a hover shows.
const SITE_LINES: usize = 5;

/// What owns a variable, as a phrase after "of".
fn owner(owner: &Owner) -> String {
    match owner {
        Owner::Proc(name) => format!("proc {}", inline(name)),
        Owner::Method {
            class: Some(class),
            method: Some(method),
        } => format!("method {} of class {}", inline(method), inline(class)),
        Owner::Method {
            class: None,
            method: Some(method),
        } => format!("method {}", inline(method)),
        Owner::Method {
            class: Some(class),
            method: None,
        } => format!("a method of class {}", inline(class)),
        Owner::Method {
            class: None,
            method: None,
        } => "a method".to_owned(),
        Owner::Lambda => "a lambda".to_owned(),
    }
}

/// A variable: a line naming it, then the line of each place it is set.
/// `lines` are the lines of `v.sites`, in order.
fn variable_block(v: &VariableInfo, lines: &[String]) -> String {
    let name = inline(&v.name);
    let head = match &v.kind {
        VariableKind::Local { owner: o } => format!("local variable {name} of {}", owner(o)),
        VariableKind::Param { owner: o, default } => {
            let default = default
                .as_ref()
                .map(|d| match d.as_str() {
                    // An empty code span shows as its backticks.
                    "" => ", default an empty string".to_owned(),
                    d => format!(", default {}", inline(d)),
                })
                .unwrap_or_default();
            format!("parameter {name} of {}{default}", owner(o))
        }
        VariableKind::Global if v.name.matches("::").count() <= 1 => {
            format!("global variable {name}")
        }
        VariableKind::Global => format!("namespace variable {name}"),
        VariableKind::Class { class } => format!("variable {name} of class {}", inline(class)),
        VariableKind::Linked { by, target, .. } => {
            let target = match target {
                Some(target) => inline(target),
                None if by == "upvar" => "a variable of another frame".to_owned(),
                None => "a variable of the object".to_owned(),
            };
            format!("{name}, linked by {} to {target}", inline(by))
        }
    };
    if matches!(v.kind, VariableKind::Param { .. }) {
        return head;
    }
    let mut shown: Vec<&str> = Vec::new();
    for line in lines.iter().map(|l| l.trim()).filter(|l| !l.is_empty()) {
        if !shown.contains(&line) {
            shown.push(line);
        }
    }
    if shown.is_empty() {
        return head;
    }
    let more = shown.len().saturating_sub(SITE_LINES);
    shown.truncate(SITE_LINES);
    let rest = if more > 0 {
        format!("\n\n({more} more)")
    } else {
        String::new()
    };
    format!("{head}\n\n{}{rest}", fence("tcl", &shown.join("\n")))
}

/// A class: its superclasses, mixins, constructor and methods as the
/// `oo::class create` that would make it, then its doc comment.
fn class_block(c: &ClassInfo) -> String {
    let mut lines: Vec<String> = Vec::new();
    if !c.superclasses.is_empty() {
        lines.push(format!("    superclass {}", c.superclasses.join(" ")));
    }
    if !c.mixins.is_empty() {
        lines.push(format!("    mixin {}", c.mixins.join(" ")));
    }
    lines.extend(c.members.iter().map(|m| format!("    {}", member(m))));
    let head = if lines.is_empty() {
        format!("oo::class create {}", c.name)
    } else {
        format!("oo::class create {} {{\n{}\n}}", c.name, lines.join("\n"))
    };
    match &c.doc {
        Some(doc) => format!("{}\n\n{}", fence("tcl", &head), fence("text", doc)),
        None => fence("tcl", &head),
    }
}

/// A method's definition as the `oo::define` that would make it, and its
/// doc comment.
fn method_block(m: &MethodTarget) -> String {
    let head = match m.member.kind {
        MemberKind::Forward => format!("oo::define {} forward {}", m.class, m.member.name),
        _ => match &m.member.params {
            Some(params) => format!(
                "oo::define {} method {} {{{params}}}",
                m.class, m.member.name
            ),
            None => format!("oo::define {} method {}", m.class, m.member.name),
        },
    };
    match &m.doc {
        Some(doc) => format!("{}\n\n{}", fence("tcl", &head), fence("text", doc)),
        None => fence("tcl", &head),
    }
}

/// A class member as the definition that gives it: `constructor {a}`,
/// `method m {a b}` or `forward m`.
fn member(m: &Member) -> String {
    let params = match &m.params {
        Some(params) => format!(" {{{params}}}"),
        None => String::new(),
    };
    match m.kind {
        MemberKind::Constructor => format!("constructor{params}"),
        MemberKind::Method => format!("method {}{params}", m.name),
        MemberKind::Forward => format!("forward {}", m.name),
    }
}

/// The markdown of what a word names; `None` when there is nothing to say.
/// `lines` are the source lines of a variable's places.
fn markdown(referent: &Referent, lines: &[String]) -> Option<String> {
    match referent {
        Referent::Procs(procs) => {
            let mut blocks: Vec<String> = Vec::new();
            for p in procs {
                let block = proc_block(p);
                if !blocks.contains(&block) {
                    blocks.push(block);
                }
            }
            Some(blocks.join("\n\n---\n\n"))
        }
        Referent::Signature {
            synopsis, summary, ..
        } => match (synopsis, summary) {
            (Some(synopsis), Some(summary)) => {
                Some(format!("{}\n\n{summary}", fence("tcl", synopsis)))
            }
            (Some(synopsis), None) => Some(fence("tcl", synopsis)),
            (None, Some(summary)) => Some(summary.clone()),
            (None, None) => None,
        },
        Referent::Source(files) => Some(fence("text", &paths(files))),
        Referent::Package {
            name,
            versions,
            files: _,
        } => {
            if versions.is_empty() {
                return Some(fence("text", &format!("{name}: ships with Tcl")));
            }
            let lines: Vec<String> = versions
                .iter()
                .map(|(version, index)| format!("{name} {version} {}", index.display()))
                .collect();
            Some(fence("text", &lines.join("\n")))
        }
        Referent::Variable(v) => Some(variable_block(v, lines)),
        Referent::Class(c) => Some(class_block(c)),
        Referent::Methods(methods) => {
            let mut blocks: Vec<String> = Vec::new();
            for m in methods {
                let block = method_block(m);
                if !blocks.contains(&block) {
                    blocks.push(block);
                }
            }
            Some(blocks.join("\n\n---\n\n"))
        }
    }
}

fn paths(files: &[PathBuf]) -> String {
    let lines: Vec<String> = files.iter().map(|f| f.display().to_string()).collect();
    lines.join("\n")
}

/// A proc's signature and its doc comment.
fn proc_block(p: &ProcInfo) -> String {
    let head = match &p.params {
        Some(params) => format!("proc {} {{{params}}}", p.qualified),
        None => format!("proc {}", p.qualified),
    };
    match &p.doc {
        Some(doc) => format!("{}\n\n{}", fence("tcl", &head), fence("text", doc)),
        None => fence("tcl", &head),
    }
}

/// A file's text as the client has it, indexed for positions.
#[derive(Clone)]
pub(super) struct Indexed {
    pub(super) index: LineIndex,
    pub(super) bom: bool,
}

impl Indexed {
    pub(super) fn of(raw: &str) -> Indexed {
        let (bom, text) = split_bom(raw);
        Indexed {
            index: LineIndex::new(&normalize_line_endings(text)),
            bom,
        }
    }

    pub(super) fn range(&self, range: plume_syntax::TextRange) -> Range {
        Range::new(
            position(&self.index, self.bom, range.start()),
            position(&self.index, self.bom, range.end()),
        )
    }
}

impl Server<'_> {
    /// Runs the pass that is owed, so that every position is for the text
    /// the client has. Whether the document is open and was linted.
    pub(super) fn ready(&mut self, uri: &Uri) -> bool {
        if self.pass_due.is_some() {
            self.pass();
        }
        self.documents.get(uri).is_some() && self.checked.contains_key(uri.as_str())
    }

    /// What the word at `position` of the open document names, from the
    /// text the last pass linted.
    fn named_at(&self, uri: &Uri, position: Position) -> Option<(Named, &Checked)> {
        let checked = self.checked.get(uri.as_str())?;
        let document = self.documents.get(uri)?;
        let linted = &checked.linted;
        let offset = offset(&linted.index, linted.bom, position);
        let parsed = parse_source(&linted.text, &linted.registry);
        let model = analyze(&parsed, &linted.registry);
        let navigation = Navigation {
            model: &model,
            registry: &linted.registry,
            path: document.path.as_deref(),
            workspace: self.workspace.as_ref(),
        };
        Some((navigation.named_at(offset)?, checked))
    }

    /// The hover for a position of an open document.
    pub(super) fn hover(&mut self, params: HoverParams) -> Option<Hover> {
        let TextDocumentPositionParams {
            text_document,
            position: at,
        } = params.text_document_position_params;
        if !self.ready(&text_document.uri) {
            return None;
        }
        let (named, checked) = self.named_at(&text_document.uri, at)?;
        let lines = self.site_lines(checked, &named);
        let value = markdown(&named.referent, &lines)?;
        let linted = &checked.linted;
        Some(Hover {
            contents: HoverContents::Markup(MarkupContent {
                kind: MarkupKind::Markdown,
                value,
            }),
            range: Some(Range::new(
                position(&linted.index, linted.bom, named.range.start()),
                position(&linted.index, linted.bom, named.range.end()),
            )),
        })
    }

    /// The source line of each place a variable word is set, in the text
    /// of its file: the document's, another open document's, or the last
    /// pass's.
    fn site_lines(&self, checked: &Checked, named: &Named) -> Vec<String> {
        let Referent::Variable(variable) = &named.referent else {
            return Vec::new();
        };
        let mut indexes: HashMap<PathBuf, Option<(Uri, Indexed)>> = HashMap::new();
        variable
            .sites
            .iter()
            .filter_map(|site| {
                let start = site.range.start();
                let Some(path) = &site.path else {
                    return Some(checked.linted.index.line(start).to_owned());
                };
                let file = indexes
                    .entry(path.clone())
                    .or_insert_with(|| self.indexed(path))
                    .as_ref()?;
                Some(file.1.index.line(start).to_owned())
            })
            .collect()
    }

    /// The definitions of the word at a position of an open document.
    pub(super) fn definition(
        &mut self,
        params: GotoDefinitionParams,
    ) -> Option<GotoDefinitionResponse> {
        let TextDocumentPositionParams {
            text_document,
            position: at,
        } = params.text_document_position_params;
        if !self.ready(&text_document.uri) {
            return None;
        }
        let (named, checked) = self.named_at(&text_document.uri, at)?;
        let mut indexes: HashMap<PathBuf, Option<(Uri, Indexed)>> = HashMap::new();
        let locations: Vec<Location> = named
            .sites()
            .iter()
            .filter_map(|site| self.location(&text_document.uri, checked, site, &mut indexes))
            .collect();
        (!locations.is_empty()).then_some(GotoDefinitionResponse::Array(locations))
    }

    /// The location of `site`: in the document navigated, in another open
    /// document (under its own URI, in its text), or in a file read from
    /// disk (in the text the last pass read).
    pub(super) fn location(
        &self,
        uri: &Uri,
        checked: &Checked,
        site: &Site,
        indexes: &mut HashMap<PathBuf, Option<(Uri, Indexed)>>,
    ) -> Option<Location> {
        let Some(path) = &site.path else {
            let linted = &checked.linted;
            let here = Indexed {
                index: linted.index.clone(),
                bom: linted.bom,
            };
            return Some(Location::new(uri.clone(), here.range(site.range)));
        };
        let file = indexes
            .entry(path.clone())
            .or_insert_with(|| self.indexed(path))
            .as_ref()?;
        Some(Location::new(file.0.clone(), file.1.range(site.range)))
    }

    /// The URI and the indexed text of the file at `path`.
    pub(super) fn indexed(&self, path: &Path) -> Option<(Uri, Indexed)> {
        let open = self
            .documents
            .iter()
            .find(|document| document.path.as_deref() == Some(path));
        if let Some(document) = open {
            return Some((document.uri.clone(), Indexed::of(&document.text)));
        }
        let text = self.cache.text(path)?;
        Some((file_uri(path)?, Indexed::of(text)))
    }
}

/// An LSP `DocumentSymbol`. lsp-types' own has a `#[deprecated]` field that
/// a struct literal can't leave out without a warning.
#[derive(Serialize)]
pub struct DocumentSymbol {
    name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    detail: Option<String>,
    kind: SymbolKind,
    range: Range,
    #[serde(rename = "selectionRange")]
    selection_range: Range,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    children: Vec<DocumentSymbol>,
}

/// An LSP `SymbolInformation`, for the same reason.
#[derive(Serialize)]
pub struct SymbolInformation {
    name: String,
    kind: SymbolKind,
    location: Location,
    #[serde(rename = "containerName", skip_serializing_if = "Option::is_none")]
    container_name: Option<String>,
}

/// The answer of `textDocument/documentSymbol`.
#[derive(Serialize)]
#[serde(untagged)]
pub enum DocumentSymbols {
    /// For a client that nests.
    Nested(Vec<DocumentSymbol>),
    /// For one that doesn't.
    Flat(Vec<SymbolInformation>),
}

fn kind(kind: OutlineKind) -> SymbolKind {
    match kind {
        OutlineKind::Namespace => SymbolKind::NAMESPACE,
        OutlineKind::Proc => SymbolKind::FUNCTION,
        OutlineKind::Class => SymbolKind::CLASS,
        OutlineKind::Method => SymbolKind::METHOD,
        OutlineKind::Constructor => SymbolKind::CONSTRUCTOR,
    }
}

fn nested(indexed: &Indexed, outline: &[Outline]) -> Vec<DocumentSymbol> {
    outline
        .iter()
        .map(|o| DocumentSymbol {
            name: o.name.clone(),
            detail: o.detail.clone(),
            kind: kind(o.kind),
            range: indexed.range(o.range),
            selection_range: indexed.range(o.selection),
            children: nested(indexed, &o.children),
        })
        .collect()
}

/// `outline` depth first, each symbol with the name of its parent.
fn flat(
    indexed: &Indexed,
    uri: &Uri,
    parent: Option<&str>,
    outline: &[Outline],
    out: &mut Vec<SymbolInformation>,
) {
    for o in outline {
        out.push(SymbolInformation {
            name: o.name.clone(),
            kind: kind(o.kind),
            location: Location::new(uri.clone(), indexed.range(o.range)),
            container_name: parent.map(str::to_owned),
        });
        flat(indexed, uri, Some(&o.name), &o.children, out);
    }
}

impl Server<'_> {
    /// The namespaces and procs of an open document, from its current text
    /// and the registry of its path; no pass runs, since an outline needs
    /// nothing from other files. `None` when the document isn't open or a
    /// config is broken (shown once).
    pub(super) fn document_symbols(
        &mut self,
        params: DocumentSymbolParams,
    ) -> Option<DocumentSymbols> {
        let uri = params.text_document.uri;
        let document = self.documents.get(&uri)?;
        let (path, raw) = (document.path.clone(), document.text.clone());
        let registry = self.registry_of(path.as_deref())?;
        let (bom, text) = split_bom(&raw);
        let text = normalize_line_endings(text);
        let model = analyze(&parse_source(&text, &registry), &registry);
        let indexed = Indexed {
            index: LineIndex::new(&text),
            bom,
        };
        let outline = outline(&model);
        Some(if self.client.hierarchical {
            DocumentSymbols::Nested(nested(&indexed, &outline))
        } else {
            let mut symbols = Vec::new();
            flat(&indexed, &uri, None, &outline, &mut symbols);
            DocumentSymbols::Flat(symbols)
        })
    }

    /// The procs of the workspace's own files that match the query, from
    /// the pass that is owed run first. The first request builds the
    /// workspace of the folders, so it answers with no document open.
    pub(super) fn workspace_symbols(
        &mut self,
        params: WorkspaceSymbolParams,
    ) -> Vec<SymbolInformation> {
        let WorkspaceSymbolParams { query, .. } = params;
        let first = !self.folder_symbols && !self.folders.is_empty();
        self.folder_symbols |= first;
        if first || self.pass_due.is_some() {
            self.pass();
        }
        let Some(workspace) = &self.workspace else {
            return Vec::new();
        };
        let mut indexes: HashMap<PathBuf, Option<(Uri, Indexed)>> = HashMap::new();
        workspace
            .symbols(&query)
            .into_iter()
            .filter_map(|symbol| {
                let file = indexes
                    .entry(symbol.path.clone())
                    .or_insert_with(|| self.indexed(&symbol.path))
                    .as_ref()?;
                Some(SymbolInformation {
                    name: symbol.name,
                    kind: kind(symbol.kind),
                    location: Location::new(file.0.clone(), file.1.range(symbol.range)),
                    container_name: symbol.container,
                })
            })
            .take(SYMBOL_LIMIT)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use plume_analysis::Site;
    use plume_syntax::TextRange;

    use super::*;

    fn proc(qualified: &str, params: Option<&str>, doc: Option<&str>) -> ProcInfo {
        ProcInfo {
            qualified: qualified.to_owned(),
            params: params.map(str::to_owned),
            doc: doc.map(str::to_owned),
            site: Site {
                path: None,
                range: TextRange::empty(0.into()),
            },
        }
    }

    #[test]
    fn a_proc_is_a_signature_and_its_doc_in_fences() {
        let shown = |p| markdown(&Referent::Procs(vec![p]), &[]);
        assert_eq!(
            shown(proc("::f", Some("a {b 1}"), None)).unwrap(),
            "```tcl\nproc ::f {a {b 1}}\n```"
        );
        // An empty list is shown, an unreadable one left out.
        assert_eq!(
            shown(proc("::f", Some(""), None)).unwrap(),
            "```tcl\nproc ::f {}\n```"
        );
        assert_eq!(
            shown(proc("::f", None, None)).unwrap(),
            "```tcl\nproc ::f\n```"
        );
        assert_eq!(
            shown(proc("::ns::f", Some("x"), Some("One.\n  Two."))).unwrap(),
            "```tcl\nproc ::ns::f {x}\n```\n\n```text\nOne.\n  Two.\n```"
        );
        // A doc comment with a fence of its own can't end the block.
        assert_eq!(
            shown(proc("::f", Some(""), Some("Use ```x``` here."))).unwrap(),
            "```tcl\nproc ::f {}\n```\n\n````text\nUse ```x``` here.\n````"
        );
    }

    #[test]
    fn several_definitions_give_one_block_each_without_repeats() {
        let procs = vec![
            proc("::f", Some("a"), None),
            proc("::f", Some("a"), None),
            proc("::f", Some("a b"), None),
        ];
        assert_eq!(
            markdown(&Referent::Procs(procs), &[]).unwrap(),
            "```tcl\nproc ::f {a}\n```\n\n---\n\n```tcl\nproc ::f {a b}\n```"
        );
    }

    #[test]
    fn a_signature_is_its_synopsis_and_its_summary() {
        let sig = |synopsis: Option<&str>, summary: Option<&str>| {
            markdown(
                &Referent::Signature {
                    path: vec!["puts".to_owned()],
                    synopsis: synopsis.map(str::to_owned),
                    summary: summary.map(str::to_owned),
                },
                &[],
            )
        };
        assert_eq!(
            sig(Some("puts s"), Some("Write")).unwrap(),
            "```tcl\nputs s\n```\n\nWrite"
        );
        assert_eq!(sig(Some("puts s"), None).unwrap(), "```tcl\nputs s\n```");
        assert_eq!(sig(None, Some("Write")).unwrap(), "Write");
        assert_eq!(sig(None, None), None);
    }

    #[test]
    fn files_and_packages_are_lines_of_a_fence() {
        let files = [PathBuf::from("/w/a.tcl"), PathBuf::from("/w/b.tcl")];
        assert_eq!(
            markdown(&Referent::Source(files.to_vec()), &[]).unwrap(),
            "```text\n/w/a.tcl\n/w/b.tcl\n```"
        );
        let package = |versions: &[(&str, &str)]| {
            markdown(
                &Referent::Package {
                    name: "foo".to_owned(),
                    versions: versions
                        .iter()
                        .map(|(v, i)| ((*v).to_owned(), PathBuf::from(i)))
                        .collect(),
                    files: Vec::new(),
                },
                &[],
            )
            .unwrap()
        };
        assert_eq!(
            package(&[("1.0", "/p/pkgIndex.tcl"), ("2.0", "/q/pkgIndex.tcl")]),
            "```text\nfoo 1.0 /p/pkgIndex.tcl\nfoo 2.0 /q/pkgIndex.tcl\n```"
        );
        assert_eq!(package(&[]), "```text\nfoo: ships with Tcl\n```");
    }

    fn variable(name: &str, kind: VariableKind, sites: usize) -> Referent {
        Referent::Variable(VariableInfo {
            name: name.to_owned(),
            kind,
            sites: vec![
                Site {
                    path: None,
                    range: TextRange::empty(0.into()),
                };
                sites
            ],
        })
    }

    fn lines(texts: &[&str]) -> Vec<String> {
        texts.iter().map(|t| (*t).to_owned()).collect()
    }

    #[test]
    fn a_variable_is_a_line_naming_it_and_the_lines_that_set_it() {
        let local = |owner| VariableKind::Local { owner };
        let f = || Owner::Proc("::f".to_owned());
        let shown =
            |referent: Referent, texts: &[&str]| markdown(&referent, &lines(texts)).unwrap();
        assert_eq!(
            shown(variable("x", local(f()), 0), &[]),
            "local variable `x` of proc `::f`"
        );
        assert_eq!(
            shown(variable("x", local(f()), 2), &["  set x 1", "incr x"]),
            "local variable `x` of proc `::f`\n\n```tcl\nset x 1\nincr x\n```"
        );
        assert_eq!(
            shown(variable("x", local(Owner::Lambda), 0), &[]),
            "local variable `x` of a lambda"
        );
        let method = |class: Option<&str>, method: Option<&str>| Owner::Method {
            class: class.map(str::to_owned),
            method: method.map(str::to_owned),
        };
        assert_eq!(
            shown(variable("x", local(method(Some("::C"), Some("m"))), 0), &[]),
            "local variable `x` of method `m` of class `::C`"
        );
        assert_eq!(
            shown(variable("x", local(method(None, Some("m"))), 0), &[]),
            "local variable `x` of method `m`"
        );
        assert_eq!(
            shown(variable("::x", VariableKind::Global, 0), &[]),
            "global variable `::x`"
        );
        assert_eq!(
            shown(variable("::a::x", VariableKind::Global, 0), &[]),
            "namespace variable `::a::x`"
        );
        assert_eq!(
            shown(
                variable(
                    "v",
                    VariableKind::Class {
                        class: "::C".to_owned()
                    },
                    1
                ),
                &["variable v"]
            ),
            "variable `v` of class `::C`\n\n```tcl\nvariable v\n```"
        );
    }

    #[test]
    fn a_parameter_shows_its_default_and_no_lines() {
        let param = |default: Option<&str>| {
            variable(
                "b",
                VariableKind::Param {
                    owner: Owner::Proc("::f".to_owned()),
                    default: default.map(str::to_owned),
                },
                1,
            )
        };
        assert_eq!(
            markdown(&param(Some("1")), &lines(&["proc f {a {b 1}} {"])).unwrap(),
            "parameter `b` of proc `::f`, default `1`"
        );
        assert_eq!(
            markdown(&param(Some("")), &[]).unwrap(),
            "parameter `b` of proc `::f`, default an empty string"
        );
        assert_eq!(
            markdown(&param(None), &lines(&["proc f {a b} {"])).unwrap(),
            "parameter `b` of proc `::f`"
        );
    }

    #[test]
    fn a_link_names_its_target_or_what_it_cannot_know() {
        let linked = |by: &str, target: Option<&str>| {
            variable(
                "x",
                VariableKind::Linked {
                    by: by.to_owned(),
                    target: target.map(str::to_owned),
                    link: Site {
                        path: None,
                        range: TextRange::empty(0.into()),
                    },
                },
                0,
            )
        };
        let shown = |referent: Referent| markdown(&referent, &[]).unwrap();
        assert_eq!(
            shown(linked("global", Some("::x"))),
            "`x`, linked by `global` to `::x`"
        );
        assert_eq!(
            shown(linked("upvar", None)),
            "`x`, linked by `upvar` to a variable of another frame"
        );
        assert_eq!(
            shown(linked("my variable", None)),
            "`x`, linked by `my variable` to a variable of the object"
        );
        assert_eq!(
            shown(linked("namespace upvar", Some("::ns::o"))),
            "`x`, linked by `namespace upvar` to `::ns::o`"
        );
    }

    #[test]
    fn the_lines_are_trimmed_unique_and_at_most_five() {
        let global = || variable("::x", VariableKind::Global, 8);
        let texts = [
            "set x 1",
            "  set x 1",
            "set x 2",
            "set x 3",
            "set x 4",
            "set x 5",
            "set x 6",
            "set x 7",
        ];
        assert_eq!(
            markdown(&global(), &lines(&texts)).unwrap(),
            "global variable `::x`\n\n```tcl\nset x 1\nset x 2\nset x 3\nset x 4\nset x 5\n```\n\n(2 more)"
        );
        // Exactly five distinct lines have no remainder.
        assert_eq!(
            markdown(&global(), &lines(&texts[..6])).unwrap(),
            "global variable `::x`\n\n```tcl\nset x 1\nset x 2\nset x 3\nset x 4\nset x 5\n```"
        );
    }

    #[test]
    fn names_and_values_are_inline_code_that_backticks_cannot_end() {
        assert_eq!(inline("a"), "`a`");
        assert_eq!(inline("a`b"), "``a`b``");
        assert_eq!(inline("a``b"), "```a``b```");
        assert_eq!(inline("`a"), "`` `a ``");
        let param = variable(
            "b",
            VariableKind::Param {
                owner: Owner::Proc("::f".to_owned()),
                default: Some("x`y".to_owned()),
            },
            1,
        );
        assert_eq!(
            markdown(&param, &[]).unwrap(),
            "parameter `b` of proc `::f`, default ``x`y``"
        );
    }

    fn class(name: &str, doc: Option<&str>, members: Vec<Member>) -> ClassInfo {
        ClassInfo {
            name: name.to_owned(),
            doc: doc.map(str::to_owned),
            superclasses: Vec::new(),
            mixins: Vec::new(),
            members,
            sites: Vec::new(),
        }
    }

    fn member_of(kind: MemberKind, name: &str, params: Option<&str>) -> Member {
        Member {
            kind,
            name: name.to_owned(),
            params: params.map(str::to_owned),
        }
    }

    #[test]
    fn a_class_is_the_create_that_would_make_it() {
        let shown = |c: ClassInfo| markdown(&Referent::Class(c), &[]).unwrap();
        // Nothing to list: the command alone.
        assert_eq!(
            shown(class("::C", None, Vec::new())),
            "```tcl\noo::class create ::C\n```"
        );
        let mut c = class(
            "::ns::C",
            Some("Does it."),
            vec![
                member_of(MemberKind::Constructor, "constructor", Some("a {b 1}")),
                member_of(MemberKind::Method, "run", Some("")),
                member_of(MemberKind::Method, "odd", None),
                member_of(MemberKind::Forward, "size", None),
            ],
        );
        c.superclasses = vec!["::B".to_owned(), "Other".to_owned()];
        c.mixins = vec!["::M".to_owned()];
        assert_eq!(
            shown(c),
            "```tcl\noo::class create ::ns::C {\n    superclass ::B Other\n    mixin ::M\n    constructor {a {b 1}}\n    method run {}\n    method odd\n    forward size\n}\n```\n\n```text\nDoes it.\n```"
        );
    }
}

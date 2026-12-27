//! References, document highlight, call hierarchy and rename: the uses of
//! a name and the edit that renames it, as LSP answers.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use lsp_types::{
    CallHierarchyIncomingCall, CallHierarchyIncomingCallsParams, CallHierarchyItem,
    CallHierarchyOutgoingCall, CallHierarchyOutgoingCallsParams, CallHierarchyPrepareParams,
    DocumentChanges, DocumentHighlight, DocumentHighlightKind, DocumentHighlightParams, Location,
    OneOf, OptionalVersionedTextDocumentIdentifier, Position, PrepareRenameResponse, Range,
    ReferenceParams, RenameParams, SymbolKind, TextDocumentEdit, TextDocumentPositionParams,
    TextEdit, Uri, WorkspaceEdit,
};
use plume_analysis::{
    Caller, Edit, MemberKind, MethodTarget, Navigation, ProcInfo, Referent, Refusal, Site, UseKind,
    analyze, parse_source,
};
use plume_signatures::Registry;
use plume_syntax::{TextRange, TextSize, normalize_line_endings, split_bom};

use super::diagnostics::{offset, position};
use super::navigation::Indexed;
use super::uri::file_path;
use super::{Checked, Server};
use crate::settings::Session;

/// A file the server reads for a call hierarchy item: its text as the
/// analysis reads it, the registry it is parsed with and its positions.
struct Source {
    uri: Uri,
    path: Option<PathBuf>,
    text: String,
    registry: Arc<Registry>,
    indexed: Indexed,
}

/// A call word: the file (`None` for the item's own) and the range.
type Call = (Option<PathBuf>, TextRange);

/// The name a rename starts from, and whether it is a variable's.
#[derive(Default)]
struct Old {
    name: String,
    variable: bool,
    method: bool,
}

/// What an item stands for.
enum Thing<'a> {
    Proc(&'a ProcInfo),
    Method(&'a MethodTarget),
    /// The top level of the file at the path, `None` for the item's own.
    File(Option<&'a Path>),
}

impl Server<'_> {
    /// Runs `f` on the navigation of an open document, as the last pass
    /// linted it, with the offset of `at` in it. `None` when the document
    /// isn't open or wasn't linted.
    fn navigate<R>(
        &self,
        uri: &Uri,
        at: Position,
        f: impl FnOnce(&Navigation<'_>, TextSize, &Checked) -> R,
    ) -> Option<R> {
        let checked = self.checked.get(uri.as_str())?;
        let document = self.documents.get(uri)?;
        let linted = &checked.linted;
        let at = offset(&linted.index, linted.bom, at);
        let parsed = parse_source(&linted.text, &linted.registry);
        let model = analyze(&parsed, &linted.registry);
        let navigation = Navigation {
            model: &model,
            registry: &linted.registry,
            path: document.path.as_deref(),
            workspace: self.workspace.as_ref(),
        };
        Some(f(&navigation, at, checked))
    }

    /// The uses of the name at a position of an open document.
    pub(super) fn references(&mut self, params: ReferenceParams) -> Option<Vec<Location>> {
        let ReferenceParams {
            text_document_position:
                TextDocumentPositionParams {
                    text_document,
                    position: at,
                },
            context,
            ..
        } = params;
        let uri = text_document.uri;
        if !self.ready(&uri) {
            return None;
        }
        let uses = self.navigate(&uri, at, |navigation, at, _| {
            navigation.uses_at(at, self.workspace.is_some().then_some(&self.cache))
        })??;
        let checked = self.checked.get(uri.as_str())?;
        let mut indexes = HashMap::new();
        let locations = uses
            .uses
            .iter()
            .filter(|u| context.include_declaration || u.kind != UseKind::Definition)
            .filter_map(|u| {
                let site = Site {
                    path: u.site.path.clone(),
                    range: u.name,
                };
                self.location(&uri, checked, &site, &mut indexes)
            })
            .collect();
        Some(locations)
    }

    /// The uses of the name in the document.
    pub(super) fn highlight(
        &mut self,
        params: DocumentHighlightParams,
    ) -> Option<Vec<DocumentHighlight>> {
        let TextDocumentPositionParams {
            text_document,
            position: at,
        } = params.text_document_position_params;
        if !self.ready(&text_document.uri) {
            return None;
        }
        self.navigate(&text_document.uri, at, |navigation, at, checked| {
            // The document alone: no workspace scan on every cursor move.
            let uses = navigation.uses_at(at, None)?;
            let linted = &checked.linted;
            let highlights = uses
                .uses
                .iter()
                .map(|u| DocumentHighlight {
                    range: lsp_types::Range::new(
                        position(&linted.index, linted.bom, u.name.start()),
                        position(&linted.index, linted.bom, u.name.end()),
                    ),
                    kind: Some(match u.kind {
                        UseKind::Read => DocumentHighlightKind::READ,
                        UseKind::Write => DocumentHighlightKind::WRITE,
                        _ => DocumentHighlightKind::TEXT,
                    }),
                })
                .collect();
            Some(highlights)
        })?
    }

    /// The file at `uri` as the analysis reads it: an open document as the
    /// last pass linted it, else the file as the last pass read it.
    fn source(&self, uri: &Uri) -> Option<Source> {
        if let Some(document) = self.documents.get(uri) {
            let linted = &self.checked.get(uri.as_str())?.linted;
            return Some(Source {
                uri: document.uri.clone(),
                path: document.path.clone(),
                text: linted.text.clone(),
                registry: Arc::clone(&linted.registry),
                indexed: Indexed {
                    index: linted.index.clone(),
                    bom: linted.bom,
                },
            });
        }
        let path = file_path(uri.as_str())?;
        let raw = self.cache.text(&path)?;
        let registry = Arc::clone(self.cache.registry(&path)?);
        let text = normalize_line_endings(split_bom(raw).1).into_owned();
        Some(Source {
            uri: uri.clone(),
            path: Some(path),
            text,
            registry,
            indexed: Indexed::of(raw),
        })
    }

    /// Runs `f` on the navigation of `source`.
    fn with_source<R>(&self, source: &Source, f: impl FnOnce(&Navigation<'_>) -> R) -> R {
        let parsed = parse_source(&source.text, &source.registry);
        let model = analyze(&parsed, &source.registry);
        let navigation = Navigation {
            model: &model,
            registry: &source.registry,
            path: source.path.as_deref(),
            workspace: self.workspace.as_ref(),
        };
        f(&navigation)
    }

    /// The item for `thing`, in `here` for a place with no path.
    fn item(&self, here: &Source, thing: &Thing<'_>) -> Option<CallHierarchyItem> {
        let place = |path: Option<&Path>| -> Option<(Uri, Indexed)> {
            match path {
                Some(path) => self.indexed(path),
                None => Some((here.uri.clone(), here.indexed.clone())),
            }
        };
        let (name, kind, detail, uri, range) = match thing {
            Thing::Proc(p) => {
                let (uri, indexed) = place(p.site.path.as_deref())?;
                (
                    p.qualified.trim_start_matches("::").to_owned(),
                    SymbolKind::FUNCTION,
                    p.params.clone().filter(|p| !p.is_empty()),
                    uri,
                    indexed.range(p.site.range),
                )
            }
            Thing::Method(m) => {
                let (uri, indexed) = place(m.site.path.as_deref())?;
                let kind = match m.member.kind {
                    MemberKind::Constructor => SymbolKind::CONSTRUCTOR,
                    _ => SymbolKind::METHOD,
                };
                (
                    m.member.name.clone(),
                    kind,
                    Some(m.class.clone()),
                    uri,
                    indexed.range(m.site.range),
                )
            }
            Thing::File(path) => {
                let (uri, _) = place(*path)?;
                let full = path.or(here.path.as_deref())?;
                let name = self.shown(full);
                let zero = Position::new(0, 0);
                (name, SymbolKind::FILE, None, uri, Range::new(zero, zero))
            }
        };
        Some(CallHierarchyItem {
            name,
            kind,
            tags: None,
            detail,
            uri,
            range,
            selection_range: range,
            data: None,
        })
    }

    /// The items of the proc or method at a position.
    pub(super) fn prepare_call_hierarchy(
        &mut self,
        params: CallHierarchyPrepareParams,
    ) -> Option<Vec<CallHierarchyItem>> {
        let TextDocumentPositionParams {
            text_document,
            position: at,
        } = params.text_document_position_params;
        if !self.ready(&text_document.uri) {
            return None;
        }
        let here = self.source(&text_document.uri)?;
        let at = offset(&here.indexed.index, here.indexed.bom, at);
        let named = self.with_source(&here, |navigation| navigation.named_at(at))?;
        let items: Vec<CallHierarchyItem> = match &named.referent {
            Referent::Procs(procs) => procs
                .iter()
                .filter_map(|p| self.item(&here, &Thing::Proc(p)))
                .collect(),
            Referent::Methods(methods) => methods
                .iter()
                .filter_map(|m| self.item(&here, &Thing::Method(m)))
                .collect(),
            _ => return None,
        };
        (!items.is_empty()).then_some(items)
    }

    /// The file and the range of an item's selection, when a proc or method
    /// is defined there: the word at its start is the name of a definition
    /// that is exactly there.
    fn defined_at(&self, item: &CallHierarchyItem) -> Option<(Source, TextRange)> {
        let here = self.source(&item.uri)?;
        let start = offset(
            &here.indexed.index,
            here.indexed.bom,
            item.selection_range.start,
        );
        let end = offset(
            &here.indexed.index,
            here.indexed.bom,
            item.selection_range.end,
        );
        let selection = TextRange::new(start, end.max(start));
        let named = self.with_source(&here, |navigation| navigation.named_at(start))?;
        let at_selection = |site: &Site| site.path.is_none() && site.range == selection;
        let defines = named.range == selection
            && match &named.referent {
                Referent::Procs(procs) => procs.iter().any(|p| at_selection(&p.site)),
                Referent::Methods(methods) => methods.iter().any(|m| at_selection(&m.site)),
                _ => false,
            };
        defines.then_some((here, selection))
    }

    /// The callers of an item: each proc, method or file that calls the
    /// definition, with its call words.
    pub(super) fn incoming_calls(
        &mut self,
        params: CallHierarchyIncomingCallsParams,
    ) -> Vec<CallHierarchyIncomingCall> {
        let CallHierarchyIncomingCallsParams { item, .. } = params;
        self.ready(&item.uri);
        let Some((here, selection)) = self.defined_at(&item) else {
            return Vec::new();
        };
        let texts = self.workspace.is_some().then_some(&self.cache);
        let Some(uses) = self.with_source(&here, |navigation| {
            navigation.uses_at(selection.start(), texts)
        }) else {
            return Vec::new();
        };
        let mut groups: Vec<(Caller, Vec<Call>)> = Vec::new();
        for u in &uses.uses {
            let Some(caller) = &u.caller else { continue };
            let call = (u.site.path.clone(), u.site.range);
            match groups.iter_mut().find(|(c, _)| c == caller) {
                Some((_, calls)) => calls.push(call),
                None => groups.push((caller.clone(), vec![call])),
            }
        }
        let mut indexes: HashMap<PathBuf, Option<(Uri, Indexed)>> = HashMap::new();
        let mut incoming = Vec::new();
        for (caller, calls) in groups {
            let thing = match &caller {
                Caller::Proc(p) => Thing::Proc(p),
                Caller::Method(m) => Thing::Method(m),
                Caller::File(path) => Thing::File(path.as_deref()),
            };
            let Some(from) = self.item(&here, &thing) else {
                continue;
            };
            let from_ranges = calls
                .iter()
                .filter_map(|(path, range)| match path {
                    None => Some(here.indexed.range(*range)),
                    Some(path) => {
                        let file = indexes
                            .entry(path.clone())
                            .or_insert_with(|| self.indexed(path))
                            .as_ref()?;
                        Some(file.1.range(*range))
                    }
                })
                .collect();
            incoming.push(CallHierarchyIncomingCall { from, from_ranges });
        }
        incoming
    }

    /// The callees of an item: each proc or method its body calls, with
    /// the call words.
    pub(super) fn outgoing_calls(
        &mut self,
        params: CallHierarchyOutgoingCallsParams,
    ) -> Vec<CallHierarchyOutgoingCall> {
        let CallHierarchyOutgoingCallsParams { item, .. } = params;
        self.ready(&item.uri);
        let Some((here, selection)) = self.defined_at(&item) else {
            return Vec::new();
        };
        let Some(callees) =
            self.with_source(&here, |navigation| navigation.calls_from(selection.start()))
        else {
            return Vec::new();
        };
        callees
            .iter()
            .filter_map(|callee| {
                let thing = match &callee.referent {
                    Referent::Procs(procs) => Thing::Proc(procs.first()?),
                    Referent::Methods(methods) => Thing::Method(methods.first()?),
                    _ => return None,
                };
                Some(CallHierarchyOutgoingCall {
                    to: self.item(&here, &thing)?,
                    from_ranges: callee
                        .calls
                        .iter()
                        .map(|&range| here.indexed.range(range))
                        .collect(),
                })
            })
            .collect()
    }

    /// `path` as a message names a place: relative to the workspace folder
    /// that holds it (the innermost), else as it is. With no folder at all
    /// the cwd is the one folder.
    fn shown(&self, path: &Path) -> String {
        let folder = self
            .folders
            .iter()
            .filter(|folder| path.starts_with(folder))
            .max_by_key(|folder| folder.components().count())
            .map(PathBuf::as_path)
            .or_else(|| {
                let cwd = self.session.as_ref().map(Session::cwd);
                cwd.filter(|_| self.folders.is_empty())
            });
        folder
            .and_then(|folder| path.strip_prefix(folder).ok())
            .unwrap_or(path)
            .display()
            .to_string()
    }

    /// `path:line` of a place of a rename's answer; a place with no path is
    /// in `here`.
    fn place(&self, here: &Source, site: &Site) -> String {
        let (name, indexed) = match &site.path {
            Some(path) => (
                self.shown(path),
                self.indexed(path).map(|(_, indexed)| indexed),
            ),
            None => (
                here.path
                    .as_deref()
                    .map_or_else(|| here.uri.to_string(), |path| self.shown(path)),
                Some(here.indexed.clone()),
            ),
        };
        let line = indexed.map_or(0, |i| i.index.line_col(site.range.start()).line) + 1;
        format!("{name}:{line}")
    }

    /// The range and the name `textDocument/rename` would change; `None`
    /// for a word that names nothing.
    pub(super) fn prepare_rename(
        &mut self,
        params: TextDocumentPositionParams,
    ) -> Result<Option<PrepareRenameResponse>, String> {
        let TextDocumentPositionParams {
            text_document,
            position: at,
        } = params;
        if !self.ready(&text_document.uri) {
            return Ok(None);
        }
        let Some(here) = self.source(&text_document.uri) else {
            return Ok(None);
        };
        let at = offset(&here.indexed.index, here.indexed.bom, at);
        let target = self.with_source(&here, |navigation| navigation.prepare_rename(at));
        match target {
            Ok(Some((range, placeholder))) => {
                Ok(Some(PrepareRenameResponse::RangeWithPlaceholder {
                    range: here.indexed.range(range),
                    placeholder,
                }))
            }
            Ok(None) => Ok(None),
            Err(refusal) => Err(self.reason(&here, &refusal, &Old::default(), "")),
        }
    }

    /// The message of a refusal, for the name `old` and the name `new`.
    fn reason(&self, here: &Source, refusal: &Refusal, old: &Old, new: &str) -> String {
        let Old {
            name: old,
            variable,
            method,
        } = old;
        let places = |sites: &[Site]| {
            let shown: Vec<String> = sites.iter().take(5).map(|s| self.place(here, s)).collect();
            let more = sites.len().saturating_sub(5);
            if more == 0 {
                shown.join(", ")
            } else {
                format!("{} (and {more} more)", shown.join(", "))
            }
        };
        match refusal {
            Refusal::NotRenamed => "plume renames only procs, methods and variables".to_owned(),
            Refusal::InvalidName if *method => format!(
                "`{new}` can't replace the method name `{old}`: use letters, digits, `_`, `-` \
                 and `.`, and start with a lowercase letter only if `{old}` does"
            ),
            Refusal::InvalidName if *variable => {
                format!("`{new}` can't be a variable name: use ASCII letters, digits and `_`")
            }
            Refusal::InvalidName => {
                format!("`{new}` can't be a proc name: use letters, digits, `_`, `-` and `.`")
            }
            Refusal::Outside(sites) => {
                format!(
                    "`{old}` is defined outside the workspace, at {}",
                    places(sites)
                )
            }
            Refusal::NotSet => format!("nothing in the workspace sets `{old}`: the tool may"),
            Refusal::Unproven(sites) => {
                format!(
                    "plume can't tell whether these name `{old}`: {}",
                    places(sites)
                )
            }
            Refusal::Dynamic(site) => format!(
                "the body at {} uses variables by names plume can't see",
                self.place(here, site)
            ),
            Refusal::Taken(None) if *method => {
                format!("`{new}` is a method every object or class has")
            }
            Refusal::Taken(None) => format!("`{new}` is already a bundled command"),
            Refusal::Taken(Some(site)) => {
                format!("`{new}` is already used at {}", self.place(here, site))
            }
        }
    }

    /// The edit that renames the name at a position.
    pub(super) fn rename(&mut self, params: RenameParams) -> Result<Option<WorkspaceEdit>, String> {
        let RenameParams {
            text_document_position:
                TextDocumentPositionParams {
                    text_document,
                    position: at,
                },
            new_name,
            ..
        } = params;
        // The edits are for the files as they are now: a full pass runs
        // even when none is owed.
        self.full = true;
        self.pass();
        if !self.ready(&text_document.uri) {
            return Ok(None);
        }
        let Some(here) = self.source(&text_document.uri) else {
            return Ok(None);
        };
        let at = offset(&here.indexed.index, here.indexed.bom, at);
        let texts = self.workspace.is_some().then_some(&self.cache);
        let (old, edits) = self.with_source(&here, |navigation| {
            let old = navigation
                .named_at(at)
                .map(|named| match named.referent {
                    Referent::Procs(procs) => Old {
                        name: procs
                            .first()
                            .map(|p| p.qualified.trim_start_matches("::").to_owned())
                            .unwrap_or_default(),
                        ..Old::default()
                    },
                    Referent::Variable(v) => Old {
                        name: v.name.trim_start_matches("::").to_owned(),
                        variable: true,
                        method: false,
                    },
                    Referent::Methods(methods) => Old {
                        name: methods
                            .first()
                            .map(|m| m.member.name.clone())
                            .unwrap_or_default(),
                        method: true,
                        ..Old::default()
                    },
                    _ => Old::default(),
                })
                .unwrap_or_default();
            (old, navigation.rename(at, &new_name, texts))
        });
        let edits = edits.map_err(|refusal| self.reason(&here, &refusal, &old, &new_name))?;
        self.workspace_edit(&here, &edits, &new_name).map(Some)
    }

    /// The edits as a `WorkspaceEdit`: by file in path order, with the
    /// version of an open document for a client that takes those.
    fn workspace_edit(
        &self,
        here: &Source,
        edits: &[Edit],
        new_name: &str,
    ) -> Result<WorkspaceEdit, String> {
        let mut by_file: Vec<(Option<PathBuf>, Uri, Indexed, Vec<TextEdit>)> = Vec::new();
        let mut sorted: Vec<&Edit> = edits.iter().collect();
        let key = |e: &Edit| {
            (
                e.path.clone().or_else(|| here.path.clone()),
                e.range.start(),
            )
        };
        sorted.sort_by_key(|e| key(e));
        for edit in sorted {
            let path = edit.path.clone().or_else(|| here.path.clone());
            if by_file.last().is_none_or(|last| last.0 != path) {
                let found = match &edit.path {
                    Some(p) => self.indexed(p),
                    None => Some((here.uri.clone(), here.indexed.clone())),
                };
                let Some((uri, indexed)) = found else {
                    let name = path.as_deref().map_or_else(String::new, |p| self.shown(p));
                    return Err(format!("plume can't read {name} to rename in it"));
                };
                by_file.push((path.clone(), uri, indexed, Vec::new()));
            }
            if let Some(last) = by_file.last_mut() {
                last.3.push(TextEdit {
                    range: last.2.range(edit.range),
                    new_text: new_name.to_owned(),
                });
            }
        }
        Ok(if self.client.versioned {
            let changes = by_file
                .into_iter()
                .map(|(_, uri, _, edits)| {
                    let version = self.documents.get(&uri).map(|d| d.version);
                    TextDocumentEdit {
                        text_document: OptionalVersionedTextDocumentIdentifier { uri, version },
                        edits: edits.into_iter().map(OneOf::Left).collect(),
                    }
                })
                .collect();
            WorkspaceEdit {
                document_changes: Some(DocumentChanges::Edits(changes)),
                ..WorkspaceEdit::default()
            }
        } else {
            WorkspaceEdit {
                changes: Some(
                    by_file
                        .into_iter()
                        .map(|(_, uri, _, edits)| (uri, edits))
                        .collect(),
                ),
                ..WorkspaceEdit::default()
            }
        })
    }
}

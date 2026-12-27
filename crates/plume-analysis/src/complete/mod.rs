//! What a position of a file may be completed to: the commands a call there
//! may run, the subcommands, options and keywords of the command before it,
//! the variables in reach and the methods of an object. Like navigation, it
//! answers with data; the language server turns it into LSP items.

mod commands;
mod methods;
mod paths;
mod variables;

use std::cell::OnceCell;
use std::collections::HashSet;

use plume_signatures::{ArgType, CommandSig};
use plume_syntax::{
    Dialect, SyntaxKind, SyntaxNode, SyntaxToken, TextRange, TextSize, WordShape, command_words,
    word_shape,
};

use crate::model::{ClassDef, ObjectMethods, ScopeId, ScopeKind, Target};
use crate::navigate::{changes_scope, current_summary, names_scope_changer};
use crate::summary::FileSummary;
use crate::workspace::{ClassAt, ClassTable, FileId, ProcTable};
use crate::{FileModel, Navigation, Workspace};
use variables::Names;

/// What an item completes to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompletionKind {
    /// A proc.
    Proc,
    /// A command of the registry.
    Command,
    /// A `TclOO` class.
    Class,
    /// A named `TclOO` object.
    Object,
    /// A subcommand of an ensemble.
    Subcommand,
    /// An option of a command.
    Option,
    /// A fixed word of `if`, `try` or `switch`.
    Keyword,
    /// A variable.
    Variable,
    /// A method of a class or an object.
    Method,
    /// `create` and `new`, after a class name.
    Constructor,
    /// A file of the workspace, in a path.
    File,
    /// A directory that holds files of the workspace.
    Folder,
    /// A package a `package require` may name.
    Package,
}

/// One thing a position may be completed to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Completion {
    /// The text that replaces the typed part.
    pub label: String,
    /// What it is.
    pub kind: CompletionKind,
    /// A synopsis, a parameter list or what the variable is.
    pub detail: Option<String>,
    /// The doc comment of a proc or method, or the summary of a command.
    pub doc: Option<String>,
    /// How early it comes: lower sorts first.
    pub rank: u8,
}

/// The completions of one position.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Completions {
    /// The typed part of the name: what an item's text replaces.
    pub range: TextRange,
    /// The items that start with the typed text, by rank, then label.
    pub items: Vec<Completion>,
}

/// A tree a position may be in: the file's, or the parse of a braced word of
/// an unknown command.
pub(crate) struct Tree {
    pub(crate) root: SyntaxNode,
    /// What moves the tree's offsets into the file's.
    pub(crate) shift: TextSize,
    /// For a possible script: the command whose word holds it.
    pub(crate) holder: Option<usize>,
}

/// Where the cursor is in the scope and namespace sense.
pub(crate) struct Ctx {
    /// The variable scope; `None` when plume can't say which.
    scope: Option<ScopeId>,
    /// `::`, `::a::b`, or `""` when plume can't name it.
    pub(crate) namespace: String,
    /// The command table of the script.
    pub(crate) dialect: Dialect,
    /// The command word of the call is a proc that shadows a bundled name.
    shadowed: bool,
}

/// What kind of position the cursor is at.
enum Kind {
    /// A name after `$` or `${`.
    Variable,
    /// Word 0 of a command, typed or not yet.
    Command,
    /// A later word; `before` are the words of the command before it.
    Word {
        before: Vec<WordShape>,
        /// The command of the model, when the position is in the file's own tree.
        command: Option<usize>,
    },
}

/// A position that completes: the typed part and what it is in.
struct Spot {
    kind: Kind,
    /// The typed part, in the file's offsets.
    range: TextRange,
    typed: String,
    ctx: Ctx,
}

/// The characters a variable name may continue with.
fn is_name_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == ':'
}

/// Whether the `$` at byte `at` of `text` is escaped by a backslash.
fn escaped(text: &str, at: usize) -> bool {
    text.as_bytes()[..at]
        .iter()
        .rev()
        .take_while(|&&b| b == b'\\')
        .count()
        % 2
        == 1
}

/// Where the name of a `$name` or `${name` ends at byte `at` of `text`
/// begins, when the text before `at` is one.
fn variable_start(text: &str, at: usize) -> Option<usize> {
    let before = &text[..at];
    // `${name`: anything up to a brace or the end of the line.
    if let Some(open) = before.rfind(['{', '}', '\n']).map(|i| i + 1)
        && before[..open].ends_with("${")
        && !escaped(before, open - 2)
    {
        return Some(open);
    }
    // `$name`
    let start = before.rfind(|c: char| !is_name_char(c)).map_or(0, |i| {
        i + before[i..].chars().next().map_or(1, char::len_utf8)
    });
    (before[..start].ends_with('$') && !escaped(before, start - 1)).then_some(start)
}

/// Whether a substitution can be where `token` is: its parent is a variable
/// substitution, or text or an error of a word or an expression, and no
/// braces of data are around it.
fn substituting(token: &SyntaxToken) -> bool {
    match token.kind() {
        SyntaxKind::VAR_NAME | SyntaxKind::DOLLAR | SyntaxKind::L_BRACE => token
            .parent()
            .is_some_and(|p| p.kind() == SyntaxKind::VAR_SUBST),
        // A `$` with no name yet is text, in an array index too.
        SyntaxKind::TEXT => token.parent().is_some_and(|p| {
            matches!(
                p.kind(),
                SyntaxKind::BARE_WORD | SyntaxKind::QUOTED_WORD | SyntaxKind::ARRAY_INDEX
            )
        }),
        SyntaxKind::ERROR => token
            .parent_ancestors()
            .any(|a| a.kind() == SyntaxKind::EXPR),
        _ => false,
    }
}

/// The innermost `SCRIPT` of `root` that holds `at`, ends included.
pub(crate) fn innermost_script(root: &SyntaxNode, at: TextSize) -> SyntaxNode {
    let mut best = root.clone();
    for node in root.descendants() {
        if node.kind() == SyntaxKind::SCRIPT
            && node.text_range().contains_inclusive(at)
            && node.text_range().len() <= best.text_range().len()
        {
            best = node;
        }
    }
    best
}

/// Whether the text between a command's end and the cursor leaves the
/// cursor at a new word of that command.
pub(crate) fn only_blanks(gap: &str) -> bool {
    gap.replace("\\\n", "")
        .chars()
        .all(|c| c == ' ' || c == '\t')
}

/// Whether the word after `before` is the global variable's name in
/// `upvar #0 other local ...`.
fn other_global(before: &[WordShape]) -> bool {
    let literal = |i: usize| before.get(i).and_then(|w| w.literal.as_deref());
    literal(0).is_some_and(|n| n.strip_prefix("::").unwrap_or(n) == "upvar")
        && literal(1) == Some("#0")
        && before.len().is_multiple_of(2)
}

/// The first line of a signature's synopsis.
fn synopsis(sig: &CommandSig) -> Option<String> {
    sig.synopsis
        .as_deref()
        .and_then(|s| s.lines().next())
        .map(str::to_owned)
}

/// The names a call from `namespace` may use for the qualified name `name`
/// (with its leading `::`), shortest first.
fn spellings(namespace: &str, name: &str) -> Vec<String> {
    let mut out = Vec::new();
    if namespace != "::"
        && let Some(rest) = name.strip_prefix(&format!("{namespace}::"))
    {
        out.push(rest.to_owned());
    }
    out.push(name.strip_prefix("::").unwrap_or(name).to_owned());
    out.push(name.to_owned());
    out
}

/// What the document sees, as of now: its own summary, built from the
/// current model and not from the last pass's, and the others as that pass
/// saw them. Built only for a position that needs it.
struct View<'n> {
    navigation: Navigation<'n>,
    workspace: Option<(&'n Workspace, FileId)>,
    summary: OnceCell<FileSummary>,
    procs: OnceCell<ProcTable>,
    classes: OnceCell<ClassTable>,
    more: OnceCell<Vec<FileId>>,
}

impl<'n> View<'n> {
    fn new(navigation: Navigation<'n>) -> View<'n> {
        let workspace = navigation
            .workspace
            .zip(navigation.path)
            .and_then(|(w, path)| Some((w, w.file_id(path)?)));
        View {
            navigation,
            workspace,
            summary: OnceCell::new(),
            procs: OnceCell::new(),
            classes: OnceCell::new(),
            more: OnceCell::new(),
        }
    }

    /// The files the document sees by what was typed since the last pass.
    fn more(&self) -> &[FileId] {
        self.more.get_or_init(|| match self.workspace {
            Some((workspace, id)) => workspace.files_from(id, self.summary()),
            None => Vec::new(),
        })
    }

    /// The summary of the document's current text.
    fn summary(&self) -> &FileSummary {
        self.summary
            .get_or_init(|| current_summary(&self.navigation))
    }

    /// The procs the document sees, for resolving a name.
    fn procs(&self) -> &ProcTable {
        self.procs.get_or_init(|| match self.workspace {
            Some((workspace, id)) => workspace.proc_table_over(id, self.summary(), self.more()),
            None => ProcTable::of_procs(&self.summary().procs),
        })
    }

    /// The classes the document sees.
    fn classes(&self) -> &ClassTable {
        self.classes.get_or_init(|| {
            if let Some((workspace, id)) = self.workspace {
                return workspace.class_table_over(id, self.summary(), self.more());
            }
            let s = self.summary();
            let mut table =
                ClassTable::of_classes(&s.classes, &s.objects, &s.objdefined, s.dynamic_objdefine);
            table.add_object_methods(None, &s.object_methods);
            table
        })
    }

    /// Every summary the document sees: its own with `None` as its file,
    /// then the others in path order.
    fn summaries(&self) -> Vec<(Option<FileId>, &FileSummary)> {
        let mut out = vec![(self.workspace.map(|(_, id)| id), self.summary())];
        if let Some((workspace, id)) = self.workspace {
            out.extend(
                workspace
                    .seen_summaries(id, self.more())
                    .into_iter()
                    .map(|(at, s)| (Some(at), s)),
            );
        }
        out
    }

    /// The `oo::objdefine` record at `at`.
    fn object_methods(&self, at: ClassAt) -> Option<&ObjectMethods> {
        match (at.file, self.workspace) {
            (Some(file), Some((workspace, own))) if file != own => {
                Some(workspace.object_methods_at(at)?.1)
            }
            _ => self.summary().object_methods.get(at.index),
        }
    }

    /// The class definition at `at`.
    fn class_def(&self, at: ClassAt) -> Option<&ClassDef> {
        match (at.file, self.workspace) {
            (Some(file), Some((workspace, own))) if file != own => Some(workspace.class_at(at)?.1),
            _ => self.summary().classes.get(at.index),
        }
    }
}

impl Navigation<'_> {
    /// What the position `offset` may be completed to. `globals` are the
    /// variable names that exist at global level without the file setting
    /// them (Tcl's own and the configured ones). `None` when the position
    /// is none that completes: a comment, a braced data word, a quoted word
    /// outside its substitutions.
    #[must_use]
    pub fn completions_at(&self, offset: TextSize, globals: &[String]) -> Option<Completions> {
        self.reading(offset, |read| read.completions_in(offset, globals))
    }

    /// [`Navigation::completions_at`], by this model.
    fn completions_in(&self, offset: TextSize, globals: &[String]) -> Option<Completions> {
        let spot = self.spot(offset)?;
        let view = View::new(*self);
        let mut items = match &spot.kind {
            Kind::Variable => self.variable_items(&view, &spot, offset, globals, Names::Any),
            Kind::Command => self.command_items(&view, &spot.ctx, &spot.typed),
            Kind::Word { before, command } => {
                self.word_items(&view, &spot, before, *command, offset, globals)
            }
        };
        items.retain(|i| i.label.starts_with(&spot.typed));
        items.sort_by(|a, b| (a.rank, &a.label).cmp(&(b.rank, &b.label)));
        let mut seen = HashSet::new();
        items.retain(|i| seen.insert((i.label.clone(), i.kind as u8)));
        Some(Completions {
            range: spot.range,
            items,
        })
    }

    /// The tree that holds `offset`: the smallest possible script that does,
    /// else the file's.
    pub(crate) fn tree_at(&self, offset: TextSize) -> Tree {
        let mut best: Option<(&crate::model::PossibleScript, TextSize)> = None;
        for script in &self.model.possible_scripts {
            let Some(local) = offset.checked_sub(script.offset) else {
                continue;
            };
            let range = script.node.text_range();
            if local > range.end() || best.is_some_and(|(_, len)| len <= range.len()) {
                continue;
            }
            best = Some((script, range.len()));
        }
        match best {
            Some((script, _)) => Tree {
                root: script.node.clone(),
                shift: script.offset,
                holder: self.holder_id(script.offset),
            },
            None => Tree {
                root: self.model.scopes[0].body.clone(),
                shift: TextSize::new(0),
                holder: None,
            },
        }
    }

    /// The scope and namespace for the command at `node`.
    pub(crate) fn command_ctx(&self, tree: &Tree, node: &SyntaxNode) -> Ctx {
        if tree.holder.is_none()
            && let Some(c) = self
                .model
                .command_at(node)
                .and_then(|id| self.model.commands.get(id))
        {
            return Ctx {
                scope: Some(c.scope),
                namespace: c.namespace.clone(),
                dialect: c.dialect,
                shadowed: matches!(c.target, Target::Proc(_)),
            };
        }
        self.holder_ctx(tree, changes_scope(node))
    }

    /// The scope and namespace of the command that holds a possible script.
    fn holder_ctx(&self, tree: &Tree, moved: bool) -> Ctx {
        let holder = tree.holder.and_then(|id| self.model.commands.get(id));
        match holder {
            Some(c) if !moved => Ctx {
                scope: Some(c.scope),
                namespace: c.namespace.clone(),
                dialect: Dialect::Tcl,
                shadowed: false,
            },
            _ => Ctx {
                scope: None,
                namespace: String::new(),
                dialect: Dialect::Tcl,
                shadowed: false,
            },
        }
    }

    /// The scope and namespace of a script with no command of its own.
    fn script_ctx(&self, tree: &Tree, script: &SyntaxNode) -> Ctx {
        if tree.holder.is_some() {
            let moved = script
                .ancestors()
                .filter(|a| a.kind() == SyntaxKind::COMMAND)
                .any(|a| names_scope_changer(&a) || changes_scope(&a));
            return self.holder_ctx(tree, moved);
        }
        if let Some(first) = script.children().find(|n| n.kind() == SyntaxKind::COMMAND) {
            return self.command_ctx(tree, &first);
        }
        let model: &FileModel = self.model;
        let holder = |at: TextSize| self.holder_id(at).and_then(|id| model.commands.get(id));
        if let Some(id) = model.scopes.iter().position(|s| s.body == *script) {
            let namespace = match &model.scopes[id].kind {
                ScopeKind::Global => "::".to_owned(),
                ScopeKind::Namespace(ns) => ns.clone(),
                ScopeKind::Proc(p) => model
                    .procs
                    .get(*p)
                    .and_then(|def| match &def.qualified {
                        // The proc's own namespace, not where `proc` ran.
                        Some(q) => Some(crate::names::namespace_of(q)),
                        None => model.commands.get(def.command).map(|c| c.namespace.clone()),
                    })
                    .unwrap_or_default(),
                ScopeKind::Lambda => holder(script.text_range().start())
                    .map(|c| c.namespace.clone())
                    .unwrap_or_default(),
                ScopeKind::Method { .. } | ScopeKind::Opaque => String::new(),
            };
            return Ctx {
                scope: Some(id),
                namespace,
                dialect: Dialect::Tcl,
                shadowed: false,
            };
        }
        // A script of the holder's own scope: `if` bodies and `[...]`.
        let Some(c) = holder(script.text_range().start()) else {
            return Ctx {
                scope: Some(0),
                namespace: "::".to_owned(),
                dialect: Dialect::Tcl,
                shadowed: false,
            };
        };
        let word = c
            .words
            .iter()
            .position(|w| w.text_range().contains_range(script.text_range()));
        let role = word
            .and_then(|w| c.binding.as_ref()?.roles.get(w))
            .filter(|_| c.target == Target::Signature);
        Ctx {
            scope: Some(c.scope),
            namespace: c.namespace.clone(),
            dialect: crate::shadow::script_dialect(role),
            shadowed: false,
        }
    }

    /// The position `offset` completes at.
    fn spot(&self, offset: TextSize) -> Option<Spot> {
        let tree = self.tree_at(offset);
        let local = offset - tree.shift;
        let text = tree.root.text().to_string();
        let at = usize::from(local);
        if !text.is_char_boundary(at) {
            return None;
        }
        if let Some(start) = variable_start(&text, at)
            && let Some(token) = tree.root.token_at_offset(local).left_biased()
            && token.kind() != SyntaxKind::COMMENT
            && substituting(&token)
        {
            return self.variable_spot(&tree, offset, &token, start, &text[start..at]);
        }
        let script = innermost_script(&tree.root, local);
        let mut touched: Option<SyntaxNode> = None;
        let mut before: Option<SyntaxNode> = None;
        for element in script.children_with_tokens() {
            let range = element.text_range();
            match element.kind() {
                SyntaxKind::COMMENT if range.start() < local && local <= range.end() => {
                    return None;
                }
                SyntaxKind::COMMAND => {
                    if range.contains_inclusive(local) {
                        touched = element.into_node();
                        break;
                    }
                    if range.end() <= local {
                        before = element.into_node();
                    }
                }
                _ => {}
            }
        }
        let empty = TextRange::empty(offset);
        let Some(command) = touched.or_else(|| {
            before.filter(|c| {
                text.get(usize::from(c.text_range().end())..at)
                    .is_some_and(only_blanks)
            })
        }) else {
            return Some(Spot {
                kind: Kind::Command,
                range: empty,
                typed: String::new(),
                ctx: self.script_ctx(&tree, &script),
            });
        };
        self.word_spot(&tree, offset, &command, &text)
    }

    /// The position of the variable name `typed`, which starts at `start` of
    /// the tree's text, in the word or substitution `token` ends.
    fn variable_spot(
        &self,
        tree: &Tree,
        offset: TextSize,
        token: &SyntaxToken,
        start: usize,
        typed: &str,
    ) -> Option<Spot> {
        let ctx = if tree.holder.is_none() {
            self.holder_id(offset).map_or_else(
                || self.holder_ctx(tree, true),
                |id| {
                    let c = &self.model.commands[id];
                    Ctx {
                        scope: Some(c.scope),
                        namespace: c.namespace.clone(),
                        dialect: c.dialect,
                        shadowed: false,
                    }
                },
            )
        } else {
            let command = token
                .parent_ancestors()
                .find(|a| a.kind() == SyntaxKind::COMMAND);
            self.holder_ctx(tree, command.is_some_and(|c| changes_scope(&c)))
        };
        let from = TextSize::try_from(start).ok()? + tree.shift;
        Some(Spot {
            kind: Kind::Variable,
            range: TextRange::new(from, offset),
            typed: typed.to_owned(),
            ctx,
        })
    }

    /// The position in a word of `command`, or in the blanks after it.
    fn word_spot(
        &self,
        tree: &Tree,
        offset: TextSize,
        command: &SyntaxNode,
        text: &str,
    ) -> Option<Spot> {
        let local = offset - tree.shift;
        let at = usize::from(local);
        let empty = TextRange::empty(offset);
        let words = command_words(command);
        let found = words
            .iter()
            .position(|w| w.text_range().contains_inclusive(local));
        let (index, range) = match found {
            Some(i) => {
                let word = &words[i];
                // A word of substitutions or quoted or braced text isn't a
                // name being typed.
                let plain = word.kind() == SyntaxKind::BARE_WORD
                    && word
                        .children_with_tokens()
                        .all(|c| c.kind() == SyntaxKind::TEXT);
                if !plain {
                    return None;
                }
                (
                    i,
                    TextRange::new(word.text_range().start() + tree.shift, offset),
                )
            }
            None => (
                words
                    .iter()
                    .filter(|w| w.text_range().end() <= local)
                    .count(),
                empty,
            ),
        };
        let typed = text[usize::from(range.start() - tree.shift)..at].to_owned();
        let ctx = self.command_ctx(tree, command);
        let kind = if index == 0 {
            Kind::Command
        } else {
            Kind::Word {
                before: words[..index].iter().map(word_shape).collect(),
                command: tree
                    .holder
                    .is_none()
                    .then(|| self.model.command_at(command))
                    .flatten(),
            }
        };
        Some(Spot {
            kind,
            range,
            typed,
            ctx,
        })
    }

    /// What the word after `before`, the words of a command, may be.
    fn word_items(
        &self,
        view: &View<'_>,
        spot: &Spot,
        before: &[WordShape],
        command: Option<usize>,
        offset: TextSize,
        globals: &[String],
    ) -> Vec<Completion> {
        if spot.ctx.shadowed {
            return Vec::new();
        }
        let mut out = Vec::new();
        if before.len() == 1 && !spot.typed.starts_with('-') {
            out.extend(self.method_items(view, command, before));
            out.extend(self.self_items(command, before));
        }
        if other_global(before) {
            out.extend(self.variable_items(view, spot, offset, globals, Names::Global));
        }
        out.extend(self.path_items(view, spot, before, command));
        let Some(next) = self.registry.next_word(spot.ctx.dialect, before) else {
            return out;
        };
        let word = |label: &str, kind, detail: Option<String>, doc: Option<String>| Completion {
            label: label.to_owned(),
            kind,
            detail,
            doc,
            rank: 0,
        };
        if spot.typed.starts_with('-') {
            out.extend(
                next.options
                    .iter()
                    .map(|o| word(o, CompletionKind::Option, None, None)),
            );
            return out;
        }
        out.extend(next.subcommands.iter().map(|s| {
            word(
                &s.name,
                CompletionKind::Subcommand,
                synopsis(s),
                s.summary.clone(),
            )
        }));
        out.extend(
            next.keywords
                .iter()
                .map(|k| word(k, CompletionKind::Keyword, None, None)),
        );
        if let Some(ArgType::Var(_)) = next.arg {
            let command = before
                .first()
                .and_then(|w| w.literal.as_deref())
                .map(|n| n.strip_prefix("::").unwrap_or(n));
            let names = match command {
                Some("global") => Names::Global,
                Some("variable") => Names::Namespace,
                _ => Names::Any,
            };
            out.extend(self.variable_items(view, spot, offset, globals, names));
        }
        out
    }
}

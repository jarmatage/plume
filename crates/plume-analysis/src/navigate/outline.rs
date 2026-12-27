//! Document and workspace symbols.

#[cfg(doc)]
use super::ProcInfo;
use super::param_list;
use std::path::PathBuf;

use plume_syntax::{Dialect, TextRange, split_list};

use crate::model::{Command, Target, value_at};
use crate::paths::list_join;
use crate::{FileModel, Workspace};

/// What kind of symbol an [`Outline`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutlineKind {
    /// A `namespace eval`.
    Namespace,
    /// A `proc`.
    Proc,
    /// A `TclOO` class.
    Class,
    /// A method, or a destructor.
    Method,
    /// A constructor.
    Constructor,
}

/// A namespace or proc of a document, with what it holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outline {
    /// The name as written.
    pub name: String,
    /// What it is.
    pub kind: OutlineKind,
    /// A proc's parameter list as in [`ProcInfo::params`].
    pub detail: Option<String>,
    /// The whole command.
    pub range: TextRange,
    /// The name word.
    pub selection: TextRange,
    /// The symbols inside, in source order.
    pub children: Vec<Outline>,
}

/// A proc, class or method of the workspace's own files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceSymbol {
    /// The qualified name without its leading `::`; a method's own name.
    pub name: String,
    /// What it is.
    pub kind: OutlineKind,
    /// A method's class, by key without its leading `::`.
    pub container: Option<String>,
    /// The file.
    pub path: PathBuf,
    /// The name word.
    pub range: TextRange,
}

/// The namespaces and procs of a file, nested as written.
#[must_use]
pub fn outline(model: &FileModel) -> Vec<Outline> {
    let mut flat: Vec<Outline> = Vec::new();
    for (id, c) in model.commands.iter().enumerate() {
        if c.placement.foreign || c.target != Target::Signature {
            continue;
        }
        let name_of = |i: usize| value_at(&c.shapes, i).map(str::to_owned);
        let range = c.node.text_range();
        if let Some(def) = model.procs.iter().find(|p| p.command == id) {
            let (Some(name), Some(word)) = (def.name.clone(), c.words.get(1)) else {
                continue;
            };
            flat.push(Outline {
                name,
                kind: OutlineKind::Proc,
                detail: param_list(def.params.as_deref()),
                range,
                selection: word.text_range(),
                children: Vec::new(),
            });
        } else if c.name.as_deref().map(|n| n.strip_prefix("::").unwrap_or(n)) == Some("namespace")
            && c.words.len() == 4
            && name_of(1).as_deref() == Some("eval")
            && c.shapes[3].braced
            && !c.shapes[3].expanded
            && let Some(name) = name_of(2)
        {
            flat.push(Outline {
                name,
                kind: OutlineKind::Namespace,
                detail: None,
                range,
                selection: c.words[2].text_range(),
                children: Vec::new(),
            });
        } else {
            flat.extend(class_symbols(model, c));
        }
    }
    nest(flat)
}

/// The definition commands a class symbol holds.
const DEFINITIONS: [&str; 4] = ["method", "forward", "constructor", "destructor"];

/// The symbols of a command that creates or defines a class, or gives it
/// a member: the class (the one-command `oo::define C method m ...` too,
/// with its member after it, of the same range), and a definition of a
/// definition script.
fn class_symbols(model: &FileModel, c: &Command) -> Vec<Outline> {
    let literal = |i: usize| value_at(&c.shapes, i).map(str::to_owned);
    let Some(name) = c.name.as_deref() else {
        return Vec::new();
    };
    let name = name.strip_prefix("::").unwrap_or(name);
    let range = c.node.text_range();
    let mut out = Vec::new();
    let class = match (c.dialect, name) {
        (Dialect::Tcl, "oo::class") if literal(1).as_deref() == Some("create") => Some(2),
        (Dialect::Tcl, "oo::define") => Some(1),
        _ => None,
    };
    let definition = if let Some(at) = class {
        let (Some(class), Some(word)) = (literal(at), c.words.get(at)) else {
            return Vec::new();
        };
        out.push(Outline {
            name: class,
            kind: OutlineKind::Class,
            detail: None,
            range,
            selection: word.text_range(),
            children: Vec::new(),
        });
        // `oo::define C method m ...`.
        (name == "oo::define").then_some(2)
    } else if c.dialect == Dialect::OoDefine && DEFINITIONS.contains(&name) {
        // Only in the script of a class: not in `oo::define C self {...}`.
        let holder = c
            .chain
            .len()
            .checked_sub(2)
            .and_then(|i| model.commands.get(c.chain[i]));
        let in_class_script = holder.is_some_and(|h| {
            let holder_name = h.name.as_deref().map(|n| n.strip_prefix("::").unwrap_or(n));
            (holder_name == Some("oo::class") && h.words.len() == 4)
                || (holder_name == Some("oo::define") && h.words.len() == 3)
        });
        in_class_script.then_some(0)
    } else {
        None
    };
    if let Some(at) = definition
        && let Some(kind) = literal(at).filter(|k| DEFINITIONS.contains(&k.as_str()))
        && let Some(member) = member_symbol(model, c, at, &kind)
    {
        out.push(member);
    }
    out
}

/// The symbol of the definition command `c` whose keyword (`method`,
/// `forward`, `constructor` or `destructor`) is word `at`.
fn member_symbol(model: &FileModel, c: &Command, at: usize, keyword: &str) -> Option<Outline> {
    let literal = |i: usize| value_at(&c.shapes, i).map(str::to_owned);
    let range = c.node.text_range();
    let (name, kind, selection, detail) = match keyword {
        "method" | "forward" => {
            let name = literal(at + 1)?;
            let detail = model
                .classes
                .iter()
                .flat_map(|class| &class.methods)
                .find(|m| m.range == range && !m.forward)
                .and_then(|m| param_list(m.params.as_deref()));
            (
                name,
                OutlineKind::Method,
                c.words.get(at + 1)?.text_range(),
                detail,
            )
        }
        "constructor" => (
            "constructor".to_owned(),
            OutlineKind::Constructor,
            c.words.get(at)?.text_range(),
            literal(at + 1).and_then(|list| parameters(&list)),
        ),
        _ => (
            "destructor".to_owned(),
            OutlineKind::Method,
            c.words.get(at)?.text_range(),
            None,
        ),
    };
    Some(Outline {
        name,
        kind,
        detail,
        range,
        selection,
        children: Vec::new(),
    })
}

/// A parameter list as [`param_list`] writes it, from its text; `None`
/// when it isn't a list of names with optional defaults.
fn parameters(list: &str) -> Option<String> {
    let mut elements = Vec::new();
    for item in split_list(list)? {
        let parts = split_list(&item)?;
        elements.push(match parts.as_slice() {
            [name] => name.clone(),
            [name, default] => list_join(&[name.clone(), default.clone()]),
            _ => return None,
        });
    }
    Some(list_join(&elements))
}

/// `flat`, in source order, as a forest: each symbol is a child of the
/// nearest symbol whose range contains it.
fn nest(flat: Vec<Outline>) -> Vec<Outline> {
    let mut parents: Vec<Option<usize>> = Vec::with_capacity(flat.len());
    let mut stack: Vec<usize> = Vec::new();
    for (i, o) in flat.iter().enumerate() {
        while stack
            .last()
            .is_some_and(|&top| !flat[top].range.contains_range(o.range))
        {
            stack.pop();
        }
        parents.push(stack.last().copied());
        stack.push(i);
    }
    let mut nodes: Vec<Option<Outline>> = flat.into_iter().map(Some).collect();
    let mut roots = Vec::new();
    for i in (0..nodes.len()).rev() {
        let Some(node) = nodes[i].take() else {
            continue;
        };
        match parents[i].and_then(|p| nodes[p].as_mut()) {
            Some(parent) => parent.children.insert(0, node),
            None => roots.push(node),
        }
    }
    roots.reverse();
    roots
}

impl Workspace {
    /// The procs, classes and methods of the workspace's own files that
    /// match `query`: its characters appear in the name in order, ignoring
    /// case. A method matches by its own name, a proc and a class by their
    /// qualified name. In path order, then source order.
    #[must_use]
    pub fn symbols(&self, query: &str) -> Vec<WorkspaceSymbol> {
        self.own_symbols()
            .into_iter()
            .filter(|s| matches_in_order(query.trim_start_matches("::"), &s.name))
            .collect()
    }
}

/// Whether the characters of `query` appear in `name` in order, ignoring
/// case.
fn matches_in_order(query: &str, name: &str) -> bool {
    let mut name = name.chars().flat_map(char::to_lowercase);
    query
        .chars()
        .flat_map(char::to_lowercase)
        .all(|wanted| name.any(|c| c == wanted))
}

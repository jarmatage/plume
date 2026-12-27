//! Parsing with user procs overriding bundled signatures.
//!
//! A file that defines `proc ::try {a} {}` calls its own `try`, whose braced
//! argument is data. Parsing such a file with the bundled signatures would
//! read that argument as a script and report or format it wrongly. So the
//! file is parsed once, its `proc` definitions are collected, and, if any of
//! them shares a name with a bundled command, parsed again with calls of that
//! name classified as plain values.

use std::collections::BTreeSet;

use crate::build::never_run_text;
use crate::names::tail;
use plume_signatures::{BindStatus, Registry, Role};
use plume_syntax::{
    ArgClassifier, ArgKind, Dialect, Parse, SyntaxKind, SyntaxNode, TextSize, WordShape,
    command_words, parse, unescape, word_shape,
};

/// A parsed file and the user procs that override bundled commands in it.
#[derive(Debug, Clone)]
pub struct Parsed {
    /// The syntax tree and its errors.
    pub parse: Parse,
    /// The procs of the file that are named like bundled commands; calls of
    /// these names were parsed as plain values.
    pub shadowed: Shadow,
}

/// The names of the `proc`s of a file that shadow a bundled command.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Shadow {
    /// Last `::`-components, matched by unqualified calls (a proc `a::if`
    /// is the `if` of its namespace).
    pub tails: BTreeSet<String>,
    /// Qualified names without the leading `::`, matched by qualified calls.
    pub full: BTreeSet<String>,
}

impl Shadow {
    /// Whether the file shadows no bundled command.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.tails.is_empty() && self.full.is_empty()
    }
}

/// Whether a call of `name` in a script of `dialect` is a call of a user proc
/// rather than of the bundled command. Only plain Tcl scripts are affected:
/// `TclOO` definition commands (`method`, `variable`, ...) are not procs.
#[must_use]
pub fn is_shadowed(shadow: &Shadow, dialect: Dialect, name: &str) -> bool {
    if dialect != Dialect::Tcl {
        return false;
    }
    let name = strip_colons(name);
    if name.contains("::") {
        shadow.full.contains(name)
    } else {
        shadow.tails.contains(name)
    }
}

/// The registry as a classifier, except that calls of shadowed names are
/// plain values.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Shadowed<'a> {
    pub(crate) registry: &'a Registry,
    pub(crate) shadow: &'a Shadow,
}

impl ArgClassifier for Shadowed<'_> {
    fn classify(&self, dialect: Dialect, words: &[WordShape]) -> Vec<ArgKind> {
        if let Some(name) = words.first().and_then(|w| w.literal.as_deref())
            && is_shadowed(self.shadow, dialect, name)
        {
            return Vec::new();
        }
        self.registry.classify(dialect, words)
    }
}

/// Parse `text` with `registry`; if the file defines a `proc` named like a
/// bundled command, parse again with calls of that name left as data.
#[must_use]
pub fn parse_source(text: &str, registry: &Registry) -> Parsed {
    let first = parse(text, registry);
    let shadow = collect_shadow(&first.syntax_node(), text, registry);
    if shadow.is_empty() {
        return Parsed {
            parse: first,
            shadowed: shadow,
        };
    }
    let second = parse(
        text,
        &Shadowed {
            registry,
            shadow: &shadow,
        },
    );
    Parsed {
        parse: second,
        shadowed: shadow,
    }
}

fn strip_colons(name: &str) -> &str {
    name.strip_prefix("::").unwrap_or(name)
}

/// The `proc` names of the file that share a name with a bundled command.
///
/// Every `proc` command in a plain Tcl script (also inside other procs and
/// `namespace eval` bodies, but not inside `TclOO` definition scripts) whose
/// binding is complete and whose name word is literal counts. For such a
/// name `N` (leading `::` stripped) with last component `T`: `T` joins
/// `tails` if the registry has a command `T`; `N`, when qualified, joins
/// `full` if the registry has `N` or `T`.
///
/// `text` is the text of `root`: only the parts of the tree that can hold a
/// `proc` are walked, since most files have few.
pub(crate) fn collect_shadow(root: &SyntaxNode, text: &str, registry: &Registry) -> Shadow {
    let spelled = proc_spellings(text, root.text_range().start());
    let mut shadow = Shadow::default();
    walk(root, Dialect::Tcl, registry, Some(&spelled), &mut shadow);
    shadow
}

/// [`Parsed::shadowed`] by a walk of the whole tree, which the tests compare it
/// with.
#[must_use]
pub fn shadow_by_full_walk(text: &str, registry: &Registry) -> Shadow {
    let mut shadow = Shadow::default();
    let root = parse(text, registry).syntax_node();
    walk(&root, Dialect::Tcl, registry, None, &mut shadow);
    shadow
}

/// The longest backslash sequence that stands for one letter, in chars:
/// `\U` and eight digits.
const LONGEST_ESCAPE: usize = 10;

/// Where `text`, which starts at `start`, may spell a letter of `proc`, in
/// order: at the word itself, and at each backslash that reads as one of its
/// letters ([`unescape`]). A line continuation reads as a space, so it never
/// spells part of a word. A backslash counts whatever is before it, though
/// the second of `\\` begins no sequence.
fn proc_spellings(text: &str, start: TextSize) -> Vec<TextSize> {
    let spells = |at: usize| {
        let rest = &text[at..];
        let end = rest.char_indices().nth(LONGEST_ESCAPE);
        let escape = &rest[..end.map_or(rest.len(), |(end, _)| end)];
        unescape(escape).starts_with(['p', 'r', 'o', 'c'])
    };
    let mut found: Vec<usize> = text.match_indices("proc").map(|(at, _)| at).collect();
    let escapes = text.match_indices('\\').map(|(at, _)| at);
    found.extend(escapes.filter(|&at| spells(at)));
    found.sort_unstable();
    found
        .into_iter()
        .filter_map(|at| Some(start + TextSize::try_from(at).ok()?))
        .collect()
}

/// Adds the `proc`s under `node` to `shadow`; with `spelled`, those of
/// [`proc_spellings`], leaves out the subtrees that hold none of them.
fn walk(
    node: &SyntaxNode,
    dialect: Dialect,
    registry: &Registry,
    spelled: Option<&[TextSize]>,
    shadow: &mut Shadow,
) {
    if let Some(spelled) = spelled {
        let range = node.text_range();
        let next = spelled.partition_point(|&at| at < range.start());
        if spelled.get(next).is_none_or(|&at| at >= range.end()) {
            return;
        }
    }
    if node.kind() != SyntaxKind::COMMAND {
        for child in node.children() {
            walk(&child, dialect, registry, spelled, shadow);
        }
        return;
    }
    let words = command_words(node);
    let nested: Vec<bool> = words
        .iter()
        .map(|w| w.children().any(|c| c.kind() == SyntaxKind::SCRIPT))
        .collect();
    // Only a command with a nested script, or a `proc` in plain Tcl, needs
    // its binding.
    let is_proc_word = dialect == Dialect::Tcl
        && words.len() >= 2
        && word_shape(&words[0])
            .literal
            .as_deref()
            .is_some_and(|n| strip_colons(n) == "proc");
    let binding = if is_proc_word || nested.contains(&true) {
        let shapes: Vec<WordShape> = words.iter().map(word_shape).collect();
        let binding = registry.bind(dialect, &shapes);
        if is_proc_word
            && let Some(b) = &binding
            && b.status == BindStatus::Complete
            && let Some(name) = &shapes[1].literal
        {
            add_name(shadow, name, registry);
        }
        binding
    } else {
        None
    };
    // Each word's nested script is read in the dialect its role gives it;
    // anything else (command substitutions, ...) is plain Tcl.
    for (i, word) in words.iter().enumerate() {
        // A `proc` in an arm that never runs defines nothing.
        if binding
            .as_ref()
            .and_then(|b| b.roles.get(i))
            .is_some_and(|role| never_run_text(word, role).is_some())
        {
            continue;
        }
        let word_dialect = if nested[i] {
            script_dialect(binding.as_ref().and_then(|b| b.roles.get(i)))
        } else {
            Dialect::Tcl
        };
        walk(word, word_dialect, registry, spelled, shadow);
    }
}

/// The dialect the parser reads a word's nested `SCRIPT` in, given the
/// word's role (mirrors the parser's `reparse_interior`): a `TclOO` definition
/// script is read in its `TclOO` dialect, every other script as plain Tcl.
pub(crate) fn script_dialect(role: Option<&Role>) -> Dialect {
    match role {
        Some(Role::Arg(ty) | Role::OptionValue(ty)) => match plume_signatures::arg_kind(ty) {
            ArgKind::OoDefineScript => Dialect::OoDefine,
            ArgKind::OoObjDefineScript => Dialect::OoObjDefine,
            _ => Dialect::Tcl,
        },
        _ => Dialect::Tcl,
    }
}

fn add_name(shadow: &mut Shadow, name: &str, registry: &Registry) {
    let full = strip_colons(name);
    let tail = tail(full);
    if tail.is_empty() {
        return;
    }
    let tail_shadows = registry.get(tail).is_some();
    if tail_shadows {
        shadow.tails.insert(tail.to_owned());
    }
    if full.contains("::") && (tail_shadows || registry.get(full).is_some()) {
        shadow.full.insert(full.to_owned());
    }
}

//! Static values of path words.
//!
//! [`static_value`] reads a word the way `source` and `package ifneeded`
//! would see it, when everything it needs is known without running the
//! script: the path of the file (`info script`), the variables set once to a
//! static value, and a handful of pure string commands (`file join`,
//! `file dirname`, `file normalize`, `list`). Any other substitution makes the
//! word dynamic and the value `None`, so the caller abstains.

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

use plume_syntax::{SyntaxElement, SyntaxKind, SyntaxNode, command_words, unescape, word_literal};

/// What a word may refer to: the file's own path and the variables known to
/// hold one static value.
#[derive(Debug, Clone)]
pub struct StaticEnv<'a> {
    /// The value of `info script` in this file; `None` when it is unknown.
    pub script: Option<&'a str>,
    /// Variable names (without `$`) and their static values.
    pub vars: &'a BTreeMap<String, String>,
    /// The environment variables whose values the project promises
    /// ([`WorkspaceHost::env`](crate::WorkspaceHost::env)).
    pub env: &'a BTreeMap<String, String>,
    /// The word is read in the global scope, where `$env` is `$::env`.
    pub global: bool,
}

/// How deep `[...]` may nest before a word is given up on as dynamic. The
/// parser bounds nesting already; this keeps the recursion bounded on its own.
const MAX_NESTING: usize = 32;

/// The value of `word`, a `BARE_WORD`, `BRACED_WORD` or `QUOTED_WORD`, when
/// it is static.
///
/// A braced word is its literal. A bare or quoted word is the concatenation
/// of its text and escapes, a `$name` naming a key of `env.vars` (no array
/// index), a `$::env(NAME)` naming a key of `env.env`, and a `[command]` that is exactly one command from the list
/// below with static arguments:
///
/// - `info script` gives `env.script`;
/// - `file join`, `file dirname` and `file normalize` (an absolute path
///   only) work lexically, as Tcl does on Unix;
/// - `list` gives the string of the list ([`list_join`]).
///
/// Anything else, including an expanded word or a path starting with `~`,
/// gives `None`.
#[must_use]
pub fn static_value(word: &SyntaxNode, env: &StaticEnv) -> Option<String> {
    value_of_word(word, env, 0)
}

fn value_of_word(word: &SyntaxNode, env: &StaticEnv, depth: usize) -> Option<String> {
    match word.kind() {
        SyntaxKind::BRACED_WORD => {
            // A braced word whose brace never closes is a syntax error in Tcl.
            let closed = word
                .last_token()
                .is_some_and(|t| t.kind() == SyntaxKind::R_BRACE);
            if closed { word_literal(word) } else { None }
        }
        SyntaxKind::BARE_WORD | SyntaxKind::QUOTED_WORD => {
            let quoted = word.kind() == SyntaxKind::QUOTED_WORD;
            let children: Vec<_> = word.children_with_tokens().collect();
            // The quotes of a quoted word are not part of its value; a quote
            // that never closes is a syntax error in Tcl.
            let parts = if quoted {
                let delimited = children.len() >= 2
                    && children
                        .first()
                        .is_some_and(|c| c.kind() == SyntaxKind::QUOTE)
                    && children
                        .last()
                        .is_some_and(|c| c.kind() == SyntaxKind::QUOTE);
                if !delimited {
                    return None;
                }
                &children[1..children.len() - 1]
            } else {
                &children[..]
            };
            let mut out = String::new();
            for part in parts {
                match part.kind() {
                    SyntaxKind::TEXT => out.push_str(part.as_token()?.text()),
                    SyntaxKind::ESCAPE => out.push_str(&unescape(part.as_token()?.text())),
                    SyntaxKind::VAR_SUBST => out.push_str(&var_value(part.as_node()?, env)?),
                    SyntaxKind::CMD_SUBST => {
                        out.push_str(&command_value(part.as_node()?, env, depth)?);
                    }
                    // `{*}`, stray errors, anything unexpected.
                    _ => return None,
                }
            }
            Some(out)
        }
        _ => None,
    }
}

/// The value of `$name` or `${name}`, or of `$::env(NAME)`; an element of
/// another array, or one whose index isn't plain text, has none.
fn var_value(subst: &SyntaxNode, env: &StaticEnv) -> Option<String> {
    let name = subst
        .children_with_tokens()
        .filter_map(SyntaxElement::into_token)
        .find(|t| t.kind() == SyntaxKind::VAR_NAME)?;
    let name = name.text();
    let index = subst
        .children()
        .find(|c| c.kind() == SyntaxKind::ARRAY_INDEX);
    let (array, element) = if let Some(index) = index {
        (name, index_text(&index)?)
    } else if let Some((array, element)) = name.strip_suffix(')').and_then(|n| n.split_once('(')) {
        // `${::env(NAME)}`.
        (array, element.to_owned())
    } else {
        return env.vars.get(name).cloned();
    };
    let is_env = array == "::env" || (env.global && array == "env");
    env.env.get(&element).filter(|_| is_env).cloned()
}

/// The text of a closed array index that substitutes nothing.
fn index_text(index: &SyntaxNode) -> Option<String> {
    let mut out = String::new();
    let mut closed = false;
    for part in index.children_with_tokens() {
        match part.kind() {
            SyntaxKind::L_PAREN => {}
            SyntaxKind::R_PAREN => closed = true,
            SyntaxKind::TEXT => out.push_str(part.as_token()?.text()),
            _ => return None,
        }
    }
    closed.then_some(out)
}

/// The value of `[command]`, when its script is exactly one command.
fn command_value(subst: &SyntaxNode, env: &StaticEnv, depth: usize) -> Option<String> {
    if depth >= MAX_NESTING {
        return None;
    }
    // An unclosed `[` is a syntax error in Tcl.
    if subst.last_token()?.kind() != SyntaxKind::R_BRACKET {
        return None;
    }
    let script = subst.children().find(|c| c.kind() == SyntaxKind::SCRIPT)?;
    let mut command = None;
    for child in script.children_with_tokens() {
        match child.kind() {
            SyntaxKind::WHITESPACE | SyntaxKind::NEWLINE | SyntaxKind::SEMICOLON => {}
            SyntaxKind::COMMAND if command.is_none() => command = child.into_node(),
            _ => return None,
        }
    }
    let words = command_words(&command?);
    let mut args = Vec::with_capacity(words.len());
    for word in &words {
        args.push(value_of_word(word, env, depth + 1)?);
    }
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args.as_slice() {
        ["info", "script"] => env.script.map(str::to_owned),
        ["file", "join", parts @ ..] if !parts.is_empty() => file_join(parts),
        ["file", "dirname", path] => file_dirname(path),
        ["file", "normalize", path] if path.starts_with('/') => Some(
            normalize_path(Path::new(path))
                .to_string_lossy()
                .into_owned(),
        ),
        ["list", elements @ ..] => {
            let elements: Vec<String> = elements.iter().map(|e| (*e).to_owned()).collect();
            Some(list_join(&elements))
        }
        _ => None,
    }
}

/// The non-empty `/`-separated components of `path`.
fn components_of(path: &str) -> impl Iterator<Item = &str> {
    path.split('/').filter(|c| !c.is_empty())
}

/// `components` joined by `/`, below the root when `absolute`.
fn assemble(absolute: bool, components: &[&str]) -> String {
    let joined = components.join("/");
    if absolute {
        format!("/{joined}")
    } else {
        joined
    }
}

/// `file join` on Unix: an absolute part restarts the path and separators
/// collapse. A part starting with `~` is a home directory to Tcl, which
/// plume does not resolve.
fn file_join(parts: &[&str]) -> Option<String> {
    let mut absolute = false;
    let mut components: Vec<&str> = Vec::new();
    for part in parts {
        if part.starts_with('~') {
            return None;
        }
        if part.starts_with('/') {
            absolute = true;
            components.clear();
        }
        components.extend(components_of(part));
    }
    Some(assemble(absolute, &components))
}

/// `file dirname` on Unix: everything before the last component, `.` when
/// there is none and `/` for a path directly below the root.
fn file_dirname(path: &str) -> Option<String> {
    if path.starts_with('~') {
        return None;
    }
    let absolute = path.starts_with('/');
    let mut components: Vec<&str> = components_of(path).collect();
    components.pop();
    Some(match (absolute, components.is_empty()) {
        (false, true) => ".".to_owned(),
        (absolute, _) => assemble(absolute, &components),
    })
}

/// The string of the list with these elements, as Tcl's `list` and
/// `Tcl_Merge` write it, so that splitting it gives the elements back.
///
/// A plain element stays as it is and an empty one is `{}`. An element
/// that needs quoting goes in braces when they balance and nothing forbids
/// them: whitespace, any of `[$;\`, a leading `{` or `"`, and a leading `#`
/// on the first element (which would otherwise read as a comment). One with
/// only `]` or `"` inside gets just those backslash-escaped. Unbalanced
/// braces, or a backslash that ends the element or precedes a newline,
/// force every special character to be backslash-escaped.
#[must_use]
pub fn list_join(elements: &[String]) -> String {
    let quoted: Vec<String> = elements
        .iter()
        .enumerate()
        .map(|(i, element)| quote_element(element, i == 0))
        .collect();
    quoted.join(" ")
}

/// How Tcl needs `element` written as a list element.
fn quote_element(element: &str, first: bool) -> String {
    if element.is_empty() {
        return "{}".to_owned();
    }
    let mut prefer_braces = match element.chars().next() {
        Some('{' | '"') => true,
        Some('#') => first,
        _ => false,
    };
    let mut prefer_escapes = false;
    let mut forbid_braces = false;
    let mut level = 0i32;
    let mut chars = element.chars();
    while let Some(c) = chars.next() {
        match c {
            '{' => level += 1,
            '}' => {
                level -= 1;
                forbid_braces |= level < 0;
            }
            ']' | '"' => prefer_escapes = true,
            '[' | '$' | ';' | ' ' | '\x0c' | '\n' | '\r' | '\t' | '\x0b' => {
                prefer_braces = true;
            }
            '\\' => {
                prefer_braces = true;
                // A backslash escapes the next char, so a brace after it
                // doesn't count; a final backslash, or one before a newline,
                // can't live inside braces.
                match chars.next() {
                    None | Some('\n') => forbid_braces = true,
                    Some(_) => {}
                }
            }
            _ => {}
        }
    }
    if forbid_braces || level != 0 {
        escape_element(element, first, true)
    } else if prefer_braces {
        format!("{{{element}}}")
    } else if prefer_escapes {
        escape_element(element, first, false)
    } else {
        element.to_owned()
    }
}

/// `element` with its special characters backslash-escaped; braces only
/// when `braces` (they are left alone when they balance).
fn escape_element(element: &str, first: bool, braces: bool) -> String {
    let mut out = String::with_capacity(element.len() + 4);
    if first && element.starts_with('#') {
        out.push('\\');
    }
    for c in element.chars() {
        match c {
            '{' | '}' if !braces => out.push(c),
            '[' | ']' | '{' | '}' | '"' | '\\' | '$' | ';' | ' ' => {
                out.push('\\');
                out.push(c);
            }
            '\x0c' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\x0b' => out.push_str("\\v"),
            _ => out.push(c),
        }
    }
    out
}

/// `path` with `.` dropped and `..` resolved, without touching the file
/// system: `/a/./b/../c` gives `/a/c`. `..` never climbs above `/`, and a
/// relative path stays relative (`a/../../b` gives `../b`; one that cancels
/// out entirely is `.`).
///
/// tclsh 8.6 differs in one corner: `file normalize /./b` gives `//b`, where
/// this gives `/b`, the same file.
#[must_use]
pub fn normalize_path(path: &Path) -> PathBuf {
    let mut absolute = false;
    let mut parts: Vec<&std::ffi::OsStr> = Vec::new();
    for component in path.components() {
        match component {
            Component::RootDir => absolute = true,
            Component::Prefix(_) | Component::CurDir => {}
            Component::ParentDir => match parts.last() {
                Some(last) if *last != ".." => {
                    parts.pop();
                }
                _ if absolute => {}
                _ => parts.push(std::ffi::OsStr::new("..")),
            },
            Component::Normal(name) => parts.push(name),
        }
    }
    let mut out = PathBuf::new();
    if absolute {
        out.push("/");
    }
    out.extend(parts);
    if out.as_os_str().is_empty() {
        out.push(".");
    }
    out
}

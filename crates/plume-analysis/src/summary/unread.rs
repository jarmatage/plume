//! The code of a file that plume can't read, and what it may do.

#[cfg(doc)]
use super::{FileSummary, Indirection};
use plume_signatures::{ArgType, Level, Registry, Role, is_level, level};
use plume_syntax::{Dialect, SyntaxElement, SyntaxKind, SyntaxNode, WordShape};

use crate::model::{Command, FileModel, ScopeKind, Target, value_at};
use crate::names::var_name_parts;
use crate::oo::{gives_define_a_name, may_define_class};
use crate::workspace::{BUNDLED_PACKAGES, KNOWN_PACKAGES};
use crate::writers::GlobalWriters;

/// What [`may_run_unread_code`] reads of a command, the file's own or one
/// of a possible script.
#[derive(Clone, Copy)]
pub(super) struct Invoked<'a> {
    pub(super) words: &'a [SyntaxNode],
    pub(super) shapes: &'a [WordShape],
    /// The registry's command path; empty for no bundled command.
    pub(super) path: &'a [&'a str],
    /// The binding's roles, when a signature binds the command.
    pub(super) roles: Option<&'a [Role]>,
}

/// Whether a command with these shapes, whose command path is `path`, may
/// make a call run code in a frame above its caller's, or run another
/// command than the one it names ([`Indirection::diverts_calls`]).
pub(super) fn diverts_calls(shapes: &[WordShape], path: &[&str]) -> bool {
    // The caller's frame, or the global one.
    let level_ok = |i: usize| {
        matches!(
            value_at(shapes, i).and_then(level),
            Some(Level::Relative(1) | Level::Absolute(0))
        )
    };
    match path {
        ["trace", ..]
        | ["tailcall" | "coroutine" | "yieldto" | "rename"]
        | ["interp", "alias"]
        | ["namespace", "ensemble", ..]
        | ["namespace", "unknown"] => true,
        // `uplevel ?level? arg ...`: one argument is the script; a first
        // word that isn't a level starts the script (level 1); a computed
        // one may be a level.
        ["uplevel"] => {
            shapes.len() > 2
                && match value_at(shapes, 1) {
                    Some(word) => is_level(word) && !level_ok(1),
                    None => true,
                }
        }
        // `upvar ?level? other local ...`: a level is there when the word
        // looks like one or the words are odd in number.
        ["upvar"] => {
            let leveled =
                value_at(shapes, 1).is_some_and(is_level) || shapes.len().is_multiple_of(2);
            leveled && !level_ok(1)
        }
        _ => false,
    }
}

/// The variable that word 0 of `c` is exactly `$v` of.
pub(super) fn receiver_variable(c: &Command) -> Option<String> {
    let subst = c.words.first()?.children().next()?;
    if subst.kind() != SyntaxKind::VAR_SUBST {
        return None;
    }
    let token = subst
        .children_with_tokens()
        .filter_map(SyntaxElement::into_token)
        .find(|t| t.kind() == SyntaxKind::VAR_NAME)?;
    var_name_parts(token.text()).map(|(base, _)| base)
}

/// Whether the receiver `name` of scope `scope` may be written in the file
/// outside that scope, so that its class isn't the one its writes there
/// give it (as `unknown-method` reads it): the scope isn't a
/// global or named namespace scope, or another of the file's `writers`
/// writes it.
pub(super) fn retyped_in_file(
    model: &FileModel,
    writers: &GlobalWriters,
    scope: usize,
    name: &str,
) -> bool {
    let named = match model.scopes.get(scope).map(|s| &s.kind) {
        Some(ScopeKind::Global) => true,
        Some(ScopeKind::Namespace(ns)) => !ns.is_empty(),
        _ => false,
    };
    !named || writers.outside(name, scope)
}

/// Whether a file on its own has code plume can't read that may define
/// methods or declare class variables: what a workspace asks of every
/// visible file, where nothing is known of the files it loads. So a
/// `source`, `load` or `auto_load` counts, and a `package require` of a
/// package plume doesn't know; a call through a computed command name
/// doesn't, unless it has the words of an `oo::define`. An `oo::define` in a
/// script passed to an unknown command counts, and so does a new name for it.
#[must_use]
pub fn runs_unread_code(model: &FileModel, registry: &Registry) -> bool {
    let own = model
        .commands
        .iter()
        .filter(|c| !c.placement.foreign)
        .any(|c| {
            let binding = c.binding.as_ref().filter(|_| c.target == Target::Signature);
            let path: Vec<&str> = c.path.iter().map(String::as_str).collect();
            let command = Invoked {
                words: &c.words,
                shapes: &c.shapes,
                path: &path,
                roles: binding.map(|b| b.roles.as_slice()),
            };
            may_define_unread(c.target == Target::Dynamic, command)
        });
    own || model.possible_commands.iter().any(|c| {
        let path: Vec<&str> = c.path.iter().map(String::as_str).collect();
        let binding = (!path.is_empty())
            .then(|| registry.bind(Dialect::Tcl, &c.shapes))
            .flatten();
        let command = Invoked {
            words: &c.words,
            shapes: &c.shapes,
            path: &path,
            roles: binding.as_ref().map(|b| b.roles.as_slice()),
        };
        path.first() == Some(&"oo::define")
            || may_define_unread(value_at(&c.shapes, 0).is_none(), command)
    })
}

/// [`runs_unread_code`] of one command; `computed` says its name is computed
/// or expanded.
fn may_define_unread(computed: bool, command: Invoked) -> bool {
    let shapes = command.shapes;
    if computed && !shapes.first().is_some_and(|s| s.expanded) {
        return may_define_class(shapes);
    }
    if gives_define_a_name(command.path, shapes) {
        return true;
    }
    let known = |name: &str| BUNDLED_PACKAGES.contains(&name) || KNOWN_PACKAGES.contains(&name);
    match command.path {
        ["source"] => true,
        ["package", "require"] => {
            // `-exact` comes before the name.
            let exact = value_at(shapes, 2) == Some("-exact");
            !value_at(shapes, if exact { 3 } else { 2 }).is_some_and(known)
        }
        _ => may_run_unread_code(computed, command),
    }
}

/// Whether the command may run code plume can't read
/// ([`FileSummary::dynamic_loads`]); `dynamic` says its name is computed or
/// expanded.
pub(super) fn may_run_unread_code(dynamic: bool, command: Invoked) -> bool {
    let Invoked {
        words,
        shapes,
        path,
        roles,
    } = command;
    if dynamic {
        return true;
    }
    let Some(roles) = roles else {
        return false;
    };
    // An ifneeded script runs when its package is required: the graph
    // follows it, or the require finds the entry opaque.
    if path == ["package", "ifneeded"] {
        return false;
    }
    if matches!(
        path,
        ["load" | "auto_load" | "package" | "interp" | "namespace"]
    ) {
        return true;
    }
    // `subst` runs the commands its string holds, unless `-nocommands`
    // says it doesn't or the string is a literal without any.
    if path == ["subst"] {
        let last = shapes.len().saturating_sub(1);
        let no_commands = (1..last).any(|i| value_at(shapes, i) == Some("-nocommands"));
        let plain = value_at(shapes, last).is_some_and(|s| !s.contains('['));
        return last >= 1 && !no_commands && !plain;
    }
    let has_child = |w: &SyntaxNode, kind: SyntaxKind| w.children().any(|n| n.kind() == kind);
    roles.iter().zip(words).any(|(r, w)| match r {
        Role::Arg(ty) | Role::OptionValue(ty) => match ty {
            ArgType::Script(_) => !has_child(w, SyntaxKind::SCRIPT),
            ArgType::Lambda => {
                w.kind() != SyntaxKind::BRACED_WORD
                    || !w.descendants().any(|n| n.kind() == SyntaxKind::SCRIPT)
            }
            _ => false,
        },
        _ => false,
    })
}

/// Whether a command of an ifneeded script runs a script word the parser
/// didn't read as one (`namespace eval ns $body`).
pub(super) fn hides_script(
    registry: &Registry,
    words: &[SyntaxNode],
    shapes: &[WordShape],
) -> bool {
    let Some(binding) = registry.bind(Dialect::Tcl, shapes) else {
        return true;
    };
    let has_child = |w: &SyntaxNode, kind: SyntaxKind| w.children().any(|n| n.kind() == kind);
    binding.roles.iter().zip(words).any(|(r, w)| match r {
        Role::Arg(ty) | Role::OptionValue(ty) => match ty {
            ArgType::Script(_) => !has_child(w, SyntaxKind::SCRIPT),
            ArgType::SwitchArms => !has_child(w, SyntaxKind::ARM_LIST),
            ArgType::Lambda => {
                w.kind() != SyntaxKind::BRACED_WORD
                    || !w.descendants().any(|n| n.kind() == SyntaxKind::SCRIPT)
            }
            _ => false,
        },
        _ => false,
    })
}

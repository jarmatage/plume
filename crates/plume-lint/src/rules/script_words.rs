//! What `dynamic-code` and `unbraced-body` share: which words of a call are
//! scripts that run here, and how each is written.

use plume_analysis::{Command, FileModel, Target};
use plume_signatures::{ArgType, BindStatus, Role, ScriptContext};
use plume_syntax::{SyntaxKind, SyntaxNode};

/// A word that is a script, a lambda, switch arms, or a `TclOO` definition
/// script, in a call plume bound completely.
pub(super) struct ScriptWord<'a> {
    pub word: &'a SyntaxNode,
    pub written: Written,
}

/// How a script word is written.
pub(super) enum Written {
    /// Braced, or a bare word with no substitution.
    Literal,
    /// A bare word that is one `$var` or `[cmd]` and nothing else.
    Single(SyntaxNode),
    /// Quoted, or a bare word with a substitution among other text: the
    /// substitutions happen before the script is read.
    Unbraced,
}

/// The script words of `command`, except those that run at the global level
/// (`after`'s callbacks): those are callbacks, not code that runs here.
pub(super) fn script_words(command: &Command) -> Vec<ScriptWord<'_>> {
    let (Target::Signature, Some(binding)) = (&command.target, &command.binding) else {
        return Vec::new();
    };
    if binding.status != BindStatus::Complete {
        return Vec::new();
    }
    let mut out = Vec::new();
    for (word, role) in command.words.iter().zip(&binding.roles) {
        let (Role::Arg(ty) | Role::OptionValue(ty)) = role else {
            continue;
        };
        let is_script = matches!(
            ty,
            ArgType::Script(
                ScriptContext::Same
                    | ScriptContext::Proc
                    | ScriptContext::Caller
                    | ScriptContext::Namespace
            ) | ArgType::Lambda
                | ArgType::SwitchArms
                | ArgType::OoDefineScript
                | ArgType::OoObjDefineScript
        );
        if is_script {
            out.push(ScriptWord {
                word,
                written: written(word),
            });
        }
    }
    out
}

pub(super) fn written(word: &SyntaxNode) -> Written {
    match word.kind() {
        SyntaxKind::BARE_WORD => {
            let is_subst =
                |n: &SyntaxNode| matches!(n.kind(), SyntaxKind::VAR_SUBST | SyntaxKind::CMD_SUBST);
            let mut substs = word.children().filter(is_subst);
            match (substs.next(), word.children_with_tokens().count()) {
                (None, _) => Written::Literal,
                (Some(only), 1) => Written::Single(only),
                _ => Written::Unbraced,
            }
        }
        SyntaxKind::QUOTED_WORD => Written::Unbraced,
        _ => Written::Literal,
    }
}

/// Whether `subst` is `[list ...]`: a command prefix built with proper
/// quoting.
pub(super) fn is_list_call(model: &FileModel, subst: &SyntaxNode) -> bool {
    if subst.kind() != SyntaxKind::CMD_SUBST {
        return false;
    }
    let Some(script) = subst.children().find(|n| n.kind() == SyntaxKind::SCRIPT) else {
        return false;
    };
    let mut commands = script
        .children()
        .filter(|n| n.kind() == SyntaxKind::COMMAND);
    let inner = commands.next().and_then(|n| model.command_at(&n));
    commands.next().is_none()
        && inner
            .and_then(|id| model.commands[id].name.as_deref())
            .is_some_and(|name| name.strip_prefix("::").unwrap_or(name) == "list")
}

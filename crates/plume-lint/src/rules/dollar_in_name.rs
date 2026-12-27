//! `dollar-in-name`: a position that writes the variable it names, or
//! `upvar`'s local name, holds the value of a variable (`set $x 1`), where
//! the name was likely meant.

use plume_analysis::Target;
use plume_signatures::{ArgType, BindStatus, Role, VarAccess};
use plume_syntax::{SyntaxElement, SyntaxKind, SyntaxNode};

use crate::context::Ctx;

const RULE: &str = "dollar-in-name";

pub(crate) fn run(cx: &mut Ctx) {
    let model = cx.model;
    for command in &model.commands {
        if command.target != Target::Signature {
            continue;
        }
        let Some(binding) = command
            .binding
            .as_ref()
            .filter(|b| b.status == BindStatus::Complete)
        else {
            continue;
        };
        // `upvar`'s variable names are all local names; its other
        // variables are values (`upvar 1 $name v`).
        let upvar = command.path == ["upvar"];
        for (i, (word, role)) in command.words.iter().zip(&binding.roles).enumerate() {
            let (Role::Arg(ArgType::Var(r)) | Role::OptionValue(ArgType::Var(r))) = role else {
                continue;
            };
            // `global $x`, `unset $x` and `info exists $x` take dynamic
            // names on purpose, and so do reads: `[set $x]` is
            // the value of the variable `x` names (`$x` would be `x`'s).
            if !upvar && matches!(r.access, VarAccess::Name | VarAccess::Read) {
                continue;
            }
            // `upvar $v $v` links the caller's variable of the same name.
            if upvar && i > 0 && command.words[i - 1].text() == word.text() {
                continue;
            }
            let Some(name) = sole_substitution(word) else {
                continue;
            };
            let lower = name.to_ascii_lowercase();
            if lower.ends_with("name") || lower.ends_with("var") {
                continue;
            }
            cx.report(
                RULE,
                word.text_range(),
                format!(
                    "\"${name}\" uses the value of {name} as a variable name; did you mean \"{name}\"?"
                ),
                None,
            );
        }
    }
}

/// The variable a bare word reads when it is one `$name` or `${name}` and
/// nothing else (no index, no other text).
fn sole_substitution(word: &SyntaxNode) -> Option<String> {
    if word.kind() != SyntaxKind::BARE_WORD {
        return None;
    }
    let mut parts = word.children_with_tokens();
    let (Some(SyntaxElement::Node(subst)), None) = (parts.next(), parts.next()) else {
        return None;
    };
    if subst.kind() != SyntaxKind::VAR_SUBST
        || subst
            .children()
            .any(|n| n.kind() == SyntaxKind::ARRAY_INDEX)
    {
        return None;
    }
    let name = subst
        .children_with_tokens()
        .filter_map(SyntaxElement::into_token)
        .find(|t| t.kind() == SyntaxKind::VAR_NAME)?;
    let name = name.text();
    (!name.is_empty() && !name.contains('(')).then(|| name.to_owned())
}

//! `suspicious-switch`: `switch` calls that probably don't do what they say.

use plume_analysis::{Command, Target};
use plume_signatures::{ArgType, BindStatus, Role};
use plume_syntax::{SyntaxKind, SyntaxNode, TextRange, word_literal};

use crate::Severity;
use crate::context::Ctx;

const RULE: &str = "suspicious-switch";

pub(crate) fn run(cx: &mut Ctx) {
    let model = cx.model;
    for command in &model.commands {
        let (Target::Signature, Some(binding)) = (&command.target, &command.binding) else {
            continue;
        };
        if command
            .name
            .as_deref()
            .map(|n| n.strip_prefix("::").unwrap_or(n))
            != Some("switch")
            || binding.status != BindStatus::Complete
        {
            continue;
        }
        let Some(string) = binding
            .roles
            .iter()
            .position(|r| *r == Role::Arg(ArgType::Value))
        else {
            continue;
        };
        if let (Some(shape), Some(word)) = (command.shapes.get(string), command.words.get(string))
            && shape.literal.is_some()
        {
            cx.report(
                RULE,
                word.text_range(),
                "switch string is a constant".to_owned(),
                None,
            );
        }
        if let Some(arms) = arms(command, string) {
            check_arms(cx, &arms);
        }
    }
}

/// The patterns and bodies of the call, alternating: the words after the
/// string, or the elements of a literal arm list. `None` when the arms
/// aren't written out.
fn arms(command: &Command, string: usize) -> Option<Vec<SyntaxNode>> {
    let rest = command.words.get(string + 1..)?;
    let [arm_list] = rest else {
        return Some(rest.to_vec());
    };
    list_elements(arm_list)
}

/// The elements of a word that is a literal arm list.
fn list_elements(arm_list: &SyntaxNode) -> Option<Vec<SyntaxNode>> {
    let list = arm_list
        .children()
        .find(|n| n.kind() == SyntaxKind::ARM_LIST)?;
    if list
        .descendants_with_tokens()
        .any(|e| e.kind() == SyntaxKind::ERROR)
    {
        return None;
    }
    Some(
        list.children()
            .filter(|n| {
                matches!(
                    n.kind(),
                    SyntaxKind::BARE_WORD | SyntaxKind::BRACED_WORD | SyntaxKind::QUOTED_WORD
                )
            })
            .collect(),
    )
}

/// The patterns that were meant as comments.
fn comments(arms: &[SyntaxNode]) -> impl Iterator<Item = &SyntaxNode> {
    arms.as_chunks::<2>()
        .0
        .iter()
        .filter(|[pattern, body]| {
            word_literal(pattern).is_some_and(|p| p.starts_with('#'))
                && body.kind() != SyntaxKind::BRACED_WORD
                && word_literal(body).as_deref() != Some("-")
        })
        .map(|[pattern, _]| pattern)
}

/// The last element of the arm list `word`, a pattern without a body when
/// their number is odd; `None` when this rule reports a comment in the list,
/// which is why it is.
pub(super) fn extra_pattern(cx: &Ctx, word: &SyntaxNode) -> Option<TextRange> {
    let elements = list_elements(word).unwrap_or_default();
    if cx.options.rules.reports(RULE, Severity::Warning) && comments(&elements).next().is_some() {
        return None;
    }
    let extra = elements.last().filter(|_| elements.len() % 2 == 1);
    Some(extra.unwrap_or(word).text_range())
}

fn check_arms(cx: &mut Ctx, arms: &[SyntaxNode]) {
    let literal = |word: &SyntaxNode| word_literal(word);
    for pattern in comments(arms) {
        cx.report(
            RULE,
            pattern.text_range(),
            "\"#\" starts a pattern here, not a comment".to_owned(),
            None,
        );
    }
    let pairs: Vec<(&SyntaxNode, &SyntaxNode)> = arms
        .as_chunks::<2>()
        .0
        .iter()
        .map(|[a, b]| (a, b))
        .collect();
    // An odd count is a malformed `switch`: the pairs mean nothing.
    if arms.len() & 1 == 1 {
        return;
    }
    let Some((last_pattern, last_body)) = pairs.last() else {
        return;
    };
    if literal(last_body).as_deref() == Some("-") {
        cx.report(
            RULE,
            last_body.text_range(),
            "last body is \"-\", which falls through to nothing".to_owned(),
            None,
        );
    }
    let has_default = pairs
        .iter()
        .any(|(p, _)| literal(p).as_deref() == Some("default"));
    if literal(last_pattern).as_deref() == Some("others") && !has_default {
        cx.report(
            RULE,
            last_pattern.text_range(),
            "pattern \"others\" is a literal; use \"default\" for the catch-all".to_owned(),
            None,
        );
    }
}

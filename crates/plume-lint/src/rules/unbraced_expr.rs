//! `unbraced-expr`: an expression that isn't braced, so its substitutions
//! happen before it is evaluated (slower, and a second round of
//! substitution for every value).

use plume_analysis::Command;
use plume_signatures::{ArgType, Role};
use plume_syntax::{SyntaxKind, SyntaxNode, TextRange};

use super::expr_nodes::{calls, is_expr_node, outer_substitutions, parse_braced};
use super::expr_syntax::has_bad_operand;
use crate::context::Ctx;
use crate::{Applicability, Edit, Fix};

const RULE: &str = "unbraced-expr";

pub(crate) fn run(cx: &mut Ctx) {
    let model = cx.model;
    for command in &model.commands {
        for group in expression_words(command) {
            if !is_unbraced(&group) {
                continue;
            }
            let range = group[0].text_range();
            let fix = fix(cx, &group);
            cx.report(RULE, range, "expression should be braced".to_owned(), fix);
        }
    }
}

/// The expressions `command` evaluates, each as the words that make it up:
/// all arguments of `expr` (it joins them), each condition of `if`, `while`
/// and `for`.
pub(super) fn expression_words(command: &Command) -> Vec<Vec<&SyntaxNode>> {
    if command.shapes.iter().any(|shape| shape.expanded) {
        return Vec::new();
    }
    if calls(command, "expr") {
        let args: Vec<&SyntaxNode> = command.words.iter().skip(1).collect();
        return if args.is_empty() {
            Vec::new()
        } else {
            vec![args]
        };
    }
    let conditions = ["if", "while", "for"]
        .iter()
        .any(|name| calls(command, name));
    let Some(binding) = command.binding.as_ref().filter(|_| conditions) else {
        return Vec::new();
    };
    command
        .words
        .iter()
        .zip(&binding.roles)
        .filter(|(_, role)| **role == Role::Arg(ArgType::Expr))
        .map(|(word, _)| vec![word])
        .collect()
}

/// Whether the words are an expression that is substituted before it is
/// evaluated: not one braced word, and with a substitution, or (when
/// several words are joined) a braced or quoted word among them.
fn is_unbraced(words: &[&SyntaxNode]) -> bool {
    if let [only] = words
        && only.kind() == SyntaxKind::BRACED_WORD
    {
        return false;
    }
    let has_subst = words.iter().any(|word| {
        word.children()
            .any(|n| matches!(n.kind(), SyntaxKind::VAR_SUBST | SyntaxKind::CMD_SUBST))
    });
    let mixed = words.len() > 1
        && words.iter().any(|word| {
            matches!(
                word.kind(),
                SyntaxKind::BRACED_WORD | SyntaxKind::QUOTED_WORD
            )
        });
    has_subst || mixed
}

/// Brace the words, when the braced expression is provably the same
/// computation: the text has nothing the braces would change, it is an
/// expression that Tcl accepts, and each substitution in it is a whole operand there.
/// A lone substitution (`expr $e`, `if [cond]`) gets no fix: it may hold or
/// make expression text on purpose, which braces would stop evaluating.
fn fix(cx: &Ctx, words: &[&SyntaxNode]) -> Option<Fix> {
    let text = joined_text(cx.text, words)?;
    if text.contains(['{', '}', '\\', '"']) {
        return None;
    }
    let before: Vec<SyntaxNode> = words
        .iter()
        .flat_map(|word| outer_substitutions(word))
        .collect();
    if let [only] = before.as_slice()
        && only.text() == text.trim_matches([' ', '\t'])
    {
        return None;
    }
    let (_parsed, expr) = parse_braced(cx, &text)?;
    let after = outer_substitutions(&expr);
    let same = before.len() == after.len()
        && before.iter().zip(&after).all(|(b, a)| {
            b.text() == a.text() && a.parent().is_some_and(|p| is_expr_node(p.kind()))
        });
    // An error now hidden in the words would only move into the braces.
    if !same || has_bad_operand(expr) {
        return None;
    }
    let range = TextRange::new(
        words.first()?.text_range().start(),
        words.last()?.text_range().end(),
    );
    Some(Fix {
        message: "Brace the expression".to_owned(),
        applicability: Applicability::Unsafe,
        edits: vec![Edit {
            range,
            replacement: format!("{{{text}}}"),
        }],
    })
}

/// The words' source, with only spaces and tabs between them and a quoted
/// word's quotes removed.
pub(super) fn joined_text(text: &str, words: &[&SyntaxNode]) -> Option<String> {
    let mut out = String::new();
    let mut previous_end = None;
    for word in words {
        let range = word.text_range();
        if let Some(end) = previous_end {
            let between = text.get(usize::from(end)..usize::from(range.start()))?;
            if !between.chars().all(|c| c == ' ' || c == '\t') {
                return None;
            }
            out.push_str(between);
        }
        previous_end = Some(range.end());
        let source = text.get(usize::from(range.start())..usize::from(range.end()))?;
        match word.kind() {
            SyntaxKind::BARE_WORD => out.push_str(source),
            SyntaxKind::QUOTED_WORD => {
                out.push_str(source.strip_prefix('"')?.strip_suffix('"')?);
            }
            _ => return None,
        }
    }
    Some(out)
}

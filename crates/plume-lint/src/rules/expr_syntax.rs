//! `expr-syntax`: malformed expressions, and operands that the parser reads
//! and Tcl doesn't: a bare name (`$i < n`), a bad octal number, and a string
//! where an operator needs a number.

use std::collections::HashSet;

use plume_analysis::{Command, FileModel, ScopeId, Target};
use plume_signatures::is_word;
use plume_syntax::{
    SyntaxElement, SyntaxErrorKind, SyntaxKind, SyntaxNode, TextRange, parse, word_literal,
};

use super::expr_nodes::{expr_nodes, function_name, nodes_of};
use super::unbraced_expr::{expression_words, joined_text};
use crate::context::{Claim, Ctx};

const RULE: &str = "expr-syntax";

pub(crate) fn run(cx: &mut Ctx) {
    let parse = &cx.parsed.parse;
    for error in parse.errors() {
        if error.kind == SyntaxErrorKind::Expr {
            cx.report(RULE, error.range, error.message.clone(), None);
        }
    }
    let model = cx.model;
    let mut variables = None;
    for (id, command) in model.commands.iter().enumerate() {
        if command.target != Target::Signature {
            continue;
        }
        let bad: Vec<(TextRange, Bad)> =
            expr_nodes(command).iter().flat_map(bad_operands).collect();
        let unbraced = unbraced_errors(cx, command);
        let claim = Claim::Argument(id);
        for (range, operand) in bad {
            let message = || match operand {
                Bad::Octal(text) => format!("invalid octal number \"{text}\""),
                Bad::Word(text) => {
                    let known = variables
                        .get_or_insert_with(|| variables_of(model))
                        .contains(&(command.scope, text.as_str()));
                    bareword(&text, known)
                }
                Bad::String(operator) => {
                    format!("can't use non-numeric string as operand of \"{operator}\"")
                }
            };
            cx.report_if_sure(&claim, RULE, range, message, None);
        }
        for (range, message) in unbraced {
            cx.report_if_sure(&claim, RULE, range, || message, None);
        }
    }
}

fn bareword(text: &str, variable: bool) -> String {
    if variable {
        format!("invalid bareword \"{text}\"; did you mean \"${text}\"?")
    } else {
        format!("invalid bareword \"{text}\"; a string needs quotes, and a variable a \"$\"")
    }
}

/// An operand that Tcl rejects.
enum Bad {
    /// A number with a leading zero that isn't octal.
    Octal(String),
    /// A word, which an expression can't hold.
    Word(String),
    /// A string where this operator needs a number.
    String(String),
}

/// Whether Tcl rejects an operand of `expr`, an expression that parses.
pub(super) fn has_bad_operand(expr: SyntaxNode) -> bool {
    nodes_of(vec![expr])
        .iter()
        .any(|node| !bad_operands(node).is_empty())
}

/// The operands of the expression node `node` that Tcl rejects.
fn bad_operands(node: &SyntaxNode) -> Vec<(TextRange, Bad)> {
    // The first name of a call is the function's.
    let function = function_name(node).filter(|_| node.kind() == SyntaxKind::FUNC_CALL);
    let mut out: Vec<(TextRange, Bad)> = node
        .children_with_tokens()
        .filter_map(SyntaxElement::into_token)
        .filter_map(|t| {
            let text = t.text().to_owned();
            let bad = match t.kind() {
                SyntaxKind::NUMBER if is_bad_octal(&text) => Bad::Octal(text),
                SyntaxKind::IDENT if function.as_ref() != Some(&t) && !is_value(&text) => {
                    Bad::Word(text)
                }
                _ => return None,
            };
            Some((t.text_range(), bad))
        })
        .collect();
    if let Some(operator) = arithmetic_operator(node) {
        out.extend(
            node.children()
                .filter(|n| matches!(n.kind(), SyntaxKind::QUOTED_WORD | SyntaxKind::BRACED_WORD))
                .filter(|n| word_literal(n).is_some_and(|text| is_word(&text)))
                .map(|n| (n.text_range(), Bad::String(operator.clone()))),
        );
    }
    out
}

/// The operator of `node`, if it is one that takes numbers only.
fn arithmetic_operator(node: &SyntaxNode) -> Option<String> {
    if !matches!(
        node.kind(),
        SyntaxKind::BINARY_EXPR | SyntaxKind::UNARY_EXPR
    ) {
        return None;
    }
    node.children_with_tokens()
        .filter_map(SyntaxElement::into_token)
        .find(|t| t.kind() == SyntaxKind::OP)
        .map(|t| t.text().to_owned())
        .filter(|op| {
            [
                "+", "-", "*", "/", "%", "**", "<<", ">>", "&", "|", "^", "~",
            ]
            .contains(&op.as_str())
        })
}

/// What is wrong with the expressions of `command` that have no braces and
/// nothing to substitute, so that their text is the expression (`expr 1 +`).
fn unbraced_errors(cx: &Ctx, command: &Command) -> Vec<(TextRange, String)> {
    let mut out = Vec::new();
    for words in expression_words(command) {
        let (Some(first), Some(last)) = (words.first(), words.last()) else {
            continue;
        };
        let Some(text) =
            joined_text(cx.text, &words).filter(|t| !t.contains(['$', '[', '\\', '"', '{', '}']))
        else {
            continue;
        };
        let parsed = parse(&format!("expr {{{text}}}"), cx.registry);
        let message = match parsed.errors().first() {
            Some(error) => Some(error.message.clone()),
            None => parsed
                .syntax_node()
                .descendants()
                .find(|n| n.kind() == SyntaxKind::EXPR)
                .and_then(|expr| {
                    nodes_of(vec![expr]).iter().flat_map(bad_operands).find_map(
                        |(_, bad)| match bad {
                            Bad::Octal(text) => Some(format!("invalid octal number \"{text}\"")),
                            Bad::Word(text) => Some(bareword(&text, false)),
                            Bad::String(_) => None,
                        },
                    )
                }),
        };
        if let Some(message) = message {
            let range = TextRange::new(first.text_range().start(), last.text_range().end());
            out.push((range, message));
        }
    }
    out
}

/// Whether Tcl reads the bare `word` as a value: a boolean, which may be cut
/// short while it is the start of one only (`o` is `on`'s and `off`'s), or a
/// special number.
fn is_value(word: &str) -> bool {
    let word = word.to_ascii_lowercase();
    let boolean = ["true", "false", "yes", "no", "on", "off"]
        .iter()
        .any(|b| b.starts_with(&word));
    (boolean && word != "o") || matches!(word.as_str(), "inf" | "infinity" | "nan")
}

/// Every variable that a command names, with its scope.
fn variables_of(model: &FileModel) -> HashSet<(ScopeId, &str)> {
    let events = model.events.iter();
    events.map(|e| (e.scope, e.name.as_str())).collect()
}

/// Whether `number` starts with `0` and has a digit that octal doesn't. Tcl
/// 8.6 takes it for a word, which an expression can't hold; the parser reads
/// it as the number it was meant to be.
fn is_bad_octal(number: &str) -> bool {
    number.starts_with('0')
        && number.bytes().all(|b| b.is_ascii_digit())
        && number.contains(['8', '9'])
}

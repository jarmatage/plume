//! `proc-params`: parameter lists Tcl rejects, and ones that mean something
//! other than they look like.

use plume_signatures::{ArgType, Role};
use plume_syntax::{SyntaxKind, SyntaxNode, TextRange, split_list};

use crate::Severity;
use crate::context::Ctx;

const RULE: &str = "proc-params";

pub(crate) fn run(cx: &mut Ctx) {
    let model = cx.model;
    for command in &model.commands {
        let Some(binding) = &command.binding else {
            continue;
        };
        for (i, role) in binding.roles.iter().enumerate() {
            let (Role::Arg(ty) | Role::OptionValue(ty)) = role else {
                continue;
            };
            let (Some(word), Some(shape)) = (command.words.get(i), command.shapes.get(i)) else {
                continue;
            };
            let Some(literal) = shape.value() else {
                continue;
            };
            let specs = match ty {
                ArgType::ParamList => specs(word, literal),
                ArgType::Lambda => lambda_specs(word, literal),
                _ => continue,
            };
            if let Some(specs) = specs {
                check(cx, &specs);
            }
        }
    }
}

/// One element of a parameter list: its text and where it is.
struct Spec {
    text: String,
    range: TextRange,
}

/// The elements of the parameter list written as `word` (whose value is
/// `literal`), each at its own node when the parser made them, else at the
/// whole word. `None` when the list isn't a valid list.
fn specs(word: &SyntaxNode, literal: &str) -> Option<Vec<Spec>> {
    let items = split_list(literal)?;
    let nodes = list_elements(word).filter(|nodes| nodes.len() == items.len());
    Some(
        items
            .into_iter()
            .enumerate()
            .map(|(k, text)| Spec {
                text,
                range: nodes
                    .as_ref()
                    .map_or_else(|| word.text_range(), |nodes| nodes[k].text_range()),
            })
            .collect(),
    )
}

/// The parameters of an `apply` lambda word: the elements of its element 0.
fn lambda_specs(word: &SyntaxNode, literal: &str) -> Option<Vec<Spec>> {
    let items = split_list(literal)?;
    let first = items.first()?;
    let element = list_elements(word).and_then(|nodes| nodes.into_iter().next());
    specs(element.as_ref().unwrap_or(word), first)
}

/// The word-element children of the `LIST` node under `node`.
fn list_elements(node: &SyntaxNode) -> Option<Vec<SyntaxNode>> {
    let list = node.children().find(|n| n.kind() == SyntaxKind::LIST)?;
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

fn check(cx: &mut Ctx, specs: &[Spec]) {
    let mut seen: Vec<String> = Vec::new();
    let mut has_default = false;
    for (k, spec) in specs.iter().enumerate() {
        // Tcl can't read an element that isn't a list either.
        let Some(fields) = split_list(&spec.text) else {
            continue;
        };
        let name = match fields.as_slice() {
            [] => String::new(),
            [name] | [name, _] => name.clone(),
            _ => {
                error(
                    cx,
                    spec.range,
                    format!("too many fields in argument specifier \"{}\"", spec.text),
                );
                continue;
            }
        };
        if name.is_empty() {
            error(cx, spec.range, "argument with no name".to_owned());
            continue;
        }
        match name_error(&name) {
            Some(NameError::ArrayElement) => {
                error(
                    cx,
                    spec.range,
                    format!("formal parameter \"{name}\" is an array element"),
                );
                continue;
            }
            Some(NameError::NotSimple) => {
                error(
                    cx,
                    spec.range,
                    format!("formal parameter \"{name}\" is not a simple name"),
                );
                continue;
            }
            None => {}
        }
        let last = k + 1 == specs.len();
        let default = fields.len() == 2;
        if name == "args" && !last {
            warn(
                cx,
                spec.range,
                "\"args\" is only special as the last parameter".to_owned(),
            );
        } else if name == "args" && default {
            warn(cx, spec.range, "\"args\" can't have a default".to_owned());
        } else if !default && has_default && name != "args" {
            warn(
                cx,
                spec.range,
                format!("parameter \"{name}\" has no default but follows a parameter with one"),
            );
        }
        if seen.contains(&name) {
            warn(cx, spec.range, format!("duplicate parameter \"{name}\""));
        }
        has_default |= default && name != "args";
        seen.push(name);
    }
}

fn error(cx: &mut Ctx, range: TextRange, message: String) {
    cx.report_with_severity(RULE, Severity::Error, range, message, None);
}

fn warn(cx: &mut Ctx, range: TextRange, message: String) {
    cx.report(RULE, range, message, None);
}

enum NameError {
    ArrayElement,
    NotSimple,
}

/// Why Tcl refuses `name` as a formal parameter: the first of a `(` in a
/// name that ends with `)` and a `::` decides, as in `proc`'s own scan.
fn name_error(name: &str) -> Option<NameError> {
    let ends_with_paren = name.ends_with(')');
    let mut chars = name.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '(' && ends_with_paren {
            return Some(NameError::ArrayElement);
        }
        if c == ':' && chars.peek() == Some(&':') {
            return Some(NameError::NotSimple);
        }
    }
    None
}

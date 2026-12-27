//! The lists, namespaces and params of procs and lambdas.

use plume_syntax::{SyntaxKind, SyntaxNode, TextRange, split_list};

use crate::model::Param;
use crate::names::qualify;

/// The namespace an `apply` lambda body runs in: its element 2, relative
/// to the global namespace, or `::` without one. `""` when the lambda isn't
/// a literal list.
pub(super) fn lambda_namespace(literal: Option<&str>) -> String {
    let Some(items) = literal.and_then(split_list) else {
        return String::new();
    };
    match items.get(2) {
        None => "::".to_owned(),
        Some(ns) => normalize_namespace(&qualify("::", ns)),
    }
}

/// `name` in canonical form: separators of two or more colons count as one,
/// and a trailing separator is dropped (`::a::` is `::a`).
pub(super) fn normalize_namespace(name: &str) -> String {
    let parts: Vec<&str> = name.split("::").filter(|p| !p.is_empty()).collect();
    format!("::{}", parts.join("::"))
}

/// The word-element children of a `LIST` node.
fn list_elements(list: &SyntaxNode) -> Vec<SyntaxNode> {
    list.children()
        .filter(|n| {
            matches!(
                n.kind(),
                SyntaxKind::BARE_WORD | SyntaxKind::BRACED_WORD | SyntaxKind::QUOTED_WORD
            )
        })
        .collect()
}

fn child_list(node: &SyntaxNode) -> Option<SyntaxNode> {
    node.children().find(|n| n.kind() == SyntaxKind::LIST)
}

/// The params of a parameter list whose text is `text`, written at
/// `node` (a word or a list element). Each element of the list is a name
/// or a `{name default}` pair; anything else makes the list invalid
/// (`None`). Each param's range is its name when the tree shows where it is,
/// else `node`'s range.
pub(super) fn parse_params(text: &str, node: &SyntaxNode) -> Option<Vec<Param>> {
    let items = split_list(text)?;
    let elements = child_list(node).map(|l| list_elements(&l));
    let elements = elements.filter(|e| e.len() == items.len());
    items
        .iter()
        .enumerate()
        .map(|(k, item)| {
            let fields = split_list(item)?;
            let (name, default) = match fields.as_slice() {
                [name] => (name.clone(), None),
                [name, default] => (name.clone(), Some(default.clone())),
                _ => return None,
            };
            let range = match &elements {
                Some(elements) => name_range(&elements[k]),
                None => node.text_range(),
            };
            Some(Param {
                name,
                default,
                range,
            })
        })
        .collect()
}

/// Where the name of a param list element is: its first field when the
/// element is a braced pair the parser re-parsed, else the element.
fn name_range(element: &SyntaxNode) -> TextRange {
    child_list(element)
        .and_then(|l| list_elements(&l).into_iter().next())
        .map_or_else(|| element.text_range(), |n| n.text_range())
}

/// The params of an `apply` lambda word: from its element 0.
pub(super) fn lambda_params(word: &SyntaxNode, literal: Option<&str>) -> Option<Vec<Param>> {
    let items = split_list(literal?)?;
    let first = items.first()?;
    let element = child_list(word).and_then(|l| list_elements(&l).into_iter().next());
    parse_params(first, element.as_ref().unwrap_or(word))
}

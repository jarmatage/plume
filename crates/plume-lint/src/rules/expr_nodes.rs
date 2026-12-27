//! What the expression rules share: finding the command an expression
//! belongs to and the expressions of a command, the math functions a script
//! defines, and re-parsing text as a braced expression.

use std::collections::HashSet;

use plume_analysis::{Command, Target, command_facts, tail};
use plume_syntax::{Parse, SyntaxElement, SyntaxKind, SyntaxNode, SyntaxToken, parse};

use crate::context::{Ctx, call_namespace};

/// Whether `kind` is a node of an expression, whose operands are its
/// children.
pub(super) fn is_expr_node(kind: SyntaxKind) -> bool {
    matches!(
        kind,
        SyntaxKind::EXPR
            | SyntaxKind::BINARY_EXPR
            | SyntaxKind::UNARY_EXPR
            | SyntaxKind::TERNARY_EXPR
            | SyntaxKind::PAREN_EXPR
            | SyntaxKind::FUNC_CALL
    )
}

/// The nodes of the braced expressions of `command`, without those of the
/// commands its substitutions run. An expression with a syntax error has
/// none.
pub(super) fn expr_nodes(command: &Command) -> Vec<SyntaxNode> {
    nodes_of(
        command
            .words
            .iter()
            .flat_map(SyntaxNode::children)
            .filter(|n| n.kind() == SyntaxKind::EXPR)
            .collect(),
    )
}

/// The expressions `out` and the nodes in them, as [`expr_nodes`] gives them.
pub(super) fn nodes_of(mut out: Vec<SyntaxNode>) -> Vec<SyntaxNode> {
    let mut at = 0;
    while let Some(node) = out.get(at).cloned() {
        if node
            .children_with_tokens()
            .any(|e| e.kind() == SyntaxKind::ERROR)
        {
            return Vec::new();
        }
        out.extend(node.children().filter(|n| is_expr_node(n.kind())));
        at += 1;
    }
    out
}

/// The name of a `FUNC_CALL`.
pub(super) fn function_name(call: &SyntaxNode) -> Option<SyntaxToken> {
    call.first_child_or_token()
        .and_then(SyntaxElement::into_token)
        .filter(|t| t.kind() == SyntaxKind::IDENT)
}

/// The math functions a file may define, gathered at the first question.
#[derive(Default)]
pub(super) struct Functions {
    /// The last parts of the names of the procs and other commands it
    /// makes. `foo(1)` runs `tcl::mathfunc::foo` in the namespace of the
    /// expression or the global one.
    defined: Option<HashSet<String>>,
}

impl Functions {
    /// Whether the file, or one it sees, may define the function `name`
    /// that an expression of `command` calls.
    pub(super) fn may_define(&mut self, cx: &Ctx, command: &Command, name: &str) -> bool {
        let model = cx.model;
        let defined = self.defined.get_or_insert_with(|| {
            let own = model.procs.iter().filter_map(|p| p.name.as_deref());
            let possible = model
                .possible_commands
                .iter()
                .filter(|c| c.path == ["proc"])
                .filter_map(|c| c.shapes.get(1)?.literal.as_deref());
            let mut names: HashSet<String> =
                own.chain(possible).map(|n| tail(n).to_owned()).collect();
            names.extend(command_facts(model).created);
            names
        });
        let full = format!("tcl::mathfunc::{name}");
        defined.contains(name)
            || cx.computed_command_names()
            || cx.workspace_knows(command, &full)
            || cx
                .context
                .may_be_proc(call_namespace(command, &full), &full)
            || cx.context.may_be_unseen_proc(&full)
            || cx.context.may_be_renamed(&full)
    }
}

/// Whether `command` calls the bundled command `name`, `::name` included.
pub(super) fn calls(command: &Command, name: &str) -> bool {
    command.target == Target::Signature
        && command
            .name
            .as_deref()
            .is_some_and(|written| written.strip_prefix("::").unwrap_or(written) == name)
}

/// Whether the command around `node` is one plume read with a bundled
/// signature. A script that turned out to be data handed to one of the
/// file's procs holds commands that call nothing plume knows.
pub(super) fn in_known_command(cx: &Ctx, node: &SyntaxNode) -> bool {
    node.ancestors()
        .find(|n| n.kind() == SyntaxKind::COMMAND)
        .and_then(|command| cx.model.command_at(&command))
        .is_some_and(|id| cx.model.commands[id].target == Target::Signature)
}

/// `expr {text}`, parsed with the bundled signatures, and its expression.
/// `None` when the text doesn't parse without errors as an expression.
pub(super) fn parse_braced(cx: &Ctx, text: &str) -> Option<(Parse, SyntaxNode)> {
    let parsed = parse(&format!("expr {{{text}}}"), cx.registry);
    if !parsed.errors().is_empty() {
        return None;
    }
    let expr = parsed
        .syntax_node()
        .descendants()
        .find(|n| n.kind() == SyntaxKind::EXPR)?;
    Some((parsed, expr))
}

/// The `VAR_SUBST` and `CMD_SUBST` nodes under `node` that aren't inside
/// another substitution, in source order.
pub(super) fn outer_substitutions(node: &SyntaxNode) -> Vec<SyntaxNode> {
    let is_subst =
        |n: &SyntaxNode| matches!(n.kind(), SyntaxKind::VAR_SUBST | SyntaxKind::CMD_SUBST);
    node.descendants()
        .filter(|n| is_subst(n))
        .filter(|n| {
            !n.ancestors()
                .skip(1)
                .take_while(|a| a != node)
                .any(|a| is_subst(&a))
        })
        .collect()
}

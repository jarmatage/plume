//! How bound roles become the parser's argument kinds, and the trees the
//! parser builds with the registry as its classifier.

mod common;

use common::registry;
use plume_signatures::{ArgType, Registry, ScriptContext, VarAccess, VarRef, arg_kind};
use plume_syntax::{ArgKind, SyntaxKind, SyntaxNode, parse};

fn fixture() -> Registry {
    registry(include_str!("data/handlers.toml"))
}

/// The kinds of the nodes nested directly in each word of the first command,
/// as a compact string like `BARE_WORD (BRACED_WORD EXPR)`.
fn words(src: &str) -> Vec<Vec<SyntaxKind>> {
    let root = parse(src, &fixture()).syntax_node();
    let command = root
        .descendants()
        .find(|n| n.kind() == SyntaxKind::COMMAND)
        .expect("a command");
    command
        .children()
        .map(|w| w.children().map(|c| c.kind()).collect())
        .collect()
}

fn count(root: &SyntaxNode, kind: SyntaxKind) -> usize {
    root.descendants().filter(|n| n.kind() == kind).count()
}

#[test]
fn if_branches_classified() {
    let w = words("if {$x} {puts a} else {puts b}");
    assert_eq!(w[1], [SyntaxKind::EXPR]);
    assert_eq!(w[2], [SyntaxKind::SCRIPT]);
    assert_eq!(w[4], [SyntaxKind::SCRIPT]);
}

#[test]
fn define_body_end_to_end() {
    let root = parse("oo::define C {method m {a} {puts $a}}", &fixture()).syntax_node();
    let outer = root
        .descendants()
        .filter(|n| n.kind() == SyntaxKind::SCRIPT)
        .collect::<Vec<_>>();
    // The file's script, the definition script, and the method body.
    assert_eq!(outer.len(), 3);
    assert!(
        outer[2]
            .ancestors()
            .filter(|n| n.kind() == SyntaxKind::SCRIPT)
            .count()
            >= 3
    );
}

#[test]
fn switch_arms_end_to_end() {
    let root = parse("switch $x {a {puts a}}", &fixture()).syntax_node();
    assert_eq!(count(&root, SyntaxKind::ARM_LIST), 1);
}

#[test]
fn bad_call_not_reparsed() {
    let root = parse("if {$x} {a} elsif {$y} {b}", &fixture()).syntax_node();
    for word in root
        .descendants()
        .filter(|n| n.kind() == SyntaxKind::BRACED_WORD)
    {
        let kinds: Vec<_> = word.children_with_tokens().map(|c| c.kind()).collect();
        assert_eq!(
            kinds,
            [
                SyntaxKind::L_BRACE,
                SyntaxKind::BRACED_TEXT,
                SyntaxKind::R_BRACE
            ],
            "word: {word}"
        );
    }
}

#[test]
fn arg_kind_table() {
    let var = VarRef {
        access: VarAccess::Write,
        creates: true,
    };
    let cases = [
        (ArgType::Value, ArgKind::Value),
        (ArgType::Script(ScriptContext::Same), ArgKind::Script),
        (ArgType::Script(ScriptContext::Global), ArgKind::Script),
        (ArgType::Expr, ArgKind::Expr),
        (ArgType::Var(var), ArgKind::Value),
        (ArgType::VarList(var), ArgKind::List),
        (ArgType::ParamList, ArgKind::ParamList),
        (ArgType::Lambda, ArgKind::Lambda),
        (ArgType::SwitchArms, ArgKind::SwitchArms),
        (ArgType::OoDefineScript, ArgKind::OoDefineScript),
        (ArgType::OoObjDefineScript, ArgKind::OoObjDefineScript),
        (ArgType::PackageName, ArgKind::Value),
        (ArgType::PackageVersion, ArgKind::Value),
    ];
    for (ty, kind) in cases {
        assert_eq!(arg_kind(&ty), kind, "type: {ty:?}");
    }
}

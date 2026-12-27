//! Shared helpers for the plume-signatures integration tests.
//!
//! Each test binary compiles this module separately and uses only some of
//! the helpers, so unused ones must not trip `dead_code` under `-D warnings`.
#![allow(dead_code)]

use std::fmt::Write;

use plume_signatures::{
    ArgType, BindErrorKind, BindStatus, Binding, LiteralKind, Registry, Role, ScriptContext,
};
use plume_syntax::{Dialect, NullClassifier, SyntaxKind, WordShape, parse, word_literal};

/// The words of the first command of `src`, shaped as the parser hands them
/// to a classifier.
pub fn shapes(src: &str) -> Vec<WordShape> {
    let root = parse(src, &NullClassifier).syntax_node();
    let Some(command) = root.descendants().find(|n| n.kind() == SyntaxKind::COMMAND) else {
        return Vec::new();
    };
    command
        .children()
        .filter(|n| {
            matches!(
                n.kind(),
                SyntaxKind::BARE_WORD | SyntaxKind::QUOTED_WORD | SyntaxKind::BRACED_WORD
            )
        })
        .map(|word| WordShape {
            literal: word_literal(&word),
            braced: word.kind() == SyntaxKind::BRACED_WORD,
            expanded: word
                .children_with_tokens()
                .any(|c| c.kind() == SyntaxKind::EXPAND),
        })
        .collect()
}

pub fn registry(toml: &str) -> Registry {
    let mut reg = Registry::empty();
    reg.add_toml(toml, "test.toml")
        .expect("valid test signatures");
    reg
}

pub fn ty(t: &ArgType) -> String {
    let var = |prefix: &str, v: &plume_signatures::VarRef| {
        use plume_signatures::VarAccess::*;
        let access = match v.access {
            Read => "r",
            Write => "w",
            ReadWrite => "rw",
            Name => "n",
        };
        format!("{prefix}:{access}{}", if v.creates { "+" } else { "" })
    };
    match t {
        ArgType::Value => "value".into(),
        ArgType::Literal(kind) => literal(kind).into(),
        ArgType::Keyword(_) => "keyword".into(),
        ArgType::Script(ScriptContext::Same) => "script".into(),
        ArgType::Script(ScriptContext::Global) => "script:global".into(),
        ArgType::Script(ScriptContext::Namespace) => "script:namespace".into(),
        ArgType::Script(ScriptContext::Proc) => "script:proc".into(),
        ArgType::Script(ScriptContext::Caller) => "script:caller".into(),
        ArgType::Expr => "expr".into(),
        ArgType::Var(v) => var("var", v),
        ArgType::VarList(v) => var("varlist", v),
        ArgType::ParamList => "params".into(),
        ArgType::Lambda => "lambda".into(),
        ArgType::SwitchArms => "arms".into(),
        ArgType::OoDefineScript => "oo-define".into(),
        ArgType::OoObjDefineScript => "oo-objdefine".into(),
        ArgType::PackageName => "pkg".into(),
        ArgType::PackageVersion => "pkgver".into(),
        ArgType::DeadScript => "dead-script".into(),
        ArgType::DeadExpr => "dead-expr".into(),
    }
}

fn literal(kind: &LiteralKind) -> &'static str {
    match kind {
        LiteralKind::Integer => "int",
        LiteralKind::Index => "index",
        LiteralKind::IndexList => "indexes",
        LiteralKind::Boolean => "bool",
        LiteralKind::Dict => "dict",
        LiteralKind::EvenList => "even",
        LiteralKind::CharMap => "charmap",
        LiteralKind::Choice(_) => "choice",
        LiteralKind::AccessMode => "mode",
        LiteralKind::CompletionCode => "code",
        LiteralKind::ReturnOptions => "returnopts",
        LiteralKind::ChannelOptions => "chanopts",
        LiteralKind::FormatString => "format",
        LiteralKind::ScanFormat => "scanformat",
        LiteralKind::Regexp => "regexp",
        LiteralKind::Encoding => "encoding",
        LiteralKind::SortList => "sortlist",
    }
}

pub fn render(b: Option<&Binding>) -> String {
    let Some(b) = b else {
        return "unknown".into();
    };
    let out: Vec<String> = b
        .roles
        .iter()
        .map(|r| match r {
            Role::Command => "cmd".into(),
            Role::Subcommand => "sub".into(),
            Role::Keyword => "kw".into(),
            Role::Option => "opt".into(),
            Role::OptionValue(t) => format!("optval:{}", ty(t)),
            Role::EndOfOptions => "--".into(),
            Role::Arg(t) => ty(t),
            Role::Unbound => "?".into(),
        })
        .collect();
    let mut s = out.join(" ");
    match &b.status {
        BindStatus::Complete => {}
        BindStatus::Dynamic => s.push_str(" | dynamic"),
        BindStatus::Error(e) => {
            let kind = match e.kind {
                BindErrorKind::WrongArgs => "wrong-args",
                BindErrorKind::UnknownSubcommand => "unknown-subcommand",
                BindErrorKind::AmbiguousSubcommand => "ambiguous-subcommand",
                BindErrorKind::UnknownOption => "unknown-option",
                BindErrorKind::AmbiguousOption => "ambiguous-option",
                BindErrorKind::MissingOptionValue => "missing-option-value",
                BindErrorKind::MissingOption => "missing-option",
            };
            let word = e.word.map_or("-".to_string(), |w| w.to_string());
            write!(s, " | {kind}@{word}").unwrap();
        }
    }
    s
}

pub fn b(reg: &Registry, src: &str) -> String {
    render(reg.bind(Dialect::Tcl, &shapes(src)).as_ref())
}

/// Like `b`, for a command in a `TclOO` definition script.
pub fn bd(reg: &Registry, dialect: Dialect, src: &str) -> String {
    render(reg.bind(dialect, &shapes(src)).as_ref())
}

//! The registry as the parser's argument classifier.

use plume_syntax::{ArgClassifier, ArgKind, Dialect, WordShape};

use crate::binding::Role;
use crate::model::ArgType;
use crate::registry::Registry;

/// How the parser should read a word of this type. Variable names, package
/// names and the like are plain values to the parser.
#[must_use]
pub fn arg_kind(ty: &ArgType) -> ArgKind {
    match ty {
        ArgType::Script(_) => ArgKind::Script,
        ArgType::Expr => ArgKind::Expr,
        ArgType::VarList(_) => ArgKind::List,
        ArgType::ParamList => ArgKind::ParamList,
        ArgType::Lambda => ArgKind::Lambda,
        ArgType::SwitchArms => ArgKind::SwitchArms,
        ArgType::OoDefineScript => ArgKind::OoDefineScript,
        ArgType::OoObjDefineScript => ArgKind::OoObjDefineScript,
        ArgType::DeadScript => ArgKind::DeadScript,
        ArgType::DeadExpr => ArgKind::DeadExpr,
        ArgType::Value
        | ArgType::Literal(_)
        | ArgType::Keyword(_)
        | ArgType::Var(_)
        | ArgType::PackageName
        | ArgType::PackageVersion => ArgKind::Value,
    }
}

impl ArgClassifier for Registry {
    fn classify(&self, dialect: Dialect, words: &[WordShape]) -> Vec<ArgKind> {
        let Some(binding) = self.bind(dialect, words) else {
            return Vec::new();
        };
        binding
            .roles
            .iter()
            .map(|role| match role {
                Role::Arg(ty) | Role::OptionValue(ty) => arg_kind(ty),
                _ => ArgKind::Value,
            })
            .collect()
    }
}

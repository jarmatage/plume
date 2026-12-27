//! The rule catalog, rule sets, and the table of rule implementations.

mod abbreviated_name;
mod array_scalar_mismatch;
mod brace_in_comment;
mod command_args;
mod command_before_require;
mod comment_continuation;
mod dollar_in_name;
mod dynamic_code;
mod eval_concat;
mod expr_nodes;
mod expr_syntax;
pub(crate) mod flow;
mod line_length;
mod literal_args;
pub(crate) mod methods;
mod misplaced_comment;
mod missing_dollar;
mod misspelled_global;
mod misspelled_proc;
mod misspelled_variable;
pub(crate) mod near_miss;
mod package_not_found;
mod possibly_unset_variable;
mod proc_params;
mod proc_redefined;
mod redefined_builtin;
mod redundant_expr;
mod renames;
mod script_words;
mod source_not_found;
mod string_compare_op;
mod suspicious_switch;
mod syntax_error;
mod trailing_whitespace;
mod unbraced_body;
mod unbraced_expr;
pub(crate) mod unknown_command;
mod unknown_method;
mod unknown_variable;
mod unopened_quote;
mod unused_parameter;
mod unused_variable;
mod var_names;

use crate::Severity;
use crate::context::Ctx;

/// What a rule is, independent of any file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RuleMeta {
    /// The name used in output, `select`, `ignore` and `noqa`.
    pub name: &'static str,
    /// The severity of its findings.
    pub severity: Severity,
    /// The least mode that turns the rule on.
    pub mode: Mode,
    /// The least mode that reports the rule's errors: `mode`, but for a rule
    /// that has warnings too, which that mode leaves out.
    pub error_mode: Mode,
    /// Whether some of its findings come with a fix.
    pub fixable: bool,
}

const fn meta(name: &'static str, severity: Severity, mode: Mode, fixable: bool) -> RuleMeta {
    RuleMeta {
        name,
        severity,
        mode,
        error_mode: mode,
        fixable,
    }
}

impl RuleMeta {
    /// The same rule, whose errors `mode` reports.
    const fn errors_in(self, mode: Mode) -> RuleMeta {
        RuleMeta {
            error_mode: mode,
            ..self
        }
    }
}

use Mode::{Minimal, Standard, Strict};
use Severity::{Error, Warning};

/// Every rule: the catalog in table order, then `unknown-method`.
/// `package-not-found`, `source-not-found` and
/// `command-before-require` read the workspace, so they fire only in
/// [`lint_in`](crate::lint_in) with a file context that isn't standalone.
/// `unknown-method` needs a workspace too: [`lint`](crate::lint) resolves
/// no class.
pub const RULES: &[RuleMeta] = &[
    meta("syntax-error", Error, Minimal, false),
    meta("brace-in-comment", Warning, Standard, false),
    meta("comment-continuation", Warning, Standard, false),
    meta("misplaced-comment", Warning, Standard, false),
    meta("unopened-quote", Warning, Standard, false),
    meta("trailing-whitespace", Warning, Strict, true),
    meta("line-length", Warning, Strict, false),
    meta("command-args", Error, Minimal, false),
    meta("abbreviated-name", Warning, Strict, true),
    meta("unknown-command", Warning, Strict, false).errors_in(Standard),
    meta("misspelled-proc", Warning, Standard, false),
    meta("redefined-builtin", Warning, Standard, false),
    meta("proc-redefined", Warning, Standard, false),
    meta("dynamic-code", Warning, Strict, false),
    meta("unbraced-body", Warning, Standard, false),
    meta("eval-concat", Warning, Standard, false),
    meta("unbraced-expr", Warning, Standard, true),
    meta("redundant-expr", Warning, Standard, true),
    meta("expr-syntax", Error, Minimal, false),
    meta("string-compare-op", Warning, Strict, false),
    meta("suspicious-switch", Warning, Standard, false),
    meta("unknown-variable", Error, Standard, false).errors_in(Minimal),
    meta("possibly-unset-variable", Warning, Strict, false),
    meta("unused-variable", Warning, Standard, false),
    meta("unused-parameter", Warning, Strict, false),
    meta("missing-dollar", Warning, Standard, true),
    meta("dollar-in-name", Warning, Standard, false),
    meta("array-scalar-mismatch", Error, Minimal, false),
    meta("proc-params", Warning, Standard, false).errors_in(Minimal),
    meta("package-not-found", Warning, Minimal, false),
    meta("source-not-found", Warning, Minimal, false),
    meta("command-before-require", Warning, Minimal, false),
    meta("unknown-method", Warning, Minimal, false),
];

/// How much a check looks for. The modes nest: every rule of one is a rule
/// of the next.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Mode {
    /// The mistakes that fail when Tcl runs the code.
    Minimal,
    /// Those, and the rules worth following in any script.
    #[default]
    Standard,
    /// Every rule.
    Strict,
}

impl Mode {
    /// Every mode, in order.
    pub const ALL: [Mode; 3] = [Mode::Minimal, Mode::Standard, Mode::Strict];

    /// The name used in `mode` and `--mode`.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Mode::Minimal => "minimal",
            Mode::Standard => "standard",
            Mode::Strict => "strict",
        }
    }

    /// The mode named `name`.
    #[must_use]
    pub fn parse(name: &str) -> Option<Mode> {
        Mode::ALL.into_iter().find(|mode| mode.name() == name)
    }
}

/// The rule that can't be ignored or suppressed.
pub(crate) const SYNTAX_ERROR: &str = "syntax-error";

/// A rule's implementation.
type Runner = fn(&mut Ctx);

/// The implemented rules, each next to its name.
const RUNNERS: &[(&str, Runner)] = &[
    ("syntax-error", syntax_error::run),
    ("brace-in-comment", brace_in_comment::run),
    ("comment-continuation", comment_continuation::run),
    ("misplaced-comment", misplaced_comment::run),
    ("unopened-quote", unopened_quote::run),
    ("trailing-whitespace", trailing_whitespace::run),
    ("line-length", line_length::run),
    ("command-args", command_args::run),
    ("abbreviated-name", abbreviated_name::run),
    ("unknown-command", unknown_command::run),
    ("misspelled-proc", misspelled_proc::run),
    ("redefined-builtin", redefined_builtin::run),
    ("proc-redefined", proc_redefined::run),
    ("dynamic-code", dynamic_code::run),
    ("unbraced-body", unbraced_body::run),
    ("eval-concat", eval_concat::run),
    ("unbraced-expr", unbraced_expr::run),
    ("redundant-expr", redundant_expr::run),
    ("string-compare-op", string_compare_op::run),
    ("suspicious-switch", suspicious_switch::run),
    ("unknown-variable", unknown_variable::run),
    ("possibly-unset-variable", possibly_unset_variable::run),
    ("unused-variable", unused_variable::run),
    ("unused-parameter", unused_parameter::run),
    ("missing-dollar", missing_dollar::run),
    ("dollar-in-name", dollar_in_name::run),
    ("array-scalar-mismatch", array_scalar_mismatch::run),
    ("proc-params", proc_params::run),
    ("package-not-found", package_not_found::run),
    ("source-not-found", source_not_found::run),
    ("command-before-require", command_before_require::run),
    ("unknown-method", unknown_method::run),
    ("expr-syntax", expr_syntax::run),
];

/// The rule named `name`.
#[must_use]
pub fn rule(name: &str) -> Option<&'static RuleMeta> {
    RULES.iter().find(|r| r.name == name)
}

/// The rules a lint run checks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleSet {
    /// What each rule of [`RULES`] reports, in its order.
    reported: Vec<Reported>,
}

/// What a rule set has of a rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reported {
    Nothing,
    /// The findings that are errors.
    Errors,
    All,
}

impl Reported {
    fn all_if(on: bool) -> Reported {
        if on { Reported::All } else { Reported::Nothing }
    }
}

impl RuleSet {
    /// The rules that are on by default: those of [`Mode::Standard`].
    #[must_use]
    pub fn defaults() -> RuleSet {
        RuleSet::of(Mode::Standard)
    }

    /// The rules of `mode`.
    fn of(mode: Mode) -> RuleSet {
        RuleSet {
            reported: RULES
                .iter()
                .map(|r| match r {
                    _ if r.mode <= mode => Reported::All,
                    _ if r.error_mode <= mode => Reported::Errors,
                    _ => Reported::Nothing,
                })
                .collect(),
        }
    }

    /// The defaults, plus `select`, minus `ignore`: ignoring wins.
    ///
    /// # Errors
    ///
    /// A name that is no rule's, or `syntax-error` in `ignore`.
    pub fn new(select: &[impl AsRef<str>], ignore: &[impl AsRef<str>]) -> Result<RuleSet, String> {
        RuleSet::for_mode(Mode::Standard, select, ignore)
    }

    /// The rules of `mode`, plus `select`, minus `ignore`: ignoring wins.
    ///
    /// # Errors
    ///
    /// As [`RuleSet::new`].
    pub fn for_mode(
        mode: Mode,
        select: &[impl AsRef<str>],
        ignore: &[impl AsRef<str>],
    ) -> Result<RuleSet, String> {
        let mut set = RuleSet::of(mode);
        for (names, on) in [(select_names(select), true), (select_names(ignore), false)] {
            for name in names {
                let i = RULES
                    .iter()
                    .position(|r| r.name == name)
                    .ok_or_else(|| format!("unknown rule \"{name}\""))?;
                if !on && name == SYNTAX_ERROR {
                    return Err(format!("{SYNTAX_ERROR} can't be ignored"));
                }
                set.reported[i] = Reported::all_if(on);
            }
        }
        Ok(set)
    }

    /// Only the rule named `name` (nothing when there is no such rule).
    #[must_use]
    pub fn only(name: &str) -> RuleSet {
        RuleSet {
            reported: RULES
                .iter()
                .map(|r| Reported::all_if(r.name == name))
                .collect(),
        }
    }

    /// Whether the rule named `name` is on, for its errors at least; `false`
    /// when there is no such rule.
    #[must_use]
    pub fn contains(&self, name: &str) -> bool {
        self.of_rule(name) != Reported::Nothing
    }

    /// Whether the findings of `severity` of the rule named `name` are
    /// reported.
    pub(crate) fn reports(&self, name: &str, severity: Severity) -> bool {
        match self.of_rule(name) {
            Reported::Nothing => false,
            Reported::Errors => severity == Severity::Error,
            Reported::All => true,
        }
    }

    fn of_rule(&self, name: &str) -> Reported {
        RULES
            .iter()
            .position(|r| r.name == name)
            .map_or(Reported::Nothing, |i| self.reported[i])
    }
}

fn select_names(names: &[impl AsRef<str>]) -> Vec<&str> {
    names.iter().map(AsRef::as_ref).collect()
}

/// Run every enabled rule, in [`RULES`] order.
pub(crate) fn run(cx: &mut Ctx) {
    for meta in RULES {
        if !cx.options.rules.contains(meta.name) {
            continue;
        }
        if let Some((_, runner)) = RUNNERS.iter().find(|(name, _)| *name == meta.name) {
            runner(cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runners_are_rules_without_duplicates() {
        for (i, (name, _)) in RUNNERS.iter().enumerate() {
            assert!(rule(name).is_some(), "{name} is not in RULES");
            assert!(
                RUNNERS[..i].iter().all(|(other, _)| other != name),
                "{name} appears twice in RUNNERS"
            );
        }
    }
}

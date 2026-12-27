//! The rule catalog, rule sets, and the rules that moved from the parser.

mod common;

use common::{REGISTRY, TCL_SOURCE, findings, findings_with, options_with, token_soup};
use plume_lint::{Mode, RULES, RuleSet, Severity, lint, rule};
use proptest::prelude::*;

#[test]
fn catalog() {
    assert_eq!(RULES.len(), 33);
    let names: Vec<&str> = RULES.iter().map(|r| r.name).collect();
    assert_eq!(
        names,
        [
            "syntax-error",
            "brace-in-comment",
            "comment-continuation",
            "misplaced-comment",
            "unopened-quote",
            "trailing-whitespace",
            "line-length",
            "command-args",
            "abbreviated-name",
            "unknown-command",
            "misspelled-proc",
            "redefined-builtin",
            "proc-redefined",
            "dynamic-code",
            "unbraced-body",
            "eval-concat",
            "unbraced-expr",
            "redundant-expr",
            "expr-syntax",
            "string-compare-op",
            "suspicious-switch",
            "unknown-variable",
            "possibly-unset-variable",
            "unused-variable",
            "unused-parameter",
            "missing-dollar",
            "dollar-in-name",
            "array-scalar-mismatch",
            "proc-params",
            "package-not-found",
            "source-not-found",
            "command-before-require",
            "unknown-method",
        ]
    );
    let unknown_command = rule("unknown-command").unwrap();
    assert_eq!(unknown_command.mode, Mode::Strict);
    assert_eq!(unknown_command.severity, Severity::Warning);
    assert_eq!(unknown_command.error_mode, Mode::Standard);
    let unknown_variable = rule("unknown-variable").unwrap();
    assert_eq!(unknown_variable.mode, Mode::Standard);
    assert_eq!(unknown_variable.error_mode, Mode::Minimal);
    assert_eq!(unknown_variable.severity, Severity::Error);
    assert!(rule("trailing-whitespace").unwrap().fixable);
    assert!(rule("bogus").is_none());
    // The fixable rules, exactly; `modes` lists each mode's.
    let fixable: Vec<&str> = RULES.iter().filter(|r| r.fixable).map(|r| r.name).collect();
    assert_eq!(
        fixable,
        [
            "trailing-whitespace",
            "abbreviated-name",
            "unbraced-expr",
            "redundant-expr",
            "missing-dollar"
        ]
    );
}

#[test]
fn rule_sets() {
    let defaults = RuleSet::defaults();
    assert!(defaults.contains("unused-variable"));
    assert!(!defaults.contains("dynamic-code"));
    let set = RuleSet::new(&["unknown-command"], &["expr-syntax"]).unwrap();
    assert!(set.contains("unknown-command"));
    assert!(!set.contains("expr-syntax"));
    // Ignoring wins over selecting.
    let set = RuleSet::new(&["unknown-command"], &["unknown-command"]).unwrap();
    assert!(!set.contains("unknown-command"));
    assert_eq!(
        RuleSet::new(&["bogus"], &[] as &[&str]),
        Err("unknown rule \"bogus\"".to_owned())
    );
    assert_eq!(
        RuleSet::new(&[] as &[&str], &["bogus"]),
        Err("unknown rule \"bogus\"".to_owned())
    );
    assert_eq!(
        RuleSet::new(&[] as &[&str], &["syntax-error"]),
        Err("syntax-error can't be ignored".to_owned())
    );
    let only = RuleSet::only("line-length");
    assert!(only.contains("line-length"));
    assert!(!only.contains("syntax-error"));
    assert!(!RuleSet::defaults().contains("bogus"));
}

#[test]
fn migrated_syntax_rules() {
    assert_eq!(
        findings("set x {a"),
        ["1:7 syntax-error missing close-brace"]
    );
    assert_eq!(findings("expr {1 +}"), ["1:9 expr-syntax missing operand"]);
    let options = options_with(RuleSet::new(&[] as &[&str], &["expr-syntax"]).unwrap());
    assert_eq!(findings_with("expr {1 +}", &options), [] as [&str; 0]);
    // A list error is a syntax error.
    assert_eq!(
        findings("foreach {{a}b} $l {}"),
        ["1:13 syntax-error list element in braces followed by \"b\" instead of space"]
    );
}

#[test]
fn sorted_by_position() {
    let all = findings("puts [a\nset x {b");
    assert_eq!(all.len(), 2, "{all:?}");
    assert!(all[0].starts_with("1:"));
    assert!(all[1].starts_with("2:"));
}

fn every_rule() -> RuleSet {
    let names: Vec<&str> = RULES.iter().map(|r| r.name).collect();
    RuleSet::new(&names, &[] as &[&str]).unwrap()
}

/// Lint `s` with every rule enabled: as it is, and as a proc and a method
/// body.
fn lint_wrapped(s: &str) {
    let options = options_with(every_rule());
    for src in [
        s.to_owned(),
        format!("proc p {{a}} {{{s}}}"),
        format!("oo::class create C {{method m {{}} {{{s}}}}}"),
    ] {
        let _ = lint(&src, &REGISTRY, &options);
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    /// Linting never panics on arbitrary source, with every rule enabled.
    #[test]
    fn lint_never_panics(s in TCL_SOURCE) {
        lint_wrapped(&s);
    }

    /// The same over sequences of the words the analysis reads specially.
    #[test]
    fn lint_never_panics_on_token_soup(s in token_soup()) {
        lint_wrapped(&s);
    }
}

/// The names of the rules `mode` turns on, in catalog order.
fn rules_of(mode: Mode) -> Vec<&'static str> {
    let none: &[&str] = &[];
    let set = RuleSet::for_mode(mode, none, none).unwrap();
    RULES
        .iter()
        .map(|r| r.name)
        .filter(|name| set.contains(name))
        .collect()
}

#[test]
fn modes() {
    assert_eq!(
        rules_of(Mode::Minimal),
        [
            "syntax-error",
            "command-args",
            "expr-syntax",
            // Its errors only.
            "unknown-variable",
            "array-scalar-mismatch",
            // Its errors only.
            "proc-params",
            "package-not-found",
            "source-not-found",
            "command-before-require",
            "unknown-method",
        ]
    );
    let every: Vec<&str> = RULES.iter().map(|r| r.name).collect();
    // `unknown-command` is there for its errors.
    let strict_only = [
        "trailing-whitespace",
        "line-length",
        "abbreviated-name",
        "dynamic-code",
        "string-compare-op",
        "possibly-unset-variable",
        "unused-parameter",
    ];
    let standard: Vec<&str> = every
        .iter()
        .copied()
        .filter(|name| !strict_only.contains(name))
        .collect();
    assert_eq!(rules_of(Mode::Standard), standard);
    assert_eq!(rules_of(Mode::Strict), every);
    assert!(Mode::Minimal < Mode::Standard && Mode::Standard < Mode::Strict);
    assert_eq!(Mode::default(), Mode::Standard);
    for mode in [Mode::Minimal, Mode::Standard, Mode::Strict] {
        assert_eq!(Mode::parse(mode.name()), Some(mode));
    }
    assert_eq!(Mode::parse("Strict"), None);
    let none: &[&str] = &[];
    assert_eq!(
        RuleSet::defaults(),
        RuleSet::for_mode(Mode::Standard, none, none).unwrap()
    );
    // `select` adds to the mode, and `ignore` wins over both.
    let set = RuleSet::for_mode(
        Mode::Minimal,
        &["line-length", "unbraced-expr"],
        &["unbraced-expr", "command-args"],
    )
    .unwrap();
    assert!(set.contains("line-length"));
    assert!(!set.contains("unbraced-expr"));
    assert!(!set.contains("command-args"));
    assert!(!set.contains("unused-variable"));
}

/// The errors and the warnings of a rule that has both, each from its own
/// mode.
#[test]
fn a_misspelling_is_reported_from_standard() {
    let of = |mode, src: &str| {
        let rules = RuleSet::for_mode(mode, &[] as &[&str], &[] as &[&str]).unwrap();
        let found = lint(src, &REGISTRY, &options_with(rules));
        found
            .iter()
            .map(|d| (d.rule, d.severity))
            .collect::<Vec<_>>()
    };
    let command = "braek\n";
    let variable = "set clock_period 2\nputs $clock_perod\n";
    let error = [("unknown-command", Severity::Error)];
    let warning = [("unknown-variable", Severity::Warning)];
    assert_eq!(of(Mode::Minimal, command), []);
    assert_eq!(of(Mode::Minimal, variable), []);
    for mode in [Mode::Standard, Mode::Strict] {
        assert_eq!(of(mode, command), error);
        assert_eq!(of(mode, variable), warning);
    }
    // A name that is no misspelling, and the certain read of a proc body.
    let other = "my_tool\n";
    assert_eq!(of(Mode::Standard, other), []);
    assert_eq!(
        of(Mode::Strict, other),
        [("unknown-command", Severity::Warning)]
    );
    let certain = "proc p {} {return $x}\n";
    assert_eq!(
        of(Mode::Minimal, certain),
        [("unknown-variable", Severity::Error)]
    );
}

/// `minimal` reports the parameter lists Tcl rejects, and none that only
/// look wrong.
#[test]
fn minimal_reports_only_errors_of_proc_params() {
    let findings_of = |rules: RuleSet, src: &str| findings_with(src, &options_with(rules)).len();
    let of =
        |mode, select: &[&str], ignore: &[&str]| RuleSet::for_mode(mode, select, ignore).unwrap();
    let error = "proc p {{a b c}} {}\n";
    let warning = "proc p {a a} {return $a}\n";
    for (rules, errors, warnings) in [
        (of(Mode::Minimal, &[], &[]), 1, 0),
        (of(Mode::Minimal, &["proc-params"], &[]), 1, 1),
        (of(Mode::Minimal, &[], &["proc-params"]), 0, 0),
        (of(Mode::Standard, &[], &[]), 1, 1),
    ] {
        assert_eq!(findings_of(rules.clone(), error), errors, "{rules:?}");
        assert_eq!(findings_of(rules.clone(), warning), warnings, "{rules:?}");
    }
}

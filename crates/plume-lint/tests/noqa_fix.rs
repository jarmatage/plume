//! `noqa_fix`: where a `noqa` comment that suppresses one finding goes, and
//! where none is offered. Every text here was checked with the built
//! binary (and the multi-line ones with tclsh 8.6) before it was written
//! down.

mod common;

use common::REGISTRY;
use plume_analysis::FileContext;
use plume_lint::{Diagnostic, Fix, LintOptions, RuleSet, lint_in, noqa_fix};
use plume_syntax::LineIndex;

/// The default rules, and three that are off by default.
fn options() -> LintOptions {
    LintOptions {
        rules: RuleSet::new(
            &["abbreviated-name", "unused-parameter", "line-length"],
            &[] as &[&str],
        )
        .unwrap(),
        ..LintOptions::default()
    }
}

fn found(text: &str) -> Vec<Diagnostic> {
    lint_in(text, &REGISTRY, &options(), &FileContext::standalone())
}

/// `text` with the edits of `fix` applied.
fn apply(text: &str, fix: &Fix) -> String {
    let mut out = text.to_owned();
    let mut edits = fix.edits.clone();
    edits.sort_by_key(|e| std::cmp::Reverse(e.range.start()));
    for e in edits {
        out.replace_range(std::ops::Range::<usize>::from(e.range), &e.replacement);
    }
    out
}

/// `(rule, 0-based line, message)` of each finding.
fn summary(text: &str, found: &[Diagnostic]) -> Vec<(&'static str, u32, String)> {
    let index = LineIndex::new(text);
    found
        .iter()
        .map(|d| {
            (
                d.rule,
                index.line_col(d.range.start()).line,
                d.message.clone(),
            )
        })
        .collect()
}

/// The `noqa` fix of the first finding of `rule` in `text`, applied.
#[track_caller]
fn noqa_of(text: &str, rule: &str) -> Option<String> {
    let found = found(text);
    let target = found
        .iter()
        .position(|d| d.rule == rule)
        .unwrap_or_else(|| panic!("no {rule} in {text:?}: {found:?}"));
    let fix = noqa_fix(
        text,
        &REGISTRY,
        &options(),
        &FileContext::standalone(),
        &found,
        target,
    )?;
    assert_eq!(fix.message, format!("Add \"# noqa: {rule}\""));
    Some(apply(text, &fix))
}

/// `(text, the target's rule, the text with the fix applied)`.
const OFFERED: &[(&str, &str, &str)] = &[
    // After a command.
    (
        "set x abc\nset y [string len $x]\nputs $y\n",
        "abbreviated-name",
        "set x abc\nset y [string len $x] ;# noqa: abbreviated-name\nputs $y\n",
    ),
    // Appended to a comment.
    (
        "string len abc ;# why\n",
        "abbreviated-name",
        "string len abc ;# why # noqa: abbreviated-name\n",
    ),
    // Added to a rule list; only the first directive of a comment counts.
    (
        "string len abc ;# noqa: line-length -- why\n",
        "abbreviated-name",
        "string len abc ;# noqa: line-length, abbreviated-name -- why\n",
    ),
    (
        "string len abc ;# noqa: line-length # noqa: unknown-variable\n",
        "abbreviated-name",
        "string len abc ;# noqa: line-length, abbreviated-name # noqa: unknown-variable\n",
    ),
    // A trailing comment after its blanks.
    (
        "string len abc ;# why   \n",
        "abbreviated-name",
        "string len abc ;# why # noqa: abbreviated-name   \n",
    ),
    // On a line of a multi-line body, of a switch arm and of a `[`...`]`.
    (
        "proc f {} {\n    string len abc\n}\n",
        "abbreviated-name",
        "proc f {} {\n    string len abc ;# noqa: abbreviated-name\n}\n",
    ),
    (
        "set x 1\nswitch $x {\n    a {\n        string len abc\n    }\n}\n",
        "abbreviated-name",
        "set x 1\nswitch $x {\n    a {\n        string len abc ;# noqa: abbreviated-name\n    }\n}\n",
    ),
    (
        "set n [\n    string len abc\n]\nputs $n\n",
        "abbreviated-name",
        "set n [\n    string len abc ;# noqa: abbreviated-name\n]\nputs $n\n",
    ),
    // After a one-line `if` at script level.
    (
        "set a 1\nif {$a} {string len abc}\n",
        "abbreviated-name",
        "set a 1\nif {$a} {string len abc} ;# noqa: abbreviated-name\n",
    ),
    // Right after an opening brace, as `plume format` writes it.
    (
        "proc f {a} {\n    return 1\n}\n",
        "unused-parameter",
        "proc f {a} {# noqa: unused-parameter\n    return 1\n}\n",
    ),
    // Right after a `;`.
    (
        "string len abc;\n",
        "abbreviated-name",
        "string len abc;# noqa: abbreviated-name\n",
    ),
    // At the end of a text without a final newline.
    (
        "string len abc",
        "abbreviated-name",
        "string len abc ;# noqa: abbreviated-name",
    ),
    (
        "string len abc ;# why",
        "abbreviated-name",
        "string len abc ;# why # noqa: abbreviated-name",
    ),
];

/// `(text, the target's rule)`.
const REFUSED: &[(&str, &str)] = &[
    // A continuation inside brackets: the comment covers the last line.
    ("set x [string len \\\nabc]\nputs $x\n", "abbreviated-name"),
    // A one-line switch arm: the arm list is no script.
    (
        "set x 1\nswitch $x {\n    a {string len abc}\n}\n",
        "abbreviated-name",
    ),
    // A multi-line braced expression is no script either.
    ("set a 1\nif {$a +\n} {puts x}\n", "expr-syntax"),
    // The comment would make the line too long for `line-length`.
    (
        "set y [string len aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa]\n\
         puts $y\n",
        "abbreviated-name",
    ),
    // Another finding of the rule on the line would go too.
    ("proc f {a b} {return 1}\n", "unused-parameter"),
    ("set x [string len a][string len b]\n", "abbreviated-name"),
    // `plume format` puts each command on a line of its own, and the
    // comment would stay on the last.
    (
        "set a 1; set y [string len abc]; set b 2\n",
        "abbreviated-name",
    ),
    (
        "proc f {} {\n    set a 1; set b [string len x]\n}\n",
        "abbreviated-name",
    ),
    // A syntax error is never suppressed, and a text with one is refused.
    ("set x {\n", "syntax-error"),
    ("string len abc\nset x {\n", "abbreviated-name"),
];

#[test]
fn a_noqa_comment_is_offered_where_it_works() {
    for (text, rule, expected) in OFFERED {
        let fixed = noqa_of(text, rule);
        assert_eq!(fixed.as_deref(), Some(*expected), "{text:?}");
        // The target is gone, and nothing else changed.
        let before = found(text);
        let target = before.iter().position(|d| d.rule == *rule).unwrap();
        let mut kept = summary(text, &before);
        kept.remove(target);
        assert_eq!(summary(expected, &found(expected)), kept, "{text:?}");
    }
}

#[test]
fn a_noqa_comment_is_refused_where_it_cannot_be_shown_to_work() {
    for (text, rule) in REFUSED {
        assert_eq!(noqa_of(text, rule), None, "{text:?}");
    }
}

#[test]
fn no_target_no_fix() {
    let text = "string len abc\n";
    let found = found(text);
    let context = FileContext::standalone();
    assert_eq!(
        noqa_fix(text, &REGISTRY, &options(), &context, &found, found.len()),
        None
    );
    assert_eq!(
        noqa_fix(text, &REGISTRY, &options(), &context, &[], 0),
        None
    );
}

#[test]
fn every_row_has_the_finding_it_names() {
    // A refused row must fail for the reason it gives, not for want of a
    // finding: the line-length row has exactly 89 characters on line 1.
    let long = REFUSED[3].0.lines().next().unwrap();
    assert_eq!(long.chars().count(), 89);
    for (text, rule) in OFFERED
        .iter()
        .map(|(text, rule, _)| (text, rule))
        .chain(REFUSED.iter().map(|(text, rule)| (text, rule)))
    {
        assert!(found(text).iter().any(|d| d.rule == *rule), "{text:?}");
    }
}

//! Idiomatic code that must stay finding-free with the default rules.

mod common;

use common::findings;

#[test]
fn clean_fixture_has_no_findings() {
    let got = findings(include_str!("data/clean.tcl"));
    assert!(got.is_empty(), "{got:#?}");
}

/// The two `noqa` comments of the fixture each hide the one finding they
/// name, which its line can't do without: an unbraced condition with a quote
/// inside a word, and a parameter with a default before one without. No other
/// finding hides behind them.
#[test]
fn clean_fixture_needs_its_noqa_comments() {
    let mut bare = String::new();
    let mut hidden = Vec::new();
    for (at, line) in include_str!("data/clean.tcl").lines().enumerate() {
        let (code, rule) = match line.split_once(" ;# noqa: ") {
            Some((code, rule)) => (code, Some(rule)),
            None => (line, None),
        };
        hidden.extend(rule.map(|rule| format!("{} {rule}", at + 1)));
        bare.push_str(code);
        bare.push('\n');
    }
    assert!(!bare.contains("noqa"));
    assert_eq!(hidden.len(), 2);
    let found: Vec<String> = findings(&bare)
        .iter()
        .map(|f| {
            let mut words = f.split([':', ' ']);
            let line = words.next().unwrap_or_default();
            let rule = words.nth(1).unwrap_or_default();
            format!("{line} {rule}")
        })
        .collect();
    assert_eq!(found, hidden);
}

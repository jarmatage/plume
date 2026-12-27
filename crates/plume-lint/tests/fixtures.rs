//! Real-code fixtures: each `tests/data/findings/NAME.tcl` lints, with the
//! default rules and [`PEDANTIC`], to the snapshot `NAME.findings`
//! (regenerate with `UPDATE_EXPECT=1`). Every finding in a snapshot is a mistake the fixture
//! marks with a `deliberate:` comment, and every such mistake is found.

mod common;

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use common::{findings_with, options_with};
use plume_lint::{Mode, RULES, RuleSet};

/// The rules only `strict` turns on whose mistakes the fixtures make too.
const PEDANTIC: &[&str] = &[
    "trailing-whitespace",
    "line-length",
    "abbreviated-name",
    "dynamic-code",
    "string-compare-op",
];

/// The rules that need a workspace: `lint` checks a file on its own, so
/// they never fire here. The `plume` crate's `workspace_rules_fire` test
/// (`crates/plume/tests/cli_workspace.rs`) checks that each fires in its
/// workspace fixture.
const WORKSPACE_ONLY: &[&str] = &[
    "package-not-found",
    "source-not-found",
    "command-before-require",
    "unknown-method",
];

fn fixtures() -> Vec<PathBuf> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/findings");
    let mut inputs: Vec<PathBuf> = fs::read_dir(&dir)
        .expect("read tests/data/findings")
        .map(|entry| entry.expect("read tests/data/findings entry").path())
        .filter(|path| path.extension().is_some_and(|e| e == "tcl"))
        .collect();
    inputs.sort();
    assert!(!inputs.is_empty(), "no fixtures in {}", dir.display());
    inputs
}

fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// The rule of a rendered finding, `"{line}:{col} {rule} {message}"`.
fn rule_of(finding: &str) -> String {
    finding.split(' ').nth(1).expect("a rule name").to_owned()
}

#[test]
fn fixtures_match_snapshots() {
    let options = options_with(RuleSet::new(PEDANTIC, &[] as &[&str]).expect("the rules"));
    let mut fired = BTreeSet::new();
    for input in fixtures() {
        let mut rendered = String::new();
        for line in findings_with(&read(&input), &options) {
            fired.insert(rule_of(&line));
            rendered.push_str(&line);
            rendered.push('\n');
        }
        expect_test::expect_file![input.with_extension("findings")].assert_eq(&rendered);
    }
    // Every rule that is on by default has a deliberate mistake.
    let silent: Vec<&str> = RULES
        .iter()
        .filter(|r| r.mode <= Mode::Standard && !WORKSPACE_ONLY.contains(&r.name))
        .map(|r| r.name)
        .filter(|name| !fired.contains(*name))
        .collect();
    assert!(
        silent.is_empty(),
        "default rules no snapshot has: {silent:?}"
    );
}

#[test]
fn all_rules_fire_somewhere() {
    let every: Vec<&str> = RULES.iter().map(|r| r.name).collect();
    let options = options_with(RuleSet::new(&every, &[] as &[&str]).expect("every rule"));
    let mut fired = BTreeSet::new();
    for input in fixtures() {
        for line in findings_with(&read(&input), &options) {
            fired.insert(rule_of(&line));
        }
    }
    let silent: Vec<&str> = every
        .iter()
        .copied()
        .filter(|name| !WORKSPACE_ONLY.contains(name) && !fired.contains(*name))
        .collect();
    assert!(silent.is_empty(), "rules no fixture triggers: {silent:?}");
    let early: Vec<&String> = fired
        .iter()
        .filter(|name| WORKSPACE_ONLY.contains(&name.as_str()))
        .collect();
    assert!(
        early.is_empty(),
        "workspace rules fired without a workspace: {early:?}"
    );
}

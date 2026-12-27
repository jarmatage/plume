use std::fmt::Write as _;

use clap::ValueEnum;
use plume_lint::{Applicability, Severity};
use serde::Serialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum OutputFormat {
    /// For people.
    Text,
    /// One line for each finding.
    Concise,
    Json,
}

/// One reported problem. Lines and columns are 1-based.
pub struct Finding {
    pub path: String,
    pub start: (u32, u32),
    pub end: (u32, u32),
    pub rule: &'static str,
    pub severity: Severity,
    pub message: String,
    pub fix: Option<JsonFix>,
}

/// A finding's fix.
pub struct JsonFix {
    pub message: String,
    pub applicability: Applicability,
    pub edits: Vec<FixEdit>,
}

/// One edit of a fix, with 1-based positions.
pub struct FixEdit {
    pub start: (u32, u32),
    pub end: (u32, u32),
    pub replacement: String,
}

#[derive(Serialize)]
struct Pos {
    line: u32,
    column: u32,
}

#[derive(Serialize)]
struct Range {
    start: Pos,
    end: Pos,
}

#[derive(Serialize)]
struct JsonFinding<'a> {
    path: &'a str,
    rule: &'a str,
    severity: &'static str,
    message: &'a str,
    range: Range,
    #[serde(skip_serializing_if = "Option::is_none")]
    fix: Option<JsonFixOut<'a>>,
}

#[derive(Serialize)]
struct JsonFixOut<'a> {
    message: &'a str,
    applicability: &'static str,
    edits: Vec<JsonEdit<'a>>,
}

#[derive(Serialize)]
struct JsonEdit<'a> {
    range: Range,
    replacement: &'a str,
}

fn range(start: (u32, u32), end: (u32, u32)) -> Range {
    Range {
        start: Pos {
            line: start.0,
            column: start.1,
        },
        end: Pos {
            line: end.0,
            column: end.1,
        },
    }
}

fn severity_name(s: Severity) -> &'static str {
    match s {
        Severity::Error => "error",
        Severity::Warning => "warning",
    }
}

fn applicability_name(a: Applicability) -> &'static str {
    match a {
        Applicability::Safe => "safe",
        Applicability::Unsafe => "unsafe",
    }
}

/// One line for each finding, `PATH:LINE:COL: SEVERITY: RULE MESSAGE`, and
/// one that counts them.
pub fn render_concise(findings: &[Finding]) -> String {
    let mut out = String::new();
    for f in findings {
        finding_line(&mut out, f);
    }
    summary_line(&mut out, findings);
    out
}

fn finding_line(out: &mut String, f: &Finding) {
    // Writing to a `String` can't fail.
    let _ = writeln!(
        out,
        "{}:{}:{}: {}: {} {}",
        f.path,
        f.start.0,
        f.start.1,
        severity_name(f.severity),
        f.rule,
        f.message
    );
}

/// How many findings there are, in how many files.
fn summary_line(out: &mut String, findings: &[Finding]) {
    if findings.is_empty() {
        out.push_str("All checks passed.\n");
        return;
    }
    let mut paths: Vec<&str> = findings.iter().map(|f| f.path.as_str()).collect();
    paths.sort_unstable();
    paths.dedup();
    let (n, m) = (findings.len(), paths.len());
    let _ = writeln!(
        out,
        "Found {n} problem{} in {m} file{}.",
        if n == 1 { "" } else { "s" },
        if m == 1 { "" } else { "s" }
    );
}

pub fn render_json(findings: &[Finding]) -> String {
    let items: Vec<JsonFinding> = findings
        .iter()
        .map(|f| JsonFinding {
            path: &f.path,
            rule: f.rule,
            severity: severity_name(f.severity),
            message: &f.message,
            range: range(f.start, f.end),
            fix: f.fix.as_ref().map(|fix| JsonFixOut {
                message: &fix.message,
                applicability: applicability_name(fix.applicability),
                edits: fix
                    .edits
                    .iter()
                    .map(|e| JsonEdit {
                        range: range(e.start, e.end),
                        replacement: &e.replacement,
                    })
                    .collect(),
            }),
        })
        .collect();
    let mut s = serde_json::to_string_pretty(&items).expect("findings serialize");
    s.push('\n');
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_fix_shape() {
        let finding = Finding {
            path: "a.tcl".into(),
            start: (1, 8),
            end: (1, 10),
            rule: "trailing-whitespace",
            severity: Severity::Warning,
            message: "trailing whitespace".into(),
            fix: Some(JsonFix {
                message: "Remove trailing whitespace".into(),
                applicability: Applicability::Safe,
                edits: vec![FixEdit {
                    start: (1, 8),
                    end: (1, 10),
                    replacement: String::new(),
                }],
            }),
        };
        let got: serde_json::Value = serde_json::from_str(&render_json(&[finding])).unwrap();
        let want = serde_json::json!([{
            "path": "a.tcl",
            "rule": "trailing-whitespace",
            "severity": "warning",
            "message": "trailing whitespace",
            "range": {"start": {"line": 1, "column": 8}, "end": {"line": 1, "column": 10}},
            "fix": {
                "message": "Remove trailing whitespace",
                "applicability": "safe",
                "edits": [{
                    "range": {"start": {"line": 1, "column": 8}, "end": {"line": 1, "column": 10}},
                    "replacement": ""
                }]
            }
        }]);
        assert_eq!(got, want);
    }
}

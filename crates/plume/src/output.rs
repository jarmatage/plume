use std::fmt::Write as _;
use std::path::Path;

use clap::ValueEnum;
use plume_analysis::normalize_path;
use plume_lint::{Applicability, Severity};
use plume_syntax::{LineIndex, TextRange};
use serde::Serialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum OutputFormat {
    /// Each finding with its source line, for people.
    Text,
    /// One line for each finding.
    Concise,
    /// Annotations of a pull request, printed in a GitHub Actions workflow.
    Github,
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
    /// The line it starts on, for [`render_text`].
    pub excerpt: Option<Excerpt>,
}

/// A place where a rule found something that it isn't sure of.
pub struct QuietPlace {
    pub path: String,
    pub start: (u32, u32),
    pub rule: &'static str,
    /// What the finding would say.
    pub message: String,
    /// Why it isn't reported.
    pub reason: String,
}

/// The path of a finding in stdin without a name.
const STDIN: &str = "-";

/// The most characters of a line that an [`Excerpt`] shows.
const MAX_LINE: usize = 160;

/// Stands for what is cut from a line.
const CUT: &str = "...";

/// A line of a file, and the marker that goes under it.
pub struct Excerpt {
    line: String,
    marker: String,
}

impl Excerpt {
    /// The line of `text` that `range` starts on, with a `^` under each of its
    /// characters on that line, and at least one. A long line is cut around the
    /// range, and only what is near it is read.
    pub fn new(text: &LineIndex, range: TextRange) -> Excerpt {
        let line = text.line(range.start());
        let from = text.line_start(range.start());
        let start = usize::from(range.start() - from);
        let end = usize::from(range.end() - from).min(line.len());
        let (from, to) = shown(line, start, end);
        let mut text = String::new();
        let mut marker = String::new();
        if from > 0 {
            text.push_str(CUT);
            marker.push_str("   ");
        }
        text.extend(line[from..to].chars().map(printable));
        if to < line.len() {
            text.push_str(CUT);
        }
        // A tab is as wide in the marker as in the line.
        let before = line[from..start].chars();
        marker.extend(before.map(|c| if c == '\t' { '\t' } else { ' ' }));
        let width = line[start..end.clamp(start, to)].chars().count().max(1);
        marker.extend(std::iter::repeat_n('^', width));
        Excerpt { line: text, marker }
    }
}

/// The bytes of `line` that an [`Excerpt`] shows for a range in it: all, or as
/// much before the range as after it, where both are there.
fn shown(line: &str, start: usize, end: usize) -> (usize, usize) {
    // The byte offset of the character `count` after or before the one at `at`.
    let after = |at: usize, count: usize| {
        let nth = line[at..].char_indices().nth(count);
        nth.map_or(line.len(), |(i, _)| at + i)
    };
    let before = |at: usize, count: usize| match count {
        0 => at,
        _ => line[..at]
            .char_indices()
            .rev()
            .nth(count - 1)
            .map_or(0, |(i, _)| i),
    };
    if after(0, MAX_LINE) == line.len() {
        return (0, line.len());
    }
    let most = MAX_LINE - 2 * CUT.len();
    let width = line[start..end].chars().take(most).count().max(1);
    let from = before(start, (most - width) / 2).min(before(line.len(), most));
    (from, after(from, most))
}

/// `c`, or U+FFFD for a control character other than a tab: a file can't send
/// escape codes to the terminal.
fn printable(c: char) -> char {
    if c.is_control() && c != '\t' {
        char::REPLACEMENT_CHARACTER
    } else {
        c
    }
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

/// What `plume check --format format` prints for `findings`, whose paths are
/// relative to `cwd`.
pub fn render(format: OutputFormat, findings: &[Finding], cwd: &Path) -> String {
    match format {
        OutputFormat::Text => render_text(findings),
        OutputFormat::Concise => render_concise(findings),
        OutputFormat::Github => render_github(findings, cwd),
        OutputFormat::Json => render_json(findings),
    }
}

/// The line of [`render_concise`] for each finding, over the source line with
/// the range marked.
fn render_text(findings: &[Finding]) -> String {
    let mut out = String::new();
    for f in findings {
        let mut line = String::new();
        finding_line(&mut line, f);
        // A usage message may have several lines.
        out.extend(
            line.chars()
                .map(|c| if c == '\n' { c } else { printable(c) }),
        );
        let Some(Excerpt { line, marker }) = &f.excerpt else {
            continue;
        };
        let number = f.start.0.to_string();
        let gutter = " ".repeat(number.len());
        let space = if line.is_empty() { "" } else { " " };
        let _ = writeln!(
            out,
            "{gutter} |\n{number} |{space}{line}\n{gutter} | {marker}"
        );
    }
    summary_line(&mut out, findings);
    out
}

/// One line for each finding, `PATH:LINE:COL: SEVERITY: RULE MESSAGE`, and
/// one that counts them.
fn render_concise(findings: &[Finding]) -> String {
    let mut out = String::new();
    for f in findings {
        let mut line = String::new();
        finding_line(&mut line, f);
        // A usage message may have several lines.
        let line = line.trim_end().replace('\n', "\\n");
        out.extend(line.chars().map(printable));
        out.push('\n');
    }
    summary_line(&mut out, findings);
    out
}

/// One line for each place where a rule stayed quiet,
/// `PATH:LINE:COL: quiet: RULE MESSAGE (REASON)`.
pub fn render_quiet(places: &[QuietPlace]) -> String {
    let mut out = String::new();
    for q in places {
        let line = format!(
            "{}:{}:{}: quiet: {} {} ({})",
            q.path, q.start.0, q.start.1, q.rule, q.message, q.reason
        );
        // A usage message may have several lines.
        let line = line.replace('\n', "\\n");
        out.extend(line.chars().map(printable));
        out.push('\n');
    }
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

/// A workflow command of GitHub Actions for each finding, which shows it at its
/// line in a pull request. The path is absolute: a runner looks for a relative
/// one at the root of the repository, wherever plume runs.
fn render_github(findings: &[Finding], cwd: &Path) -> String {
    let mut out = String::new();
    for f in findings {
        let (start, end) = (f.start, f.end);
        let _ = write!(out, "::{} ", severity_name(f.severity));
        if f.path != STDIN {
            let path = normalize_path(&cwd.join(&f.path));
            let _ = write!(out, "file={},", github_property(&path.to_string_lossy()));
        }
        let _ = write!(out, "line={},endLine={},", start.0, end.0);
        // GitHub takes columns only for a range on one line.
        if start.0 == end.0 {
            let _ = write!(out, "col={},endColumn={},", start.1, end.1);
        }
        let _ = writeln!(
            out,
            "title={}::{}",
            github_property(&format!("plume ({})", f.rule)),
            github_data(&f.message)
        );
    }
    out
}

/// `text` as the message of a workflow command, which ends at the line's end.
fn github_data(text: &str) -> String {
    text.replace('%', "%25")
        .replace('\r', "%0D")
        .replace('\n', "%0A")
}

/// `text` as the value of a property of a workflow command.
fn github_property(text: &str) -> String {
    github_data(text).replace(':', "%3A").replace(',', "%2C")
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

fn render_json(findings: &[Finding]) -> String {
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
            excerpt: None,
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

    fn excerpt_of(text: &str, start: usize, end: usize) -> Excerpt {
        use plume_syntax::TextSize;
        let at = |offset| TextSize::try_from(offset).unwrap();
        Excerpt::new(&LineIndex::new(text), TextRange::new(at(start), at(end)))
    }

    #[track_caller]
    fn excerpt(text: &str, range: (usize, usize), want: &str, marker: &str) {
        let got = excerpt_of(text, range.0, range.1);
        assert_eq!((got.line.as_str(), got.marker.as_str()), (want, marker));
    }

    #[test]
    fn excerpts() {
        excerpt("a\nputs $x\nb", (7, 9), "puts $x", "     ^^");
        // Over several lines, an empty range, the end of a line.
        excerpt("if {a {\nb}\n", (3, 10), "if {a {", "   ^^^^");
        excerpt("puts", (2, 2), "puts", "  ^");
        excerpt("puts\n", (4, 5), "puts", "    ^");
        excerpt("puts\n", (5, 5), "", "^");
        excerpt("", (0, 0), "", "^");
        // Tabs, other control characters, wide ones.
        excerpt("\tputs\t$x", (6, 8), "\tputs\t$x", "\t    \t^^");
        excerpt("a\u{1b}[31m\u{7f}b", (1, 2), "a\u{fffd}[31m\u{fffd}b", " ^");
        excerpt("é😀 $x", (7, 9), "é😀 $x", "   ^^");
    }

    #[test]
    fn long_lines_are_cut_around_the_range() {
        let line = |n: usize| "0123456789".repeat(n);
        let shown = |line: &str, start, end| {
            let Excerpt { line, marker } = excerpt_of(line, start, end);
            assert!(line.chars().count() <= MAX_LINE, "{line}");
            let marked: String = line
                .chars()
                .zip(marker.chars())
                .filter(|(_, m)| *m == '^')
                .map(|(c, _)| c)
                .collect();
            (line.starts_with(CUT), line.ends_with(CUT), marked)
        };
        let of = |a: bool, b: bool, marked: &str| (a, b, marked.to_owned());
        assert_eq!(shown(&line(16), 3, 5), of(false, false, "34"));
        assert_eq!(shown(&line(17), 3, 5), of(false, true, "34"));
        assert_eq!(shown(&line(50), 253, 255), of(true, true, "34"));
        assert_eq!(shown(&line(17), 168, 170), of(true, false, "89"));
        assert_eq!(shown(&"é".repeat(500), 500, 504), of(true, true, "éé"));
        // The end of the line, and a range longer than what is shown.
        assert_eq!(excerpt_of(&line(17), 170, 170).marker.len(), 158);
        let (before, after, marked) = shown(&line(50), 100, 400);
        assert!(before && after);
        assert_eq!(marked, line(16)[..154]);
    }

    #[test]
    fn github_escapes() {
        let finding = |path: &str, end, message: &str| Finding {
            path: path.into(),
            start: (2, 3),
            end,
            rule: "command-args",
            severity: Severity::Error,
            message: message.into(),
            fix: None,
            excerpt: None,
        };
        let got = render_github(
            &[
                finding("./a,b:c%.tcl", (2, 5), "50%: a, b\r\nor c"),
                finding("/abs/a.tcl", (4, 1), "%0A"),
                finding("-", (2, 3), "m"),
            ],
            Path::new("/repo/flow"),
        );
        assert_eq!(
            got,
            "::error file=/repo/flow/a%2Cb%3Ac%25.tcl,line=2,endLine=2,col=3,endColumn=5,\
             title=plume (command-args)::50%25: a, b%0D%0Aor c\n\
             ::error file=/abs/a.tcl,line=2,endLine=4,title=plume (command-args)::%250A\n\
             ::error line=2,endLine=2,col=3,endColumn=3,title=plume (command-args)::m\n"
        );
    }
}

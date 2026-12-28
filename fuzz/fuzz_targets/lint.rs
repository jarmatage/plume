//! Any bytes, decoded and normalized as `plume check` does, and split into
//! up to three files of a workspace at lines holding only `#--`: building the
//! workspace and linting each file with every rule on returns, and every
//! finding and fix has a line and column. Asking why the rules stay quiet gives
//! the same findings. A text a workspace build may leave
//! without a summary has nothing that links.
#![no_main]

use std::collections::BTreeMap;
use std::hint::black_box;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};

use libfuzzer_sys::fuzz_target;
use plume_analysis::testing::{MemoryHost, may_link, summarize};
use plume_analysis::{Workspace, WorkspaceOptions, analyze, parse_source};
use plume_lint::{Diagnostic, LintOptions, Mode, RuleSet, explain_in, lint, lint_in};
use plume_signatures::Registry;
use plume_syntax::{LineIndex, normalize_line_endings, split_bom};

/// The files of a workspace, in the order of the input's parts: two scripts
/// that can `source` each other, and a package index.
const PATHS: [&str; 3] = ["/w/a.tcl", "/w/b.tcl", "/w/pkgIndex.tcl"];

static REGISTRY: LazyLock<Arc<Registry>> = LazyLock::new(|| Arc::new(Registry::bundled()));

static OPTIONS: LazyLock<LintOptions> = LazyLock::new(|| {
    let none: [&str; 0] = [];
    LintOptions {
        rules: RuleSet::for_mode(Mode::Strict, &none, &none).expect("no rule names to reject"),
        ..LintOptions::default()
    }
});

/// `text` cut at its first lines that hold only `#--`, one part for each of
/// [`PATHS`] at most; the lines cut at belong to no part.
fn split(text: &str) -> Vec<String> {
    let mut parts = vec![String::new()];
    for line in text.split_inclusive('\n') {
        if parts.len() < PATHS.len() && line.strip_suffix('\n').unwrap_or(line) == "#--" {
            parts.push(String::new());
        } else if let Some(part) = parts.last_mut() {
            part.push_str(line);
        }
    }
    parts
}

fn assert_unlinked(path: &str, text: &str) {
    if may_link(text) {
        return;
    }
    let parsed = parse_source(text, &REGISTRY);
    let model = analyze(&parsed, &REGISTRY);
    let summary = summarize(
        Path::new(path),
        &parsed,
        &model,
        &REGISTRY,
        &BTreeMap::new(),
    );
    assert!(!summary.links(), "a text that may not link does");
}

fn locate(text: &str, findings: Vec<Diagnostic>) {
    let index = LineIndex::new(text);
    for finding in findings {
        let edits = finding.fix.iter().flat_map(|fix| &fix.edits);
        for range in std::iter::once(finding.range).chain(edits.map(|edit| edit.range)) {
            black_box((index.line_col(range.start()), index.line_col(range.end())));
        }
    }
}

fuzz_target!(|data: &[u8]| {
    let text = String::from_utf8_lossy(data);
    let (_, text) = split_bom(&text);
    let text = normalize_line_endings(text);
    let parts = split(&text);
    let files: Vec<(&str, &str)> = PATHS
        .into_iter()
        .zip(parts.iter().map(String::as_str))
        .collect();
    let mut host = MemoryHost::sharing(&files, Arc::clone(&REGISTRY));
    let paths: Vec<PathBuf> = files.iter().map(|&(path, _)| PathBuf::from(path)).collect();
    let options = WorkspaceOptions {
        roots: vec![PathBuf::from("/w")],
        ..WorkspaceOptions::default()
    };
    let workspace = Workspace::build(&mut host, &paths, &options);
    for &(path, text) in &files {
        assert_unlinked(path, text);
        let context = workspace.context(Path::new(path));
        let findings = lint_in(text, &REGISTRY, &OPTIONS, &context);
        let explained = explain_in(text, &REGISTRY, &OPTIONS, &context);
        assert_eq!(findings, explained.findings, "the reasons change a finding");
        locate(text, findings);
    }
    // A text checked on its own, as stdin is, has a context of its own.
    if let &[(_, text)] = &files[..] {
        locate(text, lint(text, &REGISTRY, &OPTIONS));
    }
});

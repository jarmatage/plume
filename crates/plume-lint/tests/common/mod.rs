//! Shared helpers for the plume-lint integration tests: lint a source text
//! with the bundled registry and render the findings as
//! `"{line}:{col} …"` with 1-based lines and char columns.
//!
//! Each test binary compiles this module separately and uses only some of
//! the helpers, so unused ones must not trip `dead_code` under `-D warnings`.
#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use plume_analysis::testing::MemoryHost;
use plume_analysis::{Analyzed, Workspace, WorkspaceOptions};
use plume_lint::{Diagnostic, LintOptions, RuleSet, lint, lint_analyzed};
use plume_signatures::Registry;
use plume_syntax::{LineIndex, TextSize};
use proptest::prelude::*;

pub static REGISTRY: LazyLock<Registry> = LazyLock::new(Registry::bundled);

/// The proptest strategy for arbitrary Tcl-ish source text (from
/// `crates/plume-syntax/tests/common/mod.rs`).
pub const TCL_SOURCE: &str =
    r#"(?:[ a-z0-9A-FUxé😀$\\\[\]{}"\;#\n\r\t\x0b\x0c()*:]|\{\*\}|\$\{){0,300}"#;

/// The default options with `rules` instead of the default rule set.
pub fn options_with(rules: RuleSet) -> LintOptions {
    LintOptions {
        rules,
        ..LintOptions::default()
    }
}

/// `line:col` (1-based, chars) of a byte offset of `src`.
pub fn position(src: &str, offset: TextSize) -> String {
    let p = LineIndex::new(src).line_col(offset);
    format!("{}:{}", p.line + 1, p.col + 1)
}

/// The findings of `src` with `options`.
pub fn diagnostics(src: &str, options: &LintOptions) -> Vec<Diagnostic> {
    lint(src, &REGISTRY, options)
}

/// The findings of `rule` alone, as `"{line}:{col} {message}"`.
pub fn rule_findings(src: &str, rule: &str) -> Vec<String> {
    rule_findings_with(src, rule, LintOptions::default())
}

/// [`rule_findings`] with other options (only `rule` is enabled).
pub fn rule_findings_with(src: &str, rule: &str, options: LintOptions) -> Vec<String> {
    let options = LintOptions {
        rules: RuleSet::only(rule),
        ..options
    };
    diagnostics(src, &options)
        .iter()
        .map(|d| format!("{} {}", position(src, d.range.start()), d.message))
        .collect()
}

/// The findings of `rule` alone in the file `checked` of a workspace: a
/// [`MemoryHost`] holds every `(path, text)` of `files`, the files under
/// `/w/` are the workspace files with root `/w` (others, under `/ext`,
/// `/opt`, ..., are reached only through package paths, `auto_path` or a
/// `source`), and `checked` is linted with its file context, rendered as
/// [`rule_findings`] does.
///
/// The workspace is built three times: in full, for `checked` alone and for
/// all of its files, which both leave out files that can't link; all must give
/// the same findings.
pub fn ws_findings(files: &[(&str, &str)], checked: &str, rule: &str) -> Vec<String> {
    ws_findings_with(files, checked, rule, &[], LintOptions::default())
}

/// [`ws_findings`] with `package_paths` and other options (only `rule` is
/// enabled).
pub fn ws_findings_with(
    files: &[(&str, &str)],
    checked: &str,
    rule: &str,
    package_paths: &[&str],
    options: LintOptions,
) -> Vec<String> {
    let workspace_files: Vec<PathBuf> = files
        .iter()
        .filter(|(path, _)| path.starts_with("/w/"))
        .map(|(path, _)| PathBuf::from(path))
        .collect();
    let src = files.iter().find(|(path, _)| *path == checked).map_or_else(
        || panic!("{checked} is not one of the files"),
        |(_, text)| *text,
    );
    let options = LintOptions {
        rules: RuleSet::only(rule),
        ..options
    };
    let findings = |deferring: Option<Vec<PathBuf>>| -> Vec<String> {
        let workspace = Workspace::build(
            &mut MemoryHost::new(files),
            &workspace_files,
            &WorkspaceOptions {
                roots: vec![PathBuf::from("/w")],
                package_paths: package_paths.iter().map(PathBuf::from).collect(),
                checked: deferring,
                jobs: None,
                ignored: Vec::new(),
                unlisted: false,
            },
        );
        let file = Analyzed::new(src, &REGISTRY);
        let context = workspace.context_of(Path::new(checked), &file);
        lint_analyzed(src, &file, &REGISTRY, &options, &context)
            .iter()
            .map(|d| format!("{} {}", position(src, d.range.start()), d.message))
            .collect()
    };
    let full = findings(None);
    for deferring in [vec![PathBuf::from(checked)], workspace_files.clone()] {
        assert_eq!(
            findings(Some(deferring)),
            full,
            "deferring changed the findings of {checked}"
        );
    }
    full
}

/// The findings of the default rule set, as `"{line}:{col} {rule} {message}"`.
pub fn findings(src: &str) -> Vec<String> {
    findings_with(src, &LintOptions::default())
}

/// [`findings`] with other options.
pub fn findings_with(src: &str, options: &LintOptions) -> Vec<String> {
    diagnostics(src, options)
        .iter()
        .map(|d| {
            format!(
                "{} {} {}",
                position(src, d.range.start()),
                d.rule,
                d.message
            )
        })
        .collect()
}

/// For each finding of `rule` that has a fix, the whole text with that fix
/// applied.
pub fn fixed(src: &str, rule: &str) -> Vec<String> {
    diagnostics(src, &options_with(RuleSet::only(rule)))
        .into_iter()
        .filter_map(|d| d.fix)
        .map(|fix| {
            let mut text = src.to_owned();
            let mut edits = fix.edits;
            edits.sort_by_key(|e| std::cmp::Reverse(e.range.start()));
            for e in edits {
                text.replace_range(
                    usize::from(e.range.start())..usize::from(e.range.end()),
                    &e.replacement,
                );
            }
            text
        })
        .collect()
}

pub type Files = &'static [(&'static str, &'static str)];

pub const FOO_INDEX: &str = "package ifneeded foo 1.0 [list source [file join $dir foo.tcl]]\n";
const CALLER: &str = "source [file join [file dirname [info script]] b.tcl]\nf 1\n";
const CLASS_USER: &str =
    "source [file join [file dirname [info script]] c.tcl]\nset o [C new]\n$o run 1\n";

/// The changes a workspace may see between two builds, as `(what changes,
/// before, after)`: the files under `/w/` are the workspace files (root
/// `/w`), and `/pkgs` is the package path.
pub const ROWS: &[(&str, Files, Files)] = &[
    (
        "nothing",
        &[("/w/a.tcl", CALLER), ("/w/b.tcl", "proc f {x y} {}\n")],
        &[("/w/a.tcl", CALLER), ("/w/b.tcl", "proc f {x y} {}\n")],
    ),
    (
        "the parameters of a proc in a sourced file",
        &[("/w/a.tcl", CALLER), ("/w/b.tcl", "proc f {x} {}\n")],
        &[("/w/a.tcl", CALLER), ("/w/b.tcl", "proc f {x y} {}\n")],
    ),
    (
        "the caller, not the file it sources",
        &[("/w/a.tcl", CALLER), ("/w/b.tcl", "proc f {x} {}\n")],
        &[
            (
                "/w/a.tcl",
                "source [file join [file dirname [info script]] b.tcl]\nf 1 2\n",
            ),
            ("/w/b.tcl", "proc f {x} {}\n"),
        ],
    ),
    (
        "a sourced file is deleted",
        &[("/w/a.tcl", CALLER), ("/w/b.tcl", "proc f {x} {}\n")],
        &[("/w/a.tcl", CALLER)],
    ),
    (
        "a sourced file appears",
        &[("/w/a.tcl", CALLER)],
        &[("/w/a.tcl", CALLER), ("/w/b.tcl", "proc f {x y} {}\n")],
    ),
    (
        "a package appears in the workspace",
        &[("/w/a.tcl", "package require foo\nfoo::f 1\n")],
        &[
            ("/w/a.tcl", "package require foo\nfoo::f 1\n"),
            ("/w/foo/pkgIndex.tcl", FOO_INDEX),
            ("/w/foo/foo.tcl", "proc foo::f {} {}\n"),
        ],
    ),
    (
        "a file of a package on the package path",
        &[
            ("/w/a.tcl", "package require foo\nfoo::f 1\n"),
            ("/pkgs/foo/pkgIndex.tcl", FOO_INDEX),
            ("/pkgs/foo/foo.tcl", "proc foo::f {x} {}\n"),
        ],
        &[
            ("/w/a.tcl", "package require foo\nfoo::f 1\n"),
            ("/pkgs/foo/pkgIndex.tcl", FOO_INDEX),
            ("/pkgs/foo/foo.tcl", "proc foo::f {} {}\n"),
        ],
    ),
    (
        "the index of a package on the package path",
        &[
            ("/w/a.tcl", "package require foo 2.0\n"),
            ("/pkgs/foo/pkgIndex.tcl", "package ifneeded foo 2.1 {}\n"),
        ],
        &[
            ("/w/a.tcl", "package require foo 2.0\n"),
            ("/pkgs/foo/pkgIndex.tcl", "package ifneeded foo 1.0 {}\n"),
        ],
    ),
    (
        "a method of a class in a sourced file",
        &[
            ("/w/a.tcl", CLASS_USER),
            (
                "/w/c.tcl",
                "oo::class create C {\n    method run {x} {}\n}\n",
            ),
        ],
        &[
            ("/w/a.tcl", CLASS_USER),
            (
                "/w/c.tcl",
                "oo::class create C {\n    method walk {x} {}\n}\n",
            ),
        ],
    ),
    (
        "the global a root script sets",
        &[
            (
                "/w/run.tcl",
                "set design top\nsource [file join [file dirname [info script]] sub.tcl]\n",
            ),
            ("/w/sub.tcl", "puts $design\n"),
        ],
        &[
            (
                "/w/run.tcl",
                "source [file join [file dirname [info script]] sub.tcl]\n",
            ),
            ("/w/sub.tcl", "puts $design\n"),
        ],
    ),
];

/// The words and punctuation [`token_soup`] draws from: the commands,
/// options and shapes the analysis reads specially, so that random input
/// reaches it (a char-class regex almost never spells `proc` or
/// `switch -matchvar`).
pub const SOUP_TOKENS: &[&str] = &[
    "proc",
    "p",
    "q",
    "args",
    "{a b}",
    "{{a 1} b}",
    "{}",
    "return",
    "set",
    "unset",
    "incr",
    "append",
    "lappend",
    "lset",
    "array",
    "dict",
    "with",
    "update",
    "for",
    "map",
    "filter",
    "regexp",
    "regsub",
    "scan",
    "binary",
    "-->",
    "->",
    "m",
    "s1",
    "-nocase",
    "-all",
    "-inline",
    "-indices",
    "-start",
    "switch",
    "-matchvar",
    "-indexvar",
    "-regexp",
    "-glob",
    "-exact",
    "--",
    "default",
    "-",
    "try",
    "on",
    "trap",
    "error",
    "ok",
    "finally",
    "catch",
    "throw",
    "if",
    "elseif",
    "else",
    "then",
    "while",
    "foreach",
    "lmap",
    "break",
    "continue",
    "expr",
    "info",
    "exists",
    "upvar",
    "uplevel",
    "global",
    "variable",
    "#0",
    "1",
    "0",
    "2",
    "namespace",
    "eval",
    "ns",
    "::ns::p",
    "::",
    "upvar",
    "import",
    "oo::class",
    "oo::define",
    "oo::objdefine",
    "create",
    "C",
    "method",
    "constructor",
    "destructor",
    "my",
    "next",
    "self",
    "superclass",
    "apply",
    "list",
    "lindex",
    "llength",
    "lsort",
    "string",
    "length",
    "equal",
    "eq",
    "==",
    "&&",
    "||",
    "!",
    "?",
    ":",
    "+",
    "source",
    "package",
    "require",
    "rename",
    "interp",
    "alias",
    "after",
    "idle",
    "redirect",
    "-variable",
    "rpt",
    "foreach_in_collection",
    "c",
    "x",
    "y",
    "_y",
    "a(i)",
    "$x",
    "$y",
    "$a(i)",
    "${x}",
    "$args",
    "$",
    "{*}",
    "{",
    "}",
    "[",
    "]",
    "\"",
    "\\",
    "(",
    ")",
    ";",
    "#",
    "# noqa",
    "\\\n",
];

/// Separators between soup tokens.
const SOUP_SEPARATORS: &[&str] = &[" ", " ", " ", "", "\n", ";", "\t"];

/// Random sequences of [`SOUP_TOKENS`].
pub fn token_soup() -> impl Strategy<Value = String> {
    prop::collection::vec(
        (
            prop::sample::select(SOUP_TOKENS),
            prop::sample::select(SOUP_SEPARATORS),
        ),
        0..80,
    )
    .prop_map(|parts| {
        let mut soup = String::new();
        for (token, separator) in parts {
            soup.push_str(token);
            soup.push_str(separator);
        }
        soup
    })
}

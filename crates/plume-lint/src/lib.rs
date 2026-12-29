//! Lint rules for Tcl source.
//!
//! [`lint`] parses a file with user procs overriding bundled signatures,
//! builds its [`FileModel`](plume_analysis::FileModel), runs every enabled
//! rule of the [`RULES`] catalog over it, and drops the findings that `noqa`
//! comments suppress. [`lint_in`] does the same with what the file sees of
//! its workspace ([`FileContext`]); `lint` checks the file on its own.
//!
//! ```
//! use plume_lint::{LintOptions, lint};
//!
//! let registry = plume_signatures::Registry::bundled();
//! let findings = lint("puts a b c d\n", &registry, &LintOptions::default());
//! assert_eq!(findings.len(), 1);
//! assert_eq!(findings[0].rule, "command-args");
//! ```

mod context;
mod fix;
mod noqa;
mod rules;

use std::rc::Rc;

use plume_analysis::{Analyzed, FileContext, cancelled_scripts};
use plume_signatures::Registry;
use plume_syntax::{SyntaxNode, TextRange};

pub use fix::{Fixed, fix_all, fix_all_analyzed};
pub use noqa::noqa_fix;
pub use rules::{Mode, RULES, RuleMeta, RuleSet, rule};

pub use context::DOUBTS;
use context::{Ctx, Tokens};

/// How serious a finding is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    /// The code fails when it runs.
    Error,
    /// The code is suspect or against the style.
    Warning,
}

/// One replacement of source text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edit {
    /// The text to replace.
    pub range: TextRange,
    /// What replaces it.
    pub replacement: String,
}

/// Whether applying a fix keeps what the code does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Applicability {
    /// The result of the code stays what it was.
    Safe,
    /// The code may do something else afterwards.
    Unsafe,
}

/// A change that resolves a finding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fix {
    /// What the fix does, as an editor would offer it.
    pub message: String,
    /// Whether it keeps what the code does.
    pub applicability: Applicability,
    /// Non-overlapping edits, in source order.
    pub edits: Vec<Edit>,
}

/// One finding of a rule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    /// The name of the rule.
    pub rule: &'static str,
    /// The rule's severity.
    pub severity: Severity,
    /// The text the finding is about.
    pub range: TextRange,
    /// What is wrong.
    pub message: String,
    /// A change that is certain to resolve it, when there is one.
    pub fix: Option<Fix>,
}

/// A place where a rule stayed quiet: it would have reported `message`, but
/// plume can't be sure that it holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Quiet {
    /// The name of the rule.
    pub rule: &'static str,
    /// The severity the finding would have.
    pub severity: Severity,
    /// The text the finding would be about.
    pub range: TextRange,
    /// What would be wrong.
    pub message: String,
    /// What kind of doubt it is: one of [`DOUBTS`].
    pub doubt: &'static str,
    /// Why plume isn't sure, for people, with the line of the cause if the
    /// text has it.
    pub reason: String,
}

/// What [`explain_in`] finds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Explained {
    /// The findings of [`lint_in`].
    pub findings: Vec<Diagnostic>,
    /// Where a rule stayed quiet, sorted as the findings are: at most once for
    /// each rule and range, and never where the rule has a finding.
    pub quiet: Vec<Quiet>,
}

/// The global variables Tcl itself may set, which `unknown-variable` never
/// reports at global or namespace scope.
pub const TCL_GLOBALS: &[&str] = &[
    "argc",
    "argv",
    "argv0",
    "auto_index",
    "auto_noexec",
    "auto_noload",
    "auto_path",
    "env",
    "errorCode",
    "errorInfo",
    "tcl_interactive",
    "tcl_library",
    "tcl_nonwordchars",
    "tcl_patchLevel",
    "tcl_pkgPath",
    "tcl_platform",
    "tcl_precision",
    "tcl_prompt1",
    "tcl_prompt2",
    "tcl_rcFileName",
    "tcl_traceCompile",
    "tcl_traceExec",
    "tcl_version",
    "tcl_wordchars",
];

/// What [`lint`] checks and the settings rules read.
#[derive(Debug, Clone)]
pub struct LintOptions {
    /// The rules to run.
    pub rules: RuleSet,
    /// The longest line `line-length` accepts, in chars.
    pub line_length: usize,
    /// Global variables that are always defined: `unknown-variable`
    /// doesn't report reads of them at global or namespace scope.
    pub known_globals: Vec<String>,
}

impl Default for LintOptions {
    fn default() -> LintOptions {
        LintOptions {
            rules: RuleSet::defaults(),
            line_length: 100,
            known_globals: Vec::new(),
        }
    }
}

/// The findings of every enabled rule in `text`, checked on its own
/// ([`FileContext::standalone`]), sorted by start, end and rule. `text` has
/// no BOM and normalized line endings.
#[must_use]
pub fn lint(text: &str, registry: &Registry, options: &LintOptions) -> Vec<Diagnostic> {
    lint_in(text, registry, options, &FileContext::standalone())
}

/// [`lint`] for a file of a workspace: the rules also read what `context`
/// says the file sees of the other files. Parsing never depends on them.
#[must_use]
pub fn lint_in(
    text: &str,
    registry: &Registry,
    options: &LintOptions,
    context: &FileContext,
) -> Vec<Diagnostic> {
    lint_analyzed(
        text,
        &Analyzed::new(text, registry),
        registry,
        options,
        context,
    )
}

/// [`lint_in`] of a text that is analyzed already, with the same registry.
#[must_use]
pub fn lint_analyzed(
    text: &str,
    file: &Analyzed,
    registry: &Registry,
    options: &LintOptions,
    context: &FileContext,
) -> Vec<Diagnostic> {
    run(text, file, registry, options, context, false).findings
}

/// [`lint_in`], and the places where a rule in force found something and stayed
/// quiet, with the reason. What `noqa` covers and what never runs isn't among
/// them. `package-not-found` and `source-not-found` give none: what makes them
/// abstain is decided when the workspace is built.
#[must_use]
pub fn explain_in(
    text: &str,
    registry: &Registry,
    options: &LintOptions,
    context: &FileContext,
) -> Explained {
    explain_analyzed(
        text,
        &Analyzed::new(text, registry),
        registry,
        options,
        context,
    )
}

/// [`explain_in`] of a text that is analyzed already, with the same registry.
#[must_use]
pub fn explain_analyzed(
    text: &str,
    file: &Analyzed,
    registry: &Registry,
    options: &LintOptions,
    context: &FileContext,
) -> Explained {
    run(text, file, registry, options, context, true)
}

fn run(
    text: &str,
    file: &Analyzed,
    registry: &Registry,
    options: &LintOptions,
    context: &FileContext,
    explain: bool,
) -> Explained {
    let Analyzed { parsed, model } = file;
    let mut cx = Ctx::new(text, parsed, model, registry, options, context);
    if explain {
        cx = cx.explaining();
    }
    rules::run(&mut cx);
    let root = cx.root.clone();
    let tokens = cx.tokens_found();
    let (mut findings, mut quiet) = cx.into_findings();
    // Rules that read the tree see the text that never runs too.
    findings.retain(|d| !model.never_runs(d.range));
    quiet.retain(|q| !model.never_runs(q.range));
    if !findings.is_empty() || !quiet.is_empty() {
        let tokens = tokens.unwrap_or_else(|| Rc::new(Tokens::of(&root, false)));
        let directives = noqa::Directives::new(&tokens.comments, &model.possible_scripts, text);
        findings.retain(|d| !directives.suppresses(d.rule, d.range));
        quiet.retain(|q| !directives.suppresses(q.rule, q.range));
    }
    keep_cancelled_scripts(&root, &mut findings);
    let place = |range: TextRange, rule| (range.start(), range.end(), rule);
    findings.sort_by_key(|d| place(d.range, d.rule));
    quiet.sort_by_key(|q| place(q.range, q.rule));
    Explained { findings, quiet }
}

/// Marks the fixes inside a script that an `after cancel` may find by its
/// text as [`Applicability::Unsafe`]: the cancel would no longer match.
fn keep_cancelled_scripts(root: &SyntaxNode, diagnostics: &mut [Diagnostic]) {
    let mut fixes = diagnostics
        .iter_mut()
        .filter_map(|d| d.fix.as_mut())
        .filter(|fix| fix.applicability == Applicability::Safe)
        .peekable();
    if fixes.peek().is_none() {
        return;
    }
    let scripts = cancelled_scripts(root);
    for fix in fixes {
        let inside = |edit: &Edit| {
            let after = scripts.partition_point(|s| s.start() <= edit.range.start());
            after > 0 && scripts[after - 1].contains_range(edit.range)
        };
        if fix.edits.iter().any(inside) {
            fix.applicability = Applicability::Unsafe;
        }
    }
}

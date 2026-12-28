use std::borrow::Borrow;
use std::collections::{BTreeMap, HashSet};
use std::io::{self, Write};
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use plume_analysis::{Analyzed, FileContext, Workspace, normalize_path};
use plume_config::suggest;
use plume_lint::{Diagnostic, Fixed, LintOptions, Mode, Quiet, RULES, RuleSet, rule};
use plume_signatures::Registry;
use plume_syntax::{LineIndex, first_line_ending, normalize_line_endings, split_bom};

use crate::cache::Store;
use crate::files::collect_named;
use crate::fix::{FixArgs, fix_sources};
use crate::format::unified_diff;
use crate::input::{InputArgs, Inputs, read_stdin, resolve_inputs, stdin_left_out};
use crate::output::{
    Excerpt, Finding, FixEdit, JsonFix, OutputFormat, QuietPlace, render, render_quiet,
};
use crate::settings::Session;
use crate::workers;
use crate::workspace::{Building, Layout, build_workspace};
use crate::write::write_source;
use crate::{report, report_error, report_warning};

/// `--mode`, `--select` and `--ignore`: when given, they replace the
/// config's values.
pub struct RuleArgs {
    pub mode: Option<Mode>,
    pub select: Option<Vec<String>>,
    pub ignore: Option<Vec<String>>,
}

impl RuleArgs {
    /// The values as given on the command line: each item of a list is
    /// trimmed, and empty items are dropped, so `--select ''` is an empty
    /// list. Fails on a mode that doesn't exist, suggesting the closest.
    pub fn new(
        mode: Option<&str>,
        select: Option<Vec<String>>,
        ignore: Option<Vec<String>>,
    ) -> Result<RuleArgs, String> {
        let clean = |list: Option<Vec<String>>| {
            list.map(|items| {
                items
                    .iter()
                    .map(|item| item.trim())
                    .filter(|item| !item.is_empty())
                    .map(str::to_owned)
                    .collect()
            })
        };
        let mode = mode
            .map(|name| {
                Mode::parse(name).ok_or_else(|| match suggest(name, Mode::ALL.map(Mode::name)) {
                    Some(s) => format!("unknown mode \"{name}\" (did you mean \"{s}\"?)"),
                    None => format!("unknown mode \"{name}\""),
                })
            })
            .transpose()?;
        Ok(RuleArgs {
            mode,
            select: clean(select),
            ignore: clean(ignore),
        })
    }
}

/// Fails on the first name in `--select` or `--ignore` that isn't a rule,
/// suggesting the closest one.
fn known_rules(rule_args: &RuleArgs) -> Result<(), String> {
    let names = rule_args.select.iter().chain(&rule_args.ignore).flatten();
    for name in names {
        if rule(name).is_none() {
            return Err(match suggest(name, RULES.iter().map(|r| r.name)) {
                Some(s) => format!("unknown rule \"{name}\" (did you mean \"{s}\"?)"),
                None => format!("unknown rule \"{name}\""),
            });
        }
    }
    Ok(())
}

/// The workspace of the checked `sources` (display path, settings path,
/// bytes), built once for all of them.
fn workspace_of(
    sources: &[(String, PathBuf, Vec<u8>)],
    session: &mut Session,
    overlays: &BTreeMap<PathBuf, String>,
    how: How,
) -> Workspace {
    let checked: Vec<PathBuf> = sources.iter().map(|(_, path, _)| path.clone()).collect();
    let layout = Layout::of(&checked, &[], session);
    for warning in &layout.warnings {
        report_warning(warning);
    }
    let already_read = layout
        .checked
        .iter()
        .zip(sources)
        .map(|(path, (_, _, bytes))| (path.clone(), bytes.as_slice()))
        .collect();
    let mut store = if how.no_cache {
        None
    } else {
        Store::open(&layout.cached)
    };
    let with = Building {
        overlays,
        already_read: &already_read,
        only_checked: true,
        cache: None,
        store: store.as_mut(),
        jobs: how.jobs,
        answers: None,
    };
    let (workspace, _) = build_workspace(&layout, session, with);
    if let Some(store) = store {
        store.save();
    }
    workspace
}

/// How a run goes about its work.
#[derive(Clone, Copy)]
pub struct How {
    /// How many threads analyze and lint.
    pub jobs: Option<NonZeroUsize>,
    /// Neither read nor write the cache of summaries.
    pub no_cache: bool,
    pub fix: Option<FixArgs>,
    /// Print where a rule stayed quiet, and why.
    pub explain_quiet: bool,
}

/// Run `plume check`; returns the process exit code.
pub fn run_check(
    paths: &[PathBuf],
    format: OutputFormat,
    rule_args: &RuleArgs,
    input: &InputArgs,
    how: How,
) -> i32 {
    let How { jobs, fix, .. } = how;
    let empty = Vec::new();
    // Unknown rule names on the command line fail the whole run.
    let cli_rules = known_rules(rule_args).and_then(|()| {
        RuleSet::new(
            rule_args.select.as_ref().unwrap_or(&empty),
            rule_args.ignore.as_ref().unwrap_or(&empty),
        )
    });
    let read = || {
        let lines = matches!(format, OutputFormat::Text | OutputFormat::Concise);
        if how.explain_quiet && !lines {
            return Err("--explain-quiet needs --format text or concise".to_owned());
        }
        cli_rules?;
        let inputs = resolve_inputs(paths, input)?;
        let mut session = Session::new(input)?;
        let left_out = stdin_left_out(&inputs, input, &mut session)?;
        Ok::<_, String>((inputs, session, left_out))
    };
    let (inputs, mut session, left_out) = match read() {
        Ok(ok) => ok,
        Err(e) => {
            report_error(&e);
            return 2;
        }
    };
    let Read {
        mut sources,
        mut errors,
        mut overlays,
        standalone,
        stdin,
        links,
    } = read_sources(inputs, input.force_exclude, &mut session);
    // Stdin that is left out has nothing to find, and `--fix` copies it.
    let copied = if left_out {
        sources.pop().map(|(_, _, bytes)| bytes)
    } else {
        None
    };
    let build = |sources: &[_], session: &mut Session, overlays: &_| {
        (!standalone && !sources.is_empty()).then(|| workspace_of(sources, session, overlays, how))
    };
    let mut workspace = build(&sources, &mut session, &overlays);
    let mut fixed = Applied::default();
    if let Some(args) = fix {
        let mut changes = fix_sources(
            &mut session,
            rule_args,
            &sources,
            workspace.as_ref(),
            args.unsafe_fixes,
            &mut errors,
            jobs,
        );
        // A link may lead out of the project.
        changes.retain(|(at, _)| !links.contains(&sources[*at].1));
        if args.diff {
            return finish(&diff_of(&sources, &changes), &errors, 0);
        }
        fixed = apply(&mut sources, changes, stdin, &mut errors);
        if fixed.problems > 0 {
            // The findings left are those of the text as it is now. Only
            // stdin has an overlay.
            if let Some((_, _, bytes)) = sources.first()
                && let Some(overlay) = overlays.values_mut().next()
            {
                *overlay = String::from_utf8_lossy(bytes).into_owned();
            }
            workspace = build(&sources, &mut session, &overlays);
        }
    }
    let (mut findings, mut quiet) = check_sources(
        &mut session,
        rule_args,
        &sources,
        workspace.as_ref(),
        &mut errors,
        jobs,
        Shown {
            excerpts: format == OutputFormat::Text,
            quiet: how.explain_quiet,
        },
    );
    quiet.sort_by(|a, b| (&a.path, a.start).cmp(&(&b.path, b.start)));
    findings.sort_by(|a, b| (&a.path, a.start, a.end).cmp(&(&b.path, b.start, b.end)));
    // 2 for an error, which wins; else 1 for findings; else 0.
    let code = if errors.is_empty() {
        i32::from(!findings.is_empty())
    } else {
        2
    };
    let out = printed(format, &findings, &quiet, code, session.cwd());
    // With `--fix -`, stdout is the fixed text, whatever it is.
    let text = sources.first().map(|(_, _, bytes)| bytes);
    let code = match text.or(copied.as_ref()) {
        Some(bytes) if stdin && fix.is_some() => {
            let _ = io::stderr().lock().write_all(out.as_bytes());
            finish(bytes, &errors, code)
        }
        _ => finish(out.as_bytes(), &errors, code),
    };
    fixed.report();
    code
}

/// What a run that ends with `code` prints.
fn printed(
    format: OutputFormat,
    findings: &[Finding],
    quiet: &[QuietPlace],
    code: i32,
    cwd: &Path,
) -> String {
    let mut out = match format {
        // Don't claim success when a file could not be read.
        OutputFormat::Text | OutputFormat::Concise if findings.is_empty() && code == 2 => {
            String::new()
        }
        _ => render(format, findings, cwd),
    };
    out.push_str(&render_quiet(quiet));
    out
}

/// What a run reads before it checks anything.
#[derive(Default)]
struct Read {
    /// (display path, settings path, bytes) for each source.
    sources: Vec<(String, PathBuf, Vec<u8>)>,
    /// What couldn't be found or read.
    errors: Vec<String>,
    /// The text that replaces a file's in the workspace.
    overlays: BTreeMap<PathBuf, String>,
    /// The source is checked on its own.
    standalone: bool,
    /// The source is stdin.
    stdin: bool,
    /// The sources that are links a walk found, which aren't fixed.
    links: HashSet<PathBuf>,
}

/// Reads the sources of `inputs`.
fn read_sources(inputs: Inputs, force_exclude: bool, session: &mut Session) -> Read {
    let mut read = Read::default();
    match inputs {
        Inputs::Stdin { display, path } => {
            read.stdin = true;
            // Stdin with `--stdin-filename` replaces that file in the
            // workspace; without it, stdin is checked on its own.
            match read_stdin() {
                Ok(bytes) => {
                    match &path {
                        Some(path) => {
                            let text = String::from_utf8_lossy(&bytes).into_owned();
                            let path = normalize_path(&session.absolute(path));
                            read.overlays.insert(path, text);
                        }
                        None => read.standalone = true,
                    }
                    read.sources.push((
                        display,
                        Inputs::stdin_path(path.as_deref()).to_owned(),
                        bytes,
                    ));
                }
                Err(e) => read.errors.push(format!("{display}: {e}")),
            }
        }
        Inputs::Paths(paths) => {
            let walk = collect_named(&paths, force_exclude, session);
            read.errors = walk.errors;
            read.links = walk.links;
            for file in &walk.files {
                match std::fs::read(file) {
                    Ok(b) => read
                        .sources
                        .push((file.display().to_string(), file.clone(), b)),
                    Err(e) => read.errors.push(format!("{}: {e}", file.display())),
                }
            }
        }
    }
    read
}

/// Writes `out` to stdout and `errors` to stderr; returns the exit code,
/// `code` unless stdout couldn't be written.
fn finish(out: &[u8], errors: &[String], code: i32) -> i32 {
    let mut stdout = io::stdout().lock();
    let written = stdout.write_all(out).and_then(|()| stdout.flush());
    drop(stdout);
    for e in errors {
        report_error(e);
    }
    match written {
        // A closed stdout (`plume check … | head -1`) doesn't change the verdict.
        Err(e) if e.kind() != io::ErrorKind::BrokenPipe => {
            report_error(&format!("writing output: {e}"));
            2
        }
        _ if !errors.is_empty() => 2,
        _ => code,
    }
}

/// The unified diff of what `changes` make of `sources`.
fn diff_of(sources: &[(String, PathBuf, Vec<u8>)], changes: &[(usize, Fixed)]) -> Vec<u8> {
    let mut out = String::new();
    for (at, fixed) in changes {
        let (display, _, bytes) = &sources[*at];
        // Only UTF-8 text is fixed.
        let old = String::from_utf8_lossy(bytes);
        out.push_str(&unified_diff(display, &old, &fixed.text));
    }
    out.into_bytes()
}

/// How much was fixed.
#[derive(Default)]
struct Applied {
    problems: usize,
    files: usize,
}

impl Applied {
    /// Says on stderr what was fixed, if anything was.
    fn report(&self) {
        if self.problems > 0 {
            report(&format!(
                "Fixed {} problem{} in {} file{}.",
                self.problems,
                if self.problems == 1 { "" } else { "s" },
                self.files,
                if self.files == 1 { "" } else { "s" }
            ));
        }
    }
}

/// Puts the new texts in place: into `sources`, and into their files unless
/// stdin is the source. A file that can't be written keeps its text, and the
/// error is added to `errors`.
fn apply(
    sources: &mut [(String, PathBuf, Vec<u8>)],
    changes: Vec<(usize, Fixed)>,
    stdin: bool,
    errors: &mut Vec<String>,
) -> Applied {
    let mut applied = Applied::default();
    for (at, fixed) in changes {
        let (display, path, bytes) = &mut sources[at];
        if !stdin && let Err(e) = write_source(path, &fixed.text) {
            errors.push(format!("{display}: {e}"));
            continue;
        }
        *bytes = fixed.text.into_bytes();
        applied.problems += fixed.applied;
        applied.files += 1;
    }
    applied
}

/// What of each source is printed besides its findings.
#[derive(Clone, Copy)]
struct Shown {
    /// The source lines of the findings.
    excerpts: bool,
    /// Where a rule stayed quiet.
    quiet: bool,
}

/// What `lint_analyzed` found in one source, with what turns its offsets into
/// positions.
pub struct Linted {
    /// The findings, in `lint_analyzed`'s order.
    pub diagnostics: Vec<Diagnostic>,
    /// The line index of the text the offsets are in: the source without
    /// its BOM, its line endings read as Tcl reads them.
    pub index: LineIndex,
    /// The source began with a byte order mark, which the offsets don't
    /// count.
    pub bom: bool,
    /// The source's first line ending: `\r\n`, `\r` or `\n` (also when it has
    /// none). A replacement of a fix is cut from the text with the endings
    /// normalized to `\n`, and gets this one back, as the formatter gives a
    /// file its first one.
    pub eol: &'static str,
    /// The text the offsets are in: the source without its BOM, its line
    /// endings read as Tcl reads them.
    pub text: String,
    /// The registry the text was linted with.
    pub registry: Arc<Registry>,
    /// The options the text was linted with.
    pub options: LintOptions,
}

/// The settings a file is linted with.
pub struct Setup {
    /// The bundled signatures and those of the file's settings.
    pub registry: Arc<Registry>,
    /// The rules and limits the file's settings give it.
    pub options: LintOptions,
}

/// The [`Setup`] of the file at `path` (relative to the session's cwd or
/// absolute).
pub fn prepare(session: &mut Session, rule_args: &RuleArgs, path: &Path) -> Result<Setup, String> {
    let settings = session.settings_for(path)?;
    let registry = session.registry_for(&settings)?;
    let select = rule_args.select.as_ref().unwrap_or(&settings.select);
    let mut ignore = rule_args
        .ignore
        .clone()
        .unwrap_or_else(|| settings.ignore.clone());
    ignore.extend(settings.ignored_for(&session.absolute(path)));
    let options = LintOptions {
        rules: RuleSet::for_mode(rule_args.mode.unwrap_or(settings.mode), select, &ignore)?,
        line_length: settings.line_length,
        known_globals: settings.known_globals.clone(),
    };
    Ok(Setup { registry, options })
}

/// Lints `text` with `setup` and what the file sees of the workspace.
pub fn lint_text(setup: &Setup, text: &str, context: &FileContext) -> Linted {
    let read = |text: &str| (Analyzed::new(text, &setup.registry), context);
    lint(setup, text, read, false).0
}

/// The analysis of the checked file at `path`, whose text is `text` (without a
/// BOM, its line endings normalized), and what it sees of `workspace`. It is
/// analyzed once if it stands alone there, since the build then left it, and
/// parsed once if the build kept its parse.
pub fn read_for_lint(
    workspace: Option<&Workspace>,
    path: &Path,
    registry: &Registry,
    text: &str,
) -> (Analyzed, FileContext) {
    let Some(workspace) = workspace else {
        return (Analyzed::new(text, registry), FileContext::standalone());
    };
    let file = workspace.analyzed(path, text, registry);
    let context = workspace.context_of(path, &file);
    (file, context)
}

/// Lints `text` with `setup`, and with the analysis and the context that
/// `read` gives of the text as plume reads it; if `explain`, also where a rule
/// stayed quiet.
fn lint<C: Borrow<FileContext>>(
    setup: &Setup,
    text: &str,
    read: impl FnOnce(&str) -> (Analyzed, C),
    explain: bool,
) -> (Linted, Vec<Quiet>) {
    let Setup { registry, options } = setup;
    // Tcl ignores a leading UTF-8 BOM, and editors don't count it as a column.
    let (bom, text) = split_bom(text);
    let eol = first_line_ending(text);
    // Line endings are read like Tcl's `source` and `plume format` read
    // them, so a lone `\r` ends a command and positions count it as a
    // line ending.
    let text = normalize_line_endings(text);
    let index = LineIndex::new(&text);
    let (file, context) = read(&text);
    let context = context.borrow();
    let (diagnostics, quiet) = if explain {
        let explained = plume_lint::explain_analyzed(&text, &file, registry, options, context);
        (explained.findings, explained.quiet)
    } else {
        let findings = plume_lint::lint_analyzed(&text, &file, registry, options, context);
        (findings, Vec::new())
    };
    let linted = Linted {
        diagnostics,
        index,
        bom,
        eol,
        text: text.into_owned(),
        registry: Arc::clone(registry),
        options: options.clone(),
    };
    (linted, quiet)
}

/// Lints `text` as the file at `path` (relative to the session's cwd or
/// absolute), with the settings of `path` and what it sees of the
/// workspace.
pub fn lint_source(
    session: &mut Session,
    rule_args: &RuleArgs,
    path: &Path,
    text: &str,
    context: &FileContext,
) -> Result<Linted, String> {
    let setup = prepare(session, rule_args, path)?;
    Ok(lint_text(&setup, text, context))
}

/// The findings of every source, linted on `jobs` threads, in the order of
/// the sources, and the places where a rule stayed quiet, as `shown` asks; the
/// errors their settings give are added to `errors`, once each, in that order too.
fn check_sources(
    session: &mut Session,
    rule_args: &RuleArgs,
    sources: &[(String, PathBuf, Vec<u8>)],
    workspace: Option<&Workspace>,
    errors: &mut Vec<String>,
    jobs: Option<NonZeroUsize>,
    shown: Shown,
) -> (Vec<Finding>, Vec<QuietPlace>) {
    // Settings and registries are resolved here: the session stays on this
    // thread.
    let mut files = Vec::new();
    let mut weights = Vec::new();
    for (display, path, bytes) in sources {
        match prepare(session, rule_args, path) {
            Ok(setup) => {
                weights.push(bytes.len());
                files.push((setup, display, session.absolute(path), bytes));
            }
            Err(e) => {
                if !errors.contains(&e) {
                    errors.push(e);
                }
            }
        }
    }
    let findings = workers::run(jobs, &weights, |at| {
        let (setup, display, path, bytes) = &files[at];
        check_source(setup, display, path, bytes, workspace, shown)
    });
    let (findings, quiet): (Vec<_>, Vec<_>) = findings.into_iter().unzip();
    (
        findings.into_iter().flatten().collect(),
        quiet.into_iter().flatten().collect(),
    )
}

/// The findings of one source, and the places where a rule stayed quiet.
fn check_source(
    setup: &Setup,
    display: &str,
    path: &Path,
    bytes: &[u8],
    workspace: Option<&Workspace>,
    shown: Shown,
) -> (Vec<Finding>, Vec<QuietPlace>) {
    let text = String::from_utf8_lossy(bytes);
    let read = |text: &str| read_for_lint(workspace, path, &setup.registry, text);
    let (linted, quiet) = lint(setup, &text, read, shown.quiet);
    let index = &linted.index;
    let pos = |offset| {
        let p = index.line_col(offset);
        (p.line + 1, p.col + 1)
    };
    let quiet = quiet.into_iter().map(|q| QuietPlace {
        path: display.to_owned(),
        start: pos(q.range.start()),
        rule: q.rule,
        message: q.message,
        reason: q.reason,
    });
    let quiet = quiet.collect();
    let findings = linted
        .diagnostics
        .into_iter()
        .map(|d| Finding {
            path: display.to_owned(),
            start: pos(d.range.start()),
            end: pos(d.range.end()),
            rule: d.rule,
            severity: d.severity,
            excerpt: shown.excerpts.then(|| Excerpt::new(index, d.range)),
            message: d.message,
            fix: d.fix.map(|f| JsonFix {
                message: f.message,
                applicability: f.applicability,
                edits: f
                    .edits
                    .into_iter()
                    .map(|e| FixEdit {
                        start: pos(e.range.start()),
                        end: pos(e.range.end()),
                        replacement: e.replacement,
                    })
                    .collect(),
            }),
        })
        .collect();
    (findings, quiet)
}

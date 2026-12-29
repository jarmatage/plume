use std::io::{self, Write};
use std::num::NonZeroUsize;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use plume_fmt::verify::Violation;
use plume_fmt::{FormatError, FormatOptions};
use plume_signatures::Registry;
use similar::TextDiff;

use crate::files::{Walk, collect_named};
use crate::input::{InputArgs, Inputs, read_stdin, resolve_inputs, stdin_left_out};
use crate::settings::Session;
use crate::workers;
use crate::write::write_source;
use crate::{report, report_error};

/// `1 file`, `0 files`, `2 files`.
fn files(n: usize) -> String {
    format!("{n} file{}", if n == 1 { "" } else { "s" })
}

/// A source to format: its display path, the file to write, the path its
/// settings are looked up by, and its bytes.
type Source = (String, Option<PathBuf>, PathBuf, Vec<u8>);

/// Reads the sources of `inputs`: whether they are stdin, the sources, and an
/// error for each one that can't be found or read.
fn read_sources(
    inputs: Inputs,
    force_exclude: bool,
    session: &mut Session,
) -> (bool, Vec<Source>, Vec<String>) {
    match inputs {
        Inputs::Stdin { display, path } => match read_stdin() {
            Ok(bytes) => {
                let settings_path = Inputs::stdin_path(path.as_deref()).to_owned();
                (
                    true,
                    vec![(display, None, settings_path, bytes)],
                    Vec::new(),
                )
            }
            Err(e) => (true, Vec::new(), vec![format!("{display}: {e}")]),
        },
        Inputs::Paths(paths) => {
            let Walk {
                files,
                links,
                mut errors,
                ..
            } = collect_named(&paths, force_exclude, session);
            let mut sources = Vec::new();
            // A link may lead out of the project.
            for file in files.into_iter().filter(|f| !links.contains(f)) {
                match std::fs::read(&file) {
                    Ok(b) => {
                        sources.push((file.display().to_string(), Some(file.clone()), file, b));
                    }
                    Err(e) => errors.push(format!("{}: {e}", file.display())),
                }
            }
            (false, sources, errors)
        }
    }
}

/// Why a text isn't formatted.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Refusal {
    /// It doesn't parse.
    Syntax(FormatError),
    /// The formatting doesn't say what the text says.
    Meaning,
}

impl Refusal {
    /// The error for the file called `name`.
    pub(crate) fn message(&self, name: &str) -> String {
        match self {
            Refusal::Syntax(e) => format!("{name}:{e}; not formatted"),
            Refusal::Meaning => format!(
                "{name}: formatting would change its meaning, which is a bug in plume; \
                 not formatted"
            ),
        }
    }
}

/// A bug in plume: the formatting is not given out (see
/// [`plume_fmt::Formatted`]).
impl From<Violation> for Refusal {
    fn from(_: Violation) -> Refusal {
        Refusal::Meaning
    }
}

impl From<FormatError> for Refusal {
    fn from(e: FormatError) -> Refusal {
        Refusal::Syntax(e)
    }
}

/// `text` formatted with `registry` and `options`, if the formatting says
/// what `text` says. What is written to a file or given to an editor comes
/// from here.
pub(crate) fn format_checked(
    text: &str,
    registry: &Registry,
    options: FormatOptions,
) -> Result<String, Refusal> {
    Ok(plume_fmt::format(text, registry, options)?.verified()?)
}

/// [`format_checked`] for the commands on `lines` of `text` alone (see
/// [`plume_fmt::format_lines`]).
pub(crate) fn format_lines_checked(
    text: &str,
    registry: &Registry,
    options: FormatOptions,
    lines: Range<u32>,
) -> Result<String, Refusal> {
    Ok(plume_fmt::format_lines(text, registry, options, lines)?.verified()?)
}

/// The line that ends a run over files.
fn summary(dry_run: bool, changed: usize, unchanged: usize, failed: usize) -> String {
    let mut summary = if dry_run {
        format!(
            "{} would be reformatted, {} already formatted.",
            files(changed),
            files(unchanged)
        )
    } else {
        format!(
            "{} reformatted, {} left unchanged.",
            files(changed),
            files(unchanged)
        )
    };
    if failed > 0 {
        summary.pop();
        summary.push_str(", ");
        summary.push_str(&files(failed));
        summary.push_str(" failed.");
    }
    summary
}

/// Run `plume format`; returns the process exit code.
pub fn run_format(
    paths: &[PathBuf],
    check: bool,
    diff: bool,
    input: &InputArgs,
    jobs: Option<NonZeroUsize>,
) -> i32 {
    let read = || {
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
    let dry_run = check || diff;
    if left_out {
        return copy_stdin(dry_run);
    }
    let (stdin, sources, mut errors) = read_sources(inputs, input.force_exclude, &mut session);

    // The settings are read in turn, and the texts formatted side by side.
    let styles: Vec<_> = sources
        .iter()
        .map(|(_, _, path, _)| style_for(&mut session, path))
        .collect();
    let weights: Vec<usize> = sources.iter().map(|(_, _, _, bytes)| bytes.len()).collect();
    let results = workers::run(jobs, &weights, |at| {
        let (display, _, _, bytes) = &sources[at];
        let (registry, options) = styles[at].as_ref().ok()?;
        Some(match std::str::from_utf8(bytes) {
            Ok(text) => format_checked(text, registry, *options)
                .map(|formatted| (text, formatted))
                .map_err(|refusal| refusal.message(display)),
            Err(_) => Err(format!("{display}: not valid UTF-8; not formatted")),
        })
    });

    let mut out = String::new();
    let (mut changed, mut unchanged, mut failed) = (0, 0, errors.len());
    for (((display, file, _, _), style), result) in sources.iter().zip(styles).zip(results) {
        let (text, formatted) = match (style, result) {
            (Ok(_), Some(Ok(done))) => done,
            (Ok(_), Some(Err(e))) => {
                errors.push(e);
                failed += 1;
                continue;
            }
            (Err(e), _) => {
                if !errors.contains(&e) {
                    errors.push(e);
                }
                failed += 1;
                continue;
            }
            // Only a source without a style has no result.
            (Ok(_), None) => continue,
        };
        let differs = formatted != text;
        if differs {
            changed += 1;
        } else {
            unchanged += 1;
        }
        if stdin {
            if diff && differs {
                out.push_str(&unified_diff(display, text, &formatted));
            } else if !dry_run {
                out.push_str(&formatted);
            }
        } else if differs {
            if check {
                out.push_str("would reformat ");
                out.push_str(display);
                out.push('\n');
            }
            if diff {
                out.push_str(&unified_diff(display, text, &formatted));
            }
            if !dry_run
                && let Some(path) = file
                && let Err(e) = write_source(path, &formatted)
            {
                errors.push(format!("{display}: {e}"));
                changed -= 1;
                failed += 1;
            }
        }
    }

    let written = write_stdout(out.as_bytes());
    for e in &errors {
        report_error(e);
    }
    if !stdin {
        report(&summary(dry_run, changed, unchanged, failed));
    }
    match written {
        Err(e) => {
            report_error(&e);
            2
        }
        Ok(()) if !errors.is_empty() => 2,
        Ok(()) if check && changed > 0 => 1,
        Ok(()) => 0,
    }
}

/// Writes `out` to stdout. A closed one (`plume format … | head -1`) is no
/// error: it doesn't change the verdict.
fn write_stdout(out: &[u8]) -> Result<(), String> {
    let mut stdout = io::stdout().lock();
    match stdout.write_all(out).and_then(|()| stdout.flush()) {
        Err(e) if e.kind() != io::ErrorKind::BrokenPipe => Err(format!("writing output: {e}")),
        _ => Ok(()),
    }
}

/// Formats an stdin that is left out: it comes out as it went in, or not at
/// all in a dry run. Returns the exit code.
fn copy_stdin(dry_run: bool) -> i32 {
    let copied = read_stdin()
        .map_err(|e| format!("stdin: {e}"))
        .and_then(|bytes| write_stdout(if dry_run { &[] } else { &bytes }));
    match copied {
        Ok(()) => 0,
        Err(e) => {
            report_error(&e);
            2
        }
    }
}

/// What the file at `path` is formatted with, by its settings.
pub(crate) fn style_for(
    session: &mut Session,
    path: &Path,
) -> Result<(Arc<Registry>, FormatOptions), String> {
    let settings = session.settings_for(path)?;
    let options = FormatOptions {
        line_length: settings.line_length,
    };
    Ok((session.registry_for(&settings)?, options))
}

pub(crate) fn unified_diff(path: &str, old: &str, new: &str) -> String {
    TextDiff::from_lines(old, new)
        .unified_diff()
        .context_radius(3)
        .header(path, path)
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refusal_names_the_file() {
        // `plume-fmt` tests that a formatting which fails the check is held
        // back.
        assert_eq!(
            Refusal::from(Violation::Bom).message("a.tcl"),
            "a.tcl: formatting would change its meaning, which is a bug in plume; not formatted"
        );
        let refused = format_checked("set x {", &Registry::bundled(), FormatOptions::default());
        assert_eq!(
            refused.unwrap_err().message("a.tcl"),
            "a.tcl:1:7: missing close-brace; not formatted"
        );
    }
}

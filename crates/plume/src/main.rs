//! The `plume` command: `check` lints Tcl files, `format` rewrites them in
//! the canonical style, and `server` is the language server that gives an
//! editor the findings of `check`. This crate alone touches the file system.

mod cache;
mod check;
mod files;
mod fix;
mod format;
mod gitignore;
mod host;
mod input;
mod output;
mod server;
mod settings;
mod workers;
mod workspace;
mod write;

use std::io::Write;
use std::num::NonZeroUsize;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};

use input::InputArgs;
use output::OutputFormat;

/// Analysis runs on many threads, and glibc keeps what a thread frees for that
/// thread alone: each worker would hold on to its peak.
#[global_allocator]
static ALLOCATOR: mimalloc::MiMalloc = mimalloc::MiMalloc;

#[derive(Parser)]
#[command(
    name = "plume",
    version,
    about = "A Tcl linter, formatter and language server"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Check Tcl files for problems.
    Check {
        /// Files or directories to check, or `-` for stdin (default: the current directory).
        #[arg(default_value = ".")]
        paths: Vec<PathBuf>,
        /// Output format.
        #[arg(long, value_enum, default_value_t = OutputFormat::Text)]
        format: OutputFormat,
        /// Which rules to start from: minimal, standard or strict (replaces
        /// the config's `mode`).
        #[arg(long, value_name = "MODE")]
        mode: Option<String>,
        /// Enable these rules on top of the mode's (replaces the config's
        /// `select`).
        #[arg(long, value_name = "RULES", value_delimiter = ',')]
        select: Option<Vec<String>>,
        /// Disable these rules (replaces the config's `ignore`).
        #[arg(long, value_name = "RULES", value_delimiter = ',')]
        ignore: Option<Vec<String>>,
        /// How many threads analyze and lint the files, at least 1 (default:
        /// one for each core).
        #[arg(long, value_name = "N")]
        jobs: Option<NonZeroUsize>,
        /// Apply the safe fixes to the files, then report what is left.
        #[arg(long)]
        fix: bool,
        /// Apply the fixes that can change what the code does, too.
        #[arg(long, requires = "fix")]
        unsafe_fixes: bool,
        /// Write nothing; print a unified diff of what `--fix` would change.
        #[arg(long, requires = "fix")]
        diff: bool,
        /// Read and write no cache of file summaries, whatever the config's
        /// `cache` says.
        #[arg(long)]
        no_cache: bool,
        /// Print after the findings where a rule found something and why it
        /// didn't report it (with `--format text` or `concise`).
        #[arg(long, conflicts_with = "fix")]
        explain_quiet: bool,
        #[command(flatten)]
        input: InputArgs,
    },
    /// Format Tcl files.
    Format {
        /// Files or directories to format, or `-` for stdin (default: the current directory).
        #[arg(default_value = ".")]
        paths: Vec<PathBuf>,
        /// Write nothing; list files that would change and exit 1 if any.
        #[arg(long)]
        check: bool,
        /// Write nothing; print a unified diff of each change.
        #[arg(long)]
        diff: bool,
        /// How many threads format the files, at least 1 (default: one for
        /// each core).
        #[arg(long, value_name = "N")]
        jobs: Option<NonZeroUsize>,
        #[command(flatten)]
        input: InputArgs,
    },
    /// Run the language server on stdin and stdout.
    Server {
        /// Accepted and ignored: the server always speaks on stdio, and
        /// some language clients pass this flag.
        #[arg(long, hide = true)]
        stdio: bool,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let code = match cli.command {
        Command::Check {
            paths,
            format,
            mode,
            select,
            ignore,
            jobs,
            fix,
            unsafe_fixes,
            diff,
            no_cache,
            explain_quiet,
            input,
        } => match check::RuleArgs::new(mode.as_deref(), select, ignore) {
            Ok(rule_args) => {
                let fix = fix.then_some(fix::FixArgs { unsafe_fixes, diff });
                let how = check::How {
                    jobs,
                    no_cache,
                    fix,
                    explain_quiet,
                };
                check::run_check(&paths, format, &rule_args, &input, how)
            }
            Err(e) => {
                report_error(&e);
                2
            }
        },
        Command::Format {
            paths,
            check,
            diff,
            jobs,
            input,
        } => format::run_format(&paths, check, diff, &input, jobs),
        Command::Server { stdio: _ } => server::run_server(),
    };
    // The commands return 0, 1 or 2; anything else is an error too.
    ExitCode::from(u8::try_from(code).unwrap_or(2))
}

/// Print `line` to stderr, ignoring write errors: a closed stderr must not
/// panic.
pub fn report(line: &str) {
    let _ = writeln!(std::io::stderr().lock(), "{line}");
}

/// Print `plume: error: {message}` to stderr.
pub fn report_error(message: &str) {
    report(&format!("plume: error: {message}"));
}

/// Print `plume: warning: {message}` to stderr: a problem that doesn't stop
/// the run.
pub fn report_warning(message: &str) {
    report(&format!("plume: warning: {message}"));
}

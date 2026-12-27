use std::io::Read;
use std::path::{Path, PathBuf};

use crate::files::is_left_out;
use crate::settings::Session;

/// Options shared by every command that reads Tcl source.
#[derive(clap::Args, Debug, Default)]
pub struct InputArgs {
    /// Load extra command signatures from FILE (repeatable).
    #[arg(long = "signatures", value_name = "FILE")]
    pub signatures: Vec<PathBuf>,
    /// The path to report for input read from stdin (`-`); its directory
    /// also decides which config applies.
    #[arg(long, value_name = "PATH")]
    pub stdin_filename: Option<PathBuf>,
    /// Use FILE as the project config instead of the nearest `plume.toml`;
    /// its paths are relative to the current directory.
    #[arg(long, value_name = "FILE")]
    pub config: Option<PathBuf>,
    /// Leave out files and directories that `exclude` or a `.gitignore`
    /// covers even when they are named here.
    #[arg(long)]
    pub force_exclude: bool,
}

/// Where the source comes from.
pub enum Inputs {
    /// `path` is the `--stdin-filename`, which settings are looked up by.
    Stdin {
        display: String,
        path: Option<PathBuf>,
    },
    Paths(Vec<PathBuf>),
}

impl Inputs {
    /// The path stdin's settings come from: the `--stdin-filename`, else a
    /// file in the cwd.
    pub fn stdin_path(path: Option<&Path>) -> &Path {
        path.unwrap_or(Path::new("-"))
    }
}

/// Decide between stdin (`-`) and file paths.
pub fn resolve_inputs(paths: &[PathBuf], args: &InputArgs) -> Result<Inputs, String> {
    let is_stdin = |p: &PathBuf| p.as_os_str() == "-";
    if !paths.iter().any(is_stdin) {
        return Ok(Inputs::Paths(paths.to_vec()));
    }
    if paths.len() > 1 {
        return Err("`-` cannot be combined with other paths".to_string());
    }
    let display = match &args.stdin_filename {
        Some(p) => p.display().to_string(),
        None => "-".to_string(),
    };
    Ok(Inputs::Stdin {
        display,
        path: args.stdin_filename.clone(),
    })
}

/// Whether `--force-exclude` leaves out the file that stdin stands for.
pub fn stdin_left_out(
    inputs: &Inputs,
    args: &InputArgs,
    session: &mut Session,
) -> Result<bool, String> {
    match inputs {
        Inputs::Stdin {
            path: Some(path), ..
        } if args.force_exclude => is_left_out(path, false, session),
        _ => Ok(false),
    }
}

pub fn read_stdin() -> std::io::Result<Vec<u8>> {
    let mut buf = Vec::new();
    std::io::stdin().lock().read_to_end(&mut buf)?;
    Ok(buf)
}

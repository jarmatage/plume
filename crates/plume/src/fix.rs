//! `plume check --fix`: the fixes of each checked file, applied before it is
//! checked.

use std::num::NonZeroUsize;
use std::path::PathBuf;

use plume_analysis::Workspace;
use plume_lint::{Fixed, fix_all_analyzed};
use plume_syntax::{normalize_line_endings, split_bom};

use crate::check::{RuleArgs, Setup, prepare, read_for_lint};
use crate::settings::Session;
use crate::workers;

/// `--unsafe-fixes` and `--diff`.
#[derive(Debug, Clone, Copy)]
pub struct FixArgs {
    /// Apply the other fixes too.
    pub unsafe_fixes: bool,
    /// Write nothing and print what would change.
    pub diff: bool,
}

/// The sources that have something to fix, each with its place among them
/// and its new text, in the order of the sources; the errors their settings
/// give are added to `errors`. A source that isn't UTF-8 isn't fixed.
pub fn fix_sources(
    session: &mut Session,
    rule_args: &RuleArgs,
    sources: &[(String, PathBuf, Vec<u8>)],
    workspace: Option<&Workspace>,
    unsafe_fixes: bool,
    errors: &mut Vec<String>,
    jobs: Option<NonZeroUsize>,
) -> Vec<(usize, Fixed)> {
    let mut files: Vec<(Setup, usize, PathBuf, &str)> = Vec::new();
    let mut weights = Vec::new();
    for (at, (_, path, bytes)) in sources.iter().enumerate() {
        let Ok(text) = std::str::from_utf8(bytes) else {
            continue;
        };
        match prepare(session, rule_args, path) {
            Ok(setup) => {
                weights.push(bytes.len());
                files.push((setup, at, session.absolute(path), text));
            }
            Err(e) => {
                if !errors.contains(&e) {
                    errors.push(e);
                }
            }
        }
    }
    let fixed = workers::run(jobs, &weights, |i| {
        let (setup, at, path, text) = &files[i];
        let body = normalize_line_endings(split_bom(text).1);
        let (file, context) = read_for_lint(workspace, path, &setup.registry, &body);
        let fixed = fix_all_analyzed(
            text,
            file,
            &setup.registry,
            &setup.options,
            &context,
            unsafe_fixes,
        );
        (*at, fixed)
    });
    fixed.into_iter().filter(|(_, f)| f.applied > 0).collect()
}

//! The project-template gate, as tests over the repository's own files.
//!
//! Every crate adopts the workspace lints, no crate source uses `unsafe`,
//! the test-only API of `plume-analysis` lives in its `testing` module,
//! `plume` writes no formatting that isn't verified, no lint is turned off,
//! no source file is too long, no comment cites a private planning note, CI
//! runs the gate, the version has release notes, and the fuzz targets stay
//! outside the workspace.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use walkdir::WalkDir;

/// The repository root: two levels above this crate's manifest.
fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("the repository root exists")
}

/// The directories under `crates/`, sorted.
fn crate_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = fs::read_dir(repo().join("crates"))
        .expect("crates/ is readable")
        .map(|entry| entry.expect("a directory entry").path())
        .filter(|path| path.join("Cargo.toml").is_file())
        .collect();
    dirs.sort();
    assert!(dirs.len() >= 7, "expected the seven crates, found {dirs:?}");
    dirs
}

/// Every `.rs` file under `dir`, except the formatter's Tcl corpus.
fn rust_files(dir: &Path) -> Vec<PathBuf> {
    WalkDir::new(dir)
        .sort_by_file_name()
        .into_iter()
        .map(|entry| entry.expect("a readable entry").into_path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "rs"))
        .filter(|path| !path.components().any(|part| part.as_os_str() == "corpus"))
        .collect()
}

fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap_or_else(|err| panic!("{}: {err}", path.display()))
}

/// A path relative to the repository root, for messages.
fn shown(path: &Path) -> String {
    path.strip_prefix(repo())
        .unwrap_or(path)
        .display()
        .to_string()
}

/// Whether `line` contains `word` with no identifier character on either side.
fn has_word(line: &str, word: &str) -> bool {
    let is_ident = |c: char| c.is_alphanumeric() || c == '_';
    line.match_indices(word).any(|(start, _)| {
        let before = line[..start].chars().next_back();
        let after = line[start + word.len()..].chars().next();
        !before.is_some_and(is_ident) && !after.is_some_and(is_ident)
    })
}

/// The lines containing `needle` in the Rust files under `crates/`, as
/// `path:line` strings.
fn lines_with(needle: &str) -> Vec<String> {
    let mut found = Vec::new();
    for path in rust_files(&repo().join("crates")) {
        for (index, line) in read(&path).lines().enumerate() {
            if line.contains(needle) {
                found.push(format!("{}:{}", shown(&path), index + 1));
            }
        }
    }
    found
}

#[test]
fn every_crate_adopts_the_workspace_lints() {
    let mut missing = Vec::new();
    for dir in crate_dirs() {
        let manifest = dir.join("Cargo.toml");
        let text = read(&manifest);
        let mut lines = text.lines().map(str::trim);
        let adopted = lines.any(|line| line == "[lints]")
            && lines
                .take_while(|line| !line.starts_with('['))
                .any(|line| line == "workspace = true");
        if !adopted {
            missing.push(shown(&manifest));
        }
    }
    assert!(
        missing.is_empty(),
        "no `[lints] workspace = true` in: {missing:?}"
    );
}

#[test]
fn no_unsafe_in_src() {
    let mut found = Vec::new();
    for dir in crate_dirs() {
        for path in rust_files(&dir.join("src")) {
            for (index, line) in read(&path).lines().enumerate() {
                // A fix's `"unsafe"` and `--unsafe-fixes` aren't the keyword.
                let code = line.replace("\"unsafe\"", "").replace("--unsafe-fixes", "");
                if has_word(&code, "unsafe") {
                    found.push(format!("{}:{}", shown(&path), index + 1));
                }
            }
        }
    }
    assert!(found.is_empty(), "`unsafe` in crate sources: {found:?}");
}

/// `plume_fmt::Formatted` gives out its text only once it is verified, except
/// to `plume-fmt`'s own tests.
#[test]
fn every_formatting_is_verified() {
    let way_round = "unverified_for_tests";
    let declared = read(&repo().join("crates/plume-fmt/src/formatted.rs"));
    assert!(
        declared.contains(&format!("pub fn {way_round}(")),
        "`Formatted::{way_round}` has another name now: look for that one"
    );
    let found: Vec<String> = lines_with(way_round)
        .into_iter()
        .filter(|line| !line.starts_with("crates/plume-fmt/"))
        .filter(|line| !line.starts_with("crates/plume/tests/template_gate.rs"))
        .collect();
    assert!(found.is_empty(), "formattings not verified: {found:?}");
}

#[test]
fn analysis_test_api_is_in_testing() {
    let lib = read(&repo().join("crates/plume-analysis/src/lib.rs"));
    assert!(
        lib.lines().any(|line| line == "pub mod testing;"),
        "plume-analysis declares no `pub mod testing;`"
    );
    // A root re-export runs from a `pub use` at the start of a line to its `;`.
    let root_uses: Vec<&str> = lib
        .split("\npub use ")
        .skip(1)
        .map(|rest| rest.split(';').next().unwrap_or(rest))
        .collect();
    assert!(!root_uses.is_empty(), "plume-analysis re-exports nothing");
    // Every name `testing` re-exports is test-only, so none may also be at
    // the root.
    let testing = read(&repo().join("crates/plume-analysis/src/testing.rs"));
    let moved: Vec<&str> = testing
        .split("\npub use ")
        .skip(1)
        .map(|rest| rest.split(';').next().unwrap_or(rest))
        .filter_map(|item| item.split_once('{').map_or(item.rsplit_once("::"), Some))
        .flat_map(|(_, names)| names.split(','))
        .map(|name| name.trim().trim_end_matches('}').trim())
        .filter(|name| !name.is_empty())
        .collect();
    assert!(
        moved.len() >= 21 && moved.contains(&"MemoryHost"),
        "`testing` re-exports fewer names than the 21 moved there: {moved:?}"
    );
    for item in root_uses {
        for name in &moved {
            assert!(
                !has_word(item, name),
                "the crate root still exports `{name}`: pub use {item};"
            );
        }
    }
}

#[test]
fn allow_attributes_are_capped() {
    // The needles are split so that this file does not match them.
    let outer = lines_with(concat!("#[", "allow("));
    assert!(
        outer.len() <= 2,
        "more than two outer allow attributes: {outer:?}"
    );
    let inner = lines_with(concat!("#![", "allow("));
    assert!(
        inner.len() <= 5,
        "more than the five inner allow attributes of `tests/common/mod.rs`: {inner:?}"
    );
    let expects = lines_with(concat!("[", "expect("));
    assert!(expects.is_empty(), "expect attributes: {expects:?}");
}

/// Neither the root manifest nor a clippy configuration file may silence or
/// loosen a lint.
#[test]
fn no_lint_is_turned_off() {
    // The lints the root manifest turns off, in any `[workspace.lints.*]` table.
    let manifest = read(&repo().join("Cargo.toml"));
    let mut in_lints = false;
    let mut allowed = BTreeSet::new();
    for line in manifest.lines().map(str::trim) {
        if line.starts_with('[') {
            in_lints = line.starts_with("[workspace.lints");
        } else if in_lints
            && !line.starts_with('#')
            && line.contains("\"allow\"")
            && let Some((name, _)) = line.split_once('=')
        {
            allowed.insert(name.trim().to_owned());
        }
    }
    assert!(
        allowed.is_empty(),
        "lints set to \"allow\" in the root manifest: {allowed:?}"
    );

    // Clippy reads its thresholds from the package directory or one above it.
    let mut dirs = crate_dirs();
    dirs.extend([repo(), repo().join("crates"), repo().join("fuzz")]);
    let configs: Vec<String> = dirs
        .iter()
        .flat_map(|dir| ["clippy.toml", ".clippy.toml"].map(|name| dir.join(name)))
        .filter(|path| path.exists())
        .map(|path| shown(&path))
        .collect();
    assert!(
        configs.is_empty(),
        "clippy configuration files: {configs:?}"
    );
}

#[test]
fn source_files_are_short() {
    const MAX_LINES: usize = 1200;
    let long: Vec<String> = crate_dirs()
        .iter()
        .flat_map(|dir| rust_files(&dir.join("src")))
        .filter_map(|path| {
            let lines = read(&path).lines().count();
            (lines > MAX_LINES).then(|| format!("{} ({lines})", shown(&path)))
        })
        .collect();
    assert!(long.is_empty(), "files over {MAX_LINES} lines: {long:#?}");
}

/// Whether `line` cites a private planning note: a numbered decision, a section
/// of the design spec, or a planning file.
fn cites_private_note(line: &str) -> bool {
    let numbered = |prefix: &str| {
        line.match_indices(prefix).any(|(start, _)| {
            let after = &line[start + prefix.len()..];
            !line[..start].ends_with(char::is_alphanumeric)
                && after.starts_with(|c: char| c.is_ascii_digit())
        })
    };
    // The needles are split so that this file does not match them.
    numbered(concat!("P", "3 "))
        || numbered(concat!("P", "4 "))
        || line.contains(concat!("spec ", "\u{a7}"))
        || line.contains(concat!("plan-", "3-decisions"))
        || line.contains(concat!("plan-", "4-decisions"))
}

#[test]
fn private_cites_are_found() {
    // `@` stands for the list's letter, so that this file has no cite.
    for (text, want) in [
        ("// see (@3 21)", true),
        ("/// @4 57: a path", true),
        ("// the design spec \u{a7}5", true),
        ("// MP@3 21", false),
        ("// @3 is a pin", false),
        ("set x \u{a7}1", false),
    ] {
        assert_eq!(cites_private_note(&text.replace('@', "P")), want, "{text}");
    }
}

/// The planning notes aren't in the repository, so a comment says what it
/// means instead of citing them.
#[test]
fn no_private_note_is_cited() {
    // Tcl that isn't plume's, what the fuzzer and cargo write, and the other
    // checkouts that Claude Code keeps in `.claude/worktrees`.
    let foreign =
        |name: &str| ["corpus", "target", "seeds", "artifacts", "worktrees"].contains(&name);
    let mut found = Vec::new();
    let mut read_files = 0;
    for root in ["crates", "docs", "fuzz", "scripts", ".claude", "CLAUDE.md"] {
        let entries = WalkDir::new(repo().join(root))
            .sort_by_file_name()
            .into_iter()
            .filter_entry(|entry| !entry.file_name().to_str().is_some_and(foreign))
            .map(|entry| entry.expect("a readable entry"))
            .filter(|entry| entry.file_type().is_file());
        for entry in entries {
            let bytes = fs::read(entry.path()).expect("a readable file");
            read_files += 1;
            for (index, line) in String::from_utf8_lossy(&bytes).lines().enumerate() {
                if cites_private_note(line) {
                    found.push(format!("{}:{}", shown(entry.path()), index + 1));
                }
            }
        }
    }
    assert!(read_files > 100, "only {read_files} files were searched");
    assert!(found.is_empty(), "cites of planning notes: {found:#?}");
}

/// Every pull request and every push to `main` runs the full gate. Another branch
/// runs as a pull request only, or the same content would run twice, and a tag
/// doesn't: `release.yml` asks for a green run of the tagged commit.
#[test]
fn ci_runs_the_gate() {
    let workflow = read(&repo().join(".github/workflows/ci.yml"));
    // The `on:` block: the indented lines under it.
    let triggers: Vec<&str> = workflow
        .lines()
        .skip_while(|line| *line != "on:")
        .skip(1)
        .take_while(|line| line.is_empty() || line.starts_with(' '))
        .map(str::trim)
        .collect();
    assert!(
        triggers.starts_with(&["push:", "branches: [main]"]),
        "the workflow does not run on the pushes to `main` alone: {triggers:?}"
    );
    // A push to a fork runs nothing here.
    assert!(
        triggers.contains(&"pull_request:"),
        "the workflow does not run on `pull_request`: {triggers:?}"
    );
    for filter in ["tags", "paths"] {
        assert!(
            !triggers.iter().any(|line| line.starts_with(filter)),
            "a `{filter}` filter changes which pushes run: {triggers:?}"
        );
    }
    assert!(
        workflow
            .lines()
            .any(|line| line.trim() == "- run: just check"),
        "no step of the workflow is `run: just check`"
    );
}

/// What `scripts/release-notes.sh` does for a version.
fn release_notes(version: &str) -> Output {
    Command::new("sh")
        .arg(repo().join("scripts/release-notes.sh"))
        .arg(version)
        .output()
        .expect("sh runs")
}

/// `release.yml` publishes a version with its section of the changelog.
#[test]
fn this_version_has_release_notes() {
    let version = env!("CARGO_PKG_VERSION");
    let done = release_notes(version);
    let notes = String::from_utf8(done.stdout).expect("the changelog is UTF-8");
    assert!(done.status.success(), "no notes for {version}");
    assert!(
        notes.lines().all(|line| line.starts_with("- ")),
        "not one line for each item: {notes}"
    );
    // A part of a version, or a pattern that matches one, is no version.
    for missing in ["99.0.0", "0.2", "0.2.", "0.2.x", ""] {
        let done = release_notes(missing);
        assert_eq!(done.status.code(), Some(1), "notes for {missing:?}");
        assert!(done.stdout.is_empty(), "notes for {missing:?}");
    }
}

/// `fuzz/` is a workspace of its own, cargo-fuzz's layout, so a build or a test
/// of plume neither builds libFuzzer nor needs a C++ compiler.
#[test]
fn fuzz_targets_are_outside_the_workspace() {
    let root = read(&repo().join("Cargo.toml"));
    assert!(
        root.lines().any(|line| line == r#"members = ["crates/*"]"#),
        "the root workspace members are no longer `crates/*` alone"
    );
    let manifest = read(&repo().join("fuzz/Cargo.toml"));
    for line in ["[workspace]", "cargo-fuzz = true"] {
        assert!(
            manifest.lines().any(|l| l == line),
            "fuzz/Cargo.toml has no `{line}`"
        );
    }
    let bins: Vec<&str> = manifest
        .split("[[bin]]")
        .skip(1)
        .filter_map(|table| table.lines().find_map(|l| l.strip_prefix("name = ")))
        .map(|name| name.trim_matches('"'))
        .collect();
    for target in ["parse", "format", "lint"] {
        assert!(
            bins.contains(&target),
            "fuzz/Cargo.toml has no `[[bin]]` named {target}: {bins:?}"
        );
        let source = repo().join(format!("fuzz/fuzz_targets/{target}.rs"));
        assert!(source.is_file(), "{} is missing", shown(&source));
    }
}

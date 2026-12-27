//! `plume.toml` in the CLI: discovery, per-file settings, `--config`,
//! `--select` and `--ignore`.

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

/// `expr {1 +}` has one `expr-syntax` finding.
const BAD: &[u8] = b"expr {1 +}\n";

const SIG: &[u8] = b"[[command]]\nname = \"foreach_in_collection\"\nargs = [{ name = \"var\", kind = \"var\", access = \"write\" }, { name = \"collection\" }, { name = \"body\", kind = \"script\" }]\n";

/// A body with a syntax error that only a `foreach_in_collection`
/// signature reveals.
const BODY: &[u8] = b"foreach_in_collection c $cells {\n    puts [x\n}\n";

fn setup(files: &[(&str, &[u8])]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    // A stray `plume.toml` above the temp dir would govern every test.
    let stray = dir.path().ancestors().map(|a| a.join("plume.toml"));
    assert!(
        stray.clone().all(|p| !p.exists()),
        "{:?}",
        stray.collect::<Vec<_>>()
    );
    for (name, content) in files {
        let p = dir.path().join(name);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(p, content).unwrap();
    }
    dir
}

/// A `plume` command run in `dir`, isolated from the developer's machine:
/// `XDG_CONFIG_HOME` and `HOME` point at `home`, and `TCLLIBPATH` is unset.
fn plume(dir: &Path, home: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_plume"));
    command
        .current_dir(dir)
        .env("XDG_CONFIG_HOME", home)
        .env("HOME", home)
        .env("PATH", "")
        .env_remove("TCLLIBPATH");
    command
}

fn run(dir: &Path, args: &[&str]) -> Output {
    let home = tempfile::tempdir().unwrap();
    plume(dir, home.path()).args(args).output().unwrap()
}

fn run_stdin(dir: &Path, args: &[&str], input: &[u8]) -> Output {
    use std::io::Write;
    let home = tempfile::tempdir().unwrap();
    let mut child = plume(dir, home.path())
        .args(args)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    child.wait_with_output().unwrap()
}

fn stdout(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn stderr(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

#[test]
fn config_ignore() {
    let d = setup(&[
        ("plume.toml", b"ignore = [\"expr-syntax\"]\n"),
        ("a.tcl", BAD),
    ]);
    let o = run(d.path(), &["check", "a.tcl"]);
    assert_eq!(o.status.code(), Some(0), "{}{}", stdout(&o), stderr(&o));
    // Without the config, the finding is there.
    let d = setup(&[("a.tcl", BAD)]);
    assert_eq!(run(d.path(), &["check", "a.tcl"]).status.code(), Some(1));
}

#[test]
fn nested_config_nearest_wins() {
    let d = setup(&[
        ("plume.toml", b"line-length = 100\n"),
        ("a.tcl", BAD),
        ("sub/plume.toml", b"ignore = [\"expr-syntax\"]\n"),
        ("sub/a.tcl", BAD),
    ]);
    let o = run(d.path(), &["check", "."]);
    assert_eq!(o.status.code(), Some(1));
    let out = stdout(&o);
    assert!(out.contains("./a.tcl:1:9: error: expr-syntax"), "{out}");
    assert!(!out.contains("sub/a.tcl"), "{out}");
}

#[test]
fn per_file_ignores() {
    let d = setup(&[
        (
            "plume.toml",
            b"[per-file-ignores]\n\"gen/**\" = [\"expr-syntax\"]\n",
        ),
        ("a.tcl", BAD),
        ("gen/a.tcl", BAD),
    ]);
    let o = run(d.path(), &["check", "."]);
    let out = stdout(&o);
    assert!(out.contains("./a.tcl:1:9"), "{out}");
    assert!(!out.contains("gen/a.tcl"), "{out}");
    assert!(out.ends_with("Found 1 problem in 1 file.\n"), "{out}");
}

#[test]
fn exclude_walk_but_not_explicit() {
    let d = setup(&[
        ("plume.toml", b"exclude = [\"gen/\"]\n"),
        ("a.tcl", b"set x 1\n"),
        ("gen/a.tcl", BAD),
    ]);
    let o = run(d.path(), &["check", "."]);
    assert_eq!(o.status.code(), Some(0), "{}", stdout(&o));
    let o = run(d.path(), &["check", "gen/a.tcl"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(stdout(&o).contains("gen/a.tcl:1:9"), "{}", stdout(&o));
}

#[test]
fn extensions() {
    let d = setup(&[
        ("plume.toml", b"extensions = [\"inc\"]\n"),
        ("x.inc", BAD),
        ("pkgIndex.tcl", BAD),
        ("y.tcl", BAD),
    ]);
    let out = stdout(&run(d.path(), &["check", "."]));
    assert!(out.contains("./x.inc:1:9"), "{out}");
    assert!(out.contains("./pkgIndex.tcl:1:9"), "{out}");
    assert!(!out.contains("y.tcl"), "{out}");
}

#[test]
fn cli_ignore_and_select() {
    let d = setup(&[("a.tcl", BAD)]);
    let o = run(d.path(), &["check", "--ignore", "expr-syntax", "a.tcl"]);
    assert_eq!(o.status.code(), Some(0), "{}", stdout(&o));
    let o = run(d.path(), &["check", "--select", "bogus", "a.tcl"]);
    assert_eq!(o.status.code(), Some(2));
    assert_eq!(stderr(&o), "plume: error: unknown rule \"bogus\"\n");
    assert_eq!(stdout(&o), "");
    let o = run(d.path(), &["check", "--ignore", "unused-variabel", "a.tcl"]);
    assert_eq!(o.status.code(), Some(2));
    assert_eq!(
        stderr(&o),
        "plume: error: unknown rule \"unused-variabel\" (did you mean \"unused-variable\"?)\n"
    );
    let o = run(d.path(), &["check", "--ignore", "syntax-error", "a.tcl"]);
    assert_eq!(o.status.code(), Some(2));
    assert_eq!(stderr(&o), "plume: error: syntax-error can't be ignored\n");
    // Items are trimmed, and empty ones dropped.
    let o = run(
        d.path(),
        &["check", "--ignore", "line-length, expr-syntax", "a.tcl"],
    );
    assert_eq!(o.status.code(), Some(0), "{}{}", stdout(&o), stderr(&o));
    let o = run(d.path(), &["check", "--select", "", "a.tcl"]);
    assert_eq!(o.status.code(), Some(1), "{}{}", stdout(&o), stderr(&o));
    let o = run(d.path(), &["check", "--ignore", " expr-syntax ,", "a.tcl"]);
    assert_eq!(o.status.code(), Some(0), "{}{}", stdout(&o), stderr(&o));
    // A comma-separated list; the CLI list replaces the config's.
    let d = setup(&[
        ("plume.toml", b"ignore = [\"expr-syntax\"]\n"),
        ("a.tcl", BAD),
    ]);
    let o = run(
        d.path(),
        &["check", "--ignore", "line-length,unused-variable", "a.tcl"],
    );
    assert_eq!(o.status.code(), Some(1), "{}", stdout(&o));
    // An empty `--ignore` is an empty list, which replaces the config's.
    let o = run(d.path(), &["check", "--ignore", "", "a.tcl"]);
    assert_eq!(o.status.code(), Some(1), "{}{}", stdout(&o), stderr(&o));
}

#[test]
fn explicit_config() {
    let d = setup(&[
        ("plume.toml", b"line-length = 100\n"),
        ("other.toml", b"ignore = [\"expr-syntax\"]\n"),
        ("a.tcl", BAD),
    ]);
    let o = run(d.path(), &["check", "--config", "other.toml", "a.tcl"]);
    assert_eq!(o.status.code(), Some(0), "{}{}", stdout(&o), stderr(&o));
    // The discovered config isn't used at all.
    let d = setup(&[
        ("plume.toml", b"ignore = [\"expr-syntax\"]\n"),
        ("other.toml", b"line-length = 100\n"),
        ("a.tcl", BAD),
    ]);
    assert_eq!(run(d.path(), &["check", "a.tcl"]).status.code(), Some(0));
    let o = run(d.path(), &["check", "--config", "other.toml", "a.tcl"]);
    assert_eq!(o.status.code(), Some(1), "{}{}", stdout(&o), stderr(&o));
    let o = run(d.path(), &["check", "--config", "missing.toml", "a.tcl"]);
    assert_eq!(o.status.code(), Some(2));
    assert!(stderr(&o).starts_with("plume: error: "), "{}", stderr(&o));
    assert!(stderr(&o).contains("missing.toml"), "{}", stderr(&o));
}

#[test]
fn explicit_config_paths_are_relative_to_the_cwd() {
    let d = setup(&[
        (
            "shared/x.toml",
            b"exclude = [\"src/skip/\"]\n[project]\nsignatures = [\"sigs.toml\"]\n",
        ),
        ("proj/sigs.toml", SIG),
        ("proj/src/skip/t.tcl", BAD),
        ("proj/src/t.tcl", BODY),
    ]);
    let o = run(
        &d.path().join("proj"),
        &["check", "--config", "../shared/x.toml", "src"],
    );
    assert_eq!(o.status.code(), Some(1), "{}{}", stdout(&o), stderr(&o));
    let out = stdout(&o);
    // `src/skip/` is anchored at the cwd, not at `shared/`.
    assert!(!out.contains("skip"), "{out}");
    // `sigs.toml` is `proj/sigs.toml`: the body is checked.
    assert!(out.contains("src/t.tcl:2:10"), "{out}");
}

#[test]
fn user_config() {
    let home = tempfile::tempdir().unwrap();
    let user = home.path().join("plume/plume.toml");
    fs::create_dir_all(user.parent().unwrap()).unwrap();
    fs::write(&user, "ignore = [\"expr-syntax\"]\n").unwrap();
    let d = setup(&[("a.tcl", BAD)]);
    let o = plume(d.path(), home.path())
        .args(["check", "a.tcl"])
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(0), "{}{}", stdout(&o), stderr(&o));
    // A project config that only extends the ignore list keeps the user's.
    fs::write(d.path().join("plume.toml"), "extend-ignore = []\n").unwrap();
    let o = plume(d.path(), home.path())
        .args(["check", "a.tcl"])
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(0), "{}{}", stdout(&o), stderr(&o));
    // `$HOME/.config` when `XDG_CONFIG_HOME` is empty.
    let other = tempfile::tempdir().unwrap();
    let user = other.path().join(".config/plume/plume.toml");
    fs::create_dir_all(user.parent().unwrap()).unwrap();
    fs::write(&user, "ignore = [\"expr-syntax\"]\n").unwrap();
    let d = setup(&[("a.tcl", BAD)]);
    let o = Command::new(env!("CARGO_BIN_EXE_plume"))
        .current_dir(d.path())
        .env("XDG_CONFIG_HOME", "")
        .env("HOME", other.path())
        .env("PATH", "")
        .env_remove("TCLLIBPATH")
        .args(["check", "a.tcl"])
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(0), "{}{}", stdout(&o), stderr(&o));
}

#[test]
fn bad_config() {
    let d = setup(&[("plume.toml", b"line-lenght = 1\n"), ("a.tcl", BAD)]);
    let o = run(d.path(), &["check", "a.tcl"]);
    assert_eq!(o.status.code(), Some(2));
    let err = stderr(&o);
    assert!(
        err.contains("plume.toml:1: unknown key \"line-lenght\" (did you mean \"line-length\"?)"),
        "{err}"
    );
    assert!(err.starts_with("plume: error: "), "{err}");
}

#[test]
fn broken_config_fails_only_its_files() {
    let d = setup(&[
        ("a.tcl", BAD),
        ("bad/plume.toml", b"line-lenght = 1\n"),
        ("bad/b.tcl", BAD),
        ("bad/c.tcl", BAD),
    ]);
    let o = run(d.path(), &["check", "."]);
    assert_eq!(o.status.code(), Some(2));
    assert!(stdout(&o).contains("./a.tcl:1:9"), "{}", stdout(&o));
    assert!(!stdout(&o).contains("bad/"), "{}", stdout(&o));
    // Reported once, not once per file.
    assert_eq!(
        stderr(&o).matches("unknown key").count(),
        1,
        "{}",
        stderr(&o)
    );
    assert_eq!(stderr(&o).lines().count(), 1, "{}", stderr(&o));
    // No file below the broken config is processed, whatever its extension.
    let d = setup(&[
        ("a.tcl", b"set x 1\n"),
        ("bad/plume.toml", b"line-lenght = 1\n"),
        ("bad/b.tcl", b"set x 1\n"),
        ("bad/c.txt", b"set x 1\n"),
        ("bad/sub/d.tcl", b"set x 1\n"),
    ]);
    let o = run(d.path(), &["format", "--check", "."]);
    assert_eq!(o.status.code(), Some(2));
    let err = stderr(&o);
    assert_eq!(err.matches("unknown key").count(), 1, "{err}");
    assert!(
        err.ends_with("0 files would be reformatted, 1 file already formatted, 1 file failed.\n"),
        "{err}"
    );
}

#[test]
fn bad_cli_signatures_fail_the_run() {
    let d = setup(&[
        ("empty/.keep", b""),
        ("a.tcl", b"set x 1\n"),
        ("b.tcl", b"set x 1\n"),
    ]);
    for args in [
        &["check", "empty", "--signatures", "nope.toml"][..],
        &["format", "--check", "empty", "--signatures", "nope.toml"],
        &[
            "format",
            "--check",
            "a.tcl",
            "b.tcl",
            "--signatures",
            "nope.toml",
        ],
        &["check", "a.tcl", "b.tcl", "--signatures", "nope.toml"],
    ] {
        let o = run(d.path(), args);
        assert_eq!(o.status.code(), Some(2), "{args:?}");
        assert_eq!(stdout(&o), "", "{args:?}");
        let err = stderr(&o);
        assert_eq!(err.lines().count(), 1, "{args:?}: {err}");
        assert!(err.starts_with("plume: error: "), "{args:?}: {err}");
        assert!(err.contains("nope.toml"), "{args:?}: {err}");
    }
}

#[test]
fn named_excluded_directory_is_walked() {
    let d = setup(&[
        ("plume.toml", b"exclude = [\"gen/\"]\n"),
        ("a.tcl", b"set x 1\n"),
        ("gen/a.tcl", BAD),
    ]);
    // A directory named on the command line isn't excluded by its own name.
    let o = run(d.path(), &["check", "gen"]);
    assert_eq!(o.status.code(), Some(1), "{}{}", stdout(&o), stderr(&o));
    assert!(stdout(&o).contains("gen/a.tcl:1:9"), "{}", stdout(&o));
    let o = run(d.path(), &["check", "."]);
    assert_eq!(o.status.code(), Some(0), "{}", stdout(&o));
    // Patterns still apply below it.
    fs::write(d.path().join("plume.toml"), "exclude = [\"gen/sub/\"]\n").unwrap();
    fs::create_dir_all(d.path().join("gen/sub")).unwrap();
    fs::write(d.path().join("gen/sub/b.tcl"), BAD).unwrap();
    let o = run(d.path(), &["check", "gen"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(stdout(&o).contains("gen/a.tcl:1:9"), "{}", stdout(&o));
    assert!(!stdout(&o).contains("sub"), "{}", stdout(&o));
}

#[test]
fn named_excluded_directory_is_formatted() {
    let d = setup(&[
        ("plume.toml", b"exclude = [\"gen/\"]\n"),
        ("a.tcl", b"set x 1\n"),
        ("gen/a.tcl", b"set  x 1\n"),
    ]);
    let o = run(d.path(), &["format", "--check", "gen"]);
    assert_eq!(o.status.code(), Some(1), "{}{}", stdout(&o), stderr(&o));
    assert_eq!(stdout(&o), "would reformat gen/a.tcl\n");
    let o = run(d.path(), &["format", "--check", "."]);
    assert_eq!(o.status.code(), Some(0), "{}{}", stdout(&o), stderr(&o));
    fs::write(d.path().join("plume.toml"), "exclude = [\"gen/sub/\"]\n").unwrap();
    fs::create_dir_all(d.path().join("gen/sub")).unwrap();
    fs::write(d.path().join("gen/sub/b.tcl"), "set  x 1\n").unwrap();
    let o = run(d.path(), &["format", "--check", "gen"]);
    assert_eq!(o.status.code(), Some(1));
    assert_eq!(stdout(&o), "would reformat gen/a.tcl\n");
}

#[test]
fn stdin_filename_discovers_config() {
    let d = setup(&[("sub/plume.toml", b"ignore = [\"expr-syntax\"]\n")]);
    let o = run_stdin(
        d.path(),
        &["check", "-", "--stdin-filename", "sub/x.tcl"],
        BAD,
    );
    assert_eq!(o.status.code(), Some(0), "{}{}", stdout(&o), stderr(&o));
    // Without the filename, the cwd's settings apply.
    let o = run_stdin(d.path(), &["check", "-"], BAD);
    assert_eq!(o.status.code(), Some(1));
    // per-file-ignores match the stdin filename.
    let d = setup(&[(
        "plume.toml",
        b"[per-file-ignores]\n\"gen/**\" = [\"expr-syntax\"]\n",
    )]);
    let o = run_stdin(
        d.path(),
        &["check", "-", "--stdin-filename", "gen/x.tcl"],
        BAD,
    );
    assert_eq!(o.status.code(), Some(0), "{}{}", stdout(&o), stderr(&o));
}

#[test]
fn config_signatures() {
    let d = setup(&[
        (
            "sub/plume.toml",
            b"[project]\nsignatures = [\"sig.toml\"]\n",
        ),
        ("sub/sig.toml", SIG),
        ("sub/t.tcl", BODY),
    ]);
    // Run from the parent: the path is relative to the config's directory.
    let o = run(d.path(), &["check", "sub/t.tcl"]);
    assert_eq!(o.status.code(), Some(1), "{}{}", stdout(&o), stderr(&o));
    assert!(stdout(&o).contains("sub/t.tcl:2:10"), "{}", stdout(&o));
    // A broken signature file is an error.
    fs::write(d.path().join("sub/sig.toml"), "[[command]]\n").unwrap();
    let o = run(d.path(), &["check", "sub/t.tcl"]);
    assert_eq!(o.status.code(), Some(2));
    assert!(stderr(&o).contains("sig.toml"), "{}", stderr(&o));
}

#[test]
fn format_respects_config() {
    let d = setup(&[
        (
            "plume.toml",
            b"exclude = [\"gen/\"]\n[project]\nsignatures = [\"sig.toml\"]\n",
        ),
        ("sig.toml", SIG),
        ("gen/a.tcl", b"set  x 1\n"),
        ("b.tcl", b"foreach_in_collection c $cs {\nputs $c\n}\n"),
    ]);
    let o = run(d.path(), &["format", "."]);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    assert_eq!(
        fs::read_to_string(d.path().join("gen/a.tcl")).unwrap(),
        "set  x 1\n"
    );
    assert_eq!(
        fs::read_to_string(d.path().join("b.tcl")).unwrap(),
        "foreach_in_collection c $cs {\n    puts $c\n}\n"
    );
    // stdin uses the settings of the stdin filename's directory.
    let o = run_stdin(
        d.path(),
        &["format", "-", "--stdin-filename", "c.tcl"],
        b"foreach_in_collection c $cs {\nputs $c\n}\n",
    );
    assert_eq!(
        stdout(&o),
        "foreach_in_collection c $cs {\n    puts $c\n}\n"
    );
}

#[test]
fn dedup_paths() {
    let d = setup(&[("a.tcl", BAD)]);
    let o = run(d.path(), &["check", ".", "a.tcl"]);
    let out = stdout(&o);
    assert_eq!(out.matches("expr-syntax").count(), 1, "{out}");
    assert!(out.contains("./a.tcl:1:9"), "{out}");
}

/// One `redefined-builtin` finding (`standard`) and one `unused-parameter`
/// (`strict`).
const MODES: &[u8] = b"proc lmap {a} {}\n";

/// The rules `plume check args` reports in `d`, in output order.
#[track_caller]
fn rules_reported(d: &tempfile::TempDir, args: &[&str]) -> Vec<String> {
    let o = run(d.path(), args);
    assert!(matches!(o.status.code(), Some(0 | 1)), "{}", stderr(&o));
    stdout(&o)
        .lines()
        .filter_map(|line| line.strip_prefix("a.tcl:"))
        .filter_map(|rest| rest.split_whitespace().nth(2))
        .map(str::to_owned)
        .collect()
}

#[test]
fn modes() {
    let d = setup(&[("a.tcl", MODES)]);
    assert_eq!(
        rules_reported(&d, &["check", "a.tcl"]),
        ["redefined-builtin"]
    );
    assert_eq!(
        rules_reported(&d, &["check", "--mode", "strict", "a.tcl"]),
        ["redefined-builtin", "unused-parameter"]
    );
    let d = setup(&[("plume.toml", b"mode = \"minimal\"\n"), ("a.tcl", MODES)]);
    assert_eq!(rules_reported(&d, &["check", "a.tcl"]), [] as [&str; 0]);
    // `--mode` replaces the config's mode.
    assert_eq!(
        rules_reported(&d, &["check", "--mode", "standard", "a.tcl"]),
        ["redefined-builtin"]
    );
    // `select` applies on top of the mode.
    assert_eq!(
        rules_reported(&d, &["check", "--select", "unused-parameter", "a.tcl"]),
        ["unused-parameter"]
    );
}

#[test]
fn bad_modes_are_errors() {
    let d = setup(&[("a.tcl", MODES)]);
    let o = run(d.path(), &["check", "--mode", "strct", "a.tcl"]);
    assert_eq!(o.status.code(), Some(2));
    assert_eq!(
        stderr(&o),
        "plume: error: unknown mode \"strct\" (did you mean \"strict\"?)\n"
    );
    assert_eq!(stdout(&o), "");
    let d = setup(&[("plume.toml", b"mode = \"all\"\n"), ("a.tcl", MODES)]);
    let o = run(d.path(), &["check", "a.tcl"]);
    assert_eq!(o.status.code(), Some(2));
    assert!(
        stderr(&o).ends_with("plume.toml:1: unknown mode \"all\"\n"),
        "{}",
        stderr(&o)
    );
}

/// The files `check .` run in `dir` reports, each with one finding.
fn reported(dir: &Path, args: &[&str]) -> Vec<String> {
    let o = run(dir, args);
    assert_ne!(o.status.code(), Some(2), "{}", stderr(&o));
    stdout(&o)
        .lines()
        .filter_map(|line| line.split_once(':'))
        .filter(|(path, _)| Path::new(path).extension().is_some_and(|ext| ext == "tcl"))
        .map(|(path, _)| path.trim_start_matches("./").to_owned())
        .collect()
}

/// `.gitignore` files, from the repository's top down, a deeper one winning.
#[test]
fn gitignore_is_honoured() {
    let files: &[(&str, &[u8])] = &[
        (".git/HEAD", b""),
        (
            ".gitignore",
            b"runs/\n*.log.tcl\n/top.tcl\nsub/gen/*\n!sub/gen/keep.tcl\n",
        ),
        ("a.tcl", BAD),
        ("top.tcl", BAD),
        ("x.log.tcl", BAD),
        ("runs/a.tcl", BAD),
        ("sub/runs/a.tcl", BAD),
        ("sub/top.tcl", BAD),
        ("sub/gen/a.tcl", BAD),
        ("sub/gen/keep.tcl", BAD),
        ("deep/.gitignore", b"!x.log.tcl\nb.tcl\n"),
        ("deep/x.log.tcl", BAD),
        ("deep/b.tcl", BAD),
    ];
    let d = setup(files);
    let kept = ["a.tcl", "deep/x.log.tcl", "sub/gen/keep.tcl", "sub/top.tcl"];
    assert_eq!(reported(d.path(), &["check", "."]), kept);
    // `format` collects files the same way.
    fs::write(d.path().join("runs/b.tcl"), "set  x 1\n").unwrap();
    let o = run(d.path(), &["format", "--check", "."]);
    assert!(!stdout(&o).contains("runs"), "{}", stdout(&o));
    // A named path is checked, and below a named directory only patterns
    // that match below it count.
    assert_eq!(reported(d.path(), &["check", "top.tcl"]), ["top.tcl"]);
    assert_eq!(reported(d.path(), &["check", "runs"]), ["runs/a.tcl"]);
    assert_eq!(
        reported(d.path(), &["check", "sub/gen"]),
        ["sub/gen/keep.tcl"]
    );
    // A directory below the top: the files above it still count.
    assert_eq!(
        reported(&d.path().join("sub"), &["check", "."]),
        ["gen/keep.tcl", "top.tcl"]
    );
    // The key turns it off.
    fs::write(d.path().join("plume.toml"), "respect-gitignore = false\n").unwrap();
    assert_eq!(reported(d.path(), &["check", "."]).len(), 10);
    // Without a repository no `.gitignore` counts.
    fs::remove_file(d.path().join("plume.toml")).unwrap();
    fs::remove_dir_all(d.path().join(".git")).unwrap();
    assert_eq!(reported(d.path(), &["check", "."]).len(), 10);
}

/// `--force-exclude`: a named path is left out where a walk would leave it out.
#[test]
fn force_exclude_leaves_out_named_paths() {
    let files: &[(&str, &[u8])] = &[
        (
            "plume.toml",
            b"exclude = [\"vendor/\", \"*_old.tcl\", \"!vendor/keep.tcl\"]\n",
        ),
        ("a.tcl", BAD),
        ("b_old.tcl", BAD),
        ("vendor/a.tcl", BAD),
        ("vendor/keep.tcl", BAD),
        // A project of its own, as a submodule has.
        ("vendor/lib/plume.toml", b""),
        ("vendor/lib/a.tcl", BAD),
        ("src/a.tcl", BAD),
        ("notes.inc", BAD),
    ];
    let d = setup(files);
    let named = [
        "check",
        "a.tcl",
        "b_old.tcl",
        "vendor/a.tcl",
        "vendor/keep.tcl",
        "vendor/lib/a.tcl",
        "src",
        "vendor",
    ];
    // Without the flag nothing named is left out.
    assert_eq!(reported(d.path(), &named).len(), 6);
    let forced = [&named[..], &["--force-exclude"]].concat();
    assert_eq!(reported(d.path(), &forced), ["a.tcl", "src/a.tcl"]);
    // Only patterns count: the extension of a named file doesn't.
    let o = run(d.path(), &["check", "--force-exclude", "notes.inc"]);
    assert_eq!(o.status.code(), Some(1), "{}{}", stdout(&o), stderr(&o));
    // An absolute path, and one with `..` in it.
    let absolute = d.path().join("vendor/a.tcl");
    for path in [absolute.to_str().unwrap(), "src/../vendor/a.tcl"] {
        let o = run(d.path(), &["check", "--force-exclude", path]);
        assert_eq!(o.status.code(), Some(0), "{path}: {}", stdout(&o));
        assert_eq!(stdout(&o), "All checks passed.\n", "{path}");
    }
    // From inside the excluded directory: the project's config still counts.
    let o = run(
        &d.path().join("vendor"),
        &["check", "--force-exclude", "a.tcl"],
    );
    assert_eq!(o.status.code(), Some(0), "{}", stdout(&o));
    let o = run(&d.path().join("vendor"), &["check", "--force-exclude"]);
    assert_eq!(o.status.code(), Some(0), "{}", stdout(&o));
    // But not the config above another project that is worked in.
    let lib = d.path().join("vendor/lib");
    assert_eq!(
        reported(&lib, &["check", "--force-exclude", "a.tcl"]),
        ["a.tcl"]
    );
    // A missing file is an error still.
    let o = run(d.path(), &["check", "--force-exclude", "nope.tcl"]);
    assert_eq!(o.status.code(), Some(2));
    // `--config` excludes against the current directory.
    fs::write(d.path().join("other.toml"), "exclude = [\"src/\"]\n").unwrap();
    let o = run(
        d.path(),
        &[
            "check",
            "--force-exclude",
            "--config",
            "other.toml",
            "src/a.tcl",
        ],
    );
    assert_eq!(o.status.code(), Some(0), "{}{}", stdout(&o), stderr(&o));
}

#[test]
fn force_exclude_leaves_files_unwritten() {
    let d = setup(&[
        ("plume.toml", b"exclude = [\"vendor/\"]\n"),
        ("a.tcl", b"set  x {a}\n"),
        ("vendor/a.tcl", b"set  x {a} \n"),
    ]);
    let text = |name: &str| fs::read_to_string(d.path().join(name)).unwrap();
    for command in [
        &["format"][..],
        &["check", "--fix", "--select", "trailing-whitespace"],
    ] {
        let args = [command, &["--force-exclude", "a.tcl", "vendor/a.tcl"]].concat();
        let o = run(d.path(), &args);
        assert_eq!(o.status.code(), Some(0), "{}{}", stdout(&o), stderr(&o));
        assert_eq!(text("vendor/a.tcl"), "set  x {a} \n", "{command:?}");
    }
    assert_eq!(text("a.tcl"), "set x {a}\n");
    let o = run(d.path(), &["format", "--force-exclude", "vendor/a.tcl"]);
    assert_eq!(stderr(&o), "0 files reformatted, 0 files left unchanged.\n");
    // The flag is what kept it.
    run(d.path(), &["format", "vendor/a.tcl"]);
    assert_eq!(text("vendor/a.tcl"), "set x {a}\n");
}

/// `.gitignore` counts under `--force-exclude` as it does in a walk.
#[test]
fn force_exclude_honours_gitignore() {
    let files: &[(&str, &[u8])] = &[
        (".git/HEAD", b""),
        (".gitignore", b"runs/\ntrees/\n/top.tcl\n!runs/keep.tcl\n"),
        ("a.tcl", BAD),
        ("top.tcl", BAD),
        ("runs/keep.tcl", BAD),
        // A checkout of its own in an ignored directory, as a worktree is.
        ("trees/one/.git", b"gitdir: elsewhere\n"),
        ("trees/one/a.tcl", BAD),
    ];
    let d = setup(files);
    let forced = [
        "check",
        "--force-exclude",
        "a.tcl",
        "top.tcl",
        "runs/keep.tcl",
        "trees/one/a.tcl",
    ];
    assert_eq!(reported(d.path(), &forced), ["a.tcl"]);
    // Worked in, the inner checkout is a project like any other.
    assert_eq!(
        reported(
            &d.path().join("trees/one"),
            &["check", "--force-exclude", "a.tcl"]
        ),
        ["a.tcl"]
    );
    fs::write(d.path().join("plume.toml"), "respect-gitignore = false\n").unwrap();
    assert_eq!(reported(d.path(), &forced).len(), 4);
}

/// Stdin named as a left out file: nothing is found in it, and it comes out
/// as it went in.
#[test]
fn force_exclude_on_stdin() {
    let d = setup(&[("plume.toml", b"exclude = [\"vendor/\"]\n")]);
    // Not UTF-8, which `format` refuses otherwise.
    let text = b"set  x {\xff\n";
    let named = ["--force-exclude", "--stdin-filename", "vendor/a.tcl", "-"];
    let go = |command: &[&str]| run_stdin(d.path(), &[command, &named].concat(), text);
    for command in [&["format"][..], &["check", "--fix"]] {
        let o = go(command);
        assert_eq!(o.status.code(), Some(0), "{command:?}: {}", stderr(&o));
        assert_eq!(o.stdout, text, "{command:?}");
    }
    for command in [
        &["format", "--check"][..],
        &["format", "--diff"],
        &["check", "--fix", "--diff"],
    ] {
        let o = go(command);
        assert_eq!(o.status.code(), Some(0), "{command:?}: {}", stderr(&o));
        assert_eq!(stdout(&o), "", "{command:?}");
    }
    assert_eq!(stdout(&go(&["check"])), "All checks passed.\n");
    assert_eq!(stdout(&go(&["check", "--format", "json"])), "[]\n");
    // Another name, or none, is read as ever.
    for args in [
        &["check", "--force-exclude", "--stdin-filename", "a.tcl", "-"][..],
        &["check", "--force-exclude", "-"],
    ] {
        let o = run_stdin(d.path(), args, text);
        assert_eq!(o.status.code(), Some(1), "{args:?}");
    }
}

/// Whether a file is excluded can't be told from a broken config, so it is
/// left alone.
#[test]
fn force_exclude_with_a_broken_config() {
    let d = setup(&[
        ("plume.toml", b"exlude = [\"vendor/\"]\n"),
        ("vendor/lib/plume.toml", b""),
        ("vendor/lib/a.tcl", b"set  x 1\n"),
        ("vendor/lib/b.tcl", b"set  x 1\n"),
    ]);
    let o = run(
        d.path(),
        &[
            "format",
            "--force-exclude",
            "vendor/lib/a.tcl",
            "vendor/lib/b.tcl",
        ],
    );
    assert_eq!(o.status.code(), Some(2));
    let err = stderr(&o);
    assert_eq!(err.matches("unknown key").count(), 1, "{err}");
    let text = fs::read_to_string(d.path().join("vendor/lib/a.tcl")).unwrap();
    assert_eq!(text, "set  x 1\n");
    let o = run_stdin(
        d.path(),
        &[
            "format",
            "--force-exclude",
            "--stdin-filename",
            "vendor/lib/a.tcl",
            "-",
        ],
        b"set  x 1\n",
    );
    assert_eq!((o.status.code(), stdout(&o).as_str()), (Some(2), ""));
    // A broken config below a directory that is left out isn't on the way.
    fs::write(d.path().join("plume.toml"), "exclude = [\"vendor/\"]\n").unwrap();
    fs::write(d.path().join("vendor/lib/plume.toml"), "bogus = 1\n").unwrap();
    let args = ["format", "--force-exclude", "vendor/lib/a.tcl"];
    let o = run(d.path(), &args);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    // It is when nothing leaves the directory out.
    fs::write(d.path().join("plume.toml"), "").unwrap();
    let o = run(d.path(), &args);
    assert_eq!(o.status.code(), Some(2), "{}", stderr(&o));
}

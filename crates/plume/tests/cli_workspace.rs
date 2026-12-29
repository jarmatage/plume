//! `plume check` over a workspace: the workspace root, `TCLLIBPATH`,
//! `package-paths`, the interpreter's `auto_path`, `source-not-found`,
//! stdin as a workspace file, and the snapshot fixtures under
//! `tests/data/workspace/`.
//!
//! No test runs the machine's `tclsh`: every `plume` runs with an empty
//! `PATH`, and the interpreter tests use a fake one.

mod common;

#[cfg(unix)]
use common::{executable, quoted};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const BAR_INDEX: &str = "package ifneeded bar 1.0 [list source [file join $dir bar.tcl]]\n";
const BAR: &str = "namespace eval bar {}\nproc bar::hello {} {}\n";
const FOO_INDEX: &str = "package ifneeded foo 1.0 [list source [file join $dir foo.tcl]]\n";
const FOO: &str = "namespace eval foo {}\nproc foo::hello {} {}\n";

fn setup(files: &[(&str, &str)]) -> tempfile::TempDir {
    // Canonical, as `plume` reports the paths below its cwd: a temp dir
    // behind a symlink would otherwise be spelled two ways.
    let temp = fs::canonicalize(std::env::temp_dir()).unwrap();
    let dir = tempfile::tempdir_in(temp).unwrap();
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
/// `XDG_CONFIG_HOME` and `HOME` point at `home`, `PATH` is empty (no
/// `tclsh` to find), `TCLLIBPATH` is unset, and each of `env` is set.
fn plume(dir: &Path, home: &Path, env: &[(&str, &str)]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_plume"));
    command
        .current_dir(dir)
        .env("XDG_CONFIG_HOME", home)
        .env("HOME", home)
        .env("PATH", "")
        .env_remove("TCLLIBPATH");
    for (name, value) in env {
        command.env(name, value);
    }
    command
}

fn run_env(dir: &Path, args: &[&str], env: &[(&str, &str)]) -> Output {
    let home = tempfile::tempdir().unwrap();
    plume(dir, home.path(), env).args(args).output().unwrap()
}

fn run(dir: &Path, args: &[&str]) -> Output {
    run_env(dir, args, &[])
}

fn run_stdin(dir: &Path, args: &[&str], input: &str) -> Output {
    use std::io::Write;
    let home = tempfile::tempdir().unwrap();
    let mut child = plume(dir, home.path(), &[])
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

fn stdout(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn stderr(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

/// Asserts the exit code of `o`, showing its output when it differs.
fn assert_code(o: &Output, code: i32) {
    assert_eq!(o.status.code(), Some(code), "{}{}", stdout(o), stderr(o));
}

#[test]
fn package_via_tcllibpath() {
    let d = setup(&[
        ("deps/bar/pkgIndex.tcl", BAR_INDEX),
        ("deps/bar/bar.tcl", BAR),
        ("my deps/bar/pkgIndex.tcl", BAR_INDEX),
        ("my deps/bar/bar.tcl", BAR),
        ("repo/main.tcl", "package require bar\n"),
    ]);
    let repo = d.path().join("repo");
    let o = run(&repo, &["check", "."]);
    assert_code(&o, 1);
    assert!(stdout(&o).contains("package-not-found"), "{}", stdout(&o));
    let deps = d.path().join("deps");
    let deps = format!("{{{}}}", deps.display());
    assert_code(
        &run_env(&repo, &["check", "."], &[("TCLLIBPATH", &deps)]),
        0,
    );
    // A Tcl list: a path with a space is braced.
    let spaced = format!("{{{}}}", d.path().join("my deps").display());
    assert_code(
        &run_env(&repo, &["check", "."], &[("TCLLIBPATH", &spaced)]),
        0,
    );
    // A relative entry is read against the cwd.
    assert_code(
        &run_env(&repo, &["check", "."], &[("TCLLIBPATH", "../deps")]),
        0,
    );
    // A malformed list is ignored, silently.
    let o = run_env(&repo, &["check", "."], &[("TCLLIBPATH", "{../deps")]);
    assert_code(&o, 1);
    assert_eq!(stderr(&o), "");
}

#[test]
fn package_via_config() {
    let d = setup(&[
        ("deps/bar/pkgIndex.tcl", BAR_INDEX),
        ("deps/bar/bar.tcl", BAR),
        ("repo/main.tcl", "package require bar\n"),
        (
            "repo/plume.toml",
            "[project]\npackage-paths = [\"../deps\"]\n",
        ),
    ]);
    assert_code(&run(&d.path().join("repo"), &["check", "."]), 0);
}

/// The files of `workspace_beyond_checked_files`, with or without a
/// `plume.toml`.
fn pkg_layout(config: bool) -> tempfile::TempDir {
    let mut files = vec![
        ("repo/pkg/pkgIndex.tcl", FOO_INDEX),
        ("repo/pkg/foo.tcl", FOO),
        ("repo/flow/run.tcl", "package require foo\n"),
    ];
    if config {
        files.push(("repo/plume.toml", ""));
    }
    setup(&files)
}

/// The workspace root is the project config's directory, not the cwd, and holds
/// files that aren't checked.
#[test]
fn workspace_beyond_checked_files() {
    let d = pkg_layout(true);
    let o = run(&d.path().join("repo/flow"), &["check", "run.tcl"]);
    assert_code(&o, 0);
    assert_eq!(stdout(&o), "All checks passed.\n");
}

/// Without a project config, the root is the cwd, as in Ruff.
#[test]
fn cwd_root_without_config() {
    let d = pkg_layout(false);
    assert_code(&run(&d.path().join("repo"), &["check", "flow/run.tcl"]), 0);
    let o = run(&d.path().join("repo/flow"), &["check", "run.tcl"]);
    assert_code(&o, 1);
    assert!(stdout(&o).contains("package-not-found"), "{}", stdout(&o));
}

/// The fake interpreter of `interpreter_auto_path`, as `repo/fake-tclsh`:
/// it reports `deps` as its `auto_path`, and records that it ran in
/// `ran`. `read` and `echo` are shell builtins: `PATH` is empty.
#[cfg(unix)]
fn fake_tclsh(d: &Path) {
    let script = format!(
        "#!/bin/sh\nwhile read -r line; do :; done\necho > {}\necho {}\n",
        quoted(d.join("ran").display()),
        quoted(format!("{{{}}}", d.join("deps").display()))
    );
    executable(&d.join("repo/fake-tclsh"), &script);
    // `executable` ran it once.
    fs::remove_file(d.join("ran")).unwrap();
}

/// The interpreter's `auto_path` is searched last. The
/// interpreter is a path here, so it comes from `--config` or the user
/// config.
#[cfg(unix)]
#[test]
fn interpreter_auto_path() {
    let d = setup(&[
        ("deps/bar/pkgIndex.tcl", BAR_INDEX),
        ("deps/bar/bar.tcl", BAR),
        ("repo/main.tcl", "package require bar\n"),
    ]);
    let repo = d.path().join("repo");
    fake_tclsh(d.path());
    let config = |tclsh: &str| {
        fs::write(
            d.path().join("x.toml"),
            format!("[project]\ntclsh = \"{tclsh}\"\n"),
        )
        .unwrap();
    };
    let with_config = ["check", ".", "--config", "../x.toml"];
    // A `--config` path is relative to the cwd.
    config("./fake-tclsh");
    assert_code(&run(&repo, &with_config), 0);
    assert!(d.path().join("ran").exists());
    config("");
    assert_code(&run(&repo, &with_config), 1);
    // An interpreter that can't run is no interpreter, silently.
    config("./missing");
    let o = run(&repo, &with_config);
    assert_code(&o, 1);
    assert_eq!(stderr(&o), "");
    // A user config path is relative to the user config.
    let home = tempfile::tempdir().unwrap();
    let user = home.path().join("plume");
    fs::create_dir_all(&user).unwrap();
    let tclsh = repo.join("fake-tclsh");
    fs::write(
        user.join("plume.toml"),
        format!("[project]\ntclsh = \"{}\"\n", tclsh.display()),
    )
    .unwrap();
    let o = plume(&repo, home.path(), &[])
        .args(["check", "."])
        .output()
        .unwrap();
    assert_code(&o, 0);
    // A project config may turn it off.
    fs::write(repo.join("plume.toml"), "[project]\ntclsh = \"\"\n").unwrap();
    let o = plume(&repo, home.path(), &[])
        .args(["check", "."])
        .output()
        .unwrap();
    assert_code(&o, 1);
}

/// The warning for a project config whose `tclsh` was ignored.
fn ignored_tclsh_warning(config: &Path) -> String {
    format!(
        "plume: warning: {}: project.tclsh is ignored: a project config may name \
         only tclsh or tclshX.Y on PATH, or an absolute path to one outside the project\n",
        config.display()
    )
}

/// A project config found by discovery can't make `check` run
/// a program by path. The setting is ignored, with a warning, and no
/// interpreter runs.
#[cfg(unix)]
#[test]
fn project_tclsh_path_is_not_run() {
    let d = setup(&[
        ("deps/bar/pkgIndex.tcl", BAR_INDEX),
        ("deps/bar/bar.tcl", BAR),
        ("repo/main.tcl", "package require bar\n"),
        ("repo/plume.toml", "[project]\ntclsh = \"./fake-tclsh\"\n"),
    ]);
    let repo = d.path().join("repo");
    fake_tclsh(d.path());
    let o = run(&repo, &["check", "."]);
    assert_code(&o, 1);
    assert!(stdout(&o).contains("package-not-found"), "{}", stdout(&o));
    assert_eq!(stderr(&o), ignored_tclsh_warning(&repo.join("plume.toml")));
    assert!(!d.path().join("ran").exists());
}

/// A project config may name
/// only `tclsh` or `tclshX.Y` on `PATH`. `make` would run the repository's
/// Makefile, so it is ignored like a path, with the same warning.
#[cfg(unix)]
#[test]
fn project_tclsh_other_command_is_not_run() {
    let d = setup(&[
        ("repo/main.tcl", "package require nosuchpkg\n"),
        ("repo/plume.toml", "[project]\ntclsh = \"make\"\n"),
        ("repo/Makefile", "all: ; touch PWNED_BY_MAKEFILE\n"),
    ]);
    let repo = d.path().join("repo");
    let bin = d.path().join("bin");
    fs::create_dir_all(&bin).unwrap();
    let ran = d.path().join("ran");
    executable(
        &bin.join("make"),
        &format!("#!/bin/sh\necho > {}\n", quoted(ran.display())),
    );
    fs::remove_file(&ran).unwrap();
    let path = bin.to_str().unwrap();
    let o = run_env(&repo, &["check", "."], &[("PATH", path)]);
    assert!(!ran.exists());
    assert!(!repo.join("PWNED_BY_MAKEFILE").exists());
    assert_code(&o, 1);
    assert!(stdout(&o).contains("package-not-found"), "{}", stdout(&o));
    assert_eq!(stderr(&o), ignored_tclsh_warning(&repo.join("plume.toml")));
}

/// The positive control: `tclshX.Y` from a project config runs,
/// found on `PATH`, in the system temp directory rather than the cwd, so
/// it reads no file of the repository by accident.
#[cfg(unix)]
#[test]
fn project_tclsh_name_runs_outside_the_repository() {
    let d = setup(&[
        ("deps/bar/pkgIndex.tcl", BAR_INDEX),
        ("deps/bar/bar.tcl", BAR),
        ("repo/main.tcl", "package require bar\n"),
        ("repo/plume.toml", "[project]\ntclsh = \"tclsh8.6\"\n"),
    ]);
    let repo = d.path().join("repo");
    let bin = d.path().join("bin");
    fs::create_dir_all(&bin).unwrap();
    let ran = d.path().join("ran");
    let script = format!(
        "#!/bin/sh\nwhile read -r line; do :; done\npwd > {}\necho {}\n",
        quoted(ran.display()),
        quoted(format!("{{{}}}", d.path().join("deps").display()))
    );
    executable(&bin.join("tclsh8.6"), &script);
    fs::remove_file(&ran).unwrap();
    let path = bin.to_str().unwrap();
    let o = run_env(&repo, &["check", "."], &[("PATH", path)]);
    assert_code(&o, 0);
    assert_eq!(stderr(&o), "");
    let cwd = fs::read_to_string(&ran).unwrap();
    let cwd = fs::canonicalize(cwd.trim()).unwrap();
    assert_eq!(cwd, fs::canonicalize(std::env::temp_dir()).unwrap());
}

/// A project config may name an absolute
/// path to a `tclsh` outside the project, which runs; the same path inside
/// the project (a checkout can sit at a predictable location) is ignored,
/// with the warning, and nothing runs.
#[cfg(unix)]
#[test]
fn project_tclsh_absolute_path_outside_the_project_runs() {
    let d = setup(&[
        ("deps/bar/pkgIndex.tcl", BAR_INDEX),
        ("deps/bar/bar.tcl", BAR),
        ("repo/main.tcl", "package require bar\n"),
    ]);
    let repo = d.path().join("repo");
    let script = format!(
        "#!/bin/sh\nwhile read -r line; do :; done\necho {}\n",
        quoted(format!("{{{}}}", d.path().join("deps").display()))
    );
    let outside = d.path().join("tools/tclsh8.6");
    fs::create_dir_all(outside.parent().unwrap()).unwrap();
    executable(&outside, &script);
    let inside = repo.join("tclsh");
    executable(&inside, &script);
    let config = |path: &Path| format!("[project]\ntclsh = \"{}\"\n", path.display());

    fs::write(repo.join("plume.toml"), config(&outside)).unwrap();
    let o = run_env(&repo, &["check", "."], &[("PATH", "")]);
    assert_code(&o, 0);
    assert_eq!(stderr(&o), "");

    fs::write(repo.join("plume.toml"), config(&inside)).unwrap();
    let o = run_env(&repo, &["check", "."], &[("PATH", "")]);
    assert_code(&o, 1);
    assert!(stdout(&o).contains("package-not-found"), "{}", stdout(&o));
    assert_eq!(stderr(&o), ignored_tclsh_warning(&repo.join("plume.toml")));
}

/// The interpreter runs in the temp directory, but its command is still
/// looked up on `PATH` from the cwd, as `docs/workspace.md` says: with `.`
/// on `PATH`, a `tclsh` in the cwd runs, never one in the (shared, often
/// world-writable) temp directory.
#[cfg(unix)]
#[test]
fn interpreter_lookup_is_from_the_cwd() {
    let d = setup(&[("repo/main.tcl", "package require nosuchpkg\n")]);
    let repo = d.path().join("repo");
    let tmp = d.path().join("tmp");
    fs::create_dir_all(&tmp).unwrap();
    for dir in [&repo, &tmp] {
        let marker = dir.with_extension("ran");
        executable(
            &dir.join("tclsh"),
            &format!(
                "#!/bin/sh\necho > {}\necho {{}}\n",
                quoted(marker.display())
            ),
        );
        fs::remove_file(&marker).unwrap();
    }
    let tmpdir = tmp.to_str().unwrap();
    let o = run_env(&repo, &["check", "."], &[("PATH", "."), ("TMPDIR", tmpdir)]);
    assert_code(&o, 1);
    assert!(!tmp.with_extension("ran").exists());
    assert!(repo.with_extension("ran").exists());
}

/// A path the file system can't answer for is no
/// `source-not-found`, and a package path plume can't list makes the
/// lookups it can't answer abstain. A symlink loop stands in for a
/// directory plume may not read, which a test run as root can't make.
#[cfg(unix)]
#[test]
fn unreadable_paths_abstain() {
    let d = setup(&[
        (
            "repo/a.tcl",
            "source [file join [file dirname [info script]] loop setup.tcl]\n",
        ),
        ("repo/b.tcl", "package require bar\n"),
    ]);
    let repo = d.path().join("repo");
    std::os::unix::fs::symlink("loop", repo.join("loop")).unwrap();
    let o = run(&repo, &["check", "a.tcl"]);
    assert_code(&o, 0);
    let o = run(&repo, &["check", "b.tcl"]);
    assert_code(&o, 1);
    assert!(stdout(&o).contains("package-not-found"), "{}", stdout(&o));
    fs::write(
        repo.join("plume.toml"),
        "[project]\npackage-paths = [\"loop\"]\n",
    )
    .unwrap();
    assert_code(&run(&repo, &["check", "b.tcl"]), 0);
}

/// The walk of the workspace finds a broken config, or a
/// directory it can't read, where no file is checked: nothing is said, and
/// the rest of the workspace is there.
#[test]
fn errors_outside_the_checked_files_are_dropped() {
    const LIB: &str = "proc lib::f {a} {return $a}\n";
    let d = setup(&[
        ("bad/plume.toml", "line-lenght = 1\n"),
        ("bad/lib.tcl", LIB),
        (
            "main.tcl",
            "source [file join [file dirname [info script]] bad lib.tcl]\nlib::f\npackage require foo\n",
        ),
        ("zpkg/pkgIndex.tcl", FOO_INDEX),
        ("zpkg/foo.tcl", FOO),
    ]);
    // `lib.tcl` is read all the same: its proc's arguments are checked, and
    // the package after the broken directory is found.
    let o = run(d.path(), &["check", "--format", "concise", "main.tcl"]);
    assert_code(&o, 1);
    assert_eq!(stderr(&o), "");
    assert_eq!(
        stdout(&o),
        "main.tcl:2:1: error: command-args wrong # args: should be \"lib::f a\"\nFound 1 problem in 1 file.\n"
    );
    // Checked itself, the directory's error is reported, once.
    let o = run(d.path(), &["check", "main.tcl", "bad"]);
    assert_code(&o, 2);
    assert_eq!(
        stderr(&o).matches("unknown key").count(),
        1,
        "{}",
        stderr(&o)
    );
    assert!(stdout(&o).contains("main.tcl:2:1"), "{}", stdout(&o));
}

/// A checked file whose config is broken adds no root and no
/// `package-paths` to the workspace of the others.
#[test]
fn a_broken_config_adds_nothing_to_the_workspace() {
    let config = "[project]\npackage-paths = [\"../deps\"]\n";
    let broken = format!("line-lenght = 1\n{config}");
    let setup_with = |config: &str| {
        setup(&[
            ("deps/bar/pkgIndex.tcl", BAR_INDEX),
            ("deps/bar/bar.tcl", BAR),
            ("other/plume.toml", config),
            ("other/x.tcl", "set x 1\n"),
            ("repo/plume.toml", ""),
            ("repo/main.tcl", "package require bar\n"),
        ])
    };
    let args = ["check", "repo/main.tcl", "other/x.tcl"];
    let d = setup_with(config);
    assert_code(&run(d.path(), &args), 0);
    let d = setup_with(&broken);
    let o = run(d.path(), &args);
    assert_code(&o, 2);
    assert!(stdout(&o).contains("package-not-found"), "{}", stdout(&o));
}

/// The same with `EACCES`, which the symlink loop of
/// [`unreadable_paths_abstain`] stands in for elsewhere. Root may read
/// anything, so a run as root shows nothing here.
#[cfg(unix)]
#[test]
fn paths_without_permission_abstain() {
    use std::os::unix::fs::PermissionsExt;

    /// Gives the paths their permissions back, so that the temp directory
    /// can be deleted, whether or not the test passes.
    struct Locked(Vec<PathBuf>);
    impl Drop for Locked {
        fn drop(&mut self) {
            for path in &self.0 {
                let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o755));
            }
        }
    }

    let here = |file: &str| format!("source [file join [file dirname [info script]] {file}]\n");
    let (dir, file, gone) = (
        here("locked setup.tcl"),
        here("secret.tcl") + "g 1\n",
        here("nowhere.tcl"),
    );
    let d = setup(&[
        ("repo/dir.tcl", &dir),
        ("repo/file.tcl", &file),
        ("repo/gone.tcl", &gone),
        ("repo/locked/setup.tcl", "puts hi\n"),
        ("repo/secret.tcl", "proc g {} {}\n"),
        ("deps/bar/pkgIndex.tcl", BAR_INDEX),
        ("deps/bar/bar.tcl", BAR),
        (
            "req/plume.toml",
            "[project]\npackage-paths = [\"../deps\"]\n",
        ),
        ("req/main.tcl", "package require nosuch\n"),
    ]);
    let (repo, req) = (d.path().join("repo"), d.path().join("req"));
    // Before: the proc's arguments are checked, the package is missing.
    let o = run(&repo, &["check", "file.tcl"]);
    assert_code(&o, 1);
    assert!(stdout(&o).contains("command-args"), "{}", stdout(&o));
    assert_code(&run(&req, &["check", "main.tcl"]), 1);

    let locked = Locked(vec![
        repo.join("locked"),
        repo.join("secret.tcl"),
        d.path().join("deps"),
    ]);
    for path in &locked.0 {
        fs::set_permissions(path, fs::Permissions::from_mode(0o000)).unwrap();
    }
    if fs::read_dir(repo.join("locked")).is_ok() {
        return;
    }
    // What may be there is no finding, and the errors of the walk are
    // dropped.
    for (dir, file) in [(&repo, "dir.tcl"), (&repo, "file.tcl"), (&req, "main.tcl")] {
        let o = run(dir, &["check", file]);
        assert_code(&o, 0);
        assert_eq!(stderr(&o), "", "{file}");
    }
    // What surely isn't there still is one.
    let o = run(&repo, &["check", "gone.tcl"]);
    assert_code(&o, 1);
    assert!(stdout(&o).contains("source-not-found"), "{}", stdout(&o));
    // Checked, each is an error.
    let o = run(&repo, &["check", "."]);
    assert_code(&o, 2);
    for path in ["./locked: ", "./secret.tcl: "] {
        let named = stderr(&o)
            .lines()
            .filter(|l| l.contains(path) && l.contains("Permission denied"))
            .count();
        assert_eq!(named, 1, "{path} {}", stderr(&o));
    }
}

#[test]
fn source_not_found_cli() {
    let d = setup(&[(
        "repo/a.tcl",
        "source [file join [file dirname [info script]] none.tcl]\n",
    )]);
    let repo = d.path().join("repo");
    let o = run(&repo, &["check", "a.tcl"]);
    assert_code(&o, 1);
    let line = format!(
        "a.tcl:1:8: warning: source-not-found sourced file \"{}\" doesn't exist\n",
        repo.join("none.tcl").display()
    );
    assert!(stdout(&o).starts_with(&line), "{}", stdout(&o));
}

/// With `--stdin-filename`, stdin replaces that file in the
/// workspace.
#[test]
fn stdin_joins_workspace() {
    let d = pkg_layout(true);
    let repo = d.path().join("repo");
    let args = ["check", "-", "--stdin-filename", "pkg/use.tcl"];
    assert_code(&run_stdin(&repo, &args, "package require foo\n"), 0);
    let o = run_stdin(&repo, &args, "package require nosuch\n");
    assert_code(&o, 1);
    assert!(
        stdout(&o).starts_with("pkg/use.tcl:1:17: warning: package-not-found"),
        "{}",
        stdout(&o)
    );
    // The text of a file on disk is replaced.
    let args = ["check", "-", "--stdin-filename", "flow/run.tcl"];
    assert_code(&run_stdin(&repo, &args, "package require nosuch\n"), 1);
    // Without it, stdin is checked on its own.
    assert_code(
        &run_stdin(&repo, &["check", "-"], "package require nosuch\n"),
        0,
    );
}

/// `tests/data/workspace/NAME`.
fn workspace_data(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data/workspace")
        .join(name)
}

/// The output of `check --format concise .` in `fixture/repo`, with the fixture's absolute
/// path written as `<fixture>`. Its `plume.toml` sets `tclsh = ""`, so no
/// interpreter runs.
fn fixture_output() -> String {
    let fixture = workspace_data("fixture");
    let o = run(
        &fixture.join("repo"),
        &["check", "--format", "concise", "."],
    );
    assert_code(&o, 1);
    assert_eq!(stderr(&o), "");
    let mut out = stdout(&o);
    let canonical = fs::canonicalize(&fixture).unwrap();
    for dir in [canonical, fixture] {
        out = out.replace(&dir.display().to_string(), "<fixture>");
    }
    out
}

/// The end-to-end snapshot: a flow repository with its packages and a
/// vendor checkout beside it. Every finding is a mistake the fixture marks
/// with a `deliberate:` comment, and every such mistake is found
/// (regenerate with `UPDATE_EXPECT=1`).
#[test]
fn workspace_fixture() {
    expect_test::expect_file![workspace_data("fixture.findings")].assert_eq(&fixture_output());
}

/// The rules only a workspace can fire (`WORKSPACE_ONLY` in
/// `plume-lint`'s `tests/fixtures.rs`) each have a deliberate mistake in
/// the fixture.
#[test]
fn workspace_rules_fire() {
    let out = fixture_output();
    for rule in [
        "package-not-found",
        "source-not-found",
        "command-before-require",
        "unknown-method",
    ] {
        assert!(out.contains(&format!(" {rule} ")), "{rule}:\n{out}");
    }
}

/// The negative idioms of the workspace are clean,
/// with `unknown-command` on as well as the default rules.
#[test]
fn workspace_clean() {
    let o = run(
        &workspace_data("clean"),
        &["check", ".", "--select", "unknown-command"],
    );
    assert_code(&o, 0);
    assert_eq!(stdout(&o), "All checks passed.\n");
    assert_eq!(stderr(&o), "");
}

/// Copies the directory `from` into `to`, recursively.
fn copy_dir(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).unwrap();
        }
    }
}

/// `clean/`'s global-scope negatives pass because the check runs and
/// finds their globals set, not because code plume can't read turned it
/// off (final review M7): the files the flows load see no such code (the
/// optional set-up and the reaching utilities are roots of their own), so
/// a typo there is reported. `utils/place.tcl` stays quiet: its flow calls
/// procs and methods that reach into the global frame.
#[test]
fn workspace_clean_checks_global_scope() {
    let dir = tempfile::tempdir().unwrap();
    let clean = dir.path().join("clean");
    copy_dir(&workspace_data("clean"), &clean);
    for file in [
        "shared.tcl",
        "pkg/mypkg.tcl",
        "pkg/impl.tcl",
        "scripts/setup.tcl",
        "utils/place.tcl",
    ] {
        let path = clean.join(file);
        let mut text = fs::read_to_string(&path).unwrap();
        text.push_str("puts $nosuch\n");
        fs::write(&path, text).unwrap();
    }
    let o = run(&clean, &["check", ".", "--select", "unknown-command"]);
    assert_code(&o, 1);
    let out = stdout(&o);
    let files: Vec<&str> = out
        .lines()
        .filter(|line| line.contains("unknown-variable can't read \"nosuch\""))
        .filter_map(|line| line.split(':').next())
        .map(|file| file.trim_start_matches("./"))
        .collect();
    assert_eq!(
        files,
        [
            "pkg/impl.tcl",
            "pkg/mypkg.tcl",
            "scripts/setup.tcl",
            "shared.tcl"
        ],
        "{out}"
    );
}

/// `[project.env]` gives `$::env(NAME)` in a `source` its value, relative to
/// the config file; plume's own environment never does.
#[test]
fn project_env_paths_are_followed() {
    let main = "source $::env(SCRIPTS_DIR)/lib.tcl\nhelper 1 2\n";
    let d = setup(&[
        ("flow/run/main.tcl", main),
        ("flow/scripts/lib.tcl", "proc helper {a} {}\n"),
        (
            "flow/plume.toml",
            "[project]\ntclsh = \"\"\n[project.env]\nSCRIPTS_DIR = \"./scripts\"\n",
        ),
    ]);
    let run_dir = d.path().join("flow/run");
    let o = run(&run_dir, &["check", "main.tcl"]);
    assert_code(&o, 1);
    assert!(stdout(&o).contains("command-args"), "{}", stdout(&o));
    fs::write(
        d.path().join("flow/plume.toml"),
        "[project]\ntclsh = \"\"\n",
    )
    .unwrap();
    let scripts = d.path().join("flow/scripts");
    let own = [("SCRIPTS_DIR", scripts.to_str().unwrap())];
    assert_code(&run_env(&run_dir, &["check", "main.tcl"], &own), 0);
}

/// Files are linted on several threads, and reported in the same order.
#[test]
fn output_does_not_depend_on_jobs() {
    let mut files: Vec<(String, String)> = (0..12)
        .map(|i| {
            let mut text = "string length\nsource missing.tcl\n".to_owned();
            text.push_str(&"puts [string length a b]\n".repeat(i * 7));
            let dir = if i % 4 == 1 { "broken" } else { "src" };
            (format!("{dir}/f{i}.tcl"), text)
        })
        .collect();
    files.push((
        "broken/plume.toml".to_owned(),
        "line-lenght = 1\n".to_owned(),
    ));
    let files: Vec<(&str, &str)> = files
        .iter()
        .map(|(name, text)| (name.as_str(), text.as_str()))
        .collect();
    let d = setup(&files);
    let paths = ["check", "src", "broken/f1.tcl", "broken/f5.tcl"];
    for format in ["text", "json"] {
        let one = run(
            d.path(),
            &[&paths[..], &["--format", format, "--jobs", "1"]].concat(),
        );
        let all = run(d.path(), &[&paths[..], &["--format", format]].concat());
        assert_code(&one, 2);
        assert_code(&all, 2);
        assert!(stdout(&one).contains("command-args"), "{}", stdout(&one));
        assert!(stderr(&one).contains("line-lenght"), "{}", stderr(&one));
        assert_eq!(stdout(&one), stdout(&all));
        assert_eq!(stderr(&one), stderr(&all));
    }
}

/// What `.gitignore` leaves out still provides its packages, and a static
/// `source` still reaches it.
#[test]
fn ignored_files_still_answer() {
    let d = setup(&[
        (".git/HEAD", ""),
        (".gitignore", "vendor/\nlocal.tcl\n"),
        (
            "main.tcl",
            "package require bar\nsource [file join [file dirname [info script]] local.tcl]\nbar::hello\nlocal\n",
        ),
        ("vendor/bar/pkgIndex.tcl", BAR_INDEX),
        ("vendor/bar/bar.tcl", BAR),
        ("local.tcl", "proc local {} {}\n"),
    ]);
    let o = run(d.path(), &["check", "--select", "unknown-command", "."]);
    assert_code(&o, 0);
    // A package that is nowhere is still reported.
    fs::write(d.path().join("main.tcl"), "package require nosuch\n").unwrap();
    let o = run(d.path(), &["check", "."]);
    assert_code(&o, 1);
    assert!(stdout(&o).contains("package-not-found"), "{}", stdout(&o));
}

/// A `..` from a file reached through a symlinked directory is read from the
/// real directory, as the file system does it: tclsh 8.6 runs
/// `proj/link/a.tcl`.
#[cfg(unix)]
#[test]
fn source_through_a_symlinked_directory() {
    let a = "source [file join [file dirname [info script]] .. lib.tcl]\nhello\n";
    let d = setup(&[
        ("real/deep/a.tcl", a),
        ("real/lib.tcl", "proc hello {} {}\n"),
        ("proj/plume.toml", ""),
    ]);
    std::os::unix::fs::symlink("../real/deep", d.path().join("proj/link")).unwrap();
    let proj = d.path().join("proj");
    let args = ["check", "--select", "unknown-command", "link/a.tcl"];
    assert_code(&run(&proj, &args), 0);
    // Missing both ways is still reported, by the path as written.
    fs::remove_file(d.path().join("real/lib.tcl")).unwrap();
    let o = run(&proj, &["check", "link/a.tcl"]);
    assert_code(&o, 1);
    assert!(stdout(&o).contains("source-not-found"), "{}", stdout(&o));
    assert!(stdout(&o).contains("proj/lib.tcl"), "{}", stdout(&o));
}

/// The procs of a project are those below its root, whichever other projects
/// the run covers; an outer project has those of a nested one too.
#[test]
fn a_misspelled_proc_means_one_of_its_own_project() {
    let dir = setup(&[
        ("plume.toml", ""),
        ("top.tcl", "run_placemnt top\n"),
        ("a/plume.toml", ""),
        ("a/lib.tcl", "proc run_placement {x} {}\n"),
        ("a/run.tcl", "run_placemnt a\n"),
        ("b/plume.toml", ""),
        ("b/run.tcl", "run_placemnt b\n"),
    ]);
    let found = |args: &[&str]| -> Vec<String> {
        let output = run(
            dir.path(),
            &[&["check", "--format", "concise"], args].concat(),
        );
        String::from_utf8(output.stdout)
            .unwrap()
            .lines()
            .filter(|line| line.contains("misspelled-proc"))
            .map(|line| {
                line.trim_start_matches("./")
                    .split(':')
                    .next()
                    .unwrap()
                    .to_owned()
            })
            .collect()
    };
    assert_eq!(found(&["."]), ["a/run.tcl", "top.tcl"]);
    assert_eq!(found(&["top.tcl"]), ["top.tcl"]);
    assert_eq!(found(&["a/run.tcl"]), ["a/run.tcl"]);
    assert_eq!(found(&["b"]), [""; 0]);
}

//! `plume format` from the command line: in place, `--check`, `--diff`,
//! standard input, and files it refuses.

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

fn setup(files: &[(&str, &[u8])]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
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
/// `XDG_CONFIG_HOME` and `HOME` point at `home`, an empty directory, and
/// `TCLLIBPATH` is unset.
fn plume(dir: &Path, home: &tempfile::TempDir) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_plume"));
    command
        .current_dir(dir)
        .env("XDG_CONFIG_HOME", home.path())
        .env("HOME", home.path())
        .env("PATH", "")
        .env_remove("TCLLIBPATH");
    command
}

fn run(dir: &Path, args: &[&str]) -> Output {
    let home = tempfile::tempdir().unwrap();
    plume(dir, &home).args(args).output().unwrap()
}

fn stdout(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn run_stdin(dir: &Path, args: &[&str], input: &[u8]) -> Output {
    use std::io::Write;
    let home = tempfile::tempdir().unwrap();
    let mut child = plume(dir, &home)
        .args(args)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    child.wait_with_output().unwrap()
}

fn stderr(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

const SIG: &[u8] = b"[[command]]\nname = \"foreach_in_collection\"\nargs = [{ name = \"var\", kind = \"var\", access = \"write\" }, { name = \"collection\" }, { name = \"body\", kind = \"script\" }]\n";

fn read(dir: &Path, name: &str) -> Vec<u8> {
    fs::read(dir.join(name)).unwrap()
}

#[test]
fn wraps_at_the_line_length_of_the_config() {
    let text: &[u8] = b"list aaaa bbbb cccc dddd eeee\n";
    let wrapped: &[u8] = b"list aaaa bbbb \\\n    cccc dddd eeee\n";
    let d = setup(&[
        ("a.tcl", text),
        ("sub/plume.toml", b"line-length = 20\n"),
        ("sub/a.tcl", text),
    ]);
    let o = run(d.path(), &["format", "."]);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    assert_eq!(read(d.path(), "a.tcl"), text);
    assert_eq!(read(d.path(), "sub/a.tcl"), wrapped);
    let o = run_stdin(
        d.path(),
        &["format", "--stdin-filename", "sub/x.tcl", "-"],
        text,
    );
    assert_eq!(o.stdout, wrapped);
}

#[test]
fn formats_in_place() {
    let d = setup(&[("a.tcl", b"set  x 1\n")]);
    let o = run(d.path(), &["format", "a.tcl"]);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    assert_eq!(read(d.path(), "a.tcl"), b"set x 1\n");
    assert_eq!(stderr(&o), "1 file reformatted, 0 files left unchanged.\n");
}

#[test]
fn unchanged_file() {
    let d = setup(&[("a.tcl", b"set x 1\n")]);
    let o = run(d.path(), &["format", "a.tcl"]);
    assert_eq!(o.status.code(), Some(0));
    assert_eq!(read(d.path(), "a.tcl"), b"set x 1\n");
    assert_eq!(stderr(&o), "0 files reformatted, 1 file left unchanged.\n");
}

/// The output, the files and the errors are those of one thread, in order.
#[test]
fn any_number_of_threads_formats_the_same() {
    let names: Vec<String> = (0..40).map(|i| format!("f{i:02}.tcl")).collect();
    let files: Vec<(&str, &[u8])> = names
        .iter()
        .enumerate()
        .map(|(i, name)| {
            let text: &[u8] = match i % 4 {
                0 => b"set  x   1\n",
                1 => b"set x 1\n",
                2 => b"set x {\n",
                _ => b"set x \xff\n",
            };
            (name.as_str(), text)
        })
        .collect();
    let of = |jobs: &str| {
        let dir = setup(&files);
        let diff = run(dir.path(), &["format", "--check", "--diff", "--jobs", jobs]);
        let write = run(dir.path(), &["format", "--jobs", jobs]);
        let texts: Vec<Vec<u8>> = names
            .iter()
            .map(|name| fs::read(dir.path().join(name)).unwrap())
            .collect();
        (stdout(&diff), stderr(&diff), stderr(&write), texts)
    };
    let one = of("1");
    assert_eq!(one.0.matches("would reformat").count(), 10);
    assert!(
        one.2
            .contains("10 files reformatted, 10 files left unchanged, 20 files failed.")
    );
    assert_eq!(of("8"), one);
}

#[test]
fn check_mode() {
    let d = setup(&[("a.tcl", b"set  x 1\n"), ("b.tcl", b"set x 1\n")]);
    let o = run(d.path(), &["format", "--check", "a.tcl"]);
    assert_eq!(o.status.code(), Some(1));
    assert_eq!(stdout(&o), "would reformat a.tcl\n");
    assert_eq!(
        stderr(&o),
        "1 file would be reformatted, 0 files already formatted.\n"
    );
    assert_eq!(read(d.path(), "a.tcl"), b"set  x 1\n");
    let o = run(d.path(), &["format", "--check", "b.tcl"]);
    assert_eq!(o.status.code(), Some(0));
    assert_eq!(stdout(&o), "");
}

#[test]
fn diff_mode() {
    let d = setup(&[("a.tcl", b"set  x 1\n")]);
    let o = run(d.path(), &["format", "--diff", "a.tcl"]);
    assert_eq!(o.status.code(), Some(0));
    assert_eq!(read(d.path(), "a.tcl"), b"set  x 1\n");
    let out = stdout(&o);
    assert!(out.contains("--- a.tcl\n+++ a.tcl\n"), "{out}");
    assert!(out.contains("-set  x 1\n"), "{out}");
    assert!(out.contains("+set x 1\n"), "{out}");
}

#[test]
fn diff_and_check() {
    let d = setup(&[("a.tcl", b"set  x 1\n")]);
    let o = run(d.path(), &["format", "--diff", "--check", "a.tcl"]);
    assert_eq!(o.status.code(), Some(1));
    assert_eq!(read(d.path(), "a.tcl"), b"set  x 1\n");
}

#[test]
fn stdin_mode() {
    let d = setup(&[]);
    let o = run_stdin(d.path(), &["format", "-"], b"set  x 1");
    assert_eq!(o.status.code(), Some(0));
    assert_eq!(stdout(&o), "set x 1\n");
    assert_eq!(stderr(&o), "");
    let o = run_stdin(d.path(), &["format", "-", "--check"], b"set  x 1");
    assert_eq!(o.status.code(), Some(1));
    assert_eq!(stdout(&o), "");
}

#[test]
fn stdin_diff_uses_display_path() {
    let d = setup(&[]);
    let o = run_stdin(
        d.path(),
        &["format", "-", "--diff", "--stdin-filename", "x.tcl"],
        b"set  x 1\n",
    );
    assert_eq!(o.status.code(), Some(0));
    assert!(
        stdout(&o).contains("--- x.tcl\n+++ x.tcl\n"),
        "{}",
        stdout(&o)
    );
}

#[test]
fn stdin_error_leaves_stdout_empty() {
    let d = setup(&[]);
    let o = run_stdin(d.path(), &["format", "-"], b"set x {a");
    assert_eq!(o.status.code(), Some(2));
    assert_eq!(stdout(&o), "");
    assert!(
        stderr(&o).contains("plume: error: -:1:7: missing close-brace; not formatted"),
        "{}",
        stderr(&o)
    );
}

#[test]
fn syntax_error_refused() {
    let d = setup(&[("bad.tcl", b"set x {a"), ("good.tcl", b"set  y 1\n")]);
    let o = run(d.path(), &["format", "bad.tcl", "good.tcl"]);
    assert_eq!(o.status.code(), Some(2));
    assert_eq!(read(d.path(), "bad.tcl"), b"set x {a");
    assert_eq!(read(d.path(), "good.tcl"), b"set y 1\n");
    let err = stderr(&o);
    assert!(
        err.contains("plume: error: bad.tcl:1:7: missing close-brace; not formatted"),
        "{err}"
    );
    assert!(
        err.contains("1 file reformatted, 0 files left unchanged, 1 file failed."),
        "{err}"
    );
}

#[test]
fn invalid_utf8_refused() {
    let d = setup(&[("bad.tcl", b"set  x \xe9\n")]);
    let o = run(d.path(), &["format", "bad.tcl"]);
    assert_eq!(o.status.code(), Some(2));
    assert_eq!(read(d.path(), "bad.tcl"), b"set  x \xe9\n");
    assert!(
        stderr(&o).contains("bad.tcl: not valid UTF-8; not formatted"),
        "{}",
        stderr(&o)
    );
}

#[test]
fn signatures_flag() {
    let src: &[u8] = b"foreach_in_collection c $cs {\nputs $c\n}\n";
    let d = setup(&[("sig.toml", SIG), ("t.tcl", src)]);
    let o = run(d.path(), &["format", "t.tcl"]);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    assert_eq!(read(d.path(), "t.tcl"), src);
    let o = run(d.path(), &["format", "--signatures", "sig.toml", "t.tcl"]);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    assert_eq!(
        read(d.path(), "t.tcl"),
        b"foreach_in_collection c $cs {\n    puts $c\n}\n"
    );
}

#[test]
fn crlf_preserved() {
    let d = setup(&[("a.tcl", b"set  x 1\r\n")]);
    let o = run(d.path(), &["format", "a.tcl"]);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    assert_eq!(read(d.path(), "a.tcl"), b"set x 1\r\n");
}

#[test]
fn walks_directories() {
    let d = setup(&[("d/a.tcl", b"set  x 1\n"), ("d/b.txt", b"set  x 1\n")]);
    let o = run(d.path(), &["format", "d"]);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    assert_eq!(read(d.path(), "d/a.tcl"), b"set x 1\n");
    assert_eq!(read(d.path(), "d/b.txt"), b"set  x 1\n");
}

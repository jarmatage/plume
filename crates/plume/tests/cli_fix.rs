//! `plume check --fix`: the files written, what is reported afterwards,
//! `--unsafe-fixes`, `--diff`, stdin, and the files that aren't fixed.

use std::fs;
use std::io::Write;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::time::SystemTime;

fn setup(files: &[(&str, &[u8])]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    for (name, content) in files {
        fs::write(dir.path().join(name), content).unwrap();
    }
    dir
}

/// `plume` run in `dir` with `stdin`, isolated from the developer's machine.
fn run_with(dir: &Path, args: &[&str], stdin: &[u8]) -> Output {
    let home = tempfile::tempdir().unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_plume"))
        .args(args)
        .current_dir(dir)
        .env("XDG_CONFIG_HOME", home.path())
        .env("HOME", home.path())
        .env("PATH", "")
        .env_remove("TCLLIBPATH")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // A run that doesn't read stdin may have closed it.
    let _ = child.stdin.take().unwrap().write_all(stdin);
    child.wait_with_output().unwrap()
}

fn run(dir: &Path, args: &[&str]) -> Output {
    run_with(dir, args, b"")
}

/// Exit code, stdout and stderr.
fn outcome(o: &Output) -> (i32, String, String) {
    (
        o.status.code().unwrap(),
        String::from_utf8_lossy(&o.stdout).into_owned(),
        String::from_utf8_lossy(&o.stderr).into_owned(),
    )
}

/// `args`, with the rule on whose fix most of these tests apply.
fn trimming<'a>(args: &[&'a str]) -> Vec<&'a str> {
    [args, &["--select", "trailing-whitespace"]].concat()
}

fn read(dir: &Path, name: &str) -> Vec<u8> {
    fs::read(dir.join(name)).unwrap()
}

const MIXED: &[u8] = b"\xef\xbb\xbfset x 1  \r\nputs [expr $x + 1]\r\n";

/// A file that another sources is analyzed for the workspace, one that stands
/// alone only for its fixes: both get what they see, and are fixed the same.
#[test]
fn a_file_that_stands_alone_is_fixed_like_a_sourced_one() {
    const TEXT: &[u8] = b"proc p {a} {expr $a + 1}\nset x 1 \np\n";
    let d = setup(&[
        ("alone.tcl", TEXT),
        ("sourced.tcl", TEXT),
        ("run.tcl", b"source sourced.tcl\n"),
    ]);
    let args = ["check", "--mode", "strict", "--format", "concise"];
    let o = run(
        d.path(),
        &[&args[..], &["--fix", "--unsafe-fixes", "."]].concat(),
    );
    let fixed = b"proc p {a} {expr {$a + 1}}\nset x 1\np\n";
    assert_eq!(read(d.path(), "alone.tcl"), fixed);
    assert_eq!(read(d.path(), "sourced.tcl"), fixed);
    let (code, out, err) = outcome(&o);
    assert_eq!((code, err.as_str()), (1, "Fixed 4 problems in 2 files.\n"));
    for file in ["alone", "sourced"] {
        assert!(out.contains(&format!("./{file}.tcl:3:1: ")), "{out}");
    }
}

#[test]
fn files_are_fixed_in_place_and_what_is_left_is_reported() {
    let d = setup(&[("a.tcl", MIXED), ("b.tcl", b"set y 2 \n")]);
    let o = run(
        d.path(),
        &trimming(&["check", "--format", "concise", "--fix", "."]),
    );
    assert_eq!(
        read(d.path(), "a.tcl"),
        b"\xef\xbb\xbfset x 1\r\nputs [expr $x + 1]\r\n"
    );
    assert_eq!(read(d.path(), "b.tcl"), b"set y 2\n");
    let (code, out, err) = outcome(&o);
    assert_eq!(code, 1);
    assert_eq!(err, "Fixed 2 problems in 2 files.\n");
    assert_eq!(
        out,
        "./a.tcl:2:12: warning: unbraced-expr expression should be braced\nFound 1 problem in 1 file.\n"
    );
    // What is left is what a second run finds.
    assert_eq!(
        outcome(&run(
            d.path(),
            &trimming(&["check", "--format", "concise", "."])
        )),
        (1, out, String::new())
    );

    let o = run(
        d.path(),
        &trimming(&["check", "--fix", "--unsafe-fixes", "."]),
    );
    assert_eq!(
        outcome(&o),
        (
            0,
            "All checks passed.\n".to_owned(),
            "Fixed 1 problem in 1 file.\n".to_owned()
        )
    );
    assert_eq!(
        read(d.path(), "a.tcl"),
        b"\xef\xbb\xbfset x 1\r\nputs [expr {$x + 1}]\r\n"
    );
}

#[test]
fn a_file_with_nothing_to_fix_is_not_written() {
    let d = setup(&[("a.tcl", b"set x 1\nputs $nope\n")]);
    let file = fs::File::options()
        .write(true)
        .open(d.path().join("a.tcl"))
        .unwrap();
    file.set_modified(SystemTime::UNIX_EPOCH).unwrap();
    drop(file);
    let o = run(d.path(), &trimming(&["check", "--fix", "a.tcl"]));
    assert_eq!(outcome(&o).2, "");
    let modified = fs::metadata(d.path().join("a.tcl")).unwrap().modified();
    assert_eq!(modified.unwrap(), SystemTime::UNIX_EPOCH);
}

#[test]
fn what_is_left_across_files_is_what_a_second_check_finds() {
    let d = setup(&[
        ("lib.tcl", b"namespace ev ns {proc f {a} {return $a}}\n"),
        (
            "main.tcl",
            b"source [file join [file dirname [info script]] lib.tcl]\nns::f \n",
        ),
        ("plume.toml", b"mode = \"strict\"\n"),
    ]);
    let o = run(
        d.path(),
        &trimming(&["check", "--format", "concise", "--fix", "."]),
    );
    let (code, out, err) = outcome(&o);
    assert_eq!(err, "Fixed 2 problems in 2 files.\n");
    assert_eq!(
        out,
        "./main.tcl:2:1: error: command-args wrong # args: should be \"ns::f a\"\n\
         Found 1 problem in 1 file.\n"
    );
    assert_eq!(code, 1);
    assert_eq!(
        outcome(&run(
            d.path(),
            &trimming(&["check", "--format", "concise", "."])
        )),
        (1, out, String::new())
    );
}

#[test]
fn stdin_gives_the_fixed_text_and_the_findings_on_stderr() {
    let d = setup(&[]);
    let o = run_with(
        d.path(),
        &trimming(&["check", "--format", "concise", "--fix", "-"]),
        MIXED,
    );
    assert_eq!(
        outcome(&o),
        (
            1,
            "\u{feff}set x 1\r\nputs [expr $x + 1]\r\n".to_owned(),
            "-:2:12: warning: unbraced-expr expression should be braced\nFound 1 problem in 1 file.\n\
             Fixed 1 problem in 1 file.\n"
                .to_owned()
        )
    );
    // With a file name, stdin stands for that file, which isn't written.
    let d = setup(&[("a.tcl", b"puts hi\n")]);
    let o = run_with(
        d.path(),
        &trimming(&["check", "--fix", "--stdin-filename", "a.tcl", "-"]),
        b"set x 1 \n",
    );
    assert_eq!(outcome(&o).1, "set x 1\n");
    assert_eq!(read(d.path(), "a.tcl"), b"puts hi\n");
}

#[test]
fn stdin_that_is_not_utf8_comes_back_as_it_was() {
    let d = setup(&[]);
    let o = run_with(
        d.path(),
        &trimming(&["check", "--format", "concise", "--fix", "-"]),
        b"set x \xff \n",
    );
    assert_eq!(o.stdout, b"set x \xff \n");
    assert_eq!(o.status.code(), Some(1));
}

#[test]
fn json_reports_what_is_left() {
    let d = setup(&[("a.tcl", MIXED)]);
    let o = run(
        d.path(),
        &trimming(&["check", "--fix", "--format", "json", "a.tcl"]),
    );
    let got: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(got.as_array().unwrap().len(), 1);
    assert_eq!(got[0]["rule"], "unbraced-expr");
    assert_eq!(got[0]["fix"]["applicability"], "unsafe");
}

#[test]
fn diff_shows_the_change_and_writes_nothing() {
    let d = setup(&[
        ("a.tcl", b"set x 1 \nputs $nope\n"),
        ("b.tcl", b"set y 2\n"),
    ]);
    let o = run(d.path(), &trimming(&["check", "--fix", "--diff", "."]));
    assert_eq!(
        outcome(&o),
        (
            0,
            "--- ./a.tcl\n+++ ./a.tcl\n@@ -1,2 +1,2 @@\n-set x 1 \n+set x 1\n puts $nope\n"
                .to_owned(),
            String::new()
        )
    );
    assert_eq!(read(d.path(), "a.tcl"), b"set x 1 \nputs $nope\n");
    let o = run_with(
        d.path(),
        &trimming(&["check", "--fix", "--diff", "-"]),
        b"set y 2 \n",
    );
    assert_eq!(
        outcome(&o).1,
        "--- -\n+++ -\n@@ -1 +1 @@\n-set y 2 \n+set y 2\n"
    );
}

#[test]
fn a_file_that_cannot_be_written_is_reported_as_it_is() {
    let d = setup(&[("a.tcl", b"set x 1 \n")]);
    let file = d.path().join("a.tcl");
    fs::set_permissions(&file, fs::Permissions::from_mode(0o444)).unwrap();
    // Root writes to it all the same.
    if fs::File::options().write(true).open(&file).is_ok() {
        return;
    }
    let (code, out, err) = outcome(&run(d.path(), &trimming(&["check", "--fix", "a.tcl"])));
    assert_eq!(code, 2);
    assert!(
        out.starts_with("a.tcl:1:8: warning: trailing-whitespace"),
        "{out}"
    );
    assert!(err.starts_with("plume: error: a.tcl: "), "{err}");
    assert!(!err.contains("Fixed"), "{err}");
}

/// What a walk reaches through a link is reported and not changed: a link in
/// a cloned project may lead to any file of its user. A link that is named is
/// written through, and a file of the walk is fixed though a link to it comes
/// first.
#[test]
fn a_link_that_a_walk_found_is_not_written_through() {
    let d = setup(&[("out.tcl", b"set x 1 \n")]);
    let proj = d.path().join("proj");
    fs::create_dir(&proj).unwrap();
    fs::write(proj.join("own.tcl"), b"set y 2 \n").unwrap();
    symlink("../out.tcl", proj.join("link.tcl")).unwrap();
    symlink("own.tcl", proj.join("a.tcl")).unwrap();

    let diff = outcome(&run(&proj, &trimming(&["check", "--fix", "--diff", "."])));
    assert!(diff.1.contains("own.tcl"), "{}", diff.1);
    assert!(!diff.1.contains("link.tcl"), "{}", diff.1);

    let (code, out, err) = outcome(&run(&proj, &trimming(&["check", "--fix", "."])));
    assert_eq!(code, 1);
    assert!(out.contains("link.tcl:1:8: warning"), "{out}");
    assert!(!out.contains("own.tcl") && !out.contains("a.tcl"), "{out}");
    assert_eq!(err, "Fixed 1 problem in 1 file.\n");
    assert_eq!(read(d.path(), "out.tcl"), b"set x 1 \n");
    assert_eq!(read(&proj, "own.tcl"), b"set y 2\n");

    let (code, _, _) = outcome(&run(&proj, &trimming(&["check", "--fix", "link.tcl", "."])));
    assert_eq!(code, 0);
    assert_eq!(read(d.path(), "out.tcl"), b"set x 1\n");
    assert!(proj.join("link.tcl").is_symlink());
}

#[test]
fn a_file_that_is_not_utf8_or_does_not_parse_is_not_fixed() {
    let d = setup(&[
        ("a.tcl", b"set x \xff \n"),
        ("b.tcl", b"set x 1 \nputs {\n"),
    ]);
    let o = run(
        d.path(),
        &trimming(&["check", "--format", "concise", "--fix", "."]),
    );
    assert_eq!(o.status.code(), Some(1));
    assert_eq!(read(d.path(), "a.tcl"), b"set x \xff \n");
    assert_eq!(read(d.path(), "b.tcl"), b"set x 1 \nputs {\n");
}

#[test]
fn the_other_flags_need_fix() {
    let d = setup(&[("a.tcl", b"set x 1 \n")]);
    for flag in ["--unsafe-fixes", "--diff"] {
        let o = run(d.path(), &trimming(&["check", flag, "a.tcl"]));
        assert_eq!(o.status.code(), Some(2), "{flag}");
        assert!(outcome(&o).2.contains("--fix"), "{flag}");
    }
    assert_eq!(read(d.path(), "a.tcl"), b"set x 1 \n");
}

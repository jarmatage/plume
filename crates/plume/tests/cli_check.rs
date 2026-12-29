//! `plume check` from the command line: text and JSON output, exit codes,
//! encodings, signature files, standard input, the Tcl library corpus, and
//! the examples in `docs/`.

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

#[test]
fn clean_file_exits_0() {
    let d = setup(&[("ok.tcl", b"set x 1\n")]);
    let o = run(d.path(), &["check", "ok.tcl"]);
    assert_eq!(o.status.code(), Some(0));
    assert_eq!(stdout(&o), "All checks passed.\n");
}

#[test]
fn concise_output() {
    let d = setup(&[("bad.tcl", b"set x {a\n")]);
    let o = run(d.path(), &["check", "--format", "concise", "bad.tcl"]);
    assert_eq!(o.status.code(), Some(1));
    assert_eq!(
        stdout(&o),
        "bad.tcl:1:7: error: syntax-error missing close-brace\nFound 1 problem in 1 file.\n"
    );
}

/// Each finding says how bad it is.
#[test]
fn concise_output_names_the_severity() {
    let src = b"set x [expr $y]\nset z {\n";
    let d = setup(&[("a.tcl", src)]);
    let o = run(d.path(), &["check", "--format", "concise", "a.tcl"]);
    assert_eq!(o.status.code(), Some(1));
    assert_eq!(
        stdout(&o),
        "a.tcl:1:13: warning: unbraced-expr expression should be braced\n\
         a.tcl:2:7: error: syntax-error missing close-brace\n\
         Found 2 problems in 1 file.\n"
    );
    // One line for each, also when the message has two or a name has any.
    let src = b"switch -foo\nset x 1\n{a\nb\x1b} 1\n";
    let o = run_stdin(
        d.path(),
        &["check", "--mode", "strict", "--format", "concise", "-"],
        src,
    );
    let out = stdout(&o);
    let (findings, _) = out.trim_end().rsplit_once('\n').unwrap();
    assert!(findings.lines().count() >= 2, "{out}");
    assert!(findings.lines().all(|l| l.starts_with("-:")), "{out}");
    assert!(!out.contains('\x1b'), "{out:?}");
    // Nothing to find.
    let o = run_stdin(d.path(), &["check", "--format", "concise", "-"], b"");
    assert_eq!(stdout(&o), "All checks passed.\n");
}

/// By default each finding comes with its line and a marker.
#[test]
fn text_output() {
    let long = format!("set y {}$nosuch{}\n", "a".repeat(200), "b".repeat(200));
    let src = format!(
        "set x [expr $y]\n\n\n\n\n\n\nproc p {{}} {{\n\tputs\t$z\x1b[31m\n    {long}}}\nset z {{\n  a\n"
    );
    let d = setup(&[("a.tcl", src.as_bytes())]);
    let o = run(d.path(), &["check", "a.tcl"]);
    assert_eq!(o.status.code(), Some(1));
    expect_test::expect![[r#"
        a.tcl:1:13: warning: unbraced-expr expression should be braced
          |
        1 | set x [expr $y]
          |             ^^
        a.tcl:9:7: error: unknown-variable can't read "z": no such variable
          |
        9 | <TAB>puts<TAB>$z�[31m
          | <TAB>    <TAB>^^
        a.tcl:9:10: error: syntax-error missing close-bracket
          |
        9 | <TAB>puts<TAB>$z�[31m
          | <TAB>    <TAB>   ^
        a.tcl:10:211: error: unknown-variable can't read "nosuchbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb": no such variable
           |
        10 | ...$nosuchbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb...
           |    ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
        a.tcl:12:7: error: syntax-error missing close-brace
           |
        12 | set z {
           |       ^
        Found 5 problems in 1 file.
    "#]].assert_eq(&stdout(&o).replace('\t', "<TAB>"));
    // Nothing to find.
    let o = run_stdin(d.path(), &["check", "-"], b"");
    assert_eq!(stdout(&o), "All checks passed.\n");
}

/// The paths are absolute, and nothing is printed when nothing is found.
#[test]
fn github_output() {
    let d = setup(&[
        ("flow/a,b.tcl", b"set x [expr $y]\nset z {\n"),
        ("ok.tcl", b"set x 1\n"),
    ]);
    let flow = fs::canonicalize(d.path()).unwrap().join("flow");
    let o = run(&flow, &["check", "--format", "github", "."]);
    assert_eq!(o.status.code(), Some(1));
    assert_eq!(
        stdout(&o).replace(&flow.display().to_string(), "<flow>"),
        "::warning file=<flow>/a%2Cb.tcl,line=1,endLine=1,col=13,endColumn=15,\
         title=plume (unbraced-expr)::expression should be braced\n\
         ::error file=<flow>/a%2Cb.tcl,line=2,endLine=2,col=7,endColumn=8,\
         title=plume (syntax-error)::missing close-brace\n"
    );
    let o = run(d.path(), &["check", "--format", "github", "ok.tcl"]);
    assert_eq!(o.status.code(), Some(0));
    assert_eq!(stdout(&o), "");
}

/// Nothing a file holds reaches the terminal as an escape code.
#[test]
fn text_output_has_no_control_characters() {
    let d = setup(&[("a.tcl", b"proc p {} {\n\tputs ${a\x1b]0;x\x07b}\n}\n")]);
    let o = run(d.path(), &["check", "a.tcl"]);
    assert_eq!(o.status.code(), Some(1));
    let out = stdout(&o);
    assert!(out.contains("\tputs ${a\u{fffd}]0;x\u{fffd}b}"), "{out}");
    assert!(
        !out.contains(|c: char| c.is_control() && c != '\n' && c != '\t'),
        "{out:?}"
    );
}

#[test]
fn plural_summary() {
    let d = setup(&[("a.tcl", b"puts [x\n"), ("b.tcl", b"set y {\n")]);
    let o = run(d.path(), &["check", "."]);
    assert_eq!(o.status.code(), Some(1));
    let out = stdout(&o);
    assert!(out.ends_with("Found 2 problems in 2 files.\n"), "{out}");
    let a = out.find("./a.tcl").unwrap();
    let b = out.find("./b.tcl").unwrap();
    assert!(a < b);
}

#[test]
fn walks_extensions() {
    let names = [
        "a.tcl",
        "b.tm",
        "c.sdc",
        "d.upf",
        "pkgIndex.tcl",
        "e.txt",
        ".git/f.tcl",
    ];
    let files: Vec<(&str, &[u8])> = names.iter().map(|n| (*n, &b"{\n"[..])).collect();
    let d = setup(&files);
    let o = run(d.path(), &["check", "."]);
    assert_eq!(o.status.code(), Some(1));
    let out = stdout(&o);
    for n in ["a.tcl", "b.tm", "c.sdc", "d.upf", "pkgIndex.tcl"] {
        assert!(out.contains(&format!("./{n}:1:1:")), "{n} missing: {out}");
    }
    assert!(!out.contains("e.txt"));
    assert!(!out.contains(".git"));
    assert!(out.ends_with("Found 5 problems in 5 files.\n"), "{out}");
}

#[test]
fn default_path_is_cwd() {
    let d = setup(&[("a.tcl", b"{\n")]);
    let o = run(d.path(), &["check"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(stdout(&o).contains("a.tcl:1:1: error: syntax-error missing close-brace"));
}

#[test]
fn json_output() {
    let d = setup(&[("bad.tcl", b"set x {a\n")]);
    let o = run(d.path(), &["check", "--format", "json", "bad.tcl"]);
    assert_eq!(o.status.code(), Some(1));
    let got: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    let want = serde_json::json!([{
        "path": "bad.tcl",
        "rule": "syntax-error",
        "severity": "error",
        "message": "missing close-brace",
        "range": {"start": {"line": 1, "column": 7}, "end": {"line": 1, "column": 8}}
    }]);
    assert_eq!(got, want);
}

#[test]
fn json_omits_fix_when_absent() {
    let d = setup(&[("bad.tcl", b"set x {a\n")]);
    let o = run(d.path(), &["check", "--format", "json", "bad.tcl"]);
    let got: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    let finding = got[0].as_object().expect("a finding object");
    assert!(!finding.contains_key("fix"), "{finding:?}");
}

#[test]
fn missing_path_exits_2() {
    let d = setup(&[]);
    let o = run(d.path(), &["check", "nope.tcl"]);
    assert_eq!(o.status.code(), Some(2));
    let err = String::from_utf8_lossy(&o.stderr).into_owned();
    assert!(err.starts_with("plume: error: nope.tcl:"), "{err}");
    assert_eq!(stdout(&o), "", "no success line when a file failed");
}

#[test]
fn non_utf8_does_not_crash() {
    let d = setup(&[("l1.tcl", b"# caf\xe9\nset x 1\n")]);
    let o = run(d.path(), &["check", "l1.tcl"]);
    assert_eq!(o.status.code(), Some(0));
}

#[test]
fn multibyte_column() {
    let d = setup(&[("u.tcl", "set é {a\n".as_bytes())]);
    let o = run(d.path(), &["check", "u.tcl"]);
    assert!(stdout(&o).starts_with("u.tcl:1:7: error: syntax-error"));
}

#[test]
fn errors_and_findings_exit_2() {
    let d = setup(&[("bad.tcl", b"{\n")]);
    let o = run(d.path(), &["check", "bad.tcl", "nope.tcl"]);
    assert_eq!(o.status.code(), Some(2));
    assert!(stdout(&o).contains("bad.tcl:1:1:"));
}

#[cfg(unix)]
#[test]
fn symlinked_file_in_walk_is_checked() {
    let d = setup(&[("real/x.tcl", b"{\n")]);
    fs::create_dir(d.path().join("d")).unwrap();
    std::os::unix::fs::symlink("../real/x.tcl", d.path().join("d/link.tcl")).unwrap();
    let o = run(d.path(), &["check", "d"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(stdout(&o).contains("d/link.tcl:1:1:"), "{}", stdout(&o));
}

#[test]
fn bom_comment_is_clean() {
    let d = setup(&[("bom.tcl", b"\xef\xbb\xbf# see {foo\nputs ok\n")]);
    let o = run(d.path(), &["check", "bom.tcl"]);
    assert_eq!(o.status.code(), Some(0));
    assert_eq!(stdout(&o), "All checks passed.\n");
}

#[test]
fn bom_does_not_shift_columns() {
    let d = setup(&[("bom.tcl", b"\xef\xbb\xbfset x {a\n")]);
    let o = run(d.path(), &["check", "bom.tcl"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(
        stdout(&o).starts_with("bom.tcl:1:7: error: syntax-error"),
        "{}",
        stdout(&o)
    );
}

/// A lone `\r` ends a line, as in Tcl's `source` (`-translation auto`) and
/// in `plume format`: the second command is checked on its own, and both
/// commands report the same position.
#[test]
fn lone_cr_ends_a_line() {
    let d = setup(&[("cr.tcl", b"set a 1\rset b {x\r")]);
    let o = run(d.path(), &["check", "--format", "concise", "cr.tcl"]);
    assert_eq!(o.status.code(), Some(1));
    assert_eq!(
        stdout(&o),
        "cr.tcl:2:7: error: syntax-error missing close-brace\nFound 1 problem in 1 file.\n"
    );
    let o = run(d.path(), &["format", "--check", "cr.tcl"]);
    assert_eq!(o.status.code(), Some(2));
    assert!(
        stderr(&o).contains("plume: error: cr.tcl:2:7: missing close-brace; not formatted"),
        "{}",
        stderr(&o)
    );
    // `\r\n` is one line ending, and a lone `\r` after it another.
    let d = setup(&[("crlf.tcl", b"set a 1\r\n\rputs [x\r\n")]);
    let o = run(d.path(), &["check", "--format", "concise", "crlf.tcl"]);
    assert_eq!(
        stdout(&o),
        "crlf.tcl:3:6: error: syntax-error missing close-bracket\nFound 1 problem in 1 file.\n"
    );
}

#[test]
fn non_utf8_error_has_char_column() {
    // Each invalid byte is one U+FFFD char, so the junk `b` after `{a}` is column 16.
    let d = setup(&[("l1.tcl", b"foo caf\xe9 \xe9\xe9 {a}b\n")]);
    let o = run(d.path(), &["check", "l1.tcl"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(
        stdout(&o).starts_with("l1.tcl:1:16: error: syntax-error"),
        "{}",
        stdout(&o)
    );
}

#[test]
fn closed_stdout_does_not_panic() {
    let files: Vec<(String, &[u8])> = (0..4000)
        .map(|i| (format!("f{i}.tcl"), &b"{\n"[..]))
        .collect();
    let refs: Vec<(&str, &[u8])> = files.iter().map(|(n, c)| (n.as_str(), *c)).collect();
    let d = setup(&refs);
    let home = tempfile::tempdir().unwrap();
    let mut child = plume(d.path(), &home)
        .args(["check", "."])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    // Close our end before the (much larger than a pipe buffer) output is written.
    drop(child.stdout.take());
    let o = child.wait_with_output().unwrap();
    assert_eq!(o.status.code(), Some(1));
    assert_eq!(String::from_utf8_lossy(&o.stderr), "");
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

#[test]
fn error_inside_if_body() {
    let d = setup(&[("t.tcl", b"if {$x} {\n    puts [foo\n}\n")]);
    let o = run(d.path(), &["check", "t.tcl"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(
        stdout(&o).starts_with("t.tcl:2:10: error: syntax-error missing close-bracket"),
        "{}",
        stdout(&o)
    );
}

#[test]
fn expr_error_in_while() {
    let d = setup(&[("t.tcl", b"while {$i <} {}\n")]);
    let o = run(d.path(), &["check", "t.tcl"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(
        stdout(&o).starts_with("t.tcl:1:11: error: expr-syntax missing operand"),
        "{}",
        stdout(&o)
    );
}

#[test]
fn signatures_flag_enables_body_checks() {
    let d = setup(&[
        (
            "sig.toml",
            b"[[command]]\nname = \"foreach_in_collection\"\nargs = [{ name = \"var\", kind = \"var\", access = \"write\" }, { name = \"collection\" }, { name = \"body\", kind = \"script\" }]\n",
        ),
        ("t.tcl", b"foreach_in_collection c $cells {\n    puts [x\n}\n"),
    ]);
    let o = run(d.path(), &["check", "t.tcl"]);
    assert_eq!(o.status.code(), Some(0), "{}", stdout(&o));
    let o = run(d.path(), &["check", "--signatures", "sig.toml", "t.tcl"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(stdout(&o).contains("t.tcl:2:10"), "{}", stdout(&o));
}

#[test]
fn bad_signatures_file() {
    let d = setup(&[
        ("sig.toml", b"[[command]]\nname = 1\n"),
        ("t.tcl", b"set x 1\n"),
    ]);
    let o = run(d.path(), &["check", "--signatures", "sig.toml", "t.tcl"]);
    assert_eq!(o.status.code(), Some(2));
    assert!(
        stderr(&o).contains("plume: error: sig.toml:2:"),
        "{}",
        stderr(&o)
    );
}

#[test]
fn missing_signatures_file() {
    let d = setup(&[("t.tcl", b"set x 1\n")]);
    let o = run(d.path(), &["check", "--signatures", "nope.toml", "t.tcl"]);
    assert_eq!(o.status.code(), Some(2));
    assert!(stderr(&o).contains("nope.toml"), "{}", stderr(&o));
}

#[test]
fn check_stdin() {
    let d = setup(&[]);
    let o = run_stdin(d.path(), &["check", "-"], b"set x {a");
    assert_eq!(o.status.code(), Some(1));
    assert!(
        stdout(&o).starts_with("-:1:7: error: syntax-error missing close-brace"),
        "{}",
        stdout(&o)
    );
}

#[test]
fn check_stdin_filename() {
    let d = setup(&[]);
    let o = run_stdin(
        d.path(),
        &["check", "-", "--stdin-filename", "foo/bar.tcl"],
        b"set x {a",
    );
    assert_eq!(o.status.code(), Some(1));
    assert!(
        stdout(&o).starts_with("foo/bar.tcl:1:7: error: syntax-error missing close-brace"),
        "{}",
        stdout(&o)
    );
}

/// A text without a name knows its own `namespace path`, as a file does.
#[test]
fn check_stdin_follows_its_namespace_paths() {
    let d = setup(&[]);
    let script = |path: &str| {
        format!(
            "namespace eval lib {{proc incrr {{x}} {{return $x}}}}\n\
             namespace eval app {{\n{path}\nproc go {{}} {{return [incrr 4]}}\n}}\n"
        )
    };
    for path in [
        "namespace path ::lib",
        "namespace import ::lib::*",
        "namespace path $p",
    ] {
        let o = run_stdin(d.path(), &["check", "-"], script(path).as_bytes());
        assert!(
            !stdout(&o).contains("unknown-command"),
            "{path}: {}",
            stdout(&o)
        );
    }
    let o = run_stdin(d.path(), &["check", "-"], script("").as_bytes());
    assert!(
        stdout(&o).contains("did you mean \"incr\"?"),
        "{}",
        stdout(&o)
    );
}

/// Tcl's `source` stops at a Ctrl-Z, so nothing after it is code; and `--fix`
/// keeps it.
#[test]
fn check_stops_at_a_ctrl_z() {
    let d = setup(&[
        ("a.tcl", b"puts code\n\x1a{ [ \""),
        ("b.tcl", b"puts {\n\x1a}\n"),
    ]);
    let o = run(d.path(), &["check", "a.tcl"]);
    assert_eq!(o.status.code(), Some(0), "{}", stdout(&o));
    let o = run(d.path(), &["check", "b.tcl"]);
    assert!(stdout(&o).contains("syntax-error"), "{}", stdout(&o));
    let o = run_stdin(
        d.path(),
        &["check", "--fix", "--unsafe-fixes", "-"],
        b"puts [expr {[expr {1}] + 2}]\n\x1a[expr {[expr {1}] + 2}]\r\n",
    );
    assert_eq!(
        stdout(&o),
        "puts [expr {(1) + 2}]\n\x1a[expr {[expr {1}] + 2}]\r\n"
    );
}

#[test]
fn check_stdin_bom() {
    let d = setup(&[]);
    let o = run_stdin(d.path(), &["check", "-"], "\u{feff}set x {a".as_bytes());
    assert_eq!(o.status.code(), Some(1));
    assert!(
        stdout(&o).starts_with("-:1:7: error: syntax-error"),
        "{}",
        stdout(&o)
    );
}

#[test]
fn stdin_with_paths_is_usage_error() {
    let d = setup(&[("a.tcl", b"set x 1\n")]);
    let o = run_stdin(d.path(), &["check", "-", "a.tcl"], b"");
    assert_eq!(o.status.code(), Some(2));
    assert!(stderr(&o).starts_with("plume: error: "), "{}", stderr(&o));
}

#[test]
fn check_corpus_is_clean() {
    let corpus = Path::new(env!("CARGO_MANIFEST_DIR")).join("../plume-fmt/tests/corpus");
    let o = run(&corpus, &["check", "."]);
    assert_eq!(o.status.code(), Some(0), "{}{}", stdout(&o), stderr(&o));
    assert_eq!(stdout(&o), "All checks passed.\n");
}

/// The fenced blocks of `lang` in `docs/signatures.md`.
fn doc_blocks(lang: &str) -> Vec<String> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/signatures.md");
    let doc = fs::read_to_string(path).unwrap();
    let mut blocks = Vec::new();
    let mut current: Option<String> = None;
    for line in doc.lines() {
        match &mut current {
            None if line == format!("```{lang}") => current = Some(String::new()),
            Some(_) if line == "```" => blocks.extend(current.take()),
            Some(block) => {
                block.push_str(line);
                block.push('\n');
            }
            None => {}
        }
    }
    blocks
}

#[test]
fn docs_signature_examples_load() {
    let blocks = doc_blocks("toml");
    assert!(blocks.len() >= 3, "{blocks:?}");
    for block in &blocks {
        let d = setup(&[("sig.toml", block.as_bytes()), ("t.tcl", b"set x 1\n")]);
        let o = run(d.path(), &["check", "--signatures", "sig.toml", "t.tcl"]);
        // A non-signature block (the plume.toml config) fails to load.
        if block.contains("[project]") {
            assert_eq!(o.status.code(), Some(2), "{block}");
            continue;
        }
        assert_eq!(o.status.code(), Some(0), "{block}\n{}", stderr(&o));
    }
}

#[test]
fn docs_eda_example_works() {
    let sig = doc_blocks("toml")
        .into_iter()
        .find(|b| b.contains("foreach_in_collection"))
        .unwrap();
    let tcl = doc_blocks("tcl")
        .into_iter()
        .find(|b| b.contains("foreach_in_collection"))
        .unwrap();
    let bad: &[u8] = b"foreach_in_collection c $cs {\n    puts [x\n}\n\
redirect -variable r {\n    puts [y\n}\n\
redirect -append -file f {\n    puts [z\n}\n\
redirect -bogus f {\n    puts [w\n}\n";
    // The docs' block with its indentation taken out: the signatures put
    // it back, and without them the bodies are data and stay as they are.
    let mut flat = String::new();
    for line in tcl.lines() {
        flat.push_str(line.trim_start());
        flat.push('\n');
    }
    assert_ne!(flat, tcl, "the docs block has indented bodies");
    let d = setup(&[("sig.toml", sig.as_bytes()), ("bad.tcl", bad)]);
    let o = run_stdin(
        d.path(),
        &["format", "--signatures", "sig.toml", "-"],
        flat.as_bytes(),
    );
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    assert_eq!(stdout(&o), tcl);
    let o = run_stdin(d.path(), &["format", "-"], flat.as_bytes());
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    assert_eq!(stdout(&o), flat);
    let o = run(
        d.path(),
        &[
            "check",
            "--format",
            "concise",
            "--signatures",
            "sig.toml",
            "bad.tcl",
        ],
    );
    assert_eq!(o.status.code(), Some(1));
    assert_eq!(
        stdout(&o),
        "bad.tcl:2:10: error: syntax-error missing close-bracket\n\
bad.tcl:5:10: error: syntax-error missing close-bracket\n\
bad.tcl:8:10: error: syntax-error missing close-bracket\n\
bad.tcl:10:10: error: command-args bad option \"-bogus\": must be -append, -file, -tee, or -variable\n\
Found 4 problems in 1 file.\n"
    );
}

#[test]
fn json_fix_object() {
    let d = setup(&[("ws.tcl", b"set x 1  \n")]);
    let o = run(
        d.path(),
        &["check", "--mode", "strict", "--format", "json", "ws.tcl"],
    );
    assert_eq!(o.status.code(), Some(1));
    let got: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    let want = serde_json::json!([{
        "path": "ws.tcl",
        "rule": "trailing-whitespace",
        "severity": "warning",
        "message": "trailing whitespace",
        "range": {"start": {"line": 1, "column": 8}, "end": {"line": 1, "column": 10}},
        "fix": {
            "message": "Remove trailing whitespace",
            "applicability": "safe",
            "edits": [{
                "range": {"start": {"line": 1, "column": 8}, "end": {"line": 1, "column": 10}},
                "replacement": ""
            }]
        }
    }]);
    assert_eq!(got, want);
}

/// The repository's `docs/NAME`.
fn doc(name: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../docs")
        .join(name);
    fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

#[test]
fn docs_list_every_rule() {
    let text = doc("rules.md");
    let headings: Vec<&str> = text
        .lines()
        .filter_map(|line| line.strip_prefix("## `")?.strip_suffix('`'))
        .collect();
    let names: Vec<&str> = plume_lint::RULES.iter().map(|r| r.name).collect();
    assert_eq!(headings, names, "docs/rules.md headings vs RULES, in order");
}

#[test]
fn docs_config_examples_load() {
    let text = doc("configuration.md");
    let mut blocks = Vec::new();
    let mut current: Option<String> = None;
    for line in text.lines() {
        match &mut current {
            None if line.trim_start() == "```toml" => current = Some(String::new()),
            Some(block) if line.trim_start() == "```" => {
                blocks.push(std::mem::take(block));
                current = None;
            }
            Some(block) => {
                block.push_str(line);
                block.push('\n');
            }
            None => {}
        }
    }
    assert!(current.is_none(), "unclosed ```toml block");
    assert!(blocks.len() >= 10, "only {} toml blocks", blocks.len());
    for block in &blocks {
        if let Err(e) = plume_config::parse_config(block, Path::new("plume.toml")) {
            panic!("{e}\n{block}");
        }
    }
}

#[test]
fn jobs_is_a_positive_number_and_changes_no_output() {
    let dir = setup(&[("a.tcl", b"string length\n"), ("b.tcl", b"string length\n")]);
    for bad in ["0", "many"] {
        let o = run(dir.path(), &["check", "--jobs", bad]);
        assert_eq!(o.status.code(), Some(2), "--jobs {bad}");
        assert!(stderr(&o).contains("--jobs"), "{}", stderr(&o));
    }
    let one = run(dir.path(), &["check", "--jobs", "1"]);
    let four = run(dir.path(), &["check", "--jobs", "4"]);
    assert_eq!(one.status.code(), Some(1), "{}", stderr(&one));
    assert_eq!(stdout(&one), stdout(&four));
    let o = run(dir.path(), &["format", "--jobs", "0"]);
    assert_eq!(o.status.code(), Some(2));
}

/// Two files with a mistake in each that plume isn't sure of, one with a
/// finding too.
fn unsure() -> tempfile::TempDir {
    setup(&[
        (
            "flow/a.tcl",
            b"proc p {s} {\n    puts a b c d\n    eval $s\n    puts $x\n}\n",
        ),
        ("flow/b.tcl", b"catch {incr n abc}\n"),
    ])
}

#[test]
fn explain_quiet_prints_why_a_rule_is_quiet() {
    const A: &str = "flow/a.tcl:4:10: quiet: unknown-variable can't read \"x\": no such variable (line 3 runs a script that plume can't read)\n";
    let dir = unsure();
    let explain = |more: &[&str]| {
        let args = [&["check", "--explain-quiet"], more].concat();
        run(dir.path(), &args)
    };
    let plain = run(dir.path(), &["check", "flow/a.tcl"]);
    let o = explain(&["flow/a.tcl"]);
    assert_eq!(o.status.code(), Some(1));
    assert_eq!(stdout(&o), format!("{}{A}", stdout(&plain)));
    // A file without a finding stays clean.
    let o = explain(&["--format", "concise", "flow/b.tcl"]);
    assert_eq!(o.status.code(), Some(0));
    assert_eq!(
        stdout(&o),
        "All checks passed.\nflow/b.tcl:1:15: quiet: command-args expected integer but got \"abc\" (\"catch\" on line 1 catches the error)\n"
    );
    // The files in the order of the findings, however many threads there are.
    let (one, four) = (explain(&["--jobs", "1"]), explain(&["--jobs", "4"]));
    assert_eq!(stdout(&one), stdout(&four));
    let files: Vec<String> = stdout(&one)
        .lines()
        .filter(|line| line.contains(": quiet: "))
        .map(|line| line.split(':').next().unwrap().to_owned())
        .collect();
    assert_eq!(files.len(), 2, "{}", stdout(&one));
    assert!(files[0].ends_with("a.tcl") && files[1].ends_with("b.tcl"));
}

#[test]
fn explain_quiet_leaves_out_what_is_never_reported() {
    let dir = setup(&[("a.tcl", b"")]);
    let quiet = |src: &str, more: &[&str]| {
        fs::write(dir.path().join("a.tcl"), src).unwrap();
        let args = [&["check", "--explain-quiet", "a.tcl"], more].concat();
        let o = run(dir.path(), &args);
        assert_eq!(o.status.code(), Some(0), "{src}");
        stdout(&o).lines().count() - 1
    };
    assert_eq!(quiet("catch {incr n abc}\n", &[]), 1);
    assert_eq!(quiet("catch {incr n abc} ;# noqa: command-args\n", &[]), 0);
    assert_eq!(quiet("if 0 {\n    catch {incr n abc}\n}\n", &[]), 0);
    assert_eq!(
        quiet("catch {incr n abc}\n", &["--ignore", "command-args"]),
        0
    );
    assert_eq!(quiet("incr n 1\n", &[]), 0);
}

#[test]
fn explain_quiet_is_for_the_line_formats() {
    let dir = unsure();
    for more in [
        &["--format", "json"][..],
        &["--format", "github"],
        &["--fix"],
        &["--fix", "--diff"],
    ] {
        let args = [&["check", "--explain-quiet"], more].concat();
        let o = run(dir.path(), &args);
        assert_eq!(o.status.code(), Some(2), "{more:?}");
        assert_eq!(stdout(&o), "", "{more:?}");
        assert!(stderr(&o).contains("--explain-quiet"), "{}", stderr(&o));
    }
}

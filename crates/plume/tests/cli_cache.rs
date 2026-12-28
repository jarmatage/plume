//! `cache = true` and `--no-cache`: whatever the cache holds, `plume check`
//! prints what it prints without one, and ends with the same code.
//!
//! Every `plume` runs with `HOME` and the XDG directories in a temp
//! directory, so that no test touches the developer's own cache.

/// The changes between two runs that the in-memory cache is tested with too.
#[path = "../../plume-lint/tests/common/mod.rs"]
mod lint;

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use lint::ROWS;

const LIB: &str = "proc f {a b} {}\n";
const MAIN: &str = "source [file join [file dirname [info script]] lib.tcl]\nf 1\n";
const WRONG: &str = "wrong # args: should be \"f a b\"";

/// A project in `w`, and a home of its own beside it.
struct Project {
    dir: tempfile::TempDir,
}

impl Project {
    fn new(files: &[(&str, &str)]) -> Project {
        let temp = fs::canonicalize(std::env::temp_dir()).unwrap();
        let project = Project {
            dir: tempfile::tempdir_in(temp).unwrap(),
        };
        project.write("w/plume.toml", "cache = true\n");
        for (name, text) in files {
            project.write(name, text);
        }
        project
    }

    fn at(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    fn write(&self, name: &str, text: &str) {
        let path = self.at(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_plume"));
        command
            .current_dir(self.at("w"))
            .env("XDG_CONFIG_HOME", self.at("config"))
            .env("XDG_CACHE_HOME", self.at("cache"))
            .env("HOME", self.at("home"))
            .env("PATH", "")
            .env_remove("TCLLIBPATH")
            .arg("check")
            .args(args);
        command
    }

    /// What a run prints and its exit code.
    fn run(&self, args: &[&str]) -> (String, String, Option<i32>) {
        said(&self.command(args).output().unwrap())
    }

    /// Runs with the cache, which must say what a run without one says, and
    /// returns that.
    fn check(&self, args: &[&str]) -> String {
        let plain = self.run(&[args, &["--no-cache"]].concat());
        let with = self.run(args);
        assert_eq!(with, plain, "{args:?}");
        with.0
    }

    /// The cache files, with their texts.
    fn caches(&self) -> BTreeMap<PathBuf, String> {
        let Ok(entries) = fs::read_dir(self.at("cache/plume")) else {
            return BTreeMap::new();
        };
        entries
            .map(|e| e.unwrap().path())
            .map(|path| {
                let text = fs::read_to_string(&path).unwrap();
                (path, text)
            })
            .collect()
    }

    /// The only cache file, and its text.
    fn cache(&self) -> (PathBuf, String) {
        let caches = self.caches();
        assert_eq!(caches.len(), 1, "{:?}", caches.keys());
        caches.into_iter().next().unwrap()
    }
}

fn said(output: &Output) -> (String, String, Option<i32>) {
    let text = |bytes: &[u8]| String::from_utf8(bytes.to_vec()).unwrap();
    (
        text(&output.stdout),
        text(&output.stderr),
        output.status.code(),
    )
}

fn project() -> Project {
    Project::new(&[("w/main.tcl", MAIN), ("w/lib.tcl", LIB)])
}

#[test]
fn a_cache_is_made_only_when_it_is_asked_for() {
    let p = project();
    p.write("w/plume.toml", "");
    p.run(&["."]);
    assert!(!p.at("cache").exists() && !p.at("home").exists());
    // The user's config turns it on, a project's turns it off again, and
    // the flag wins over both.
    p.write("config/plume/plume.toml", "cache = true\n");
    p.run(&[".", "--no-cache"]);
    assert_eq!(p.caches().len(), 0);
    p.run(&["."]);
    assert_eq!(p.caches().len(), 1);
    fs::remove_dir_all(p.at("cache")).unwrap();
    p.write("w/plume.toml", "cache = false\n");
    p.run(&["."]);
    assert_eq!(p.caches().len(), 0);
}

#[test]
fn the_cache_is_the_users_alone_and_is_written_once() {
    let p = project();
    assert!(p.check(&["."]).contains(WRONG));
    let (path, text) = p.cache();
    let name = path.file_name().unwrap().to_str().unwrap();
    assert!(name.starts_with("w-") && name.ends_with(".summaries"));
    assert!(text.contains("main.tcl") && text.contains("lib.tcl"));
    // It holds no source text.
    assert!(!text.contains("proc f") && !text.contains("file join"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(path.parent().unwrap()), 0o700);
        assert_eq!(mode(&path), 0o600);
        // A run that finds everything leaves the file as it is.
        let before = fs::metadata(&path).unwrap().ino();
        p.check(&["."]);
        p.check(&["main.tcl"]);
        assert_eq!(fs::metadata(&path).unwrap().ino(), before);
        assert_eq!(p.cache().1, text);
    }
}

#[test]
fn every_change_of_a_workspace_is_seen() {
    for (what, before, after) in ROWS {
        let p = Project::new(&[]);
        p.write(
            "w/plume.toml",
            "cache = true\nmode = \"strict\"\n[project]\npackage-paths = [\"../pkgs\"]\n",
        );
        for files in [before, after, before, after] {
            for name in ["w", "pkgs"] {
                for entry in fs::read_dir(p.at(name)).into_iter().flatten() {
                    let path = entry.unwrap().path();
                    if path.is_dir() {
                        fs::remove_dir_all(path).unwrap();
                    } else if !path.ends_with("plume.toml") {
                        fs::remove_file(path).unwrap();
                    }
                }
            }
            for (name, text) in *files {
                p.write(
                    &name[1..],
                    &text.replace("/w/", &format!("{}/", p.at("w").display())),
                );
            }
            let plain = p.run(&[".", "--no-cache"]);
            assert_eq!(p.run(&["."]), plain, "{what}");
            assert_eq!(p.run(&["."]), plain, "{what}, again");
        }
    }
}

/// Adds a file that a check of `main.tcl` doesn't see and one of everything
/// summarizes: another file sources it.
fn apart(p: &Project) {
    p.write("w/apart.tcl", "set x 1\n");
    p.write("w/other.tcl", "source apart.tcl\n");
}

/// Whether `cached`, lines of a cache, has a summary of the file `name`.
fn has(cached: &str, name: &str) -> bool {
    cached.contains(&format!("/{name}\",\"signatures\""))
}

#[test]
fn a_check_of_one_file_keeps_what_the_whole_check_stored() {
    let p = project();
    apart(&p);
    // A file that stands alone has no summary: the check analyzes it once.
    p.write("w/alone.tcl", "set x 1\n");
    p.check(&["."]);
    let (_, all) = p.cache();
    assert!(has(&all, "apart.tcl") && !has(&all, "alone.tcl"));
    p.write("w/main.tcl", &format!("{MAIN}f 1 2\n"));
    p.check(&["main.tcl"]);
    let (_, now) = p.cache();
    assert!(now != all && has(&now, "apart.tcl"));
    // A file that is gone goes with the next change.
    fs::remove_file(p.at("w/apart.tcl")).unwrap();
    p.write("w/main.tcl", MAIN);
    p.check(&["main.tcl"]);
    assert!(!has(&p.cache().1, "apart.tcl"));
}

#[test]
fn signature_files_and_the_environment_count() {
    let run = "source $::env(LIBS)/lib.tcl\nf 1\nin_scope 1 {set y 1}\n";
    let p = Project::new(&[
        ("w/main.tcl", run),
        ("w/one/lib.tcl", LIB),
        ("w/two/lib.tcl", "proc f {a} {}\n"),
    ]);
    let config = |libs: &str| {
        let text = format!(
            "cache = true\n[project]\nsignatures = [\"sigs.toml\"]\n[project.env]\nLIBS = \"./{libs}\"\n"
        );
        p.write("w/plume.toml", &text);
    };
    let signature = |ty: &str| {
        let text = format!(
            "[[command]]\nname = \"in_scope\"\nargs = [{{ name = \"a\" }}, {{ name = \"b\"{ty} }}]\n"
        );
        p.write("w/sigs.toml", &text);
    };
    config("one");
    signature("");
    assert!(p.check(&["main.tcl"]).contains(WRONG));
    let (_, first) = p.cache();
    config("two");
    assert!(!p.check(&["main.tcl"]).contains(WRONG));
    let (_, second) = p.cache();
    assert_ne!(first, second);
    signature(", type = \"script\"");
    p.check(&["main.tcl"]);
    let (_, third) = p.cache();
    assert_ne!(second, third);
    // Each is kept beside the others.
    config("one");
    signature("");
    assert!(p.check(&["main.tcl"]).contains(WRONG));
    assert_eq!(p.cache().1, third);
}

#[test]
fn another_plume_starts_anew() {
    let p = project();
    p.check(&["."]);
    let (path, text) = p.cache();
    // The first line is `plume-cache 1 IDENTITY ROOT`.
    let identity = text.split(' ').nth(2).unwrap();
    fs::write(&path, text.replacen(identity, "0123456789abcdef", 1)).unwrap();
    p.check(&["."]);
    assert_eq!(p.cache().1.lines().next(), text.lines().next());
}

#[test]
fn a_damaged_cache_is_as_good_as_none() {
    let p = project();
    let expected = p.check(&["."]);
    let (path, text) = p.cache();
    let half = &text[..text.len() / 2];
    let lied = text.replace("\"params\"", "\"parans\"");
    for damaged in ["", "x", half, &lied, &text.replace("[1,", "[9,")] {
        fs::write(&path, damaged).unwrap();
        assert_eq!(p.check(&["."]), expected);
        assert_eq!(p.check(&["."]), expected);
    }
    // Something else is where the file or the directory should be.
    fs::remove_file(&path).unwrap();
    fs::create_dir(&path).unwrap();
    assert_eq!(p.check(&["."]), expected);
    fs::remove_dir_all(p.at("cache")).unwrap();
    p.write("cache/plume", "a file");
    assert_eq!(p.check(&["."]), expected);
}

#[cfg(unix)]
#[test]
fn a_directory_that_cant_be_written_is_no_error() {
    use std::os::unix::fs::PermissionsExt;
    let p = project();
    fs::create_dir(p.at("cache")).unwrap();
    let mode = |mode| {
        fs::set_permissions(p.at("cache"), fs::Permissions::from_mode(mode)).unwrap();
    };
    mode(0o500);
    assert!(p.check(&["."]).contains(WRONG));
    assert_eq!(p.caches().len(), 0);
    mode(0o700);
    // Nor is having nowhere to put it.
    let output = p
        .command(&["."])
        .env("XDG_CACHE_HOME", "relative")
        .env_remove("HOME")
        .output()
        .unwrap();
    assert!(said(&output).0.contains(WRONG));
    assert!(!p.at("w/relative").exists() && !p.at("home").exists());
    // A relative or empty variable counts as unset.
    for value in ["relative", ""] {
        p.command(&["."])
            .env("XDG_CACHE_HOME", value)
            .output()
            .unwrap();
        assert!(p.at("home/.cache/plume").is_dir());
        assert!(!p.at("w/relative").exists());
        fs::remove_dir_all(p.at("home")).unwrap();
    }
}

#[test]
fn runs_at_once_leave_a_whole_cache() {
    let p = project();
    for i in 0..40 {
        p.write(
            &format!("w/f{i}.tcl"),
            &format!("proc p{i} {{a b}} {{}}\np{i} 1\n"),
        );
    }
    let expected = p.run(&[".", "--no-cache"]);
    for _ in 0..4 {
        let runs: Vec<_> = (0..6)
            .map(|_| {
                p.command(&["."])
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped())
                    .spawn()
                    .unwrap()
            })
            .collect();
        for run in runs {
            assert_eq!(said(&run.wait_with_output().unwrap()), expected);
        }
        // One file, no leftovers, and nothing in it to make again.
        let (_, text) = p.cache();
        assert_eq!(p.run(&["."]), expected);
        assert_eq!(p.cache().1, text);
        fs::remove_dir_all(p.at("cache")).unwrap();
    }
}

#[test]
fn stdin_is_not_stored() {
    let p = project();
    p.check(&["."]);
    let (_, before) = p.cache();
    let run = |name: &[&str], text: &str| {
        let mut child = p
            .command(&[&["-"], name].concat())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(text.as_bytes())
            .unwrap();
        said(&child.wait_with_output().unwrap()).0
    };
    // The text on stdin is what counts, and the file's stays in the cache.
    let named = &["--stdin-filename", "main.tcl"];
    assert!(!run(named, &format!("{MAIN}\n").replace("f 1", "f 1 2")).contains(WRONG));
    assert!(run(named, MAIN).contains(WRONG));
    run(
        &["--stdin-filename", "new.tcl"],
        "proc unsaved_name {} {}\n",
    );
    run(&[], "proc unsaved_name {} {}\n");
    assert_eq!(p.cache().1, before);
}

#[test]
fn a_fix_leaves_the_fixed_texts_in_the_cache() {
    let p = project();
    p.write(
        "w/fix.tcl",
        "if {[expr {$argc + 1}]} {set x 1}\nexpr $argc + 1\n",
    );
    let plain = Project::new(&[("w/main.tcl", MAIN), ("w/lib.tcl", LIB)]);
    plain.write("w/fix.tcl", &fs::read_to_string(p.at("w/fix.tcl")).unwrap());
    let args = [".", "--fix", "--unsafe-fixes"];
    let fixed = p.run(&args);
    assert_eq!(fixed, plain.run(&[&args[..], &["--no-cache"]].concat()));
    assert_eq!(
        fs::read(p.at("w/fix.tcl")).unwrap(),
        fs::read(plain.at("w/fix.tcl")).unwrap()
    );
    let (_, text) = p.cache();
    p.check(&["."]);
    assert_eq!(p.cache().1, text);
}

#[test]
fn a_summary_that_was_not_used_for_long_is_evicted() {
    let p = project();
    apart(&p);
    p.check(&["."]);
    let (path, text) = p.cache();
    assert!(has(&text, "apart.tcl"));
    // `CHECKSUM DAY KEY<tab>SUMMARY`.
    let old: Vec<String> = text
        .lines()
        .map(|line| {
            if has(line, "apart.tcl") {
                let mut parts: Vec<&str> = line.splitn(3, ' ').collect();
                parts[1] = "100";
                parts.join(" ")
            } else {
                line.to_owned()
            }
        })
        .collect();
    fs::write(&path, old.join("\n") + "\n").unwrap();
    // Though the run finds all it needs.
    p.check(&["main.tcl"]);
    let (_, now) = p.cache();
    assert!(has(&now, "main.tcl") && !has(&now, "apart.tcl"));
}

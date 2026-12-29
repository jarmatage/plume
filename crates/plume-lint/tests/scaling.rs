//! Linting time grows about linearly with the file: each input below is
//! linted at size n and at 4n, and the second may not take [`LIMIT`] times
//! as long as the first. Where some step of the analysis or a rule compares
//! every command, proc or class with every other one, it takes about sixteen
//! times as long. The two times are compared with each other, not with a
//! bound, so a slow machine or a debug build passes like a fast one.

mod common;

use std::fmt::Write;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use common::{REGISTRY, options_with};
use plume_analysis::testing::MemoryHost;
use plume_analysis::{FileContext, Workspace, WorkspaceOptions};
use plume_lint::{LintOptions, RULES, RuleSet, fix_all, lint, lint_in};
use plume_syntax::LineIndex;

/// The growth from n to 4n at which an input fails.
const LIMIT: f64 = 8.0;

/// How often a pair of sizes is timed before it fails: the least time of
/// each size counts, so a passing interruption of one run does not.
const TRIES: usize = 3;

/// Every rule.
fn all_rules() -> LintOptions {
    let names: Vec<&str> = RULES.iter().map(|r| r.name).collect();
    // Loading the signatures would count against the first run.
    LazyLock::force(&REGISTRY);
    options_with(RuleSet::new(&names, &[] as &[&str]).unwrap())
}

/// Fails when linting `input(4 * n)`, all rules enabled, takes [`LIMIT`]
/// times as long as linting `input(n)`.
fn assert_linear(what: &str, n: usize, input: impl Fn(usize) -> String) {
    let options = all_rules();
    let sources = [input(n), input(4 * n)];
    assert_growth(what, n, |size| {
        lint(&sources[size], &REGISTRY, &options).len()
    });
}

/// Fails when `run(1)`, the input of size 4n, takes [`LIMIT`] times as long
/// as `run(0)`, the one of size `n`; each gives its number of findings.
fn assert_growth(what: &str, n: usize, run: impl Fn(usize) -> usize) {
    let mut least = [Duration::MAX; 2];
    let mut growth = f64::INFINITY;
    for _ in 0..TRIES {
        for (size, least) in least.iter_mut().enumerate() {
            let start = Instant::now();
            let found = run(size);
            let took = start.elapsed();
            eprintln!("{what}: {took:?}, {found} findings");
            *least = (*least).min(took);
        }
        growth = least[1].as_secs_f64() / least[0].as_secs_f64();
        eprintln!("{what}: {growth:.2} times from {n} to 4 x {n}");
        if growth < LIMIT {
            return;
        }
    }
    panic!("{what}: {growth:.2} times from {n} to 4 x {n}, {least:?}");
}

#[test]
fn long_flat_script() {
    assert_linear("set commands", 5_000, |n| {
        let mut src = String::new();
        for i in 0..n {
            writeln!(src, "set x{i} {i}").unwrap();
        }
        src
    });
}

/// A block that is commented out, some of its lines ending in a backslash.
#[test]
fn many_comments() {
    assert_linear("comments", 5_000, |n| {
        "# set_false_path -from a \\\n# -to b\n".repeat(n)
    });
}

/// The column of a finding doesn't take a walk from the start of its line.
#[test]
fn many_findings_on_one_line() {
    let options = all_rules();
    let sources = [40_000, 160_000].map(|n| "\"".repeat(n));
    assert_growth("quotes on one line", 40_000, |size| {
        let index = LineIndex::new(&sources[size]);
        let found = lint(&sources[size], &REGISTRY, &options);
        let ends = found.iter().map(|d| index.line_col(d.range.end()).col);
        assert!(ends.max() > Some(1));
        found.len()
    });
}

#[test]
fn many_fixes() {
    let options = all_rules();
    let sources = [5_000, 20_000].map(|n| "foo \n".repeat(n));
    assert_growth("fixes", 5_000, |size| {
        let context = FileContext::standalone();
        fix_all(&sources[size], &REGISTRY, &options, &context, false).applied
    });
}

#[test]
fn many_procs() {
    assert_linear("pairs of procs", 1_500, |n| {
        let mut src = String::new();
        for i in 0..n {
            writeln!(
                src,
                "proc p{i} {{a b}} {{\n    set c [expr {{$a + $b}}]\n    p{j} $c 2\n    ::ns{j}::q{j} 1 $c\n    return $c\n}}\nproc ns{i}::q{i} {{a b}} {{\n    p{j} $a $b\n}}",
                j = i / 2
            )
            .unwrap();
        }
        src
    });
}

#[test]
fn many_classes() {
    // Relative `oo::define`s inside a namespace may name any class with
    // that tail, so each is matched against the classes by name.
    assert_linear("classes", 2_500, |n| {
        let mut classes = String::new();
        for i in 0..n {
            writeln!(
                classes,
                "    oo::class create C{i}\n    oo::define C{i} {{ variable v }}"
            )
            .unwrap();
        }
        format!("namespace eval app {{\n{classes}}}\n")
    });
}

#[test]
fn long_proc_body() {
    // Each `llength yN` is a `missing-dollar` candidate that looks for an
    // earlier write of its name in the proc.
    assert_linear("pairs in a proc body", 7_500, |n| {
        let mut body = String::new();
        for i in 0..n {
            writeln!(body, "    set x{i} 1\n    llength y{i}").unwrap();
        }
        format!("proc p {{}} {{\n{body}}}\n")
    });
}

#[test]
fn many_uses_of_one_variable() {
    // `array-scalar-mismatch` compares each use of a name with the uses of
    // the other shape before it.
    assert_linear("uses at global scope", 15_000, |n| {
        format!("set x 1\n{}", "puts $x\n".repeat(n))
    });
    assert_linear("uses in a proc", 15_000, |n| {
        let body = "    puts $x\n".repeat(n);
        format!("proc p {{}} {{\n    set x 1\n{body}}}\n")
    });
}

/// Four letters for a number below 10,000, so that a name with them is a word
/// of its own.
fn letters(mut i: usize) -> String {
    let mut letters = String::new();
    for _ in 0..4 {
        letters.push(char::from(b"bcdfghjklm"[i % 10]));
        i /= 10;
    }
    letters
}

/// Each read misspells one of the variables, the second as a global, each call
/// a command, and each condition lacks a `$`.
#[test]
fn many_misspelled_names() {
    assert_linear("misspelled names", 1_500, |n| {
        let mut src = String::new();
        for i in 0..n {
            let part = letters(i);
            writeln!(
                src,
                "set a{part}xyz 1\nputs $a{part}xzyz\nputs $::a{part}xyzz\nbraek\nif {{a{part}xyz}} {{}}"
            )
            .unwrap();
        }
        src
    });
}

/// Each call misspells one of the procs.
#[test]
fn many_misspelled_procs() {
    assert_linear("misspelled procs", 500, |n| {
        let mut src = String::new();
        for i in 0..n {
            let part = letters(i);
            writeln!(src, "proc run_a{part}xyz {{}} {{}}\nrun_a{part}xzyz").unwrap();
        }
        src
    });
}

/// Files that see each other share what they see: checking them all takes
/// about as much per file however many there are.
#[test]
fn many_files_sourced_by_one_root() {
    let options = all_rules();
    let trees = [150, 600].map(|n| {
        let mut root = String::new();
        let mut files = Vec::new();
        for i in 0..n {
            writeln!(
                root,
                "source [file join [file dirname [info script]] f{i}.tcl]"
            )
            .unwrap();
            let mut text = String::new();
            writeln!(text, "proc p{i} {{s}} {{uplevel 1 $s}}\np{i} {{set x 1}}").unwrap();
            let mut path = String::new();
            write!(path, "/w/f{i}.tcl").unwrap();
            files.push((path, text));
        }
        files.push(("/w/root.tcl".to_owned(), root));
        files
    });
    assert_growth("files of one root", 150, |size| {
        let files: Vec<(&str, &str)> = trees[size]
            .iter()
            .map(|(path, text)| (path.as_str(), text.as_str()))
            .collect();
        let paths: Vec<PathBuf> = files.iter().map(|(path, _)| path.into()).collect();
        let host_options = WorkspaceOptions {
            roots: vec![PathBuf::from("/w")],
            ..WorkspaceOptions::default()
        };
        let workspace = Workspace::build(&mut MemoryHost::new(&files), &paths, &host_options);
        files
            .iter()
            .map(|(path, text)| {
                let context = workspace.context(Path::new(path));
                lint_in(text, &REGISTRY, &options, &context).len()
            })
            .sum()
    });
}

/// Typed receivers at the top level, each a global that something else of
/// the file may write and that some method may retype.
#[test]
fn many_receivers_where_a_method_reaches_its_caller() {
    assert_linear("typed receivers", 500, |n| {
        let mut src =
            "oo::class create R {method m {} {upvar 1 x y}}\noo::class create C {method n {} {}}\n"
                .to_owned();
        for i in 0..n {
            writeln!(src, "set o{i} [C new]\n$o{i} n").unwrap();
        }
        src
    });
}

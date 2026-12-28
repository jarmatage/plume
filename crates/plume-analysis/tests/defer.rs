//! Deferred summaries: which texts a build may put off summarizing, and how
//! many files a build for one checked file summarizes.

mod common;

use std::collections::BTreeMap;
use std::fmt::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use common::{FOO_INDEX, summary};
use plume_analysis::testing::{MemoryHost, may_link, parses_kept, summary_of};
use plume_analysis::{Analyzed, SummaryCache, Workspace, WorkspaceHost, WorkspaceOptions};
use plume_signatures::Registry;
use proptest::prelude::*;

/// Each script links, and tclsh 8.6 reads each escaped word as the plain one.
#[test]
fn an_escaped_spelling_may_link() {
    for text in [
        "source /w/a.tcl",
        r"so\urce /w/a.tcl",
        r"sour\ce /w/a.tcl",
        r"\x73ource /w/a.tcl",
        r"\163ource /w/a.tcl",
        r"\u0073ource /w/a.tcl",
        r"\U000073ource /w/a.tcl",
        r"pa\ckage require foo",
        r"lappend auto\_path /opt",
        r"tcl::tm\:\:path add /opt",
        // A `-` that isn't right before the word, and a second occurrence.
        r#"package ifneeded foo 1.0 "set a -\nsource /w/a.tcl""#,
        "puts -source; source /w/a.tcl",
    ] {
        assert!(may_link(text), "{text}");
        assert!(summary("/w/m.tcl", text).links(), "{text}");
    }
}

#[test]
fn a_text_that_spells_none_of_the_words_cannot_link() {
    for text in [
        "",
        "create_clock -name clk -period 10 [get_ports clk]\nset_input_delay 0.5 -clock clk \\\n    [all_inputs]\n",
        "set_false_path -through [get_pins {u0/a[3]}]\n",
        "proc p {x} {return $x}\n",
        r#"set a "x\ty""#,
        r"puts a\r\a",
        r"puts \[x\]\$y\{\}",
        // SDC options that are part of longer words.
        "create_generated_clock -source [get_ports k] -divide_by 2 [get_pins u/q]\n",
        "set_clock_latency -source 0.2 [get_clocks c1]\nfoo -package x -auto_path y\n",
        // Tcl adds the module path here; a summary reads no link.
        "namespace eval tcl::tm {path add /opt}",
    ] {
        assert!(!may_link(text), "{text}");
        assert!(!summary("/w/m.tcl", text).links(), "{text}");
    }
}

/// Pieces of the linking commands, and the escapes that can spell them.
const FRAGMENTS: &[&str] = &[
    "source",
    "so",
    "urce",
    "sour",
    "ce",
    "ource",
    "package",
    "pa",
    "ckage",
    "kage",
    "auto_path",
    "auto",
    "_path",
    "tcl::tm::path",
    "tcl::",
    "tm",
    "::",
    "path",
    "lappend",
    "set",
    "require",
    "provide",
    "ifneeded",
    "add",
    "foo",
    "1.0",
    "/opt",
    "a.tcl",
    "\\",
    "\\x73",
    "\\163",
    "\\u0073",
    "\\165",
    "x73",
    "163",
    "u",
    "s",
    "o",
    "r",
    "c",
    "e",
    "p",
    "a",
    "k",
    "g",
    "_",
    "t",
    "m",
    ":",
    " ",
    " ",
    " ",
    "\n",
    ";",
    "{",
    "}",
    "[",
    "]",
    "\"",
    "$",
    "-",
    "-source",
    "-package",
];

proptest! {
    #![proptest_config(ProptestConfig::with_cases(4096))]

    #[test]
    fn a_text_that_may_not_link_does_not(
        parts in prop::collection::vec(prop::sample::select(FRAGMENTS), 0..16),
    ) {
        let text = parts.concat();
        prop_assert!(may_link(&text) || !summary("/w/m.tcl", &text).links(), "{text:?}");
    }
}

/// One command of each kind a summary reads a link from.
const LINKING: &[&str] = &[
    "source /w/a.tcl",
    "package require foo",
    "package provide foo 1.0",
    "package ifneeded foo 1.0 {source /w/a.tcl}",
    "lappend auto_path /opt",
    "set auto_path /opt",
    "tcl::tm::path add /opt",
];

/// `c` written as itself or as one of Tcl's escapes; `\c` is not always `c`.
fn spelled(c: char, how: u8) -> String {
    let code = u32::from(c);
    let mut out = String::new();
    match how {
        _ if c == ' ' => out.push(c),
        0 => write!(out, "\\{c}").unwrap(),
        1 => write!(out, "\\x{code:02x}").unwrap(),
        2 => write!(out, "\\{code:03o}").unwrap(),
        3 => write!(out, "\\u{code:04x}").unwrap(),
        4 => write!(out, "\\U{code:08x}").unwrap(),
        _ => out.push(c),
    }
    out
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(4096))]

    /// A linking command with some of its characters escaped.
    #[test]
    fn an_escaped_command_that_links_may_link(
        command in prop::sample::select(LINKING),
        escapes in prop::collection::vec((0..64usize, 0..5u8), 1..3),
    ) {
        let text: String = command
            .chars()
            .enumerate()
            .map(|(at, c)| {
                let how = escapes
                    .iter()
                    .find(|(escaped, _)| escaped % command.len() == at)
                    .map_or(5, |&(_, how)| how);
                spelled(c, how)
            })
            .collect();
        prop_assert!(may_link(&text) || !summary("/w/m.tcl", &text).links(), "{text:?}");
    }
}

#[test]
fn a_build_for_one_file_summarizes_what_links_and_what_it_sees() {
    let mut files = vec![
        (
            "/w/run.tcl".to_owned(),
            "source [file join [file dirname [info script]] checked.tcl]\n\
             source [file join [file dirname [info script]] helpers.tcl]\n"
                .to_owned(),
        ),
        (
            "/w/checked.tcl".to_owned(),
            "package require foo\nhelper\n".to_owned(),
        ),
        (
            "/w/helpers.tcl".to_owned(),
            "proc helper {} {}\n".to_owned(),
        ),
        ("/w/foo/pkgIndex.tcl".to_owned(), FOO_INDEX.to_owned()),
        (
            "/w/foo/foo.tcl".to_owned(),
            "package provide foo 1.0\n".to_owned(),
        ),
    ];
    for i in 0..300 {
        let mut path = String::new();
        write!(path, "/w/sdc/c{i}.sdc").unwrap();
        files.push((path, "proc constraint {} {}\n".to_owned()));
    }
    let borrowed: Vec<(&str, &str)> = files
        .iter()
        .map(|(path, text)| (path.as_str(), text.as_str()))
        .collect();
    let paths: Vec<PathBuf> = files.iter().map(|(path, _)| path.into()).collect();
    let options = WorkspaceOptions {
        roots: vec![PathBuf::from("/w")],
        package_paths: Vec::new(),
        checked: Some(vec![PathBuf::from("/w/checked.tcl")]),
        jobs: None,
        ignored: Vec::new(),
        unlisted: false,
    };
    let mut cache = SummaryCache::new();
    let workspace = Workspace::build_cached(
        &mut MemoryHost::new(&borrowed),
        &paths,
        &options,
        &mut cache,
    );
    // run, checked, the index and foo.tcl link; helpers.tcl is seen.
    assert_eq!(cache.summarized(), 5);
    let procs =
        |path: &str| summary_of(&workspace, Path::new(path)).map(|summary| summary.procs.len());
    assert_eq!(procs("/w/helpers.tcl"), Some(1));
    assert_eq!(procs("/w/sdc/c0.sdc"), Some(0));
}

/// A host whose second read of `path` gives another text: a file that
/// changed during a run.
struct Changing {
    inner: MemoryHost,
    path: PathBuf,
    reads: usize,
}

impl WorkspaceHost for Changing {
    fn read(&mut self, path: &Path) -> Option<String> {
        if path == self.path {
            self.reads += 1;
            if self.reads > 1 {
                return Some("package require nosuch\nsource gone.tcl\n".to_owned());
            }
        }
        self.inner.read(path)
    }
    fn is_file(&mut self, path: &Path) -> bool {
        self.inner.is_file(path)
    }
    fn list_dir(&mut self, path: &Path) -> Option<Vec<PathBuf>> {
        self.inner.list_dir(path)
    }
    fn files_below(&mut self, path: &Path) -> (Vec<PathBuf>, bool) {
        self.inner.files_below(path)
    }
    fn real_path(&mut self, path: &Path) -> Option<PathBuf> {
        self.inner.real_path(path)
    }
    fn registry(&mut self, path: &Path) -> Arc<Registry> {
        self.inner.registry(path)
    }
    fn env(&mut self, path: &Path) -> Arc<BTreeMap<String, String>> {
        self.inner.env(path)
    }
    fn default_auto_path(&mut self) -> Vec<PathBuf> {
        self.inner.default_auto_path()
    }
}

/// Its new summary is used and its edges aren't followed; nothing panics.
#[test]
fn a_deferred_file_that_changes_during_the_build_is_read_again() {
    let files = [
        (
            "/w/c.tcl",
            "source [file join [file dirname [info script]] p.tcl]\n",
        ),
        ("/w/p.tcl", "proc p {x} {}\n"),
    ];
    let mut host = Changing {
        inner: MemoryHost::new(&files),
        path: PathBuf::from("/w/p.tcl"),
        reads: 0,
    };
    // `c.tcl` sources `p.tcl`, so only the first is checked.
    let options = WorkspaceOptions {
        roots: vec![PathBuf::from("/w")],
        package_paths: Vec::new(),
        checked: Some(vec![PathBuf::from("/w/c.tcl")]),
        jobs: None,
        ignored: Vec::new(),
        unlisted: false,
    };
    let paths: Vec<PathBuf> = files.iter().map(|(path, _)| path.into()).collect();
    let workspace = Workspace::build(&mut host, &paths, &options);
    assert_eq!(host.reads, 2);
    for path in &paths {
        let _ = workspace.context(path);
        assert_eq!(workspace.missing_packages(path), []);
        assert_eq!(workspace.missing_sources(path), []);
    }
}

/// More text for the workers than is analyzed at once, one file of it over
/// that bound on its own: every file still gets its own summary.
#[test]
fn files_over_the_limits_on_text_get_their_own_summaries() {
    // In MiB: 17 is more than is analyzed at once.
    let mebibytes: [usize; 16] = [2, 2, 2, 2, 2, 0, 3, 2, 2, 2, 17, 2, 2, 2, 2, 0];
    let files: Vec<(String, String)> = mebibytes
        .iter()
        .enumerate()
        .map(|(i, &size)| {
            let mut text = "# ".to_owned();
            // Just under, so that eight 2 MiB files fit at once.
            text.push_str(&"x".repeat((size << 20).saturating_sub(100)));
            write!(text, "\nproc p{i} {{}} {{}}\n").unwrap();
            let mut path = String::new();
            write!(path, "/w/f{i}.tcl").unwrap();
            (path, text)
        })
        .collect();
    let borrowed: Vec<(&str, &str)> = files
        .iter()
        .map(|(path, text)| (path.as_str(), text.as_str()))
        .collect();
    let paths: Vec<PathBuf> = files.iter().map(|(path, _)| path.into()).collect();
    let options = WorkspaceOptions {
        roots: vec![PathBuf::from("/w")],
        package_paths: Vec::new(),
        checked: None,
        jobs: None,
        ignored: Vec::new(),
        unlisted: false,
    };
    let mut cache = SummaryCache::new();
    let workspace = Workspace::build_cached(
        &mut MemoryHost::new(&borrowed),
        &paths,
        &options,
        &mut cache,
    );
    assert_eq!(cache.summarized(), files.len());
    for (i, path) in paths.iter().enumerate() {
        let procs: Vec<&str> = summary_of(&workspace, path)
            .unwrap()
            .procs
            .iter()
            .map(|p| p.qualified.as_str())
            .collect();
        let mut expected = String::new();
        write!(expected, "::p{i}").unwrap();
        assert_eq!(procs, [expected.as_str()]);
    }
}

/// The workspace of `files`, built for the files `checked`.
fn built_for(host: &mut MemoryHost, files: &[(&str, &str)], checked: &[&str]) -> Workspace {
    let paths: Vec<PathBuf> = files.iter().map(|(path, _)| path.into()).collect();
    let options = WorkspaceOptions {
        roots: vec![PathBuf::from("/w")],
        checked: Some(checked.iter().map(PathBuf::from).collect()),
        ..WorkspaceOptions::default()
    };
    Workspace::build(host, &paths, &options)
}

/// The parse of a checked file is given once, to whoever has the same text
/// and registry; everyone gets the analysis of the text they have.
#[test]
fn a_build_hands_on_the_parses_of_the_checked_files() {
    let files = [
        ("/w/a.tcl", "\u{feff}source b.tcl\r\nsource c.tcl\r\n"),
        ("/w/b.tcl", "proc b {} {}\n"),
        ("/w/c.tcl", "package provide c 1.0\n"),
        ("/w/alone.tcl", "set x 1\n"),
    ];
    let checked = ["/w/a.tcl", "/w/b.tcl", "/w/alone.tcl"];
    let a = Path::new("/w/a.tcl");
    // As it is linted: without the BOM, with one kind of line ending.
    let text = "source b.tcl\nsource c.tcl\n";
    let commands = |file: &Analyzed| file.model.commands.len();
    let mut host = MemoryHost::new(&files);
    let registry = host.registry(a);

    let workspace = built_for(&mut host, &files, &checked);
    // Not that of `c.tcl`, which isn't checked, and `alone.tcl` has none.
    assert_eq!(parses_kept(&workspace), 2);
    assert_eq!(commands(&workspace.analyzed(a, text, &registry)), 2);
    assert_eq!(parses_kept(&workspace), 1);
    assert_eq!(commands(&workspace.analyzed(a, text, &registry)), 2);
    let b = Path::new("/w/b.tcl");
    assert_eq!(
        commands(&workspace.analyzed(b, "puts 1;puts 2\n", &registry)),
        2
    );

    // With another registry, `if` is no command that runs a script.
    let files = [("/w/a.tcl", "source b.tcl\nif 1 {puts 1}\n")];
    let workspace = built_for(&mut MemoryHost::new(&files), &files, &["/w/a.tcl"]);
    assert_eq!(parses_kept(&workspace), 1);
    let file = workspace.analyzed(a, files[0].1, &Registry::empty());
    assert_eq!(commands(&file), 2);

    // A build for no file in particular keeps none.
    let paths = [PathBuf::from("/w/a.tcl")];
    let options = WorkspaceOptions::default();
    let workspace = Workspace::build(&mut MemoryHost::new(&files), &paths, &options);
    assert_eq!(parses_kept(&workspace), 0);
}

/// Each takes 1 MiB, and parses of 3 MiB in all are kept.
#[test]
fn a_build_keeps_no_more_parses_than_there_is_room_for() {
    let text = format!("source x.tcl\n# {}\n", "x".repeat((1 << 20) - 20));
    let names = ["/w/a.tcl", "/w/b.tcl", "/w/c.tcl", "/w/d.tcl", "/w/e.tcl"];
    let mut files: Vec<(&str, &str)> = names.iter().map(|&name| (name, text.as_str())).collect();
    let workspace = built_for(&mut MemoryHost::new(&files), &files, &names);
    assert_eq!(parses_kept(&workspace), 3);
    // One that is too large on its own takes no room from the others.
    let large = text.repeat(4);
    files[0].1 = &large;
    let workspace = built_for(&mut MemoryHost::new(&files), &files, &names[..3]);
    assert_eq!(parses_kept(&workspace), 2);
}

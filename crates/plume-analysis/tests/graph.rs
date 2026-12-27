//! The workspace graph: `source`, `ifneeded` and `package require` edges,
//! roots and closures, missing sources and missing packages.
//!
//! Every row that depends on how Tcl runs a script was checked against
//! tclsh 8.6.14.

mod common;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use common::{RUN, W, token_soup, ws, ws_in};
use plume_analysis::testing::{MemoryHost, summary_of};
use plume_analysis::{SummaryCache, Workspace, WorkspaceHost, WorkspaceOptions};
use plume_signatures::Registry;
use plume_syntax::TextRange;
use proptest::prelude::*;

fn paths(list: &[&str]) -> Vec<PathBuf> {
    list.iter().map(PathBuf::from).collect()
}

/// The 1-based line of `range` in `src`.
fn line(src: &str, range: TextRange) -> usize {
    src[..usize::from(range.start())].matches('\n').count() + 1
}

/// `"{line} {path}"` for each missing source of `file`, whose text is `src`.
fn missing_sources(w: &Workspace, file: &str, src: &str) -> Vec<String> {
    w.missing_sources(Path::new(file))
        .iter()
        .map(|m| format!("{} {}", line(src, m.range), m.path))
        .collect()
}

/// `"{line} {message}"` for each missing package of `file`, whose text is
/// `src`.
fn missing_packages(w: &Workspace, file: &str, src: &str) -> Vec<String> {
    w.missing_packages(Path::new(file))
        .iter()
        .map(|m| format!("{} {}", line(src, m.range), m.message))
        .collect()
}

#[test]
fn standalone() {
    let w = ws(W, &[]);
    for file in ["/w/flow/run.tcl", "/w/orphan.tcl", "/w/foo/pkgIndex.tcl"] {
        assert!(w.is_standalone(Path::new(file)), "{file}");
    }
    for file in [
        "/w/lib/a.tcl",
        "/w/scripts/setup.tcl",
        "/w/foo/foo.tcl",
        "/w/foo/impl.tcl",
    ] {
        assert!(!w.is_standalone(Path::new(file)), "{file}");
    }
}

#[test]
fn roots_and_visible() {
    let w = ws(W, &[]);
    assert_eq!(
        w.roots_of(Path::new("/w/foo/impl.tcl")),
        paths(&["/w/flow/run.tcl", "/w/foo/pkgIndex.tcl"])
    );
    assert_eq!(
        w.roots_of(Path::new("/w/lib/a.tcl")),
        paths(&["/w/flow/run.tcl"])
    );
    assert_eq!(
        w.visible(Path::new("/w/lib/a.tcl")),
        paths(&[
            "/w/flow/run.tcl",
            "/w/foo/foo.tcl",
            "/w/foo/impl.tcl",
            "/w/lib/a.tcl",
            "/w/scripts/setup.tcl"
        ])
    );
    // A root is its own root, and paths are normalized.
    assert_eq!(
        w.roots_of(Path::new("/w/flow/../flow/run.tcl")),
        paths(&["/w/flow/run.tcl"])
    );
    assert!(summary_of(&w, Path::new("/w/./lib/a.tcl")).is_some());
}

#[test]
fn unknown_paths_are_standalone() {
    let w = ws(W, &[]);
    let path = Path::new("/elsewhere/x.tcl");
    assert!(w.is_standalone(path));
    assert_eq!(w.roots_of(path), paths(&["/elsewhere/x.tcl"]));
    assert_eq!(w.visible(path), paths(&["/elsewhere/x.tcl"]));
    assert!(!w.sourced_in_proc(path));
    assert_eq!(w.missing_sources(path), []);
    assert_eq!(w.missing_packages(path), []);
    assert!(summary_of(&w, path).is_none());
}

#[test]
fn missing_sources_of_w() {
    let w = ws(W, &[]);
    assert_eq!(
        missing_sources(&w, "/w/flow/run.tcl", RUN),
        ["5 /w/flow/gone.tcl"]
    );
    // `info script` in a proc names the file being sourced at call time.
    assert_eq!(w.missing_sources(Path::new("/w/orphan.tcl")), []);
}

#[test]
fn missing_packages_of_w() {
    let w = ws(W, &[]);
    assert_eq!(
        missing_packages(&w, "/w/flow/run.tcl", RUN),
        [
            "6 package \"nosuch\" can't be found in the workspace or on the package path",
            "7 package \"foo\" has no version that satisfies 2.0 (found 1.0)"
        ]
    );
    let src = "package require -exact foo 1.2\npackage require foo 2.0 3.0\n";
    let mut files = W.to_vec();
    files.push(("/w/m.tcl", src));
    assert_eq!(
        missing_packages(&ws(&files, &[]), "/w/m.tcl", src),
        [
            "1 package \"foo\" has no version 1.2 (found 1.0)",
            "2 package \"foo\" has no version that satisfies 2.0 3.0 (found 1.0)"
        ]
    );
}

#[test]
fn quiet_requires() {
    // Probes, computed names, bundled and known packages are never missing.
    let src = "catch {package require nosuch}
try {package require tbcload} on error {} {}
package require $p
package require http 2.9
package require Tcl 8.6
package require Thread
";
    let w = ws(&[("/w/m.tcl", src)], &[]);
    assert_eq!(w.missing_packages(Path::new("/w/m.tcl")), []);
}

#[test]
fn dynamic_auto_path_quiets_visible_files() {
    // `run.tcl` computes an `auto_path` entry, so neither it nor the file it
    // sources reports a missing package; an unrelated file still does.
    let files = [
        (
            "/w/run.tcl",
            "lappend auto_path $d\nsource [file join [file dirname [info script]] lib.tcl]\n",
        ),
        ("/w/lib.tcl", "package require gone\n"),
        ("/w/other.tcl", "package require gone\n"),
    ];
    let w = ws(&files, &[]);
    assert_eq!(w.missing_packages(Path::new("/w/lib.tcl")), []);
    assert_eq!(
        missing_packages(&w, "/w/other.tcl", files[2].1),
        ["1 package \"gone\" can't be found in the workspace or on the package path"]
    );
}

#[test]
fn relative_source_missing_is_quiet() {
    let w = ws(&[("/w/flow/run.tcl", "source scripts/none.tcl\n")], &[]);
    assert_eq!(w.missing_sources(Path::new("/w/flow/run.tcl")), []);
    assert_eq!(
        w.visible(Path::new("/w/flow/run.tcl")),
        paths(&["/w/flow/run.tcl"])
    );
}

#[test]
fn relative_source_beside_the_file_first() {
    // `dir(file)/p` wins over `root/p`.
    let files = [
        ("/w/flow/run.tcl", "source setup.tcl\n"),
        ("/w/flow/setup.tcl", ""),
        ("/w/setup.tcl", ""),
    ];
    let w = ws(&files, &[]);
    assert!(!w.is_standalone(Path::new("/w/flow/setup.tcl")));
    assert!(w.is_standalone(Path::new("/w/setup.tcl")));
}

#[test]
fn optional_sources_are_not_missing() {
    // Probes and conditional sources: tclsh swallows the
    // error of a missing file in `catch`, and `if {[file exists …]}` never
    // reads it. A literal absolute path at the top level is still missing.
    let src = "catch {source /abs/a.tcl}
if {[file exists /abs/b.tcl]} {source /abs/b.tcl}
proc p {} {source /abs/c.tcl}
after idle {source /abs/d.tcl}
source /abs/none.tcl
";
    let w = ws(&[("/w/m.tcl", src)], &[]);
    assert_eq!(missing_sources(&w, "/w/m.tcl", src), ["5 /abs/none.tcl"]);
}

/// Fix round 1: a file sourced at top level by one sourced in a proc body
/// runs in that proc's frame too.
#[test]
fn sourced_in_proc_is_transitive() {
    let main = "proc load {} {source /w/a.tcl}\nsource /w/c.tcl\n";
    let files = [
        ("/w/main.tcl", main),
        ("/w/a.tcl", "source /w/b.tcl\n"),
        ("/w/b.tcl", "puts b\n"),
        ("/w/c.tcl", "source /w/d.tcl\n"),
        ("/w/d.tcl", "source /w/b.tcl\n"),
    ];
    let w = ws(&files, &[]);
    assert!(w.sourced_in_proc(Path::new("/w/a.tcl")));
    assert!(w.sourced_in_proc(Path::new("/w/b.tcl")));
    assert!(!w.sourced_in_proc(Path::new("/w/c.tcl")));
    assert!(!w.sourced_in_proc(Path::new("/w/d.tcl")));
    // A cycle ends.
    let files = [
        ("/w/a.tcl", "source /w/b.tcl\n"),
        ("/w/b.tcl", "source /w/a.tcl\n"),
    ];
    let w = ws(&files, &[]);
    assert!(!w.sourced_in_proc(Path::new("/w/a.tcl")));
}

#[test]
fn optional_sources_that_exist_make_edges() {
    let src = "catch {source /w/a.tcl}
proc p {} {source [file join [file dirname [info script]] b.tcl]}
";
    let files = [("/w/m.tcl", src), ("/w/a.tcl", ""), ("/w/b.tcl", "")];
    let w = ws(&files, &[]);
    assert_eq!(
        w.visible(Path::new("/w/m.tcl")),
        paths(&["/w/a.tcl", "/w/b.tcl", "/w/m.tcl"])
    );
    assert!(!w.sourced_in_proc(Path::new("/w/a.tcl")));
    assert!(w.sourced_in_proc(Path::new("/w/b.tcl")));
}

#[test]
fn missing_ifneeded_sources() {
    // Reported at the script word, once even when the braced
    // script's own `source` is parsed as a callback.
    let src = "package ifneeded foo 1.0 [list source [file join $dir gone.tcl]]\n";
    let w = ws(&[("/w/foo/pkgIndex.tcl", src)], &[]);
    let missing = w.missing_sources(Path::new("/w/foo/pkgIndex.tcl"));
    assert_eq!(missing.len(), 1);
    assert_eq!(missing[0].path, "/w/foo/gone.tcl");
    assert_eq!(u32::from(missing[0].range.start()), 25);

    let src = "package ifneeded n 1.0 {source /abs/missing.tcl}\n";
    let w = ws(&[("/w/p/pkgIndex.tcl", src)], &[]);
    let missing = w.missing_sources(Path::new("/w/p/pkgIndex.tcl"));
    assert_eq!(missing.len(), 1);
    assert_eq!(missing[0].path, "/abs/missing.tcl");
    assert_eq!(u32::from(missing[0].range.start()), 23);
    assert_eq!(u32::from(missing[0].range.end()), 48);

    // A relative ifneeded source is read against the working directory at
    // require time: no edge and never missing.
    let src = "package ifneeded n 1.0 {source n.tcl}\n";
    let w = ws(&[("/w/p/pkgIndex.tcl", src), ("/w/p/n.tcl", "")], &[]);
    assert_eq!(w.missing_sources(Path::new("/w/p/pkgIndex.tcl")), []);
    assert!(w.is_standalone(Path::new("/w/p/n.tcl")));
}

/// A braced `ifneeded` script is also parsed as a callback, whose own
/// `source` makes no second edge. tclsh 8.6.17 runs the script
/// at the global level, whatever proc or namespace declares it, which a
/// `source` edge from there would deny.
#[test]
fn braced_ifneeded_source_makes_one_edge() {
    let ifneeded = "package ifneeded n 1.0 {source /w/p/n.tcl}";
    for index in [
        format!("{ifneeded}\n"),
        format!("proc declare {{}} {{{ifneeded}}}\ndeclare\n"),
        format!("namespace eval ns {{{ifneeded}}}\n"),
    ] {
        let files = [("/w/p/pkgIndex.tcl", index.as_str()), ("/w/p/n.tcl", "")];
        let w = ws(&files, &[]);
        let n = Path::new("/w/p/n.tcl");
        assert!(!w.is_standalone(n), "{index}");
        assert_eq!(w.roots_of(n), paths(&["/w/p/pkgIndex.tcl"]), "{index}");
        assert!(!w.sourced_in_proc(n), "{index}");
        // `None` for a file whose top level may run in a frame of another.
        assert_eq!(w.context(n).global_defined("::x"), Some(false), "{index}");
    }
    // Control: a `source` beside the `ifneeded` is an edge of its own.
    let index = format!("proc declare {{}} {{{ifneeded}; source /w/p/n.tcl}}\n");
    let files = [("/w/p/pkgIndex.tcl", index.as_str()), ("/w/p/n.tcl", "")];
    assert!(ws(&files, &[]).sourced_in_proc(Path::new("/w/p/n.tcl")));
}

/// A missing file of an `ifneeded` that is tried or may not
/// run (a platform's package, say) isn't reported; one that exists still
/// gets its edge.
#[test]
fn optional_ifneeded_sources_are_not_missing() {
    let src = "if {$tcl_platform(platform) eq \"windows\"} {package ifneeded a 1.0 [list source [file join $dir win.tcl]]}
catch {package ifneeded b 1.0 [list source [file join $dir b.tcl]]}
if {1} {package ifneeded c 1.0 [list source [file join $dir c.tcl]]}
package ifneeded d 1.0 [list source [file join $dir gone.tcl]]
";
    let files = [("/w/p/pkgIndex.tcl", src), ("/w/p/c.tcl", "")];
    let w = ws(&files, &[]);
    assert_eq!(
        missing_sources(&w, "/w/p/pkgIndex.tcl", src),
        ["4 /w/p/gone.tcl"]
    );
    assert!(!w.is_standalone(Path::new("/w/p/c.tcl")));
}

#[test]
fn require_reaches_every_file_of_every_found_entry() {
    let index = "package ifneeded foo 1.0 [list source [file join $dir a.tcl]]\n\
                 package ifneeded foo 1.1 \"source [file join $dir b.tcl]; source [file join $dir c.tcl]\"\n";
    let files = [
        ("/w/m.tcl", "package require foo 1.0\n"),
        ("/w/foo/pkgIndex.tcl", index),
        ("/w/foo/a.tcl", ""),
        ("/w/foo/b.tcl", ""),
        ("/w/foo/c.tcl", ""),
    ];
    let w = ws(&files, &[]);
    assert_eq!(
        w.visible(Path::new("/w/m.tcl")),
        paths(&["/w/foo/a.tcl", "/w/foo/b.tcl", "/w/foo/c.tcl", "/w/m.tcl"])
    );
    assert_eq!(w.missing_packages(Path::new("/w/m.tcl")), []);
}

#[test]
fn workspace_modules() {
    let files = [
        ("/w/m.tcl", "package require util::str 1.0\n"),
        ("/w/lib/util/str-1.2.tm", "proc s {} {}\n"),
    ];
    let w = ws(&files, &[]);
    assert_eq!(w.missing_packages(Path::new("/w/m.tcl")), []);
    assert!(!w.is_standalone(Path::new("/w/lib/util/str-1.2.tm")));
}

#[test]
fn external_lazy() {
    let files = [
        ("/w/m.tcl", "package require bar\npackage require deep\n"),
        (
            "/ext/bar/pkgIndex.tcl",
            "package ifneeded bar 1.0 [list source [file join $dir bar.tcl]]\n",
        ),
        ("/ext/bar/bar.tcl", "proc bar {} {}\n"),
        (
            "/ext/deep/x/pkgIndex.tcl",
            "package ifneeded deep 1.0 [list source [file join $dir deep.tcl]]\n",
        ),
        ("/ext/deep/x/deep.tcl", ""),
        ("/ext/util/str-1.2.tm", ""),
    ];
    let w = ws(&files, &["/ext"]);
    assert_eq!(
        w.visible(Path::new("/w/m.tcl")),
        paths(&["/ext/bar/bar.tcl", "/w/m.tcl"])
    );
    assert!(summary_of(&w, Path::new("/ext/bar/bar.tcl")).is_some());
    assert_eq!(
        missing_packages(&w, "/w/m.tcl", files[0].1),
        ["2 package \"deep\" can't be found in the workspace or on the package path"]
    );

    // A module under a package path, at the depth its name needs.
    let mut more = files.to_vec();
    more[0] = ("/w/m.tcl", "package require util::str\n");
    let w = ws(&more, &["/ext"]);
    assert_eq!(
        w.visible(Path::new("/w/m.tcl")),
        paths(&["/ext/util/str-1.2.tm", "/w/m.tcl"])
    );

    // External roots are read only when the workspace can't answer.
    let mut files = W.to_vec();
    files[0] = ("/w/flow/run.tcl", "package require foo\n");
    files.push(("/ext/bar/pkgIndex.tcl", "package ifneeded bar 1.0 {}\n"));
    let mut host = MemoryHost::new(&files);
    ws_in(&mut host, &files, &["/ext"]);
    assert!(host.reads().iter().all(|p| !p.starts_with("/ext")));
}

const CMDLINE: &[(&str, &str)] = &[
    (
        "/usr/share/tcltk/cmdline/pkgIndex.tcl",
        "package ifneeded cmdline 1.5 [list source [file join $dir cmdline.tcl]]\n",
    ),
    ("/usr/share/tcltk/cmdline/cmdline.tcl", ""),
    (
        "/ext/bar/pkgIndex.tcl",
        "package ifneeded bar 1.0 [list source [file join $dir bar.tcl]]\n",
    ),
    ("/ext/bar/bar.tcl", ""),
];

/// The workspace of `m` as `/w/m.tcl` beside [`CMDLINE`], with
/// `/usr/share/tcltk` as the interpreter's `auto_path` and `/ext` as a
/// package path: the workspace and how often it asked for the `auto_path`.
fn with_interpreter(m: &'static str) -> (Workspace, usize) {
    let mut files = CMDLINE.to_vec();
    files.push(("/w/m.tcl", m));
    let mut host = MemoryHost::new(&files).with_auto_path(&["/usr/share/tcltk"]);
    let w = ws_in(&mut host, &files, &["/ext"]);
    (w, host.auto_path_calls())
}

#[test]
fn interpreter_auto_path() {
    let (w, calls) = with_interpreter("package require cmdline\n");
    assert_eq!(w.missing_packages(Path::new("/w/m.tcl")), []);
    assert_eq!(
        w.visible(Path::new("/w/m.tcl")),
        paths(&["/usr/share/tcltk/cmdline/cmdline.tcl", "/w/m.tcl"])
    );
    assert_eq!(calls, 1);

    let (w, calls) = with_interpreter("package require bar\npackage require http\n");
    assert_eq!(w.missing_packages(Path::new("/w/m.tcl")), []);
    assert_eq!(calls, 0);

    let (w, calls) = with_interpreter("package require gone\npackage require lost\n");
    assert_eq!(w.missing_packages(Path::new("/w/m.tcl")).len(), 2);
    assert_eq!(calls, 1);
}

#[test]
fn auto_path_root() {
    let files = [
        (
            "/w/m.tcl",
            "lappend auto_path /opt/lib\npackage require baz\n",
        ),
        (
            "/opt/lib/baz/pkgIndex.tcl",
            "package ifneeded baz 1.0 [list source [file join $dir baz.tcl]]\n",
        ),
        ("/opt/lib/baz/baz.tcl", ""),
    ];
    let w = ws(&files, &[]);
    assert_eq!(w.missing_packages(Path::new("/w/m.tcl")), []);
    assert_eq!(
        w.visible(Path::new("/w/m.tcl")),
        paths(&["/opt/lib/baz/baz.tcl", "/w/m.tcl"])
    );

    let w = ws(
        &[("/w/m.tcl", "lappend auto_path $d\npackage require gone\n")],
        &[],
    );
    assert_eq!(w.missing_packages(Path::new("/w/m.tcl")), []);
}

/// tclsh 8.6.17: a `package require foo 2.0` that the workspace's 1.0
/// doesn't satisfy loads the 2.0 of a later `auto_path` directory.
#[test]
fn external_root_rescues_a_version() {
    let index = "package ifneeded foo 1.0 [list source [file join $dir foo.tcl]]\n";
    let external = "package ifneeded foo 2.0 [list source [file join $dir foo.tcl]]\n";
    let m = "package require foo 2.0\n";
    let files = [
        ("/w/m.tcl", m),
        ("/w/foo/pkgIndex.tcl", index),
        ("/w/foo/foo.tcl", ""),
        ("/ext/foo/pkgIndex.tcl", external),
        ("/ext/foo/foo.tcl", ""),
    ];
    let w = ws(&files, &["/ext"]);
    assert_eq!(missing_packages(&w, "/w/m.tcl", m), [] as [&str; 0]);
    assert_eq!(
        w.visible(Path::new("/w/m.tcl")),
        paths(&["/ext/foo/foo.tcl", "/w/m.tcl"])
    );
    // Without the root the workspace's version is the only one.
    assert_eq!(
        missing_packages(&ws(&files, &[]), "/w/m.tcl", m),
        ["1 package \"foo\" has no version that satisfies 2.0 (found 1.0)"]
    );
}

/// The interpreter's `auto_path` often names a directory `package-paths`
/// names too: it is one root, listed once.
#[test]
fn auto_path_entry_equal_to_a_package_path_is_scanned_once() {
    let mut files = CMDLINE.to_vec();
    files.push(("/w/m.tcl", "package require gone\n"));
    let listings = |auto_path: &[&str]| {
        let mut host = MemoryHost::new(&files).with_auto_path(auto_path);
        let w = ws_in(&mut host, &files, &["/ext"]);
        assert_eq!(w.missing_packages(Path::new("/w/m.tcl")).len(), 1);
        assert_eq!(host.auto_path_calls(), 1);
        (host.listings(), host.reads())
    };
    let alone = listings(&[]);
    assert!(alone.1.contains(&PathBuf::from("/ext/bar/pkgIndex.tcl")));
    assert_eq!(listings(&["/ext", "/usr/../ext/."]), alone);
    assert_ne!(listings(&["/usr/share/tcltk"]), alone);
}

/// Debian's tcllib layout: the top `pkgIndex.tcl` declares no package; it
/// adds its own directory to `auto_path` (then reassigns `dir` for Tcl
/// before 8.4), and the packages are one level deeper.
const TCLLIB: &[(&str, &str)] = &[
    (
        "/usr/share/tcltk/tcllib1.21/pkgIndex.tcl",
        "if {![package vsatisfies [package provide Tcl] 8]} {return}\nif {[lsearch -exact $::auto_path $dir] == -1} {\n    lappend ::auto_path $dir\n}\nif {[package vsatisfies [package provide Tcl] 8.4]} {return}\nset maindir $dir\nset dir [file join $maindir struct] ;\t source [file join $dir pkgIndex.tcl]\nset dir [file join $maindir cmdline] ;\t source [file join $dir pkgIndex.tcl]\nunset maindir\n",
    ),
    (
        "/usr/share/tcltk/tcllib1.21/struct/pkgIndex.tcl",
        "if {![package vsatisfies [package provide Tcl] 8.2]} {return}\npackage ifneeded struct::set 2.2.3 [list source [file join $dir sets.tcl]]\n",
    ),
    ("/usr/share/tcltk/tcllib1.21/struct/sets.tcl", ""),
];

/// The workspace of `m` as `/w/m.tcl` beside `files`, with
/// `/usr/share/tcltk` as the interpreter's `auto_path` and `/ext` as a
/// package path.
fn with_tcllib(files: &[(&str, &str)], m: &'static str) -> Workspace {
    let mut files = files.to_vec();
    files.push(("/w/m.tcl", m));
    let mut host = MemoryHost::new(&files).with_auto_path(&["/usr/share/tcltk"]);
    ws_in(&mut host, &files, &["/ext"])
}

#[test]
fn pkgindex_auto_path_is_followed() {
    // Tclsh 8.6.14 loads `struct::set` two levels down.
    let w = with_tcllib(TCLLIB, "package require struct::set\n");
    assert_eq!(w.missing_packages(Path::new("/w/m.tcl")), []);
    assert_eq!(
        w.visible(Path::new("/w/m.tcl")),
        paths(&["/usr/share/tcltk/tcllib1.21/struct/sets.tcl", "/w/m.tcl"])
    );
    // A package that isn't there is still missing.
    let m = "package require struct::nosuch\n";
    assert_eq!(
        missing_packages(&with_tcllib(TCLLIB, m), "/w/m.tcl", m),
        ["1 package \"struct::nosuch\" can't be found in the workspace or on the package path"]
    );

    // A cycle: each index adds the other's root. Both are read once, and the
    // lookups end.
    let cycle = [
        ("/ext/a/pkgIndex.tcl", "lappend auto_path /opt/b\n"),
        (
            "/opt/b/c/pkgIndex.tcl",
            "lappend auto_path /ext /opt/b $dir\npackage ifneeded deep 1.0 [list source [file join $dir deep.tcl]]\n",
        ),
        ("/opt/b/c/deep.tcl", ""),
    ];
    let m = "package require deep\npackage require gone\n";
    assert_eq!(
        missing_packages(&with_tcllib(&cycle, m), "/w/m.tcl", m),
        ["2 package \"gone\" can't be found in the workspace or on the package path"]
    );

    // A directory that doesn't exist adds nothing and doesn't abstain.
    let nowhere = [("/ext/a/pkgIndex.tcl", "lappend auto_path /nowhere\n")];
    let m = "package require gone\n";
    assert_eq!(
        missing_packages(&with_tcllib(&nowhere, m), "/w/m.tcl", m).len(),
        1
    );

    // A computed entry may add any directory: unanswered lookups abstain.
    let computed = [(
        "/ext/a/pkgIndex.tcl",
        "lappend auto_path [file join $::env(HOME) lib]\n",
    )];
    assert_eq!(
        with_tcllib(&computed, m).missing_packages(Path::new("/w/m.tcl")),
        []
    );

    // Past the cap of followed roots, the rest may hold any package.
    let dirs: Vec<String> = (0..70).map(|i| format!("/d{i}")).collect();
    let index = format!("lappend auto_path {}\n", dirs.join(" "));
    let subs: Vec<String> = dirs.iter().map(|d| format!("{d}/x/pkgIndex.tcl")).collect();
    let mut many = vec![("/ext/a/pkgIndex.tcl", index.as_str())];
    many.extend(subs.iter().map(|p| (p.as_str(), "")));
    assert_eq!(
        with_tcllib(&many, m).missing_packages(Path::new("/w/m.tcl")),
        []
    );
    many.truncate(60);
    let index = format!("lappend auto_path {}\n", dirs[..59].join(" "));
    many[0].1 = index.as_str();
    assert_eq!(
        missing_packages(&with_tcllib(&many, m), "/w/m.tcl", m).len(),
        1
    );
}

/// The workspace of `files` with package path `/ext` and these `unreadable`
/// directories.
fn ws_unreadable(files: &[(&str, &str)], unreadable: &[&str]) -> Workspace {
    let mut host = MemoryHost::new(files).with_unreadable(unreadable);
    ws_in(&mut host, files, &["/ext"])
}

/// A package root, package directory or `pkgIndex.tcl` plume
/// can't read may hold any package, so a lookup it can't answer otherwise
/// abstains, as for an opaque package: no `package-not-found`, no files,
/// and the require's stop stays unresolved.
#[test]
fn unreadable_package_roots_abstain() {
    let bar = (
        "/w/bar/pkgIndex.tcl",
        "package ifneeded bar 1.0 [list source [file join $dir bar.tcl]]\n",
    );
    let m = "package require nosuch\npackage require bar 2.0\n";
    let files = [("/w/m.tcl", m), bar, ("/w/bar/bar.tcl", "")];
    let missing = [
        "1 package \"nosuch\" can't be found in the workspace or on the package path",
        "2 package \"bar\" has no version that satisfies 2.0 (found 1.0)",
    ];
    // Control: a package path that doesn't exist is only empty.
    assert_eq!(
        missing_packages(&ws_unreadable(&files, &[]), "/w/m.tcl", m),
        missing
    );
    // The package path itself can't be listed.
    let w = ws_unreadable(&files, &["/ext"]);
    assert_eq!(w.missing_packages(Path::new("/w/m.tcl")), []);
    assert_eq!(w.visible(Path::new("/w/m.tcl")), paths(&["/w/m.tcl"]));
    assert_eq!(w.context(Path::new("/w/m.tcl")).resolved_stops, []);
    // A package directory in it can't be searched: its `pkgIndex.tcl` may
    // be there, but can't be read.
    let mut more = files.to_vec();
    more.push(("/ext/other/pkgIndex.tcl", ""));
    let w = ws_unreadable(&more, &["/ext/locked"]);
    assert_eq!(w.missing_packages(Path::new("/w/m.tcl")), []);

    // A package found elsewhere is found as usual.
    let found = [
        ("/w/m.tcl", "package require bar\n"),
        bar,
        ("/w/bar/bar.tcl", ""),
    ];
    let w = ws_unreadable(&found, &["/ext"]);
    assert_eq!(
        w.visible(Path::new("/w/m.tcl")),
        paths(&["/w/bar/bar.tcl", "/w/m.tcl"])
    );
    assert_ne!(w.context(Path::new("/w/m.tcl")).resolved_stops, []);

    // A module directory that can't be listed quiets the names it may hold,
    // and only those.
    let m = "package require a::b::c\npackage require gone\n";
    let files = [("/w/m.tcl", m), ("/ext/a/x.tcl", "")];
    assert_eq!(
        missing_packages(&ws_unreadable(&files, &["/ext/a/b"]), "/w/m.tcl", m),
        ["2 package \"gone\" can't be found in the workspace or on the package path"]
    );
    assert_eq!(
        missing_packages(&ws_unreadable(&files, &[]), "/w/m.tcl", m).len(),
        2
    );
}

/// A file below a directory plume can't search exists but
/// can't be read, so sourcing it is no `source-not-found`.
#[test]
fn sources_below_unreadable_directories_exist() {
    let m = "source /tools/x/setup.tcl\nsource /tools/y/setup.tcl\n";
    let files = [("/w/m.tcl", m)];
    let w = ws_unreadable(&files, &["/tools/x"]);
    assert_eq!(missing_sources(&w, "/w/m.tcl", m), ["2 /tools/y/setup.tcl"]);
}

#[test]
fn cycles() {
    let files = [
        (
            "/w/a.tcl",
            "source [file join [file dirname [info script]] b.tcl]\n",
        ),
        (
            "/w/b.tcl",
            "source [file join [file dirname [info script]] a.tcl]\nsource [info script]\n",
        ),
    ];
    let w = ws(&files, &[]);
    let (a, b) = (Path::new("/w/a.tcl"), Path::new("/w/b.tcl"));
    assert!(!w.is_standalone(a));
    assert!(!w.is_standalone(b));
    assert_eq!(w.roots_of(a), paths(&["/w/a.tcl"]));
    assert_eq!(w.roots_of(b), paths(&["/w/b.tcl"]));
    assert_eq!(w.visible(a), paths(&["/w/a.tcl", "/w/b.tcl"]));
}

#[test]
fn self_sourcing_entry_file_is_a_root() {
    // A proc that re-sources its own file makes a self-edge,
    // which doesn't stop the file from being the root of what it sources.
    let main = "proc reload {} {source [info script]}
lappend auto_path $::env(X)
source [file join [file dirname [info script]] lib.tcl]
";
    let files = [
        ("/w/main.tcl", main),
        ("/w/lib.tcl", "package require mypkg\n"),
    ];
    let w = ws(&files, &[]);
    let (main, lib) = (Path::new("/w/main.tcl"), Path::new("/w/lib.tcl"));
    assert!(w.is_standalone(main));
    assert!(w.sourced_in_proc(main));
    assert_eq!(w.roots_of(lib), paths(&["/w/main.tcl"]));
    assert_eq!(w.roots_of(main), paths(&["/w/main.tcl"]));
    assert_eq!(w.visible(lib), paths(&["/w/lib.tcl", "/w/main.tcl"]));
    assert_eq!(w.missing_packages(lib), []);
}

#[test]
fn upstream_cycle_is_visible() {
    // `x` and `y` source each other and `y` sources `z`: no file is a root,
    // but `z` still sees the cycle above it.
    let here = |name: &str| format!("source [file join [file dirname [info script]] {name}]\n");
    let y = here("x.tcl") + &here("z.tcl");
    let x = here("y.tcl");
    let files = [
        ("/w/x.tcl", x.as_str()),
        ("/w/y.tcl", y.as_str()),
        ("/w/z.tcl", ""),
    ];
    let w = ws(&files, &[]);
    let z = Path::new("/w/z.tcl");
    assert_eq!(w.roots_of(z), paths(&["/w/z.tcl"]));
    assert_eq!(w.visible(z), paths(&["/w/x.tcl", "/w/y.tcl", "/w/z.tcl"]));
}

/// `"{line}:{col}"` (1-based, columns in chars) of the start of `range`.
fn position(src: &str, range: TextRange) -> String {
    let before = &src[..usize::from(range.start())];
    let line_start = before.rfind('\n').map_or(0, |at| at + 1);
    let col = before[line_start..].chars().count() + 1;
    format!("{}:{col}", line(src, range))
}

#[test]
fn missing_ranges_are_words() {
    // A missing source at its path word, after any options; a missing
    // package at its name word, after `-exact`; an ifneeded at its script
    // word.
    let src = "source [file join [file dirname [info script]] missing.tcl]
source /abs/none.tcl
source -encoding utf-8 /abs/enc.tcl
package require nosuch
package require -exact foo 1.2
package ifneeded bar 1.0 [list source [file join [file dirname [info script]] gone.tcl]]
";
    let mut files = W.to_vec();
    files.push(("/w/flow/main.tcl", src));
    let w = ws(&files, &[]);
    let path = Path::new("/w/flow/main.tcl");
    let sources: Vec<String> = w
        .missing_sources(path)
        .iter()
        .map(|m| format!("{} {}", position(src, m.range), m.path))
        .collect();
    assert_eq!(
        sources,
        [
            "1:8 /w/flow/missing.tcl",
            "2:8 /abs/none.tcl",
            "3:24 /abs/enc.tcl",
            "6:26 /w/flow/gone.tcl"
        ]
    );
    let packages: Vec<String> = w
        .missing_packages(path)
        .iter()
        .map(|m| position(src, m.range))
        .collect();
    assert_eq!(packages, ["4:17", "5:24"]);
}

#[test]
fn unreadable_and_external_cycles() {
    // An external file that sources itself and a workspace file, and a
    // workspace file listed but unreadable: `build` returns.
    let files = [
        ("/w/m.tcl", "source /ext/x.tcl\n"),
        ("/ext/x.tcl", "source /ext/x.tcl\nsource /w/m.tcl\n"),
    ];
    let mut host = MemoryHost::new(&files);
    let mut list = vec![PathBuf::from("/w/m.tcl"), PathBuf::from("/w/gone.tcl")];
    list.push(PathBuf::from("/w/./m.tcl"));
    let options = WorkspaceOptions {
        roots: vec![PathBuf::from("/w")],
        package_paths: Vec::new(),
        checked: None,
        jobs: None,
        ignored: Vec::new(),
        unlisted: false,
    };
    let w = Workspace::build(&mut host, &list, &options);
    assert!(!w.is_standalone(Path::new("/w/m.tcl")));
    assert_eq!(
        w.visible(Path::new("/w/m.tcl")),
        paths(&["/ext/x.tcl", "/w/m.tcl"])
    );
    assert!(summary_of(&w, Path::new("/w/gone.tcl")).is_some());
}

#[test]
fn a_shared_registry_is_the_one_given() {
    let registry = Arc::new(Registry::bundled());
    let mut host = MemoryHost::sharing(&[("/w/a.tcl", "")], Arc::clone(&registry));
    assert!(Arc::ptr_eq(
        &host.registry(Path::new("/w/a.tcl")),
        &registry
    ));
    assert_eq!(host.read(Path::new("/w/a.tcl")).as_deref(), Some(""));
}

proptest! {
    /// Any text in a workspace whose files source each other and
    /// themselves, and require each other as packages, builds and answers
    /// every query without panicking.
    #[test]
    fn never_panics(a in token_soup(), b in token_soup()) {
        let a = format!("source [info script]\nsource b.tcl\npackage require b\n{a}");
        let b = format!("source /w/a.tcl\npackage ifneeded b 1.0 [list source [file join $dir b.tcl]]\n{b}");
        let files = [("/w/a.tcl", a.as_str()), ("/w/b.tcl", b.as_str())];
        let w = ws(&files, &["/w", "/ext"]);
        for file in ["/w/a.tcl", "/w/b.tcl"] {
            let path = Path::new(file);
            // Asked only to see that each query returns.
            std::hint::black_box((
                w.is_standalone(path),
                w.roots_of(path),
                w.visible(path),
                w.sourced_in_proc(path),
                w.missing_sources(path),
                w.missing_packages(path),
            ));
        }
    }
}

/// The `pkgIndex.tcl` that declares version `version` of `name`, whose file
/// is `file` beside it.
fn ifneeded(name: &str, version: &str, file: &str) -> String {
    format!("package ifneeded {name} {version} [list source [file join $dir {file}]]\n")
}

/// The workspace at `/w` whose walk left out `ignored`, with package path
/// `/ext`: of `files`, those below `/w` and below none of `ignored` are its
/// files.
fn build_ignoring(
    host: &mut MemoryHost,
    files: &[(&str, &str)],
    ignored: &[&str],
    unlisted: bool,
) -> Workspace {
    let workspace_files: Vec<PathBuf> = files
        .iter()
        .map(|(path, _)| PathBuf::from(path))
        .filter(|path| path.starts_with("/w") && !ignored.iter().any(|dir| path.starts_with(dir)))
        .collect();
    let options = WorkspaceOptions {
        roots: vec![PathBuf::from("/w")],
        package_paths: vec![PathBuf::from("/ext")],
        ignored: ignored.iter().map(PathBuf::from).collect(),
        unlisted,
        ..WorkspaceOptions::default()
    };
    Workspace::build(host, &workspace_files, &options)
}

/// A require finds the same whatever was looked up before it: the workspace
/// answers before the package roots are read, also once another require has
/// read them.
#[test]
fn a_lookup_does_not_depend_on_the_lookups_before_it() {
    let workspace_bar = ifneeded("bar", "1.0", "bar.tcl");
    let ext_bar = ifneeded("bar", "2.0", "bar.tcl");
    let other = ifneeded("other", "1.0", "other.tcl");
    for main in [
        "package require bar\npackage require other\n",
        "package require other\npackage require bar\n",
    ] {
        let files = [
            ("/w/m.tcl", main),
            ("/w/bar/pkgIndex.tcl", workspace_bar.as_str()),
            ("/w/bar/bar.tcl", ""),
            ("/ext/bar/pkgIndex.tcl", ext_bar.as_str()),
            ("/ext/bar/bar.tcl", ""),
            ("/ext/other/pkgIndex.tcl", other.as_str()),
            ("/ext/other/other.tcl", ""),
        ];
        let w = ws(&files, &["/ext"]);
        assert_eq!(
            w.visible(Path::new("/w/m.tcl")),
            paths(&["/ext/other/other.tcl", "/w/bar/bar.tcl", "/w/m.tcl"]),
            "{main}"
        );
    }
    // The versions reported are those of every place read.
    let main = "package require bar 3.0\n";
    let files = [
        ("/w/m.tcl", main),
        ("/w/bar/pkgIndex.tcl", workspace_bar.as_str()),
        ("/ext/bar/pkgIndex.tcl", ext_bar.as_str()),
    ];
    assert_eq!(
        missing_packages(&ws(&files, &["/ext"]), "/w/m.tcl", main),
        ["1 package \"bar\" has no version that satisfies 3.0 (found 1.0, 2.0)"]
    );
}

#[test]
fn ignored_files_still_provide_their_packages() {
    let run_bar = ifneeded("bar", "1.0", "bar.tcl");
    let ext_bar = ifneeded("bar", "2.0", "bar.tcl");
    let main = "package require bar\npackage require mod\npackage require vendor\n";
    let files = [
        ("/w/m.tcl", main),
        ("/w/runs/x/bar/pkgIndex.tcl", run_bar.as_str()),
        ("/w/runs/x/bar/bar.tcl", ""),
        ("/w/runs/mod-1.0.tm", ""),
        // An ignored setup file's `auto_path` addition still counts.
        ("/w/setup.local.tcl", "lappend auto_path /vendor\n"),
        (
            "/w/runs/.hidden/pkgIndex.tcl",
            "package ifneeded nosuch 1 x\n",
        ),
        ("/ext/bar/pkgIndex.tcl", ext_bar.as_str()),
        ("/ext/bar/bar.tcl", ""),
        (
            "/vendor/pkgIndex.tcl",
            "package ifneeded vendor 1.0 [list source [file join $dir v.tcl]]\n",
        ),
        ("/vendor/v.tcl", ""),
    ];
    let ignored = ["/w/runs", "/w/setup.local.tcl"];
    let w = build_ignoring(&mut MemoryHost::new(&files), &files, &ignored, false);
    assert_eq!(missing_packages(&w, "/w/m.tcl", main), [] as [&str; 0]);
    // The ignored one is found before the package root's.
    assert_eq!(
        w.visible(Path::new("/w/m.tcl")),
        paths(&[
            "/vendor/v.tcl",
            "/w/m.tcl",
            "/w/runs/mod-1.0.tm",
            "/w/runs/x/bar/bar.tcl"
        ])
    );
}

/// What is ignored is walked only for a require the workspace doesn't
/// answer.
#[test]
fn ignored_directories_are_walked_only_when_needed() {
    let bar = ifneeded("bar", "1.0", "bar.tcl");
    let files = [
        ("/w/m.tcl", "package require bar\n"),
        ("/w/bar/pkgIndex.tcl", bar.as_str()),
        ("/w/bar/bar.tcl", ""),
        ("/w/runs/x.tcl", ""),
    ];
    let mut host = MemoryHost::new(&files);
    build_ignoring(&mut host, &files, &["/w/runs"], false);
    assert!(
        !host.listings().contains(&PathBuf::from("/w/runs")),
        "{:?}",
        host.listings()
    );
}

/// Tcl doesn't care what the file that declares a package is called.
#[test]
fn an_ifneeded_in_any_ignored_file_provides_its_package() {
    let register = ifneeded("foo", "1.0", "f.tcl");
    let main = "package require foo\n";
    let files = [
        ("/w/m.tcl", main),
        ("/w/gen/register.tcl", register.as_str()),
        ("/w/gen/f.tcl", ""),
    ];
    let w = build_ignoring(&mut MemoryHost::new(&files), &files, &["/w/gen"], false);
    assert_eq!(missing_packages(&w, "/w/m.tcl", main), [] as [&str; 0]);
}

/// An update that links the files again takes what is ignored from the last
/// build: it is the rest of the project's run output, however large.
#[test]
fn linking_again_does_not_read_what_is_ignored() {
    let main = "package require nosuch\n";
    let files = [("/w/m.tcl", main), ("/w/runs/x.tcl", "set x 1\n")];
    let mut host = MemoryHost::new(&files);
    let options = WorkspaceOptions {
        roots: vec![PathBuf::from("/w")],
        ignored: vec![PathBuf::from("/w/runs")],
        ..WorkspaceOptions::default()
    };
    let mut cache = SummaryCache::new();
    let list = [PathBuf::from("/w/m.tcl")];
    let mut w = Workspace::build_cached(&mut host, &list, &options, &mut cache);
    let asked = |host: &MemoryHost| {
        let below = |path: &&PathBuf| path.starts_with("/w/runs");
        (
            host.reads().iter().filter(below).count(),
            host.listings().iter().filter(below).count(),
        )
    };
    assert_ne!(asked(&host), (0, 0));
    let edited = "package require nosuch\npackage require other\n";
    let mut host = MemoryHost::new(&[("/w/m.tcl", edited), ("/w/runs/x.tcl", "set x 1\n")]);
    let updated = w.update(&mut host, &mut cache, &list);
    assert!(updated.is_some_and(|updated| updated.rebuilt));
    assert_eq!(asked(&host), (0, 0));
}

/// For the workspace and what it ignores: a directory that couldn't
/// be listed may hold any package.
#[test]
fn an_unlisted_directory_under_the_root_abstains() {
    let main = "package require nosuch\n";
    let files = [("/w/m.tcl", main), ("/w/runs/locked/a.tcl", "")];
    let missing = |ignored: &[&str], unreadable: &[&str], unlisted| {
        let mut host = MemoryHost::new(&files).with_unreadable(unreadable);
        let w = build_ignoring(&mut host, &files, ignored, unlisted);
        missing_packages(&w, "/w/m.tcl", main).len()
    };
    assert_eq!(missing(&[], &[], false), 1);
    assert_eq!(missing(&[], &[], true), 0);
    assert_eq!(missing(&["/w/runs"], &["/w/runs/locked"], false), 0);
}

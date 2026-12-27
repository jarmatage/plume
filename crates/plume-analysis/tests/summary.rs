//! File summaries: what other files can see of a file (procs, packages,
//! sources, globals and the command-set facts).
//!
//! Every row that depends on how Tcl runs a script was checked against
//! tclsh 8.6.14.

mod common;

use common::{TCL_SOURCE, lines, model, summary, summary_lines, token_soup};
use plume_syntax::TextRange;
use proptest::prelude::*;

const MAIN: &str = "/w/a/main.tcl";
const INDEX: &str = "/w/p/pkgIndex.tcl";

#[test]
fn procs() {
    let src = "# Adds.\n# Two lines.\nproc add {a {b 1}} {}\nnamespace eval ns {proc q args {}}\nif {$x} {proc c {} {}}";
    assert_eq!(
        lines(MAIN, src, &["proc"]),
        [
            "proc ::add(a,b) doc=\"Adds.\\nTwo lines.\"",
            "proc ::ns::q(args)",
            "proc ::c() cond"
        ]
    );
    // A blank line ends the doc block.
    assert_eq!(
        lines(MAIN, "# a\n\nproc p {} {}", &["proc"]),
        ["proc ::p()"]
    );
    // A comment after code on its line, or code before the proc, isn't doc.
    assert_eq!(
        lines(MAIN, "foo; # a\nproc p {} {}\nx; proc q {} {}", &["proc"]),
        ["proc ::p()", "proc ::q()"]
    );
    // Indented, in a namespace body; `#` without a space keeps the rest.
    assert_eq!(
        lines(
            MAIN,
            "namespace eval ns {\n    #Q.\n    #  Indented.\n    proc q {} {}\n}",
            &["proc"]
        ),
        ["proc ::ns::q() doc=\"Q.\\n Indented.\""]
    );
    // The range is the name word.
    let s = summary(MAIN, "proc add {} {}");
    assert_eq!(u32::from(s.procs[0].range.start()), 5);
    assert_eq!(u32::from(s.procs[0].range.end()), 8);
}

/// The text of the range of each require's name word and each source's
/// path word.
#[test]
fn word_ranges() {
    let src =
        "package require -exact foo 1.2\npackage require $n\nsource -encoding utf-8 /a.tcl\nsource";
    let s = summary(MAIN, src);
    let text = |r: plume_syntax::TextRange| &src[usize::from(r.start())..usize::from(r.end())];
    let words: Vec<&str> = s.requires.iter().map(|r| text(r.word)).collect();
    assert_eq!(words, ["foo", "$n"]);
    let words: Vec<&str> = s.sources.iter().map(|e| text(e.word)).collect();
    // A `source` without arguments has only its command.
    assert_eq!(words, ["/a.tcl", "source"]);
    assert_eq!(text(s.requires[0].range), "package require -exact foo 1.2");
}

#[test]
fn packages() {
    let src = "package provide foo 1.2\npackage require bar 2.0\nif {[catch {package require baz}]} {}\ntry {package require t} on error {} {}\nproc p {} {package require -exact q 1.0}\npackage require $n";
    assert_eq!(
        lines(MAIN, src, &["provide", "require", "stop"]),
        [
            "provide foo 1.2",
            "require bar 2.0 load",
            "require baz probe load",
            "require t probe load",
            "require q 1.0 exact",
            "require $ load",
            "stop 2 require",
            "stop 3 require",
            "stop 4 require",
            "stop 5 require",
            "stop 6 require"
        ]
    );
    // Bundled packages aren't stops; a `try` without an error handler, or a
    // require outside the `catch` script, isn't a probe; the query form of
    // `package provide` provides nothing.
    let src = "package require Tcl 8.6\ntry {package require a} finally {}\ncatch {foo} [package require b]\npackage provide c";
    assert_eq!(
        lines(MAIN, src, &["provide", "require", "stop"]),
        [
            "require Tcl 8.6 load",
            "require a load",
            "require b load",
            "stop 2 require",
            "stop 3 require"
        ]
    );
    // A `trap` handler makes a probe; a requirement that isn't literal leaves
    // the requirements unknown.
    assert_eq!(
        lines(
            MAIN,
            "try {package require a 1} trap {} {} {}\npackage require b 1.0 $v",
            &["require"]
        ),
        ["require a 1 probe load", "require b load"]
    );
}

#[test]
fn sources() {
    let src = "source [file join [file dirname [info script]] lib.tcl]\nsource setup.tcl\nsource $f\nset here [file dirname [info script]]\nsource $here/x.tcl\nproc p {} {source /abs/y.tcl}\nafter 0 {source /abs/z.tcl}";
    assert_eq!(
        lines(MAIN, src, &["source"]),
        [
            "source /w/a/lib.tcl info load",
            "source rel setup.tcl load",
            "source dynamic load",
            "source /w/a/x.tcl info load",
            "source /abs/y.tcl proc cond",
            "source /abs/z.tcl cond"
        ]
    );
    // Two writes.
    assert_eq!(
        lines(
            MAIN,
            "set here a\nset here b\nsource $here/x.tcl",
            &["source"]
        ),
        ["source dynamic load"]
    );
}

#[test]
fn source_stops() {
    let src = "source a.tcl\nload x.so\nauto_load foo\nnamespace $sub x\ninterp alias {} f {} $g\ninterp $sub\ninterp alias {} h {} puts";
    assert_eq!(
        lines(MAIN, src, &["stop", "created"]),
        [
            "created f h",
            "stop 1 source",
            "stop 2 load",
            "stop 3 auto_load",
            "stop 4 import",
            "stop 5 alias",
            "stop 6 alias"
        ]
    );
}

/// `info script` and static variables are known only where
/// they hold this file's values.
#[test]
fn static_values_hold_only_at_load_time() {
    // `info script` in a proc or a callback is the script being sourced
    // when it runs: a best guess in a proc, unknown in a callback.
    let src = "proc p {} {source [file join [file dirname [info script]] a.tcl]}\nafter idle {source [file join [file dirname [info script]] b.tcl]}\nnamespace eval ns {source [file join [file dirname [info script]] c.tcl]}";
    assert_eq!(
        lines(MAIN, src, &["source"]),
        [
            "source /w/a/a.tcl info proc cond",
            "source dynamic cond",
            "source /w/a/c.tcl info load"
        ]
    );
    // A variable is local in a proc, and a namespace body may have its own;
    // a read before the `set` has no value yet.
    let src = "source $here/a.tcl\nset here /h\nproc p {} {source $here/b.tcl}\nnamespace eval ns {source $here/c.tcl}\nsource $here/d.tcl";
    assert_eq!(
        lines(MAIN, src, &["source"]),
        [
            "source dynamic load",
            "source dynamic proc cond",
            "source dynamic load",
            "source /h/d.tcl load"
        ]
    );
    // A conditional set, a set in a callback, a global elsewhere that may
    // change it, and dynamic writes at the top level.
    for src in [
        "if {$x} {set here /h}\nsource $here/a.tcl",
        "set here /h\nafter 0 {set here /i}\nsource $here/a.tcl",
        "set here /h\nproc p {} {global here; set here /i}\nsource $here/a.tcl",
        "set here /h\nset ::here /i\nsource $here/a.tcl",
        "set here /h\nset $n /i\nsource $here/a.tcl",
    ] {
        assert_eq!(
            lines(MAIN, src, &["source"]),
            ["source dynamic load"],
            "{src}"
        );
    }
    // A home directory is resolved by Tcl, not by plume.
    assert_eq!(
        lines(MAIN, "source ~/a.tcl", &["source"]),
        ["source dynamic load"]
    );
}

#[test]
fn ifneeded() {
    // tclsh: an ifneeded script runs at the global level when the package is
    // required, so a braced `$dir` is unset there: `baz` is opaque.
    let src = "if {![package vsatisfies [package provide Tcl] 8.6]} {return}\npackage ifneeded foo 1.0 [list source [file join $dir foo.tcl]]\npackage ifneeded bar 2.1 \"source [file join $dir a.tcl]; source [file join $dir b.tcl]\"\npackage ifneeded baz 1.0 {source [file join $dir baz.tcl]}\npackage ifneeded lib 1.0 [list load [file join $dir lib.so]]\npackage ifneeded dyn 1.0 $script";
    assert_eq!(
        lines(INDEX, src, &["ifneeded"]),
        [
            "ifneeded foo 1.0 /w/p/foo.tcl",
            "ifneeded bar 2.1 /w/p/a.tcl /w/p/b.tcl",
            "ifneeded baz 1.0 dynamic opaque",
            "ifneeded lib 1.0 opaque",
            "ifneeded dyn 1.0 opaque"
        ]
    );
    // `$dir` is set only for a pkgIndex.tcl; the range is the script word.
    assert_eq!(
        lines(
            MAIN,
            "package ifneeded foo 1.0 [list source $dir/foo.tcl]",
            &["ifneeded"]
        ),
        ["ifneeded foo 1.0 opaque"]
    );
    let s = summary(INDEX, "package ifneeded foo 1.0 {source /a.tcl}");
    assert_eq!(u32::from(s.ifneeded[0].range.start()), 25);
    // The query form and a computed name aren't ifneeded facts.
    assert_eq!(
        lines(
            INDEX,
            "package ifneeded foo 1.0\npackage ifneeded $n 1.0 {source /a.tcl}",
            &["ifneeded"]
        ),
        Vec::<String>::new()
    );
}

/// An ifneeded script that may load files plume can't see is
/// opaque.
#[test]
fn ifneeded_scripts_plume_cant_follow_are_opaque() {
    for script in [
        "[list apply {{dir} {source [file join $dir a.tcl]}} $dir]",
        "[list if 1 [list source [file join $dir a.tcl]]]",
        "[list ::foo::init $dir]",
        "[list eval source [file join $dir a.tcl]]",
        "{$cmd a.tcl}",
        "{namespace eval ::foo $body}",
    ] {
        let src = format!("package ifneeded foo 1.0 {script}");
        assert_eq!(
            lines(INDEX, &src, &["ifneeded"]),
            ["ifneeded foo 1.0 opaque"],
            "{script}"
        );
    }
    // Other bundled commands beside the sources are fine.
    assert_eq!(
        lines(
            INDEX,
            "package ifneeded foo 1.0 \"[list source [file join $dir a.tcl]]; [list package provide foo 1.0]\"",
            &["ifneeded"]
        ),
        ["ifneeded foo 1.0 /w/p/a.tcl"]
    );
}

#[test]
fn globals() {
    let src = "set a 1\nnamespace eval ns {variable v 1}\nproc p {} {global g; variable w; set ::q 1; upvar #0 u l}\nputs $e\nputs $a";
    assert_eq!(
        lines(MAIN, src, &["globals"]),
        ["globals ::a ::g ::ns::v ::q ::u ::w env=e"]
    );
    assert_eq!(
        lines(MAIN, "proc p {} {global $n}", &["globals"]),
        ["globals dynamic"]
    );
    assert_eq!(
        lines(MAIN, "proc p {} {set $n 1}", &["globals"]),
        Vec::<String>::new()
    );
    // Namespace variables, an unknown namespace, qualified writes in a
    // namespace, `uplevel #0` and guarded reads.
    let src = "namespace eval ns {set x 1; set a::b(k) 2; proc r {} {variable y}}\nnamespace eval [ns] {set z 1}\nuplevel #0 {set t 1}\nif {[info exists o]} {puts $o}";
    assert_eq!(
        lines(MAIN, src, &["globals"]),
        ["globals ::ns::a::b ::ns::x ::ns::y ::o ::t ?::z"]
    );
    for src in [
        "set $n 1",
        "namespace eval ns {set $n 1}",
        "proc p {} {upvar #0 $n l}",
        "uplevel #0 $script",
    ] {
        assert!(
            lines(MAIN, src, &["globals"])
                .iter()
                .any(|l| l.contains("dynamic")),
            "{src}"
        );
    }
    // A read of a global some proc defines isn't an outside read.
    assert_eq!(
        lines(MAIN, "proc p {} {global e; set e 1}\nputs $e", &["globals"]),
        ["globals ::e"]
    );
}

#[test]
fn namespaces() {
    let src = "namespace eval ns {\n    namespace export a*\n    namespace path ::util\n}\nnamespace import ::ns::*\nnamespace import $p";
    assert_eq!(
        lines(MAIN, src, &["export", "import", "path", "stop"]),
        [
            "export ::ns ::ns::a*",
            "import :: ::ns::*",
            "path ::ns ::util",
            "stop 5 import",
            "stop 6 import"
        ]
    );
    // Options are skipped and relative paths qualified.
    let src = "namespace eval ns {namespace export -clear b; namespace import -force ::x::y; namespace path {a ::b}}";
    assert_eq!(
        lines(MAIN, src, &["export", "import", "path"]),
        [
            "export ::ns ::ns::b",
            "import ::ns ::x::y",
            "path ::ns ::ns::a ::b"
        ]
    );
    // What plume can't read marks the namespace (`?`: one it can't name,
    // which may be any), and only an import with literal patterns resolves
    // its stop.
    let src = "namespace eval ns {\n    namespace export $e\n    namespace path $p\n    namespace import {*}$i\n}\nnamespace import ::a::* ::b::c\nnamespace eval app {namespace $sub x}\nnamespace eval $n {\n    namespace export a\n    namespace path ::b\n    namespace import ::c::*\n}\nnamespace path\nnamespace export";
    assert_eq!(
        lines(
            MAIN,
            src,
            &[
                "export",
                "import",
                "path",
                "dynamic-path",
                "dynamic-export",
                "dynamic-import",
                "literal-import"
            ]
        ),
        [
            "import :: ::a::*",
            "import :: ::b::c",
            "dynamic-path ?",
            "dynamic-path ::app",
            "dynamic-path ::ns",
            "dynamic-export ?",
            "dynamic-export ::app",
            "dynamic-export ::ns",
            "dynamic-import ?",
            "dynamic-import ::app",
            "dynamic-import ::ns",
            "literal-import 6 ::a::* ::b::c",
            "literal-import 11 ::c::*"
        ]
    );
    // A path that isn't one literal list may be anything; a relative
    // import pattern in a namespace plume can't name isn't literal enough.
    let src = "namespace eval ns {namespace path {*}$a {*}$b}\nnamespace eval two {namespace path ::a ::b}\nnamespace eval one {namespace path {*}{::a}}\nnamespace eval $n {namespace import x::*}";
    assert_eq!(
        lines(MAIN, src, &["path", "dynamic-path", "literal-import"]),
        [
            "dynamic-path ::ns",
            "dynamic-path ::one",
            "dynamic-path ::two"
        ]
    );
}

#[test]
fn auto_path() {
    let src = "lappend auto_path [file join [file dirname [info script]] lib] /opt/tcl\nlappend auto_path $env(X)";
    assert_eq!(
        lines(MAIN, src, &["auto_path"]),
        [
            "auto_path /w/a/lib",
            "auto_path /opt/tcl",
            "auto_path dynamic"
        ]
    );
    assert_eq!(
        lines(
            MAIN,
            "tcl::tm::path add /m\n::tcl::tm::path add /n\nlappend ::auto_path /o",
            &["auto_path"]
        ),
        ["auto_path /m", "auto_path /n", "auto_path /o"]
    );
    // A relative entry, a local `lappend` in a proc and any
    // other write of `auto_path` make it dynamic.
    for src in [
        "lappend auto_path lib",
        "proc p {} {lappend auto_path /x}",
        "set auto_path [linsert $auto_path 0 /x]",
        "set ::auto_path {}",
    ] {
        assert_eq!(
            lines(MAIN, src, &["auto_path"]),
            ["auto_path dynamic"],
            "{src}"
        );
    }
}

#[test]
fn pkgindex_dir_until_written() {
    // In a `pkgIndex.tcl`, `$dir` is its directory until the
    // first top-level command that may write `dir`. Debian's tcllib
    // `pkgIndex.tcl` adds its directory, then reassigns `dir` below.
    let index = "/x/pkgIndex.tcl";
    let tcllib = "if {![package vsatisfies [package provide Tcl] 8]} {return}\nif {[lsearch -exact $::auto_path $dir] == -1} {\n    lappend ::auto_path $dir\n}\nif {[package vsatisfies [package provide Tcl] 8.4]} {return}\nset maindir $dir\nset dir [file join $maindir a] ;\t source [file join $dir pkgIndex.tcl]\nset dir [file join $maindir b] ;\t source [file join $dir pkgIndex.tcl]\nunset maindir\n";
    assert_eq!(lines(index, tcllib, &["auto_path"]), ["auto_path /x"]);
    let cases: [(&str, &[&str]); 6] = [
        // The command that writes `dir` reads it first.
        (
            "lappend auto_path $dir\nset dir [file join $dir a]\nlappend auto_path $dir",
            &["auto_path /x", "auto_path /x/a"],
        ),
        // Written twice: unknown after the first write.
        (
            "lappend auto_path $dir\nset dir /a\nset dir /b\nlappend auto_path $dir",
            &["auto_path /x", "auto_path dynamic"],
        ),
        // A write in a loop body may run before a read in the same body.
        (
            "foreach d {a b} {lappend auto_path $dir; set dir /q}",
            &["auto_path dynamic"],
        ),
        (
            "foreach dir {/a /b} {lappend auto_path $dir}",
            &["auto_path dynamic"],
        ),
        // A conditional write: unknown from its outermost command on.
        (
            "lappend auto_path $dir\nif {$x} {set dir /a}\nlappend auto_path $dir",
            &["auto_path /x", "auto_path dynamic"],
        ),
        // A write in a callback may run at any time.
        (
            "after 0 {set dir /a}\nlappend auto_path $dir",
            &["auto_path dynamic"],
        ),
    ];
    for (src, want) in cases {
        assert_eq!(lines(index, src, &["auto_path"]), want, "{src}");
    }
}

#[test]
fn command_facts() {
    let src = "interp alias {} foo {} bar\nC create obj\nproc unknown args {}";
    assert_eq!(
        lines(MAIN, src, &["created", "unknown-handler"]),
        ["created foo obj", "unknown-handler"]
    );
    let s = summary(MAIN, "rename ::a::old new\nrename x \"\"\nrename $y z");
    let renames: Vec<&str> = s.renames.iter().map(String::as_str).collect();
    assert_eq!(renames, ["new", "old", "x"]);
}

#[test]
fn deferred() {
    let src = "after 0 {package require x}";
    let m = model(src);
    let require = m
        .commands
        .iter()
        .find(|c| c.name.as_deref() == Some("package"))
        .expect("a package command");
    assert!(require.placement.deferred);
    assert!(!m.commands[0].placement.deferred);
    assert_eq!(lines(MAIN, src, &["require"]), ["require x"]);
    // Deferred reaches into the scopes a callback opens; `uplevel #0` and
    // `interp eval {}` run their script now, and a child interpreter's
    // script is foreign.
    let m = model(
        "after 0 {proc p {} {source x}}\nproc q {} {source y}\ninterp eval {} {proc r {} {source z}}\nuplevel #0 {source u}\ninterp eval kid {proc s {} {source v}}\ninterp eval $k {source w}",
    );
    let flags: Vec<(bool, bool)> = m
        .commands
        .iter()
        .filter(|c| c.name.as_deref() == Some("source"))
        .map(|c| (c.placement.deferred, c.placement.foreign))
        .collect();
    assert_eq!(
        flags,
        [
            (true, false),
            (false, false),
            (false, false),
            (false, false),
            (false, true),
            (false, true)
        ]
    );
}

/// A requirement plume can't read leaves none, so that no
/// version check fires, and `-exact` changes nothing there. tclsh 8.6.17
/// reads `on 1` as `on error`.
#[test]
fn unknown_requirements() {
    for (src, want) in [
        ("package require -exact foo $v", "require foo exact load"),
        ("package require foo 1.0 [v]", "require foo load"),
        ("package require foo 1.0 {*}$v", "require $ load"),
        ("package require {*}$p", "require $ load"),
        ("package require -exact $n 1.0", "require $ 1.0 exact load"),
        ("package require foo 1.0 2.0", "require foo 1.0 2.0 load"),
        ("package provide foo $v", "provide foo"),
    ] {
        assert_eq!(lines(MAIN, src, &["require", "provide"]), [want], "{src}");
    }
    // The query form and a computed name provide nothing plume can name.
    for src in ["package provide foo", "package provide $n 1.0"] {
        assert_eq!(
            lines(MAIN, src, &["require", "provide"]),
            [] as [&str; 0],
            "{src}"
        );
    }
    // Only an error handler makes a probe, wherever it is among the handlers.
    for (src, want) in [
        (
            "try {package require x} on return {} {} on 1 {} {}",
            "require x probe load",
        ),
        ("try {package require x} on 0 {} {}", "require x load"),
        ("try {package require x} on break {} {}", "require x load"),
    ] {
        assert_eq!(lines(MAIN, src, &["require"]), [want], "{src}");
    }
}

/// Which writes of `auto_path` plume follows, which make it
/// dynamic, and which aren't writes. tclsh 8.6.17: each script of the second
/// list changes the global `auto_path`, or may; no script of the last does.
#[test]
fn auto_path_writes() {
    for src in [
        "proc p {} {lappend ::auto_path /x}",
        "oo::class create C {method m {} {lappend ::auto_path /x}}",
        "apply {{} {lappend ::auto_path /x}}",
        "namespace eval ns {lappend auto_path /x}",
        "uplevel #0 {lappend auto_path /x}",
        "proc p {} {uplevel #0 {lappend auto_path /x}}",
        "if {$c} {lappend auto_path /x}",
    ] {
        assert_eq!(lines(MAIN, src, &["auto_path"]), ["auto_path /x"], "{src}");
    }
    for src in [
        "proc p {} {global auto_path; lappend auto_path /x}",
        "proc p {} {uplevel 1 {lappend auto_path /x}}",
        "oo::class create C {method m {} {lappend auto_path /x}}",
        "apply {{} {lappend auto_path /x}}",
        "lappend auto_path {*}$dirs",
        "append auto_path { /x}",
        "lset auto_path 0 /x",
        "variable auto_path /x",
        "foreach auto_path {/a /b} {}",
        "foreach {x auto_path} {/a /b} {}",
        "lassign {/a /b} x ::auto_path",
        "upvar #0 auto_path a",
        "proc p {} {upvar #0 x y ::auto_path a; lappend a /x}",
        "namespace upvar :: auto_path a",
        "proc p {} {namespace upvar :: x y auto_path a; lappend a /x}",
        "proc p {} {namespace upvar ::ns ::auto_path a; lappend a /x}",
        "proc p {ns} {namespace upvar $ns auto_path a; lappend a /x}",
        "tcl::tm::path add lib",
    ] {
        assert_eq!(
            lines(MAIN, src, &["auto_path"]),
            ["auto_path dynamic"],
            "{src}"
        );
    }
    // The static entries of a command that also has a computed one count.
    assert_eq!(
        lines(MAIN, "lappend auto_path /a lib", &["auto_path"]),
        ["auto_path /a", "auto_path dynamic"]
    );
    for src in [
        "puts $auto_path",
        "set auto_path",
        "lappend auto_path",
        "namespace upvar ::ns auto_path a",
        "namespace upvar :: x auto_path",
        "tcl::tm::path list",
    ] {
        assert_eq!(lines(MAIN, src, &["auto_path"]), [] as [&str; 0], "{src}");
    }
}

/// The names a file defines for others, and the globals it
/// reads and never defines. tclsh 8.6.17 agrees with each row about which
/// variable is written.
#[test]
fn global_names() {
    for (src, want) in [
        // An array element defines the array.
        ("set ::a(x) 1", "globals ::a"),
        ("array set ::a {x 1}", "globals ::a"),
        ("puts $e(x)", "globals env=e"),
        // In a namespace plume can't name a relative name is `?::name`, an
        // absolute one is known.
        (
            "namespace eval [ns] {proc r {} {variable y}}",
            "globals ?::y",
        ),
        ("namespace eval [ns] {set a::b 1}", "globals ?::a::b"),
        ("namespace eval [ns] {set ::a::b(k) 1}", "globals ::a::b"),
        // A file that defines a global anywhere doesn't read an outside one.
        ("puts $e\nproc p {} {set ::e 1}", "globals ::e"),
        ("puts $e\nproc p {} {variable e 1}", "globals ::e"),
        ("puts $e\nproc p {} {upvar #0 e x}", "globals ::e"),
        ("puts $e\nafter 0 {set e 1}", "globals ::e"),
        ("puts $e\nnamespace eval ns {set ::e 1}", "globals ::e"),
        ("namespace eval ns {puts $e}\nset e 1", "globals ::e"),
        // A local, another namespace's and a possible one aren't `::e`.
        ("puts $e\nproc p {} {set e 1}", "globals env=e"),
        (
            "puts $e\nnamespace eval ns {set e 1}",
            "globals ::ns::e env=e",
        ),
        (
            "puts $e\nnamespace eval [ns] {set e 1}",
            "globals ?::e env=e",
        ),
    ] {
        assert_eq!(lines(MAIN, src, &["globals"]), [want], "{src}");
    }
}

/// `uplevel #0` and `interp eval {}` run their script now, in
/// this interpreter; a child interpreter's script belongs to another
/// interpreter; any other global script is a callback.
#[test]
fn global_scripts_run_now_later_or_elsewhere() {
    // tclsh: a top-level `uplevel #0` or `interp eval {}` runs while the
    // file is sourced, with `info script` the file.
    assert_eq!(
        lines(MAIN, "uplevel #0 {package require x}", &["require"]),
        ["require x load"]
    );
    assert_eq!(
        lines(
            MAIN,
            "interp eval {} {package require x; source /abs/x.tcl; proc f {} {}}",
            &["proc", "require", "source"]
        ),
        [
            "proc ::f() cond",
            "require x load",
            "source /abs/x.tcl load cond"
        ]
    );
    assert_eq!(
        lines(MAIN, "interp eval \"\" {package require x}", &["require"]),
        ["require x load"]
    );
    assert_eq!(
        lines(
            MAIN,
            "uplevel #0 {source [file join [file dirname [info script]] x.tcl]}",
            &["source"]
        ),
        ["source /w/a/x.tcl info load cond"]
    );
    // In a proc they run in the global frame, at call time.
    assert_eq!(
        lines(MAIN, "proc p {} {uplevel #0 {set g 1}}", &["globals"]),
        ["globals ::g"]
    );
    assert_eq!(
        lines(MAIN, "proc p {} {uplevel #0 {source x.tcl}}", &["source"]),
        ["source rel x.tcl proc cond"]
    );
    assert_eq!(
        lines(MAIN, "proc p {} {uplevel #0 {puts $cfg}}", &["globals"]),
        ["globals env=cfg"]
    );
    // A callback runs later, still in this interpreter.
    assert_eq!(
        lines(MAIN, "after 0 {set g 1; puts $w}", &["globals", "require"]),
        ["globals ::g env=w"]
    );
    // tclsh: `interp eval kid {...}` defines neither the procs nor the
    // globals of its script here.
    let child = "interp create kid\ninterp eval kid {set g 1; puts $v; proc cf {a} {}; source /abs/c.tcl; package require cx; package provide cp 1.0; package ifneeded cq 1.0 {source /abs/q.tcl}; lappend auto_path /x; namespace eval ns {namespace export a; namespace path ::b}; namespace import ::c::*; interp alias {} f {} g; C create o; rename h i}";
    assert_eq!(
        lines(
            MAIN,
            child,
            &[
                "proc",
                "provide",
                "require",
                "source",
                "ifneeded",
                "export",
                "import",
                "path",
                "auto_path",
                "globals",
                "created"
            ]
        ),
        ["created kid"]
    );
    assert!(summary(MAIN, child).renames.is_empty());
    // Its stops are kept.
    assert_eq!(
        lines(MAIN, child, &["stop"]),
        [
            "stop 2 source",
            "stop 2 require",
            "stop 2 source",
            "stop 2 import"
        ]
    );
    // A computed path may name this interpreter: its globals are unknown
    // (`child` itself is read here).
    assert_eq!(
        lines(
            MAIN,
            "interp eval $child {set g 1; puts $v; proc cf {a} {}}",
            &["proc", "globals"]
        ),
        ["globals dynamic env=child"]
    );
    // `interp eval {} WORD` is `uplevel #0 WORD`.
    for (src, want) in [
        ("proc p {} {interp eval {} $s}", "globals dynamic"),
        ("interp eval {} $s", "globals dynamic env=s"),
        ("interp eval {} set x 1", "globals dynamic"),
    ] {
        assert_eq!(lines(MAIN, src, &["globals"]), [want], "{src}");
    }
}

/// A probe sees a `catch` or an error-handling `try` through
/// scripts that run now (`namespace eval`, `uplevel`, `eval`, `apply`,
/// `interp eval`), but not through a definition body or a callback.
#[test]
fn probes_see_through_scripts_that_run_now() {
    // tclsh 8.6.14: each of these swallows the require's error.
    for (src, want) in [
        (
            "catch {namespace eval ns {package require x}}",
            "require x probe load",
        ),
        (
            "namespace eval ns {catch {package require x}}",
            "require x probe load",
        ),
        (
            "try {namespace eval ns {package require x}} on error {} {}",
            "require x probe load",
        ),
        (
            "catch {namespace eval ns {namespace eval inner {package require x}}}",
            "require x probe load",
        ),
        (
            "catch {namespace inscope ::ns {package require x}}",
            "require x probe load",
        ),
        (
            "proc p {} {catch {namespace eval ns {package require x}}}",
            "require x probe",
        ),
        ("catch {apply {{} {package require x}}}", "require x probe"),
        ("catch {uplevel 1 {package require x}}", "require x probe"),
        (
            "proc p {} {catch {uplevel #0 {package require x}}}",
            "require x probe",
        ),
        (
            "catch {uplevel #0 {package require x}}",
            "require x probe load",
        ),
        (
            "catch {interp eval {} {package require x}}",
            "require x probe load",
        ),
        (
            "catch {if {$c} {package require x}}",
            "require x probe load",
        ),
        ("catch {eval {package require x}}", "require x probe load"),
        (
            "catch {foreach a $l {package require x}}",
            "require x probe load",
        ),
        (
            "catch {try {package require x} finally {}}",
            "require x probe load",
        ),
        ("catch {package require x} msg", "require x probe load"),
        ("catch {package require x} msg opts", "require x probe load"),
        (
            "if {[catch {package require x} msg]} {}",
            "require x probe load",
        ),
        ("set rc [catch {package require x}]", "require x probe load"),
        ("try {package require x} on 1 {} {}", "require x probe load"),
        (
            "try {package require x} trap {} {} {}",
            "require x probe load",
        ),
        ("after 0 {catch {package require x}}", "require x probe"),
        // Not probes: no error handler, an error in a handler, a callback's
        // error (a background error), and a body defined, not run.
        ("try {package require x} on ok {} {}", "require x load"),
        ("try {package require x} finally {}", "require x load"),
        ("try {} on error {} {package require x}", "require x load"),
        ("catch {after 0 {package require x}}", "require x"),
        (
            "catch {after idle {namespace eval ns {package require x}}}",
            "require x",
        ),
        ("catch {proc q {} {package require x}}", "require x"),
        (
            "catch {oo::class create C {method m {} {package require x}}}",
            "require x",
        ),
    ] {
        assert_eq!(lines(MAIN, src, &["require"]), [want], "{src}");
    }
}

/// A `namespace eval` in a proc, method or lambda body runs when the body
/// does, not while the file is sourced.
#[test]
fn proc_bodies_never_run_at_load() {
    assert_eq!(
        lines(
            MAIN,
            "proc p {} {namespace eval ns {source [file join [file dirname [info script]] x.tcl]}}",
            &["source"]
        ),
        ["source /w/a/x.tcl info proc cond"]
    );
    for src in [
        "proc p {} {namespace eval ns {package require x}}",
        "oo::class create C {method m {} {namespace eval ns {package require x}}}",
        "apply {{} {namespace eval ns {package require x}}}",
    ] {
        assert_eq!(lines(MAIN, src, &["require"]), ["require x"], "{src}");
    }
    assert_eq!(
        lines(
            MAIN,
            "apply {{} {namespace eval ns {lappend auto_path [file join [file dirname [info script]] lib]}}}",
            &["auto_path"]
        ),
        ["auto_path dynamic"]
    );
    // `runs_at_load` is the one test of load time.
    let m = model(
        "package require a\nnamespace eval ns {package require b}\nproc p {} {namespace eval ns {package require c}}\nafter 0 {package require d}\ninterp eval kid {package require e}\nuplevel #0 {package require f}",
    );
    let at_load: Vec<bool> = (0..m.commands.len())
        .filter(|&id| m.commands[id].name.as_deref() == Some("package"))
        .map(|id| m.runs_at_load(id))
        .collect();
    assert_eq!(at_load, [true, true, false, false, false, true]);
}

/// In a proc body, `info script` is a best guess, anchored
/// `InfoScript` with `in_proc`.
#[test]
fn info_script_in_proc_bodies_is_a_best_guess() {
    for (src, want) in [
        (
            "proc load {} {source [file join [file dirname [info script]] x.tcl]}",
            "source /w/a/x.tcl info proc cond",
        ),
        (
            "oo::class create C {method m {} {source [file join [file dirname [info script]] x.tcl]}}",
            "source /w/a/x.tcl info proc cond",
        ),
        // A proc's variable is local; a global isn't a static value there.
        (
            "proc p {} {set here [file dirname [info script]]; source $here/x.tcl}",
            "source dynamic proc cond",
        ),
        (
            "set here [file dirname [info script]]\nproc load {} {global here; source $here/x.tcl}",
            "source dynamic proc cond",
        ),
        // In a callback it is unknown.
        (
            "after idle {proc p {} {source [file join [file dirname [info script]] x.tcl]}}",
            "source dynamic proc cond",
        ),
        (
            "proc p {} {after idle {source [file join [file dirname [info script]] x.tcl]}}",
            "source dynamic proc cond",
        ),
    ] {
        assert_eq!(lines(MAIN, src, &["source"]), [want], "{src}");
    }
}

/// A source that is tried or guarded is optional.
#[test]
fn optional_sources() {
    // tclsh: `catch` and `try … on error` swallow a missing file's error.
    for (src, want) in [
        (
            "catch {source [file join [file dirname [info script]] local.tcl]}",
            "source /w/a/local.tcl info load probe cond",
        ),
        (
            "try {source /abs/x.tcl} on error {} {}",
            "source /abs/x.tcl load probe cond",
        ),
        (
            "catch {namespace eval ns {source /abs/x.tcl}}",
            "source /abs/x.tcl load probe cond",
        ),
        (
            "if {[file exists /abs/x.tcl]} {source /abs/x.tcl}",
            "source /abs/x.tcl load cond",
        ),
        (
            "namespace eval ns {source /abs/x.tcl}",
            "source /abs/x.tcl load",
        ),
        ("source /abs/x.tcl", "source /abs/x.tcl load"),
    ] {
        assert_eq!(lines(MAIN, src, &["source"]), [want], "{src}");
    }
}

/// A proc that shadows `file`, `list` or `info` makes every
/// path word of the file dynamic.
#[test]
fn shadowed_path_commands_make_paths_dynamic() {
    for shadow in [
        "proc file args {}",
        "proc ns::list args {}",
        "proc info args {}",
    ] {
        let src = format!(
            "{shadow}\nsource /abs/y.tcl\nset d /d\nsource $d/x.tcl\nlappend auto_path /opt/x\npackage ifneeded a 1.0 [list source /abs/a.tcl]"
        );
        assert_eq!(
            lines(INDEX, &src, &["source", "ifneeded", "auto_path"]),
            [
                "source dynamic load",
                "source dynamic load",
                "ifneeded a 1.0 opaque",
                "auto_path dynamic"
            ],
            "{shadow}"
        );
    }
}

#[test]
fn empty_file() {
    assert_eq!(summary_lines(MAIN, ""), Vec::<String>::new());
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    /// No source makes `summarize` panic, as any file or as a pkgIndex.tcl.
    #[test]
    fn summarize_never_panics(s in TCL_SOURCE) {
        let _ = summary_lines(MAIN, &s);
        let _ = summary_lines(INDEX, &s);
    }

    /// The same over the words the analysis reads specially.
    #[test]
    fn summarize_never_panics_on_token_soup(s in token_soup()) {
        let _ = summary_lines(INDEX, &s);
    }
}

/// A braced word of a call the parser read with a bundled signature but
/// that calls a proc of the file is data: its `source`, `package require`,
/// `package ifneeded` and `lappend auto_path` aren't facts, as
/// `unknown-command` and the variable events treat them. A braced word of
/// a command plume doesn't know isn't read as a script at all.
#[test]
fn data_words_are_not_facts() {
    let body = "package require nosuch; source /abs/x.tcl; package ifneeded p 1.0 {source /abs/p.tcl}; lappend ::auto_path /q";
    let misread = format!(
        "namespace eval x {{\n  proc oo::define {{a b}} {{}}\n  oo::define C {{method m {{}} {{{body}}}}}\n}}"
    );
    let unknown = format!("mytool {{{body}}}\nmytool -x {{\n  {body}\n}}");
    for src in [misread.as_str(), unknown.as_str()] {
        assert_eq!(
            lines(MAIN, src, &["require", "source", "ifneeded", "auto_path"]),
            [] as [&str; 0],
            "{src}"
        );
    }
    // The same method body read as code (a braced ifneeded script is also
    // read as a callback).
    let code = format!("namespace eval x {{\n  oo::define C {{method m {{}} {{{body}}}}}\n}}");
    assert_eq!(
        lines(MAIN, &code, &["require", "source", "ifneeded", "auto_path"]),
        [
            "require nosuch",
            "source /abs/x.tcl proc cond",
            "source /abs/p.tcl proc cond",
            "ifneeded p 1.0 /abs/p.tcl optional",
            "auto_path /q"
        ]
    );
}

/// An `ifneeded` that is tried or may not run (in an `if`
/// body, a `catch`, a proc) is optional; one at the top level or in a
/// `namespace eval` isn't.
#[test]
fn optional_ifneeded() {
    let src = "if {$tcl_platform(platform) eq \"windows\"} {package ifneeded a 1.0 [list source [file join $dir a.tcl]]}
catch {package ifneeded b 1.0 [list source /abs/b.tcl]}
namespace eval ns {package ifneeded c 1.0 [list source /abs/c.tcl]}
package ifneeded d 1.0 [list source [file join $dir d.tcl]]
";
    assert_eq!(
        lines(INDEX, src, &["ifneeded"]),
        [
            "ifneeded a 1.0 /w/p/a.tcl optional",
            "ifneeded b 1.0 /abs/b.tcl optional",
            "ifneeded c 1.0 /abs/c.tcl",
            "ifneeded d 1.0 /w/p/d.tcl"
        ]
    );
}

/// The commands that may run code plume can't read, and so
/// load any package. Literal scripts, class bodies and other interpreters
/// aren't among them.
#[test]
fn dynamic_loads() {
    let src = "eval $s\nuplevel #0 $s\n$cmd x\n{*}$c y\nload x.so\nauto_load f\npackage $sub foo\nnamespace eval ns $body\ninterp eval kid $s\nif {$a} $body\neval {puts hi}\nset x 1\noo::class create C {method m {} {}}\ninterp eval kid {eval $s}\nnamespace eval ns {puts hi}\npackage ifneeded p 1.0 [list source $f]\n";
    let s = summary(MAIN, src);
    let dynamic: Vec<&str> = s.dynamic_loads.iter().map(|r| &src[*r]).collect();
    assert_eq!(
        dynamic,
        [
            "eval $s",
            "uplevel #0 $s",
            "$cmd x",
            "{*}$c y",
            "load x.so",
            "auto_load f",
            "package $sub foo",
            "namespace eval ns $body",
            "interp eval kid $s",
            "if {$a} $body",
        ]
    );
}

/// A proc may write its caller's variables, and the caller may
/// run at global scope. tclsh 8.6.14: `proc h {} {uplevel 1
/// {set y 1}}; h; puts $y` prints 1, and so does `upvar 1 foo f`.
#[test]
fn globals_a_caller_may_get() {
    for (src, want) in [
        ("proc h {} {uplevel 1 {set y 1}}", "globals ?::y"),
        ("proc h {} {uplevel {lappend y 1}}", "globals ?::y"),
        ("proc h {} {upvar 1 foo f; set f 1}", "globals ?::foo"),
        ("proc h {} {upvar foo f}", "globals ?::foo"),
        ("proc h {} {upvar 2 a b c d}", "globals ?::a ?::c"),
        ("proc h {} {upvar #1 ::q l}", "globals ::q"),
    ] {
        assert_eq!(lines(MAIN, src, &["globals"]), [want], "{src}");
    }
    // A computed name is the caller's word.
    assert_eq!(
        lines(MAIN, "proc h {n} {upvar 1 $n v; set v 1}", &["globals"]),
        Vec::<String>::new()
    );
}

/// Definitions that may declare variables for a class plume can't
/// name, for the classes of other files.
#[test]
fn unresolved_variable_definitions() {
    for (src, want) in [
        ("oo::define $c variable x", vec!["unresolved-variables * -"]),
        ("oo::define {*}$args", vec!["unresolved-variables * -"]),
        (
            "namespace eval ns {oo::define C variable x}",
            vec!["unresolved-variables C ns::C"],
        ),
        (
            "namespace eval ns {oo::define C {variable x}}",
            vec!["unresolved-variables C ns::C"],
        ),
        // A definition that declares no variable, and a literal class.
        ("oo::define $c method m {} {}", vec![]),
        ("oo::define C variable x", vec![]),
        ("namespace eval ns {oo::define ::C variable x}", vec![]),
    ] {
        assert_eq!(lines(MAIN, src, &["unresolved-variables"]), want, "{src}");
    }
}

/// Fix round 1: code plume can't read at global level, and reads that are
/// a root's environment evidence.
#[test]
fn global_level_unread_code_and_env_reads() {
    let src = "set s {[set x 1]}\nsubst $s\nsubst -nocommands $s\nsubst {a $b}\nproc p {} {{*}$c}\n{*}$d\n";
    let s = common::summary(MAIN, src);
    let dynamic: Vec<&str> = s.dynamic_loads.iter().map(|r| &src[*r]).collect();
    assert_eq!(dynamic, ["subst $s", "{*}$c", "{*}$d"]);
    let in_proc: Vec<&str> = s.dynamic_loads_in_proc.iter().map(|r| &src[*r]).collect();
    assert_eq!(in_proc, ["{*}$c"]);
    for (src, want) in [
        ("puts $::e", "globals env=e"),
        ("namespace eval ns {puts $n}", "globals env=n"),
        ("proc p {} {puts $::q}", "globals env=q"),
        ("proc p {} {puts $q}", ""),
        ("puts $::ns::v", ""),
        ("namespace eval ns {variable n; puts $n}", "globals ::ns::n"),
    ] {
        let want: Vec<&str> = if want.is_empty() { vec![] } else { vec![want] };
        assert_eq!(lines(MAIN, src, &["globals"]), want, "{src}");
    }
}

/// The classes whose methods reach into their caller's frame.
#[test]
fn reaching_methods() {
    let s = summary(
        "/w/a.tcl",
        "oo::class create C {method run {s} {uplevel 1 $s}}\n\
         oo::define D method link {n} {upvar $n v}\n\
         oo::class create E {method g {} {uplevel #0 {set x 1}; upvar #0 x y}}\n\
         proc p {s} {uplevel 1 $s}\n\
         oo::objdefine obj method m {s} {uplevel 1 $s}\n",
    );
    assert_eq!(
        s.reaching_methods.keys().collect::<Vec<_>>(),
        ["", "C", "D"]
    );
    let s = summary(
        "/w/a.tcl",
        "oo::class create F {method m {} {apply {{} {uplevel 2 {set x 1}}}}}\n",
    );
    assert_eq!(s.reaching_methods.keys().collect::<Vec<_>>(), [""]);
}

/// How many frames up a method reaches: as many as its `upvar`
/// or `uplevel` says, one more in a `tailcall`, any for a computed level.
#[test]
fn levels_of_reaching_methods() {
    for (body, levels) in [
        ("uplevel {set x 1}", Some(1)),
        ("uplevel 1 {set x 1}", Some(1)),
        ("upvar 2 x y", Some(2)),
        ("upvar 1 x y; uplevel 3 {set x 1}", Some(3)),
        ("uplevel $n {set x 1}", Some(u8::MAX)),
        ("uplevel #1 {set x 1}", Some(u8::MAX)),
        ("uplevel #0 {set x 1}", None),
        ("tailcall sx", Some(1)),
        ("tailcall set x 1", Some(1)),
        ("tailcall uplevel 1 {set x 1}", Some(2)),
        ("tailcall string length x", None),
        ("tailcall my other", None),
        ("fic p {1} {uplevel 2 {set x 1}}", Some(2)),
    ] {
        let s = summary(
            "/w/a.tcl",
            &format!("oo::class create C {{method m {{n}} {{{body}}}}}\n"),
        );
        assert_eq!(s.reaching_methods.get("C").copied(), levels, "{body}");
    }
}

/// What the bodies of each class call, its constructor's apart, and how far
/// the constructors reach by themselves.
#[test]
fn method_bodies() {
    let s = summary(
        "/w/a.tcl",
        "oo::class create C {\n constructor {} {my Set; helper}\n method m {} {two $x; tailcall three; llength {}; mystery {four}}\n method n {o} {$o far; set d [D new]; $d far}\n}\noo::define E constructor {} {uplevel 1 {set v 1}}\nproc p {} {five}\n",
    );
    let bodies: Vec<String> = s
        .method_bodies
        .iter()
        .map(|b| {
            let calls: Vec<&str> = b.calls.iter().map(|c| c.name.as_str()).collect();
            let tails: Vec<&str> = b.tail_calls.iter().map(|c| c.name.as_str()).collect();
            let receivers: Vec<&str> = b.receivers.iter().map(|c| c.name.as_str()).collect();
            format!(
                "{} {} {calls:?} {tails:?} {receivers:?} {} {}",
                b.class, b.constructor, b.untyped, b.own
            )
        })
        .collect();
    assert_eq!(
        bodies,
        [
            r#"C false ["D", "four", "mystery", "two"] ["three"] ["D"] true false"#,
            r#"C true ["helper"] [] [] false true"#,
        ]
    );
    let constructors: Vec<_> = s.reaching_constructors.iter().collect();
    assert_eq!(constructors, [(&"E".to_owned(), &1)]);
    assert_eq!(s.set_in_callers.iter().collect::<Vec<_>>(), ["v"]);
}

/// Each proc's reach into its callers' frames, through the
/// file's own calls too, and the calls of literal command names outside
/// proc bodies, for the procs and methods of other files.
#[test]
fn proc_reach_and_top_calls() {
    let src = "proc d {var val} {upvar 1 $var v; set v $val}\nproc s {f} {uplevel 1 [list source $f]}\nproc two {s} {uplevel 2 $s}\nproc w {s} {two $s}\nproc plain {} {set x 1}\nforeach v {a b} {d $v 1}\nnamespace eval ns {helper x}\nobj m $s\nset y 1\nproc p {} {inner $z}\n";
    let s = summary(MAIN, src);
    let reach: Vec<(String, u8, bool)> = s
        .procs
        .iter()
        .map(|p| (p.qualified.clone(), p.reach.levels, p.reach.by_args))
        .collect();
    assert_eq!(
        reach,
        [
            ("::d".to_owned(), 0, true),
            ("::s".to_owned(), 1, false),
            ("::two".to_owned(), 2, false),
            ("::w".to_owned(), 1, false),
            ("::plain".to_owned(), 0, false),
            ("::p".to_owned(), 0, false),
        ]
    );
    let calls: Vec<(&str, &str, bool)> = s
        .top_calls
        .iter()
        .map(|c| (c.name.as_str(), c.namespace.as_str(), c.computes_argument))
        .collect();
    // Bundled commands and calls in proc bodies aren't there.
    assert_eq!(
        calls,
        [
            ("d", "::", true),
            ("helper", "::ns", false),
            ("obj", "::", true)
        ]
    );
}

/// The commands of possible scripts add only facts that make plume abstain:
/// no source edge, require or proc.
#[test]
fn possible_commands_feed_abstentions() {
    let texts = |src: &str, ranges: &[TextRange]| -> Vec<String> {
        ranges.iter().map(|&r| src[r].to_owned()).collect()
    };
    let src = "fic p {1} {source x.tcl}\nproc q {} {fic p {1} {load $f; package require foo; auto_load z}}\nfic p {1} {$cmd a; {*}$c; proc made {} {}}\n";
    let s = summary("/w/a.tcl", src);
    assert_eq!(
        texts(src, &s.dynamic_loads),
        [
            "source x.tcl",
            "load $f",
            "package require foo",
            "auto_load z",
            "$cmd a",
            "{*}$c"
        ]
    );
    assert_eq!(
        texts(src, &s.dynamic_loads_in_proc),
        ["load $f", "package require foo", "auto_load z"]
    );
    assert_eq!(texts(src, &s.computed_calls), ["$cmd a"]);
    assert!(s.sources.is_empty() && s.requires.is_empty());
    assert_eq!(s.procs.len(), 1);

    let s = summary(
        "/w/a.tcl",
        "fic p {1} {helper $x}\nproc q {} {fic p {1} {inner a}}\nnamespace eval ns {fic p {1} {other}}\n",
    );
    let calls: Vec<(&str, &str, bool)> = s
        .top_calls
        .iter()
        .map(|c| (c.name.as_str(), c.namespace.as_str(), c.computes_argument))
        .filter(|c| matches!(c.0, "helper" | "inner" | "other"))
        .collect();
    assert_eq!(calls, [("helper", "::", true), ("other", "::ns", false)]);

    let s = summary(
        "/w/a.tcl",
        "oo::class create C {method m {} {my eval {uplevel 2 {set x 1}}}}\noo::class create D {method m {} {my eval {uplevel #0 {set x 1}}}}\n",
    );
    assert_eq!(s.reaching_methods.keys().collect::<Vec<_>>(), ["C"]);

    for (src, diverts) in [
        ("fic p {1} {rename a b}\n", true),
        ("fic p {1} {uplevel 2 {set x 1}}\n", true),
        ("proc q {} {fic p {1} {$cmd}}\n", true),
        ("fic p {1} {uplevel 1 {set x 1}}\n", false),
        ("proc q {} {fic p {1} {source x.tcl}}\n", false),
    ] {
        assert_eq!(
            summary("/w/a.tcl", src).indirection.diverts_calls,
            diverts,
            "{src}"
        );
    }

    let s = summary(
        "/w/a.tcl",
        "proc q {} {fic p {1} {global a; set a 1; set ::b 1; upvar #0 c d; namespace eval n {variable e}}}\n",
    );
    let defined: Vec<&str> = s.globals.defined.iter().map(String::as_str).collect();
    assert_eq!(defined, ["::a", "::b", "::c", "?::e"]);

    // A child interpreter's are not this file's.
    let s = summary("/w/a.tcl", "interp eval child {fic p {1} {source x.tcl}}\n");
    assert_eq!(s.dynamic_loads, [] as [TextRange; 0]);
}

/// What makes a command under a computed name: it may be any
/// command's. A literal one is known by its tail.
#[test]
fn commands_made_under_computed_names() {
    for (make, computes) in [
        ("C create NAME", true),
        ("$class create NAME", true),
        ("oo::class create NAME {}", true),
        ("oo::object create NAME", true),
        ("oo::copy a NAME", true),
        ("coroutine NAME p", true),
        ("interp create NAME", true),
        ("interp create -safe -- NAME", true),
        ("safe::interpCreate NAME", true),
        ("tcl::OptProc NAME {} {}", true),
        ("namespace ensemble create -command NAME", true),
        ("dict create NAME 1", false),
        ("list create NAME", false),
    ] {
        for (name, unknown) in [("$n", computes), ("[pick]", computes), ("n", false)] {
            let command = make.replace("NAME", name);
            // Possible scripts count too.
            for src in [command.clone(), format!("fic p {{1}} {{{command}}}")] {
                let s = summary("/w/a.tcl", &format!("{src}\n"));
                assert_eq!(s.indirection.unknown_handler, unknown, "{src}");
            }
        }
        let s = summary("/w/a.tcl", &format!("{}\n", make.replace("NAME", "made")));
        assert_eq!(
            s.created.contains("made"),
            computes || make.starts_with("list"),
            "{make}"
        );
    }
    for src in ["interp create", "safe::interpCreate -statics 0", "C create"] {
        assert!(
            !summary("/w/a.tcl", src).indirection.unknown_handler,
            "{src}"
        );
    }
}
